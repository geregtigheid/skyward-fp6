//! The stock recovery's SELinux policy, as the kernel loads it: a binary
//! policy database whose permissive map the packer rewrites, making the
//! domains a phone's configuration names permissive. Only what comes before
//! the type symbols is read; everything after the permissive map stays
//! byte for byte. Layout as the kernel reads it, in
//! security/selinux/ss/policydb.c.

use anyhow::{bail, ensure, Context, Result};
use std::collections::BTreeSet;

const MAGIC: u32 = 0xf97c_ff8c;
const IDENTIFIER: &[u8] = b"SE Linux";

// The policy versions that added what is read here.
const POLICY_CAPABILITIES: u32 = 22;
const PERMISSIVE: u32 = 23;
const BOUNDARY: u32 = 24;
const VALIDATE_TRANSITIONS: u32 = 19;
const NEW_OBJECT_DEFAULTS: u32 = 27;
const DEFAULT_TYPE: u32 = 28;
const CONSTRAINT_NAMES: u32 = 29;

/// A constraint expression that names types, users or roles.
const NAMES: u32 = 5;

/// A type that is an attribute rather than a domain or an object's type.
const ATTRIBUTE: u32 = 2;

/// The bits of a map a node of an extensible bitmap holds.
const NODE_BITS: u32 = 64;

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes(b.try_into().expect("four bytes")))
    }

    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.at.checked_add(n).filter(|end| *end <= self.bytes.len()).context("the policy ends early")?;
        let b = &self.bytes[self.at..end];
        self.at = end;
        Ok(b)
    }

    fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }

    /// Read an extensible bitmap, giving the bits it sets.
    fn bitmap(&mut self) -> Result<BTreeSet<u32>> {
        let (unit, _high, nodes) = (self.u32()?, self.u32()?, self.u32()?);
        ensure!(unit == NODE_BITS, "a bitmap of {unit}-bit nodes");
        let mut bits = BTreeSet::new();
        for _ in 0..nodes {
            let start = self.u32()?;
            let map = u64::from_le_bytes(self.take(8)?.try_into().expect("eight bytes"));
            bits.extend((0..NODE_BITS).filter(|i| map >> i & 1 == 1).map(|i| start + i));
        }
        Ok(bits)
    }

    /// Pass over `n` permissions: each its name's length, its value and
    /// its name.
    fn permissions(&mut self, n: u32) -> Result<()> {
        for _ in 0..n {
            let len = self.u32()?;
            self.u32()?;
            self.skip(len as usize)?;
        }
        Ok(())
    }

    /// Pass over `n` constraints.
    fn constraints(&mut self, n: u32, version: u32) -> Result<()> {
        for _ in 0..n {
            self.u32()?;
            let expressions = self.u32()?;
            for _ in 0..expressions {
                let kind = self.u32()?;
                self.u32()?;
                self.u32()?;
                if kind == NAMES {
                    self.bitmap()?;
                    if version >= CONSTRAINT_NAMES {
                        self.bitmap()?;
                        self.bitmap()?;
                        self.u32()?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// A type the policy declares: its value, its name and whether it is an
/// attribute.
struct Type {
    value: u32,
    name: String,
    attribute: bool,
}

/// Where the permissive map lies in the policy, and the types the policy
/// declares.
struct Parsed {
    map: std::ops::Range<usize>,
    permissive: BTreeSet<u32>,
    types: Vec<Type>,
}

fn parse(bytes: &[u8]) -> Result<Parsed> {
    let mut r = Reader { bytes, at: 0 };
    ensure!(r.u32()? == MAGIC, "not a binary SELinux policy");
    let len = r.u32()? as usize;
    ensure!(r.take(len)? == IDENTIFIER, "not a kernel SELinux policy");
    let version = r.u32()?;
    ensure!(version >= PERMISSIVE, "policy version {version} keeps no permissive domains");
    let (_config, symbol_tables, _object_contexts) = (r.u32()?, r.u32()?, r.u32()?);
    ensure!(symbol_tables >= 4, "a policy with {symbol_tables} symbol tables");
    if version >= POLICY_CAPABILITIES {
        r.bitmap()?;
    }
    let start = r.at;
    let permissive = r.bitmap()?;
    let map = start..r.at;
    // Common permissions.
    let (_, n) = (r.u32()?, r.u32()?);
    for _ in 0..n {
        let (len, _, _, permissions) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        r.skip(len as usize)?;
        r.permissions(permissions)?;
    }
    // Classes.
    let (_, n) = (r.u32()?, r.u32()?);
    for _ in 0..n {
        let (len, common, _, _, permissions, constraints) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        r.skip(len as usize + common as usize)?;
        r.permissions(permissions)?;
        r.constraints(constraints, version)?;
        if version >= VALIDATE_TRANSITIONS {
            let n = r.u32()?;
            r.constraints(n, version)?;
        }
        if version >= NEW_OBJECT_DEFAULTS {
            r.skip(12)?;
        }
        if version >= DEFAULT_TYPE {
            r.skip(4)?;
        }
    }
    // Roles.
    let (_, n) = (r.u32()?, r.u32()?);
    for _ in 0..n {
        let len = r.u32()?;
        r.u32()?;
        if version >= BOUNDARY {
            r.u32()?;
        }
        r.skip(len as usize)?;
        r.bitmap()?;
        r.bitmap()?;
    }
    // Types.
    let (_, n) = (r.u32()?, r.u32()?);
    let mut types = Vec::new();
    for _ in 0..n {
        let (len, value) = (r.u32()?, r.u32()?);
        let attribute = match version >= BOUNDARY {
            true => {
                let properties = r.u32()?;
                r.u32()?;
                properties & ATTRIBUTE != 0
            }
            false => r.u32()? == 0,
        };
        let name = String::from_utf8(r.take(len as usize)?.to_vec()).context("a type's name is not text")?;
        types.push(Type { value, name, attribute });
    }
    Ok(Parsed { map, permissive, types })
}

/// A bitmap as the kernel reads one, setting `bits`.
fn bitmap(bits: &BTreeSet<u32>) -> Vec<u8> {
    let mut nodes: Vec<(u32, u64)> = Vec::new();
    for bit in bits {
        let start = bit - bit % NODE_BITS;
        match nodes.last_mut() {
            Some((s, map)) if *s == start => *map |= 1 << (bit - start),
            _ => nodes.push((start, 1 << (bit - start))),
        }
    }
    let high = nodes.last().map_or(0, |(s, _)| s + NODE_BITS);
    let mut out = Vec::new();
    for n in [NODE_BITS, high, nodes.len() as u32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    for (start, map) in nodes {
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&map.to_le_bytes());
    }
    out
}

/// The policy with the domains `names` permissive besides those it already
/// has; `*` alone makes every type that is not an attribute permissive.
/// Gives the policy and the names of the types it made permissive.
pub fn permissive(policy: &[u8], names: &[String]) -> Result<(Vec<u8>, Vec<String>)> {
    let parsed = parse(policy)?;
    let mut bits = parsed.permissive.clone();
    let mut made = Vec::new();
    let every = names.iter().any(|n| n == skyward_config::EVERY_DOMAIN);
    for t in &parsed.types {
        let named = names.contains(&t.name);
        if named && t.attribute {
            bail!("{} is an attribute, not a domain", t.name);
        }
        if (every && !t.attribute || named) && bits.insert(t.value) {
            made.push(t.name.clone());
        }
    }
    for name in names.iter().filter(|n| *n != skyward_config::EVERY_DOMAIN) {
        ensure!(parsed.types.iter().any(|t| t.name == *name), "the policy has no type {name}");
    }
    let mut out = Vec::with_capacity(policy.len() + 16 * bits.len() / 64 + 16);
    out.extend_from_slice(&policy[..parsed.map.start]);
    out.extend_from_slice(&bitmap(&bits));
    out.extend_from_slice(&policy[parsed.map.end..]);
    Ok((out, made))
}

/// The names of the types `policy` has permissive.
pub fn permissive_types(policy: &[u8]) -> Result<Vec<String>> {
    let parsed = parse(policy)?;
    Ok(parsed.types.into_iter().filter(|t| parsed.permissive.contains(&t.value)).map(|t| t.name).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A policy of version 30 with no commons, classes or roles, the types
    /// given, and `permissive` set, followed by what stands for the rest of
    /// a policy.
    fn policy(types: &[(&str, bool)], permissive: &BTreeSet<u32>) -> Vec<u8> {
        let mut p = Vec::new();
        let u = |p: &mut Vec<u8>, n: u32| p.extend_from_slice(&n.to_le_bytes());
        u(&mut p, MAGIC);
        u(&mut p, IDENTIFIER.len() as u32);
        p.extend_from_slice(IDENTIFIER);
        for n in [30, 1, 8, 9] {
            u(&mut p, n);
        }
        p.extend_from_slice(&bitmap(&BTreeSet::from([1, 2])));
        p.extend_from_slice(&bitmap(permissive));
        for _ in 0..3 {
            u(&mut p, 0);
            u(&mut p, 0);
        }
        u(&mut p, types.len() as u32);
        u(&mut p, types.len() as u32);
        for (i, (name, attribute)) in types.iter().enumerate() {
            u(&mut p, name.len() as u32);
            u(&mut p, i as u32 + 1);
            u(&mut p, if *attribute { ATTRIBUTE } else { 1 });
            u(&mut p, 0);
            p.extend_from_slice(name.as_bytes());
        }
        p.extend_from_slice(b"the rest of the policy");
        p
    }

    const TYPES: [(&str, bool); 5] = [("domain", true), ("recovery", false), ("adbd", false), ("su", false), ("vendor_file", false)];

    #[test]
    fn named_domains_are_made_permissive_and_the_rest_stays() {
        let before = policy(&TYPES, &BTreeSet::new());
        let (after, made) = permissive(&before, &["recovery".into(), "su".into()]).unwrap();
        assert_eq!(made, ["recovery", "su"]);
        assert_eq!(permissive_types(&after).unwrap(), ["recovery", "su"]);
        assert!(after.ends_with(b"the rest of the policy"));
        assert_eq!(after, policy(&TYPES, &BTreeSet::from([2, 4])), "as a policy written with them permissive");
    }

    #[test]
    fn every_type_but_the_attributes_is_made_permissive_at_once() {
        let before = policy(&TYPES, &BTreeSet::from([3]));
        let (after, made) = permissive(&before, &[skyward_config::EVERY_DOMAIN.into()]).unwrap();
        assert_eq!(made, ["recovery", "su", "vendor_file"], "adbd was already");
        assert_eq!(permissive_types(&after).unwrap(), ["recovery", "adbd", "su", "vendor_file"]);
    }

    #[test]
    fn an_attribute_or_a_type_the_policy_lacks_is_refused() {
        let before = policy(&TYPES, &BTreeSet::new());
        assert!(permissive(&before, &["domain".into()]).is_err());
        assert!(permissive(&before, &["nothing".into()]).is_err());
        assert!(permissive(b"not a policy at all", &["su".into()]).is_err());
    }

    #[test]
    fn bitmaps_are_written_as_the_kernel_reads_them() {
        let bits = BTreeSet::from([1, 63, 64, 200]);
        let mut r = Reader { bytes: &bitmap(&bits), at: 0 };
        assert_eq!(r.bitmap().unwrap(), bits);
        assert_eq!(bitmap(&BTreeSet::new()), [64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
