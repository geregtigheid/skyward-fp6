//! The table a phone keeps of its own filesystems: where each one is, what
//! it holds, and how it is encrypted.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The folders the phone's own partitions keep the table in, in the order
/// their tables are read.
const FOLDERS: [&str; 2] = ["/vendor/etc", "/odm/etc"];

/// What the bootloader names the table after, in the order Android's own
/// first stage tries the names (`GetFstabPath()` in fs_mgr's libfstab):
/// `fstab.<value>` of the first of these that is given and has a table.
/// Most phones are given no suffix of its own, and their table is named
/// after the hardware, `fstab.qcom`; others, the FP6 among
/// them, are told `androidboot.fstab_suffix=default`.
const NAMED_BY: [&str; 3] = ["fstab_suffix", "hardware", "hardware.platform"];

/// What the table is named after when the bootloader's words cannot be
/// read: the hardware of the phones Skyward was first built for.
const FALLBACK: &str = "qcom";

/// Where the kernel keeps what the bootloader says, as a boot
/// configuration and on its command line, the latter in older phones.
const BOOT_CONFIG: &str = "/proc/bootconfig";
const COMMAND_LINE: &str = "/proc/cmdline";

/// One filesystem the phone knows about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub device: String,
    pub mount_point: String,
    pub filesystem: String,
    /// How the phone mounts it: the kernel's flags and the filesystem's
    /// own options, as one list.
    pub options: Vec<String>,
    /// What the phone says about the filesystem beyond how to mount it,
    /// such as how it is encrypted.
    pub extras: Vec<String>,
}

impl Entry {
    /// The value of an extra written as `name=value`.
    pub fn extra(&self, name: &str) -> Option<&str> {
        let prefix = format!("{name}=");
        self.extras.iter().find_map(|e| e.strip_prefix(&prefix))
    }
}

/// Every filesystem a table names. A phone may name the same mount point
/// more than once, once per filesystem it might hold.
pub fn entries(text: &str) -> Vec<Entry> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [device, mount_point, filesystem, options, extras] = fields[..] else { continue };
        out.push(Entry {
            device: device.to_string(),
            mount_point: mount_point.to_string(),
            filesystem: filesystem.to_string(),
            options: options.split(',').map(str::to_string).collect(),
            extras: extras.split(',').map(str::to_string).collect(),
        });
    }
    out
}

/// Every entry of the phone's own table, read from wherever the table is.
fn table() -> Result<Vec<Entry>> {
    let said = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let mut out = Vec::new();
    for file in files(Path::new("/"), &said(BOOT_CONFIG), &said(COMMAND_LINE)) {
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).with_context(|| format!("read {}", file.display())),
        };
        out.extend(entries(&text));
    }
    Ok(out)
}

/// The tables under `root` the phone mounts its filesystems by: those of
/// the first name the bootloader gives, in `boot_config` or else on the
/// `command_line`, that the vendor or the odm partition has a table of, each
/// partition's in turn; the ones named after the hardware of the phones
/// Skyward was first built for where none is.
fn files(root: &Path, boot_config: &str, command_line: &str) -> Vec<PathBuf> {
    let at = |suffix: &str| -> Vec<PathBuf> {
        FOLDERS.iter().map(|folder| root.join(folder.trim_start_matches('/')).join(format!("fstab.{suffix}"))).collect()
    };
    for name in NAMED_BY {
        let Some(suffix) = boot_value(boot_config, command_line, name) else { continue };
        let tables = at(&suffix);
        if tables.iter().any(|t| t.is_file()) {
            return tables;
        }
    }
    at(FALLBACK)
}

/// The value of `androidboot.<name>` the bootloader gives: in the boot
/// configuration, written `androidboot.name = "value"`, or else on the
/// kernel's command line, written `androidboot.name=value`.
fn boot_value(boot_config: &str, command_line: &str, name: &str) -> Option<String> {
    let key = format!("androidboot.{name}");
    let configured = boot_config.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    });
    configured
        .or_else(|| command_line.split_whitespace().find_map(|word| word.strip_prefix(&key)?.strip_prefix('=').map(str::to_string)))
        .filter(|v| !v.is_empty() && !v.contains('/'))
}

/// Where the phone's card slots are, as its own table gives them to vold:
/// the device path in sysfs, a `*` standing for anything, of each entry
/// vold manages as an SD card (`voldmanaged=sdcard…`), such as
/// `/devices/platform/soc/8804000.sdhci/mmc_host*`. A phone without a slot
/// has none.
pub fn card_slots() -> Result<Vec<String>> {
    Ok(slots_of(&table()?))
}

fn slots_of(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.extra("voldmanaged").is_some_and(|label| label.starts_with("sdcard")))
        .map(|e| e.device.clone())
        .collect()
}

/// What the phone's own table says about `mount_point`.
pub fn read(mount_point: &str) -> Result<Vec<Entry>> {
    Ok(table()?.into_iter().filter(|e| e.mount_point == mount_point).collect())
}

/// What the phone's own table says about the partition `name`: the first
/// entry naming it, by whichever path the table reaches it.
pub fn partition(name: &str) -> Result<Option<Entry>> {
    Ok(table()?.into_iter().find(|e| names(e, name)))
}

/// Whether an entry is of the partition `name`.
fn names(entry: &Entry, name: &str) -> bool {
    Path::new(&entry.device).file_name().is_some_and(|n| n == name)
}

/// The partition an entry names, as it is reachable now: of the booted
/// slot, where the phone keeps one of it per slot. A phone's table points
/// at its storage controller by a path a recovery need not have.
pub fn device(entry: &Entry) -> Result<String> {
    let path = match entry.extras.iter().any(|e| e == "slotselect") {
        true => format!("{}{}", entry.device, crate::slot_suffix()?.with_context(|| format!("{} is of a slot, and the phone has none", entry.device))?),
        false => entry.device.clone(),
    };
    if Path::new(&path).exists() {
        return Ok(path);
    }
    let name = Path::new(&path).file_name().with_context(|| format!("{path} names no partition"))?;
    let by_name = Path::new(crate::BY_NAME).join(name);
    if by_name.exists() {
        return Ok(by_name.to_string_lossy().into_owned());
    }
    anyhow::bail!("neither {path} nor {} is here", by_name.display())
}

/// Mount the partition `name` where and as the phone's own table mounts
/// it, and say where. A partition the table mounts at more than one
/// place is mounted at each, as the phone mounts it: the FP6
/// has persist at /odm/persist from its first stage and at
/// /mnt/vendor/persist, where its secure world's listener and its WLAN
/// driver look, for the rest; the first place is said. Whatever shows at a
/// place already, as what an earlier run of the recovery service mounted
/// does, is taken as it is.
pub fn mount(name: &str) -> Result<PathBuf> {
    let entries = places(table()?, name);
    let first = entries.first().map(|e| PathBuf::from(&e.mount_point)).with_context(|| format!("the phone's own table does not mount {name}"))?;
    for entry in entries {
        let at = PathBuf::from(&entry.mount_point);
        if crate::mount::is_mount_point(&at)? {
            continue;
        }
        std::fs::create_dir_all(&at).with_context(|| format!("make {}", at.display()))?;
        crate::mount::mount(Path::new(&device(&entry)?), &at, &entry.filesystem, &entry.options)?;
    }
    Ok(first)
}

/// The entries of `table` that mount the partition `name`: the first for
/// each place it is mounted at, in the table's order.
fn places(table: Vec<Entry>, name: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for entry in table.into_iter().filter(|e| names(e, name)) {
        if !out.iter().any(|e| e.mount_point == entry.mount_point) {
            out.push(entry);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
# a comment
/dev/block/bootdevice/by-name/metadata /metadata f2fs noatime,nosuid wait,check,formattable
/dev/block/bootdevice/by-name/userdata /data f2fs noatime,discard latemount,wait,fileencryption=aes-256-xts:aes-256-cts:v2,keydirectory=/metadata/vold/metadata_encryption,metadata_encryption=aes-256-xts:wrappedkey_v0,quota
/dev/block/bootdevice/by-name/userdata /data mifs noatime,discard latemount,wait,keydirectory=/metadata/vold/metadata_encryption
";

    #[test]
    fn a_mount_point_can_be_named_once_per_filesystem_it_might_hold() {
        let data: Vec<Entry> = entries(TABLE).into_iter().filter(|e| e.mount_point == "/data").collect();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].filesystem, "f2fs");
        assert_eq!(data[1].filesystem, "mifs");
        assert_eq!(data[0].device, "/dev/block/bootdevice/by-name/userdata");
    }

    #[test]
    fn how_the_phone_mounts_a_filesystem_is_kept_apart_from_the_rest() {
        let data = &entries(TABLE)[1];
        assert_eq!(data.options, ["noatime", "discard"]);
        assert!(data.extras.iter().any(|e| e == "latemount") && !data.extras.iter().any(|e| e == "noatime"));
    }

    #[test]
    fn what_the_phone_says_about_encryption_is_read_off_the_entry() {
        let data = &entries(TABLE)[1];
        assert_eq!(data.extra("metadata_encryption"), Some("aes-256-xts:wrappedkey_v0"));
        assert_eq!(data.extra("keydirectory"), Some("/metadata/vold/metadata_encryption"));
        assert_eq!(data.extra("quota"), None, "a word on its own has no value");
        assert_eq!(data.extra("keydir"), None, "a shorter name is another extra");
    }

    #[test]
    fn an_entry_is_of_the_partition_its_path_ends_in() {
        let modem = &entries(
            "/dev/block/bootdevice/by-name/modem /vendor/firmware_mnt vfat ro,uid=1000,context=u:object_r:firmware_file:s0 wait,slotselect\n",
        )[0];
        assert!(names(modem, "modem"));
        assert!(!names(modem, "modemfirmware") && !names(modem, "mode"), "a name is matched whole");
        assert_eq!(modem.options[0], "ro");
        assert!(modem.extras.iter().any(|e| e == "slotselect"), "one of each slot");
    }

    /// The FP6's boot configuration, as /proc/bootconfig
    /// gives it (abridged).
    const FP6_BOOT_CONFIG: &str = "androidboot.hardware = \"qcom\"\nandroidboot.bootdevice = \"1d84000.ufshc\"\nandroidboot.fstab_suffix = \"default\"\nandroidboot.slot_suffix = \"_b\"\n";

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("skyward-fstab-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("vendor/etc")).unwrap();
        std::fs::create_dir_all(dir.join("odm/etc")).unwrap();
        dir
    }

    #[test]
    fn the_bootloaders_words_are_read_from_the_boot_configuration_or_the_command_line() {
        assert_eq!(boot_value(FP6_BOOT_CONFIG, "", "fstab_suffix").as_deref(), Some("default"));
        assert_eq!(boot_value(FP6_BOOT_CONFIG, "", "hardware").as_deref(), Some("qcom"));
        assert_eq!(boot_value(FP6_BOOT_CONFIG, "", "hardware.platform"), None);
        assert_eq!(boot_value(FP6_BOOT_CONFIG, "", "fstab"), None, "a shorter name is another word");
        assert_eq!(boot_value("", "console=ttynull androidboot.hardware=qcom ro", "hardware").as_deref(), Some("qcom"));
        assert_eq!(boot_value("androidboot.hardware = \"qcom\"\n", "androidboot.hardware=other", "hardware").as_deref(), Some("qcom"), "the boot configuration first");
        assert_eq!(boot_value("androidboot.fstab_suffix = \"../x\"\n", "", "fstab_suffix"), None, "no name that leaves the folder");
    }

    #[test]
    fn a_phone_told_a_suffix_reads_the_table_named_after_it() {
        let root = scratch("suffix");
        std::fs::write(root.join("vendor/etc/fstab.default"), "").unwrap();
        std::fs::write(root.join("vendor/etc/fstab.emmc"), "").unwrap();
        let got = files(&root, FP6_BOOT_CONFIG, "");
        assert_eq!(got, [root.join("vendor/etc/fstab.default"), root.join("odm/etc/fstab.default")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_phone_told_no_suffix_reads_the_table_named_after_its_hardware() {
        let root = scratch("hardware");
        std::fs::write(root.join("odm/etc/fstab.qcom"), "").unwrap();
        let config = "androidboot.hardware = \"qcom\"\n";
        assert_eq!(files(&root, config, ""), [root.join("vendor/etc/fstab.qcom"), root.join("odm/etc/fstab.qcom")]);
        assert_eq!(files(&root, "", ""), [root.join("vendor/etc/fstab.qcom"), root.join("odm/etc/fstab.qcom")], "as before, where nothing is said");
        let told = "androidboot.fstab_suffix = \"none\"\nandroidboot.hardware = \"qcom\"\n";
        assert_eq!(files(&root, told, "")[1], root.join("odm/etc/fstab.qcom"), "a suffix without a table is passed over, as Android passes it");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_partition_is_mounted_at_each_place_the_table_lists_once() {
        let table = entries(
            "/dev/block/by-name/persist /odm/persist ext4 rw,noatime wait,first_stage_mount\n\
/dev/block/bootdevice/by-name/persist /mnt/vendor/persist ext4 noatime,nosuid wait\n\
/dev/block/bootdevice/by-name/userdata /data f2fs noatime latemount,wait\n\
/dev/block/bootdevice/by-name/userdata /data mifs noatime latemount,wait\n",
        );
        let persist: Vec<String> = places(table.clone(), "persist").into_iter().map(|e| e.mount_point).collect();
        assert_eq!(persist, ["/odm/persist", "/mnt/vendor/persist"], "as the FP6's own table has it, first stage first");
        let data = places(table, "userdata");
        assert_eq!(data.len(), 1, "one place, and the filesystem the phone tries first");
        assert_eq!(data[0].filesystem, "f2fs");
    }

    #[test]
    fn comments_and_short_lines_are_passed_over() {
        assert!(entries("# nothing\n\n/dev/x /y f2fs rw\n").is_empty());
        assert_eq!(entries(TABLE).len(), 3);
    }

    #[test]
    fn the_card_slot_is_what_vold_manages_as_an_sd_card() {
        let fp6 = "/dev/block/by-name/userdata /data f2fs noatime latemount,wait,check,formattable\n\
/devices/platform/soc/8804000.sdhci/mmc_host*           /storage/sdcard1       vfat    nosuid,nodev                                         wait,voldmanaged=sdcard1:auto,encryptable=footer\n\
/devices/platform/soc/*.ssusb/*.dwc3/xhci-hcd.*.auto*   /storage/usbotg        vfat    nosuid,nodev                                         wait,voldmanaged=usbotg:auto\n";
        assert_eq!(slots_of(&entries(fp6)), ["/devices/platform/soc/8804000.sdhci/mmc_host*"], "the USB port's entry is not a card slot");
        assert!(slots_of(&entries("/dev/block/by-name/userdata /data f2fs noatime wait\n")).is_empty(), "a phone without a slot");
    }
}
