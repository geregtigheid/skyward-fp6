#![allow(dead_code)]
use std::io;
use std::io::Write;
use std::str;

use crate::other;

// Keywords for PAX extended header records.
pub const PAX_NONE: &str = ""; // Indicates that no PAX key is suitable
pub const PAX_PATH: &str = "path";
pub const PAX_LINKPATH: &str = "linkpath";
pub const PAX_SIZE: &str = "size";
pub const PAX_UID: &str = "uid";
pub const PAX_GID: &str = "gid";
pub const PAX_UNAME: &str = "uname";
pub const PAX_GNAME: &str = "gname";
pub const PAX_MTIME: &str = "mtime";
pub const PAX_ATIME: &str = "atime";
pub const PAX_CTIME: &str = "ctime"; // Removed from later revision of PAX spec, but was valid
pub const PAX_CHARSET: &str = "charset"; // Currently unused
pub const PAX_COMMENT: &str = "comment"; // Currently unused

pub const PAX_SCHILYXATTR: &str = "SCHILY.xattr.";

// Keywords for GNU sparse files in a PAX extended header.
pub const PAX_GNUSPARSE: &str = "GNU.sparse.";
pub const PAX_GNUSPARSENUMBLOCKS: &str = "GNU.sparse.numblocks";
pub const PAX_GNUSPARSEOFFSET: &str = "GNU.sparse.offset";
pub const PAX_GNUSPARSENUMBYTES: &str = "GNU.sparse.numbytes";
pub const PAX_GNUSPARSEMAP: &str = "GNU.sparse.map";
pub const PAX_GNUSPARSENAME: &str = "GNU.sparse.name";
pub const PAX_GNUSPARSEMAJOR: &str = "GNU.sparse.major";
pub const PAX_GNUSPARSEMINOR: &str = "GNU.sparse.minor";
pub const PAX_GNUSPARSESIZE: &str = "GNU.sparse.size";
pub const PAX_GNUSPARSEREALSIZE: &str = "GNU.sparse.realsize";

/// An iterator over the pax extensions in an archive entry.
///
/// This iterator yields structures which can themselves be parsed into
/// key/value pairs.
///
/// Records are framed by their leading decimal length, so a value may hold
/// any byte, a newline included. A malformed body yields one error and ends.
pub struct PaxExtensions<'entry> {
    data: &'entry [u8],
}

impl<'entry> PaxExtensions<'entry> {
    /// Create new pax extensions iterator from the given entry data.
    pub fn new(a: &'entry [u8]) -> Self {
        PaxExtensions { data: a }
    }
}

/// A key/value pair corresponding to a pax extension.
pub struct PaxExtension<'entry> {
    key: &'entry [u8],
    value: &'entry [u8],
}

pub fn pax_extensions_value(a: &[u8], key: &str) -> Option<u64> {
    for extension in PaxExtensions::new(a) {
        let current_extension = match extension {
            Ok(ext) => ext,
            Err(_) => return None,
        };
        if current_extension.key() != Ok(key) {
            continue;
        }

        let value = match current_extension.value() {
            Ok(value) => value,
            Err(_) => return None,
        };
        let result = match value.parse::<u64>() {
            Ok(result) => result,
            Err(_) => return None,
        };
        return Some(result);
    }
    None
}

impl<'entry> Iterator for PaxExtensions<'entry> {
    type Item = io::Result<PaxExtension<'entry>>;

    fn next(&mut self) -> Option<io::Result<PaxExtension<'entry>>> {
        if self.data.is_empty() {
            return None;
        }

        let rest = self.data;
        let record = rest.iter().position(|b| *b == b' ').and_then(|space| {
            let digits = &rest[..space];
            // `parse` would accept a leading '+', which GNU tar rejects.
            if !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let len = str::from_utf8(digits).ok()?.parse::<usize>().ok()?;
            if len <= space + 1 || len > rest.len() || rest[len - 1] != b'\n' {
                return None;
            }
            let keyvalue = &rest[space + 1..len - 1];
            let equals = keyvalue.iter().position(|b| *b == b'=')?;
            Some((len, &keyvalue[..equals], &keyvalue[equals + 1..]))
        });

        match record {
            Some((len, key, value)) => {
                self.data = &rest[len..];
                Some(Ok(PaxExtension { key, value }))
            }
            None => {
                self.data = &[];
                Some(Err(other("malformed pax extension")))
            }
        }
    }
}

impl<'entry> PaxExtension<'entry> {
    /// Returns the key for this key/value pair parsed as a string.
    ///
    /// May fail if the key isn't actually utf-8.
    pub fn key(&self) -> Result<&'entry str, str::Utf8Error> {
        str::from_utf8(self.key)
    }

    /// Returns the underlying raw bytes for the key of this key/value pair.
    pub fn key_bytes(&self) -> &'entry [u8] {
        self.key
    }

    /// Returns the value for this key/value pair parsed as a string.
    ///
    /// May fail if the value isn't actually utf-8.
    pub fn value(&self) -> Result<&'entry str, str::Utf8Error> {
        str::from_utf8(self.value)
    }

    /// Returns the underlying raw bytes for this value of this key/value pair.
    pub fn value_bytes(&self) -> &'entry [u8] {
        self.value
    }
}

/// Extension trait for `Builder` to append PAX extended headers.
impl<T: Write> crate::Builder<T> {
    /// Append PAX extended headers to the archive.
    ///
    /// Takes in an iterator over the list of headers to add to convert it into a header set formatted.
    ///
    /// Returns io::Error if an error occurs, else it returns ()
    pub fn append_pax_extensions<'key, 'value>(
        &mut self,
        headers: impl IntoIterator<Item = (&'key str, &'value [u8])>,
    ) -> Result<(), io::Error> {
        // Store the headers formatted before write
        let mut data: Vec<u8> = Vec::new();

        // For each key in headers, convert into a sized space and add it to data.
        // This will then be written in the file
        for (key, value) in headers {
            let mut len_len = 1;
            let mut max_len = 10;
            let rest_len = 3 + key.len() + value.len();
            while rest_len + len_len >= max_len {
                len_len += 1;
                max_len *= 10;
            }
            let len = rest_len + len_len;
            write!(&mut data, "{} {}=", len, key)?;
            data.extend_from_slice(value);
            data.push(b'\n');
        }

        // Ignore the header append if it's empty.
        if data.is_empty() {
            return Ok(());
        }

        // Create a header of type XHeader, set the size to the length of the
        // data, set the entry type to XHeader, and set the checksum
        // then append the header and the data to the archive.
        let mut header = crate::Header::new_ustar();
        let data_as_bytes: &[u8] = &data;
        header.set_size(data_as_bytes.len() as u64);
        header.set_entry_type(crate::EntryType::XHeader);
        header.set_cksum();
        self.append(&header, data_as_bytes)
    }
}

// Skyward FP6: tests of the length-framed parsing above. The first is
// composefs/tar-rs PR #476's own (its tests/all.rs cases); the rest cover
// what Skyward's backups hold: binary extended attributes with a newline or
// a NUL in them, every byte value, every length on a boundary of its
// digits, bodies cut short, and a path smuggled inside a value.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Archive, Builder, EntryType, Header};

    type Record = (Vec<u8>, Vec<u8>);

    /// The records of `body` until the first error, and whether there was
    /// one; the iterator must end after it.
    fn collect(body: &[u8]) -> (Vec<Record>, bool) {
        let mut iter = PaxExtensions::new(body);
        let mut records = Vec::new();
        let mut errored = false;
        for record in &mut iter {
            match record {
                Ok(r) => records.push((r.key_bytes().to_vec(), r.value_bytes().to_vec())),
                Err(_) => {
                    errored = true;
                    break;
                }
            }
        }
        if errored {
            assert!(iter.next().is_none(), "iteration must stop once the framing is lost");
        }
        (records, errored)
    }

    /// The body `Builder::append_pax_extensions` writes for `records`.
    fn written(records: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = Builder::new(Vec::new());
        b.append_pax_extensions(records.iter().copied()).unwrap();
        let archive = b.into_inner().unwrap();
        let header = Header::from_byte_slice(&archive[..512]);
        assert_eq!(header.entry_type(), EntryType::XHeader);
        let size = header.size().unwrap() as usize;
        archive[512..512 + size].to_vec()
    }

    fn owned(records: &[(&str, &[u8])]) -> Vec<Record> {
        records.iter().map(|(k, v)| (k.as_bytes().to_vec(), v.to_vec())).collect()
    }

    /// composefs/tar-rs PR #476, `pax_records_are_framed_by_length`.
    #[test]
    fn records_are_framed_by_length() {
        type Expected = &'static [(&'static [u8], &'static [u8])];
        let cases: &[(&[u8], Expected, bool)] = &[
            (b"16 linkpath=a\nb\n", &[(b"linkpath", b"a\nb")], false),
            (
                b"57 SCHILY.xattr.security.capability=\x01\x00\x00\x02\x02\x00\x0a\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\n",
                &[(b"SCHILY.xattr.security.capability", b"\x01\x00\x00\x02\x02\x00\x0a\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00")],
                false,
            ),
            (b"49 SCHILY.xattr.user.a=AAA\n22 linkpath=/etc/evil\n", &[(b"SCHILY.xattr.user.a", b"AAA\n22 linkpath=/etc/evil")], false),
            (b"12 path=one\n12 path=two\n", &[(b"path", b"one"), (b"path", b"two")], false),
            (b"013 path=one\n", &[(b"path", b"one")], false),
            (b"", &[], false),
            (b"12 path=one\n\n12 path=two\n", &[(b"path", b"one")], true),
            (b"\n12 path=one\n", &[], true),
            (b"12path=one\n", &[], true),
            (b"xx path=one\n", &[], true),
            (b"\xff\xff path=one\n", &[], true),
            (b" 12 path=one\n", &[], true),
            (b"+13 path=one\n", &[], true),
            (b"99 SCHILY.xattr.user.key=value\n", &[], true),
            (b"99999999999999999999999999 path=x\n", &[], true),
            (b"5 path=one\n", &[], true),
            (b"12 path=one", &[], true),
            (b"11 path=one", &[], true),
            (b"10 pathon\n", &[], true),
        ];
        for (body, expected, expect_err) in cases {
            let expected: Vec<Record> = expected.iter().map(|(k, v)| (k.to_vec(), v.to_vec())).collect();
            assert_eq!(collect(body), (expected, *expect_err), "body {:?}", String::from_utf8_lossy(body));
        }
    }

    /// What Skyward's backup of an FP6 held where tar 0.4.46 failed: a
    /// folder's label, ending in a NUL, and the 20 bytes of its sehash with
    /// a newline among them (app-ephemeral in the dev3 backup).
    #[test]
    fn a_binary_sehash_with_a_newline_reads_whole() {
        let label: &[u8] = b"u:object_r:system_data_file:s0\0";
        let sehash: &[u8] = b"\x8b\x01\x7f\x0a\x33\x00\xfe\x10\x20\x30\x40\x50\x60\x70\x80\x90\xa0\xb0\xc0\xd0";
        let records: &[(&str, &[u8])] = &[
            ("SCHILY.xattr.security.selinux", label),
            ("SCHILY.xattr.security.sehash", sehash),
            ("mtime", b"1764263020.123456789"),
            ("SKYWARD.key-root", b"1"),
        ];
        assert_eq!(collect(&written(records)), (owned(records), false));
    }

    /// Every byte value in a value, alone and all together, and the bytes
    /// the framing itself uses.
    #[test]
    fn any_byte_in_a_value_reads_back_as_written() {
        let all: Vec<u8> = (0..=255u8).collect();
        let mut values: Vec<Vec<u8>> = (0..=255u8).map(|b| vec![b]).collect();
        values.extend([all.clone(), all.iter().rev().copied().collect(), b"\n".to_vec(), b"\n\n".to_vec(), b"\0".to_vec(), b"\r\n".to_vec(), b"a=b c\n12 path=x\n".to_vec(), Vec::new()]);
        for value in &values {
            let records: &[(&str, &[u8])] = &[("SCHILY.xattr.user.v", value), ("mtime", b"1.5")];
            assert_eq!(collect(&written(records)), (owned(records), false), "value {value:?}");
        }
    }

    /// Records whose whole length is on either side of a power of ten,
    /// where the length's own digits make it longer: framed by hand, the
    /// way any writer may frame them, and as tar's own writer frames
    /// values of every size around those lengths. (Its writer takes the
    /// shortest length that counts itself, so it never writes a record of
    /// 10, 100 or 1000 bytes; another writer may.)
    #[test]
    fn lengths_on_the_boundaries_of_their_digits_read_back() {
        // A record is "<len> k=<value>\n": the length's digits, then 4 bytes
        // around a one-byte key.
        for len in [5usize, 9, 10, 11, 98, 99, 100, 101, 998, 999, 1000, 1001, 9_999, 10_000, 100_000] {
            let digits = len.to_string().len();
            let value = vec![b'\n'; len - digits - 4];
            let mut body = format!("{len} k=").into_bytes();
            body.extend_from_slice(&value);
            body.push(b'\n');
            assert_eq!(body.len(), len);
            assert_eq!(collect(&body), (vec![(b"k".to_vec(), value)], false), "a record of {len} bytes framed by hand");
        }
        for size in (0..12).chain(90..100).chain(990..1000).chain(9_990..10_000) {
            let value = vec![b'\n'; size];
            let records: &[(&str, &[u8])] = &[("k", &value)];
            let body = written(records);
            let declared: usize = std::str::from_utf8(&body[..body.iter().position(|b| *b == b' ').unwrap()]).unwrap().parse().unwrap();
            assert_eq!(declared, body.len(), "the writer counts a value of {size} bytes rightly");
            assert_eq!(collect(&body), (owned(records), false), "a value of {size} bytes");
        }
    }

    /// A body cut anywhere but between two records is an error, after the
    /// records before the cut.
    #[test]
    fn a_body_cut_short_is_refused() {
        let records: &[(&str, &[u8])] = &[("SCHILY.xattr.security.sehash", b"\x0a\x0a\x00\x0a"), ("mtime", b"1764263020.5"), ("SKYWARD.key-root", b"1")];
        let body = written(records);
        let ends: Vec<usize> = {
            let mut at = 0;
            let mut ends = vec![0];
            for (k, v) in records {
                let rest = 3 + k.len() + v.len();
                let mut len = rest + 1;
                while len.to_string().len() + rest != len {
                    len = len.to_string().len() + rest;
                }
                at += len;
                ends.push(at);
            }
            ends
        };
        assert_eq!(*ends.last().unwrap(), body.len());
        for cut in 0..body.len() {
            let whole = ends.iter().filter(|&&e| e > 0 && e <= cut).count();
            let at_a_record_end = ends.contains(&cut);
            assert_eq!(collect(&body[..cut]), (owned(&records[..whole]), !at_a_record_end), "cut at {cut}");
        }
    }

    /// A record whose length is longer than the body, shorter than its own
    /// prefix, or does not end on its newline, is refused.
    #[test]
    fn wrong_lengths_are_refused() {
        for body in [&b"13 path=one\n"[..], b"11 path=one\n", b"4 a=\n", b"3 =\n", b"0 \n", b"1 \n", b"18446744073709551616 a=b\n", b"12 path=one\r", b"-12 path=one\n"] {
            assert!(collect(body).1, "{:?}", String::from_utf8_lossy(body));
        }
        assert_eq!(collect(b"4 =\n"), (vec![(Vec::new(), Vec::new())], false), "an empty key and value frame all the same");
    }

    fn archive_of(records: &[(&str, &[u8])], header_name: &str, data: &[u8]) -> Vec<u8> {
        let mut b = Builder::new(Vec::new());
        b.append_pax_extensions(records.iter().copied()).unwrap();
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_mode(0o600);
        header.set_size(data.len() as u64);
        b.append_data(&mut header, header_name, data).unwrap();
        b.into_inner().unwrap()
    }

    /// A newline in a value used to let it carry a record of its own, which
    /// `path` then took: the path is the entry's.
    #[test]
    fn a_path_inside_a_value_is_not_taken() {
        let smuggled: &[u8] = b"x\n31 path=system/smuggled.xml\n";
        let data = archive_of(&[("SCHILY.xattr.user.a", smuggled)], "data/app.db", b"contents");
        let mut ar = Archive::new(&data[..]);
        let mut entry = ar.entries().unwrap().next().unwrap().unwrap();
        assert_eq!(entry.path().unwrap().to_str(), Some("data/app.db"));
        let records: Vec<Record> = entry.pax_extensions().unwrap().unwrap().map(|r| r.map(|r| (r.key_bytes().to_vec(), r.value_bytes().to_vec()))).collect::<Result<_, _>>().unwrap();
        assert_eq!(records, owned(&[("SCHILY.xattr.user.a", smuggled)]));
        let mut read = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut read).unwrap();
        assert_eq!(read, b"contents");
    }

    /// The same for where a link points (composefs/tar-rs PR #476,
    /// `pax_smuggled_linkpath_is_part_of_the_value` and
    /// `pax_linkpath_with_newline`): a restore makes the link the archive
    /// names, not one a value carried.
    #[test]
    fn a_link_inside_a_value_is_not_taken() {
        let link = |records: &[(&str, &[u8])], ustar: &str| {
            let mut b = Builder::new(Vec::new());
            b.append_pax_extensions(records.iter().copied()).unwrap();
            let mut header = Header::new_ustar();
            header.set_size(0);
            header.set_entry_type(EntryType::Symlink);
            header.set_link_name(ustar).unwrap();
            b.append_data(&mut header, "link", std::io::empty()).unwrap();
            let data = b.into_inner().unwrap();
            let mut ar = Archive::new(&data[..]);
            let entry = ar.entries().unwrap().next().unwrap().unwrap();
            entry.link_name_bytes().unwrap().into_owned()
        };
        assert_eq!(link(&[("SCHILY.xattr.user.a", b"AAA\n22 linkpath=/etc/evil\n")], "harmless"), b"harmless");
        assert_eq!(link(&[("linkpath", b"a\nb")], "fallback"), b"a\nb");
    }

    /// A path of its own with a newline in it is the entry's whole.
    #[test]
    fn a_path_record_with_a_newline_reads_whole() {
        let data = archive_of(&[("path", b"a\nb")], "fallback", b"");
        let mut ar = Archive::new(&data[..]);
        let entry = ar.entries().unwrap().next().unwrap().unwrap();
        assert_eq!(entry.path_bytes().as_ref(), b"a\nb");
    }

    /// Entries after one whose records hold newlines and NULs read as
    /// written: the archive's framing is not thrown off.
    #[test]
    fn entries_after_binary_records_read_as_written() {
        let mut b = Builder::new(Vec::new());
        for (n, value) in [&b"\n"[..], b"\0\n\0", b"plain"].iter().enumerate() {
            b.append_pax_extensions([("SCHILY.xattr.security.sehash", *value)]).unwrap();
            let mut header = Header::new_gnu();
            header.set_entry_type(EntryType::Regular);
            header.set_mode(0o600);
            header.set_size(1);
            b.append_data(&mut header, format!("file{n}"), &[b'0' + n as u8][..]).unwrap();
        }
        let data = b.into_inner().unwrap();
        let mut ar = Archive::new(&data[..]);
        let mut seen = Vec::new();
        for entry in ar.entries().unwrap() {
            let mut entry = entry.unwrap();
            let value = entry.pax_extensions().unwrap().unwrap().next().unwrap().unwrap().value_bytes().to_vec();
            let mut read = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut read).unwrap();
            seen.push((entry.path().unwrap().into_owned(), value, read));
        }
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1].1, b"\0\n\0");
        assert_eq!(seen[2].2, b"2");
    }
}
