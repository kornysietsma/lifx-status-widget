#!/usr/bin/env bash
# Build LifxStatus.app into /Applications and the `lifx-status` CLI into
# ~/.local/bin.
#
# The bundle is assembled by hand: an .app is just a directory holding the
# binary, the icon and Info.plist, so a packaging tool buys nothing for an app
# that's only ever installed from source. It's ad-hoc signed, which seals the
# bundle but is not a distributable (Developer ID) signature.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")"

cargo build --release -p widget -p cli

app_name="LifxStatus.app"
assets="crates/widget/assets"
built_app="target/release/${app_name}"
dest="/Applications/${app_name}"
cli_dest="${HOME}/.local/bin/lifx-status"

# Prints e.g. `path+file:///.../crates/widget#0.1.0`.
pkgid="$(cargo pkgid -p widget)"
version="${pkgid##*[#@]}"

rm -rf "${built_app}"
mkdir -p "${built_app}/Contents/MacOS" "${built_app}/Contents/Resources"
cp target/release/widget "${built_app}/Contents/MacOS/widget"
cp "${assets}/icon.icns" "${built_app}/Contents/Resources/icon.icns"

plist="${built_app}/Contents/Info.plist"
cp "${assets}/Info.plist" "${plist}"
plutil -replace CFBundleShortVersionString -string "${version}" "${plist}"
plutil -replace CFBundleVersion -string "$(date -u +%Y%m%d.%H%M%S)" "${plist}"

codesign --force --sign - "${built_app}"

# Quit a running copy first, so the new one can be launched cleanly.
if pgrep -f "${dest}/Contents/MacOS/widget" >/dev/null; then
    echo "Quitting running ${app_name}"
    pkill -f "${dest}/Contents/MacOS/widget" || true
fi

if [ -d "${dest}" ]; then
    echo "Removing existing ${dest}"
    rm -rf "${dest}"
fi
echo "Installing ${built_app} -> ${dest}"
cp -R "${built_app}" "${dest}"

mkdir -p "$(dirname "${cli_dest}")"
echo "Installing lifx-status -> ${cli_dest}"
# Remove first rather than overwrite in place: on Apple Silicon the kernel
# caches a binary's code signature per inode, and a changed file at the same
# inode gets killed on launch.
rm -f "${cli_dest}"
cp target/release/lifx-status "${cli_dest}"

if [ ! -f "${HOME}/.config/lifx-status/config.toml" ]; then
    echo
    echo "No config yet: run \`lifx-status setup\` to choose your bulb."
fi
echo "Done. Launch LifxStatus from /Applications or Spotlight."
echo "If it shows the bulb as unreachable, allow LifxStatus under System Settings ->"
echo "Privacy & Security -> Local Network (macOS asks on first launch)."
