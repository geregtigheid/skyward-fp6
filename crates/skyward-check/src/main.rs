//! Check a backup Skyward made, on a computer, reading it only: each
//! part's files read back whole against the size and digest its manifest
//! records, and every entry of the data partition's and internal storage's
//! archives checked as the recovery checks them before it writes anything
//! (`skyward_backup::archive::read_through`). Nothing in the backup's
//! folder is written.
//!
//!     skyward-check <backup folder> [--list <file>] [--part <name>]...
//!
//! `--list` writes each archive entry as a line, with the SHA-256 of a
//! file's contents, for another reader of tar archives to be compared
//! with; the lines name the user's files, so the list is kept where they
//! are. `--part` checks the parts named alone.

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use skyward_backup::archive::{self, Checked, Kind};
use skyward_backup::store::Reader;
use skyward_backup::{Manifest, Part};
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

struct Args {
    folder: PathBuf,
    list: Option<PathBuf>,
    parts: Vec<String>,
}

fn args() -> Result<Args> {
    let mut it = std::env::args_os().skip(1);
    let (mut folder, mut list, mut parts) = (None, None, Vec::new());
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--list") => list = Some(PathBuf::from(it.next().context("--list names a file")?)),
            Some("--part") => parts.push(it.next().context("--part names a part")?.to_string_lossy().into_owned()),
            Some(flag) if flag.starts_with("--") => bail!("unknown option {flag}"),
            _ if folder.is_none() => folder = Some(PathBuf::from(arg)),
            _ => bail!("one backup folder at a time"),
        }
    }
    Ok(Args { folder: folder.context("usage: skyward-check <backup folder> [--list <file>] [--part <name>]...")?, list, parts })
}

/// An entry as one line: where, what, its numbers, where it points, its
/// extended header's records in their order with values in hex, and the
/// SHA-256 of a file's contents.
fn line(c: &Checked, contents: Option<&str>) -> String {
    let kind = match c.kind {
        Kind::Folder => "dir",
        Kind::File => "file",
        Kind::Symlink => "symlink",
        Kind::Hardlink => "hardlink",
        Kind::Char => "char",
        Kind::Block => "block",
        Kind::Fifo => "fifo",
    };
    let records: Vec<String> = c.pax.iter().map(|(k, v)| format!("{k}={}", hex::encode(v))).collect();
    // A folder's name as its components, without the slash a writer may
    // end it with.
    let rel: PathBuf = c.rel.components().collect();
    format!(
        "{}\t{kind}\t{}\t{:o}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        hex::encode(rel.as_os_str().as_encoded_bytes()),
        c.size,
        c.mode,
        c.uid,
        c.gid,
        c.mtime.0,
        c.link.as_ref().map_or("-".to_string(), |l| hex::encode(l.as_os_str().as_encoded_bytes())),
        c.device.map_or("-".to_string(), |(a, b)| format!("{a}:{b}")),
        if records.is_empty() { "-".to_string() } else { records.join(";") },
        contents.unwrap_or("-")
    )
}

fn main() -> Result<()> {
    let args = args()?;
    let folder = args.folder.canonicalize().with_context(|| format!("find {}", args.folder.display()))?;
    let manifest = Manifest::read(&folder)?;
    println!("backup {}", folder.display());
    println!("format {}, device {}, slot {}, system {}", manifest.format, manifest.device, manifest.slot, manifest.system.as_deref().unwrap_or("-"));
    let mut list = match &args.list {
        Some(path) => {
            let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            let at = parent.canonicalize().with_context(|| format!("find {}", parent.display()))?;
            ensure!(!at.starts_with(&folder), "the list goes outside the backup's folder, which is only read");
            Some(BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path).with_context(|| format!("make {}", path.display()))?))
        }
        None => None,
    };
    let never = AtomicBool::new(false);
    let mut failed = 0;
    for item in manifest.items.iter().filter(|i| args.parts.is_empty() || args.parts.contains(&i.name)) {
        let stored = &item.stored;
        println!();
        println!("== {} ({:?}): {} file(s), {} bytes held, {} stored, sha256 {}", item.name, item.part, stored.files.len(), stored.size, stored.stored, stored.sha256);
        let mut reader = Reader::open(&folder, stored);
        let checked = (|| -> Result<()> {
            if matches!(item.part, Part::Data | Part::Media) {
                let mut entries = 0u64;
                let report = archive::read_through(&mut reader, &never, &mut || entries += 1, &mut |c, contents| {
                    let digest = match c.kind {
                        Kind::File => {
                            let mut sha = Sha256::new();
                            let n = io::copy(contents, &mut sha).context("read the file's contents")?;
                            ensure!(n == c.size, "{} holds {n} bytes, its header {}", c.rel.display(), c.size);
                            Some(hex::encode(sha.finalize()))
                        }
                        _ => None,
                    };
                    if let Some(list) = list.as_mut() {
                        writeln!(list, "{}", line(c, digest.as_deref()))?;
                    }
                    Ok(())
                })?;
                println!("entries {} (folders {}, files {}, symlinks {}, second names {}, devices and pipes {})", report.entries, report.folders, report.files, report.symlinks, report.hardlinks, report.specials);
                println!("file contents {} bytes; extended attributes {}; key roots {}", report.bytes, report.xattrs, report.key_roots);
                println!("unknown records {:?}", report.unknown);
                println!("fs-verity {} file(s):", report.verity.len());
                for path in &report.verity {
                    println!("  {}", path.display());
                }
                println!("archive structure: ok (every entry, its records and the archive's end)");
            }
            let mut rest = 0u64;
            let mut buf = vec![0u8; 4 << 20];
            loop {
                let n = reader.read(&mut buf).context("read the rest")?;
                if n == 0 {
                    break;
                }
                rest += n as u64;
            }
            ensure!(rest == 0 || !matches!(item.part, Part::Data | Part::Media), "{rest} bytes after the archive's end");
            Ok(())
        })();
        let digest = checked.and_then(|()| reader.check(stored));
        match digest {
            Ok(()) => println!("size and sha256: ok"),
            Err(e) => {
                failed += 1;
                println!("FAILED: {e:#}");
            }
        }
    }
    if let Some(mut list) = list {
        list.flush()?;
    }
    if let Some(path) = &args.list {
        let mut sha = Sha256::new();
        io::copy(&mut std::fs::File::open(path)?, &mut sha)?;
        println!("listing sha256 {}", hex::encode(sha.finalize()));
    }
    println!();
    ensure!(failed == 0, "{failed} part(s) did not check");
    println!("all parts checked");
    Ok(())
}
