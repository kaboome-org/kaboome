#!/bin/sh
# Kaboome's logo lives in brand/logo.svg and nowhere else. This script derives
# the native app icons (macOS, Windows, Linux, Android, iOS) via `tauri icon`;
# they have to be committed because the app builds need them as files.
# The desktop/Android UI imports brand/logo.svg itself (see App.svelte), and the
# website build (site-src/build.py) copies it as its favicon.
#
# Android crops launcher icons itself (adaptive icons), so it gets the parts
# separately: the tile (the element with id="tile") becomes the background
# color, everything else the foreground, scaled into the zone Android never cuts.
# Run after changing the logo:  sh brand/sync.sh
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
logo="$root/brand/logo.svg"

tile=$(sed -n 's/.*id="tile"[^>]*fill="\(#[0-9A-Fa-f]*\)".*/\1/p' "$logo" | head -1)
[ -n "$tile" ] || { echo "brand/logo.svg: no element with id=\"tile\" and fill=\"#…\"" >&2; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cp "$logo" "$tmp/logo.svg"
# Foreground: the motif without the tile, centred (its middle is about 35,37 of 64)
# and scaled to 64 % so it stays inside Android's safe zone (66 of 108 dp).
grep -v 'id="tile"' "$logo" \
  | sed -e '1s|$|<g transform="translate(32 32) scale(0.64) translate(-35 -37)">|' -e 's|</svg>|</g></svg>|' \
  > "$tmp/fg.svg"
printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="%s"/></svg>\n' "$tile" > "$tmp/bg.svg"
printf '{"default":"logo.svg","bg_color":"%s","android_fg":"fg.svg","android_bg":"bg.svg","android_fg_scale":100}\n' "$tile" > "$tmp/icon.json"

cd "$root/apps/desktop"
npm run tauri -- icon "$tmp/icon.json"
# Keep only what the builds use: the files listed in tauri.conf.json, icon.ico
# for Windows builds, and the Android launcher icons, which `tauri icon` writes
# straight into gen/android. iOS and Windows Store variants and the copy of the
# Android icons are not needed.
cd src-tauri/icons
rm -rf ios android StoreLogo.png Square*Logo.png 64x64.png
echo "App icons updated: apps/desktop/src-tauri/icons and gen/android."
