#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-target}
app="$target_dir/release/casCADe.app"
"${CARGO:-$HOME/.cargo/bin/cargo}" build --release --locked --target-dir "$target_dir" -p cad-view
mkdir -p "$app/Contents/MacOS"
cp "$target_dir/release/cad-view" "$app/Contents/MacOS/cad-view"
cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.cascade.modeler</string>
<key>CFBundleExecutable</key><string>cad-view</string>
<key>CFBundleName</key><string>casCADe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
<key>CFBundleShortVersionString</key><string>0.3</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "$app"
