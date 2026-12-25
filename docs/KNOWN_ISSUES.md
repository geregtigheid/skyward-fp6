# Known issues and limitations

Of revision `dev8.4.1`, as accepted after hardware testing on one **Fairphone (Gen. 6+)** with FP6.QREL.16.115.0
(Android 16, security patch level 2026-10-05), bootloader unlocked. The port was made for one owner's own use
([README.md](../README.md#why-this-port-exists)); no regular maintenance is planned, and fixes for problems that
stop people from building it may still come. Reports and pull requests from anyone are welcome.

## Behaviour
| Issue | Details | Work-around |
|---|---|---|
| ADB disappears after closing MTP on Linux | When the file manager closes the MTP device, libmtp on the computer resets the USB port (`FORCE_RESET_ON_CLOSE` for Android devices), and ADB is lost. This is computer-side behaviour | `adb reconnect`, then `adb kill-server` on the computer |
| Direct return from Fastbootd to Recovery | Leaving Fastbootd straight back to the recovery leaves initialisation incomplete: data partition, card | reboot to the recovery instead (`adb reboot recovery`, or via the bootloader) |
| USB controller error after the recovery process is killed | After `SIGKILL` of the recovery process, the USB device controller logs an error. Function recovers; not fixed on purpose | none needed |
| Fast-charge indication | Reads a Xiaomi-only node; the FP6 always shows normal charging | cosmetic |
| FAT "dirty" bit | Skyward neither checks nor clears it on the microSD card; Android sets it when it mounts the card | run `fsck` on a computer if needed |

## Switched off or not available on the FP6
Not to be confused with the untested functions in the next section: these do not work on the FP6 by design or
because nothing was made for it.

| Function | State | Why |
|---|---|---|
| Skyward's self-update from GitHub | **switched off when built**: the Cargo feature `self-update` is off by default; no page offers it | the owner's decision; the code is kept |
| Online check for system updates | **not available**: `devices/FP6.toml` has no `[update]`; Skyward knows only Xiaomi's update server | the owner did not need it; no client for Fairphone's server exists |
| Vibration | **not available**: no `[haptics]`; the FP6's Awinic driver is not the interface Skyward's haptics code drives | not implemented |
| logd and logcat in the recovery | **not available**: the FP6's stock recovery carries no `logd` and no rule to start it, and Skyward's `[logd]` only adds libraries; `[logd]` is not set | deferred by the owner; the recovery's own log is in `/skyward/run/` |

## Not tested on the phone
These are present in the code and reachable, but were not part of the acceptance tests:
- **Wi‑Fi**: configured in `devices/FP6.toml` (`[wlan]`), so its page is offered; never tried (deferred by the owner);
- **dual boot** (a second system beside the installed one): upstream's code, unchanged; its page is offered on the
  FP6's A/B partitions; deliberately not tried;
- **installing ZIP or OTA packages** from the recovery;
- **USB OTG drives** (no hardware was available);
- rebooting to the bootloader and powering off from Skyward's menu (rebooting to Android was tested);
- sleep without a cable;
- the persistent warning on the main screen, the eject path of the write accounting, syncfs errors, and the idle
  time-out of MTP on a real port (tested only on a computer).

## Scope
- **Models:** tested on a **Fairphone (Gen. 6+)** only. The **Fairphone (Gen. 6)** runs the same firmware family,
  but the port was never tried on one; that it works there is an assumption. Older Fairphones are not supported.
- **Firmware:** only FP6.QREL.16.115.0. The build refuses another stock recovery image. Running Skyward over a phone
  with other firmware, such as Fairphone's later Android 17 builds, may fail, for example in decryption. Do not
  downgrade a phone's firmware to make it fit.
- **Firmware download:** the build takes the stock recovery from Fairphone's download server. If Fairphone removes
  this build from its server, use a copy of the factory package you kept ([BUILDING.md](BUILDING.md) §3.2).
- **Building without network:** a local factory package spares the firmware download only. A build with no network
  at all also needs the tools installed and the Rust dependencies downloaded beforehand ([BUILDING.md](BUILDING.md)
  §3.3).
- **Other phones:** the other `devices/*.toml` files are upstream's (Xiaomi and Redmi). Shared code changed in this
  port was tested only on the FP6, so images for those phones may behave differently from upstream 0.5.1.
- **Locked bootloader:** not supported. The unsigned image was never tried with a locked bootloader. Images
  re-signed with the owner's own key were tried locked (YELLOW): there, as unlocked (ORANGE), the phone could create
  neither the certificate request for hardware key attestation nor the Widevine L1 provisioning request. Details and
  what was not tested: [SECURITY.md](SECURITY.md) §4.
- **The About page** names the family, "Fairphone (Gen. 6 / 6+)" and "Snapdragon 7s Gen 3 / Gen 4", as
  `devices/FP6.toml` says; the recovery does not tell the two editions apart. Its RAM figure is measured.
- **Translations:** texts for the port's new pages exist in all 15 languages. Their wording in languages other than
  English has not been reviewed by native speakers.
- **CI:** the GitHub workflow lints, tests and builds the FP6 image ([BUILDING.md](BUILDING.md) §8).
  [Build #1](https://github.com/geregtigheid/skyward-fp6/actions/runs/51752532626) passed both jobs on 2026-12-25, with
  the exact reference image SHA-256. It does not build the other `devices/*.toml`, publishes no images and
  keeps no firmware or image in GitHub's caches.
- **Test fixtures:** `crates/skyward-programs/tests/described/` holds text files taken from each phone's stock
  firmware (init scripts, service descriptions, build properties; programs as empty files): upstream's for the
  Xiaomi and Redmi phones and the port's for the FP6 (`described/FP6`). Many carry their vendors' copyright notices.
  They are test data only, not built into the image ([THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)).
- **Upstream updates:** this tree is upstream 0.5.1 plus the port. Later upstream commits, including the license
  change to AGPL-3.0-or-later, are not included.
