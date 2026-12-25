# Skyward for Fairphone 6

Unofficial port of Kirk Lin's [Skyward Recovery](https://github.com/kirklin/skyward).
Tested on a Fairphone (Gen. 6+), Android 16, FP6.QREL.16.115.0.
Published as a community contribution. No regular maintenance is planned ([Community and maintenance](#community-and-maintenance)).
Anyone can build it from these sources: see [Building](#building).

> [!CAUTION]
> **Physically tested on one phone only: a Fairphone (Gen. 6+)**, with
> - firmware **FP6.QREL.16.115.0**,
> - Android **16**,
> - Android security patch level **2026-10-05**,
> - the bootloader **unlocked**.
>
> The Fairphone (Gen. 6) runs the same firmware, but this port was **never tried on one**. Other firmware versions,
> **Android 17 included**, are **not** supported: do not install the image on them. An image that does not match
> the phone's firmware can **lose your data** or leave the phone **unable to boot**.
>
> **Never lock the bootloader with the unsigned recovery image this project builds.** Do not downgrade the phone's
> firmware to make it fit: rollback protection can make that fail or leave the phone unbootable.
>
> Before flashing, check the exact firmware version, the active slot, the bootloader's lock state and the image's
> SHA-256: [docs/INSTALLATION.md](docs/INSTALLATION.md).

> [!NOTE]
> This is **not** the official Skyward project and **not** a Fairphone product. It is not endorsed by Kirk Lin
> or by Fairphone. Report problems of this port here, not to them.

## Why this port exists
This port was first made for personal use, by one owner of a Fairphone (Gen. 6+), to that owner's own
requirements and preferences. It was not developed as a general product for everyone. Its priorities were:
- reliable backup and restore;
- decryption of the user's data;
- the microSD card;
- MTP file transfer;
- keeping Data and Media apart;
- the wipe and restore modes the owner needed;
- a recovery that is convenient to control.

The sources are published as a voluntary contribution, so that other Fairphone owners can use, study and develop
the port themselves. There is no promise of regular maintenance, of support for new firmware, or that every
problem will be fixed.

## What this is
Skyward is an Android recovery written in Rust. It runs the phone's own drivers and services from the stock
firmware. This repository is Skyward **0.5.1** (upstream commit
[`43ec6da`](https://github.com/kirklin/skyward/commit/43ec6da19402cf344b966bbb8c85c04fd2ffdcad), 2026-11-22),
ported to the Fairphone (Gen. 6) family, codename `FP6`.

The port keeps upstream's architecture, layout and build: the same crates, a device file `devices/FP6.toml`,
and an image packed by `skyward-pack` on top of the phone's stock recovery partition.

The upstream README is kept as [README.upstream.md](README.upstream.md) ([中文](README.upstream.zh-CN.md)), with a
note at its top. It is **reference only**: it describes Skyward's features in general and how upstream builds and
installs Skyward on Xiaomi and Redmi phones. Its installation steps are not the Fairphone's; those are in
[docs/INSTALLATION.md](docs/INSTALLATION.md). [README.ru.md](README.ru.md) is a Russian version of this file.

## Tested configuration
| | |
|---|---|
| Phone | **The Fairphone (Gen. 6+)**, 12 GB RAM, 256 GB; Snapdragon 7s Gen 4 by Fairphone's specifications (the phone's software reports SM7635); codename `FP6` |
| Firmware | **FP6.QREL.16.115.0** (`Fairphone/FP6/FP6:16/FP6.QREL.16.115.0/WS1R:user/release-keys`), Android 16, security patch level 2026-10-05 |
| Bootloader | unlocked; the image flashed to the recovery partition of the active slot (slot b in all tests) |
| Port revision | `dev8.4.1`, accepted after hardware testing on 2026-12-04 |

**Not tested:**
- the Fairphone (Gen. 6) (8 GB, Snapdragon 7s Gen 3). It runs the same FP6 firmware, which is why the names in
  this repository say FP6; that the port works there is an assumption;
- other firmware versions;
- a locked bootloader with this image.

See [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md) and, for experiments with a locked bootloader,
[docs/SECURITY.md](docs/SECURITY.md) §4.

## Verified on the phone
These were checked on that Fairphone (Gen. 6+) during the port's acceptance tests:
- Booting into Skyward from the recovery partition: display, the ESWIN touch screen, the menu after about 15 s.
- Decryption of the data partition (file-based encryption with hardware-wrapped keys) with the screen-lock PIN.
- Root ADB, and MTP to the computer for internal storage and the microSD card (FAT32), at the same time as ADB.
- Backup to the microSD card or internal storage, with verification. A computer-side checker, `skyward-check`, is included.
- Restore of Data and Media, including Advanced Restore: Media in **Merge** or **Mirror** mode, with a preview of
  what Mirror would remove. Per-file errors offer Skip / Skip all similar / Abort; interrupted restores can be retried.
- Advanced Wipe: internal storage only, or the data partition while its encryption keys are kept.
- MicroSD hot plug, mount and eject. Clock setting kept across reboots. Charging status (shown as full).
  `blkid` and `hexdump` in the terminal.
- Fastbootd. Rebooting to Android after Skyward has synced the media.

Present in the code but **not tested on the phone**: installing ZIP and OTA packages, Wi‑Fi (configured, its page
is offered), dual boot, USB OTG drives, rebooting to the bootloader and powering off from Skyward's menu, the file
manager's other actions. **Switched off or not available** on the FP6: Skyward's self-update, the online check for
system updates, vibration, and logd. Details: [docs/KNOWN_ISSUES.md](docs/KNOWN_ISSUES.md).

## Differences from upstream Skyward (summary)
- **Fairphone support:** device file; fstab found by the boot suffix; the Android 14 kernel module layout; persist
  where the stock fstab puts it; brightness without Xiaomi properties; touch in any multitouch slot; the audio DSP
  started for battery data; an AVB footer that keeps the stock rollback index.
- **SELinux:** the stock FP6 recovery enforces SELinux; the packer makes all domains permissive.
- **Backup and restore:** microSD as a backup place; checks before the first write and an interruption marker;
  Advanced Restore with Merge and Mirror; one classifier for Data, Media, keys and TEE-bound data; persist backed
  up but never restored; a fixed copy of the `tar` crate.
- **MTP:** internal storage and the microSD card, coordinated with backup and restore jobs.
- **Control:** a Power-key scheme with hints, a page stack, a start screen until the touch screen is ready.
- **Utilities:** `blkid`, `hexdump`, a clock setting, a charging indicator, a stderr log that hides secrets.
- **Build and CI:** `skyward-pack stock` also reads Fairphone's factory packages; the GitHub workflow builds the FP6
  image only and keeps nothing of it on GitHub.

Full list: [docs/CHANGES_FROM_UPSTREAM.md](docs/CHANGES_FROM_UPSTREAM.md) ·
history: [docs/PORTING_HISTORY.md](docs/PORTING_HISTORY.md) · [CHANGELOG.md](CHANGELOG.md).

## Building
You need Linux x86_64 with a C compiler, `git`, `curl` and `unzip`, and, all from their official sources:
- Rust 1.100.0 (rustup installs it from `rust-toolchain.toml`, with the `aarch64-linux-android` target);
- the Android NDK r29;
- cargo-ndk 4.1.2.

The image is built on top of the stock recovery of Fairphone's official factory package
`FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip`. That proprietary image is not part of this repository: the
build takes it from Fairphone's server (about 17 MB of the 3.8 GB package) or from a copy of the package you
downloaded, and checks its SHA-256 either way.

```sh
export ANDROID_NDK_HOME=/path/to/android-ndk-r29
bash scripts/build_fp6.sh                    # stock recovery from Fairphone's server
# or with a copy of the factory package you downloaded before (no firmware download):
bash scripts/build_fp6.sh /path/to/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip
# -> target/fp6/skyward-fp6.img and its SHA-256
```
A build with no network at all also needs the tools installed and the Rust dependencies downloaded beforehand
([docs/BUILDING.md](docs/BUILDING.md) §3.3). Installing the tools, step-by-step commands, the reference image's
SHA-256 and the CI are in the same document. The script only builds: it does not flash, sign or lock anything. No
prebuilt images are published.

## Installing
Read [docs/INSTALLATION.md](docs/INSTALLATION.md) and [docs/SECURITY.md](docs/SECURITY.md) first. In short:
- the bootloader must be unlocked, and the phone must run FP6.QREL.16.115.0;
- back up your data;
- keep the stock recovery of the same firmware (the build keeps it in `target/stock/FP6/`);
- flash the image to the recovery partition of the **active** slot only, with the command for that slot.

**Never lock the bootloader with this image.** On the tested phone, every boot state other than GREEN (unlocked
ORANGE, or locked YELLOW with the owner's own key) could create neither the certificate request for hardware key
attestation nor the Widevine L1 provisioning request; see [docs/SECURITY.md](docs/SECURITY.md) §4.

## Security in one paragraph
- While Skyward runs, **any computer connected over USB gets a root shell through ADB, with no prompt on the phone**.
  This is upstream's design. Whoever has the phone in Skyward and a cable can read and change partitions and erase
  the phone without your PIN.
- Before the PIN, the users' own encrypted (CE) files stay encrypted, but what Android keeps readable before
  sign-in (DE storage), `persist`, the modem's partitions and logs are open to that root shell. After the PIN, the
  user's files are open too, until the phone reboots.
- SELinux in the recovery is permissive.
- Do not leave the phone unattended in Skyward, and reboot to Android when you are done.
- Details: [docs/SECURITY.md](docs/SECURITY.md).

## Community and maintenance
This port is published for the community, as it is. Regular maintenance, new features and ports to newer firmware
are not planned. Fixes for problems that stop people from building it from these sources may still come.

Reports, questions and improvements are welcome from anyone: open an issue, start a discussion or send a pull
request in this repository. Problems of this port belong here, not to Kirk Lin or to Fairphone.

## Authors and license
- Skyward: © Kirk Lin and the Skyward contributors; their history is kept in this repository.
- The Fairphone port: geregtigheid.
- **GPL-3.0-or-later** ([LICENSE](LICENSE)), the license of upstream Skyward at commit `43ec6da`. The changes of
  this port are under the same license.
- Upstream later moved to AGPL-3.0-or-later (2026-12-11). That change applies to later upstream versions, not to this tree.
- Fonts, the patched `tar` crate, test data and other third-party components:
  [docs/THIRD_PARTY_NOTICES.md](docs/THIRD_PARTY_NOTICES.md).
- The interface uses the **MiSans** font by Xiaomi (`resources/fonts/MiSansVF.ttf`, kept from upstream unchanged),
  under Xiaomi's MiSans license agreement: https://hyperos.mi.com/font/en/download/ (see also the
  [FAQ](https://hyperos.mi.com/font/en/faq/)). It is not covered by the GPL; see THIRD_PARTY_NOTICES.
- Fairphone's firmware is not included and remains Fairphone's.
