//! USB drives plugged into the phone's port, and cards in its card slot:
//! found among the kernel's disks by the USB bus they hang from, or by the
//! slot the phone's own table gives vold, and shown read only for the files
//! on them to be read.

use crate::mount;
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path};

/// Where the kernel lists its disks, each a link to the device it is.
const SYS_BLOCK: &str = "/sys/block";

/// Where ueventd makes the nodes of disks and partitions.
const DEV_BLOCK: &str = "/dev/block";

/// The filesystems a USB drive may hold, in the order they are tried, with
/// what each is mounted with to give names as the drive keeps them: FAT
/// and exFAT keep long names in UTF-16, which the kernel otherwise turns
/// into a code page without Chinese.
const FILESYSTEMS: [(&str, &str); 5] =
    [("vfat", "utf8"), ("exfat", "iocharset=utf8"), ("ntfs3", "iocharset=utf8"), ("ext4", ""), ("f2fs", "")];

/// A USB drive as the kernel lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// The disk's name, such as `sdg`.
    pub disk: String,
    /// Its partitions by name, each with its size in bytes.
    pub parts: Vec<(String, u64)>,
}

impl Drive {
    /// Whether ueventd has made the nodes of the disk and its partitions,
    /// which come a moment after the kernel lists them.
    pub fn ready(&self) -> bool {
        std::iter::once(&self.disk).chain(self.parts.iter().map(|(name, _)| name)).all(|name| Path::new(DEV_BLOCK).join(name).exists())
    }

    /// What to show of the drive, in the order it is tried: its partitions,
    /// the largest first, or the whole disk for a drive formatted without
    /// a partition table.
    fn candidates(&self) -> Vec<&str> {
        if self.parts.is_empty() {
            return vec![&self.disk];
        }
        let mut parts: Vec<&(String, u64)> = self.parts.iter().collect();
        parts.sort_by_key(|&(_, size)| std::cmp::Reverse(*size));
        parts.into_iter().map(|(name, _)| name.as_str()).collect()
    }
}

/// The USB drives plugged in that hold anything, by the names of their
/// disks. A drive pulled out while it is looked at is left out.
pub fn drives() -> Result<Vec<Drive>> {
    drives_in(Path::new(SYS_BLOCK))
}

fn drives_in(listed: &Path) -> Result<Vec<Drive>> {
    disks_in(listed, on_usb)
}

/// The cards in the phone's card slots that hold anything, by the names of
/// their disks: those whose device in sysfs is where one of `slots` is, as
/// the phone's table gives them to vold, that the kernel takes for an SD
/// card and that hold none of the phone's own partitions. The phone's own
/// storage, eMMC or UFS, is never one.
pub fn cards(slots: &[String]) -> Result<Vec<Drive>> {
    if slots.is_empty() {
        return Ok(Vec::new());
    }
    let own = own_disks(Path::new(BY_NAME));
    let found = cards_in(Path::new(SYS_BLOCK), Path::new(SYS), slots)?;
    Ok(found.into_iter().filter(|d| !own.contains(&d.disk)).collect())
}

/// Where sysfs is, which the slots' paths are from.
const SYS: &str = "/sys";

/// Where the links to the phone's own partitions are, by their names.
const BY_NAME: &str = "/dev/block/by-name";

fn cards_in(listed: &Path, sys: &Path, slots: &[String]) -> Result<Vec<Drive>> {
    disks_in(listed, |device| {
        let Ok(from_sys) = device.strip_prefix(sys) else { return false };
        let path = format!("/{}", from_sys.display());
        // The MMC layer names what a card is; eMMC is the phone's own.
        let sd = match fs::read_to_string(device.join("device/type")) {
            Ok(kind) => kind.trim() == "SD",
            Err(_) => true,
        };
        sd && !on_usb(device) && slots.iter().any(|slot| matches_glob(slot, &path))
    })
}

/// The disks the phone's own partitions are on, by name: `mmcblk0` for
/// `mmcblk0p12`, `sda` for `sda6`.
fn own_disks(by_name: &Path) -> Vec<String> {
    let Ok(links) = fs::read_dir(by_name) else { return Vec::new() };
    let mut disks: Vec<String> = links
        .flatten()
        .filter_map(|l| fs::read_link(l.path()).ok())
        .filter_map(|target| target.file_name().map(|n| n.to_string_lossy().into_owned()))
        .map(|part| disk_of(&part).to_string())
        .collect();
    disks.sort();
    disks.dedup();
    disks
}

/// The disk a partition's name is of: an MMC disk's name is `mmcblk` and
/// its number, its partitions' that with `p` and theirs after it; any
/// other disk's partitions are its name with their number after it. A
/// disk's own name is its own.
fn disk_of(part: &str) -> &str {
    if let Some(rest) = part.strip_prefix("mmcblk") {
        let number = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        return &part[.."mmcblk".len() + number];
    }
    part.trim_end_matches(|c: char| c.is_ascii_digit())
}

/// Whether `path` is what `pattern` describes, a `*` in it standing for any
/// run of characters, slashes among them, and a `?` for any one, as vold
/// matches the sysfs paths the phone's table gives it.
fn matches_glob(pattern: &str, path: &str) -> bool {
    let (p, s): (Vec<char>, Vec<char>) = (pattern.chars().collect(), path.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < s.len() {
        if i < p.len() && (p[i] == '?' || p[i] == s[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

/// The disks listed in `listed` that `wanted` takes by their device, that
/// hold anything, by name, with their partitions.
fn disks_in(listed: &Path, wanted: impl Fn(&Path) -> bool) -> Result<Vec<Drive>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(listed).with_context(|| format!("read {}", listed.display()))? {
        let link = entry.with_context(|| format!("read {}", listed.display()))?.path();
        let Some(device) = present(fs::canonicalize(&link)).with_context(|| format!("follow {}", link.display()))? else { continue };
        if !wanted(&device) {
            continue;
        }
        // A card reader with no card in it is a disk of no size.
        let Some(size) = sectors(&device)? else { continue };
        if size == 0 {
            continue;
        }
        let Some(inside) = present(fs::read_dir(&device)).with_context(|| format!("read {}", device.display()))? else { continue };
        let mut parts = Vec::new();
        for entry in inside {
            let dir = entry.with_context(|| format!("read {}", device.display()))?.path();
            if !dir.join("partition").is_file() {
                continue;
            }
            let Some(size) = sectors(&dir)? else { continue };
            parts.push((name(&dir)?, size * 512));
        }
        parts.sort();
        found.push(Drive { disk: name(&link)?, parts });
    }
    found.sort_by(|a, b| a.disk.cmp(&b.disk));
    Ok(found)
}

/// Whether a disk's device hangs from a USB bus, `usb1` and the like, as a
/// drive plugged into the port does; the phone's own storage hangs from
/// its UFS controller.
fn on_usb(device: &Path) -> bool {
    device.components().any(|part| match part {
        Component::Normal(name) => name
            .to_str()
            .and_then(|n| n.strip_prefix("usb"))
            .is_some_and(|bus| !bus.is_empty() && bus.bytes().all(|b| b.is_ascii_digit())),
        _ => false,
    })
}

/// The size the kernel gives a disk or partition at `dir`, in 512-byte
/// sectors; none once it is gone.
fn sectors(dir: &Path) -> Result<Option<u64>> {
    let path = dir.join("size");
    let Some(text) = present(fs::read_to_string(&path)).with_context(|| format!("read {}", path.display()))? else { return Ok(None) };
    let sectors = text.trim().parse().with_context(|| format!("{} holds {text:?}", path.display()))?;
    Ok(Some(sectors))
}

fn name(path: &Path) -> Result<String> {
    Ok(path.file_name().with_context(|| format!("{} has no name", path.display()))?.to_string_lossy().into_owned())
}

/// What `r` holds, or nothing for what was gone when it was looked at.
fn present<T>(r: std::io::Result<T>) -> std::io::Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Show `drive` read only at `at`: the first of its partitions, or its
/// disk, that holds a filesystem the kernel reads. Gives the partition and
/// the filesystem shown.
pub fn mount(drive: &Drive, at: &Path) -> Result<(String, &'static str)> {
    fs::create_dir_all(at).with_context(|| format!("create {}", at.display()))?;
    let mut tried = Vec::new();
    for name in drive.candidates() {
        let device = Path::new(DEV_BLOCK).join(name);
        for (filesystem, own) in FILESYSTEMS {
            let options: Vec<String> = ["ro", "nosuid", "nodev", "noexec", own].map(str::to_string).into();
            match mount::mount(&device, at, filesystem, &options) {
                Ok(()) => return Ok((name.to_string(), filesystem)),
                Err(e) => tried.push(format!("{name} as {filesystem}: {}", e.root_cause())),
            }
        }
    }
    bail!("{} holds no filesystem the kernel reads: {}", drive.disk, tried.join("; "))
}

/// Which of `drive`'s partitions, or its disk, is the device numbered
/// `shown`, each one's number as `number` reads it: the one shown already
/// where the drive's place is, as a recovery that ran before this one, and
/// stopped, left it. None where what is shown there is not of the drive.
pub fn shown_of(drive: &Drive, shown: (u32, u32), number: impl Fn(&str) -> Option<(u32, u32)>) -> Option<String> {
    std::iter::once(drive.disk.as_str())
        .chain(drive.parts.iter().map(|(name, _)| name.as_str()))
        .find(|name| number(name) == Some(shown))
        .map(str::to_string)
}

/// The number of the device `name` in the phone's device nodes.
pub fn number(name: &str) -> Option<(u32, u32)> {
    crate::devnum(Path::new(DEV_BLOCK).join(name)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A disk at `path` under `root`'s devices, with `sectors` and these
    /// partitions, each with its sectors, listed in `root`'s block folder
    /// as the kernel lists its disks.
    fn disk(root: &Path, path: &str, sectors: u64, parts: &[(&str, u64)]) {
        let dir = root.join("devices").join(path);
        fs::create_dir_all(dir.join("queue")).unwrap();
        fs::write(dir.join("size"), format!("{sectors}\n")).unwrap();
        for (k, (part, sectors)) in parts.iter().enumerate() {
            fs::create_dir_all(dir.join(part)).unwrap();
            fs::write(dir.join(part).join("partition"), format!("{}\n", k + 1)).unwrap();
            fs::write(dir.join(part).join("size"), format!("{sectors}\n")).unwrap();
        }
        let name = dir.file_name().unwrap().to_owned();
        fs::create_dir_all(root.join("block")).unwrap();
        symlink(&dir, root.join("block").join(name)).unwrap();
    }

    #[test]
    fn only_disks_on_a_usb_bus_that_hold_something_are_drives() {
        let root = std::env::temp_dir().join(format!("skyward-usb-{}", std::process::id()));
        disk(&root, "platform/soc/1d84000.ufshc/host0/target0:0:0/0:0:0:0/block/sda", 61_440_000, &[("sda1", 8), ("sda2", 2_048)]);
        disk(&root, "virtual/block/loop0", 2_048, &[]);
        let usb = "platform/soc/a600000.ssusb/a600000.dwc3/xhci-hcd.0.auto/usb1";
        disk(&root, &format!("{usb}/1-1/1-1:1.0/host1/target1:0:0/1:0:0:0/block/sdg"), 60_437_492, &[("sdg2", 60_000_000), ("sdg1", 409_600)]);
        disk(&root, &format!("{usb}/1-2/1-2:1.0/host2/target2:0:0/2:0:0:0/block/sdh"), 0, &[]);
        let found = drives_in(&root.join("block")).unwrap();
        let sdg = Drive { disk: "sdg".into(), parts: vec![("sdg1".into(), 409_600 * 512), ("sdg2".into(), 60_000_000 * 512)] };
        assert_eq!(found, [sdg], "the phone's storage, a loop device and an empty card reader are left out");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_largest_partition_is_tried_first_and_a_disk_without_any_whole() {
        let mac = Drive { disk: "sdg".into(), parts: vec![("sdg1".into(), 209_715_200), ("sdg2".into(), 63_000_000_000)] };
        assert_eq!(mac.candidates(), ["sdg2", "sdg1"], "the data before the EFI partition in front of it");
        let floppy = Drive { disk: "sdh".into(), parts: Vec::new() };
        assert_eq!(floppy.candidates(), ["sdh"]);
    }

    #[test]
    fn a_card_is_a_disk_in_the_slot_the_table_gives_that_the_kernel_takes_for_an_sd_card() {
        let root = std::env::temp_dir().join(format!("skyward-card-{}", std::process::id()));
        let slot = "/devices/platform/soc/8804000.sdhci/mmc_host*".to_string();
        disk(&root, "platform/soc/1d84000.ufshc/host0/target0:0:0/0:0:0:0/block/sda", 61_440_000, &[("sda1", 8)]);
        let card = "platform/soc/8804000.sdhci/mmc_host/mmc1/mmc1:aaaa";
        disk(&root, &format!("{card}/block/mmcblk0"), 124_735_488, &[("mmcblk0p1", 124_733_440)]);
        fs::write(root.join("devices").join(card).join("type"), "SD\n").unwrap();
        fs::create_dir_all(root.join("devices").join(card).join("block/mmcblk0")).unwrap();
        symlink(root.join("devices").join(card), root.join("devices").join(card).join("block/mmcblk0/device")).unwrap();
        // eMMC on another controller, and eMMC that the slot's controller
        // somehow holds, are not cards.
        let emmc = "platform/soc/7c4000.sdhci/mmc_host/mmc0/mmc0:0001";
        disk(&root, &format!("{emmc}/block/mmcblk1"), 244_277_248, &[("mmcblk1p1", 2_048)]);
        let odd = "platform/soc/8804000.sdhci/mmc_host/mmc2/mmc2:0001";
        disk(&root, &format!("{odd}/block/mmcblk2"), 1_000, &[]);
        fs::write(root.join("devices").join(odd).join("type"), "MMC\n").unwrap();
        symlink(root.join("devices").join(odd), root.join("devices").join(odd).join("block/mmcblk2/device")).unwrap();
        let found = cards_in(&root.join("block"), &root, &[slot]).unwrap();
        let card = Drive { disk: "mmcblk0".into(), parts: vec![("mmcblk0p1".into(), 124_733_440 * 512)] };
        assert_eq!(found, [card]);
        assert!(cards_in(&root.join("block"), &root, &[]).unwrap().is_empty(), "a phone without a slot has no card");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_slot_is_matched_as_vold_matches_it() {
        let slot = "/devices/platform/soc/8804000.sdhci/mmc_host*";
        assert!(matches_glob(slot, "/devices/platform/soc/8804000.sdhci/mmc_host/mmc1/mmc1:aaaa/block/mmcblk0"));
        assert!(!matches_glob(slot, "/devices/platform/soc/7c4000.sdhci/mmc_host/mmc0/mmc0:0001/block/mmcblk0"));
        assert!(matches_glob("/devices/platform/soc/*.ssusb/*.dwc3/xhci-hcd.*.auto*", "/devices/platform/soc/a600000.ssusb/a600000.dwc3/xhci-hcd.0.auto/usb1/1-1"));
        assert!(matches_glob("a?c", "abc") && !matches_glob("a?c", "ac"));
    }

    #[test]
    fn the_phone_s_own_disks_are_those_its_partitions_are_on() {
        assert_eq!((disk_of("sda6"), disk_of("mmcblk0p12"), disk_of("mmcblk1"), disk_of("sde36")), ("sda", "mmcblk0", "mmcblk1", "sde"));
        let root = std::env::temp_dir().join(format!("skyward-own-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        symlink("/dev/block/mmcblk0p12", root.join("userdata")).unwrap();
        symlink("/dev/block/sda6", root.join("persist")).unwrap();
        assert_eq!(own_disks(&root), ["mmcblk0", "sda"]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_drive_shown_already_is_known_by_its_partition_s_number_and_nothing_else_is() {
        let card = Drive { disk: "mmcblk1".into(), parts: vec![("mmcblk1p1".into(), 124_733_440 * 512), ("mmcblk1p2".into(), 1_024)] };
        let number = |name: &str| match name {
            "mmcblk1" => Some((179, 0)),
            "mmcblk1p1" => Some((179, 1)),
            "mmcblk1p2" => Some((179, 2)),
            _ => None,
        };
        assert_eq!(shown_of(&card, (179, 1), number).as_deref(), Some("mmcblk1p1"), "the card's partition shown by the recovery before");
        assert_eq!(shown_of(&card, (179, 2), number).as_deref(), Some("mmcblk1p2"));
        assert_eq!(shown_of(&card, (179, 0), number).as_deref(), Some("mmcblk1"), "a card formatted whole");
        assert_eq!(shown_of(&card, (8, 33), number), None, "something else shown there");
        assert_eq!(shown_of(&card, (179, 1), |_| None), None, "a device node that is gone is nothing of the card's");
    }
}
