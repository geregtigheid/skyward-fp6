#!/usr/bin/env bash
# Skyward for Fairphone 6: build the recovery image from this source tree on top of the stock
# recovery of Fairphone's official factory package FP6.QREL.16.115.0 (Android 16).
#
#   bash scripts/build_fp6.sh
#       takes the stock recovery out of the factory package on Fairphone's server
#       (only that file is downloaded, about 17 MB of the 3.8 GB package);
#
#   bash scripts/build_fp6.sh /path/to/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip
#       takes it out of a copy of the package on this computer, with no download of firmware
#       (for example once Fairphone no longer serves this build). A build with no network at all
#       also needs the tools and the Rust dependencies there beforehand: docs/BUILDING.md 3.3.
#
# Result: target/fp6/skyward-fp6.img, and its SHA-256 printed at the end. Both ways give the
# same image: the stock recovery must be the one devices/FP6.toml names, by its SHA-256.
#
# The script only builds. It never talks to a phone, never flashes, signs or locks anything.
# It runs the commands of docs/BUILDING.md (the upstream build, with the configuration of the
# Fairphone (Gen. 6) family, tested on a Gen. 6+). It needs Rust as rust-toolchain.toml names it, the Android NDK r29 in
# ANDROID_NDK_HOME, cargo-ndk 4.1.2, sha256sum, and unzip for a local package.
#
# The stock recovery is kept in target/stock/FP6/recovery.img and used again by the next
# build without downloading it again, as long as its SHA-256 is still the right one.
#
# Rust records the source path of each dependency in the binaries (for panic messages), so the
# folders of the computer the build runs on would end up in the image. The script maps them to
# neutral names (--remap-path-prefix). Set SKYWARD_KEEP_PATHS=1 to build exactly as the manual
# commands in docs/BUILDING.md do, without that mapping.
set -euo pipefail

CONFIG=devices/FP6.toml
STOCK=target/stock/FP6/recovery.img
# The whole factory package as Fairphone publishes it, held against a local copy when one is
# given (devices/FP6.toml names the package and the SHA-256 of the recovery image in it).
FACTORY_SHA256=cb262dc7a9c27d68528fa43b77c2474b53a1a1740562c9e64e2991ab63c089b1

die() { echo "build_fp6.sh: $*" >&2; exit 1; }

[ $# -le 1 ] || die "usage: bash scripts/build_fp6.sh [/path/to/FP6.QREL.16.115.0.20261009120337_WS1R-factory.zip]"
ZIP="${1:-}"
if [ -n "$ZIP" ]; then
  [ -f "$ZIP" ] || die "no such file: $ZIP"
  ZIP="$(cd "$(dirname "$ZIP")" && pwd)/$(basename "$ZIP")"
fi
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

for tool in cargo rustc sha256sum; do
  command -v "$tool" >/dev/null || die "$tool not found (see docs/BUILDING.md)"
done
[ -z "$ZIP" ] || command -v unzip >/dev/null || die "unzip not found; it is needed to read a local package"
cargo ndk --version >/dev/null 2>&1 || die "cargo-ndk not found: cargo install cargo-ndk --version 4.1.2 --locked"
[ -f "${ANDROID_NDK_HOME:-}/source.properties" ] || die "set ANDROID_NDK_HOME to the Android NDK r29 folder"
grep -q '^Pkg.Revision = 29\.' "$ANDROID_NDK_HOME/source.properties" \
  || echo "warning: ANDROID_NDK_HOME is not NDK r29; this port was built with r29 (29.0.14206865)" >&2

echo "== Building the packer for this computer"
cargo build --locked --release -p skyward-pack
PACK=target/release/skyward-pack

# The stock build devices/FP6.toml names: its version, its factory package and the SHA-256 of
# the recovery image in that package.
info="$("$PACK" stock --config "$CONFIG")"
version="$(sed -n 's/^version=//p' <<<"$info")"
package="$(sed -n 's/^package=//p' <<<"$info")"
recovery="$(sed -n 's/^recovery=//p' <<<"$info")"
[ -n "$version" ] && [ -n "$package" ] && [ -n "$recovery" ] || die "$CONFIG names no stock build"
echo "stock build: $version"

mkdir -p "$(dirname "$STOCK")" target/fp6
if [ -n "$ZIP" ]; then
  echo "== Checking the local factory package (reads the whole file)"
  actual="$(sha256sum "$ZIP" | cut -d' ' -f1)"
  if [ "$actual" = "$FACTORY_SHA256" ]; then
    echo "factory package: SHA-256 matches the one Fairphone publishes for $version"
  else
    echo "warning: the package's SHA-256 is $actual, not the one of $version;" >&2
    echo "warning: the build goes on only if the recovery image inside it is the tested one" >&2
  fi
  echo "== Taking the stock recovery image out of the local package"
  entry="$(basename "$package" .zip)/images/recovery.img"
  rm -f "$STOCK" "$STOCK.part"
  unzip -p "$ZIP" "$entry" > "$STOCK.part" || die "$entry is not in $ZIP"
  echo "$recovery  $STOCK.part" | sha256sum -c --status - \
    || die "the stock recovery image in $ZIP is not the one of $version; refusing to build on it"
  mv "$STOCK.part" "$STOCK"
elif [ -f "$STOCK" ] && echo "$recovery  $STOCK" | sha256sum -c --status -; then
  echo "== Using the stock recovery image taken out before ($STOCK)"
else
  echo "== Taking the stock recovery image out of the factory package on Fairphone's server"
  rm -f "$STOCK"
  "$PACK" stock --config "$CONFIG" --out "$STOCK"
fi
echo "$recovery  $STOCK" | sha256sum -c - || die "$STOCK is not the stock recovery of $version"

# Flags for the phone's binaries, separated by the unit separator as CARGO_ENCODED_RUSTFLAGS
# wants them (so folders with spaces in their names work).
flags() { local IFS=$'\x1f'; echo "$*"; }
MAP=()
if [ "${SKYWARD_KEEP_PATHS:-0}" != 1 ]; then
  MAP=("--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" "--remap-path-prefix=$ROOT=/skyward")
fi

echo "== Building the recovery service for the phone"
CARGO_ENCODED_RUSTFLAGS="$(flags "${MAP[@]}")" \
  cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward

echo "== Building the second system's first program (static)"
CARGO_ENCODED_RUSTFLAGS="$(flags -C target-feature=+crt-static "${MAP[@]}")" \
  cargo ndk -t arm64-v8a --platform 30 build --locked --release -p skyward-system-init --target-dir target/system-init

echo "== Packing the image on top of the stock recovery"
"$PACK" recovery \
  --stock "$STOCK" \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config "$CONFIG" \
  --font resources/fonts/MiSansVF.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --out target/fp6/skyward-fp6.img

echo "== Done"
sha256sum target/fp6/skyward-fp6.img
echo "Nothing was flashed or signed. Read docs/INSTALLATION.md and docs/SECURITY.md before installing."
