# Changes from upstream Skyward

This document lists the **functional** differences between upstream Skyward 0.5.1
(`kirklin/skyward`, commit `43ec6da19402cf344b966bbb8c85c04fd2ffdcad`, 2026-11-22) and this port: revision
`dev8.4.1`, tested on one Fairphone (Gen. 6+) with firmware FP6.QREL.16.115.0, with the build and CI changes made
for its publication (§18). It does not list every changed line or every intermediate fix.

For the exact changes: in this repository the port sits on top of upstream's history, so
```sh
git diff 43ec6da19402cf344b966bbb8c85c04fd2ffdcad HEAD
```
shows all of them. With a copy of the sources without that history, compare with the upstream commit:
```sh
git clone https://github.com/kirklin/skyward && cd skyward && git checkout 43ec6da19402cf344b966bbb8c85c04fd2ffdcad
diff -ru --exclude=target --exclude=.git . /path/to/skyward-fp6
```

Labels used below:
| Label | Meaning |
|---|---|
| **[U]** | present in upstream 0.5.1 and kept as it was; listed so it is not mistaken for this port's work |
| **[P]** | added or changed by this port |
| **[UF]** | fixes a defect that is really in upstream 0.5.1 (or in a dependency it uses), not only on this phone |
| **[A]** | adapts an upstream assumption about the Xiaomi phones it was written for, which does not hold on the FP6 |
| **[?]** | origin not established with certainty; said where it applies |

Defects introduced and fixed during the port itself are not listed one by one. They were found in hardware tests
between revisions dev1 and dev8.4.1. Examples: a black screen in dev1, a panic on a third "Back" from a restore
page, MTP writes to FAT32 refused for ownership reasons.

Size of the change, without the test fixtures and `third_party/`:
- about 21 000 lines added and 1 100 removed in 17 crates;
- one new crate (`skyward-check`);
- one new device file (`devices/FP6.toml`).

## 1. Hardware platform: Fairphone (Gen. 6) family, tested on a Gen. 6+
| Change | Where | Label |
|---|---|---|
| Device file with the screen (1116×2484, 480 dpi), module sources (`vendor_boot`, `vendor_dlkm`, `vendor`, `system_dlkm`), the touch module loaded in the background, `modem` as firmware partition, protected partitions, EFS parts, TEE-bound data, log folders and services. Wi‑Fi is configured but untested (§16) | `devices/FP6.toml` | [P] |
| fstab is found by `androidboot.fstab_suffix` (`fstab.default` on the FP6) instead of a fixed `fstab.qcom` | `skyward-block/src/fstab.rs` | [A] |
| Kernel modules in the Android 14 `system_dlkm` layout | `skyward-modules`, `skyward-config` | [A] |
| `persist` mounted at every mount point the stock fstab gives it (two on the FP6) | `skyward-block` | [A] |
| Brightness: a usable maximum for panels that have no Xiaomi `mi,*` device-tree properties (`normal_brightness` in the device file) | `skyward-config`, `skyward` | [A] |
| QTEE start goes on when the stock Health HAL does not re-register quickly (needed before decryption) | `skyward-programs/src/secure.rs`, `skyward` | [A] |
| Battery data: `pd-mapper` and the audio DSP (ADSP) started early; the vendor's post-boot script run | `devices/FP6.toml` (`[[service]]`) | [P] |
| Touch: the first finger is followed in **any** multitouch slot; upstream reads only slot 0, and the FP6's controller often reports taps in slots 1–2 | `skyward/src/fingers.rs`, `input.rs` | [A] |
| AVB footer of the image carries the stock recovery's rollback index (1 on the FP6) instead of 0. An unlocked FP6 then boots the recovery without a rollback error, and normal boot is unaffected | `skyward-pack/src/avb.rs` | [A] |
| The stock build the image is packed on: `[stock]` names Fairphone's factory package FP6.QREL.16.115.0 on its download server and the SHA-256 of the recovery image in it (§18) | `devices/FP6.toml` | [P] |
| Names on the About page and the name file transfer gives the computer: "Fairphone (Gen. 6 / 6+)" and "Snapdragon 7s Gen 3 / Gen 4" (until December 2026 the file named the Gen. 6 alone, although the phone tested is a Gen. 6+; both editions run the same firmware, which does not tell them apart) | `devices/FP6.toml` | [P] |
| Haptics: not configured. The FP6's Awinic haptics driver is not the `qcom-hv-haptics` interface upstream supports, so vibration is off | — | [A] (limitation) |
| Fast-charge indication reads a Xiaomi node that the FP6 lacks; it shows as not fast | `skyward-info` | [U] (cosmetic) |

## 2. Booting the recovery
- **[P]** Faster start:
  - `pd-mapper` and ADSP are started early, and the touch module loads in the background;
  - a start screen stays up until the touch screen is usable, with a fall-back to hardware keys after 20 s;
  - on the tested Fairphone the menu appeared after about 15 s instead of 26 s in earlier revisions of this port; no comparison with Xiaomi boot times was made.

  Where: `skyward-ui/src/boot.rs`, `skyward/src/main.rs`, `devices/FP6.toml`.
- **[P]** If the recovery process is restarted, it takes over what is already there: mounts, the open data
  partition and its keys, the USB state. Nothing is mounted or unlocked twice. Where: `skyward`, `skyward-crypto`, `skyward-sys/src/usb.rs`.
- **[P]** USB: the packer sets `sys.usb.config_disable=0`, without which the FP6's stock recovery never starts `adbd` beside MTP.
  - Idempotent gadget rules (`usb_rules.rs`, `stock_usb.rc`) let a restarted process bind the port again.
  - If MTP cannot be configured, the port falls back to ADB alone.

## 3. Decryption (FBE) and the PIN
- **[U]** The decryption itself is upstream's, unchanged:
  - metadata encryption and file-based encryption with hardware-wrapped keys;
  - unlocking through the phone's own KeyMint, Gatekeeper and QTEE services;
  - entering the PIN, pattern or password.
- **[P]** After a process restart, keys already held by the kernel are recognised: the user is not asked for the PIN
  again, and storage already open is shown (`skyward-crypto/src/data.rs`, `fscrypt.rs`).
- **[P]** The clock is taken from the time daemon's offset (`/data/vendor/time/ats_2`) once the data partition is open.
  A manual time setting is added, kept across reboots and checked against the RTC (`skyward-sys/src/clock.rs`).
- **[UF]** Upstream prints each UI action to stderr with `{:?}`, including the PIN (`Effect::Unlock { code }`) and
  terminal input. Upstream discards stderr, so this is latent there; it would leak secrets as soon as stderr is
  kept. The port logs actions safely (lengths only) before it starts keeping stderr (§15).

## 4. Backup and restore
- **[U]** Kept from upstream:
  - backup parts Boot, System, Data, Media and EFS;
  - 1 GiB files (FAT32-friendly);
  - SHA-256 of every selected part checked before the first write;
  - refusal of a backup from another device;
  - partition size checks;
  - refusal of Data from a newer system.
- **[P]** Backup places: the **microSD card**, besides internal storage and a USB drive.
- **[P]** More checks before the first write:
  - no system update in progress;
  - Data and Media only when `/data` is mounted and no first-boot checkpoint is pending;
  - Boot without System only onto the same system build;
  - protected partitions refused;
  - busy partitions refused.
- **[P]** Interruption safety:
  - a restore marker is written in `/metadata` and in the bootloader control block (`--skyward_restore`, §11) before the first write;
  - it is cleared on success;
  - an interrupted restore comes back to Skyward and can be retried, or Android can be started anyway.
- **[P]** Verification after backup.
- **[P]** A computer-side read-only checker, the new crate `skyward-check`. It checks each part's size and digest and every archive entry.
- **[P]** Per-file errors during a restore offer **Skip / Skip all similar / Abort** instead of stopping.
- **[P]** **Advanced Restore:**
  - choose parts;
  - restore Media in **Merge** or **Mirror** mode (§6);
  - Retry keeps the chosen mode.
- **[P]** `persist` is backed up with EFS, consistently (frozen while it is read), but **never restored**.
- **[P]** TEE-bound data (`vendor/tzstorage`, `vendor/qtee`, face and fingerprint templates) is neither backed up,
  restored nor wiped.
- **[P]** fs-verity: files that had an fs-verity check are restored with a warning about why the check is not reinstated.
- **[UF]** The `tar` crate 0.4.46 used by upstream splits a PAX extended header at newlines. A binary extended
  attribute that contains a newline (seen in an FP6 `security.sehash`) then makes the whole Data archive unreadable
  ("malformed pax extension"), and the restore fails before writing.
  - The port uses a local copy of `tar` 0.4.46, `third_party/tar`, that reads PAX records by their length, as POSIX defines.
  - This follows upstream tar-rs PR #476 for issue #452; see `third_party/tar/SKYWARD.md`.
  - The defect is in upstream's dependency, so it can affect upstream Skyward on any phone with such attributes.

## 5. Data and Media separation
Upstream 0.5.1 already separated application data from user Media in its backup format, including the
shared app directories in Data. The port did not invent the two categories: it unified the rules used by
backup, restore and Advanced Wipe so each operation respects the same boundary. In particular, upstream's
Classic Wipe of internal storage is broader than a Media backup; the new Advanced Media wipe is narrower.
Path and file-type conflicts must not delete an object belonging to the other category. This is a change to
the restore and wipe safeguards, not evidence that every upstream backup on Xiaomi mixed the categories.

- **[P]** A single classifier (`skyward-backup/src/layout.rs`) decides what each place in `/data` is:
  - keys (FBE, lock screen, keystore, Gatekeeper);
  - TEE-bound data;
  - recreatable data (caches, dalvik-cache, OTA leftovers);
  - users' files (Media);
  - the rest of Data.

  Every list derives from it: what Data and Media backups skip, what "Data, keeping keys" leaves, and what a Media wipe leaves.
- **[P]** A file directly in `/data/media` counts as Media.
- **[P]** A restore never deletes an object of the other area that sits where it writes.
- **[P]** Created files take their owner from the filesystem's properties (internal storage versus FAT32 card).

## 6. Merge and Mirror (Media restore)
- **[P]** **Merge** brings back what the backup holds (missing files, changed files, owners and modes) and keeps
  files that are not in the backup.
- **[P]** **Mirror** makes internal storage equal to the backup:
  - before anything is removed, it shows a preview list of what would be taken away, with its total size;
  - it asks for explicit consent;
  - a stale preview is refused.
- **[P]** The result names the mode actually used. `backup.toml` is unchanged, so backups stay compatible with upstream.

## 7. Advanced Wipe
- **[U]** Upstream's wipe and format of data.
- **[P]** A Wipe menu with Classic and **Advanced** entries: internal storage only (users' files); the data partition
  except its encryption keys ("Data, keeping keys"); logs.
- **[P]** One deletion mechanism for Mirror, Advanced Wipe and restore conflicts. It removes one object at a time
  and a folder only once it is empty. It never follows links and never crosses a mount point or an fscrypt root.
  It skips protected patterns. When it cannot tell what an object is, it refuses.
- **[P]** TEE-bound data and exclusions are kept (§4).

## 8. MTP: internal storage and microSD
- **[U]** Upstream's MTP responder for internal storage (`skyward-mtp`) and its configfs gadget.
- **[P]** Two storages: internal storage (`0x00010001`, offered after decryption, without reconnecting USB) and the
  microSD card (`0x00020001`, while it is inserted and not ejected).
- **[P]** Coordination with jobs:
  - while a backup, verify or restore uses a storage, MTP gets it read-only or not at all;
  - leases are per session;
  - a revoked storage answers `STORE_READ_ONLY` / `STORE_NOT_AVAILABLE`, and the command that ran into the revocation is not carried out.
- **[P]** Safe ends:
  - a transfer cut by an error ends cleanly;
  - an interrupted data phase sent by the computer is read to its end as nothing;
  - a wait has one idle deadline instead of being renewed by every event;
  - writes are finished in a fixed order.
- **[P]** All writes to removable media go through one accounting, used by eject and by the exit sequence.
- **[?]** Some of these MTP fixes may also apply to upstream's MTP code (interrupted data phase, idle deadline).
  They were found on the FP6, and this port did not test whether upstream behaves the same on its phones.

## 9. Mounting filesystems and removable media
- **[U]** Upstream's USB drive support (read-only by default) and its partition mounting.
- **[P]** microSD: card slots come from the stock fstab's `voldmanaged=sdcard…` entries, as Android's vold does it. Hot insertion is polled, as upstream polls USB drives.
- **[P]** **Eject** for the microSD card and the USB drive:
  - refused while a job holds the medium;
  - otherwise sync, revoke from MTP, then read-only or unmount;
  - the result is reported, and a failure stays as a warning.
- **[P]** Persistent warnings on the main screen: data still being written, or a medium stuck read-only.
- **[P]** Before every reboot or power-off, removable media are revoked from MTP, synced and set read-only.
- **[P]** The FAT "dirty" bit is left untouched: no automatic fsck or reset.

## 10. Power key, reboot and power off
- **[U]** Upstream's reboot targets (system, recovery, bootloader, fastbootd) and power-off.
- **[P]** A Power-key scheme, measured on release:
  - short press: turns the screen off and locks it;
  - 0.6–3 s: a hint;
  - 3–8 s: carries out the selected action;
  - longer: nothing.

  Fastbootd keeps upstream's control: volume keys select, Power confirms.
- **[P]** The exit sequence of §9 runs before every reboot, power-off and system switch.

## 11. Bootloader control block (BCB)
- **[U]** Upstream reads and writes the BCB in `misc` (Android's recovery commands such as `--wipe_data`).
- **[P]** A restore writes `--skyward_restore` before its first write and clears it on success, so an interrupted
  restore returns to Skyward instead of Android (`skyward-sys/src/bcb.rs`).

## 12. User interface
- **[P]** A page stack, so "Back" returns where it should after nested dialogs and repeated restores.
- **[P]** New pages and dialogs for the features above: Advanced Restore, Merge/Mirror preview, Skip/Abort, Wipe
  menu, eject, warnings, clock, charging indicator, start screen.
- **[P]** Texts for these were added to all 15 locale files (the build requires every locale to have every text).
  The port's records show no review of these translations by native speakers; corrections are welcome.
- **[U]** Everything else in the UI: layout, fonts, themes, file manager basics, terminal and search.

## 13. ADB
- **[U]** Root ADB without authorization. Upstream's packer sets `ro.secure=0`, `ro.adb.secure=0` and
  `ro.debuggable=1` in the recovery's properties. This port keeps that unchanged; see [SECURITY.md](SECURITY.md).
- **[P]** `adbd` runs beside MTP on the FP6 (`sys.usb.config_disable=0`), falls back alone if MTP fails, and comes
  back after a process restart.
- Known: on Linux, closing the MTP device in the file manager (libmtp) resets USB and drops ADB until
  `adb kill-server`. This is computer-side behaviour, documented in [KNOWN_ISSUES.md](KNOWN_ISSUES.md).

## 14. Security
- **[P]** SELinux: the FP6's stock recovery enforces SELinux, and its policy gives the recovery domain none of what
  Skyward needs (loading modules, running QTEE services, device-mapper).
  - The packer gained a step (`skyward-pack/src/sepolicy.rs`) that makes the domains a device file names permissive.
  - The FP6 file names all of them (`[selinux] permissive = ["*"]`).
  - This is the environment upstream was developed in, but it removes SELinux as a barrier in the recovery.
- **[P]** Secrets are kept out of logs (§3).
- **[P]** Restores refuse protected partitions (bootloaders, TrustZone, keys and the like, listed in the device file).
- **[P]** Skyward's self-update from GitHub is disabled at build time (§16).
- **[U]** Unauthorized root ADB (§13).

## 15. Additional utilities
- **[P]** `blkid` and `hexdump` in the terminal (`skyward-install/src/commands/`).
- **[P]** `skyward-check`, the computer-side backup checker (§4).
- **[P]** stderr of the recovery kept in `/skyward/run/stderr.log`, rotated at 8 MiB, with monotonic time stamps.
- **[P]** A charging indicator and the clock setting (§3).

## 16. Upstream functions switched off, not available, or not tested on the FP6
Functions that do not work on the FP6 are kept apart from those that are there and merely untested.

| Function | State in this port | Label |
|---|---|---|
| Self-update of Skyward from GitHub releases | **switched off**: behind the new Cargo feature `self-update`, not built by default, no page offers it. The code is kept | [P] |
| Online check for system updates (Xiaomi's update protocol) | **not available**: not configured for the FP6 (`[update]` absent; `[stock]` is there for the build only, §18); no client for Fairphone's server | [A] |
| Installing ZIP and OTA packages from the recovery | upstream's code, available; **not tested** on the FP6 | [U] |
| Wi‑Fi | **configured** in `devices/FP6.toml` (`[wlan]`), so its page is offered; **not tested** on the phone (deferred by the owner). Not switched off | [P] (configuration), [U] (code) |
| Dual boot | upstream's code, unchanged; its page is offered on the FP6's A/B partitions; **not tested** (deliberately) | [U] |
| USB OTG drives | upstream's support and the port's eject; **not tested**, no hardware was at hand | [U]/[P] |
| Vibration | **not available**: not configured (§1) | [A] |
| logd in the recovery | **not available**: the FP6's stock recovery has no `logd` binary or rule; upstream's `[logd]` only adds libraries for one there, and is not set | [A] |
| Building every device in CI, and releases | replaced by a workflow for the FP6 alone that hands nothing out (§18) | [P] |

## 17. Upstream limitations that remain
- Unauthorized root ADB and the trust model that comes with it.
- Tests whose names start with `on_the_phone` need a phone in Skyward; none of them run on a computer.
- The other `devices/*.toml` files are upstream's (Xiaomi and Redmi phones). The shared code changed in this port
  was tested only on the FP6.
- `skyward-pack described` reads only update payloads. The FP6's fixtures in `crates/skyward-programs/tests/described/FP6`
  were taken out of the partitions of the factory package by hand during the port, in the same layout.

## 18. Build, stock recovery and CI (publication)
Made when the port was prepared for publication (December 2026), after the hardware tests. They change how the
image is built, not what the recovery does on the phone.
- **[P]** `skyward-pack stock` also reads **factory packages**: zips that keep each partition's image as a file, as
  Fairphone publishes its builds. Upstream reads only full update packages with an update payload (Xiaomi's).
  - The upstream path is tried first and is unchanged. When the package holds no `payload.bin`, the new module
    `skyward-pack/src/factory.rs` reads the zip's directory and `images/recovery.img` on the server with HTTP range
    requests (about 17 MB of the FP6's 3.8 GB package), and checks the image's SHA-256 against the device file.
  - It uses `ureq` 3.5.0 and `zip` 8.6.0, at the versions and features the recovery itself already builds them with;
    `Cargo.lock` gained only these two entries in `skyward-pack`'s list of dependencies.
  - Tests: unit tests with zips made in memory and a small HTTP server on the computer (no download).
  - `skyward-pack described`, which takes test fixtures out of update packages, was not extended (§17).
- **[P]** `devices/FP6.toml` has a `[stock]` section, as each upstream phone's file does, and names the Gen. 6
  family on the About page (§1). The device file is copied into the image, so the image differs from the tested
  `dev8.4.1` in that text (and in dependency paths); the recovery does not read `[stock]` on the phone. Where:
  `devices/FP6.toml`; its test in `skyward-config`.
- **[P]** `scripts/build_fp6.sh` builds with the stock recovery from Fairphone's server, or from a local copy of the
  factory package given as its argument, and keeps the stock recovery for the next build on the user's computer.
  It maps the build computer's paths out of the binaries. It never flashes, signs or locks anything.
- **[P]** The GitHub workflow (`.github/workflows/build.yml`) builds the FP6 only. It keeps upstream's lint and test
  job, adds the `self-update` and `tar` tests, builds the image with the script, and shows its SHA-256. It has no
  release or artifact upload: upstream's tag check, device matrix and release job are removed. Nothing of the
  firmware and no image is kept on GitHub: the job that builds the image takes the stock recovery from Fairphone's
  server on every run, does not cache `target/`, and removes the stock recovery and the image at its end. A run by
  hand with `require_reference` fails unless the image is the reference one.
- **[P]** The setup action (`.github/actions/setup/action.yml`) is upstream's with one input added,
  `cache-targets`, passed to `Swatinem/rust-cache` (default `"true"`, as before).
- **[P]** `.gitignore` keeps factory packages and partition images out of the repository.
- **[P]** Code comments that named the "Fairphone (Gen. 6)" as the phone a behaviour was seen on now say "FP6"
  (comments only; the lines stay where they were).
- **[P]** Documentation: this file, `README.md`, `README.ru.md`, `CHANGELOG.md` and `docs/`. The upstream READMEs
  are kept as `README.upstream*.md`, with a note that their installation steps are upstream's and only for
  reference, and with their language links pointed at the renamed files.
