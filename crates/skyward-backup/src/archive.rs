//! A folder's files as an archive, and back: the data partition's files
//! for a backup, each with what the system gave it beyond its contents.
//! That is its owner, permissions and times, its SELinux label and its
//! other extended attributes, the project its storage is counted in and,
//! for a folder, whether a key of its own begins there. Only the system can
//! make such a folder, so one gone is not made again.

use crate::prune;
use anyhow::{bail, ensure, Context, Result};
use skyward_files::Cancelled;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tar::{Archive, Builder, EntryType, Header};

/// How the archive's extended headers name what a tar header leaves out.
const XATTR: &str = "SCHILY.xattr.";
const PROJECT: &str = "SKYWARD.project";
const INHERITS: &str = "SKYWARD.project-inherit";
const KEY_ROOT: &str = "SKYWARD.key-root";
/// How a file the kernel checked with fs-verity was checked: its hash
/// algorithm, the log of its block size and its salt, in hex; and the
/// signature it was enabled with, where it had one. The same check is
/// turned on again for the file put back, which then measures as it did.
/// A recovery that does not know these leaves them be.
const VERITY: &str = "SKYWARD.verity";
const VERITY_SIGNATURE: &str = "SKYWARD.verity-signature";
const MTIME: &str = "mtime";

/// Paths in a folder left out of its archive and left alone when an
/// archive is unpacked into it, each from the folder, a `*` in it standing
/// for any one name; paths inside those that are taken all the same; and
/// what a rule of the caller's leaves out besides.
pub struct Skipped {
    paths: Vec<Vec<String>>,
    kept: Vec<Vec<String>>,
    also: Option<Rule>,
}

/// A rule of the caller's: whether an entry is left out, by where it is
/// from the folder.
type Rule = Box<dyn Fn(&Path) -> bool>;

/// A path as the names it goes through.
pub(crate) fn names(path: &str) -> Vec<String> {
    path.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Whether `names` are what `pattern` names, one for one.
pub(crate) fn named(pattern: &[String], names: &[&str]) -> bool {
    pattern.len() == names.len() && pattern.iter().zip(names).all(|(want, name)| want == "*" || want == name)
}

impl Skipped {
    pub fn new(paths: &[String]) -> Skipped {
        Skipped { paths: paths.iter().map(|p| names(p)).collect(), kept: Vec::new(), also: None }
    }

    /// Taking `kept` all the same, each a path inside what is skipped, with
    /// all it holds: the folders on the way to it are gone through, and
    /// what else they hold stays skipped.
    pub fn but(mut self, kept: &[String]) -> Skipped {
        self.kept.extend(kept.iter().map(|p| names(p)));
        self
    }

    /// Leaving out what `also` says besides, by where each entry is from
    /// the folder.
    pub fn and(mut self, also: impl Fn(&Path) -> bool + 'static) -> Skipped {
        self.also = Some(Box::new(also));
        self
    }

    /// Whether `rel`, a `folder` or not, is left out: skipped or inside
    /// what is, and neither kept nor a folder on the way to what is kept;
    /// or left out by the caller's rule. Only a folder can hold what is
    /// kept: a file, a link or anything else where the way to it goes is
    /// left out with the rest, as a file right in internal storage is left
    /// out of the data partition's part, which only a backup of internal
    /// storage holds.
    pub(crate) fn leaves(&self, rel: &Path, folder: bool) -> bool {
        if self.also.as_ref().is_some_and(|also| also(rel)) {
            return true;
        }
        let names: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap_or_default()).collect();
        let within = |patterns: &[Vec<String>]| (1..=names.len()).any(|n| patterns.iter().any(|p| named(p, &names[..n])));
        let on_the_way = folder && self.kept.iter().any(|p| p.len() > names.len() && named(&p[..names.len()], &names));
        within(&self.paths) && !within(&self.kept) && !on_the_way
    }

    /// Whether `rel` is left out only for not being a folder: as a folder
    /// it would be on the way to what is kept.
    pub(crate) fn leaves_only_as_other(&self, rel: &Path) -> bool {
        self.leaves(rel, false) && !self.leaves(rel, true)
    }
}

impl Skipped {
    /// Whether something inside `rel`, a folder not itself left out, may
    /// be: a path left out goes deeper than it, or it is inside one and on
    /// the way to what is kept.
    pub(crate) fn leaves_inside(&self, rel: &Path) -> bool {
        let names: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap_or_default()).collect();
        let deeper = self.paths.iter().any(|p| p.len() > names.len() && named(&p[..names.len()], &names));
        let inside = |patterns: &[Vec<String>]| (1..=names.len()).any(|n| patterns.iter().any(|p| named(p, &names[..n])));
        // Inside what is left out, but not inside what is taken all the same
        // there, where nothing is left.
        deeper || (inside(&self.paths) && !inside(&self.kept))
    }
}

/// What erasing found and took away: entries, and the bytes of the files.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Cleared {
    pub entries: u64,
    pub bytes: u64,
}

impl std::ops::AddAssign for Cleared {
    fn add_assign(&mut self, more: Cleared) {
        self.entries += more.entries;
        self.bytes += more.bytes;
    }
}

/// Erase what the folder at `root` holds but for what `left` leaves:
/// a folder something is left in stays and is emptied of the rest, and so
/// do the folders a key of their own begins in, which only the system
/// makes, and those `kept` names, as the system made them; what is mounted
/// inside, another filesystem or a part of the same one bound there,
/// stays. Each entry goes on its own, the deepest first, a folder once it
/// is empty: what is left deep inside a folder keeps it. Tells each entry
/// taken away.
pub fn clear(root: &Path, left: &Skipped, kept: &[&str], tell: &mut dyn FnMut(&Path)) -> Result<Cleared> {
    clear_with(root, left, kept, &prune::Kernel, tell)
}

/// [`clear`], the kernel's answers about mounts and keys given by `bounds`.
pub(crate) fn clear_with(root: &Path, left: &Skipped, kept: &[&str], bounds: &dyn prune::Bounds, tell: &mut dyn FnMut(&Path)) -> Result<Cleared> {
    let kept = prune::patterns(kept);
    let rules = prune::Rules::Clear { left, kept: &kept };
    // Counted through first: where anything met cannot be told, nothing
    // goes.
    let mut quiet = |_: &Path| {};
    let mut count = prune::Walk::new(root, bounds, rules, &mut quiet)?;
    let above = count.key(Path::new(""))?;
    count.folder(Path::new(""), above.as_deref())?;
    let mut walk = prune::Walk::new(root, bounds, rules, tell)?.taking(None);
    walk.folder(Path::new(""), above.as_deref())?;
    Ok(walk.done)
}

/// What becomes of what a folder holds that an archive unpacked into it
/// does not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Others {
    /// Taken away, so that the folder holds what the archive does and no
    /// more.
    Removed,
    /// Taken away as the user agreed to once told how much: what was not
    /// counted then is not taken away, and the restore says so.
    Agreed(Agreed),
    /// Left as they are.
    Kept,
}

/// What the user agreed may be taken away, from the folder: what
/// [`Survey::would_take_away`] counted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Agreed(HashSet<PathBuf>);

impl Agreed {
    /// How many entries were agreed to.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `rel` is among them.
    pub fn holds(&self, rel: &Path) -> bool {
        self.0.contains(rel)
    }
}

impl Others {
    fn agreed(&self) -> Option<&HashSet<PathBuf>> {
        match self {
            Others::Agreed(Agreed(paths)) => Some(paths),
            _ => None,
        }
    }
}

/// How many bytes of file contents `pack` would archive, each file with
/// more than one name once, and how many entries there are; stopping when
/// asked to.
pub fn measure(root: &Path, skipped: &Skipped, cancel: &AtomicBool) -> Result<(u64, u64)> {
    fn walk(
        folder: &Path,
        rel: &Path,
        dev: u64,
        skipped: &Skipped,
        cancel: &AtomicBool,
        seen: &mut HashSet<(u64, u64)>,
        sum: &mut (u64, u64),
    ) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        for (name, path, meta) in children(folder)? {
            let rel = rel.join(&name);
            if skipped.leaves(&rel, meta.is_dir()) || meta.file_type().is_socket() || (meta.is_dir() && meta.dev() != dev) {
                continue;
            }
            sum.1 += 1;
            if meta.is_file() && (meta.nlink() == 1 || seen.insert((meta.dev(), meta.ino()))) {
                sum.0 += meta.len();
            } else if meta.is_dir() {
                walk(&path, &rel, dev, skipped, cancel, seen, sum)?;
            }
        }
        Ok(())
    }
    let dev = fs::symlink_metadata(root).with_context(|| format!("look at {}", root.display()))?.dev();
    let mut sum = (0, 0);
    walk(root, Path::new(""), dev, skipped, cancel, &mut HashSet::new(), &mut sum)?;
    Ok(sum)
}

/// The entries of a folder in the order of their names: each name, where it
/// is, and what it is, not following links.
pub(crate) fn children(folder: &Path) -> Result<Vec<(std::ffi::OsString, PathBuf, fs::Metadata)>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(folder).with_context(|| format!("read {}", folder.display()))? {
        let entry = entry.with_context(|| format!("read {}", folder.display()))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).with_context(|| format!("look at {}", path.display()))?;
        out.push((entry.file_name(), path, meta));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Write the files of `root` to `out` as an archive: all but what is
/// `skipped`, sockets, which only the program that made them answers, and
/// what another filesystem mounted inside holds. A folder comes before what
/// it holds. Tells how many bytes of file contents are archived so far.
pub fn pack(root: &Path, skipped: &Skipped, out: impl Write, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<Packed> {
    let mut b = Builder::new(out);
    let meta = fs::symlink_metadata(root).with_context(|| format!("look at {}", root.display()))?;
    let mut packing = Packing { links: HashMap::new(), done: 0, cancel, progress, verity: Vec::new() };
    packing.folder(&mut b, root, Path::new(""), meta.dev(), skipped, key(root)?.as_deref())?;
    b.into_inner().context("finish the archive")?.flush().context("finish the archive")?;
    Ok(Packed { verity: packing.verity })
}

/// What packing found beyond the files: those the kernel checks with
/// fs-verity, by where they are in the archive.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Packed {
    pub verity: Vec<PathBuf>,
}

struct Packing<'a> {
    /// The first path archived of each file with more than one name, by its
    /// device and inode; the others are archived as links to it.
    links: HashMap<(u64, u64), PathBuf>,
    done: u64,
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(u64),
    /// The files archived that the kernel checks with fs-verity.
    verity: Vec<PathBuf>,
}

impl Packing<'_> {
    /// Archive what the folder at `path` holds; `rel` is where it is in the
    /// archive and `above` the key its own entries are encrypted with.
    fn folder<W: Write>(&mut self, b: &mut Builder<W>, path: &Path, rel: &Path, dev: u64, skipped: &Skipped, above: Option<&[u8]>) -> Result<()> {
        for (name, path, meta) in children(path)? {
            let rel = rel.join(&name);
            if skipped.leaves(&rel, meta.is_dir()) || meta.file_type().is_socket() || (meta.is_dir() && meta.dev() != dev) {
                continue;
            }
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Cancelled.into());
            }
            let own = if meta.is_dir() { key(&path)? } else { None };
            if let Err(e) = self.entry(b, &path, &rel, &meta, meta.is_dir() && own.as_deref() != above) {
                // A file stopped partway through comes back as an error of
                // the archive's writing; it was stopped all the same.
                if self.cancel.load(Ordering::Relaxed) {
                    return Err(Cancelled.into());
                }
                return Err(e.context(format!("archive {}", path.display())));
            }
            if meta.is_dir() {
                self.folder(b, &path, &rel, dev, skipped, own.as_deref())?;
            }
        }
        Ok(())
    }

    fn entry<W: Write>(&mut self, b: &mut Builder<W>, path: &Path, rel: &Path, meta: &fs::Metadata, key_root: bool) -> Result<()> {
        let kind = meta.file_type();
        let mut header = Header::new_gnu();
        header.set_mode(meta.mode() & 0o7777);
        header.set_uid(u64::from(meta.uid()));
        header.set_gid(u64::from(meta.gid()));
        header.set_mtime(meta.mtime().max(0) as u64);
        header.set_size(0);
        let mut records = beyond(path, meta)?;
        records.push((MTIME.into(), format!("{}.{:09}", meta.mtime(), meta.mtime_nsec()).into_bytes()));
        if key_root {
            records.push((KEY_ROOT.into(), b"1".to_vec()));
        }
        // A file with a second name is archived as a link to its first,
        // which carries its check.
        let first_name = kind.is_file() && !(meta.nlink() > 1 && self.links.contains_key(&(meta.dev(), meta.ino())));
        let file = if first_name { Some(File::open(path)?) } else { None };
        if let Some(verity) = file.as_ref().map(verity_of).transpose()?.flatten() {
            records.push((VERITY.into(), verity.how.into_bytes()));
            if let Some(signature) = verity.signature {
                records.push((VERITY_SIGNATURE.into(), hex::encode(signature).into_bytes()));
            }
            self.verity.push(rel.to_path_buf());
        }
        b.append_pax_extensions(records.iter().map(|(k, v)| (k.as_str(), v.as_slice())))?;
        if kind.is_dir() {
            header.set_entry_type(EntryType::Directory);
            b.append_data(&mut header, rel, io::empty())?;
        } else if kind.is_symlink() {
            header.set_entry_type(EntryType::Symlink);
            b.append_link(&mut header, rel, fs::read_link(path)?)?;
        } else if kind.is_file() {
            let id = (meta.dev(), meta.ino());
            if let Some(first) = self.links.get(&id).filter(|_| meta.nlink() > 1) {
                header.set_entry_type(EntryType::Link);
                b.append_link(&mut header, rel, first)?;
                return Ok(());
            }
            if meta.nlink() > 1 {
                self.links.insert(id, rel.to_path_buf());
            }
            header.set_entry_type(EntryType::Regular);
            header.set_size(meta.len());
            let file = file.expect("a file's first name is opened");
            let feed = Feed { file, left: meta.len(), done: &mut self.done, cancel: self.cancel, progress: &mut *self.progress };
            b.append_data(&mut header, rel, feed)?;
        } else {
            header.set_entry_type(match kind {
                k if k.is_char_device() => EntryType::Char,
                k if k.is_block_device() => EntryType::Block,
                _ => EntryType::Fifo,
            });
            header.set_device_major(major(meta.rdev()))?;
            header.set_device_minor(minor(meta.rdev()))?;
            b.append_data(&mut header, rel, io::empty())?;
        }
        Ok(())
    }
}

/// A file's contents as the archive takes them: as many bytes as it held
/// when it was looked at, telling the bytes archived so far, and stopping
/// when asked to.
struct Feed<'a> {
    file: File,
    left: u64,
    done: &'a mut u64,
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(u64),
}

impl Read for Feed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other(Cancelled));
        }
        if self.left == 0 {
            return Ok(0);
        }
        let want = buf.len().min(self.left as usize);
        let n = self.file.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "the file got shorter while it was archived"));
        }
        self.left -= n as u64;
        *self.done += n as u64;
        (self.progress)(*self.done);
        Ok(n)
    }
}

/// What unpacking left out: the folders a key of their own began in that
/// are gone, with what the archive held in them; only the system makes
/// such a folder, for a user it knows. And what is left to do once all
/// that was read is known to be the backup's: see [`Unpacked::finish`].
#[derive(Debug, Default)]
pub struct Unpacked {
    pub unmade: Vec<PathBuf>,
    /// The files put back without the fs-verity check they were archived
    /// with, the filesystem not taking it, with why.
    pub verity_lost: Vec<(PathBuf, String)>,
    /// Second names left out, the file they are another name of being
    /// left out.
    pub links_left: u64,
    /// The entries left out as the user chose, each a failure of its own:
    /// what the phone has there stays, and is not taken away.
    pub left: Vec<Left>,
    /// What was taken away as unpacking went: what folders in the place of
    /// which the archive put a file held.
    pub taken: Cleared,
    /// Entries an archive made before held where only a folder is taken
    /// now, such as a file right in internal storage in the data
    /// partition's part: not written, what the phone has there staying as
    /// it is.
    pub apart: Vec<PathBuf>,
    /// What was put back, from the folder.
    held: HashSet<PathBuf>,
    /// The folders put back with their times, which go last.
    folders: Vec<(PathBuf, (i64, u32))>,
    /// What becomes of what the folder holds that the archive does not.
    others: Others,
}

impl Default for Others {
    /// Nothing is taken away but as asked.
    fn default() -> Others {
        Others::Kept
    }
}

impl Unpacked {
    /// Once all the archive held is put back and what was read is known to
    /// be the backup's, its digest checked: where others are taken away,
    /// take away what the folder at `root` holds that the archive does
    /// not, but for what is `skipped`, what was left out as the user
    /// chose, what is mounted inside and the folders a key of their own
    /// begins in, each entry on its own, the deepest first, a folder once
    /// it is empty; then give the folders put back their times, their
    /// contents having changed them, the deepest first. Where the user
    /// agreed to what goes, and more would go now, nothing is taken away:
    /// the restore stops, saying so. A restore whose backup did not read
    /// back as stored does none of it, and takes nothing away. Gives what
    /// was taken away.
    pub fn finish(&self, root: &Path, skipped: &Skipped) -> Result<Cleared> {
        self.finish_with(root, skipped, &prune::Kernel)
    }

    pub(crate) fn finish_with(&self, root: &Path, skipped: &Skipped, bounds: &dyn prune::Bounds) -> Result<Cleared> {
        let mut taken = Cleared::default();
        if self.others != Others::Kept {
            let left: Vec<&Path> = self.left.iter().map(|l| l.rel.as_path()).collect();
            let rules = || prune::Rules::Restore { held: &self.held, skipped, left: &left };
            let mut quiet = |_: &Path| {};
            let mut count = prune::Walk::new(root, bounds, rules(), &mut quiet)?;
            let above = count.key(Path::new(""))?;
            count.folder(Path::new(""), above.as_deref())?;
            if let Some(agreed) = self.others.agreed() {
                let mut more: Vec<&PathBuf> = count.found.iter().filter(|p| !agreed.contains(*p)).collect();
                more.sort();
                if let Some(first) = more.first() {
                    bail!(
                        "{} holds {} entries that were not counted when taking away what the backup does not hold was agreed to, the first {}; nothing was taken away: restore again to be told anew",
                        root.display(),
                        more.len(),
                        root.join(first).display()
                    );
                }
            }
            let mut quiet = |_: &Path| {};
            let mut take = prune::Walk::new(root, bounds, rules(), &mut quiet)?.taking(self.others.agreed());
            take.folder(Path::new(""), above.as_deref())?;
            taken = take.done;
        }
        for (rel, mtime) in self.folders.iter().rev() {
            let path = root.join(rel);
            times(&path, *mtime).with_context(|| format!("give {} its times", path.display()))?;
        }
        Ok(taken)
    }
}

/// What an entry's extended header held.
#[derive(Default)]
struct Records {
    xattrs: Vec<(String, Vec<u8>)>,
    project: Option<u32>,
    inherits: bool,
    key_root: bool,
    mtime: Option<(i64, u32)>,
    verity: Option<String>,
    verity_signature: Option<Vec<u8>>,
    /// The keys of records this recovery does not know, which it leaves
    /// be.
    unknown: Vec<String>,
}

/// What an archive's entry is, of what a backup is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Folder,
    File,
    Symlink,
    /// A file's second name.
    Hardlink,
    Char,
    Block,
    Fifo,
}

impl Kind {
    /// The kind a header names; none for one a backup is not made of.
    fn of(kind: EntryType) -> Option<Kind> {
        Some(match kind {
            EntryType::Directory => Kind::Folder,
            EntryType::Regular => Kind::File,
            EntryType::Symlink => Kind::Symlink,
            EntryType::Link => Kind::Hardlink,
            EntryType::Char => Kind::Char,
            EntryType::Block => Kind::Block,
            EntryType::Fifo => Kind::Fifo,
            _ => return None,
        })
    }
}

/// An entry read and checked: where it goes in the folder, what it is,
/// and all its headers hold of it.
#[derive(Debug)]
pub struct Checked {
    pub rel: PathBuf,
    pub kind: Kind,
    /// The bytes a file holds.
    pub size: u64,
    pub mode: u32,
    pub uid: u64,
    pub gid: u64,
    /// The time it changed, to the nanosecond where the extended header
    /// gives it.
    pub mtime: (i64, u32),
    /// Where a link points, or what a second name is another name of.
    pub link: Option<PathBuf>,
    /// A device's numbers.
    pub device: Option<(u32, u32)>,
    /// Its extended header's records, in their order.
    pub pax: Vec<(String, Vec<u8>)>,
}

/// What reading an archive through and checking each entry found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub entries: u64,
    pub folders: u64,
    pub files: u64,
    pub symlinks: u64,
    pub hardlinks: u64,
    /// Character and block devices, and pipes.
    pub specials: u64,
    /// The bytes the files hold.
    pub bytes: u64,
    /// The folders a key of their own begins in.
    pub key_roots: u64,
    /// The extended attributes, the SELinux labels among them.
    pub xattrs: u64,
    /// The files archived with their fs-verity check, by where they are.
    pub verity: Vec<PathBuf>,
    /// The keys of records this recovery does not know, with how many
    /// entries hold each.
    pub unknown: BTreeMap<String, u64>,
}

/// Checks the entries of an archive as it is read, each against what came
/// before it: an archive of a folder that unpacking puts back whole,
/// nothing of it refused partway through.
#[derive(Default)]
struct Checker {
    folders: HashSet<PathBuf>,
    files: HashSet<PathBuf>,
    report: Report,
}

impl Checker {
    /// Check `entry`, read up to its contents: that it goes inside the
    /// folder, after the folder it is in; is of a kind a backup is made
    /// of; that each number in its header reads; that every record of its
    /// extended header reads, each this recovery knows as what it holds,
    /// and fits what the entry is; that a link points somewhere, and a
    /// second name is one of a file before it.
    fn entry(&mut self, entry: &mut tar::Entry<impl Read>) -> Result<(Checked, Records)> {
        let rel = entry.path().context("read the archive")?.into_owned();
        ensure!(
            rel.components().next().is_some() && rel.components().all(|c| matches!(c, Component::Normal(_))),
            "the archive names {} outside its folder",
            rel.display()
        );
        let checked = (|| -> Result<(Checked, Records)> {
            let header = entry.header();
            let kind = Kind::of(header.entry_type()).with_context(|| format!("it is a {:?}, which no backup holds", header.entry_type()))?;
            let (mode, uid, gid, mtime) = (header.mode()?, header.uid()?, header.gid()?, header.mtime()?);
            let device = match kind {
                Kind::Char | Kind::Block => {
                    let (major, minor) = (header.device_major()?, header.device_minor()?);
                    Some((major.context("it has no device number")?, minor.context("it has no device number")?))
                }
                _ => None,
            };
            let size = entry.size();
            ensure!(kind == Kind::File || size == 0, "a {kind:?} holds {size} bytes");
            let link = match kind {
                Kind::Symlink | Kind::Hardlink => {
                    let link = entry.link_name().context("read where it points")?.context("it points nowhere")?.into_owned();
                    ensure!(!link.as_os_str().is_empty(), "it points nowhere");
                    Some(link)
                }
                _ => None,
            };
            if let (Kind::Hardlink, Some(first)) = (kind, &link) {
                ensure!(
                    first.components().all(|c| matches!(c, Component::Normal(_))) && self.files.contains(first),
                    "it is another name of {}, which is not a file the archive holds before it",
                    first.display()
                );
            }
            let records = records(entry)?;
            ensure!(!records.key_root || kind == Kind::Folder, "a {kind:?} cannot be where a key begins");
            ensure!(records.verity.is_none() && records.verity_signature.is_none() || kind == Kind::File, "a {kind:?} has no fs-verity check");
            ensure!(records.project.is_none() && !records.inherits || matches!(kind, Kind::File | Kind::Folder), "a {kind:?} is counted in no project");
            let pax = match entry.pax_extensions()? {
                Some(extensions) => extensions
                    .map(|e| e.map(|e| (String::from_utf8_lossy(e.key_bytes()).into_owned(), e.value_bytes().to_vec())))
                    .collect::<std::io::Result<Vec<_>>>()?,
                None => Vec::new(),
            };
            let mtime = records.mtime.unwrap_or((mtime as i64, 0));
            Ok((Checked { rel: rel.clone(), kind, size, mode, uid, gid, mtime, link, device, pax }, records))
        })()
        .with_context(|| format!("read what the archive holds of {}", rel.display()))?;
        if let Some(parent) = rel.parent().filter(|p| !p.as_os_str().is_empty()) {
            ensure!(self.folders.contains(parent), "the archive holds {} before the folder it is in", rel.display());
        }
        let (c, records) = &checked;
        let r = &mut self.report;
        r.entries += 1;
        match c.kind {
            Kind::Folder => {
                r.folders += 1;
                self.folders.insert(c.rel.clone());
            }
            Kind::File => {
                r.files += 1;
                r.bytes += c.size;
                self.files.insert(c.rel.clone());
            }
            Kind::Symlink => r.symlinks += 1,
            Kind::Hardlink => r.hardlinks += 1,
            Kind::Char | Kind::Block | Kind::Fifo => r.specials += 1,
        }
        r.key_roots += u64::from(records.key_root);
        r.xattrs += records.xattrs.len() as u64;
        if records.verity.is_some() {
            r.verity.push(c.rel.clone());
        }
        for key in &records.unknown {
            *r.unknown.entry(key.clone()).or_default() += 1;
        }
        Ok(checked)
    }
}

/// Read what follows an archive's last entry: the end of an archive, a
/// block of zeros after the one that ended its entries, and nothing else.
fn ends(mut rest: impl Read) -> Result<()> {
    let mut buf = vec![0u8; 64 << 10];
    let mut zeros = 0u64;
    loop {
        let n = rest.read(&mut buf).context("read the end of the archive")?;
        if n == 0 {
            break;
        }
        ensure!(buf[..n].iter().all(|b| *b == 0), "the archive holds more after its end");
        zeros += n as u64;
    }
    ensure!(zeros >= 512 && zeros.is_multiple_of(512), "the archive does not end as an archive ends: {zeros} bytes of zeros after its last entry");
    Ok(())
}

/// Read the archive from `input` through, writing nothing, and check every
/// entry it holds and its end, as [`Checker`] checks them; `each` is given
/// each entry checked, with its contents to read where it is a file.
/// Tells each entry read.
pub fn read_through(
    input: impl Read,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(),
    each: &mut dyn FnMut(&Checked, &mut dyn Read) -> Result<()>,
) -> Result<Report> {
    let mut archive = Archive::new(input);
    let mut checker = Checker::default();
    for entry in archive.entries().context("read the archive")? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let mut entry = entry.context("read the archive")?;
        progress();
        let (checked, _) = checker.entry(&mut entry)?;
        each(&checked, &mut entry)?;
    }
    ends(archive.into_inner())?;
    Ok(checker.report)
}

/// Check the archive from `input` through as [`read_through`] does, with
/// nothing more done with its entries: a backup's check once its files
/// are written, which says it reads back whole, but not that a phone it
/// is restored to takes it.
pub fn validate(input: impl Read, cancel: &AtomicBool, progress: &mut dyn FnMut()) -> Result<Report> {
    read_through(input, cancel, progress, &mut |_, _| Ok(()))
}

/// An entry a restore could not put back for a reason of its own, the
/// archive itself reading on past it: what the user is asked about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Where it goes, from the folder.
    pub rel: PathBuf,
    /// It is a folder: leaving it out leaves out all it holds.
    pub folder: bool,
    /// What failed and the system's error, without the entry's path: the
    /// failures that share it are the similar ones.
    pub similar: String,
    /// What failed, in full.
    pub why: String,
    /// What the phone had there was already changed when it failed, so it
    /// is not as it was.
    pub changed: bool,
}

/// What to do about an entry that could not be put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Leave it out, and what it holds, with what the phone has there.
    Skip,
    /// The same, and the same for each later failure similar to it, without
    /// asking again.
    SkipSimilar,
    /// Stop the restore here.
    Abort,
}

/// Wait for the user's answer about an entry, as long as it takes. With
/// the side that answers gone, as when the screen lets the restore go,
/// there is none to wait for: the restore stops.
pub fn answer_from(heard: &std::sync::mpsc::Receiver<Decision>) -> Decision {
    heard.recv().unwrap_or(Decision::Abort)
}

/// An entry left out as the user chose, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub rel: PathBuf,
    pub folder: bool,
    pub why: String,
    /// What the phone had there was changed before the failure.
    pub changed: bool,
    /// Entries inside a folder left out, left out with it.
    pub inside: u64,
}

/// The restore was stopped as the user chose, at an entry it could not put
/// back.
#[derive(Debug)]
pub struct Aborted;

impl std::fmt::Display for Aborted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stopped as asked, at an entry that could not be restored")
    }
}

impl std::error::Error for Aborted {}

/// A read of the archive's own bytes failed: the archive cannot be read on
/// past it, whatever the error.
#[derive(Debug)]
struct ArchiveRead;

impl std::fmt::Display for ArchiveRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "read it from the archive")
    }
}

/// The errors of a filesystem that are not one entry's: the storage, the
/// room, the keys, the filesystem itself. Writing on would meet them again
/// or make things worse, so a restore stops on them.
const WHOLE: [i32; 16] = [
    libc::EIO,
    libc::ENOSPC,
    libc::EROFS,
    libc::EDQUOT,
    libc::ENOKEY,
    libc::EKEYEXPIRED,
    libc::EKEYREVOKED,
    libc::EKEYREJECTED,
    libc::ENOMEM,
    libc::EUCLEAN,
    libc::ENODEV,
    libc::ENXIO,
    libc::EBADF,
    libc::ESTALE,
    libc::ESHUTDOWN,
    libc::ENOTCONN,
];

/// What a failure to put back the entry at `path` is similar by, where it is
/// one entry's own: what was being done and the system's error. None for
/// one a restore stops on: a read of the archive, an error of the storage,
/// the room, the keys or the filesystem, or one that is no system error at
/// all, which the archive's check would have caught.
fn local(e: &anyhow::Error, path: &Path) -> Option<String> {
    if e.downcast_ref::<ArchiveRead>().is_some() || e.downcast_ref::<Cancelled>().is_some() {
        return None;
    }
    let mut what = None;
    let mut errno = None;
    for cause in e.chain() {
        if let Some(io) = cause.downcast_ref::<io::Error>() {
            errno = io.raw_os_error();
            break;
        }
        what = Some(cause.to_string());
    }
    let errno = errno?;
    if WHOLE.contains(&errno) {
        return None;
    }
    let what = what.unwrap_or_default().replace(&path.display().to_string(), "…");
    Some(format!("{what}: {}", io::Error::from_raw_os_error(errno)))
}

/// Put what the archive from `input` holds into `root`, but for what is
/// `skipped`: each entry as it was archived, with all it had beyond its
/// contents, a folder that is there already kept as it is. Each entry
/// takes the place of what the phone has there only once it is whole, so
/// one that fails leaves that as it was, where it can: `decide` is asked
/// what to do about it, where the failure is the entry's own. A failure of
/// the archive, the storage or the filesystem stops the restore. What the
/// folder holds that the archive does not is taken away, where it is to
/// be, as `others` says, only by [`Unpacked::finish`], once what was read
/// is known to be the backup's, and never what was left out; but for a
/// folder the archive puts a file or a link in the place of, which goes
/// as the file takes its place, only where all it holds may go, as
/// [`Unpacked::finish`] would take it, and only empty where others stay.
/// What the entry is made as until it takes its place has a name of its
/// own beside it, which nothing there had. Tells how many bytes of file
/// contents are written so far.
pub fn unpack(
    input: impl Read,
    root: &Path,
    skipped: &Skipped,
    others: Others,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    decide: &mut dyn FnMut(&Failure) -> Decision,
) -> Result<Unpacked> {
    unpack_with(input, root, skipped, others, &prune::Kernel, cancel, progress, decide)
}

/// [`unpack`], the kernel's answers about mounts and keys given by
/// `bounds`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn unpack_with(
    input: impl Read,
    root: &Path,
    skipped: &Skipped,
    others: Others,
    bounds: &dyn prune::Bounds,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    decide: &mut dyn FnMut(&Failure) -> Decision,
) -> Result<Unpacked> {
    let mut archive = Archive::new(input);
    let mut taken = Cleared::default();
    let mut held: HashSet<PathBuf> = HashSet::new();
    let mut folders: Vec<(PathBuf, (i64, u32))> = Vec::new();
    let mut unpacked = Unpacked::default();
    let mut verity_lost = Vec::new();
    let mut similar_left: HashSet<String> = HashSet::new();
    let mut done = 0u64;
    for entry in archive.entries().context("read the archive")? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let mut entry = entry.context("read the archive")?;
        let rel = entry.path().context("read the archive")?.into_owned();
        ensure!(rel.components().all(|c| matches!(c, Component::Normal(_))), "the archive names {} outside its folder", rel.display());
        let folder = entry.header().entry_type() == EntryType::Directory;
        if skipped.leaves(&rel, folder) || unpacked.unmade.iter().any(|u| rel.starts_with(u)) {
            // An archive made before such entries were left out of it
            // holds them still; they are not written, and the restore
            // says so.
            if skipped.leaves_only_as_other(&rel) {
                unpacked.apart.push(rel);
            }
            continue;
        }
        // What a folder left out held is left out with it.
        if let Some(left) = unpacked.left.iter_mut().find(|l| l.folder && rel.starts_with(&l.rel)) {
            left.inside += 1;
            continue;
        }
        // A second name of a file left out is left out with it, rather than
        // made a name of what the phone has there.
        if entry.header().entry_type() == EntryType::Link
            && let Some(first) = entry.link_name().context("read the archive")?
            && !held.contains(first.as_ref())
        {
            unpacked.links_left += 1;
            if let Some(why) = unpacked.left.iter().find(|l| l.rel == first.as_ref()).map(|l| l.why.clone()) {
                unpacked.left.push(Left { rel: rel.clone(), folder: false, why: format!("another name of {}, which was left out: {why}", first.display()), changed: false, inside: 0 });
            }
            continue;
        }
        let records = records(&mut entry).with_context(|| format!("read what the archive holds of {}", rel.display()))?;
        let header = entry.header().clone();
        let path = root.join(&rel);
        let mtime = records.mtime.unwrap_or((header.mtime()? as i64, 0));
        let kind = header.entry_type();
        // What is made beside the entry until it takes its place, a file's
        // contents, a link, a pipe or device, by a name nothing had there.
        let temp: std::cell::RefCell<Option<PathBuf>> = std::cell::RefCell::new(None);
        // What the phone had there was changed, or a folder made afresh.
        let changed = Cell::new(false);
        let made_folder = Cell::new(false);
        let made = (|| -> Result<bool> {
            let made_beside = |make: &mut dyn FnMut(&Path) -> io::Result<()>| -> Result<PathBuf> {
                let at = beside(&path, make)?;
                *temp.borrow_mut() = Some(at.clone());
                Ok(at)
            };
            let at = match kind {
                EntryType::Directory => {
                    match fs::symlink_metadata(&path) {
                        // A folder where a filesystem is mounted, another
                        // or a part of the same one bound there, is not
                        // the folder's own: nothing is written into it, nor
                        // given the archive's owner or labels, and what the
                        // archive holds of it is left out with it.
                        Ok(there) if there.is_dir() => {
                            let up = fs::symlink_metadata(path.parent().context("it has no folder")?).context("look at the folder it is in")?;
                            if there.dev() != up.dev() || bounds.mount_root(&path)? {
                                return Err(anyhow::Error::new(io::Error::from_raw_os_error(libc::EBUSY))
                                    .context("a filesystem is mounted at the folder there; nothing is written into it"));
                            }
                        }
                        // What is there and is no folder is this part's to
                        // replace only where the rules take it as what it
                        // is: a file or link where the part has a folder on
                        // the way to what it keeps, as right in internal
                        // storage where the data partition's part has a
                        // user's folder, is another part's, and stays; what
                        // the archive holds of the folder is left out with
                        // it.
                        Ok(_) if skipped.leaves_only_as_other(&rel) => {
                            return Err(anyhow::Error::new(io::Error::from_raw_os_error(libc::ENOTDIR))
                                .context("what is there is no folder, and is not this part's to take away"));
                        }
                        // A folder a key of its own begins in is not made
                        // here but by the system: what the phone has in its
                        // place is not taken away for a folder that does not
                        // come. A mirror takes it away once the backup is
                        // known whole, as it does all the backup does not
                        // hold; a merge leaves it.
                        Ok(_) if records.key_root => return Ok(false),
                        Ok(_) => {
                            changed.set(true);
                            fs::remove_file(&path).context("take away what is there")?
                        }
                        Err(e) if e.kind() == ErrorKind::NotFound => {}
                        Err(e) => return Err(e).context("look at it"),
                    }
                    if !path.exists() {
                        if records.key_root {
                            return Ok(false);
                        }
                        fs::create_dir(&path).context("make it")?;
                        made_folder.set(true);
                    } else {
                        // Its owner, permissions and labels change in turn.
                        changed.set(true);
                    }
                    give(&path, &header, &records, false)?;
                    folders.push((rel.clone(), mtime));
                    return Ok(true);
                }
                EntryType::Regular => {
                    let mut made = None;
                    let at = made_beside(&mut |at| {
                        made = Some(OpenOptions::new().write(true).create_new(true).mode(0o600).open(at)?);
                        Ok(())
                    })?;
                    let mut file = made.expect("made it");
                    let mut buf = vec![0u8; 1 << 20];
                    let size = entry.size();
                    let mut written = 0u64;
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            drop(file);
                            fs::remove_file(&at).context("take away the part written")?;
                            return Err(Cancelled.into());
                        }
                        let n = entry.read(&mut buf).map_err(|e| anyhow::Error::new(e).context(ArchiveRead))?;
                        if n == 0 {
                            break;
                        }
                        file.write_all(&buf[..n]).context("write it")?;
                        written += n as u64;
                        done += n as u64;
                        progress(done);
                    }
                    // An archive that ends inside a file is no file to put in
                    // place: tar gives what is left as its end.
                    if written != size {
                        let short = io::Error::new(ErrorKind::UnexpectedEof, format!("the archive ends {written} bytes into its {size}"));
                        return Err(anyhow::Error::new(short).context(ArchiveRead));
                    }
                    file.sync_all().context("write it")?;
                    drop(file);
                    if let Some(how) = &records.verity
                        && let Err(e) = enable_verity(&at, how, records.verity_signature.as_deref())
                    {
                        verity_lost.push((rel.clone(), format!("{e:#}")));
                    }
                    give(&at, &header, &records, false)?;
                    times(&at, mtime)?;
                    at
                }
                EntryType::Symlink => {
                    let target = entry.link_name().context("read where it points")?.context("it points nowhere")?.into_owned();
                    let at = made_beside(&mut |at| std::os::unix::fs::symlink(&target, at))?;
                    give(&at, &header, &records, true)?;
                    times(&at, mtime)?;
                    at
                }
                EntryType::Link => {
                    let first = entry.link_name().context("read what it is another name of")?.context("it names no file")?.into_owned();
                    made_beside(&mut |at| fs::hard_link(root.join(&first), at))?
                }
                EntryType::Char | EntryType::Block | EntryType::Fifo => {
                    let mode = (header.mode()? & 0o7777) as libc::mode_t;
                    let dev = match kind {
                        EntryType::Fifo => 0,
                        _ => libc::makedev(header.device_major()?.unwrap_or(0) as _, header.device_minor()?.unwrap_or(0) as _),
                    };
                    let at = made_beside(&mut |at| {
                        let c = cstr(at).map_err(|e| io::Error::new(ErrorKind::InvalidInput, format!("{e:#}")))?;
                        let made = match kind {
                            EntryType::Fifo => unsafe { libc::mkfifo(c.as_ptr(), mode) },
                            kind => {
                                let kind = if kind == EntryType::Char { libc::S_IFCHR } else { libc::S_IFBLK };
                                unsafe { libc::mknod(c.as_ptr(), kind | mode, dev) }
                            }
                        };
                        if made != 0 {
                            return Err(io::Error::last_os_error());
                        }
                        Ok(())
                    })?;
                    give(&at, &header, &records, false)?;
                    times(&at, mtime)?;
                    at
                }
                other => bail!("the archive holds a {other:?} there"),
            };
            // Whole beside it, the entry takes the place of what is there: a
            // folder of the same name goes first, which cannot be done in
            // one step, and only where all it holds may go.
            if let Ok(there) = fs::symlink_metadata(&path)
                && there.is_dir()
            {
                let left: Vec<&Path> = unpacked.left.iter().map(|l| l.rel.as_path()).collect();
                let rules = prune::Rules::Restore { held: &held, skipped, left: &left };
                taken += make_room(root, &rel, &there, rules, &others, bounds, &changed)?;
            }
            fs::rename(&at, &path).context("put it in place")?;
            // Two names of one file already: rename leaves both be.
            match fs::remove_file(&at) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("take away {}", at.display())),
            }
            Ok(true)
        })()
        .with_context(|| format!("restore {}", path.display()));
        match made {
            Ok(true) => {
                held.insert(rel);
            }
            Ok(false) => unpacked.unmade.push(rel),
            Err(e) => {
                // Nothing of the entry is left behind, whatever came of it:
                // what was made beside it, which is never a folder.
                if let Some(temp) = temp.borrow_mut().take() {
                    let _ = fs::remove_file(temp);
                }
                let Some(similar) = local(&e, &path) else { return Err(e) };
                // A folder made afresh for it, empty yet, goes again.
                if made_folder.get() && fs::remove_dir(&path).is_ok() {
                    changed.set(false);
                }
                let failure = Failure { rel: rel.clone(), folder: kind == EntryType::Directory, similar, why: format!("{e:#}"), changed: changed.get() };
                let decision = match similar_left.contains(&failure.similar) {
                    true => Decision::Skip,
                    false => decide(&failure),
                };
                match decision {
                    Decision::Abort => return Err(e.context(Aborted)),
                    Decision::SkipSimilar => {
                        similar_left.insert(failure.similar.clone());
                    }
                    Decision::Skip => {}
                }
                unpacked.left.push(Left { rel, folder: failure.folder, why: failure.why, changed: failure.changed, inside: 0 });
            }
        }
    }
    unpacked.verity_lost = verity_lost;
    unpacked.held = held;
    unpacked.folders = folders;
    unpacked.taken = taken;
    unpacked.others = others;
    Ok(unpacked)
}

/// The end of the names of what a restore makes beside an entry until it
/// takes its place, and how many other names it tries where that one is
/// taken.
const BESIDE: &str = ".skyward-restore";
const BESIDE_TRIES: u32 = 100;
/// The longest name a folder holds.
const NAME_MAX: usize = 255;

/// Make, by what `make` does, an entry beside `path` under a name nothing
/// has: a dot, the entry's own name and [`BESIDE`], or [`BESIDE`] alone for
/// a long name, then the same with a number after it. What is there under
/// such a name is never taken away: it may be anyone's. Gives the name.
fn beside(path: &Path, make: &mut dyn FnMut(&Path) -> io::Result<()>) -> Result<PathBuf> {
    use std::ffi::OsString;
    let name = path.file_name().context("it has no name")?;
    let mut base = OsString::from(BESIDE);
    if name.len() + BESIDE.len() + 5 <= NAME_MAX {
        base = OsString::from(".");
        base.push(name);
        base.push(BESIDE);
    }
    for n in 0..BESIDE_TRIES {
        let mut try_name = base.clone();
        if n > 0 {
            try_name.push(format!(".{n}"));
        }
        let at = path.with_file_name(try_name);
        match make(&at) {
            Ok(()) => return Ok(at),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("make it"),
        }
    }
    Err(io::Error::from_raw_os_error(libc::EEXIST)).with_context(|| format!("make it beside: {BESIDE_TRIES} names for it are taken"))
}

/// Make room for an entry that is no folder where the folder at `rel` is,
/// `there` what it is: it goes, with all it holds, only where all of it
/// may, as the `rules` a restore takes away by say and as `others`, what
/// the user agreed to among it, allow; where others stay, only empty.
/// Never where a mount begins or a key of its own does. Where the folder
/// stays, nothing of it went, and the entry fails on its own, saying why.
/// Gives what was taken away.
fn make_room(root: &Path, rel: &Path, there: &fs::Metadata, rules: prune::Rules, others: &Others, bounds: &dyn prune::Bounds, changed: &Cell<bool>) -> Result<Cleared> {
    let path = root.join(rel);
    let refuse = |errno: i32, why: String| Err(anyhow::Error::new(io::Error::from_raw_os_error(errno)).context(why));
    let mut quiet = |_: &Path| {};
    let mut count = prune::Walk::new(root, bounds, rules, &mut quiet)?;
    if count.mounted(rel, there)? {
        return refuse(libc::EBUSY, "a filesystem is mounted at the folder there, which is not taken away".into());
    }
    let own = count.key(rel)?;
    if own != count.key(rel.parent().unwrap_or(Path::new("")))? {
        return refuse(libc::EPERM, "a key of its own begins at the folder there, which only the system makes and is not taken away".into());
    }
    if *others == Others::Kept {
        // What the backup does not hold stays: only an empty folder goes.
        return match fs::remove_dir(&path) {
            Ok(()) => {
                changed.set(true);
                Ok(Cleared::default())
            }
            Err(e) => Err(e).context("take away the folder there, which holds what the backup does not and so stays"),
        };
    }
    if !count.folder(rel, own.as_deref())? {
        let kept = count.first_kept.as_ref().map_or_else(|| path.display().to_string(), |k| root.join(k).display().to_string());
        return refuse(libc::ENOTEMPTY, format!("the folder there holds {kept}, which stays, and so does the folder"));
    }
    let agreed = others.agreed();
    if let Some(agreed) = agreed {
        let mut more: Vec<&PathBuf> = count.found.iter().filter(|p| !agreed.contains(*p)).collect();
        more.sort();
        if let Some(first) = more.first() {
            return refuse(libc::ENOTEMPTY, format!("the folder there holds {}, which was not counted when taking away was agreed to, and so stays", root.join(first).display()));
        }
    }
    changed.set(true);
    let mut quiet = |_: &Path| {};
    let mut take = prune::Walk::new(root, bounds, rules, &mut quiet)?.taking(agreed);
    take.folder(rel, own.as_deref())?;
    fs::remove_dir(&path).context("take away the folder there")?;
    Ok(take.done)
}

/// What putting an archive back into a folder takes, as [`survey`] finds
/// it before anything is written.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Survey {
    /// The bytes the folder's filesystem has to find room for: each file
    /// the archive holds, less the one of its name the folder has now,
    /// where that one is smaller. What goes because the archive does not
    /// hold it is not counted off.
    pub growth: u64,
    /// The largest file the archive holds, which is written beside the one
    /// it replaces until it takes its place.
    pub largest: u64,
    /// The folders a key of their own begins in that the archive holds and
    /// the folder has: each must be open to be written into.
    pub key_roots: Vec<PathBuf>,
    /// The files the archive holds that are put back.
    pub files: u64,
    /// What checking every entry of the archive found, those left out
    /// among them.
    pub report: Report,
    /// What the archive puts back, from the folder.
    pub put: HashSet<PathBuf>,
}

/// What mirroring takes away, counted before anything is written: how
/// much, and what, to be agreed to; and the same entries listed, in the
/// order of their paths, to be shown. `listed` and `agreed` are counted in
/// one walk, entry for entry: what is shown is what is agreed to.
#[derive(Debug, Default)]
pub struct Preview {
    pub cleared: Cleared,
    pub agreed: Agreed,
    pub listed: Vec<Gone>,
}

/// An entry mirroring would take away: where, from the folder restored
/// into, what it is, and the bytes of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gone {
    pub rel: PathBuf,
    pub kind: GoneKind,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoneKind {
    File,
    Folder,
    Link,
    Other,
}

impl GoneKind {
    pub fn word(self) -> &'static str {
        match self {
            GoneKind::File => "file",
            GoneKind::Folder => "folder",
            GoneKind::Link => "link",
            GoneKind::Other => "other",
        }
    }
}

/// A path as a person reads it, on one line: printable characters as they
/// are, a backslash doubled, control characters and bytes that are not
/// UTF-8 as `\xNN` (or `\u{..}` for a control character beyond a byte),
/// so that a name of any bytes shows whole and no two names look alike.
pub fn shown_path(rel: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for chunk in rel.as_os_str().as_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                c if c.is_control() && (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
                c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
                c => out.push(c),
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

/// The whole of what mirroring `root` would take away, as the file the
/// user can fetch says it: first the preview it is (`id`, unique to it, as
/// the log names it too), then what it is, then one line an entry, its
/// kind, its bytes and its path from `root`, each as [`shown_path`] shows
/// it.
pub fn preview_list(root: &Path, preview: &Preview, id: &str) -> String {
    let mut out = format!(
        "# preview: {id}\n# Skyward: what mirroring {} takes away, as the user is asked to agree to: {} entries, {} bytes of files. Nothing is written before the user agrees; whether they did is said at the end, once they answered.\n# kind\tbytes\tpath from {}\n",
        root.display(),
        preview.cleared.entries,
        preview.cleared.bytes,
        root.display()
    );
    for g in &preview.listed {
        out.push_str(&format!("{}\t{}\t{}\n", g.kind.word(), g.bytes, shown_path(&g.rel)));
    }
    out
}

/// What became of a preview's whole list (dev8.2): saved, or why not; and
/// where it was not, why a list of an earlier preview may still be where
/// it goes, as it could not be taken away first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListSaved {
    pub saved: std::result::Result<(), String>,
    pub earlier: Option<String>,
}

/// The file written beside the list before it takes the list's place.
fn part_of(at: &Path) -> PathBuf {
    let mut part = at.as_os_str().to_owned();
    part.push(".part");
    PathBuf::from(part)
}

/// Take away the list an earlier preview left at `at`, and what an earlier
/// write left beside it, so that no list is taken for one it is not: Ok
/// where none is left, why not where one may be.
pub fn clear_preview_list(at: &Path) -> std::result::Result<(), String> {
    let mut failed = Vec::new();
    for path in [at.to_path_buf(), part_of(at)] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => failed.push(format!("take away {}: {e}", path.display())),
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
}

/// Save `text`, a preview's whole list naming the preview first, at `at`:
/// any earlier list taken away first, the new one written beside it and
/// then put in its place, so that a reader finds a whole list or none,
/// never part of one. Where it is not saved, what was written beside is
/// taken away too, and the earlier list that may remain is said.
pub fn save_preview_list(at: &Path, text: &str) -> ListSaved {
    let earlier = clear_preview_list(at).err();
    let part = part_of(at);
    let saved = fs::write(&part, text)
        .map_err(|e| format!("write {}: {e}", part.display()))
        .and_then(|()| fs::rename(&part, at).map_err(|e| format!("put {} in place of {}: {e}", part.display(), at.display())));
    match saved {
        Ok(()) => ListSaved { saved: Ok(()), earlier: None },
        Err(why) => {
            let why = match fs::remove_file(&part) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => format!("{why}; then take away {}: {e}", part.display()),
                _ => why,
            };
            ListSaved { saved: Err(why), earlier }
        }
    }
}

/// Say at the end of the list at `at` how the user answered preview `id`,
/// where the list there is that preview's; a list of another is left as
/// it is.
pub fn mark_preview_list(at: &Path, id: &str, answer: &str) -> std::result::Result<(), String> {
    let text = fs::read_to_string(at).map_err(|e| format!("read {}: {e}", at.display()))?;
    if text.lines().next() != Some(format!("# preview: {id}").as_str()) {
        return Err(format!("{} is not the list of preview {id}", at.display()));
    }
    let mut f = fs::OpenOptions::new().append(true).open(at).map_err(|e| format!("open {}: {e}", at.display()))?;
    writeln!(f, "# answer: {answer}").map_err(|e| format!("write {}: {e}", at.display()))
}
impl Survey {
    /// What finishing a restore of it into `root` with others taken away
    /// would take away, but for what is `skipped`, counted the way
    /// [`Unpacked::finish`] takes it, and nothing taken: entries, the bytes
    /// of the files as they read (not the room the filesystem gets back,
    /// which a file with another name kept does not give), and which.
    pub fn would_take_away(&self, root: &Path, skipped: &Skipped) -> Result<Preview> {
        self.would_take_away_with(root, skipped, &prune::Kernel)
    }

    pub(crate) fn would_take_away_with(&self, root: &Path, skipped: &Skipped, bounds: &dyn prune::Bounds) -> Result<Preview> {
        let mut quiet = |_: &Path| {};
        let mut walk = prune::Walk::new(root, bounds, prune::Rules::Restore { held: &self.put, skipped, left: &[] }, &mut quiet)?;
        let above = walk.key(Path::new(""))?;
        walk.folder(Path::new(""), above.as_deref())?;
        let mut listed = walk.listed;
        listed.sort_by(|a, b| a.rel.cmp(&b.rel));
        Ok(Preview { cleared: walk.done, agreed: Agreed(walk.found), listed })
    }
}

/// Read the archive from `input` through, as [`unpack`] would put it into
/// `root` with what is `skipped` left out, writing nothing: check every
/// entry it holds and its end, as [`validate`] does, those left out among
/// them, and see what putting it back takes. An archive that does not
/// check is refused here, before anything is written, not partway through
/// writing it.
pub fn survey(input: impl Read, root: &Path, skipped: &Skipped, cancel: &AtomicBool, progress: &mut dyn FnMut()) -> Result<Survey> {
    let mut archive = Archive::new(input);
    let mut survey = Survey::default();
    let mut checker = Checker::default();
    let mut unmade: Vec<PathBuf> = Vec::new();
    let mut put: HashSet<PathBuf> = HashSet::new();
    for entry in archive.entries().context("read the archive")? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let mut entry = entry.context("read the archive")?;
        progress();
        let (checked, records) = checker.entry(&mut entry)?;
        let rel = checked.rel;
        if skipped.leaves(&rel, checked.kind == Kind::Folder) || unmade.iter().any(|u| rel.starts_with(u)) {
            continue;
        }
        let path = root.join(&rel);
        match checked.kind {
            Kind::Folder => {
                if records.key_root {
                    match fs::symlink_metadata(&path) {
                        Ok(there) if there.is_dir() => survey.key_roots.push(rel.clone()),
                        _ => {
                            unmade.push(rel);
                            continue;
                        }
                    }
                }
            }
            Kind::Hardlink if !checked.link.as_ref().is_some_and(|first| put.contains(first)) => continue,
            Kind::File => {
                let size = checked.size;
                let now = match fs::symlink_metadata(&path) {
                    Ok(there) if there.is_file() => there.len(),
                    Ok(_) => 0,
                    Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => 0,
                    Err(e) => return Err(e).with_context(|| format!("look at {}", path.display())),
                };
                survey.growth += size.saturating_sub(now);
                survey.largest = survey.largest.max(size);
                survey.files += 1;
            }
            _ => {}
        }
        put.insert(rel);
    }
    ends(archive.into_inner())?;
    survey.report = checker.report;
    survey.put = put;
    Ok(survey)
}

/// The records of an entry's extended header, each this recovery knows
/// read as what it holds: one that does not read is refused, not let go.
fn records(entry: &mut tar::Entry<impl Read>) -> Result<Records> {
    let mut r = Records::default();
    let Some(extensions) = entry.pax_extensions()? else { return Ok(r) };
    for ext in extensions {
        let ext = ext?;
        let key = ext.key().context("a record's key is not text")?;
        let value = ext.value_bytes();
        let text = || std::str::from_utf8(value).with_context(|| format!("the record {key} is not text"));
        let one = || -> Result<bool> {
            ensure!(value == b"1", "the record {key} holds {:?}", String::from_utf8_lossy(value));
            Ok(true)
        };
        if let Some(name) = key.strip_prefix(XATTR) {
            ensure!(!name.is_empty() && !name.contains('\0'), "the extended attribute {name:?} cannot be given");
            r.xattrs.push((name.to_string(), value.to_vec()));
        } else if key == PROJECT {
            r.project = Some(text()?.parse().with_context(|| format!("read the project {:?}", String::from_utf8_lossy(value)))?);
        } else if key == INHERITS {
            r.inherits = one()?;
        } else if key == KEY_ROOT {
            r.key_root = one()?;
        } else if key == MTIME {
            r.mtime = Some(time(text()?)?);
        } else if key == VERITY {
            verity_params(text()?)?;
            r.verity = Some(text()?.to_string());
        } else if key == VERITY_SIGNATURE {
            r.verity_signature = Some(hex::decode(value).context("read the fs-verity signature")?);
        } else {
            r.unknown.push(key.to_string());
        }
    }
    Ok(r)
}

/// A time as the extended header writes it: seconds, and nanoseconds after
/// a point.
fn time(text: &str) -> Result<(i64, u32)> {
    let (secs, frac) = text.split_once('.').unwrap_or((text, ""));
    let digits: String = frac.chars().chain(std::iter::repeat('0')).take(9).collect();
    Ok((secs.parse().with_context(|| format!("read the time {text}"))?, digits.parse().with_context(|| format!("read the time {text}"))?))
}

/// Give an entry the owner, permissions and all else the archive held of
/// it. A link has no permissions of its own.
fn give(path: &Path, header: &Header, records: &Records, link: bool) -> Result<()> {
    let (uid, gid) = (header.uid()? as u32, header.gid()? as u32);
    std::os::unix::fs::lchown(path, Some(uid), Some(gid)).context("give it its owner")?;
    if !link {
        fs::set_permissions(path, fs::Permissions::from_mode(header.mode()? & 0o7777)).context("give it its permissions")?;
    }
    for (name, value) in &records.xattrs {
        set_xattr(path, name, value)?;
    }
    if !link && (records.project.is_some() || records.inherits) {
        set_project(path, records.project.unwrap_or(0), records.inherits)?;
    }
    Ok(())
}

/// Give an entry its times, a link its own: the time it changed, and the
/// same as the time it was read.
fn times(path: &Path, (secs, nanos): (i64, u32)) -> Result<()> {
    let c = cstr(path)?;
    let t = libc::timespec { tv_sec: secs as _, tv_nsec: nanos as _ };
    if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [t, t].as_ptr(), libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error()).context("give it its times");
    }
    Ok(())
}

fn cstr(path: &Path) -> Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).with_context(|| format!("{} holds a NUL", path.display()))
}

fn major(rdev: u64) -> u32 {
    ((rdev >> 32) & 0xffff_f000) as u32 | ((rdev >> 8) & 0xfff) as u32
}

fn minor(rdev: u64) -> u32 {
    ((rdev >> 12) & 0xffff_ff00) as u32 | (rdev & 0xff) as u32
}

/// The file's attributes on the filesystem, as the kernel hands them out
/// and takes them.
#[cfg(target_os = "android")]
#[repr(C)]
#[derive(Default)]
struct FsXattr {
    xflags: u32,
    extsize: u32,
    nextents: u32,
    projid: u32,
    cowextsize: u32,
    pad: [u8; 8],
}

#[cfg(target_os = "android")]
const FS_IOC_FSGETXATTR: libc::c_int = 0x801c_581f_u32 as libc::c_int;
#[cfg(target_os = "android")]
const FS_IOC_FSSETXATTR: libc::c_int = 0x401c_5820_u32 as libc::c_int;
/// New entries in a folder with this go in the folder's project.
#[cfg(target_os = "android")]
const FS_XFLAG_PROJINHERIT: u32 = 0x200;
#[cfg(target_os = "android")]
const FS_IOC_GET_ENCRYPTION_POLICY_EX: libc::c_int = 0xc009_6616_u32 as libc::c_int;
/// _IOR('f', 1, long), and the flag of a file fs-verity checks.
#[cfg(target_os = "android")]
const FS_IOC_GETFLAGS: libc::c_int = 0x8008_6601_u32 as libc::c_int;
#[cfg(target_os = "android")]
const FS_VERITY_FL: libc::c_long = 0x0010_0000;
/// _IOW('f', 133, struct fsverity_enable_arg) and
/// _IOWR('f', 135, struct fsverity_read_metadata_arg), with the kinds of
/// what the second reads.
#[cfg(target_os = "android")]
const FS_IOC_ENABLE_VERITY: libc::c_int = 0x4080_6685_u32 as libc::c_int;
#[cfg(target_os = "android")]
const FS_IOC_READ_VERITY_METADATA: libc::c_int = 0xc028_6687_u32 as libc::c_int;
#[cfg(target_os = "android")]
const FS_VERITY_METADATA_TYPE_DESCRIPTOR: u64 = 2;
#[cfg(target_os = "android")]
const FS_VERITY_METADATA_TYPE_SIGNATURE: u64 = 3;

/// The extended attributes of an entry, a link's own, the SELinux label
/// among them, and the project its storage is counted in.
#[cfg(target_os = "android")]
fn beyond(path: &Path, meta: &fs::Metadata) -> Result<Vec<(String, Vec<u8>)>> {
    let c = cstr(path)?;
    let mut out = Vec::new();
    let size = unsafe { libc::llistxattr(c.as_ptr(), std::ptr::null_mut(), 0) };
    if size < 0 {
        return Err(io::Error::last_os_error()).context("list its attributes");
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe { libc::llistxattr(c.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    if size < 0 {
        return Err(io::Error::last_os_error()).context("list its attributes");
    }
    for raw in names[..size as usize].split(|&b| b == 0).filter(|n| !n.is_empty()) {
        let name = std::ffi::CString::new(raw).expect("a name split at NULs holds none");
        let len = unsafe { libc::lgetxattr(c.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
        if len < 0 {
            return Err(io::Error::last_os_error()).with_context(|| format!("read its attribute {name:?}"));
        }
        let mut value = vec![0u8; len as usize];
        let len = unsafe { libc::lgetxattr(c.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
        if len < 0 {
            return Err(io::Error::last_os_error()).with_context(|| format!("read its attribute {name:?}"));
        }
        value.truncate(len as usize);
        out.push((format!("{XATTR}{}", String::from_utf8_lossy(raw)), value));
    }
    if meta.is_file() || meta.is_dir() {
        let fsx = fs_attributes(path)?;
        if fsx.projid != 0 {
            out.push((PROJECT.into(), fsx.projid.to_string().into_bytes()));
        }
        if fsx.xflags & FS_XFLAG_PROJINHERIT != 0 {
            out.push((INHERITS.into(), b"1".to_vec()));
        }
    }
    Ok(out)
}

#[cfg(not(target_os = "android"))]
fn beyond(_path: &Path, _meta: &fs::Metadata) -> Result<Vec<(String, Vec<u8>)>> {
    Ok(Vec::new())
}

/// A file or folder opened only to ask the kernel about it.
#[cfg(target_os = "android")]
fn open_bare(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .with_context(|| format!("open {}", path.display()))
}

#[cfg(target_os = "android")]
fn fs_attributes(path: &Path) -> Result<FsXattr> {
    use std::os::fd::AsRawFd;
    let file = open_bare(path)?;
    let mut fsx = FsXattr::default();
    if unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_FSGETXATTR, &mut fsx) } != 0 {
        let e = io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(libc::ENOTTY | libc::EOPNOTSUPP)) {
            return Ok(FsXattr::default());
        }
        return Err(e).context("read its project");
    }
    Ok(fsx)
}

#[cfg(target_os = "android")]
fn set_project(path: &Path, project: u32, inherits: bool) -> Result<()> {
    use std::os::fd::AsRawFd;
    let file = open_bare(path)?;
    let mut fsx = fs_attributes(path)?;
    fsx.projid = project;
    fsx.xflags = if inherits { fsx.xflags | FS_XFLAG_PROJINHERIT } else { fsx.xflags & !FS_XFLAG_PROJINHERIT };
    if unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_FSSETXATTR, &fsx) } != 0 {
        return Err(io::Error::last_os_error()).context("give it its project");
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn set_project(_path: &Path, _project: u32, _inherits: bool) -> Result<()> {
    unreachable!("only the phone counts storage in projects")
}

/// Give an entry an extended attribute, a link its own. One the filesystem
/// keeps none of is let go.
#[cfg(target_os = "android")]
fn set_xattr(path: &Path, name: &str, value: &[u8]) -> Result<()> {
    let c = cstr(path)?;
    let n = std::ffi::CString::new(name).with_context(|| format!("the attribute {name} holds a NUL"))?;
    if unsafe { libc::lsetxattr(c.as_ptr(), n.as_ptr(), value.as_ptr().cast(), value.len(), 0) } != 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::EOPNOTSUPP) {
            return Ok(());
        }
        return Err(e).with_context(|| format!("give it its attribute {name}"));
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn set_xattr(_path: &Path, _name: &str, _value: &[u8]) -> Result<()> {
    unreachable!("only the phone's archives hold extended attributes")
}

/// How the kernel checks a file with fs-verity, as the archive records it:
/// "<hash algorithm> <log of the block size> <salt in hex>", and the
/// signature the check was enabled with, where there is one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Verity {
    how: String,
    signature: Option<Vec<u8>>,
}

/// Whether the kernel checks the file open as `file` with fs-verity, and
/// how; none for one it does not check, or a filesystem without it.
#[cfg(target_os = "android")]
fn verity_of(file: &File) -> Result<Option<Verity>> {
    use std::os::fd::AsRawFd;
    let mut flags: libc::c_long = 0;
    if unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_GETFLAGS, &mut flags) } != 0 {
        let e = io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(libc::ENOTTY | libc::EOPNOTSUPP | libc::EINVAL)) {
            return Ok(None);
        }
        return Err(e).context("read its flags");
    }
    if flags & FS_VERITY_FL == 0 {
        return Ok(None);
    }
    let read = |kind: u64, buf: &mut [u8]| -> io::Result<usize> {
        // struct fsverity_read_metadata_arg: the kind, the offset, the
        // length, where to, and a reserved word.
        let arg: [u64; 5] = [kind, 0, buf.len() as u64, buf.as_mut_ptr() as u64, 0];
        let n = unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_READ_VERITY_METADATA, arg.as_ptr()) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    };
    // struct fsverity_descriptor: version, hash algorithm, log of the
    // block size, salt size, reserved, data size, root hash, salt.
    let mut descriptor = [0u8; 256];
    let n = read(FS_VERITY_METADATA_TYPE_DESCRIPTOR, &mut descriptor).context("read its fs-verity descriptor")?;
    ensure!(n >= 112, "its fs-verity descriptor is {n} bytes");
    let salt_size = usize::from(descriptor[3]).min(32);
    let how = format!("{} {} {}", descriptor[1], descriptor[2], hex::encode(&descriptor[80..80 + salt_size]));
    let mut signature = vec![0u8; 16 << 10];
    let signature = match read(FS_VERITY_METADATA_TYPE_SIGNATURE, &mut signature) {
        Ok(n) => {
            signature.truncate(n);
            Some(signature)
        }
        Err(e) if e.raw_os_error() == Some(libc::ENODATA) => None,
        Err(e) => return Err(e).context("read its fs-verity signature"),
    };
    Ok(Some(Verity { how, signature }))
}

#[cfg(not(target_os = "android"))]
fn verity_of(_file: &File) -> Result<Option<Verity>> {
    Ok(None)
}

/// Whether the kernel checks the file at `path` with fs-verity, and how,
/// as an archive records it: "<hash algorithm> <log of the block size>
/// <salt in hex>", "signed" after it where it was enabled with a
/// signature; none for one it does not check.
pub fn verity(path: &Path) -> Result<Option<String>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    Ok(verity_of(&file)?.map(|v| match v.signature {
        Some(_) => format!("{} signed", v.how),
        None => v.how,
    }))
}

/// The fs-verity check `how` reads as: its hash algorithm, its block
/// size, and its salt.
fn verity_params(how: &str) -> Result<(u32, u32, Vec<u8>)> {
    let mut words = how.split(' ');
    let (Some(algorithm), Some(log), salt) = (words.next(), words.next(), words.next().unwrap_or("")) else {
        bail!("the fs-verity check {how:?} does not read");
    };
    let algorithm: u32 = algorithm.parse().with_context(|| format!("the fs-verity check {how:?} does not read"))?;
    let log: u32 = log.parse().with_context(|| format!("the fs-verity check {how:?} does not read"))?;
    ensure!((9..=16).contains(&log), "the fs-verity check {how:?} names a block of 2^{log} bytes");
    let salt = hex::decode(salt).with_context(|| format!("the fs-verity check {how:?} does not read"))?;
    ensure!(salt.len() <= 32, "the fs-verity check {how:?} has a salt longer than 32 bytes");
    Ok((algorithm, 1 << log, salt))
}

/// Turn the fs-verity check `how` on for the file at `path`, written and
/// closed: it then measures as the one archived did.
#[cfg(target_os = "android")]
fn enable_verity(path: &Path, how: &str, signature: Option<&[u8]>) -> Result<()> {
    use std::os::fd::AsRawFd;
    let (algorithm, block, salt) = verity_params(how)?;
    let file = File::open(path).context("open it to check it")?;
    let signature = signature.unwrap_or_default();
    // struct fsverity_enable_arg: version, hash algorithm, block size, salt
    // size, salt, signature size, reserved, signature, reserved.
    let mut arg = [0u8; 128];
    arg[0..4].copy_from_slice(&1u32.to_ne_bytes());
    arg[4..8].copy_from_slice(&algorithm.to_ne_bytes());
    arg[8..12].copy_from_slice(&block.to_ne_bytes());
    arg[12..16].copy_from_slice(&(salt.len() as u32).to_ne_bytes());
    arg[16..24].copy_from_slice(&(salt.as_ptr() as u64).to_ne_bytes());
    arg[24..28].copy_from_slice(&(signature.len() as u32).to_ne_bytes());
    arg[32..40].copy_from_slice(&(if signature.is_empty() { 0 } else { signature.as_ptr() as u64 }).to_ne_bytes());
    if unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_ENABLE_VERITY, arg.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error()).context("turn its fs-verity check on");
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn enable_verity(_path: &Path, how: &str, _signature: Option<&[u8]>) -> Result<()> {
    verity_params(how)?;
    bail!("only the phone checks files with fs-verity")
}

/// The key a folder's own entries are encrypted with, as the kernel tells
/// it; none for a folder of a filesystem that encrypts nothing, or one that
/// is not encrypted.
#[cfg(target_os = "android")]
pub(crate) fn key(path: &Path) -> Result<Option<Vec<u8>>> {
    use std::os::fd::AsRawFd;
    // The size of the policy, which the kernel takes and sets, then the
    // policy, the largest the kernel writes.
    const POLICY: usize = 24;
    let file = open_bare(path)?;
    let mut arg = [0u8; 8 + POLICY];
    arg[..8].copy_from_slice(&(POLICY as u64).to_ne_bytes());
    if unsafe { libc::ioctl(file.as_raw_fd(), FS_IOC_GET_ENCRYPTION_POLICY_EX, arg.as_mut_ptr()) } != 0 {
        let e = io::Error::last_os_error();
        if matches!(e.raw_os_error(), Some(libc::ENODATA | libc::ENOTTY | libc::EOPNOTSUPP)) {
            return Ok(None);
        }
        return Err(e).with_context(|| format!("read how {} is encrypted", path.display()));
    }
    let size = u64::from_ne_bytes(arg[..8].try_into().expect("eight bytes")) as usize;
    Ok(Some(arg[8..8 + size.min(POLICY)].to_vec()))
}

#[cfg(not(target_os = "android"))]
pub(crate) fn key(_path: &Path) -> Result<Option<Vec<u8>>> {
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn scratch(test: &str) -> PathBuf {
        let at = std::env::temp_dir().join(format!("skyward-archive-{test}-{}", std::process::id()));
        if at.exists() {
            fs::remove_dir_all(&at).unwrap();
        }
        fs::create_dir_all(&at).unwrap();
        at
    }

    fn fifo(path: &Path) {
        let c = cstr(path).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o640) }, 0);
    }

    /// A folder as the data partition might hold one: apps' folders, a file
    /// with two names, links, a pipe, and what is left out.
    fn tree(at: &Path) {
        fs::create_dir_all(at.join("data/com.example/files")).unwrap();
        fs::write(at.join("data/com.example/files/notes.db"), vec![7u8; 300_000]).unwrap();
        fs::set_permissions(at.join("data/com.example/files/notes.db"), fs::Permissions::from_mode(0o660)).unwrap();
        fs::set_permissions(at.join("data/com.example"), fs::Permissions::from_mode(0o751)).unwrap();
        fs::write(at.join("data/com.example/empty"), b"").unwrap();
        fs::hard_link(at.join("data/com.example/files/notes.db"), at.join("data/com.example/notes-link.db")).unwrap();
        symlink("/data/user/0", at.join("data/self")).unwrap();
        fifo(&at.join("data/com.example/pipe"));
        fs::create_dir_all(at.join("system_de/0/spblob")).unwrap();
        fs::write(at.join("system_de/0/spblob/secret"), b"bound to the secure world").unwrap();
        fs::write(at.join("system_de/0/settings.xml"), b"<settings/>").unwrap();
        fs::create_dir_all(at.join("media/0/DCIM")).unwrap();
        fs::write(at.join("media/0/DCIM/photo.jpg"), b"jpeg").unwrap();
    }

    fn skipped() -> Skipped {
        Skipped::new(&["media".into(), "system_de/*/spblob".into()])
    }

    #[test]
    fn a_folder_comes_back_as_it_was_archived() {
        let at = scratch("round");
        let (from, to) = (at.join("from"), at.join("to"));
        tree(&from);
        #[cfg(target_os = "android")]
        set_xattr(&from.join("data/com.example/empty"), "user.skyward", b"kept").unwrap();
        let (bytes, entries) = measure(&from, &skipped(), &AtomicBool::new(false)).unwrap();
        assert_eq!((bytes, entries), (300_000 + 11, 11), "what is left out is not counted, nor a second name");
        let mut archived = Vec::new();
        let mut told = 0;
        pack(&from, &skipped(), &mut archived, &AtomicBool::new(false), &mut |n| told = n).unwrap();
        assert_eq!(told, 300_000 + 11, "a file with two names is archived once");
        // What is there before goes, but for what is left out.
        fs::create_dir_all(to.join("data/com.removed/cache")).unwrap();
        fs::write(to.join("data/com.removed/cache/x"), b"x").unwrap();
        fs::create_dir_all(to.join("data/com.example")).unwrap();
        fs::write(to.join("data/com.example/stale"), b"old").unwrap();
        fs::create_dir_all(to.join("system_de/0/spblob")).unwrap();
        fs::write(to.join("system_de/0/spblob/current"), b"the secure world's own").unwrap();
        fs::create_dir_all(to.join("media/0")).unwrap();
        fs::write(to.join("media/0/kept.jpg"), b"jpeg").unwrap();
        let unpacked = unpack(archived.as_slice(), &to, &skipped(), Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut unasked).unwrap();
        assert!(to.join("data/com.removed").exists(), "nothing is taken away before the backup is known to be whole");
        unpacked.finish(&to, &skipped()).unwrap();
        assert!(unpacked.unmade.is_empty() && unpacked.verity_lost.is_empty() && unpacked.links_left == 0, "{unpacked:?}");
        assert_eq!(fs::read(to.join("data/com.example/files/notes.db")).unwrap(), vec![7u8; 300_000]);
        assert_eq!(fs::metadata(to.join("data/com.example/files/notes.db")).unwrap().mode() & 0o7777, 0o660);
        assert_eq!(fs::metadata(to.join("data/com.example")).unwrap().mode() & 0o7777, 0o751);
        let (a, b) = (fs::metadata(to.join("data/com.example/files/notes.db")).unwrap(), fs::metadata(to.join("data/com.example/notes-link.db")).unwrap());
        assert_eq!(a.ino(), b.ino(), "two names of one file stay so");
        assert_eq!(fs::read_link(to.join("data/self")).unwrap(), Path::new("/data/user/0"));
        assert!(fs::symlink_metadata(to.join("data/com.example/pipe")).unwrap().file_type().is_fifo());
        assert_eq!(fs::read(to.join("data/com.example/empty")).unwrap(), b"");
        assert_eq!(fs::read(to.join("system_de/0/settings.xml")).unwrap(), b"<settings/>");
        assert!(!to.join("data/com.removed").exists(), "an app's folder the backup does not hold goes");
        assert!(!to.join("data/com.example/stale").exists());
        assert_eq!(fs::read(to.join("system_de/0/spblob/current")).unwrap(), b"the secure world's own", "what is left out stays");
        assert!(!to.join("system_de/0/spblob/secret").exists(), "and none of the backup's goes in");
        assert!(to.join("media/0/kept.jpg").exists());
        for rel in ["data/com.example/files/notes.db", "data/com.example", "data/self"] {
            let (was, now) = (fs::symlink_metadata(from.join(rel)).unwrap(), fs::symlink_metadata(to.join(rel)).unwrap());
            assert_eq!((was.mtime(), was.mtime_nsec()), (now.mtime(), now.mtime_nsec()), "{rel} keeps its time");
        }
        #[cfg(target_os = "android")]
        for rel in ["data/com.example/files/notes.db", "data/com.example/empty", "data/com.example", "data/self", "data/com.example/pipe"] {
            let (was, now) = (from.join(rel), to.join(rel));
            let held = |p: &Path| beyond(p, &fs::symlink_metadata(p).unwrap()).unwrap();
            assert_eq!(held(&was), held(&now), "{rel} keeps its label and all else beyond its contents");
            assert!(held(&now).iter().any(|(k, _)| k == "SCHILY.xattr.security.selinux"), "{rel} has a label");
        }
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn measuring_and_packing_stop_when_asked() {
        let at = scratch("stop");
        tree(&at.join("from"));
        let stop = AtomicBool::new(true);
        let e = measure(&at.join("from"), &skipped(), &stop).unwrap_err();
        assert!(e.is::<Cancelled>(), "{e:#}");
        let e = pack(&at.join("from"), &skipped(), io::sink(), &stop, &mut |_| {}).unwrap_err();
        assert!(e.is::<Cancelled>(), "{e:#}");
        let partway = AtomicBool::new(false);
        let e = pack(&at.join("from"), &skipped(), io::sink(), &partway, &mut |n| partway.store(n > 0, Ordering::Relaxed)).unwrap_err();
        assert!(e.is::<Cancelled>(), "stopped in the middle of a file: {e:#}");
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn skipped_paths_match_name_by_name() {
        let s = Skipped::new(&["misc/vold".into(), "system_de/*/spblob".into()]);
        for folder in [false, true] {
            assert!(s.leaves(Path::new("misc/vold"), folder));
            assert!(s.leaves(Path::new("system_de/999/spblob"), folder));
            assert!(!s.leaves(Path::new("misc/vold2"), folder));
            assert!(!s.leaves(Path::new("system_de/0"), folder));
            assert!(s.leaves(Path::new("misc/vold/user_keys/ce"), folder));
            assert!(!s.leaves(Path::new("misc/profiles"), folder));
        }
    }

    #[test]
    fn what_is_kept_inside_what_is_skipped_is_taken_with_the_way_to_it() {
        let s = Skipped::new(&["media".into(), "cache".into()]).but(&["media/*/Android".into(), "media/obb".into()]);
        for on_the_way in ["media", "media/0", "media/10"] {
            assert!(!s.leaves(Path::new(on_the_way), true), "{on_the_way}");
        }
        for kept in ["media/0/Android", "media/0/Android/data/com.example/files/a", "media/obb", "media/obb/com.example"] {
            assert!(!s.leaves(Path::new(kept), false), "{kept}");
            assert!(!s.leaves(Path::new(kept), true), "{kept}");
        }
        for left in ["media/0/DCIM", "media/0/DCIM/photo.jpg", "media/0/Androids", "media/0/Skyward/backups", "cache", "cache/x"] {
            assert!(s.leaves(Path::new(left), false), "{left}");
            assert!(s.leaves(Path::new(left), true), "{left}");
        }
        assert!(!s.leaves(Path::new("system"), true));
    }

    // I-064: a file right in internal storage, /data/media/x.txt, read as
    // on the way to the apps' folders, as a folder there is, and went into
    // the data partition's part as well as internal storage's. Only a
    // folder holds what is kept: a file, a link or anything else there is
    // left out with the rest of internal storage.
    #[test]
    fn only_a_folder_is_on_the_way_to_what_is_kept() {
        let s = Skipped::new(&["media".into()]).but(&["media/*/Android".into(), "media/obb".into()]);
        for other in ["media/x.txt", "media/0", "media/obb.txt", "media/.nomedia"] {
            assert!(s.leaves(Path::new(other), false), "{other}, not a folder, is left out");
            assert!(s.leaves_only_as_other(Path::new(other)), "{other}");
        }
        assert!(!s.leaves(Path::new("media/0"), true), "a user's folder is on the way");
        assert!(!s.leaves(Path::new("media/obb"), false), "what is kept is kept whatever it is");
        assert!(!s.leaves_only_as_other(Path::new("media/obb")));
        assert!(!s.leaves_only_as_other(Path::new("media/0/DCIM")), "left out either way");
        assert!(!s.leaves_only_as_other(Path::new("system/x")), "taken either way");
    }

    // I-064 end to end: a backup of the data partition leaves a file right
    // in internal storage out, a folder there in; a restore of an archive
    // made before, which holds the file, neither writes it over the one the
    // phone has nor takes it away, and says so; erasing the data partition
    // keeping its keys keeps it.
    /// A tree for the ownership tests: the data partition with the apps'
    /// folders of user 0 and the system's settings, and internal storage's
    /// own files.
    fn owned_tree(at: &Path) {
        for (rel, holds) in [
            ("media/0/Android/data/com.example/a", "app"),
            ("media/obb/com.example/main.obb", "obb"),
            ("media/0/DCIM/IMG.jpg", "photo"),
            ("media/0/Music/song.mp3", "song"),
            ("system/packages.xml", "pkgs"),
        ] {
            let path = at.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, holds).unwrap();
        }
    }

    /// Restore `archive` into `root` by `others`, the user answering Skip
    /// to each entry that fails; the failures, with why.
    fn restored(archive: &[u8], root: &Path, skipped: &Skipped, others: Others) -> (Vec<(PathBuf, String)>, Unpacked) {
        let mut asked = Vec::new();
        let unpacked = unpack(archive, root, skipped, others, &AtomicBool::new(false), &mut |_| {}, &mut |f: &Failure| {
            asked.push((f.rel.clone(), f.why.clone()));
            Decision::Skip
        })
        .unwrap();
        (asked, unpacked)
    }

    // The audit of dev7.2 by the customer: the data partition's part holds
    // the folder media/0 on the way to the apps' folders; a file, or a
    // link, the phone has in its place right in internal storage is
    // internal storage's, which a restore of the data partition is not to
    // take away. It is asked about, and what the part holds inside the
    // folder is left out with it; nothing of internal storage goes, in the
    // restore or in the mirror after it.
    #[test]
    fn a_restore_of_the_data_partition_takes_away_nothing_of_internal_storage_in_the_place_of_a_folder_on_the_way() {
        let at = scratch("owned-data");
        let (from, to) = (at.join("from"), at.join("to"));
        owned_tree(&from);
        let data = crate::layout::backup_data_skipped(&[]);
        let mut archive = Vec::new();
        pack(&from, &data, &mut archive, &AtomicBool::new(false), &mut |_| {}).unwrap();
        for (what, make) in [
            ("a file", (|p: &Path| fs::write(p, "internal storage's own").unwrap()) as fn(&Path)),
            ("a link", |p: &Path| symlink("elsewhere", p).unwrap()),
        ] {
            if to.exists() {
                fs::remove_dir_all(&to).unwrap();
            }
            fs::create_dir_all(to.join("media")).unwrap();
            make(&to.join("media/0"));
            let before = fs::symlink_metadata(to.join("media/0")).unwrap();
            let (asked, unpacked) = restored(&archive, &to, &data, Others::Removed);
            assert_eq!(asked.iter().map(|(rel, _)| rel.as_path()).collect::<Vec<_>>(), [Path::new("media/0")], "{what}: {asked:?}");
            assert!(asked[0].1.contains("Not a directory"), "{}", asked[0].1);
            let left = unpacked.left.iter().find(|l| l.rel == Path::new("media/0")).unwrap();
            assert!(left.folder && !left.changed && left.inside > 0, "{what}: what it holds is left out with it: {left:?}");
            unpacked.finish(&to, &data).unwrap();
            let after = fs::symlink_metadata(to.join("media/0")).unwrap();
            assert_eq!((after.ino(), after.file_type()), (before.ino(), before.file_type()), "{what} stays as it was");
            assert_eq!(fs::read_to_string(to.join("system/packages.xml")).unwrap(), "pkgs", "the rest of the data partition is restored");
            assert_eq!(fs::read_to_string(to.join("media/obb/com.example/main.obb")).unwrap(), "obb");
        }
        fs::remove_dir_all(&at).unwrap();
    }

    // The same place the other way round, and the places of the data
    // partition's own in internal storage: in a restore of either part,
    // what is of that part is replaced by what the backup has there,
    // whatever it was, as before; and a folder of the part that holds what
    // the part does not stays, in a mirror and a merge alike.
    #[test]
    fn within_its_own_part_a_restore_replaces_one_kind_by_another_as_before() {
        let at = scratch("owned-same");
        let (from, to) = (at.join("from"), at.join("to"));
        owned_tree(&from);
        let data = crate::layout::backup_data_skipped(&[]);
        let storage = crate::layout::backup_storage_skipped();
        let mut data_part = Vec::new();
        pack(&from, &data, &mut data_part, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let mut media_part = Vec::new();
        pack(&from.join("media"), &storage, &mut media_part, &AtomicBool::new(false), &mut |_| {}).unwrap();
        // The data partition's: a file where its folders are.
        fs::create_dir_all(to.join("media/0")).unwrap();
        fs::write(to.join("media/0/Android"), "a file").unwrap();
        fs::write(to.join("system"), "a file").unwrap();
        let (asked, unpacked) = restored(&data_part, &to, &data, Others::Removed);
        assert!(asked.is_empty(), "{asked:?}");
        unpacked.finish(&to, &data).unwrap();
        assert_eq!(fs::read_to_string(to.join("media/0/Android/data/com.example/a")).unwrap(), "app");
        assert_eq!(fs::read_to_string(to.join("system/packages.xml")).unwrap(), "pkgs");
        // Internal storage's: a file where its folder is, a folder where its
        // file is.
        fs::write(to.join("media/0/DCIM"), "a file").unwrap();
        fs::create_dir_all(to.join("media/0/Music/song.mp3/inside")).unwrap();
        fs::write(to.join("media/0/Music/song.mp3/inside/x"), "x").unwrap();
        let (asked, unpacked) = restored(&media_part, &to.join("media"), &storage, Others::Removed);
        assert!(asked.is_empty(), "a mirror replaces a folder that holds only internal storage's: {asked:?}");
        unpacked.finish(&to.join("media"), &storage).unwrap();
        assert_eq!(fs::read_to_string(to.join("media/0/DCIM/IMG.jpg")).unwrap(), "photo");
        assert_eq!(fs::read_to_string(to.join("media/0/Music/song.mp3")).unwrap(), "song");
        assert_eq!(fs::read_to_string(to.join("media/0/Android/data/com.example/a")).unwrap(), "app", "the apps' stay");
        // A merge keeps a folder that holds more than the backup has.
        fs::remove_file(to.join("media/0/Music/song.mp3")).unwrap();
        fs::create_dir_all(to.join("media/0/Music/song.mp3")).unwrap();
        fs::write(to.join("media/0/Music/song.mp3/mine"), "mine").unwrap();
        let (asked, unpacked) = restored(&media_part, &to.join("media"), &storage, Others::Kept);
        assert_eq!(asked.iter().map(|(rel, _)| rel.as_path()).collect::<Vec<_>>(), [Path::new("0/Music/song.mp3")]);
        unpacked.finish(&to.join("media"), &storage).unwrap();
        assert_eq!(fs::read_to_string(to.join("media/0/Music/song.mp3/mine")).unwrap(), "mine");
        // A file of internal storage's in the way of a folder a mirror of
        // internal storage takes is internal storage's to replace.
        fs::remove_dir_all(to.join("media/0")).unwrap();
        fs::write(to.join("media/0"), "a file").unwrap();
        let (asked, unpacked) = restored(&media_part, &to.join("media"), &storage, Others::Removed);
        assert!(asked.is_empty(), "{asked:?}");
        unpacked.finish(&to.join("media"), &storage).unwrap();
        assert_eq!(fs::read_to_string(to.join("media/0/DCIM/IMG.jpg")).unwrap(), "photo");
        fs::remove_dir_all(&at).unwrap();
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind3 {
        File,
        Folder,
        Link,
    }

    /// Make `rel` under `root` a `kind`, whatever was there: a folder with a
    /// file in it, a file, or a link, each holding `holds`.
    fn put_kind(root: &Path, rel: &str, kind: Kind3, holds: &str) {
        let path = root.join(rel);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => fs::remove_dir_all(&path).unwrap(),
            Ok(_) => fs::remove_file(&path).unwrap(),
            Err(_) => {}
        }
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match kind {
            Kind3::File => fs::write(&path, holds).unwrap(),
            Kind3::Folder => {
                fs::create_dir_all(&path).unwrap();
                fs::write(path.join("inside"), holds).unwrap();
            }
            Kind3::Link => symlink(holds, &path).unwrap(),
        }
    }

    /// Every entry under `root`, from it, with whether it is a folder and
    /// what identifies it: its inode, and a file's contents or a link's
    /// target.
    fn entries(root: &Path) -> Vec<(PathBuf, bool, u64, Vec<u8>)> {
        use std::os::unix::ffi::OsStringExt;
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for e in fs::read_dir(&dir).unwrap() {
                let path = e.unwrap().path();
                let m = fs::symlink_metadata(&path).unwrap();
                let held = if m.file_type().is_symlink() {
                    fs::read_link(&path).unwrap().into_os_string().into_vec()
                } else if m.is_file() {
                    fs::read(&path).unwrap()
                } else {
                    Vec::new()
                };
                out.push((path.strip_prefix(root).unwrap().to_path_buf(), m.is_dir(), m.ino(), held));
                if m.is_dir() {
                    stack.push(path);
                }
            }
        }
        out
    }

    // The customer's audit of dev7.2, and the other conflicts of the data
    // partition's part and internal storage's: in a mirror or a merge of
    // either part, at each place where the two meet, whatever the backup
    // and the phone have there, nothing the phone has that the part's rules
    // leave to another, as what it is, goes or changes.
    #[test]
    fn a_mirror_of_either_part_never_takes_away_what_its_rules_leave_to_another() {
        use std::os::unix::ffi::OsStringExt;
        let at = scratch("owned-all");
        let places = [
            "media",
            "media/0",
            "media/foo",
            "media/0/Android",
            "media/obb",
            "media/0/DCIM",
            "media/0/Skyward",
            "media/0/Skyward/backups",
            "media/x.txt",
            "system",
        ];
        let data = crate::layout::backup_data_skipped(&[]);
        let storage = crate::layout::backup_storage_skipped();
        let mut tried = 0;
        for place in places {
            for backed in [Kind3::File, Kind3::Folder] {
                for phone in [Kind3::File, Kind3::Folder, Kind3::Link] {
                    for (media_part, mirror) in [(false, true), (false, false), (true, true), (true, false)] {
                        if media_part && !place.starts_with("media/") {
                            continue;
                        }
                        let (from, to) = (at.join("from"), at.join("to"));
                        for root in [&from, &to] {
                            if root.exists() {
                                fs::remove_dir_all(root).unwrap();
                            }
                            owned_tree(root);
                        }
                        put_kind(&from, place, backed, "the backup's");
                        put_kind(&to, place, phone, "the phone's");
                        // The phone's besides, inside what it has at the
                        // place where that is a folder: a backup, Skyward's
                        // own file, a file right in internal storage.
                        for (rel, holds) in [("media/0/Skyward/backups/1/backup.toml", "a backup"), ("media/0/Skyward/other", "mine"), ("media/top.txt", "right in internal storage")] {
                            let path = to.join(rel);
                            if fs::create_dir_all(path.parent().unwrap()).is_ok() && fs::symlink_metadata(&path).is_err() {
                                fs::write(&path, holds).unwrap();
                            }
                        }
                        let (part_root, skipped) = match media_part {
                            true => (to.join("media"), &storage),
                            false => (to.clone(), &data),
                        };
                        let mut archive = Vec::new();
                        let from_root = if media_part { from.join("media") } else { from.clone() };
                        if !from_root.is_dir() {
                            continue;
                        }
                        pack(&from_root, skipped, &mut archive, &AtomicBool::new(false), &mut |_| {}).unwrap();
                        let before = entries(&part_root);
                        let others = if mirror { Others::Removed } else { Others::Kept };
                        let (_, unpacked) = restored(&archive, &part_root, skipped, others);
                        unpacked.finish(&part_root, skipped).unwrap();
                        for (rel, folder, ino, held) in &before {
                            if !skipped.leaves(rel, *folder) {
                                continue;
                            }
                            let path = part_root.join(rel);
                            let m = fs::symlink_metadata(&path).unwrap_or_else(|_| panic!("{place}: backup {backed:?}, phone {phone:?}, {} part, mirror {mirror}: {} went", if media_part { "media" } else { "data" }, rel.display()));
                            let now = if m.file_type().is_symlink() {
                                fs::read_link(&path).unwrap().into_os_string().into_vec()
                            } else if m.is_file() {
                                fs::read(&path).unwrap()
                            } else {
                                Vec::new()
                            };
                            assert_eq!((m.ino(), m.is_dir(), &now), (*ino, *folder, held), "{place}: backup {backed:?}, phone {phone:?}: {} changed", rel.display());
                        }
                        tried += 1;
                    }
                }
            }
        }
        assert!(tried > 160, "{tried}");
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_file_right_in_internal_storage_is_never_the_data_partition_s() {
        let at = scratch("media-top");
        let (from, to) = (at.join("from"), at.join("to"));
        for root in [&from, &to] {
            fs::create_dir_all(root.join("media/0/Android/data/com.example")).unwrap();
            fs::create_dir_all(root.join("media/0/DCIM")).unwrap();
            fs::create_dir_all(root.join("system")).unwrap();
        }
        fs::write(from.join("media/x.txt"), "backed up").unwrap();
        fs::write(from.join("media/0/Android/data/com.example/a"), "app").unwrap();
        fs::write(from.join("system/packages.xml"), "pkgs").unwrap();
        let data = crate::layout::backup_data_skipped(&[]);
        // Made now: the file is not in it.
        let mut archive = Vec::new();
        pack(&from, &data, &mut archive, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let names = |archive: &[u8]| -> Vec<String> {
            tar::Archive::new(archive).entries().unwrap().map(|e| e.unwrap().path().unwrap().display().to_string()).collect()
        };
        let made = names(&archive);
        assert!(!made.iter().any(|n| n == "media/x.txt"), "{made:?}");
        assert!(made.iter().any(|n| n == "media/0/Android/data/com.example/a") && made.iter().any(|n| n == "media/0"), "{made:?}");
        // Made before dev7.2: the same tree, the file taken as on the way.
        let mut before = Vec::new();
        {
            let mut b = tar::Builder::new(&mut before);
            for name in ["media", "media/0", "media/0/Android", "media/0/Android/data", "media/0/Android/data/com.example", "system"] {
                b.append_dir(name, from.join(name)).unwrap();
            }
            for name in ["media/x.txt", "media/0/Android/data/com.example/a", "system/packages.xml"] {
                b.append_path_with_name(from.join(name), name).unwrap();
            }
            b.finish().unwrap();
        }
        // The phone's own file there, newer than the backup's.
        fs::write(to.join("media/x.txt"), "the phone's").unwrap();
        let mut ask = |_: &Failure| Decision::Abort;
        let unpacked = unpack(before.as_slice(), &to, &data, Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut ask).unwrap();
        assert_eq!(unpacked.apart, [PathBuf::from("media/x.txt")], "told of");
        unpacked.finish(&to, &data).unwrap();
        assert_eq!(fs::read_to_string(to.join("media/x.txt")).unwrap(), "the phone's", "neither written over nor taken away");
        assert_eq!(fs::read_to_string(to.join("system/packages.xml")).unwrap(), "pkgs");
        // The customer's answer В3: it is internal storage's alone, and is
        // not put back from the data partition's part even where the phone
        // has none.
        fs::remove_file(to.join("media/x.txt")).unwrap();
        let unpacked = unpack(before.as_slice(), &to, &data, Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut ask).unwrap();
        assert_eq!(unpacked.apart, [PathBuf::from("media/x.txt")]);
        unpacked.finish(&to, &data).unwrap();
        assert!(fs::symlink_metadata(to.join("media/x.txt")).is_err(), "not made from the data partition's part");
        fs::write(to.join("media/x.txt"), "the phone's").unwrap();
        // Restored from the backup made now, the file stays too.
        let unpacked = unpack(archive.as_slice(), &to, &data, Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut ask).unwrap();
        assert!(unpacked.apart.is_empty());
        unpacked.finish(&to, &data).unwrap();
        assert_eq!(fs::read_to_string(to.join("media/x.txt")).unwrap(), "the phone's");
        // Keeping the keys keeps it; the apps' folders go.
        clear(&to, &crate::layout::preserve_keys_left(&[]), &[], &mut |_| {}).unwrap();
        assert!(to.join("media/x.txt").exists(), "kept with the users' files");
        assert!(!to.join("media/0/Android/data/com.example/a").exists(), "the apps' go");
        assert!(!to.join("system/packages.xml").exists());
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_rule_of_the_callers_leaves_out_besides() {
        let s = Skipped::new(&["cache".into()]).and(|rel| rel.starts_with("system/users/10"));
        assert!(s.leaves(Path::new("system/users/10"), true));
        assert!(s.leaves(Path::new("system/users/10/settings.xml"), false));
        assert!(!s.leaves(Path::new("system/users/0/settings.xml"), false));
        assert!(s.leaves(Path::new("cache/x"), false));
    }

    /// Internal storage as two users keep it: their own files, and the
    /// apps' folders.
    fn storage(at: &Path) {
        fs::create_dir_all(at.join("media/0/DCIM")).unwrap();
        fs::write(at.join("media/0/DCIM/photo.jpg"), b"jpeg").unwrap();
        fs::create_dir_all(at.join("media/0/Android/data/com.example/files")).unwrap();
        fs::write(at.join("media/0/Android/data/com.example/files/export.txt"), b"exported").unwrap();
        fs::create_dir_all(at.join("media/0/Android/media/com.example")).unwrap();
        fs::write(at.join("media/0/Android/media/com.example/voice.m4a"), b"voice").unwrap();
        fs::create_dir_all(at.join("media/obb/com.example")).unwrap();
        fs::write(at.join("media/obb/com.example/main.obb"), b"obb").unwrap();
        fs::create_dir_all(at.join("system")).unwrap();
        fs::write(at.join("system/packages.list"), b"com.example 10123").unwrap();
    }

    #[test]
    fn what_is_kept_inside_what_is_skipped_comes_back_and_the_rest_there_stays() {
        let at = scratch("kept");
        let (from, to) = (at.join("from"), at.join("to"));
        storage(&from);
        let apps_folders = || Skipped::new(&["media".into()]).but(&["media/*/Android".into(), "media/obb".into()]);
        let (bytes, entries) = measure(&from, &apps_folders(), &AtomicBool::new(false)).unwrap();
        assert_eq!((bytes, entries), (8 + 5 + 3 + 17, 15), "the users' own files are not counted");
        let mut archived = Vec::new();
        pack(&from, &apps_folders(), &mut archived, &AtomicBool::new(false), &mut |_| {}).unwrap();
        // A phone since: newer photos, an app the backup does not hold,
        // and a file the app made after.
        fs::create_dir_all(to.join("media/0/DCIM")).unwrap();
        fs::write(to.join("media/0/DCIM/newer.jpg"), b"newer").unwrap();
        fs::create_dir_all(to.join("media/0/Android/data/com.later/files")).unwrap();
        fs::write(to.join("media/0/Android/data/com.later/files/x"), b"x").unwrap();
        fs::create_dir_all(to.join("media/0/Android/data/com.example/files")).unwrap();
        fs::write(to.join("media/0/Android/data/com.example/files/after.txt"), b"after").unwrap();
        let unpacked = unpack(archived.as_slice(), &to, &apps_folders(), Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut unasked).unwrap();
        unpacked.finish(&to, &apps_folders()).unwrap();
        assert!(unpacked.unmade.is_empty() && unpacked.verity_lost.is_empty(), "{unpacked:?}");
        assert_eq!(fs::read(to.join("media/0/Android/data/com.example/files/export.txt")).unwrap(), b"exported");
        assert_eq!(fs::read(to.join("media/0/Android/media/com.example/voice.m4a")).unwrap(), b"voice");
        assert_eq!(fs::read(to.join("media/obb/com.example/main.obb")).unwrap(), b"obb");
        assert!(!to.join("media/0/Android/data/com.later").exists(), "an app's folder the backup does not hold goes");
        assert!(!to.join("media/0/Android/data/com.example/files/after.txt").exists());
        assert_eq!(fs::read(to.join("media/0/DCIM/newer.jpg")).unwrap(), b"newer", "the users' own files stay");
        assert!(!to.join("media/0/DCIM/photo.jpg").exists(), "and none of the phone's then come in");
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn others_kept_stay_beside_what_the_archive_puts_back() {
        let at = scratch("others-kept");
        let (from, to) = (at.join("from"), at.join("to"));
        fs::create_dir_all(from.join("0/DCIM/Camera")).unwrap();
        fs::write(from.join("0/DCIM/Camera/IMG_0001.jpg"), b"as it was").unwrap();
        fs::write(from.join("0/notes.txt"), b"notes").unwrap();
        fs::create_dir_all(from.join("0/Skyward/backups/20261021-200110")).unwrap();
        fs::write(from.join("0/Skyward/backups/20261021-200110/media.tar.000"), b"itself").unwrap();
        let left_out = Skipped::new(&["*/Skyward/backups".into()]);
        let mut archived = Vec::new();
        pack(&from, &left_out, &mut archived, &AtomicBool::new(false), &mut |_| {}).unwrap();
        fs::create_dir_all(to.join("0/DCIM/Camera")).unwrap();
        fs::write(to.join("0/DCIM/Camera/IMG_0001.jpg"), b"edited since").unwrap();
        fs::write(to.join("0/DCIM/Camera/IMG_0002.jpg"), b"taken since").unwrap();
        fs::create_dir_all(to.join("0/Download")).unwrap();
        fs::write(to.join("0/Download/since.pdf"), b"pdf").unwrap();
        let unpacked = unpack(archived.as_slice(), &to, &left_out, Others::Kept, &AtomicBool::new(false), &mut |_| {}, &mut unasked).unwrap();
        unpacked.finish(&to, &left_out).unwrap();
        assert!(unpacked.unmade.is_empty() && unpacked.verity_lost.is_empty(), "{unpacked:?}");
        assert_eq!(fs::read(to.join("0/DCIM/Camera/IMG_0001.jpg")).unwrap(), b"as it was", "a file of the same name is the backup's again");
        assert_eq!(fs::read(to.join("0/notes.txt")).unwrap(), b"notes");
        assert_eq!(fs::read(to.join("0/DCIM/Camera/IMG_0002.jpg")).unwrap(), b"taken since", "what the backup does not hold stays");
        assert_eq!(fs::read(to.join("0/Download/since.pdf")).unwrap(), b"pdf");
        assert!(!to.join("0/Skyward/backups").exists(), "a backup holds none of the backups");
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn what_a_rule_leaves_out_is_neither_put_back_nor_taken_away() {
        let at = scratch("rule");
        let (from, to) = (at.join("from"), at.join("to"));
        for user in ["0", "10"] {
            fs::create_dir_all(from.join("system/users").join(user)).unwrap();
            fs::write(from.join("system/users").join(format!("{user}.xml")), b"<user/>").unwrap();
            fs::write(from.join("system/users").join(user).join("settings.xml"), b"<settings/>").unwrap();
        }
        fs::write(from.join("system/users/userlist.xml"), b"<users/>").unwrap();
        let without_ten = || {
            Skipped::new(&[]).and(|rel| {
                let mut names = rel.components().skip(2).map(|c| c.as_os_str().to_string_lossy().into_owned());
                rel.starts_with("system/users") && names.next().is_some_and(|name| name == "10" || name.starts_with("10."))
            })
        };
        let mut archived = Vec::new();
        pack(&from, &Skipped::new(&[]), &mut archived, &AtomicBool::new(false), &mut |_| {}).unwrap();
        fs::create_dir_all(to.join("system/users")).unwrap();
        fs::write(to.join("system/users/10.xml.bak"), b"the phone's own").unwrap();
        fs::write(to.join("system/users/11.xml"), b"<user/>").unwrap();
        unpack(archived.as_slice(), &to, &without_ten(), Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut unasked).unwrap().finish(&to, &without_ten()).unwrap();
        assert_eq!(fs::read(to.join("system/users/0.xml")).unwrap(), b"<user/>");
        assert_eq!(fs::read(to.join("system/users/0/settings.xml")).unwrap(), b"<settings/>");
        assert_eq!(fs::read(to.join("system/users/userlist.xml")).unwrap(), b"<users/>");
        assert!(!to.join("system/users/10.xml").exists() && !to.join("system/users/10").exists(), "left out");
        assert_eq!(fs::read(to.join("system/users/10.xml.bak")).unwrap(), b"the phone's own", "and left alone");
        assert!(!to.join("system/users/11.xml").exists(), "what the backup does not hold goes all the same");
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn times_keep_their_nanoseconds() {
        assert_eq!(time("1792561872.000000123").unwrap(), (1_792_561_872, 123));
        assert_eq!(time("-5.5").unwrap(), (-5, 500_000_000));
        assert_eq!(time("86400").unwrap(), (86_400, 0));
    }

    #[test]
    fn a_survey_counts_what_a_restore_adds_before_anything_is_written() {
        let at = scratch("survey");
        let (from, to) = (at.join("from"), at.join("to"));
        tree(&from);
        let mut archived = Vec::new();
        pack(&from, &skipped(), &mut archived, &AtomicBool::new(false), &mut |_| {}).unwrap();
        // The phone has the notes, smaller, and an empty file bigger than
        // the archive's.
        fs::create_dir_all(to.join("data/com.example/files")).unwrap();
        fs::write(to.join("data/com.example/files/notes.db"), vec![1u8; 100_000]).unwrap();
        fs::write(to.join("data/com.example/empty"), vec![1u8; 50]).unwrap();
        let survey = survey(&archived[..], &to, &skipped(), &AtomicBool::new(false), &mut || {}).unwrap();
        assert_eq!(
            (survey.growth, survey.largest, survey.key_roots.len(), survey.files),
            (200_000 + 11, 300_000, 0, 3),
            "the notes grow by 200000 bytes, the settings are new, a file shrinking frees nothing counted, a second name takes none"
        );
        assert_eq!((survey.report.entries, survey.report.files, survey.report.hardlinks, survey.report.bytes), (11, 3, 1, 300_011), "every entry is checked");
        assert!(!to.join("system_de/0/settings.xml").exists(), "nothing is written");
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_file_archived_with_fs_verity_comes_back_with_why_its_check_did_not() {
        let at = scratch("verity");
        let mut b = Builder::new(Vec::new());
        b.append_pax_extensions([(VERITY, b"1 12 ".as_slice()), (MTIME, b"1700000000.5".as_slice())]).unwrap();
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_mode(0o644);
        header.set_size(5);
        header.set_uid(u64::from(unsafe { libc::getuid() }));
        header.set_gid(u64::from(unsafe { libc::getgid() }));
        header.set_mtime(1_700_000_000);
        b.append_data(&mut header, "font.ttf", &b"glyph"[..]).unwrap();
        let archived = b.into_inner().unwrap();
        let unpacked = unpack(&archived[..], &at, &Skipped::new(&[]), Others::Removed, &AtomicBool::new(false), &mut |_| {}, &mut unasked).unwrap();
        assert_eq!(fs::read(at.join("font.ttf")).unwrap(), b"glyph", "the file comes back all the same");
        assert_eq!(unpacked.verity_lost.len(), 1, "and why its check did not: {unpacked:?}");
        assert_eq!(unpacked.verity_lost[0].0, Path::new("font.ttf"));
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn an_fs_verity_check_reads_as_its_algorithm_block_and_salt() {
        assert_eq!(verity_params("1 12 ").unwrap(), (1, 4096, Vec::new()));
        assert_eq!(verity_params("2 12 0a0b").unwrap(), (2, 4096, vec![10, 11]));
        assert!(verity_params("1").is_err());
        assert!(verity_params("1 40 ").is_err(), "a block of 2^40 bytes");
        assert!(verity_params(&format!("1 12 {}", "00".repeat(33))).is_err(), "a salt of 33 bytes");
    }

    /// What a restore asks about an entry it could not put back, where no
    /// test expects it to ask.
    fn unasked(f: &Failure) -> Decision {
        panic!("asked about {f:?}")
    }

    /// An archive built entry by entry: each with the records given, the
    /// last entry's contents its own.
    struct Built(Builder<Vec<u8>>);

    impl Built {
        fn new() -> Built {
            Built(Builder::new(Vec::new()))
        }

        fn entry(mut self, kind: EntryType, rel: &str, records: &[(&str, &[u8])], data: &[u8]) -> Built {
            if !records.is_empty() {
                self.0.append_pax_extensions(records.iter().copied()).unwrap();
            }
            let mut header = Header::new_gnu();
            header.set_entry_type(kind);
            header.set_mode(if kind == EntryType::Directory { 0o771 } else { 0o660 });
            header.set_uid(u64::from(unsafe { libc::getuid() }));
            header.set_gid(u64::from(unsafe { libc::getgid() }));
            header.set_mtime(1_764_263_020);
            header.set_size(data.len() as u64);
            self.0.append_data(&mut header, rel, data).unwrap();
            self
        }

        fn link(mut self, kind: EntryType, rel: &str, to: &str) -> Built {
            let mut header = Header::new_gnu();
            header.set_entry_type(kind);
            header.set_mode(0o777);
            header.set_uid(u64::from(unsafe { libc::getuid() }));
            header.set_gid(u64::from(unsafe { libc::getgid() }));
            header.set_mtime(1_764_263_020);
            header.set_size(0);
            self.0.append_link(&mut header, rel, to).unwrap();
            self
        }

        /// An entry whose name and link are written into its header as
        /// they are, which tar's own writer would refuse.
        fn raw(mut self, kind: EntryType, rel: &str, to: &str) -> Built {
            let mut header = Header::new_gnu();
            header.set_entry_type(kind);
            header.set_mode(0o777);
            header.set_uid(0);
            header.set_gid(0);
            header.set_mtime(0);
            header.set_size(0);
            let old = header.as_old_mut();
            old.name[..rel.len()].copy_from_slice(rel.as_bytes());
            old.linkname[..to.len()].copy_from_slice(to.as_bytes());
            header.set_cksum();
            self.0.append(&header, io::empty()).unwrap();
            self
        }

        /// An extended header of `body` as it is, framed or not.
        fn raw_records(mut self, body: &[u8]) -> Built {
            let mut header = Header::new_ustar();
            header.set_size(body.len() as u64);
            header.set_entry_type(EntryType::XHeader);
            header.set_cksum();
            self.0.append(&header, body).unwrap();
            self
        }

        fn done(self) -> Vec<u8> {
            self.0.into_inner().unwrap()
        }
    }

    const LABEL: &[u8] = b"u:object_r:system_data_file:s0\0";
    /// The 20 bytes of a folder's sehash with a newline among them, as the
    /// dev3 backup held for app-ephemeral.
    const SEHASH: &[u8] = b"\x8b\x01\x7f\x0a\x33\x00\xfe\x10\x20\x30\x40\x50\x60\x70\x80\x90\xa0\xb0\xc0\xd0";

    fn never() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn checks(archive: &[u8]) -> Result<Report> {
        validate(archive, &never(), &mut || {})
    }

    #[test]
    fn a_folder_whose_sehash_holds_a_newline_is_surveyed_and_put_back() {
        let at = scratch("sehash");
        let archive = Built::new()
            .entry(
                EntryType::Directory,
                "app-ephemeral",
                &[("SCHILY.xattr.security.selinux", LABEL), ("SCHILY.xattr.security.sehash", SEHASH), ("mtime", b"1764263020.5"), ("SKYWARD.key-root", b"1")],
                b"",
            )
            .entry(EntryType::Directory, "app-ephemeral/0", &[("SCHILY.xattr.security.sehash", SEHASH)], b"")
            .entry(EntryType::Regular, "app-ephemeral/0/state", &[("SCHILY.xattr.user.v", b"\n\0\n")], b"state")
            .done();
        fs::create_dir_all(at.join("app-ephemeral")).unwrap();
        let survey = survey(&archive[..], &at, &Skipped::new(&[]), &never(), &mut || {}).unwrap();
        assert_eq!((survey.files, survey.key_roots.len(), survey.report.entries, survey.report.xattrs), (1, 1, 3, 4));
        let report = checks(&archive).unwrap();
        assert_eq!((report.folders, report.files, report.key_roots, report.bytes), (2, 1, 1, 5));
    }

    // A folder a key begins in, which only the system makes, with a file
    // of the same part in its place on the phone: the file is not taken
    // away for a folder that does not come while unpacking; a mirror takes
    // it away once the backup is known whole, a merge leaves it.
    #[test]
    fn a_file_in_the_place_of_a_folder_a_key_begins_in_goes_only_with_a_mirror_s_end() {
        let at = scratch("key-root-file");
        let archive = Built::new()
            .entry(EntryType::Directory, "d", &[("SKYWARD.key-root", b"1")], b"")
            .entry(EntryType::Regular, "d/f", &[], b"x")
            .entry(EntryType::Regular, "g", &[], b"g")
            .done();
        for others in [Others::Kept, Others::Removed] {
            if at.exists() {
                fs::remove_dir_all(&at).unwrap();
            }
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("d"), "the phone's").unwrap();
            let mirror = others == Others::Removed;
            let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), others, &never(), &mut |_| {}, &mut unasked).unwrap();
            assert_eq!(unpacked.unmade, [PathBuf::from("d")]);
            assert_eq!(fs::read_to_string(at.join("d")).unwrap(), "the phone's", "kept while unpacking");
            unpacked.finish(&at, &Skipped::new(&[])).unwrap();
            assert_eq!(at.join("d").exists(), !mirror, "mirror {mirror}");
            assert_eq!(fs::read_to_string(at.join("g")).unwrap(), "g");
        }
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn any_byte_in_an_extended_attribute_checks() {
        let all: Vec<u8> = (0..=255u8).collect();
        let mut built = Built::new().entry(EntryType::Directory, "d", &[], b"");
        for b in 0..=255u8 {
            built = built.entry(EntryType::Regular, &format!("d/{b:03}"), &[("SCHILY.xattr.security.sehash", &[b, b'\n', b][..]), ("SCHILY.xattr.user.all", &all)], &[b]);
        }
        let report = checks(&built.done()).unwrap();
        assert_eq!((report.files, report.xattrs, report.bytes), (256, 512, 256));
    }

    /// The second defect dev3's restore had: its dry run read the records
    /// of folders alone, so a file whose records did not read passed it,
    /// and the restore stopped on that file with all before it written.
    #[test]
    fn a_file_whose_records_do_not_read_is_refused_before_anything_is_written() {
        let at = scratch("refused");
        let archive = Built::new()
            .entry(EntryType::Directory, "system", &[], b"")
            .entry(EntryType::Regular, "system/first.xml", &[], b"first")
            .raw_records(b"30 SCHILY.xattr.user.a=short\n")
            .entry(EntryType::Regular, "system/broken.xml", &[], b"broken")
            .done();
        let e = survey(&archive[..], &at, &Skipped::new(&[]), &never(), &mut || {}).unwrap_err();
        assert!(format!("{e:#}").contains("read what the archive holds of system/broken.xml: malformed pax extension"), "{e:#}");
        assert!(!at.join("system").exists(), "nothing is written");
        assert!(checks(&archive).is_err());
        fs::remove_dir_all(&at).unwrap();
    }

    /// A newline in a value let tar 0.4.46 take a record carried inside it
    /// as the entry's own path: the value is the attribute's whole, and
    /// the entry goes where its header says.
    #[test]
    fn a_path_inside_a_value_goes_nowhere() {
        let at = scratch("smuggled");
        let smuggled: &[u8] = b"x\n31 path=system/smuggled.xml\n";
        let archive = Built::new().entry(EntryType::Directory, "data", &[], b"").entry(EntryType::Regular, "data/app.db", &[("SCHILY.xattr.user.a", smuggled)], b"db").done();
        let mut seen = Vec::new();
        read_through(&archive[..], &never(), &mut || {}, &mut |c, _| {
            seen.push((c.rel.clone(), c.pax.clone()));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen[1], (PathBuf::from("data/app.db"), vec![("SCHILY.xattr.user.a".to_string(), smuggled.to_vec())]));
        fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn an_archive_cut_short_or_with_more_after_its_end_is_refused() {
        let archive = Built::new().entry(EntryType::Directory, "d", &[], b"").entry(EntryType::Regular, "d/f", &[], &[7u8; 1500]).done();
        checks(&archive).unwrap();
        // Cut after the last entry's contents, before the end: tar reads
        // that as the end, the check does not.
        let entries_end = archive.len() - 1024;
        for cut in [entries_end, entries_end + 512, archive.len() - 1, 700, 1800] {
            assert!(checks(&archive[..cut]).is_err(), "cut at {cut} of {}", archive.len());
        }
        let mut more = archive.clone();
        more.extend_from_slice(&[0u8; 512]);
        checks(&more).unwrap();
        more.extend_from_slice(b"more");
        let e = checks(&more).unwrap_err();
        assert!(e.to_string().contains("more after its end"), "{e:#}");
    }

    #[test]
    fn entries_out_of_their_order_or_of_kinds_no_backup_holds_are_refused() {
        let refused = |archive: Vec<u8>, says: &str| {
            let e = checks(&archive).unwrap_err();
            assert!(format!("{e:#}").contains(says), "{e:#} does not say {says}");
        };
        refused(Built::new().entry(EntryType::Regular, "d/f", &[], b"x").done(), "before the folder it is in");
        refused(Built::new().link(EntryType::Link, "second", "first").done(), "which is not a file the archive holds before it");
        refused(Built::new().entry(EntryType::Regular, "f", &[], b"x").raw(EntryType::Link, "g", "../f").done(), "which is not a file the archive holds before it");
        refused(Built::new().raw(EntryType::Symlink, "../up", "x").done(), "outside its folder");
        refused(Built::new().raw(EntryType::Symlink, "/etc/up", "x").done(), "outside its folder");
        refused(Built::new().raw(EntryType::Symlink, "nowhere", "").done(), "it points nowhere");
        refused(Built::new().entry(EntryType::Continuous, "c", &[], b"").done(), "which no backup holds");
        refused(Built::new().entry(EntryType::Regular, "f", &[("SKYWARD.key-root", b"1")], b"x").done(), "cannot be where a key begins");
        refused(Built::new().entry(EntryType::Directory, "d", &[("SKYWARD.key-root", b"yes")], b"").done(), "holds \"yes\"");
        refused(Built::new().entry(EntryType::Directory, "d", &[("SKYWARD.verity", b"1 12 ")], b"").done(), "has no fs-verity check");
        refused(Built::new().entry(EntryType::Regular, "f", &[("SKYWARD.verity", b"1 40 ")], b"x").done(), "2^40");
        refused(Built::new().entry(EntryType::Regular, "f", &[("mtime", b"yesterday")], b"x").done(), "read the time");
        refused(Built::new().entry(EntryType::Regular, "f", &[("SKYWARD.project", b"-1")], b"x").done(), "read the project");
        refused(Built::new().entry(EntryType::Regular, "f", &[("SCHILY.xattr.user.a\0b", b"x")], b"x").done(), "cannot be given");
        refused(Built::new().entry(EntryType::Regular, "f", &[("SKYWARD.verity-signature", b"zz")], b"x").done(), "fs-verity signature");
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Regular);
        header.set_size(0);
        let mut b = Builder::new(Vec::new());
        b.append_data(&mut header, "no-numbers", io::empty()).unwrap();
        refused(b.into_inner().unwrap(), "numeric field was not a number");
    }

    #[test]
    fn records_this_recovery_does_not_know_are_counted_and_let_be() {
        let report = checks(&Built::new().entry(EntryType::Regular, "f", &[("SKYWARD.later", b"anything\n")], b"x").done()).unwrap();
        assert_eq!(report.unknown, BTreeMap::from([("SKYWARD.later".to_string(), 1)]));
    }

    /// A second name of a file a restore leaves out is left out with it:
    /// it does not become a name of what the phone has there.
    #[test]
    fn a_second_name_of_a_file_left_out_is_left_out() {
        let at = scratch("second");
        let archive = Built::new()
            .entry(EntryType::Directory, "kept", &[], b"")
            .entry(EntryType::Directory, "left", &[], b"")
            .entry(EntryType::Regular, "left/first", &[], b"the backup's")
            .link(EntryType::Link, "kept/second", "left/first")
            .done();
        checks(&archive).unwrap();
        fs::create_dir_all(at.join("left")).unwrap();
        fs::write(at.join("left/first"), b"the phone's own").unwrap();
        let left = Skipped::new(&["left".into()]);
        let survey = survey(&archive[..], &at, &left, &never(), &mut || {}).unwrap();
        assert_eq!(survey.files, 0);
        let unpacked = unpack(&archive[..], &at, &left, Others::Removed, &never(), &mut |_| {}, &mut unasked).unwrap();
        assert_eq!(unpacked.links_left, 1);
        assert!(!at.join("kept/second").exists());
        assert_eq!(fs::read(at.join("left/first")).unwrap(), b"the phone's own");
        fs::remove_dir_all(&at).unwrap();
    }

    /// What is not the backup's is taken away only by finishing, which a
    /// restore does once what it read checked whole.
    #[test]
    fn nothing_is_taken_away_until_the_restore_is_finished() {
        let at = scratch("finish");
        let archive = Built::new().entry(EntryType::Directory, "d", &[("mtime", b"1000000000.25")], b"").entry(EntryType::Regular, "d/f", &[], b"f").done();
        fs::create_dir_all(at.join("d")).unwrap();
        fs::write(at.join("d/extra"), b"the phone's").unwrap();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut unasked).unwrap();
        assert!(at.join("d/extra").exists(), "still there while the backup is not yet known whole");
        unpacked.finish(&at, &Skipped::new(&[])).unwrap();
        assert!(!at.join("d/extra").exists());
        let d = fs::metadata(at.join("d")).unwrap();
        assert_eq!((d.mtime(), d.mtime_nsec()), (1_000_000_000, 250_000_000), "the folder's time goes last");
        fs::remove_dir_all(&at).unwrap();
    }

    /// An entry owned by root, which a test not run as root cannot give its
    /// owner: a failure of the entry's own, the archive reading on past it.
    fn foreign(built: Built, kind: EntryType, rel: &str, data: &[u8]) -> Built {
        let mut b = built;
        let mut header = Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(if kind == EntryType::Directory { 0o771 } else { 0o640 });
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(1_764_263_020);
        header.set_size(data.len() as u64);
        b.0.append_data(&mut header, rel, data).unwrap();
        b
    }

    fn as_root() -> bool {
        let root = unsafe { libc::getuid() } == 0;
        if root {
            eprintln!("run as root, a foreign owner is no failure: not tested");
        }
        root
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Skipped, the entry leaves what the phone has there as it was, and
    /// finishing takes away what the archive does not hold but for it.
    #[test]
    fn a_file_left_out_keeps_the_phone_s_own_and_is_not_swept() {
        if as_root() {
            return;
        }
        let at = scratch("skip");
        fs::create_dir_all(at.join("d")).unwrap();
        fs::write(at.join("d/old.txt"), b"the phone's own").unwrap();
        fs::write(at.join("d/extra.txt"), b"not in the backup").unwrap();
        let built = Built::new().entry(EntryType::Directory, "d", &[], b"").entry(EntryType::Regular, "d/a.txt", &[], b"a");
        let archive = foreign(built, EntryType::Regular, "d/old.txt", b"the backup's").entry(EntryType::Regular, "d/b.txt", &[], b"b").done();
        checks(&archive).unwrap();
        let mut asked = Vec::new();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |f| {
            asked.push(f.clone());
            Decision::Skip
        })
        .unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].rel, Path::new("d/old.txt"));
        assert!(!asked[0].folder && !asked[0].changed, "{:?}", asked[0]);
        // Not permitted, or a user the namespace the test runs in has not
        // got: either is the entry's own.
        assert!(asked[0].similar.starts_with("give it its owner: "), "{}", asked[0].similar);
        assert!(!asked[0].similar.contains("old.txt"), "similar is the failure without its path");
        unpacked.finish(&at, &Skipped::new(&[])).unwrap();
        assert_eq!(fs::read(at.join("d/old.txt")).unwrap(), b"the phone's own", "left as it was, and not swept");
        assert_eq!((fs::read(at.join("d/a.txt")).unwrap(), fs::read(at.join("d/b.txt")).unwrap()), (b"a".to_vec(), b"b".to_vec()), "the archive is read on past it");
        assert!(!at.join("d/extra.txt").exists(), "the rest is swept as before");
        assert!(!at.join("d/.old.txt.skyward-restore").exists(), "nothing made beside it stays");
        assert_eq!(unpacked.left.len(), 1);
        fs::remove_dir_all(&at).unwrap();
    }

    /// Skipping all similar failures skips those that share what failed
    /// and the error, without asking again; another kind is asked about.
    #[test]
    fn similar_failures_are_skipped_without_asking_and_others_are_asked() {
        if as_root() {
            return;
        }
        let at = scratch("similar");
        fs::create_dir_all(at.join("locked")).unwrap();
        let built = Built::new().entry(EntryType::Directory, "free", &[], b"");
        let built = foreign(built, EntryType::Regular, "free/x1", b"1");
        let built = foreign(built, EntryType::Regular, "free/x2", b"2");
        let archive = built.entry(EntryType::Regular, "locked/y", &[], b"y").entry(EntryType::Regular, "free/z", &[], b"z").done();
        // A folder the archive does not hold, made read-only: the next file
        // in it cannot be made, a failure of another kind.
        mode(&at.join("locked"), 0o555);
        let mut asked = Vec::new();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |f| {
            asked.push(f.similar.clone());
            if f.rel == Path::new("free/x1") { Decision::SkipSimilar } else { Decision::Skip }
        })
        .unwrap();
        mode(&at.join("locked"), 0o755);
        assert_eq!(asked.len(), 2, "x2 is not asked about: {asked:?}");
        assert!(asked[1].starts_with("make it: Permission denied"), "{asked:?}");
        let left: Vec<&Path> = unpacked.left.iter().map(|l| l.rel.as_path()).collect();
        assert_eq!(left, [Path::new("free/x1"), Path::new("free/x2"), Path::new("locked/y")]);
        assert_eq!(fs::read(at.join("free/z")).unwrap(), b"z");
        fs::remove_dir_all(&at).unwrap();
    }

    /// Stopping at a failure stops the restore there: what came before is
    /// written, what came after is not, and nothing is swept.
    #[test]
    fn aborting_stops_the_restore_at_the_failure() {
        if as_root() {
            return;
        }
        let at = scratch("abort");
        let built = Built::new().entry(EntryType::Regular, "first", &[], b"1");
        let archive = foreign(built, EntryType::Regular, "second", b"2").entry(EntryType::Regular, "third", &[], b"3").done();
        let e = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |_| Decision::Abort).unwrap_err();
        assert!(e.downcast_ref::<Aborted>().is_some(), "{e:#}");
        assert!(format!("{e:#}").contains("second"), "{e:#}");
        assert!(at.join("first").exists() && !at.join("second").exists() && !at.join("third").exists());
        fs::remove_dir_all(&at).unwrap();
    }

    /// A folder left out is left out whole: what it holds is not restored,
    /// and is counted with it; one made afresh for it is taken away again.
    #[test]
    fn a_folder_left_out_takes_all_it_holds_with_it() {
        if as_root() {
            return;
        }
        let at = scratch("folder");
        let built = foreign(Built::new(), EntryType::Directory, "p", b"");
        let archive = built.entry(EntryType::Regular, "p/q.txt", &[], b"q").entry(EntryType::Directory, "p/r", &[], b"").entry(EntryType::Regular, "p/r/s.txt", &[], b"s").entry(EntryType::Regular, "after", &[], b"a").done();
        checks(&archive).unwrap();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |f| {
            assert!(f.folder && !f.changed, "{f:?}: made afresh, then taken away again");
            Decision::Skip
        })
        .unwrap();
        assert_eq!(unpacked.left, [Left { rel: "p".into(), folder: true, why: unpacked.left[0].why.clone(), changed: false, inside: 3 }]);
        assert!(!at.join("p").exists());
        assert_eq!(fs::read(at.join("after")).unwrap(), b"a");
        fs::remove_dir_all(&at).unwrap();
    }

    /// Where putting an entry back had already changed what was there, the
    /// failure says so: the phone's own is not promised to be as it was.
    #[test]
    fn a_failure_after_what_was_there_changed_says_so() {
        if as_root() {
            return;
        }
        let at = scratch("changed");
        // A folder where the archive holds a file: it goes first, and part
        // of it cannot, its inner folder being read-only.
        fs::create_dir_all(at.join("t/keep")).unwrap();
        fs::write(at.join("t/keep/f"), b"f").unwrap();
        fs::write(at.join("t/gone.txt"), b"g").unwrap();
        mode(&at.join("t/keep"), 0o555);
        let archive = Built::new().entry(EntryType::Regular, "t", &[], b"the backup's file").done();
        let mut asked = Vec::new();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |f| {
            asked.push(f.clone());
            Decision::Skip
        })
        .unwrap();
        mode(&at.join("t/keep"), 0o755);
        assert_eq!(asked.len(), 1);
        assert!(asked[0].changed, "what was there was changed before it failed: {:?}", asked[0]);
        assert!(unpacked.left[0].changed);
        assert!(at.join("t").is_dir() && !at.join(".t.skyward-restore").exists());
        fs::remove_dir_all(&at).unwrap();
    }

    /// A second name of a file left out is left out with it, and says why.
    #[test]
    fn a_second_name_of_a_file_left_out_says_why() {
        if as_root() {
            return;
        }
        let at = scratch("second-left");
        let archive = foreign(Built::new(), EntryType::Regular, "f", b"f").link(EntryType::Link, "g", "f").done();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |_| Decision::Skip).unwrap();
        assert_eq!(unpacked.left.len(), 2);
        assert_eq!(unpacked.left[1].rel, Path::new("g"));
        assert!(unpacked.left[1].why.starts_with("another name of f, which was left out"), "{}", unpacked.left[1].why);
        assert!(!at.join("g").exists());
        fs::remove_dir_all(&at).unwrap();
    }

    /// A link, a pipe or a file is made beside what is there and takes its
    /// place whole: one that fails leaves the phone's own as it was.
    #[test]
    fn an_entry_that_fails_leaves_what_was_there() {
        if as_root() {
            return;
        }
        let at = scratch("beside");
        for name in ["link", "pipe", "file"] {
            fs::write(at.join(name), b"the phone's own").unwrap();
        }
        let mut b = Builder::new(Vec::new());
        let mut header = Header::new_gnu();
        header.set_entry_type(EntryType::Symlink);
        header.set_mode(0o777);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_size(0);
        b.append_link(&mut header, "link", "/somewhere").unwrap();
        let built = foreign(Built(b), EntryType::Fifo, "pipe", b"");
        let archive = foreign(built, EntryType::Regular, "file", b"the backup's").done();
        let unpacked = unpack(&archive[..], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut |f| {
            assert!(!f.changed, "{f:?}");
            Decision::Skip
        })
        .unwrap();
        assert_eq!(unpacked.left.len(), 3);
        for name in ["link", "pipe", "file"] {
            assert_eq!(fs::read(at.join(name)).unwrap(), b"the phone's own", "{name}");
            assert!(!at.join(format!(".{name}.skyward-restore")).exists(), "{name}");
        }
        fs::remove_dir_all(&at).unwrap();
    }

    /// A failure of the archive itself, its contents cut short, stops the
    /// restore at once: nothing is asked.
    #[test]
    fn a_failure_of_the_archive_is_never_asked_about() {
        let at = scratch("stream");
        let archive = Built::new().entry(EntryType::Regular, "big", &[], &[7u8; 5000]).done();
        let e = unpack(&archive[..2048], &at, &Skipped::new(&[]), Others::Removed, &never(), &mut |_| {}, &mut unasked).unwrap_err();
        assert!(e.downcast_ref::<Aborted>().is_none(), "{e:#}");
        assert!(format!("{e:#}").contains("read it from the archive"), "{e:#}");
        assert!(!at.join("big").exists(), "a file cut short is not put in place");
        assert!(!at.join(".big.skyward-restore").exists(), "nor left beside it");
        fs::remove_dir_all(&at).unwrap();
    }

    /// Which failures are an entry's own: errors of the storage, the room,
    /// the keys and the filesystem are not, nor a read of the archive.
    #[test]
    fn failures_of_the_storage_the_room_or_the_keys_are_not_an_entry_s_own() {
        let path = Path::new("/data/x");
        let failed = |errno: i32| local(&anyhow::Error::new(io::Error::from_raw_os_error(errno)).context("write it").context("restore /data/x"), path);
        for errno in [libc::ENOSPC, libc::EIO, libc::EROFS, libc::ENOKEY, libc::EDQUOT] {
            assert_eq!(failed(errno), None, "errno {errno}");
        }
        for errno in [libc::EACCES, libc::EPERM, libc::EINVAL, libc::EEXIST, libc::ENOTEMPTY, libc::EBUSY] {
            assert!(failed(errno).is_some_and(|s| s.starts_with("write it: ")), "errno {errno}");
        }
        let read = anyhow::Error::new(io::Error::from_raw_os_error(libc::EACCES)).context(ArchiveRead);
        assert_eq!(local(&read, path), None, "a read of the archive stops it, whatever the error");
        assert_eq!(local(&anyhow::anyhow!("the archive holds a Continuous there"), path), None, "no system error: not the entry's own");
        let named = anyhow::Error::new(io::Error::from_raw_os_error(libc::EACCES)).context("take away /data/x").context("restore /data/x");
        assert_eq!(local(&named, path).as_deref(), Some("take away …: Permission denied (os error 13)"));
    }

    /// A restore waiting for an answer gets the one given; with none to
    /// come, the side that answers gone, it stops rather than waits on.
    #[test]
    fn a_restore_waiting_for_an_answer_never_waits_on_one_that_cannot_come() {
        let (answers, heard) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || (answer_from(&heard), answer_from(&heard)));
        answers.send(Decision::SkipSimilar).unwrap();
        drop(answers);
        assert_eq!(waiting.join().unwrap(), (Decision::SkipSimilar, Decision::Abort));
    }

    /// Mirror's count before anything is written is what finishing takes
    /// away after.
    #[test]
    fn what_a_mirror_takes_away_is_counted_before_it_is() {
        let at = scratch("mirror");
        let archive = Built::new().entry(EntryType::Directory, "DCIM", &[], b"").entry(EntryType::Regular, "DCIM/a.jpg", &[], b"aaaa").done();
        fs::create_dir_all(at.join("DCIM/old")).unwrap();
        fs::write(at.join("DCIM/old/b.jpg"), b"bbbbbb").unwrap();
        fs::write(at.join("DCIM/c.jpg"), b"cc").unwrap();
        fs::create_dir_all(at.join("Skyward/backups/1")).unwrap();
        fs::write(at.join("Skyward/backups/1/backup.toml"), b"kept").unwrap();
        let left = Skipped::new(&["Skyward".into()]);
        let survey = survey(&archive[..], &at, &left, &never(), &mut || {}).unwrap();
        assert_eq!(survey.would_take_away(&at, &left).unwrap().cleared, Cleared { entries: 3, bytes: 8 }, "DCIM/old with b.jpg, and c.jpg");
        unpack(&archive[..], &at, &left, Others::Removed, &never(), &mut |_| {}, &mut unasked).unwrap().finish(&at, &left).unwrap();
        assert!(!at.join("DCIM/old").exists() && !at.join("DCIM/c.jpg").exists());
        assert_eq!(fs::read(at.join("Skyward/backups/1/backup.toml")).unwrap(), b"kept");
        fs::remove_dir_all(&at).unwrap();
    }

    /// Erasing keeps what is left and the folders kept, emptied; the rest
    /// goes, and is counted.
    #[test]
    fn clearing_keeps_what_is_left_and_empties_the_folders_kept() {
        let at = scratch("clear");
        for (rel, data) in [("unencrypted/ref", &b"key"[..]), ("system/locksettings.db", b"lock"), ("system/packages.xml", b"pk"), ("media/0/DCIM/a.jpg", b"photo"), ("media/0/Android/data/com.x/f", b"x"), ("media/obb/com.x/main.obb", b"obb"), ("data/com.x/db", b"db")] {
            fs::create_dir_all(at.join(rel).parent().unwrap()).unwrap();
            fs::write(at.join(rel), data).unwrap();
        }
        let left = Skipped::new(&["unencrypted".into(), "system/locksettings.db".into(), "media".into()]).but(&["media/*/Android".into(), "media/obb".into()]);
        let mut told = Vec::new();
        let done = clear(&at, &left, &["media/*/Android", "media/*/Android/data", "media/obb"], &mut |rel| told.push(rel.to_path_buf())).unwrap();
        for stays in ["unencrypted/ref", "system/locksettings.db", "media/0/DCIM/a.jpg"] {
            assert!(at.join(stays).exists(), "{stays} stays");
        }
        for emptied in ["media/0/Android/data", "media/obb"] {
            assert!(at.join(emptied).is_dir() && fs::read_dir(at.join(emptied)).unwrap().count() == 0, "{emptied} stays, emptied");
        }
        for gone in ["system/packages.xml", "data"] {
            assert!(!at.join(gone).exists(), "{gone} goes");
        }
        assert_eq!(done, Cleared { entries: 8, bytes: 2 + 1 + 3 + 2 }, "{told:?}");
        fs::remove_dir_all(&at).unwrap();
    }
}
