//! Backups: what one holds, as the manifest in its folder records it, and
//! the files each of its parts is kept in.

pub mod archive;
mod prune;
pub mod layout;
pub mod store;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use skyward_files::Ownership;
use std::io::Write;
use std::path::Path;

/// The file in a backup's folder that records what the backup holds. It is
/// written last, so a folder with one holds a whole backup.
pub const MANIFEST: &str = "backup.toml";

/// Where backups go, from the top of the place they are kept in.
pub const FOLDER: &str = "Skyward/backups";

/// The layout of a backup this recovery writes: its data partition's files
/// take in the apps' folders in internal storage, and the users' own files
/// there are a part of their own.
pub const FORMAT: u32 = 2;

/// The layout before it, which this recovery reads as well: its data
/// partition's files hold nothing of internal storage.
pub const FORMAT_WITHOUT_STORAGE: u32 = 1;

/// What a backup can hold, in the order the backup page lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// The slot's boot images, and the partitions that check what the
    /// phone starts.
    Boot,
    /// The slot's partitions in super.
    System,
    /// The data partition's files, with the apps' folders in internal
    /// storage.
    Data,
    /// The users' own files in internal storage.
    Media,
    /// The baseband's settings with the phone's own identity, and the
    /// sensors' calibration.
    Efs,
}

impl Part {
    pub const ALL: [Part; 5] = [Part::Boot, Part::System, Part::Data, Part::Media, Part::Efs];
}

/// What a backup holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// The phone it was made on, by its codename.
    pub device: String,
    /// When it was made, in Unix seconds.
    pub made: i64,
    /// The slot it was made from, by its suffix.
    pub slot: String,
    /// The system it was made from, as its version reads.
    pub system: Option<String>,
    /// The Android that system is, as its release reads.
    pub android: Option<String>,
    /// With the data partition's files, the reference of the key the
    /// partition encrypts with: one made afresh, as a factory reset makes
    /// it, has another.
    pub data_key: Option<String>,
    /// How checking the backup once its files were written went: none
    /// where it was not checked, or was made by a recovery that did not
    /// record it. One that failed is kept, and is not restored until a
    /// check of it again passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// Why that check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_error: Option<String>,
    /// What is to be known of how the backup was made, such as a partition
    /// read while mounted without being frozen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    pub items: Vec<Item>,
}

/// How a backup's check went: its parts read back whole, each as large as
/// recorded and with the digest recorded, and every entry of its archives
/// read as a restore reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Passed,
    Failed,
}

/// One part of what a backup holds: a partition's image, or the files of
/// the data partition or of internal storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub part: Part,
    /// The partition's name without its slot's suffix, `data`, or `media`.
    pub name: String,
    #[serde(flatten)]
    pub stored: store::Stored,
}

impl Manifest {
    /// The manifest in the backup's `folder`.
    pub fn read(folder: &Path) -> Result<Manifest> {
        let path = folder.join(MANIFEST);
        let text = std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let manifest: Manifest = toml::from_str(&text).with_context(|| format!("read {}", path.display()))?;
        ensure!(
            (FORMAT_WITHOUT_STORAGE..=FORMAT).contains(&manifest.format),
            "{} is in layout {}, which this recovery does not read",
            path.display(),
            manifest.format
        );
        Ok(manifest)
    }

    /// Write it into the backup's `folder`, given what `ownership` says.
    pub fn write(&self, folder: &Path, ownership: Ownership) -> Result<()> {
        let path = folder.join(MANIFEST);
        let text = toml::to_string(self).context("write the manifest")?;
        let mut file = skyward_files::make_file(&path, ownership)?;
        file.write_all(text.as_bytes()).with_context(|| format!("write {}", path.display()))?;
        file.sync_all().with_context(|| format!("write {}", path.display()))
    }

    /// Write it over the manifest in the backup's `folder`, whole or not at
    /// all: beside it first, then in its place, so a backup is never left
    /// without one.
    pub fn rewrite(&self, folder: &Path, ownership: Ownership) -> Result<()> {
        let path = folder.join(MANIFEST);
        let new = folder.join(format!("{MANIFEST}.new"));
        let text = toml::to_string(self).context("write the manifest")?;
        let _ = std::fs::remove_file(&new);
        let mut file = skyward_files::make_file(&new, ownership)?;
        file.write_all(text.as_bytes()).with_context(|| format!("write {}", new.display()))?;
        file.sync_all().with_context(|| format!("write {}", new.display()))?;
        std::fs::rename(&new, &path).with_context(|| format!("move {} over {}", new.display(), path.display()))?;
        std::fs::File::open(folder).and_then(|f| f.sync_all()).with_context(|| format!("write {}", folder.display()))
    }

    /// Why the backup's check failed, where it did.
    pub fn failed_check(&self) -> Option<&str> {
        match self.check {
            Some(Check::Failed) => Some(self.check_error.as_deref().unwrap_or("not recorded")),
            _ => None,
        }
    }

    /// Which of [`Part::ALL`] it holds.
    pub fn parts(&self) -> [bool; 5] {
        Part::ALL.map(|p| self.items.iter().any(|i| i.part == p))
    }

    /// The bytes its files take.
    pub fn size(&self) -> u64 {
        self.items.iter().map(|i| i.stored.stored).sum()
    }
}

#[cfg(test)]
mod tests {
    /// A manifest written by the recovery dev3 was, which knew nothing of
    /// checks or notes, reads; and one with them is read by it, which lets
    /// fields it does not know be.
    #[test]
    fn a_manifest_of_a_recovery_before_reads_and_is_read() {
        let before = "format = 2\ndevice = \"FP6\"\nmade = 203020\nslot = \"_b\"\nsystem = \"FP6.QREL.16.115.0\"\nandroid = \"16\"\n\n[[items]]\npart = \"media\"\nname = \"media\"\nfiles = [\"media.tar.lz4.000\"]\nsize = 17019392\nstored = 4063228\ncompressed = true\nsha256 = \"c059\"\n";
        let m: Manifest = toml::from_str(before).unwrap();
        assert_eq!((m.check, m.failed_check()), (None, None));
        #[derive(serde::Deserialize)]
        #[allow(dead_code)]
        struct Before {
            format: u32,
            device: String,
            items: Vec<toml::Value>,
        }
        let with = Manifest { check: Some(Check::Failed), check_error: Some("why".into()), notes: vec!["a note".into()], ..m };
        let read: Before = toml::from_str(&toml::to_string(&with).unwrap()).unwrap();
        assert_eq!(read.items.len(), 1);
    }

    use super::*;
    use store::Stored;

    #[test]
    fn a_manifest_reads_back_as_written() {
        let at = std::env::temp_dir().join(format!("skyward-manifest-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        let stored = |name: &str, size| Stored { files: vec![format!("{name}.000")], size, stored: size / 2, compressed: true, sha256: "ab".repeat(32) };
        let m = Manifest {
            format: FORMAT,
            device: "ishtar".into(),
            made: 1_792_561_872,
            slot: "_b".into(),
            system: Some("OS3.0.305.0.WMACNXM".into()),
            android: Some("16".into()),
            data_key: Some("00112233445566778899aabbccddeeff".into()),
            check: Some(Check::Failed),
            check_error: Some("check data: read what the archive holds of app-ephemeral: malformed pax extension".into()),
            notes: vec!["persist was read while mounted at /odm/persist without being frozen".into()],
            items: vec![
                Item { part: Part::Boot, name: "boot".into(), stored: stored("boot", 201_326_592) },
                Item { part: Part::Data, name: "data".into(), stored: stored("data", 9_000_000_000) },
                Item { part: Part::Media, name: "media".into(), stored: stored("media", 40_000_000_000) },
            ],
        };
        m.write(&at, Ownership::Kept).unwrap();
        assert_eq!(Manifest::read(&at).unwrap(), m);
        assert_eq!(m.failed_check(), Some("check data: read what the archive holds of app-ephemeral: malformed pax extension"));
        let checked = Manifest { check: Some(Check::Passed), check_error: None, ..m.clone() };
        checked.rewrite(&at, Ownership::Kept).unwrap();
        assert_eq!(Manifest::read(&at).unwrap(), checked);
        assert!(!at.join("backup.toml.new").exists());
        assert_eq!(checked.failed_check(), None);
        assert_eq!(m.parts(), [true, false, true, true, false]);
        assert_eq!(m.size(), 100_663_296 + 4_500_000_000 + 20_000_000_000);
        std::fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_backup_in_the_layout_before_reads_and_one_in_a_later_layout_does_not() {
        let at = std::env::temp_dir().join(format!("skyward-manifest-layouts-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        let before = "format = 1\ndevice = \"ishtar\"\nmade = 1792561872\nslot = \"_b\"\nsystem = \"OS3.0.305.0.WMACNXM\"\ndata_key = \"0011\"\n\n[[items]]\npart = \"data\"\nname = \"data\"\nfiles = [\"data.tar.000\"]\nsize = 9\nstored = 9\ncompressed = false\nsha256 = \"ab\"\n";
        std::fs::write(at.join(MANIFEST), before).unwrap();
        let m = Manifest::read(&at).unwrap();
        assert_eq!((m.format, m.android.as_deref(), m.parts()), (FORMAT_WITHOUT_STORAGE, None, [false, false, true, false, false]));
        assert_eq!((m.check, m.check_error.as_deref(), m.notes.len()), (None, None, 0), "a backup that recorded no check has none");
        std::fs::write(at.join(MANIFEST), before.replace("format = 1", "format = 3")).unwrap();
        let e = Manifest::read(&at).unwrap_err();
        assert!(e.to_string().ends_with("is in layout 3, which this recovery does not read"), "{e:#}");
        std::fs::remove_dir_all(&at).unwrap();
    }
}
