//! Taking away what a folder holds and is not to keep, as a restore that
//! mirrors and an erase that keeps some do: one walk for both, and for
//! counting what would go before anything does. It goes the deepest first
//! and takes away one entry at a time, a folder only once it is empty, so
//! that what is kept inside a folder that goes keeps the folder and the
//! way to it; nothing is ever taken away whole. What it stays out of:
//! what the rules keep, what is mounted there, of another filesystem or a
//! part of the same one bound there, and a folder a key of its own begins
//! in, which only the system makes. Links are never followed. Where it
//! cannot tell what an entry is, it stops, and takes nothing more.

use crate::archive::{children, named, names, Cleared, Gone, GoneKind, Skipped};
use anyhow::{ensure, Context, Result};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// What tells, of an entry met on the way, whether a mount begins there,
/// and which key a folder's entries are encrypted with.
pub(crate) trait Bounds {
    fn mount_root(&self, path: &Path) -> Result<bool>;
    fn key(&self, path: &Path) -> Result<Option<Vec<u8>>>;
}

/// The kernel, which tells both.
pub(crate) struct Kernel;

impl Bounds for Kernel {
    fn mount_root(&self, path: &Path) -> Result<bool> {
        skyward_files::mount_root(path)
    }

    fn key(&self, path: &Path) -> Result<Option<Vec<u8>>> {
        crate::archive::key(path)
    }
}

/// What may go, and what stays.
#[derive(Clone, Copy)]
pub(crate) enum Rules<'a> {
    /// A restore's, once all it read is known to be the backup's: what the
    /// archive put back stays, a folder of it gone through; what is
    /// `skipped`, and what was `left` out as the user chose, stays with all
    /// it holds; a folder a key of its own begins in that the archive did
    /// not put back stays whole, as the system made it.
    Restore { held: &'a HashSet<PathBuf>, skipped: &'a Skipped, left: &'a [&'a Path] },
    /// An erase's: what `left` leaves stays with all it holds; a folder a
    /// key of its own begins in, one on the way to what is left, and those
    /// `kept` names stay, emptied of the rest.
    Clear { left: &'a Skipped, kept: &'a [Vec<String>] },
}

/// What becomes of an entry.
enum Fate {
    /// Left as it is, with all it holds.
    Stays,
    /// A folder that stays, what it holds judged entry by entry.
    Emptied,
    /// Taken away: a folder once all it holds is gone.
    Goes,
}

impl Rules<'_> {
    /// What becomes of the entry at `rel` that the rules tell by its place
    /// alone, before anything is asked of the filesystem about it.
    fn kept_by_place(&self, rel: &Path, folder: bool) -> bool {
        match self {
            Rules::Restore { held, skipped, left } => skipped.leaves(rel, folder) || left.iter().any(|l| rel.starts_with(l)) || (!folder && held.contains(rel)),
            Rules::Clear { left, .. } => left.leaves(rel, folder),
        }
    }

    /// What becomes of the entry at `rel`, a folder or not, one a key of
    /// its own begins in or not.
    fn fate(&self, rel: &Path, folder: bool, key_root: bool) -> Fate {
        match self {
            Rules::Restore { held, .. } => match (held.contains(rel), folder && key_root) {
                (true, _) if folder => Fate::Emptied,
                (true, _) => Fate::Stays,
                (false, true) => Fate::Stays,
                (false, false) => Fate::Goes,
            },
            Rules::Clear { left, kept } => {
                let names: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap_or_default()).collect();
                if folder && (key_root || left.leaves_inside(rel) || kept.iter().any(|k| named(k, &names))) {
                    Fate::Emptied
                } else {
                    Fate::Goes
                }
            }
        }
    }
}

/// A walk through a folder that counts or takes away.
pub(crate) struct Walk<'a> {
    root: &'a Path,
    /// The device the folder is on: a folder on another is another
    /// filesystem's.
    dev: u64,
    bounds: &'a dyn Bounds,
    rules: Rules<'a>,
    /// Taking away, rather than counting what would go.
    taking: bool,
    /// Where it takes away, only these may go: what the user agreed to.
    agreed: Option<&'a HashSet<PathBuf>>,
    /// What went, or would.
    pub done: Cleared,
    /// What would go, where counting, from the folder.
    pub found: HashSet<PathBuf>,
    /// The same, each with its kind and size as counted, in the order met:
    /// what the user is shown of what is agreed to (dev8.1).
    pub listed: Vec<Gone>,
    /// The first entry that stays inside a folder that would otherwise
    /// go, to say why that folder stays.
    pub first_kept: Option<PathBuf>,
    tell: &'a mut dyn FnMut(&Path),
}

impl<'a> Walk<'a> {
    pub(crate) fn new(root: &'a Path, bounds: &'a dyn Bounds, rules: Rules<'a>, tell: &'a mut dyn FnMut(&Path)) -> Result<Walk<'a>> {
        let dev = fs::symlink_metadata(root).with_context(|| format!("look at {}", root.display()))?.dev();
        Ok(Walk { root, dev, bounds, rules, taking: false, agreed: None, done: Cleared::default(), found: HashSet::new(), listed: Vec::new(), first_kept: None, tell })
    }

    /// Take away, rather than count; where `agreed` is given, only what it
    /// holds may go.
    pub(crate) fn taking(mut self, agreed: Option<&'a HashSet<PathBuf>>) -> Walk<'a> {
        self.taking = true;
        self.agreed = agreed;
        self
    }

    /// The key the folder at `rel` begins in, or is encrypted with.
    pub(crate) fn key(&self, rel: &Path) -> Result<Option<Vec<u8>>> {
        self.bounds.key(&self.root.join(rel))
    }

    /// Whether a mount begins at the entry at `rel`, its metadata `meta`.
    pub(crate) fn mounted(&self, rel: &Path, meta: &fs::Metadata) -> Result<bool> {
        Ok(!meta.file_type().is_symlink() && (meta.dev() != self.dev || self.bounds.mount_root(&self.root.join(rel))?))
    }

    /// Go through the folder at `rel`, the whole folder where `rel` is
    /// empty, whose entries are encrypted with `above`: whether all it
    /// holds went, or would go.
    pub(crate) fn folder(&mut self, rel: &Path, above: Option<&[u8]>) -> Result<bool> {
        let mut all = true;
        for (name, path, meta) in children(&self.root.join(rel))? {
            let rel = rel.join(&name);
            all &= self.entry(&rel, &path, &meta, above)?;
        }
        Ok(all)
    }

    /// What becomes of the entry at `rel`: whether it went, or would go.
    fn entry(&mut self, rel: &Path, path: &Path, meta: &fs::Metadata, above: Option<&[u8]>) -> Result<bool> {
        let folder = meta.is_dir();
        if self.rules.kept_by_place(rel, folder) || self.mounted(rel, meta)? {
            return Ok(self.kept(rel));
        }
        let own = if folder { self.bounds.key(path)? } else { None };
        let key_root = folder && own.as_deref() != above;
        match self.rules.fate(rel, folder, key_root) {
            Fate::Stays => Ok(self.kept(rel)),
            Fate::Emptied => {
                self.folder(rel, own.as_deref())?;
                Ok(false)
            }
            Fate::Goes => {
                if folder && !self.folder(rel, own.as_deref())? {
                    return Ok(false);
                }
                self.take(rel, path, meta)?;
                Ok(true)
            }
        }
    }

    fn kept(&mut self, rel: &Path) -> bool {
        if self.first_kept.is_none() {
            self.first_kept = Some(rel.to_path_buf());
        }
        false
    }

    fn take(&mut self, rel: &Path, path: &Path, meta: &fs::Metadata) -> Result<()> {
        if self.taking {
            if let Some(agreed) = self.agreed {
                ensure!(agreed.contains(rel), "{} was not counted when taking away what the backup does not hold was agreed to; nothing more is taken away", path.display());
            }
            match meta.is_dir() {
                true => fs::remove_dir(path),
                false => fs::remove_file(path),
            }
            .with_context(|| format!("take away {}", path.display()))?;
            (self.tell)(rel);
        } else {
            self.found.insert(rel.to_path_buf());
            let kind = match meta.file_type() {
                t if t.is_dir() => GoneKind::Folder,
                t if t.is_file() => GoneKind::File,
                t if t.is_symlink() => GoneKind::Link,
                _ => GoneKind::Other,
            };
            self.listed.push(Gone { rel: rel.to_path_buf(), kind, bytes: if meta.is_file() { meta.len() } else { 0 } });
        }
        self.done.entries += 1;
        if meta.is_file() {
            self.done.bytes += meta.len();
        }
        Ok(())
    }
}

/// The patterns `kept` names, as the rules take them.
pub(crate) fn patterns(kept: &[&str]) -> Vec<Vec<String>> {
    kept.iter().map(|k| names(k)).collect()
}

#[cfg(test)]
mod tests {
    //! The walks of a restore and an erase over trees as phones keep them.
    //! Mounts are the kernel's own where a test binds a folder (run those
    //! in a mount namespace of their own, `unshare -rm`); the keys folders
    //! begin in are not: this computer's filesystem has none, so where a
    //! key begins is told by [`Fake`], and what that shows is the walk's
    //! handling of what it is told, not fscrypt's.
    use super::*;
    use crate::archive::{self, Decision, Failure, Others, Survey};
    use crate::layout;
    use std::sync::atomic::AtomicBool;

    fn scratch(test: &str) -> PathBuf {
        let at = std::env::temp_dir().join(format!("skyward-prune-{test}-{}", std::process::id()));
        if fs::symlink_metadata(&at).is_ok() {
            fs::remove_dir_all(&at).unwrap();
        }
        fs::create_dir_all(&at).unwrap();
        at
    }

    fn put(at: &Path, rel: &str, holds: &[u8]) {
        let path = at.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, holds).unwrap();
    }

    fn folder(at: &Path, rel: &str) {
        fs::create_dir_all(at.join(rel)).unwrap();
    }

    /// Where keys begin, each folder by where it is from the tree's top
    /// with a key of its own, the top's too: a folder's key is that of the
    /// nearest such folder it is in. And where mounts begin besides those
    /// the kernel knows. A folder in `broken` cannot be asked about.
    #[derive(Default)]
    struct Fake {
        root: PathBuf,
        keys: Vec<(&'static str, u8)>,
        mounts: Vec<&'static str>,
        broken: Vec<&'static str>,
    }

    impl Bounds for Fake {
        fn mount_root(&self, path: &Path) -> Result<bool> {
            Ok(self.mounts.iter().any(|m| self.root.join(m) == path) || skyward_files::mount_root(path)?)
        }

        fn key(&self, path: &Path) -> Result<Option<Vec<u8>>> {
            let rel = path.strip_prefix(&self.root).unwrap();
            ensure!(!self.broken.iter().any(|b| Path::new(b) == rel), "read how {} is encrypted: Permission denied", path.display());
            let nearest = self.keys.iter().filter(|(k, _)| rel.starts_with(k)).max_by_key(|(k, _)| Path::new(k).components().count());
            Ok(nearest.map(|(_, key)| vec![*key]))
        }
    }

    fn never() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn archive_of(tree: &Path, skipped: &Skipped) -> Vec<u8> {
        let mut out = Vec::new();
        archive::pack(tree, skipped, &mut out, &never(), &mut |_| {}).unwrap();
        out
    }

    fn survey(archive: &[u8], root: &Path, skipped: &Skipped) -> Survey {
        archive::survey(archive, root, skipped, &never(), &mut || {}).unwrap()
    }

    fn unasked(f: &Failure) -> Decision {
        panic!("nothing should fail: {f:?}")
    }

    fn there(at: &Path, rel: &str) -> bool {
        fs::symlink_metadata(at.join(rel)).is_ok()
    }

    /// Mirror internal storage at `phone` from what `backup` holds, the
    /// user agreeing to what is counted: what was counted, and what went.
    fn mirror(backup: &Path, phone: &Path, bounds: &dyn Bounds, decide: &mut dyn FnMut(&Failure) -> Decision) -> (Cleared, Cleared) {
        let skipped = layout::backup_storage_skipped();
        let archive = archive_of(backup, &skipped);
        let preview = survey(&archive, phone, &skipped).would_take_away_with(phone, &skipped, bounds).unwrap();
        let unpacked = archive::unpack_with(&archive[..], phone, &skipped, Others::Agreed(preview.agreed), bounds, &never(), &mut |_| {}, decide).unwrap();
        let mut taken = unpacked.taken;
        taken += unpacked.finish_with(phone, &skipped, bounds).unwrap();
        (preview.cleared, taken)
    }

    /// Internal storage as a phone keeps it: users 0 and 10, each with a
    /// key of their own, their apps' folders and Skyward's folders, and
    /// the shared obb folder.
    fn storage(at: &Path) -> Fake {
        for user in ["0", "10"] {
            put(at, &format!("{user}/DCIM/Camera/IMG_0001.jpg"), b"photo");
            put(at, &format!("{user}/Android/data/com.example/files/f"), b"app");
            put(at, &format!("{user}/Android/obb/com.example/main.obb"), b"obb");
            put(at, &format!("{user}/Android/media/com.example/m"), b"media");
        }
        put(at, "obb/com.example/main.obb", b"shared obb");
        Fake { root: at.to_path_buf(), keys: vec![("", 1), ("0", 2), ("10", 3)], ..Fake::default() }
    }

    /// A backup's Skyward folder is never in it: on a phone that has made
    /// backups since, mirroring takes away the rest of Skyward's folder
    /// and keeps the backups, and the folder they are in.
    #[test]
    fn mirroring_keeps_backups_made_inside_a_folder_the_backup_does_not_hold() {
        let at = scratch("skyward-backups");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        storage(&backup);
        let bounds = Fake { root: phone.clone(), ..storage(&phone) };
        put(&phone, "0/Skyward/backups/20261201-100000/backup.toml", b"a backup");
        put(&phone, "0/Skyward/other.txt", b"mine");
        put(&phone, "0/Skyward/backups2/x", b"mine too");
        put(&phone, "10/Skyward/notes.txt", b"no backups here");
        let (counted, taken) = mirror(&backup, &phone, &bounds, &mut unasked);
        assert!(there(&phone, "0/Skyward/backups/20261201-100000/backup.toml"), "the backups stay");
        for gone in ["0/Skyward/other.txt", "0/Skyward/backups2", "10/Skyward"] {
            assert!(!there(&phone, gone), "{gone} goes");
        }
        assert!(there(&phone, "0/Skyward"), "the folder the backups are in stays");
        // other.txt, backups2 with x, notes.txt with the folder it is in.
        assert_eq!(counted, Cleared { entries: 5, bytes: 4 + 8 + 15 });
        assert_eq!(taken, counted, "what goes is what was counted");
        for user in ["0", "10"] {
            assert!(there(&phone, &format!("{user}/Android/data/com.example/files/f")) && there(&phone, &format!("{user}/Android/obb/com.example/main.obb")));
        }
        assert!(there(&phone, "obb/com.example/main.obb"));
        fs::remove_dir_all(&at).unwrap();
    }

    /// What was left out as the user chose stays, with all it holds; and
    /// so less goes than was counted, which was counted as though it went.
    #[test]
    fn what_was_left_out_stays_and_less_goes_than_was_counted() {
        let at = scratch("left-less");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        storage(&backup);
        put(&backup, "0/Music/a/b/song.mp3", b"the backup's song");
        let mut bounds = storage(&phone);
        bounds.root = phone.clone();
        // A folder a key of its own begins in where the backup has a file:
        // the file fails on its own, and is left out as the user chooses.
        bounds.keys.push(("0/Music/a/b/song.mp3", 7));
        put(&phone, "0/Music/a/b/song.mp3/inside", b"the phone's");
        put(&phone, "0/Music/a/b/other.mp3", b"other");
        put(&phone, "0/Music/a/c.mp3", b"c");
        let mut asked = Vec::new();
        let mut skip = |f: &Failure| {
            asked.push((f.rel.clone(), f.why.clone(), f.changed));
            Decision::Skip
        };
        let (counted, taken) = mirror(&backup, &phone, &bounds, &mut skip);
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].0, Path::new("0/Music/a/b/song.mp3"));
        assert!(asked[0].1.contains("key of its own") && !asked[0].2, "{asked:?}");
        assert_eq!(fs::read(phone.join("0/Music/a/b/song.mp3/inside")).unwrap(), b"the phone's", "what was left out stays as it was");
        assert!(!there(&phone, "0/Music/a/b/other.mp3") && !there(&phone, "0/Music/a/c.mp3"));
        assert_eq!(counted, Cleared { entries: 3, bytes: 11 + 5 + 1 });
        assert_eq!(taken, Cleared { entries: 2, bytes: 5 + 1 });
        fs::remove_dir_all(&at).unwrap();
    }


    /// The walk itself, told an entry deep inside folders none of which
    /// were put back was left out: the entry and the way to it stay, what
    /// is beside them goes.
    #[test]
    fn an_entry_left_out_deep_inside_keeps_the_way_to_it() {
        let at = scratch("left-way");
        put(&at, "x/y/z", b"left out");
        put(&at, "x/y/other", b"goes");
        put(&at, "x/w", b"goes");
        put(&at, "v/u", b"goes");
        let held = HashSet::new();
        let skipped = Skipped::new(&[]);
        let left = [Path::new("x/y/z")];
        let bounds = Fake { root: at.clone(), ..Fake::default() };
        let mut quiet = |_: &Path| {};
        let mut walk = Walk::new(&at, &bounds, Rules::Restore { held: &held, skipped: &skipped, left: &left }, &mut quiet).unwrap().taking(None);
        walk.folder(Path::new(""), None).unwrap();
        assert!(there(&at, "x/y/z"));
        assert!(!there(&at, "x/y/other") && !there(&at, "x/w") && !there(&at, "v"));
        // x/y/other, x/w, v/u and v.
        assert_eq!(walk.done, Cleared { entries: 4, bytes: 12 });
        fs::remove_dir_all(&at).unwrap();
    }

    /// A folder a key of its own begins in, deep inside one that goes,
    /// stays whole in a restore, and so does the way to it; one a mount
    /// begins at stays too. A folder that cannot be asked about stops the
    /// walk before anything goes.
    #[test]
    fn keys_and_mounts_inside_a_folder_that_goes_keep_it() {
        let at = scratch("bounds");
        put(&at, "a/b/ce/secret", b"s");
        put(&at, "a/b/plain", b"p");
        put(&at, "a/mnt/theirs", b"t");
        put(&at, "a/c", b"c");
        put(&at, "d/e", b"e");
        let held = HashSet::new();
        let skipped = Skipped::new(&[]);
        let bounds = Fake { root: at.clone(), keys: vec![("", 1), ("a/b/ce", 9)], mounts: vec!["a/mnt"], broken: vec![] };
        let rules = Rules::Restore { held: &held, skipped: &skipped, left: &[] };
        let mut quiet = |_: &Path| {};
        let mut count = Walk::new(&at, &bounds, rules, &mut quiet).unwrap();
        count.folder(Path::new(""), Some(&[1])).unwrap();
        let mut quiet_too = |_: &Path| {};
        let mut walk = Walk::new(&at, &bounds, rules, &mut quiet_too).unwrap().taking(Some(&count.found));
        walk.folder(Path::new(""), Some(&[1])).unwrap();
        assert!(there(&at, "a/b/ce/secret") && there(&at, "a/mnt/theirs"), "the key's folder and the mount stay whole");
        assert!(!there(&at, "a/b/plain") && !there(&at, "a/c") && !there(&at, "d"));
        assert_eq!(walk.done, count.done);
        assert_eq!(walk.done, Cleared { entries: 4, bytes: 3 });
        // Erasing, the key's folder stays and is emptied.
        let left = Skipped::new(&[]);
        archive::clear_with(&at, &left, &[], &bounds, &mut |_| {}).unwrap();
        assert!(there(&at, "a/b/ce") && !there(&at, "a/b/ce/secret") && there(&at, "a/mnt/theirs"));
        // A folder that cannot be asked about: nothing goes.
        put(&at, "f/g", b"g");
        put(&at, "h/i/j", b"j");
        let broken = Fake { root: at.clone(), keys: vec![("", 1)], broken: vec!["h/i"], ..Fake::default() };
        let e = archive::clear_with(&at, &left, &[], &broken, &mut |_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("Permission denied"), "{e:#}");
        assert!(there(&at, "f/g") && there(&at, "h/i/j"), "nothing went");
        fs::remove_dir_all(&at).unwrap();
    }

    /// Links are not followed: a link to what stays goes as a link, and a
    /// second name of a file that stays goes as a name, the file staying.
    #[test]
    fn links_and_second_names_go_and_what_they_name_stays() {
        let at = scratch("links");
        put(&at, "keep/precious", b"precious");
        put(&at, "gone/x", b"x");
        std::os::unix::fs::symlink(at.join("keep"), at.join("gone/to-keep")).unwrap();
        std::os::unix::fs::symlink("/", at.join("gone/to-root")).unwrap();
        fs::hard_link(at.join("keep/precious"), at.join("gone/second")).unwrap();
        let left = Skipped::new(&["keep".into()]);
        let bounds = Fake { root: at.clone(), ..Fake::default() };
        let done = archive::clear_with(&at, &left, &[], &bounds, &mut |_| {}).unwrap();
        assert!(!there(&at, "gone"));
        assert_eq!(fs::read(at.join("keep/precious")).unwrap(), b"precious");
        // gone, x, the two links and the second name.
        assert_eq!(done.entries, 5);
        fs::remove_dir_all(&at).unwrap();
    }

    /// Where the backup holds a file in the place of a folder the phone
    /// has, the folder goes only where all it holds may: not where it
    /// holds backups, which stay and keep it, nor, merging, where it holds
    /// anything; and then nothing of it went.
    #[test]
    fn a_file_in_the_place_of_a_folder_holding_what_stays_fails_on_its_own() {
        let at = scratch("conflict");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        storage(&backup);
        put(&backup, "0/Skyward", b"a file");
        put(&backup, "0/Notes", b"a file too");
        let bounds = Fake { root: phone.clone(), ..storage(&phone) };
        put(&phone, "0/Skyward/backups/1/backup.toml", b"a backup");
        put(&phone, "0/Skyward/other", b"mine");
        put(&phone, "0/Notes/a.txt", b"a");
        let skipped = layout::backup_storage_skipped();
        let archive = archive_of(&backup, &skipped);
        for others in [Others::Kept, Others::Removed] {
            let mut failed = Vec::new();
            let unpacked = archive::unpack_with(&archive[..], &phone, &skipped, others.clone(), &bounds, &never(), &mut |_| {}, &mut |f| {
                assert!(!f.changed, "{f:?}");
                failed.push((f.rel.clone(), f.why.clone()));
                Decision::Skip
            })
            .unwrap();
            assert!(there(&phone, "0/Skyward/backups/1/backup.toml") && there(&phone, "0/Skyward/other"), "nothing of it went ({others:?})");
            let skyward = failed.iter().find(|(rel, _)| rel == Path::new("0/Skyward")).expect("the folder with backups stays");
            let why = if others == Others::Kept { "holds what the backup does not" } else { "Skyward/backups" };
            assert!(skyward.1.contains(why) && skyward.1.contains("stays"), "{}", skyward.1);
            match others {
                Others::Kept => {
                    assert_eq!(failed.len(), 2, "merging keeps what the folder holds: {failed:?}");
                    assert!(there(&phone, "0/Notes/a.txt"));
                }
                _ => {
                    assert_eq!(failed.len(), 1, "{failed:?}");
                    assert_eq!(fs::read(phone.join("0/Notes")).unwrap(), b"a file too", "a folder all of which may go gives way");
                    assert_eq!(unpacked.taken, Cleared { entries: 1, bytes: 1 });
                }
            }
        }
        fs::remove_dir_all(&at).unwrap();
    }

    /// Mirrored, the folder a file takes the place of goes with what was
    /// counted in it, and what went is what was counted.
    #[test]
    fn a_folder_a_file_takes_the_place_of_is_counted_before_it_goes() {
        let at = scratch("conflict-counted");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        storage(&backup);
        put(&backup, "0/Notes", b"a file");
        let bounds = Fake { root: phone.clone(), ..storage(&phone) };
        put(&phone, "0/Notes/a/b.txt", b"bb");
        put(&phone, "0/Notes/c.txt", b"c");
        let (counted, taken) = mirror(&backup, &phone, &bounds, &mut unasked);
        assert_eq!(fs::read(phone.join("0/Notes")).unwrap(), b"a file");
        assert_eq!(counted, Cleared { entries: 3, bytes: 3 });
        assert_eq!(taken, counted);
        fs::remove_dir_all(&at).unwrap();
    }

    /// What anything else has under the names a restore makes its entries
    /// beside them by is not taken away; long names are put back too.
    #[test]
    fn names_made_beside_entries_take_nothing_of_anyone_s() {
        let at = scratch("beside");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        let long = "n".repeat(250);
        put(&backup, "f", b"the backup's");
        put(&backup, &long, b"long");
        put(&phone, ".f.skyward-restore", b"someone's");
        put(&phone, ".f.skyward-restore.1/inside", b"someone's folder");
        let skipped = Skipped::new(&[]);
        let archive = archive_of(&backup, &skipped);
        let bounds = Fake { root: phone.clone(), ..Fake::default() };
        let unpacked = archive::unpack_with(&archive[..], &phone, &skipped, Others::Kept, &bounds, &never(), &mut |_| {}, &mut unasked).unwrap();
        assert_eq!(fs::read(phone.join("f")).unwrap(), b"the backup's");
        assert_eq!(fs::read(phone.join(&long)).unwrap(), b"long");
        assert_eq!(fs::read(phone.join(".f.skyward-restore")).unwrap(), b"someone's");
        assert!(there(&phone, ".f.skyward-restore.1/inside"));
        assert_eq!(fs::read_dir(&phone).unwrap().count(), 4, "nothing else is left beside them");
        assert_eq!(unpacked.taken, Cleared::default());
        fs::remove_dir_all(&at).unwrap();
    }

    /// dev8.1: the entries shown before mirroring are those agreed to, one
    /// for one, counted in the same walk: as many as the count, files,
    /// folders and links each said as what they are, in the order of their
    /// paths, and nothing the rules keep (Android, obb, the backups).
    #[test]
    fn the_entries_listed_before_mirroring_are_those_counted_and_agreed_to() {
        for extra in [0usize, 1, 20, 21, 500] {
            let at = scratch(&format!("listed-{extra}"));
            let (backup, phone) = (at.join("backup"), at.join("phone"));
            storage(&backup);
            let bounds = Fake { root: phone.clone(), ..storage(&phone) };
            put(&phone, "0/Skyward/backups/20261202-153841/backup.toml", b"kept");
            for k in 0..extra {
                put(&phone, &format!("0/Extra/{k:04}.bin"), &[7; 3]);
            }
            if extra > 0 {
                folder(&phone, "0/Extra/empty folder");
                std::os::unix::fs::symlink("0001.bin", phone.join("0/Extra/link")).unwrap();
            }
            let skipped = layout::backup_storage_skipped();
            let archive = archive_of(&backup, &skipped);
            let preview = survey(&archive, &phone, &skipped).would_take_away_with(&phone, &skipped, &bounds).unwrap();
            let n = preview.cleared.entries as usize;
            assert_eq!(preview.listed.len(), n, "{extra}: as many listed as counted");
            assert_eq!(preview.agreed.len(), n, "{extra}: as many agreed to");
            assert!(preview.listed.iter().all(|g| preview.agreed.holds(&g.rel)), "{extra}: each listed is agreed to");
            assert!(preview.listed.windows(2).all(|w| w[0].rel < w[1].rel), "{extra}: in the order of their paths, each once");
            assert_eq!(preview.listed.iter().map(|g| g.bytes).sum::<u64>(), preview.cleared.bytes);
            assert!(preview.listed.iter().all(|g| !g.rel.starts_with("0/Android") && !g.rel.starts_with("obb") && !g.rel.starts_with("0/Skyward/backups")), "{extra}: nothing kept is listed");
            if extra == 0 {
                assert!(preview.listed.is_empty());
            } else {
                // The extra files, the folder holding them, the empty
                // folder and the link.
                assert_eq!(n, extra + 3, "{extra}");
                let kind = |rel: &str| preview.listed.iter().find(|g| g.rel == Path::new(rel)).map(|g| g.kind);
                assert_eq!(kind("0/Extra"), Some(archive::GoneKind::Folder));
                assert_eq!(kind("0/Extra/empty folder"), Some(archive::GoneKind::Folder));
                assert_eq!(kind("0/Extra/link"), Some(archive::GoneKind::Link));
                assert_eq!(kind("0/Extra/0000.bin"), Some(archive::GoneKind::File));
            }
            let list = archive::preview_list(&phone, &preview, "2026-12-02");
            assert_eq!(list.lines().count(), n + 3, "{extra}: a line an entry, after three");
            assert_eq!(list.lines().next(), Some("# preview: 2026-12-02"), "the preview it is, first");
            assert!(list.lines().nth(3).is_none_or(|l| l.split('\t').count() == 3));
            // The phone is as it was: counting takes nothing away.
            assert!(there(&phone, "0/Extra") == (extra > 0));
            fs::remove_dir_all(&at).unwrap();
        }
    }

    /// dev8.2: a list saved takes the place of an earlier preview's whole or
    /// not at all; where it is not saved, an earlier list that could not be
    /// taken away is said, and is told apart by the preview its first line
    /// names; how the user answered is said at the end of that preview's
    /// list only.
    #[test]
    fn a_preview_list_is_never_taken_for_another_s() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new().prefix("skyward-preview-").tempdir().unwrap();
        let run = dir.path().join("run");
        fs::create_dir(&run).unwrap();
        let at = run.join("mirror-preview.txt");
        let part = run.join("mirror-preview.txt.part");
        // An earlier list, and a part an earlier write left: both go.
        fs::write(&at, "# preview: backup-1 at 1000\n").unwrap();
        fs::write(&part, "# preview: half\n").unwrap();
        let saved = archive::save_preview_list(&at, "# preview: backup-1 at 2000\nfile\t3\t0/a\n");
        assert_eq!(saved, archive::ListSaved { saved: Ok(()), earlier: None });
        assert!(fs::read_to_string(&at).unwrap().starts_with("# preview: backup-1 at 2000\n"));
        assert!(!part.exists(), "nothing is left beside it");
        archive::mark_preview_list(&at, "backup-1 at 2000", "cancelled, nothing written").unwrap();
        assert!(fs::read_to_string(&at).unwrap().ends_with("# answer: cancelled, nothing written\n"));
        assert!(archive::mark_preview_list(&at, "backup-1 at 1000", "agreed").is_err(), "another preview's list is left as it is");
        // The folder read-only: the earlier list cannot be taken away nor a
        // new one written. Not saved, and the earlier one said to remain.
        fs::set_permissions(&run, fs::Permissions::from_mode(0o555)).unwrap();
        let saved = archive::save_preview_list(&at, "# preview: backup-1 at 3000\n");
        fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
        let why = saved.saved.clone().unwrap_err();
        assert!(why.contains("write ") && why.contains("Permission denied"), "{why}");
        assert!(saved.earlier.as_deref().is_some_and(|e| e.contains("take away") && e.contains("mirror-preview.txt")), "{saved:?}");
        assert!(fs::read_to_string(&at).unwrap().starts_with("# preview: backup-1 at 2000\n"), "the earlier list stays, telling which it is");
        // Nothing can be put in its place (a folder there): what was written
        // beside goes, and no list is left to be taken for this one.
        fs::remove_file(&at).unwrap();
        fs::create_dir(&at).unwrap();
        let saved = archive::save_preview_list(&at, "# preview: backup-1 at 4000\n");
        assert!(saved.saved.as_ref().unwrap_err().contains("put "), "{saved:?}");
        assert!(saved.earlier.is_some(), "what is at the path could not be taken away");
        assert!(!part.exists(), "what was written beside went");
        fs::remove_dir(&at).unwrap();
        // Taken away before a restore that makes no list (a merge).
        fs::write(&at, "# preview: backup-1 at 2000\n").unwrap();
        assert!(archive::clear_preview_list(&at).is_ok() && !at.exists());
        assert!(archive::clear_preview_list(&at).is_ok(), "none there is no failure");
    }

    /// A name of any bytes shows whole, on one line, and unlike any other.
    #[test]
    fn names_of_any_bytes_show_whole_on_one_line() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let shown = |b: &[u8]| archive::shown_path(Path::new(OsStr::from_bytes(b)));
        assert_eq!(shown("0/Музыка/песня 1.mp3".as_bytes()), "0/Музыка/песня 1.mp3", "letters of any script and spaces as they are");
        assert_eq!(shown("0/写真/日本.jpg".as_bytes()), "0/写真/日本.jpg");
        assert_eq!(shown(b"0/a\nb"), "0/a\\x0ab", "a newline does not break the line");
        assert_eq!(shown(b"0/tab\there"), "0/tab\\x09here");
        assert_eq!(shown(b"0/esc\x1b[31m"), "0/esc\\x1b[31m", "no terminal escapes");
        assert_eq!(shown(b"0/bad\xff\xfe.bin"), "0/bad\\xff\\xfe.bin", "bytes that are not UTF-8");
        assert_eq!(shown(b"0/back\\slash"), "0/back\\\\slash", "a backslash doubled, so none reads as an escape");
        assert_ne!(shown(b"0/a\\x0ab"), shown(b"0/a\nb"), "no two names look alike");
        assert_eq!(shown("0/\u{0085}next".as_bytes()), "0/\\x85next");
        assert_eq!(shown("0/\u{2028}sep".as_bytes()), "0/\u{2028}sep", "a separator that is no control character stays");
        let long = format!("0/{}", "очень длинное имя ".repeat(40));
        assert_eq!(shown(long.as_bytes()), long, "a long path whole");
    }

    /// What appears after the user agreed, and was not counted then, is
    /// not taken away: nothing is, and the restore says so.
    #[test]
    fn what_was_not_agreed_to_is_not_taken_away() {
        let at = scratch("agreed");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        storage(&backup);
        let bounds = Fake { root: phone.clone(), ..storage(&phone) };
        put(&phone, "0/old.txt", b"counted");
        let skipped = layout::backup_storage_skipped();
        let archive = archive_of(&backup, &skipped);
        let preview = survey(&archive, &phone, &skipped).would_take_away_with(&phone, &skipped, &bounds).unwrap();
        assert_eq!(preview.cleared, Cleared { entries: 1, bytes: 7 });
        put(&phone, "0/new.txt", b"since");
        let unpacked = archive::unpack_with(&archive[..], &phone, &skipped, Others::Agreed(preview.agreed), &bounds, &never(), &mut |_| {}, &mut unasked).unwrap();
        let e = unpacked.finish_with(&phone, &skipped, &bounds).unwrap_err();
        assert!(format!("{e:#}").contains("not counted"), "{e:#}");
        assert!(there(&phone, "0/old.txt") && there(&phone, "0/new.txt"), "nothing went");
        fs::remove_dir_all(&at).unwrap();
    }

    /// The data partition as a phone keeps it, with the keys each user's
    /// folders begin in: erasing it keeping its keys takes the apps, their
    /// data and folders in internal storage, the system's settings and its
    /// caches; and keeps the keys, the secure world's, the second system,
    /// lost+found, the users' own files and the backups, the folders keys
    /// begin in and the apps' folders, emptied.
    #[test]
    fn erasing_the_data_partition_keeping_its_keys_on_a_phone_s_tree() {
        let at = scratch("preserve-keys");
        let tee = ["vendor/tzstorage".to_string(), "vendor/qtee".to_string(), "vendor_de/*/facedata".to_string()];
        for (rel, holds) in [
            ("unencrypted/ref", "key"),
            ("misc/vold/user_keys/ce/0/current/encrypted_key", "key"),
            ("misc/keystore/persistent.sqlite", "key"),
            ("misc/gatekeeper/0", "key"),
            ("misc/wifi/WifiConfigStore.xml", "goes"),
            ("system/locksettings.db", "key"),
            ("system/locksettings.db-wal", "key"),
            ("system/packages.xml", "goes"),
            ("system/package_cache/1/x", "goes"),
            ("system_de/0/spblob/0.pwd", "key"),
            ("system_de/0/settings.xml", "goes"),
            ("vendor/tzstorage/x", "tee"),
            ("vendor/qtee/x", "tee"),
            ("vendor/wifi/x", "goes"),
            ("vendor_de/0/fpdata/user.db", "tee"),
            ("vendor_de/0/facedata/x", "tee"),
            ("vendor_de/0/other", "goes"),
            ("skyward/systems/1/system.img", "second"),
            ("skyward/other", "goes"),
            ("lost+found/#12", "fs"),
            ("dalvik-cache/arm64/x", "goes"),
            ("app/~~x/com.example-1/base.apk", "goes"),
            ("user/0/com.example/files/db", "goes"),
            ("user/10/com.example/files/db", "goes"),
            ("user_de/0/com.example/db", "goes"),
            ("data/com.example/files/db", "goes"),
            ("media/0/DCIM/a.jpg", "mine"),
            ("media/0/Skyward/backups/1/backup.toml", "backup"),
            ("media/0/Skyward/other", "mine"),
            ("media/0/Android/data/com.example/f", "goes"),
            ("media/0/Android/obb/com.example/o", "goes"),
            ("media/0/Android/media/com.example/m", "goes"),
            ("media/10/Android/data/com.example/f", "goes"),
            ("media/10/Download/b.pdf", "mine"),
            ("media/obb/com.example/main.obb", "goes"),
        ] {
            put(&at, rel, holds.as_bytes());
        }
        folder(&at, "user_de/10");
        let bounds = Fake {
            root: at.clone(),
            keys: vec![("", 1), ("user/0", 2), ("user/10", 3), ("user_de/0", 4), ("user_de/10", 5), ("media/0", 2), ("media/10", 3), ("system_de/0", 4), ("vendor_de/0", 4), ("misc/vold", 0)],
            ..Fake::default()
        };
        let left = layout::preserve_keys_left(&tee);
        archive::clear_with(&at, &left, &layout::APPS_SHARED_FOLDERS, &bounds, &mut |_| {}).unwrap();
        let mut stayed = Vec::new();
        let mut walk = vec![at.clone()];
        while let Some(dir) = walk.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk.push(path.clone());
                } else {
                    stayed.push((path.strip_prefix(&at).unwrap().to_path_buf(), fs::read_to_string(&path).unwrap()));
                }
            }
        }
        assert!(stayed.iter().all(|(_, holds)| holds != "goes"), "{stayed:?}");
        assert_eq!(stayed.len(), 17, "every key, the secure world's, the second system, lost+found, the users' own files and the backup: {stayed:?}");
        for kept in ["user/0", "user/10", "user_de/0", "user_de/10", "media/0/Android/data", "media/0/Android/obb", "media/0/Android/media", "media/10/Android/data", "media/obb", "system_de/0", "vendor_de/0"] {
            assert!(at.join(kept).is_dir(), "{kept} stays, emptied");
        }
        for gone in ["app", "data/com.example", "dalvik-cache/arm64", "system/package_cache", "skyward/other", "misc/wifi"] {
            assert!(!there(&at, gone), "{gone} goes");
        }
        fs::remove_dir_all(&at).unwrap();
    }

    /// Erasing internal storage's users' own files takes them, and the
    /// rest of Skyward's folder, from every user, and keeps the apps'
    /// folders, the shared obb folder and the backups.
    #[test]
    fn erasing_the_users_files_keeps_the_apps_folders_and_the_backups() {
        let at = scratch("media-advanced");
        let mut bounds = storage(&at);
        bounds.root = at.clone();
        put(&at, "0/Skyward/backups/1/backup.toml", b"a backup");
        put(&at, "0/Skyward/other", b"mine");
        put(&at, "10/Androids/x", b"mine");
        put(&at, "10/Skyward/backups2/y", b"mine");
        archive::clear_with(&at, &layout::media_wipe_left(), &[], &bounds, &mut |_| {}).unwrap();
        for kept in ["0/Skyward/backups/1/backup.toml", "0/Android/data/com.example/files/f", "10/Android/obb/com.example/main.obb", "obb/com.example/main.obb"] {
            assert!(there(&at, kept), "{kept} stays");
        }
        for gone in ["0/DCIM", "10/DCIM", "0/Skyward/other", "10/Androids", "10/Skyward/backups2"] {
            assert!(!there(&at, gone), "{gone} goes");
        }
        // A folder on the way to where backups are kept stays, emptied, as
        // erasing has always left such folders.
        assert_eq!(fs::read_dir(at.join("10/Skyward")).unwrap().count(), 0);
        assert!(there(&at, "0") && there(&at, "10"), "the users' folders, where their keys begin, stay");
        fs::remove_dir_all(&at).unwrap();
    }

    /// Bind a folder of the same filesystem at `on`.
    /// Restore by merge, asked about each entry that fails, the answers
    /// told: what was left out, with why.
    fn merge(backup: &Path, phone: &Path, bounds: &dyn Bounds) -> (Vec<(PathBuf, String)>, archive::Unpacked) {
        let skipped = layout::backup_storage_skipped();
        let archive = archive_of(backup, &skipped);
        let mut asked = Vec::new();
        let mut decide = |f: &Failure| {
            asked.push((f.rel.clone(), f.why.clone()));
            Decision::Skip
        };
        let unpacked = archive::unpack_with(&archive[..], phone, &skipped, Others::Kept, bounds, &never(), &mut |_| {}, &mut decide).unwrap();
        (asked, unpacked)
    }

    // The audit of what a restore writes before stage E: a folder of the
    // backup that the phone has with a filesystem mounted at it is not
    // written into, nor given the backup's owner and labels; the user is
    // asked, and what the backup holds inside it is left out with it.
    #[test]
    fn a_restore_writes_nothing_into_a_folder_a_filesystem_is_mounted_at() {
        let at = scratch("write-mounted");
        let (backup, phone) = (at.join("backup"), at.join("phone"));
        storage(&backup);
        put(&backup, "0/Music/song.mp3", b"the backup's song");
        put(&backup, "0/Music/deep/more.mp3", b"more");
        let bounds = Fake { root: phone.clone(), mounts: vec!["0/Music"], ..storage(&phone) };
        put(&phone, "0/Music/mine.mp3", b"the mount's own");
        let (asked, unpacked) = merge(&backup, &phone, &bounds);
        assert_eq!(asked.len(), 1, "asked once, for the folder: {asked:?}");
        assert_eq!(asked[0].0, Path::new("0/Music"));
        assert!(asked[0].1.contains("mounted") && asked[0].1.contains("Device or resource busy"), "{}", asked[0].1);
        assert!(unpacked.left.iter().any(|l| l.rel == Path::new("0/Music") && l.folder && l.inside == 3), "what it holds left out with it");
        assert!(!there(&phone, "0/Music/song.mp3") && !there(&phone, "0/Music/deep"), "nothing written into it");
        assert_eq!(fs::read(phone.join("0/Music/mine.mp3")).unwrap(), b"the mount's own");
        assert!(there(&phone, "0/DCIM/Camera/IMG_0001.jpg"), "the rest is restored");
        fs::remove_dir_all(&at).unwrap();
    }

    /// The same with a part of the same filesystem really bound there.
    #[test]
    #[ignore = "binds a folder: run in a mount namespace of its own, unshare -rm"]
    fn a_restore_writes_nothing_into_a_folder_bound_there() {
        let at = scratch("write-bound");
        let (backup, phone, elsewhere) = (at.join("backup"), at.join("phone"), at.join("elsewhere"));
        storage(&backup);
        put(&backup, "0/Music/song.mp3", b"the backup's song");
        let bounds = Fake { root: phone.clone(), ..storage(&phone) };
        put(&elsewhere, "precious", b"not internal storage's");
        fs::create_dir_all(phone.join("0/Music")).unwrap();
        bind(&elsewhere, &phone.join("0/Music"));
        let mode = fs::metadata(&elsewhere).unwrap().permissions();
        let (asked, _) = merge(&backup, &phone, &bounds);
        assert_eq!(asked.iter().map(|(rel, _)| rel.as_path()).collect::<Vec<_>>(), [Path::new("0/Music")], "{asked:?}");
        assert!(!elsewhere.join("song.mp3").exists(), "nothing written through the bind");
        assert_eq!(fs::read(elsewhere.join("precious")).unwrap(), b"not internal storage's");
        assert_eq!(fs::metadata(&elsewhere).unwrap().permissions(), mode, "nor its permissions changed");
        unsafe { libc::umount2(std::ffi::CString::new(phone.join("0/Music").as_os_str().as_encoded_bytes()).unwrap().as_ptr(), 0) };
        fs::remove_dir_all(&at).unwrap();
    }

    fn bind(from: &Path, on: &Path) {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
        let r = unsafe { libc::mount(c(from).as_ptr(), c(on).as_ptr(), std::ptr::null(), libc::MS_BIND, std::ptr::null()) };
        assert_eq!(r, 0, "bind {} at {}: {}", from.display(), on.display(), std::io::Error::last_os_error());
    }

    /// A part of the same filesystem bound inside a folder that goes, its
    /// device that of all around it: the kernel says a mount begins there,
    /// and it stays with what it holds, in a mirror, its count and an
    /// erase alike.
    #[test]
    #[ignore = "binds a folder: run in a mount namespace of its own, unshare -rm"]
    fn a_folder_bound_inside_one_that_goes_stays_with_all_it_holds() {
        let at = scratch("bound");
        let (backup, phone, elsewhere) = (at.join("backup"), at.join("phone"), at.join("elsewhere"));
        storage(&backup);
        let bounds = Fake { root: phone.clone(), ..storage(&phone) };
        put(&elsewhere, "precious", b"not internal storage's");
        put(&phone, "0/Music/bound/placeholder", b"");
        put(&phone, "0/Music/song.mp3", b"song");
        fs::remove_file(phone.join("0/Music/bound/placeholder")).unwrap();
        bind(&elsewhere, &phone.join("0/Music/bound"));
        assert_eq!(fs::metadata(phone.join("0/Music/bound")).unwrap().dev(), fs::metadata(&phone).unwrap().dev());
        let (counted, taken) = mirror(&backup, &phone, &bounds, &mut unasked);
        assert_eq!(fs::read(elsewhere.join("precious")).unwrap(), b"not internal storage's");
        assert!(there(&phone, "0/Music/bound") && !there(&phone, "0/Music/song.mp3"));
        assert_eq!(counted, Cleared { entries: 1, bytes: 4 });
        assert_eq!(taken, counted);
        archive::clear_with(&phone, &layout::media_wipe_left(), &[], &bounds, &mut |_| {}).unwrap();
        assert_eq!(fs::read(elsewhere.join("precious")).unwrap(), b"not internal storage's");
        unsafe { libc::umount2(std::ffi::CString::new(phone.join("0/Music/bound").as_os_str().as_encoded_bytes()).unwrap().as_ptr(), 0) };
        fs::remove_dir_all(&at).unwrap();
    }
}
