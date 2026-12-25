//! blkid, the stock recovery's toybox's, finding the phone's block devices
//! where Android keeps them. Toybox's blkid, given no device, or asked with
//! `-L` or `-U` which device has a label or UUID, looks for each name of
//! /proc/partitions at /dev/<name>, where the phone has none: their nodes
//! are under /dev/block. This hands toybox each of them there, once, a name
//! without a node there left out. Given devices, toybox's blkid runs as it
//! is, with what it prints of them and of their errors.

use super::Io;
use std::ffi::OsString;
use std::path::Path;
use std::process::{Command, Output};

const TOYBOX: &str = "/system/bin/toybox";
const PARTITIONS: &str = "/proc/partitions";
const DEV_BLOCK: &str = "/dev/block";

/// What was asked of blkid.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// The devices named, as toybox takes them.
    AsItIs,
    /// Every block device, with the options given.
    Every,
    /// The device whose label, or else UUID, is this.
    Find { label: bool, value: OsString },
}

/// Read the arguments as toybox's blkid does: `-U` and `-L` flags, `-o`
/// and `-s` each with a value, given at once or as the next argument.
fn plan(args: &[OsString]) -> Plan {
    let (mut label, mut uuid, mut operands) = (false, false, Vec::new());
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let text = arg.to_string_lossy();
        if text == "--" {
            operands.extend(it.cloned());
            break;
        }
        let Some(flags) = text.strip_prefix('-').filter(|f| !f.is_empty()) else {
            operands.push(arg.clone());
            continue;
        };
        for (at, c) in flags.char_indices() {
            match c {
                'L' => label = true,
                'U' => uuid = true,
                'o' | 's' => {
                    if flags[at + 1..].is_empty() {
                        it.next();
                    }
                    break;
                }
                // Toybox says what it makes of anything else.
                _ => return Plan::AsItIs,
            }
        }
    }
    match (label || uuid, operands.into_iter().next()) {
        (true, Some(value)) => Plan::Find { label, value },
        (true, None) => Plan::AsItIs,
        (false, Some(_)) => Plan::AsItIs,
        (false, None) => Plan::Every,
    }
}

/// The block devices `partitions`, as /proc/partitions lists them, names,
/// each at its node under `dev` where `there` finds one, in their order,
/// once each.
fn devices(partitions: &str, dev: &Path, there: impl Fn(&Path) -> bool) -> Vec<OsString> {
    let mut out: Vec<OsString> = Vec::new();
    for line in partitions.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [major, minor, blocks, name] = fields[..] else { continue };
        if [major, minor, blocks].iter().any(|n| n.parse::<u64>().is_err()) || name.contains('/') {
            continue;
        }
        let node = dev.join(name);
        if there(&node) && !out.iter().any(|d| d == node.as_os_str()) {
            out.push(node.into_os_string());
        }
    }
    out
}

/// The device of the line toybox's blkid printed for it, `DEVICE: TAG="…"
/// …`, that has the label, or else the UUID, `value`.
fn found(printed: &str, label: bool, value: &str) -> Option<String> {
    let tag = format!(" {}=\"{value}\"", if label { "LABEL" } else { "UUID" });
    printed.lines().find(|line| line.contains(&tag)).and_then(|line| line.split_once(':')).map(|(device, _)| device.to_string())
}

fn every() -> Result<Vec<OsString>, String> {
    use std::os::unix::fs::FileTypeExt;
    let listed = std::fs::read_to_string(PARTITIONS).map_err(|e| format!("{PARTITIONS}: {e}"))?;
    Ok(devices(&listed, Path::new(DEV_BLOCK), |node| std::fs::metadata(node).is_ok_and(|m| m.file_type().is_block_device())))
}

fn toybox(args: &[OsString]) -> Result<Output, String> {
    Command::new(TOYBOX).arg("blkid").args(args).output().map_err(|e| format!("{TOYBOX}: {e}"))
}

/// Pass on what toybox printed, and the status it ended with.
fn pass(out: Output, io: &mut Io) -> i32 {
    let _ = io.output.write_all(&out.stdout);
    let _ = io.errors.write_all(&out.stderr);
    out.status.code().unwrap_or(1)
}

pub fn run(args: &[OsString], io: &mut Io) -> i32 {
    let done = match plan(args) {
        Plan::AsItIs => toybox(args).map(|out| pass(out, io)),
        Plan::Every => every().and_then(|devices| toybox(&[args, &devices[..]].concat())).map(|out| pass(out, io)),
        Plan::Find { label, value } => every().and_then(|devices| toybox(&devices)).map(|out| {
            let _ = io.errors.write_all(&out.stderr);
            match found(&String::from_utf8_lossy(&out.stdout), label, &value.to_string_lossy()) {
                Some(device) => {
                    let _ = writeln!(io.output, "{device}");
                    0
                }
                None => 2,
            }
        }),
    };
    done.unwrap_or_else(|why| {
        let _ = writeln!(io.errors, "blkid: {why}");
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn devices_named_go_to_toybox_as_they_are_and_none_named_mean_every_one() {
        assert_eq!(plan(&args(&["/dev/block/mmcblk1p1"])), Plan::AsItIs, "an explicit path, with its own errors");
        assert_eq!(plan(&args(&["-o", "value", "-s", "TYPE", "/dev/block/sda1"])), Plan::AsItIs);
        assert_eq!(plan(&args(&[])), Plan::Every);
        assert_eq!(plan(&args(&["-o", "value", "-sTYPE"])), Plan::Every, "options alone look through them all");
        assert_eq!(plan(&args(&["-L", "SKYWARD"])), Plan::Find { label: true, value: "SKYWARD".into() });
        assert_eq!(plan(&args(&["-U", "7618-ED39"])), Plan::Find { label: false, value: "7618-ED39".into() });
        assert_eq!(plan(&args(&["-L"])), Plan::AsItIs, "toybox says what is missing");
        assert_eq!(plan(&args(&["-x"])), Plan::AsItIs, "and what it makes of an unknown option");
        assert_eq!(plan(&args(&["--", "-odd"])), Plan::AsItIs, "a device named like an option");
    }

    // On the FP6, blkid alone tried /dev/sda, /dev/mmcblk1p1, /dev/dm-0 …,
    // each "No such file or directory".
    #[test]
    fn every_device_is_found_under_dev_block_once_and_one_without_a_node_is_left_out() {
        let listed = "major minor  #blocks  name\n\n   1        0       8192 ram0\n   7        0      36760 loop0\n   8        0  245563392 sda\n   8        1          8 sda1\n 179        0  124735488 mmcblk1\n 179        1  124733440 mmcblk1p1\n 254        7  220000000 dm-7\n 253        0    4194304 zram0\n 179        1  124733440 mmcblk1p1\n";
        let nodes = ["/dev/block/loop0", "/dev/block/sda", "/dev/block/sda1", "/dev/block/mmcblk1", "/dev/block/mmcblk1p1", "/dev/block/dm-7", "/dev/block/zram0"];
        let found = devices(listed, Path::new("/dev/block"), |p| nodes.iter().any(|n| Path::new(n) == p));
        let found: Vec<_> = found.iter().map(|d| d.to_str().unwrap()).collect();
        assert_eq!(found, nodes, "ram0 has no node; the card's partition is listed once");
        assert!(devices("8 0 x sda\nnot a line\n", Path::new("/dev/block"), |_| true).is_empty());
        assert!(devices("8 0 8 ../sda\n", Path::new("/dev/block"), |_| true).is_empty(), "a name is never a path");
    }

    #[test]
    fn a_label_or_uuid_asked_for_names_the_device_toybox_found_it_on() {
        let printed = "/dev/block/sda5: LABEL=\"metadata\" UUID=\"1b2c\" TYPE=\"f2fs\"\n/dev/block/mmcblk1p1: UUID=\"7618-ED39\" TYPE=\"vfat\"\n";
        assert_eq!(found(printed, false, "7618-ED39").as_deref(), Some("/dev/block/mmcblk1p1"));
        assert_eq!(found(printed, true, "metadata").as_deref(), Some("/dev/block/sda5"));
        assert_eq!(found(printed, true, "meta"), None, "the whole label");
        assert_eq!(found(printed, true, "7618-ED39"), None, "a UUID is not a label");
    }
}
