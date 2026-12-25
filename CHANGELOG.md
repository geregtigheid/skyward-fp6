# Changelog — Skyward for Fairphone 6

Port revisions on top of upstream Skyward 0.5.1 (`43ec6da`). The version printed by the recovery stays upstream's,
`0.5.1`. Details: [docs/PORTING_HISTORY.md](docs/PORTING_HISTORY.md) and
[docs/CHANGES_FROM_UPSTREAM.md](docs/CHANGES_FROM_UPSTREAM.md).

## Publication: GitHub build and documentation (2026-12-25)
- [Build #1](https://github.com/geregtigheid/skyward-fp6/actions/runs/51752532626) at commit `780d483` passed both jobs, including
  the strict reference image check (`6fc2fd05df3df154bf6f17fcc582d5ec64b591a96c31acde16404f7607d93d63`). No image was published.
- The English and Russian READMEs explain the practical differences from Skyward 0.5.1, the Data/Media boundary,
  the reasons for protecting device-specific data, and the status of omitted and untested features.
- Documentation only; the recovery code, device configuration and reference image are unchanged.

## Publication: corrections after review (2026-12-24)
- The tested phone is named correctly: a **Fairphone (Gen. 6+)**. Earlier documents said Gen. 6. The Gen. 6 runs
  the same firmware but was never tried.
- `devices/FP6.toml`: the About page and the file-transfer name say "Fairphone (Gen. 6 / 6+)" and
  "Snapdragon 7s Gen 3 / Gen 4" instead of the Gen. 6 alone. This changes the image (the device file is part of it);
  nothing else in the recovery changes. Code comments say "FP6" where they named the Gen. 6.
- GitHub workflow: the stock recovery is no longer kept in the Actions cache, the job that builds the image does not
  cache `target/`, and it removes the stock recovery and the image at its end; a run by hand can require the
  reference image.
- Documentation: compatibility warning at the top of the README and the installation guide; installation commands
  per slot; security notes checked against the test records (CE and DE storage, writing versus booting, what was
  and was not tested of RKP, attestation and Widevine); functions switched off kept apart from untested ones;
  building without network described correctly; the project's purpose and author.
- Clean build check: see the end of this file.

## Publication: build and CI (2026-12-23)
- `skyward-pack stock` reads factory packages: the stock recovery is taken out of Fairphone's factory package on
  its server, about 17 MB of 3.8 GB, and checked by its SHA-256.
- `devices/FP6.toml`: `[stock]` names FP6.QREL.16.115.0 and its recovery image. The device file is part of the image,
  so the image changes in that text; the recovery does not use it.
- `scripts/build_fp6.sh`: without an argument it takes the stock recovery from Fairphone's server; with a local
  factory package as argument, from that file. The stock recovery is kept for the next build.
- GitHub workflow for the FP6 alone: lint, tests, the image and its SHA-256; nothing is uploaded or released.
- Documentation: build from scratch, security notes corrected (what was observed, what is assumed), MiSans terms,
  community and maintenance, upstream README marked as reference.
- Clean build check: see the end of this file.

## Publication tree (2026-12-22)
- Source identical to revision `dev8.4.1`. No code change.
- Added:
  - this changelog;
  - README files (the upstream README kept as `README.upstream*.md`);
  - documents in `docs/`;
  - `scripts/build_fp6.sh`, which builds from a local copy of Fairphone's factory package.
- A clean build with the same dependency paths reproduced the accepted `dev8.4.1` image bit for bit
  (`62511630…9e342b64`).

## dev8.4.1 (2026-12-04) — accepted
Review fixes of dev8.4:
- a storage revoked from MTP is answered by how it was taken back;
- a dataset whose storage was revoked is not carried out;
- one idle deadline per wait;
- touch readiness also when the touch module loaded before the UI started.

Accepted after hardware tests: cold boots, an interrupted 600 MiB transfer, exit to Android.

## dev8.4 (2026-12-03)
- An interrupted MTP data phase is read to its end.
- A failed eject is kept as a warning.
- The menu waits for the touch screen's input device.

## dev8.3 (2026-12-03)
- Fixes from dev8.2's tests:
  - MTP writes to FAT32 (owners);
  - "Back" after repeated restores.
- Faster start: menu after about 15 s.
- Idempotent USB gadget rules; persistent storage warnings.

## dev8.2 (2026-12-03)
- Safe ends of MTP transfers with errors.
- Fastbootd keeps the volume/Power control.
- Power-key hints; Mirror preview kept up to date; deleting backups.

## dev8.1 (2026-12-02)
- MTP leases per session and storage access during jobs.
- Ejecting a USB drive.
- Revised Power-key scheme; Mirror preview with a list.

## dev8 (2026-12-02)
- MTP with two storages (internal storage and microSD).
- Ejecting the microSD card; the exit sequence (media synced and read-only before reboot).

## dev7.3 (2026-12-02)
- Data/Media ownership when restoring.
- A restore never deletes an object of the other area.

## dev7.2 (2026-12-01)
- Power key when nothing is selected.
- A restarted recovery process takes over the existing state.
- USB on restart; `blkid` fixes.

## dev7.1 (2026-12-01)
- Merge/Mirror rules; Wipe menu.
- Safe bottom-up deletion; BCB cleared after a successful restore.

## dev7 (2026-11-29)
- Advanced Restore, Advanced Wipe, the shared Data/Media classifier.

## dev6 (2026-11-29)
- persist backed up but never restored.
- Clock setting; charging indicator; `blkid` and `hexdump`.

## dev5 (2026-11-29)
- Skip / Skip all similar / Abort for per-file restore errors.

## dev4 (2026-11-28)
- Patched copy of the `tar` crate (PAX records read by length) — Data restore works.
- `skyward-check`; BCB restore marker; TEE-bound data excluded; self-update disabled.

## dev3 (2026-11-27…28)
- ADB beside MTP; touch in any multitouch slot.
- stderr log without secrets; restore safety checks; microSD as a backup place.

## dev2 (2026-11-27)
- Display.
- Brightness without Xiaomi properties.
- QTEE start despite a slow Health HAL; ADSP/pd-mapper for battery data.

## dev1 (2026-11-27)
- First FP6 image:
  - `devices/FP6.toml`, fstab by boot suffix, Android 14 module layout;
  - persist mount points, AVB footer with the stock rollback index;
  - SELinux domains made permissive.

## Clean build check of the publication tree
- 2026-12-24, from scratch, each run in an empty home folder of a sandbox that saw only the system's own programs: the
  repository cloned, the tools installed from their official servers as [docs/BUILDING.md](docs/BUILDING.md) §2
  says, then
  - `bash scripts/build_fp6.sh` (stock recovery from Fairphone's server), again from the kept stock recovery, and
    again after damaging that copy;
  - `bash scripts/build_fp6.sh <factory package downloaded from Fairphone>`, built with the network cut off;
  - the commands of the GitHub workflow in a fresh clone.
- All gave `6fc2fd05df3df154bf6f17fcc582d5ec64b591a96c31acde16404f7607d93d63` ([docs/BUILDING.md](docs/BUILDING.md) §6), as required.
- Tests on the computer: the commands of [docs/BUILDING.md](docs/BUILDING.md) §7 and the bind-mount tests, all passed.
- Earlier check (2026-12-23) of the tree before these corrections: `5cc3e74707d09f34e914370f0023f9a81755ad898cf502596fab8a698f463277`.
