# Porting history

How this tree came to be, from the downloaded upstream sources to the accepted revision `dev8.4.1` and its
publication. Only facts
confirmed by the project's records (git metadata of the working copy, build logs, image checksums, test reports)
are given; where something could not be established, it says so.

## 1. Origin of the sources
| Question | Answer |
|---|---|
| Repository downloaded | **https://github.com/kirklin/skyward**: the original Skyward by Kirk Lin, **not** a third-party port. The working copy's only remote is `origin = https://github.com/kirklin/skyward` |
| Branch, tag, commit | branch `main` at commit **`43ec6da19402cf344b966bbb8c85c04fd2ffdcad`** ("chore: release 0.5.1", Kirk Lin, 2026-11-22), workspace version **0.5.1**. No tag was recorded with the clone |
| When | cloned 2026-11-27 07:35 UTC. A local branch `fp6` was created at the same commit 10:14 UTC; all port work stayed in that working tree |
| License at that commit | **GPL-3.0-or-later**: `LICENSE` holds the GPLv3 text, `Cargo.toml` says `license = "GPL-3.0-or-later"`, the README ends with "License: GPL-3.0-or-later". Upstream moved to AGPL-3.0-or-later on 2026-12-11 (commit `891ab615`), after this base |
| Phones the sources were written for | Xiaomi and Redmi phones on Qualcomm SoCs: 22 device files, `annibale` … `zorn`, e.g. `nuwa` = Xiaomi 13 Pro. No Fairphone support existed |
| Relation to today's upstream | `43ec6da` is an ancestor of upstream `main` (40 commits behind on 2026-12-22). This port does **not** include those later commits |

Third-party ports of Skyward (`skyward-for-nuwa`, `skyward-hummer`, `skyward-for-MI10`) were **not** used. They
were looked at only when preparing this tree for publication.

Other sources consulted, but not part of this tree:
- Fairphone's factory package FP6.QREL.16.115.0, analysed for its partitions, fstab, modules, init scripts and SELinux policy;
- the LineageOS device tree for FP6 (`lineage-23.2`);
- Fairphone's open touch-driver and vibrator sources;
- AOSP `mkbootimg` and `avbtool`.

## 2. Stages
Each revision was built from the same tree, packed on top of the stock 16.115 recovery and tested on one phone by
its owner: a **Fairphone (Gen. 6+)** (12 GB RAM; the recovery measured 11 738 556 KiB and a fastest CPU core of
2.7 GHz on it), with firmware FP6.QREL.16.115.0, bootloader unlocked, slot b. The executor never operated the phone.
No Fairphone (Gen. 6) was used at any stage.

| Revision | Date (2026) | Main content | Hardware test |
|---|---|---|---|
| research | 11-27 | Study of Skyward's code and of the FP6 firmware; plan; decision to keep Skyward's architecture (device file plus minimal code changes) | — |
| dev1 | 11-27 | First image: device file, fstab by boot suffix, Android 14 module layout, persist mount points, AVB footer with the stock rollback index, SELinux made permissive | recovery boots, but the screen stays black |
| dev2 | 11-27 | Display fix, brightness without Xiaomi properties, QTEE start despite a slow Health HAL, ADSP/pd-mapper for battery data | — |
| dev3 | 11-27…28 | ADB beside MTP (`sys.usb.config_disable`), touch in any slot, stderr log without secrets, restore safety checks, microSD as a backup place | decryption, ADB+MTP, touch, backup to card and Media restore passed. **Data restore failed** (PAX parsing in `tar`) |
| dev4 | 11-28 | Patched local copy of `tar`, `skyward-check`, BCB restore marker, TEE-bound data excluded, self-update disabled | **Data restore passed**. This revision became the frozen checkpoint |
| dev5 | 11-29 | Skip / Skip all similar / Abort for per-file restore errors | (with dev7.1) |
| dev6 | 11-29 | persist never restored, clock, charging indicator, `blkid`/`hexdump` | (with dev7.1) |
| dev7 | 11-29 | Advanced Restore, Advanced Wipe, the shared Data/Media classifier | (with dev7.1) |
| dev7.1 | 12-01 | Review fixes: Merge/Mirror rules, Wipe menu, bottom-up deletion, clearing the BCB on success | backup, verify, Merge, Mirror preview, Skip/Abort passed |
| dev7.2 | 12-01 | Power key when nothing is selected, process restart taking over state, USB on restart | — |
| dev7.3 | 12-02 | Data/Media ownership when writing; no deletion of the other area's objects | full cycle passed: real Mirror, Advanced Wipe of Media and of Data keeping keys, Advanced Restore of Data, Android afterwards |
| dev8 | 12-02 | MTP with two storages (internal and microSD), microSD eject, the exit sequence | — |
| dev8.1 | 12-02 | MTP leases per session, USB drive eject, revised Power scheme, Mirror preview list | — |
| dev8.2 | 12-03 | Safe ends of MTP transfers, Fastbootd control, Power hints, strict CI | mostly passed. Defects found: MTP write to FAT32, a panic on a third Back |
| dev8.3 | 12-03 | Those defects fixed; faster start (menu about 15 s instead of 26 s); idempotent USB rules; persistent warnings | passed, three smaller defects |
| dev8.4 | 12-03 | Interrupted MTP data phase drained; eject failure kept as a warning; touch readiness at start | (superseded by dev8.4.1) |
| **dev8.4.1** | 12-04 | Review fixes: why a storage was revoked is answered; a revoked dataset is not carried out; one idle deadline; touch readiness when its module loaded early | **accepted** 2026-12-04: cold boots, interrupted 600 MiB transfer, exit to Android |

The accepted image, built on the build machine, had SHA-256
`62511630714073b0ada4c4b3f96609b3e48fd1971748d8b69d89a4f8e9342b64` (104 857 600 bytes). On 2026-12-22 a clean
build of the tree prepared for publication, with the same dependency paths, gave that image bit for bit.

## 3. After acceptance
Between 2026-12-05 and 2026-12-10 the owner ran separate experiments: signing the images with a personal AVB
key, relocking the bootloader, and comparing hardware attestation in different boot states. Their general findings
are summarised in [SECURITY.md](SECURITY.md).
- Those experiments did not change this source tree.
- The personal key and all phone-specific data stay private.

## 4. Preparing the publication
Made in December 2026 without changing what the recovery does on the phone; listed in
[CHANGES_FROM_UPSTREAM.md](CHANGES_FROM_UPSTREAM.md) §18.

| Step | Date | Content |
|---|---|---|
| Source tree | 12-22 | The `dev8.4.1` sources without the working repository's history; documentation and `scripts/build_fp6.sh` added; a clean build reproduced the accepted image |
| Build and CI | 12-23 | `skyward-pack stock` reads factory packages, `[stock]` in `devices/FP6.toml`, the script takes the stock recovery from Fairphone's server or a local package, a workflow for the FP6 alone; the documentation corrected |
| Corrections after review | 12-24 | The tested phone named correctly (Gen. 6+; earlier documents and `devices/FP6.toml` said Gen. 6); the About page names the Gen. 6 family; the workflow keeps no firmware or image in GitHub's caches; installation steps per slot; security notes and other documents checked against the test records |
| Repository | — | Prepared as a fork of `kirklin/skyward`: upstream's history up to `43ec6da`, then the port as one commit |

The image of the published sources differs from the accepted one only in the device file inside it (`[stock]`,
and the model and chipset names) and in the dependency paths; see [BUILDING.md](BUILDING.md) §6.

## 5. What could not be established
- Upstream's own test history for its Xiaomi phones. This port's changes to shared code were tested only on the FP6.
- Whether some MTP fixes (interrupted data phase, idle deadline) correct behaviour that upstream also shows on its
  phones; see [CHANGES_FROM_UPSTREAM.md](CHANGES_FROM_UPSTREAM.md) §8.
- Who authored individual upstream lines, beyond the commit metadata. Attribution follows upstream's repository.
