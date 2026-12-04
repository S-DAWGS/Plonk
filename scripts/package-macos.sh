#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-target}
app="$target_dir/release/Plonk.app"
"${CARGO:-$HOME/.cargo/bin/cargo}" build --release --locked --target-dir "$target_dir" -p cad-view
mkdir -p "$app/Contents/MacOS"
cp "$target_dir/release/cad-view" "$app/Contents/MacOS/cad-view"
# Package the reviewed native render. See docs/macos-icon.md to regenerate.
icon=assets/plonk-app-icon.png
icon_dir=$(mktemp -d)
trap 'rm -rf "$icon_dir"' EXIT
iconset="$icon_dir/AppIcon.iconset"
mkdir -p "$iconset" "$app/Contents/Resources"
for size in 16 32 128 256 512; do
  sips -z $size $size "$icon" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  retina="$iconset/icon_${size}x${size}@2x.png"
  if [ "$double" -eq 1024 ]; then
    cp "$icon" "$retina"
  else
    sips -z "$double" "$double" "$icon" --out "$retina" >/dev/null
  fi
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.cascade.modeler</string>
<key>CFBundleExecutable</key><string>cad-view</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundleDisplayName</key><string>Plonk</string>
<key>CFBundleName</key><string>Plonk</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>9</string>
<key>CFBundleShortVersionString</key><string>0.8.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "$app"
