#!/bin/bash
# Makes "Awesome Capture.app" and a disk image with it, from the programs that
# "cargo build --release" made. Runs on macOS only.
set -euo pipefail
cd "$(dirname "$0")/../.."

out=target/macos
app="$out/disk/Awesome Capture.app"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)

rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out/icon.iconset"
cp target/release/awesome-capture target/release/awesome-capture-cli "$app/Contents/MacOS/"
sed "s/VERSION/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z $size $size packaging/macos/icon.png \
        --out "$out/icon.iconset/icon_${size}x${size}.png" > /dev/null
    sips -z $double $double packaging/macos/icon.png \
        --out "$out/icon.iconset/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$out/icon.iconset" -o "$app/Contents/Resources/icon.icns"

# Signed without an Apple account. macOS still warns about it the first time,
# but needs some signature to remember what the user allowed.
codesign --force --sign - "$app/Contents/MacOS/awesome-capture-cli"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"

ln -s /Applications "$out/disk/Applications"
hdiutil create -quiet -volname "Awesome Capture" -srcfolder "$out/disk" \
    -format UDZO "$out/Awesome Capture.dmg"
echo "$out/Awesome Capture.dmg"
