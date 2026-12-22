#!/bin/bash
# Package only the GPUI binary. The Qt comparison build stays in dist/native.
set -euo pipefail
cd "$(dirname "$0")/.."
root="$PWD"
if [[ "$(uname -s)/$(uname -m)" != "Darwin/arm64" ]]; then
    echo "This script builds the Apple Silicon application on a Mac." >&2
    exit 1
fi
if ! command -v cargo >/dev/null && [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
out="$root/dist/gpui"
mkdir -p "$out"
stage="$(mktemp -d "$out/.package-XXXXXXXX")"
cleanup_gpui_package() { rm -rf "$stage"; }
trap cleanup_gpui_package EXIT
export MACOSX_DEPLOYMENT_TARGET=15.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/rust/target}"
cargo build --manifest-path rust/Cargo.toml --workspace --release --locked
app="$stage/XmlMergeTool.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$stage/AppIcon.iconset"
install -m 755 "$CARGO_TARGET_DIR/release/XmlMergeTool" "$app/Contents/MacOS/XmlMergeTool"
for size in 16 32 128 256 512; do
    sips -s format png -z "$size" "$size" resources/image/logo.ico \
        --out "$stage/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
    sips -s format png -z "$((2 * size))" "$((2 * size))" resources/image/logo.ico \
        --out "$stage/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$stage/AppIcon.iconset" -o "$app/Contents/Resources/AppIcon.icns"
version="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' rust/Cargo.toml)"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>XmlMergeTool</string>
  <key>CFBundleDisplayName</key><string>Robot XML Merge</string>
  <key>CFBundleExecutable</key><string>XmlMergeTool</string>
  <key>CFBundleIdentifier</key><string>org.robotframework.xmlmergetool.gpui</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleIconFile</key><string>AppIcon.icns</string>
  <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSPrincipalClass</key><string>NSApplication</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict --deep "$app"
archive=XmlMergeTool-macos-arm64.zip
ditto -c -k --keepParent "$app" "$stage/$archive"
if [[ -e "$out/XmlMergeTool.app" ]]; then
    if [[ "$(plutil -extract CFBundleIdentifier raw "$out/XmlMergeTool.app/Contents/Info.plist")" != "org.robotframework.xmlmergetool.gpui" ]]; then
        echo "Not replacing an unrelated application in $out" >&2
        exit 1
    fi
    mv "$out/XmlMergeTool.app" "$stage/previous.app"
fi
mv "$app" "$out/XmlMergeTool.app"
mv -f "$stage/$archive" "$out/$archive"
printf 'Built %s\n' "$out/XmlMergeTool.app" "$out/$archive"
