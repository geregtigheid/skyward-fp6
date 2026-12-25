# Building Skyward for Fairphone 6

The build is upstream Skyward's, with the device file of the Fairphone (Gen. 6) family, `devices/FP6.toml` (the
port was tested on a Gen. 6+). It runs on a computer and produces one file, the recovery image. Nothing in it talks
to a phone, flashes, signs or locks anything.

Everything the build needs comes from these sources and from public official servers: the Rust toolchain from
rust-lang.org, the Android NDK from Google, crates from crates.io, and the stock recovery of Fairphone's factory
package from Fairphone's download server. No firmware is part of this repository.

## 1. What you need
| Tool | Version used for this port | Where it comes from |
|---|---|---|
| Linux x86_64 | any recent distribution; checked on Ubuntu 22.04 | — |
| A C compiler, `git`, `curl`, `unzip`, `sha256sum` | any | your distribution (on Debian/Ubuntu: `build-essential git curl unzip`) |
| Rust | **1.100.0** (`rustc 1.100.0 (0ef1bc386 2026-11-09)`) with the `aarch64-linux-android` target and `clippy`, as `rust-toolchain.toml` names them | [rustup](https://rustup.rs) |
| Android NDK | **r29** (`Pkg.Revision = 29.0.14206865`); `android-ndk-r29-linux.zip` has SHA-1 `87e2bb7e9be5d6a1c6cdf5ec40dd4e0c6d07c30b` | https://developer.android.com/ndk/downloads |
| cargo-ndk | **4.1.2** | crates.io, `cargo install` |
| Network | the tools' servers, crates.io, and Fairphone's server for about 17 MB of the factory package. A local copy of the package spares only the firmware download (§3.2); a build with no network at all needs everything downloaded beforehand (§3.3) | — |
| Disk space | about 3.5 GB for Rust and the NDK, about 3 GB for the build; about 11 GB more to run the tests; 3.8 GB for a local copy of the factory package, if you use one | — |

The stock recovery is the one of Fairphone's factory package **FP6.QREL.16.115.0** (Android 16):

| | |
|---|---|
| Package | `FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip`, 3 761 791 780 bytes |
| Address | https://android-builds.fairphone.com/FP6/A16/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip, listed on Fairphone's page [How to manually install Android on your Fairphone](https://support.fairphone.com/hc/en-us/articles/18896094650513-How-to-manually-install-Android-on-your-Fairphone) |
| Package SHA-256 | `cb262dc7a9c27d68528fa43b77c2474b53a1a1740562c9e64e2991ab63c089b1` (as that page gives it) |
| File used | `images/recovery.img`, SHA-256 `d6181447f050d2ca3f5f0c103d787d4cda3be42c2791237547bc20b782adcbb4` |

The address and the recovery image's SHA-256 are in `devices/FP6.toml` (section `[stock]`). The build refuses any
other recovery image. Fairphone's newer firmware is not used: the port was tested on 16.115.0.

## 2. Installing the tools
The commands below are the ones the clean build check of this tree followed (§6). Run them as a normal user.

```sh
# Rust's installer; the toolchain itself comes from the tree in step 3
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
. "$HOME/.cargo/env"

# the sources
git clone <address of this repository> skyward-fp6
cd skyward-fp6

# Rust 1.100.0 with clippy and the Android target, as rust-toolchain.toml names them
rustup toolchain install

# cargo-ndk, from crates.io
cargo install cargo-ndk --version 4.1.2 --locked

# the Android NDK r29, from Google
curl -fL -o "$HOME/android-ndk-r29-linux.zip" https://dl.google.com/android/repository/android-ndk-r29-linux.zip
echo "87e2bb7e9be5d6a1c6cdf5ec40dd4e0c6d07c30b  $HOME/android-ndk-r29-linux.zip" | sha1sum -c -
unzip -q "$HOME/android-ndk-r29-linux.zip" -d "$HOME"
export ANDROID_NDK_HOME="$HOME/android-ndk-r29"
```
The commands that follow run in the `skyward-fp6` folder, where `rust-toolchain.toml` selects Rust 1.100.0.

## 3. Building with the script
### 3.1. Stock recovery from Fairphone's server
```sh
bash scripts/build_fp6.sh
```
The script:
1. checks the tools;
2. builds the packer, `skyward-pack`, for the computer;
3. takes `images/recovery.img` out of the factory package on Fairphone's server with `skyward-pack stock`: only the
   package's directory and that file are downloaded, about 17 MB of the 3.8 GB package;
4. checks the image's SHA-256 against `devices/FP6.toml`, and stops on any other;
5. builds the recovery for the phone and packs the image on top of the stock recovery (§4);
6. writes `target/fp6/skyward-fp6.img` and prints its SHA-256.

The stock recovery stays in `target/stock/FP6/recovery.img`. The next build uses it again without downloading it,
as long as its SHA-256 is still the right one.

### 3.2. Stock recovery from a local copy of the factory package
To build without downloading the firmware, for example once Fairphone no longer serves this build. This spares the
firmware download only: the tools and the Rust dependencies still come from the network unless they are already
there (§3.3). Download the package once, outside the `skyward-fp6` folder, from the address in §1, and check it:
```sh
mkdir -p "$HOME/Downloads"
curl -fL -o "$HOME/Downloads/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip" \
  https://android-builds.fairphone.com/FP6/A16/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip
echo "cb262dc7a9c27d68528fa43b77c2474b53a1a1740562c9e64e2991ab63c089b1  $HOME/Downloads/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip" | sha256sum -c -

bash scripts/build_fp6.sh "$HOME/Downloads/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip"
```
The script then takes `images/recovery.img` out of that file with `unzip` and downloads no firmware. It warns if
the package's own SHA-256 differs, and stops if the recovery image in it is not the tested one.

Both ways give the same image, bit for bit (§6).

### 3.3. A build with no network at all
Possible once everything it needs is on the computer: the tools of §2, the factory package of §3.2, and the Rust
dependencies, which cargo downloads into its own folder (`~/.cargo`). While the network is still there, in the
`skyward-fp6` folder:
```sh
cargo fetch --locked
```
Later, without network, cargo is told not to try it:
```sh
export CARGO_NET_OFFLINE=true
bash scripts/build_fp6.sh "$HOME/Downloads/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip"
```
The image is the same as with the network (§6).

## 4. Step by step (the upstream way)
The same build as separate commands, from the root of the tree:
```sh
# the packer, for the computer
cargo build --locked --release -p skyward-pack

# the stock recovery partition: from Fairphone's server, as upstream takes Xiaomi's ...
target/release/skyward-pack stock --config devices/FP6.toml --out target/stock/FP6/recovery.img
# ... or from a local copy of the factory package
mkdir -p target/stock/FP6
unzip -p /path/to/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip \
  FP6.QREL.16.115.0.20261009120337_WS1R-factory/images/recovery.img > target/stock/FP6/recovery.img
echo "d6181447f050d2ca3f5f0c103d787d4cda3be42c2791237547bc20b782adcbb4  target/stock/FP6/recovery.img" | sha256sum -c -

# the recovery service, for the phone
cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward
# the second system's first program, static
RUSTFLAGS="-C target-feature=+crt-static" cargo ndk -t arm64-v8a --platform 30 build --locked --release \
  -p skyward-system-init --target-dir target/system-init

# the image, on top of the stock recovery
target/release/skyward-pack recovery \
  --stock target/stock/FP6/recovery.img \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/FP6.toml \
  --font resources/fonts/MiSansVF.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --out target/fp6/skyward-fp6.img
sha256sum target/fp6/skyward-fp6.img
```
`skyward-pack stock` reads upstream's Xiaomi update packages and, in this port, factory packages such as
Fairphone's, which keep each partition's image as a file in a zip ([CHANGES_FROM_UPSTREAM.md](CHANGES_FROM_UPSTREAM.md) §2).

## 5. Paths in the binaries
Rust writes the source path of each crates.io dependency into the binaries, for panic messages. With the commands
of §4, an image therefore contains the path of your cargo folder, e.g. `/home/<user>/.cargo/registry/…`, and
differs from other people's builds in those strings. The script avoids this: it maps your cargo folder to `/cargo`
and the tree to `/skyward` with `--remap-path-prefix`, which changes only those strings, not the code. To get the
script's image with the commands of §4, give both builds for the phone these flags as well, e.g.
`RUSTFLAGS="--remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$PWD=/skyward"` (and
`-C target-feature=+crt-static` before them for `skyward-system-init`).

## 6. Reference image and how it was checked
These sources, built by the script with the tools of §1, give:

| | |
|---|---|
| Image | `target/fp6/skyward-fp6.img`, 104 857 600 bytes |
| SHA-256 | `6fc2fd05df3df154bf6f17fcc582d5ec64b591a96c31acde16404f7607d93d63` |

This holds when the build inputs are unchanged. Changes to the image contents, even to a comment in
`devices/FP6.toml` (which is copied into the image), give another SHA-256; documentation-only edits do not
change the image.

Before publication this was checked from scratch on 2026-12-24 (Ubuntu 22.04, x86_64), each time in a new, empty home
folder of a sandbox that saw the system's own programs and none of the computer's other files: the repository was
cloned, the tools were installed with the commands of §2 from their official servers, and the image was built
- with `bash scripts/build_fp6.sh`, the stock recovery taken from Fairphone's server (§3.1), then again from the
  stock recovery kept in `target/` (and again after that copy was damaged on purpose);
- with the factory package downloaded from Fairphone and given to the script (§3.2), the build itself run with the
  network cut off (§3.3);
- with the commands of the GitHub workflow in a fresh clone (§8).

Each gave the image above, bit for bit; a different SHA-256 would have failed the check.

How it relates to the image tested on the phone (revision `dev8.4.1`, SHA-256
`62511630714073b0ada4c4b3f96609b3e48fd1971748d8b69d89a4f8e9342b64`):
- The code is that revision's. Built with the same dependency paths, the tree before publication gave that image bit
  for bit (2026-12-22).
- The reference image differs from it only in the ramdisk, in two places:
  - the device file `skyward/device.toml`: the `[stock]` section, which says where the stock recovery comes from,
    and the model and chipset names of the About page, which now name the Gen. 6 family (with their comments);
  - the dependency paths in the two binaries (§5).
- Everything else in the image is the same, file for file, with the same header and the same AVB footer fields
  (rollback index 1, as the stock recovery's); the comparison is in the publication report.

## 7. Tests on the computer
```sh
cargo test --locked --workspace
cargo test --locked -p skyward-ui --features self-update
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo ndk -t arm64-v8a --platform 30 clippy --locked --workspace --all-targets -- -D warnings
(cd third_party/tar && cargo test --locked --lib)
```
- Tests whose names start with `on_the_phone` need a phone in Skyward; see the upstream README. They are not needed
  to build.
- A few bind-mount tests are ignored by default; they can be run in a user namespace:
  `unshare -rm -- <test binary> --ignored bound`.
- No test downloads anything: the reader of factory packages is tested against a server on the computer itself.

## 8. Continuous integration
`.github/workflows/build.yml` runs on every push and pull request, and by hand:
- **Lint and test:** the commands of §7, except the bind-mount tests. Its Actions cache keeps cargo's registry and
  `target/`, which here holds only what cargo builds.
- **Recovery for the Fairphone (Gen. 6 / Gen. 6+):** builds the packer, reads `[stock]` from `devices/FP6.toml`,
  runs `bash scripts/build_fp6.sh` (which takes the stock recovery from Fairphone's server on every run), checks the
  image's size and header, and shows its SHA-256 on the run's summary page, compared with the reference image of §6.
  At its end it removes the stock recovery and the image, whether the job passed or not.

What stays on GitHub: nothing of the firmware and no image.
- The image is not uploaded as an artifact, and no release is published.
- The job that builds the image caches only cargo's registry and installed tools, not `target/`
  (`cache-targets: "false"` for `Swatinem/rust-cache`, through the setup action's input); the stock recovery is not
  cached at all. The NDK action keeps no cache of its own.
- The run's log and summary show only the image's SHA-256.

A SHA-256 other than the reference one is a warning on ordinary runs, since any change to the sources changes the
image. For unchanged sources it means the build was not reproduced. Run by hand with **require_reference** ticked,
the workflow fails on it instead.

The workflow was also run successfully on GitHub on 2026-12-25:
[Build #1](https://github.com/geregtigheid/skyward-fp6/actions/runs/51752532626) at commit `780d483`, with
`require_reference` enabled. Both jobs passed (8 min 14 s in total); the image matched the reference SHA-256
in §6. No image was published.
