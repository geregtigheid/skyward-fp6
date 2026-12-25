//! What each place in the data partition is, the one account of it that
//! backing up, restoring, the Classic way and the Advanced alike, and the
//! Advanced erase all go by: the keys and the secure world's own, what the
//! system makes again, the second system, the apps' shared folders in
//! internal storage, the backups kept there, the users' own files, and all
//! else, the data. The lists each of them leaves out are made here, from
//! the same places. The Classic erase names its own folders, as it always
//! has: all of internal storage, the apps' folders and the backups in it
//! among it.

use crate::archive::Skipped;
use crate::{FORMAT_WITHOUT_STORAGE, FOLDER};
use std::path::Path;

/// What a place in the data partition is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// The keys the partition and the users' files open with, the screen
    /// lock and what the key service binds to the secure world: never
    /// backed up, restored or erased but by a factory reset.
    Keys,
    /// What the secure world keeps in step with itself: its storage, its
    /// apps' data and the biometric templates.
    TeeSynced,
    /// What the system makes again: caches, compiled code, downloaded
    /// updates.
    Recreatable,
    /// The second system Skyward installs beside the phone's own.
    SecondSystem,
    /// The apps' folders in internal storage, which go with the data.
    AppsShared,
    /// The backups kept in internal storage.
    Backups,
    /// The users' own files in internal storage.
    UserMedia,
    /// All else: the apps, their data, accounts and settings.
    Data,
}

pub const KEYS: [&str; 9] = [
    "unencrypted",
    "misc/vold",
    "misc/keystore",
    "misc/gatekeeper",
    "system/locksettings.db",
    "system/locksettings.db-wal",
    "system/locksettings.db-shm",
    "system/locksettings.db-journal",
    "system_de/*/spblob",
];
/// Every phone's; a phone's description adds its own.
pub const TEE_SYNCED: [&str; 1] = ["vendor_de/*/fpdata"];
pub const RECREATABLE: [&str; 9] = [
    "lost+found",
    "per_boot",
    "dalvik-cache",
    "resource-cache",
    "system/package_cache",
    "misc/apexdata/com.android.art/dalvik-cache",
    "cache",
    "ota",
    "ota_package",
];
pub const SECOND_SYSTEM: [&str; 1] = ["skyward/systems"];
/// Internal storage, from the data partition.
pub const STORAGE: &str = "media";
pub const APPS_SHARED: [&str; 2] = ["media/*/Android", "media/obb"];
/// Each user's folder of backups, the one the backups are made in.
pub const BACKUPS: &str = "media/*/Skyward/backups";

/// `path`, a place in internal storage from the data partition's top, from
/// internal storage's top.
fn in_storage(path: &str) -> String {
    path.strip_prefix("media/").expect("inside internal storage").to_string()
}

/// Whether the names `rel` goes through begin with what `pattern` names, a
/// `*` standing for any one name.
fn under(rel: &Path, pattern: &str) -> bool {
    let names: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap_or_default()).collect();
    let pattern: Vec<&str> = pattern.split('/').collect();
    names.len() >= pattern.len() && pattern.iter().zip(&names).all(|(p, n)| *p == "*" || p == n)
}

/// What the place at `rel`, from the top of the data partition, is; `tee`
/// is what of the partition the phone's own secure world keeps in step.
pub fn classify(rel: &Path, tee: &[String]) -> Category {
    let any = |list: &[&str]| list.iter().any(|p| under(rel, p));
    if any(&KEYS) {
        Category::Keys
    } else if any(&TEE_SYNCED) || tee.iter().any(|p| under(rel, p)) {
        Category::TeeSynced
    } else if any(&RECREATABLE) {
        Category::Recreatable
    } else if any(&SECOND_SYSTEM) {
        Category::SecondSystem
    } else if any(&APPS_SHARED) {
        Category::AppsShared
    } else if under(rel, BACKUPS) {
        Category::Backups
    } else if under(rel, STORAGE) {
        Category::UserMedia
    } else {
        Category::Data
    }
}

fn owned(lists: &[&[&str]], tee: &[String]) -> Vec<String> {
    lists.iter().flat_map(|l| l.iter().map(|s| s.to_string())).chain(tee.iter().cloned()).collect()
}

/// What a backup of the data partition leaves out, and a restore of it
/// leaves as the phone has it, in the layout `format`: the keys, the
/// secure world's, what the system makes again, the second system, and
/// internal storage; all of it in the layout before, all but the apps'
/// folders since.
pub fn data_skipped(tee: &[String], format: u32) -> Skipped {
    let skipped = Skipped::new(&owned(&[&KEYS, &TEE_SYNCED, &RECREATABLE, &SECOND_SYSTEM, &[STORAGE]], tee));
    match format {
        FORMAT_WITHOUT_STORAGE => skipped,
        _ => skipped.but(&APPS_SHARED.map(String::from)),
    }
}

/// What a backup of the data partition leaves out, in the layout that
/// takes the apps' folders in internal storage.
pub fn backup_data_skipped(tee: &[String]) -> Skipped {
    data_skipped(tee, crate::FORMAT)
}

/// What of internal storage is not the users' own files, from internal
/// storage's top: the apps' folders, which go with the data, and the
/// backups. A backup of internal storage leaves it out, a restore of it
/// leaves it as it is, and erasing the users' files keeps it.
fn storage_apart() -> Skipped {
    debug_assert_eq!(BACKUPS, format!("{STORAGE}/*/{FOLDER}"));
    Skipped::new(&[in_storage(APPS_SHARED[0]), in_storage(APPS_SHARED[1]), in_storage(BACKUPS)])
}

/// What a backup of internal storage leaves out, and a restore of it
/// leaves as it is, from internal storage's top.
pub fn backup_storage_skipped() -> Skipped {
    storage_apart()
}

/// What erasing the data partition and keeping its keys leaves: the keys,
/// the secure world's, the second system, the filesystem's own lost+found,
/// and internal storage but for the apps' folders, the users' own files and
/// the backups among it. The apps' data, their folders in internal storage
/// included, and the system's settings go.
pub fn preserve_keys_left(tee: &[String]) -> Skipped {
    Skipped::new(&owned(&[&KEYS, &TEE_SYNCED, &SECOND_SYSTEM, &["lost+found", STORAGE]], tee)).but(&APPS_SHARED.map(String::from))
}

/// The folders that erasing the apps' folders in internal storage empties
/// but keeps, as the system made them: each user's Android folder and the
/// folders in it, and the shared obb folder.
pub const APPS_SHARED_FOLDERS: [&str; 5] = ["media/*/Android", "media/*/Android/data", "media/*/Android/media", "media/*/Android/obb", "media/obb"];

/// What erasing internal storage's users' files leaves, from internal
/// storage's top: what is not theirs, the apps' folders, the shared obb
/// folder and the folders of backups; the rest of Skyward's folder is
/// theirs, and goes.
pub fn media_wipe_left() -> Skipped {
    storage_apart()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP6: [&str; 3] = ["vendor/tzstorage", "vendor/qtee", "vendor_de/*/facedata"];

    fn tee() -> Vec<String> {
        FP6.map(String::from).to_vec()
    }

    #[test]
    fn each_place_is_what_it_is() {
        for (rel, category) in [
            ("unencrypted/ref", Category::Keys),
            ("misc/vold/user_keys/ce/0", Category::Keys),
            ("system/locksettings.db-wal", Category::Keys),
            ("system_de/10/spblob/x", Category::Keys),
            ("vendor_de/0/fpdata/t", Category::TeeSynced),
            ("vendor_de/0/facedata", Category::TeeSynced),
            ("vendor/qtee/a", Category::TeeSynced),
            ("dalvik-cache/arm64", Category::Recreatable),
            ("skyward/systems/1", Category::SecondSystem),
            ("media/0/Android/data/com.example", Category::AppsShared),
            ("media/obb/com.example/main.obb", Category::AppsShared),
            ("media/0/Skyward/backups/20261129-120000", Category::Backups),
            ("media/0/DCIM/Camera/IMG_0001.jpg", Category::UserMedia),
            ("media/10/Androids", Category::UserMedia),
            ("system/packages.xml", Category::Data),
            ("system_de/0/accounts_de.db", Category::Data),
            ("vendor_de/0/other", Category::Data),
            ("data/com.example/files/db", Category::Data),
        ] {
            assert_eq!(classify(Path::new(rel), &tee()), category, "{rel}");
        }
    }

    /// Paths of a data partition and of internal storage as phones keep
    /// them, to hold the lists against each other.
    fn places() -> Vec<&'static str> {
        vec![
            "unencrypted", "unencrypted/ref", "misc", "misc/vold", "misc/vold/user_keys", "misc/keystore/persistent.sqlite", "misc/gatekeeper/x",
            "misc/profiles/cur/0/a", "misc/apexdata/com.android.art/dalvik-cache/x", "misc/apexdata/com.android.permission/roles.xml", "system",
            "system/locksettings.db", "system/locksettings.db-shm", "system/locksettings.db-journal", "system/packages.xml", "system/package_cache/1",
            "system/users/0.xml", "system_de", "system_de/0", "system_de/0/spblob", "system_de/0/spblob/x", "system_de/0/settings.xml", "system_ce/0/a",
            "vendor", "vendor/tzstorage", "vendor/qtee/x", "vendor/wifi", "vendor_de/0/fpdata/t", "vendor_de/0/facedata", "vendor_de/0/x", "lost+found",
            "per_boot", "dalvik-cache/arm64/x", "resource-cache/x", "cache/x", "ota/x", "ota_package/x", "skyward/systems/1", "skyward/other", "data/com.example",
            "user/0/com.example/files/db", "user_de/0/com.example", "app/~~x/base.apk", "media", "media/0", "media/0/Android", "media/0/Android/data/com.example/files",
            "media/0/Android/obb/x", "media/0/Androids", "media/0/DCIM/Camera/IMG_0001.jpg", "media/0/Download/a.pdf", "media/0/Skyward/backups/1/backup.toml",
            "media/0/Skyward/other", "media/10/Android/media/x", "media/obb", "media/obb/com.example/main.obb",
        ]
    }

    /// The backup's lists as the classifier gives them leave out exactly
    /// what the backup's own did (backup.rs `DATA_SKIPPED` with internal
    /// storage but for the apps' folders, and `storage_skipped`).
    #[test]
    fn the_backup_leaves_out_what_it_did_before() {
        let before_data = Skipped::new(
            &[
                "lost+found", "per_boot", "unencrypted", "misc/vold", "misc/keystore", "misc/gatekeeper", "system/locksettings.db", "system/locksettings.db-wal",
                "system/locksettings.db-shm", "system/locksettings.db-journal", "system_de/*/spblob", "vendor_de/*/fpdata", "dalvik-cache", "resource-cache",
                "system/package_cache", "misc/apexdata/com.android.art/dalvik-cache", "cache", "ota", "ota_package", "skyward/systems", "media",
            ]
            .iter()
            .map(|s| s.to_string())
            .chain(tee())
            .collect::<Vec<_>>(),
        )
        .but(&["media/*/Android".into(), "media/obb".into()]);
        let now_data = backup_data_skipped(&tee());
        // The layout before took nothing of internal storage.
        let before_without_storage = Skipped::new(
            &[
                "lost+found", "per_boot", "unencrypted", "misc/vold", "misc/keystore", "misc/gatekeeper", "system/locksettings.db", "system/locksettings.db-wal",
                "system/locksettings.db-shm", "system/locksettings.db-journal", "system_de/*/spblob", "vendor_de/*/fpdata", "dalvik-cache", "resource-cache",
                "system/package_cache", "misc/apexdata/com.android.art/dalvik-cache", "cache", "ota", "ota_package", "skyward/systems", "media",
            ]
            .iter()
            .map(|s| s.to_string())
            .chain(tee())
            .collect::<Vec<_>>(),
        );
        let now_without_storage = data_skipped(&tee(), FORMAT_WITHOUT_STORAGE);
        let before_storage = Skipped::new(&["*/Android".into(), "obb".into(), "*/Skyward/backups".into()]);
        let now_storage = backup_storage_skipped();
        for rel in places() {
            let rel = Path::new(rel);
            for folder in [false, true] {
                assert_eq!(now_data.leaves(rel, folder), before_data.leaves(rel, folder), "data: {}", rel.display());
                assert_eq!(now_without_storage.leaves(rel, folder), before_without_storage.leaves(rel, folder), "data, the layout before: {}", rel.display());
                if let Ok(inside) = rel.strip_prefix(STORAGE)
                    && inside.components().next().is_some()
                {
                    assert_eq!(now_storage.leaves(inside, folder), before_storage.leaves(inside, folder), "media: {}", inside.display());
                }
            }
        }
    }

    /// Keeping the keys erases the apps' folders in internal storage and
    /// leaves the users' files and the backups, the keys, the secure
    /// world's and the second system.
    #[test]
    fn keeping_the_keys_leaves_what_it_says() {
        let left = preserve_keys_left(&tee());
        for kept in ["unencrypted/ref", "misc/vold/x", "system/locksettings.db", "system_de/0/spblob/x", "vendor/qtee/x", "vendor_de/0/facedata", "vendor_de/0/fpdata/t", "skyward/systems/1", "lost+found", "media/0/DCIM/a.jpg", "media/0/Skyward/backups/1", "media/0/Androids"] {
            assert!(left.leaves(Path::new(kept), false), "{kept} stays");
        }
        for gone in ["system/packages.xml", "data/com.example", "user/0/com.example", "media/0/Android/data/com.example", "media/obb/com.example", "dalvik-cache/x", "app/~~x"] {
            assert!(!left.leaves(Path::new(gone), false), "{gone} goes");
        }
        let media = media_wipe_left();
        // dev7 kept all of Skyward's folder here; only the backups are kept
        // apart, as the backup of internal storage keeps them.
        for (rel, stays) in [("0/DCIM/a.jpg", false), ("0/Android/data/x", true), ("obb/x", true), ("0/Skyward/backups/1", true), ("0/Skyward/other", false), ("10/Download/b", false)] {
            assert_eq!(media.leaves(Path::new(rel), false), stays, "{rel}");
        }
    }

    /// Where a place goes in a backup, and what a restore writes and
    /// mirrors it as: the data partition's, internal storage's, or
    /// neither's, left as the phone has it.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum In {
        Data,
        Media,
        /// Both: a folder right inside internal storage, which is on the
        /// way to the apps' folders, as any folder there is: the data
        /// partition's part holds it, and what it holds of theirs, alone.
        /// Until dev7.2 a file there was taken both ways too (I-064).
        Both,
        Neither,
    }

    /// The places of the data partition the customer's table names, and
    /// more, with what becomes of each: in which backup, and so in which
    /// restore (the Classic and the Advanced take the same lists); whether
    /// erasing the data partition keeping its keys, and erasing internal
    /// storage's users' files, keep it. A `*` user is tried as 0 and 10.
    #[test]
    fn every_place_goes_where_the_table_says() {
        use In::*;
        let (keep, go) = (true, false);
        // (place, backup and restore, kept by Data (Preserve Keys), kept by Media (Advanced) where in internal storage)
        let table: &[(&str, In, bool, Option<bool>)] = &[
            ("app/~~x/com.example-1/base.apk", Data, go, None),
            ("user/*/com.example/files/db", Data, go, None),
            ("user_de/*/com.example/shared_prefs/a.xml", Data, go, None),
            ("data/com.example/files/db", Data, go, None),
            ("system/packages.xml", Data, go, None),
            ("system/users/*.xml", Data, go, None),
            ("system/sync/accounts.xml", Data, go, None),
            ("misc/wifi/WifiConfigStore.xml", Data, go, None),
            ("vendor/wifi/x", Data, go, None),
            ("system_de/*/settings.xml", Data, go, None),
            ("vendor_de/*/other", Data, go, None),
            ("skyward/other", Data, go, None),
            ("media/*/Android/data/com.example/files/f", Data, go, Some(keep)),
            ("media/*/Android/media/com.example/f", Data, go, Some(keep)),
            ("media/*/Android/obb/com.example/main.obb", Data, go, Some(keep)),
            ("media/*/Android/other", Data, go, Some(keep)),
            ("media/obb/com.example/main.obb", Data, go, Some(keep)),
            ("media/*/DCIM/Camera/IMG_0001.jpg", Media, keep, Some(go)),
            ("media/*/Download/a.pdf", Media, keep, Some(go)),
            ("media/*/Pictures/b.png", Media, keep, Some(go)),
            ("media/*/Documents/c.txt", Media, keep, Some(go)),
            ("media/*/Androids/x", Media, keep, Some(go)),
            ("media/*/android/x", Media, keep, Some(go)),
            ("media/*/Skyward/other", Media, keep, Some(go)),
            ("media/*/Skyward/backups2/x", Media, keep, Some(go)),
            ("media/*/Skyward/backup", Media, keep, Some(go)),
            ("media/*/Skyward/backups/20261201-100000/backup.toml", Neither, keep, Some(keep)),
            ("media/*/Skyward/backups/", Neither, keep, Some(keep)),
            // Not a user's folder, and not one a phone keeps: the patterns
            // name any folder, so it reads as a user's would.
            ("media/foo/x", Media, keep, Some(go)),
            ("media/foo/Android/x", Data, go, Some(keep)),
            // A file, or a link, right in internal storage is the users':
            // only internal storage's part holds it, and keeping the keys
            // keeps it (I-064). A folder there is on the way to the apps'.
            ("media/x.txt", Media, keep, Some(go)),
            ("media/.nomedia", Media, keep, Some(go)),
            ("media/Android", Media, keep, Some(go)),
            ("media/foo/", Both, keep, Some(keep)),
            ("unencrypted/ref", Neither, keep, None),
            ("misc/vold/user_keys/ce/0/current/encrypted_key", Neither, keep, None),
            ("misc/keystore/persistent.sqlite", Neither, keep, None),
            ("misc/gatekeeper/x", Neither, keep, None),
            ("system/locksettings.db", Neither, keep, None),
            ("system/locksettings.db-wal", Neither, keep, None),
            ("system/locksettings.db-shm", Neither, keep, None),
            ("system/locksettings.db-journal", Neither, keep, None),
            ("system_de/*/spblob/x.pwd", Neither, keep, None),
            ("vendor_de/*/fpdata/user.db", Neither, keep, None),
            ("vendor_de/*/facedata/x", Neither, keep, None),
            ("vendor/tzstorage/x", Neither, keep, None),
            ("vendor/qtee/x", Neither, keep, None),
            ("skyward/systems/1/system.img", Neither, keep, None),
            ("lost+found/#12", Neither, keep, None),
            ("dalvik-cache/arm64/x", Neither, go, None),
            ("cache/x", Neither, go, None),
            ("per_boot/x", Neither, go, None),
            ("resource-cache/x", Neither, go, None),
            ("system/package_cache/1/x", Neither, go, None),
            ("misc/apexdata/com.android.art/dalvik-cache/x", Neither, go, None),
            ("ota/x", Neither, go, None),
            ("ota_package/x", Neither, go, None),
        ];
        let data = backup_data_skipped(&tee());
        let storage = backup_storage_skipped();
        let preserve = preserve_keys_left(&tee());
        let media = media_wipe_left();
        for &(place, backed_up, kept, media_kept) in table {
            // A place ending in `/` is a folder; the rest are files.
            let (place, folder) = match place.strip_suffix('/') {
                Some(folder) => (folder, true),
                None => (place, false),
            };
            for user in ["0", "10"] {
                let at = place.replace('*', user);
                let rel = Path::new(&at);
                let inside = rel.strip_prefix(STORAGE).ok();
                let is = match (data.leaves(rel, folder), inside.map(|i| storage.leaves(i, folder))) {
                    (false, Some(false)) => Both,
                    (false, _) => Data,
                    (true, Some(false)) => Media,
                    (true, _) => Neither,
                };
                assert_eq!(is, backed_up, "{at}");
                // A folder on the way that keeping the keys empties stays.
                let stays = preserve.leaves(rel, folder) || (folder && preserve.leaves_inside(rel));
                assert_eq!(stays, kept, "Data (Preserve Keys): {at}");
                assert_eq!(inside.map(|i| media.leaves(i, folder) || (folder && media.leaves_inside(i))), media_kept, "Media (Advanced): {at}");
            }
        }
    }
}
