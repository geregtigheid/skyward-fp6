# Installing Skyward on a Fairphone (Gen. 6 / Gen. 6+)

> [!CAUTION]
> **Tested on one phone only: a Fairphone (Gen. 6+)** with firmware **FP6.QREL.16.115.0**, Android **16**,
> security patch level **2026-10-05**, bootloader **unlocked**.
> - The Fairphone (Gen. 6) runs the same firmware, but this port was **never tried on one**.
> - Other firmware versions, **Android 17 included**, are **not** supported. Do not install this image on them.
> - An image that does not match the phone's firmware can lose your data or leave the phone unable to boot.
> - **Never lock the bootloader** while an image built from this project is on the phone. It is unsigned.
> - Do not downgrade the phone's firmware to make it fit: rollback protection can make that fail or leave the
>   phone unbootable. This project does not cover downgrades.
>
> At your own risk. Read [SECURITY.md](SECURITY.md) first.

The installation steps in [README.upstream.md](../README.upstream.md) are upstream's, for Xiaomi and Redmi phones.
They are kept for reference only and do not apply to the Fairphone; follow this page instead.

Every command on this page is typed by you, one step at a time. Nothing here, and nothing in this project,
flashes, signs or locks anything by itself.

## 1. What you need
- On the phone: your files copied off it. Restores, wipes and Mirror delete data by design.
- On a computer:
  - Android platform tools (`adb`, `fastboot`);
  - the image you built: `target/fp6/skyward-fp6.img` ([BUILDING.md](BUILDING.md));
  - the stock recovery of the same firmware, to go back: the build keeps it as `target/stock/FP6/recovery.img`.
- A charged battery and a direct USB cable.

## 2. Checks before flashing
Do all of them. If any answer differs from the expected one, **stop**.

### 2.1. In Android: phone and firmware
With USB debugging on:
```sh
adb shell getprop ro.product.device              # expected: FP6
adb shell getprop ro.build.display.id            # expected: FP6.QREL.16.115.0
adb shell getprop ro.build.version.release       # expected: 16
adb shell getprop ro.build.version.security_patch   # expected: 2026-10-05
```
- Both the Gen. 6 and the Gen. 6+ answer `FP6` and call themselves "Fairphone 6". Which one you have: the Gen. 6+
  has 12 GB of RAM, the Gen. 6 has 8 GB (Fairphone's specifications); `adb shell head -n 1 /proc/meminfo` shows
  what the kernel has. On the tested Gen. 6+ the recovery read `MemTotal: 11738556 kB`.
- On a Gen. 6 you would be the first to try this port. Expect problems, and have the stock recovery ready.

### 2.2. In the bootloader: lock state and active slot
```sh
adb reboot bootloader
fastboot getvar unlocked          # expected: unlocked: yes
fastboot getvar current-slot      # prints: current-slot: a   or   current-slot: b
```
- `unlocked: yes` is required. Unlocking wipes the phone; see Fairphone's instructions.
- Write down the slot. **Flash only the recovery partition of that slot** (§3).
- The other slot may hold a different firmware version, for example the one before the last update. Do not flash
  it, and do not switch slots.

### 2.3. On the computer: the image
```sh
sha256sum target/fp6/skyward-fp6.img
```
It must be the SHA-256 your build printed at its end. For unchanged sources of this repository it is the reference
SHA-256 in [BUILDING.md](BUILDING.md) §6. Do not flash a file whose checksum you cannot account for.

## 3. Flashing: run only the line for your slot
The phone is still in the bootloader from §2.2.

If `current-slot` was **a**:
```sh
fastboot flash recovery_a target/fp6/skyward-fp6.img
```

If `current-slot` was **b**:
```sh
fastboot flash recovery_b target/fp6/skyward-fp6.img
```

Then start Android and, from there, Skyward:
```sh
fastboot reboot
adb reboot recovery
```
- Do not flash `vbmeta`, and do not use `--disable-verity` or `--disable-verification`.
- All tests of this port ran in slot **b**. The command for slot **a** has the same form, but was not used.
- The menu appears after about 15 s. Until the touch screen is ready a start screen is shown; after 20 s the
  hardware keys work as a fall-back.

## 4. Going back to the stock recovery
Check the stock image first:
```sh
sha256sum target/stock/FP6/recovery.img
# expected: d6181447f050d2ca3f5f0c103d787d4cda3be42c2791237547bc20b782adcbb4
```
Before restoring the stock recovery, confirm that the target slot still contains firmware
FP6.QREL.16.115.0 and is the slot where Skyward was installed.
If the firmware or active slot has changed, or you are unsure, stop.
Do not flash an old recovery image onto a slot running newer firmware.

Then, in the bootloader (`adb reboot bootloader`), confirm that the bootloader
is unlocked, check the slot again and run only the matching line:
```sh
fastboot getvar current-slot
```

Slot **a**:
```sh
fastboot flash recovery_a target/stock/FP6/recovery.img
```

Slot **b**:
```sh
fastboot flash recovery_b target/stock/FP6/recovery.img
```

Then `fastboot reboot`.

## 5. Notes
- `fastboot boot` of the image does not work: the FP6's recovery image has no kernel of its own (header v4,
  `kernel_size = 0`), and the bootloader takes the kernel from `boot`.
- Root in Android (Magisk in `init_boot`) did not interfere with Skyward in the tests.
- After a reboot from Skyward to Android, Skyward leaves removable media synced and read-only. If you used MTP
  from a Linux computer and ADB disappeared, run `adb kill-server` on the computer ([KNOWN_ISSUES.md](KNOWN_ISSUES.md)).
- Leaving Fastbootd straight back to the recovery leaves it half set up; reboot to the recovery instead
  (`adb reboot recovery`).
- Do not lock the bootloader with this image ([SECURITY.md](SECURITY.md) §4).
