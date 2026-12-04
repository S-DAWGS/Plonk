#!/bin/sh
# Install the packaged Plonk.app into Applications and keep it in the Dock.
#
#   sh scripts/package-macos.sh     # build Plonk.app first
#   sh scripts/install-macos.sh     # then install it
#
# - Stops if Plonk is open, so nothing unsaved is lost. Quit Plonk first.
# - Checks the new app's signature before touching the installed one.
# - Swaps the app in place: the Dock keeps pointing at the same path,
#   /Applications/Plonk.app, and (with its icon cache cleared) shows the new icon.
# - Adds Plonk to the Dock only if it isn't there yet.
#
# For testing: INSTALL_DIR picks another folder, SKIP_DOCK=1 leaves the Dock alone.
set -eu
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-target}
source_app="$target_dir/release/Plonk.app"
install_dir=${INSTALL_DIR:-/Applications}
installed="$install_dir/Plonk.app"

if [ ! -d "$source_app" ]; then
  echo "No packaged app at $source_app. Run scripts/package-macos.sh first." >&2
  exit 1
fi
if pgrep -f "$installed/Contents/MacOS/" >/dev/null 2>&1; then
  echo "Plonk is open. Save your work and quit Plonk, then run this again." >&2
  exit 2
fi
codesign --verify --strict "$source_app"

# Copy next to the old app first, then swap, so a failed copy never leaves
# Applications without a working Plonk.
fresh="$install_dir/.Plonk.app.new"
old="$install_dir/.Plonk.app.old"
rm -rf "$fresh" "$old"
ditto "$source_app" "$fresh"
codesign --verify --strict "$fresh"
if [ -d "$installed" ]; then
  mv "$installed" "$old"
fi
mv "$fresh" "$installed"
rm -rf "$old"
# A fresh date makes Finder and the Dock pick up a changed icon.
touch "$installed"
echo "Installed $installed"

if [ "${SKIP_DOCK:-0}" = 1 ]; then
  exit 0
fi
url="file://$installed/"
if ! defaults read com.apple.dock persistent-apps 2>/dev/null | grep -q "\"$url\""; then
  defaults write com.apple.dock persistent-apps -array-add "<dict><key>tile-data</key><dict><key>file-data</key><dict><key>_CFURLString</key><string>$url</string><key>_CFURLStringType</key><integer>15</integer></dict><key>file-label</key><string>Plonk</string></dict><key>tile-type</key><string>file-tile</string></dict>"
  echo "Added Plonk to the Dock"
fi
# The Dock keeps its own copy of app icons and would keep showing the old
# logo, so drop that copy (the Dock rebuilds it), then restart the Dock.
rm -f "$(getconf DARWIN_USER_CACHE_DIR)com.apple.dock.iconcache"
killall Dock 2>/dev/null || true
sleep 2
if defaults read com.apple.dock persistent-apps | grep -q "\"$url\""; then
  echo "The Dock opens $installed"
else
  echo "The Dock doesn't list Plonk. Drag $installed onto the Dock." >&2
  exit 3
fi
