#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-target}
app="$target_dir/release/Plonk.app"
"${CARGO:-$HOME/.cargo/bin/cargo}" build --release --locked --target-dir "$target_dir" -p cad-view
mkdir -p "$app/Contents/MacOS"
mkdir -p "$app/Contents/Resources/templates"
cp templates/*.cadscene "$app/Contents/Resources/templates/"
cp "$target_dir/release/cad-view" "$app/Contents/MacOS/cad-view"
# Package the reviewed Dock icon. See docs/macos-icon.md.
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
if ! iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"; then
  python3 scripts/make-icns.py "$iconset" "$app/Contents/Resources/AppIcon.icns"
fi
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
<key>CFBundleVersion</key><string>23</string>
<key>CFBundleShortVersionString</key><string>0.1.5.1</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleDocumentTypes</key><array><dict>
<key>CFBundleTypeName</key><string>Plonk Scene</string>
<key>CFBundleTypeRole</key><string>Editor</string>
<key>LSHandlerRank</key><string>Default</string>
<key>LSItemContentTypes</key><array><string>local.cascade.modeler.cadscene</string></array>
</dict></array>
<key>UTExportedTypeDeclarations</key><array><dict>
<key>UTTypeIdentifier</key><string>local.cascade.modeler.cadscene</string>
<key>UTTypeDescription</key><string>Plonk Scene</string>
<key>UTTypeConformsTo</key><array><string>public.data</string></array>
<key>UTTypeTagSpecification</key><dict>
<key>public.filename-extension</key><array><string>cadscene</string></array>
</dict>
</dict></array>
</dict></plist>
PLIST
codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "$app"
