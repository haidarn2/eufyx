#!/bin/sh
# Builds eufyX.app for macOS (one universal binary: Apple silicon and Intel) and its release zip.
#
#   app/macos/bundle.sh [out dir]          (from windows/; out dir defaults to target/macos)
#   app/macos/bundle.sh --icon             (draws assets/eufyx.icns again from icon.swift)
#
# Output: <out>/eufyX.app and <out>/eufyx-<version>-macos.zip (the release asset the app's updater takes). The app is
# signed ad hoc (no Developer ID): a copy downloaded with a browser is opened the first time with right-click → Open.
set -eu
cd "$(dirname "$0")/../.."

if [ "${1:-}" = "--icon" ]; then
    tmp=$(mktemp -d)
    swift app/macos/icon.swift "$tmp/eufyx.iconset"
    iconutil -c icns "$tmp/eufyx.iconset" -o app/assets/eufyx.icns
    rm -rf "$tmp"
    exit 0
fi

out=${1:-target/macos}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
# (rust-toolchain.toml names Windows' MSVC toolchain; here it's the host's.)
export RUSTUP_TOOLCHAIN=stable
export MACOSX_DEPLOYMENT_TARGET=11.0
# Keep the builder's home folder out of the binary (library paths) and the AAC decoder's C asserts out of it; the
# debug map (object files' paths) is stripped below.
export RUSTFLAGS="--remap-path-prefix=$HOME=~"
export CFLAGS="-DNDEBUG -ffile-prefix-map=$HOME=~"
for t in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$t" >/dev/null
    cargo build --release -p eufyx --target "$t"
done

target=${CARGO_TARGET_DIR:-target}
app="$out/eufyX.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/eufyx" "$target/aarch64-apple-darwin/release/eufyx" "$target/x86_64-apple-darwin/release/eufyx"
strip -S "$app/Contents/MacOS/eufyx"
cp app/assets/eufyx.icns "$app/Contents/Resources/eufyx.icns"
sed "s/@VERSION@/$version/g" app/macos/Info.plist > "$app/Contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
zip="$out/eufyx-$version-macos.zip"
rm -f "$zip"
ditto -c -k --keepParent "$app" "$zip"
echo "$app"
echo "$zip"
