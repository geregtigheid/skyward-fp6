# Security notes

Read this before installing. Skyward is a recovery: it runs as root, it can decrypt your data once you give it
your PIN, and it can write every partition. This port keeps upstream's trust model and adds nothing that would
make it safer to leave unattended.

What was tried, and where: one Fairphone (Gen. 6+) with firmware FP6.QREL.16.115.0; see §4 and §5.

## 1. ADB: root, without authorization
What the image does:
- The packer writes `ro.secure=0`, `ro.adb.secure=0` and `ro.debuggable=1` into the recovery's properties. This is
  upstream Skyward's design, kept unchanged.
- While Skyward is running, `adbd` runs as root and **accepts any computer over USB without the key prompt** that
  Android shows. No `adb_keys` file is built into the image, and none is needed.
- On the FP6, `adbd` runs beside MTP from the moment Skyward starts, before any PIN is entered.

**Whoever has the phone in Skyward and a USB cable has a root shell on it, without the PIN.** With an unlocked
bootloader anyone holding the phone can start the recovery from the bootloader menu. Such a person, or a computer
or USB port you do not control (a shared computer, a public charging point), can for example:
- run any command as root, and erase the phone;
- read and overwrite partitions, including `boot`, `init_boot`, `system`, `vendor` and the recovery itself;
- read what is not protected by file encryption: `persist`, the modem's EFS partitions (the radio's settings,
  which on Qualcomm phones hold identifiers such as the IMEI), logs and metadata.

What the encryption of the data partition still protects. The FP6 uses Android's file-based encryption:
- **Before the PIN is entered**, Skyward already opens the data partition as far as it opens without the PIN, as
  its code does and as the tests showed: it mounts the partition and lets in the keys of its device-encrypted
  (**DE**) storage, which Android keeps readable before anyone signs in (the system's and each user's DE folders).
  Over root ADB those folders are then readable. A user who set no screen lock is opened completely.
- The credential-encrypted (**CE**) storage of a user with a screen lock (their files and photos in internal
  storage, and most of their apps' data) stays encrypted until their PIN is entered.
- **After the PIN has been entered in Skyward**, that user's CE storage is readable and writable through ADB and MTP
  until the phone reboots.

Writing a partition is not the same as starting it:
- With an **unlocked** bootloader, the only configuration this port supports, the bootloader starts whatever is in
  the partitions (boot state ORANGE). Software changed from a root shell in Skyward runs the next time Android
  starts, and could wait for your PIN there.
- With a **locked** bootloader, partitions can still be written from a root shell: in an experiment with a locked
  bootloader Skyward rewrote its own partition. Whether a changed partition is then started is decided by the
  bootloader's verified boot (AVB), which refuses what does not verify against the keys it trusts. This project
  makes no claim beyond that; locking is not supported (§4).

What to do:
- do not leave the phone in Skyward unattended, and do not connect it to computers or USB ports you do not trust;
- reboot to Android as soon as you are done;
- if you no longer need Skyward, flash the stock recovery back ([INSTALLATION.md](INSTALLATION.md) §4).

Requiring ADB authorization (for example with the user's own key) is **not implemented** in this port. It would
be a functional change of the recovery. ADB over the network was neither set up nor tried.

## 2. SELinux is permissive in the recovery
- The FP6's stock recovery enforces SELinux, and its policy does not allow what Skyward needs: loading modules,
  running the phone's QTEE services, using device-mapper.
- The packer therefore marks all SELinux domains of the recovery's policy permissive (`[selinux] permissive = ["*"]`
  in `devices/FP6.toml`). The rest of the policy is the stock one, byte for byte.
- This matches the environment upstream Skyward was developed in.
- It means SELinux does not confine anything while Skyward runs. It does not affect Android itself.

## 3. Back up first
- Restores, wipes and Mirror delete data by design.
- Keep a full copy of your files on a computer before you use them.
- Keep a copy of the stock `recovery.img` of your firmware, so you can go back.
- TEE-bound data (`vendor/tzstorage`, `vendor/qtee`, biometric templates) is deliberately not backed up or restored.
  After a restore onto a reset phone, fingerprints and face unlock must be enrolled again.
- `persist` is backed up but never restored.

## 4. Bootloader, AVB and locking
### 4.1. What the image is
The image built from these sources carries an **unsigned** AVB footer with the stock rollback index. Nothing in
this repository signs images.

### 4.2. Which boot states were tried
| Bootloader | Images | Tried? | What happened |
|---|---|---|---|
| **unlocked** (boot state ORANGE) | this port's image in the recovery partition, the rest stock | **yes**: all the port's acceptance tests (revisions dev1 to dev8.4.1) | Android and Skyward boot and work |
| **locked with the owner's own key** (YELLOW) | the owner's key set with `fastboot flash avb_custom_key`; `vbmeta`, `init_boot` (with Magisk) and the recovery (revision dev8.4.1) **re-signed with that key** by the owner | yes, in separate experiments after acceptance (2026-12-05 to 12-07) | Android and Skyward boot; Skyward read and rewrote its own partition (the acceptance tests were not repeated); the losses of §4.3 |
| **locked with Fairphone's keys only** | this unsigned image | **no** | not tried. By the AVB rules the image fails verification, and a locked bootloader refuses to start what fails; the phone may then not start at all. **Never do this** |

The YELLOW experiments used images signed with a personal key, which this repository neither contains nor makes.
The unsigned image of these sources is meant for an unlocked bootloader only.

### 4.3. What was observed outside the GREEN state
Experiments on the same Fairphone (Gen. 6+) with firmware 16.115.0 (slot B), in December 2026. Each column is a
separate step; a later one can fail because an earlier one did.

| Boot state | RKP certificate request created (`cmd remote_provisioning csr default`) | RKP attestation keys and certificates obtained from Google's server | Hardware key attestation (certificate chain for a new key) | Widevine L1 provisioning request created | Widevine L3 provisioning request created | Play Integrity | Ordinary hardware-backed Keystore keys |
|---|---|---|---|---|---|---|---|
| YELLOW: locked, owner's key, re-signed images with Magisk and Skyward | no (`Failure in CSR v2 generation`) | no | no (no attestation keys) | no (CDM error 323) | yes | no verdict labels; Play Protect: not certified | work, and persist across reboots |
| ORANGE: unlocked, the same images | no | no | no | no (323) | yes | not checked | work |
| ORANGE: unlocked, **Fairphone's stock images** | no | no | no | no (323) | yes | not checked | work |
| GREEN: locked, Fairphone's stock images, after the experiments | **yes** (signatures checked on a computer) | **yes** | **yes** (chain to Google's attestation root, checked on a computer) | **yes** (Provisioning 4.0) | yes | not checked | work |

How to read it:
- The FP6 gets its attestation keys only through Remote Key Provisioning and has no StrongBox, so without the RKP
  request there is no hardware key attestation at all.
- The Widevine columns say only whether the phone could **create** a provisioning request on the phone itself. The
  requests were not sent. Whether a DRM certificate would then be issued, and whether L1 playback works, was checked
  in **no** state, GREEN included.
- Play Integrity and Play Protect were checked only in YELLOW.
- Ordinary keys (AES, EC, RSA, a key bound to the screen lock) were created and used in the TEE in every state.
  Nothing was tested with particular apps: whether an app such as a banking app works depends on what it checks,
  for example key attestation or Play Integrity, and is not known for this phone.

### 4.4. Why: what is established and what is not
Established on that phone:
- the failures follow the boot state: YELLOW and both ORANGE configurations failed in the same way, GREEN worked;
- they are not caused by this recovery, by Magisk or by the owner's key: Fairphone's own stock images in ORANGE
  failed in the same way;
- the 16.115.0 bootloader contains Qualcomm's public reference logic that sets two TrustZone software "tamper"
  flags on every boot whose state is not GREEN, YELLOW included (found in the bootloader binary; the reference
  code is Qualcomm's `KeymasterClient.c` on CodeLinaro).

**Not established**: what inside Qualcomm's closed TrustZone applications refuses the requests. That it is those
flags, or the boot state itself, is an assumption; the closed KeyMint application was not examined. What is
observed is the correlation with the boot state. Either way, that state is decided by the bootloader before any
recovery runs, so a recovery cannot change it.

### 4.5. Advice
- **Never lock the bootloader while an unsigned image from this project is on the phone.**
- Locking with images signed by your own key is outside this project. If you still consider it, study §4.3, the
  rollback-index rules and the way back first: unlocking again wipes the phone.
- `fastboot flashing get_unlock_ability` reporting `1` only says that the bootloader would accept
  `fastboot flashing unlock` at that moment. It does not make locking safe: it does not stop a locked bootloader
  from refusing an image, does not help with rollback indexes, and does not protect your data.

## 5. Firmware versions and models
- The port was built on and tested with **FP6.QREL.16.115.0** (Android 16, security patch level 2026-10-05) on a
  **Fairphone (Gen. 6+)** only.
- The **Fairphone (Gen. 6)** runs the same firmware; that it works there is an assumption, not tested.
- The stock recovery it packs on, and the vendor services it starts, come from that firmware. The phone's
  partitions should run the same firmware.
- Fairphone has since released newer firmware (Android 17). The port has not been tried with it: decryption
  depends on the vendor's KeyMint and QTEE services, and module names, fstab or services may change.
- The build refuses a stock recovery image other than 16.115.0's (`[stock]` in `devices/FP6.toml`).
- Do not downgrade the phone's firmware to match: rollback protection can make that fail or leave the phone
  unbootable, and this project does not cover it.

## 6. Self-update and network
- Skyward's self-update from GitHub releases is disabled in this build (the `self-update` feature is off): no page
  offers it and nothing contacts GitHub.
- The online check for system updates is not configured for the FP6 (it knows only Xiaomi's server).
- Wi‑Fi is configured and its page is offered, but it was never tested on the phone.
- The build uses the network: crates.io, and Fairphone's download server for the stock recovery
  ([BUILDING.md](BUILDING.md) §3).
