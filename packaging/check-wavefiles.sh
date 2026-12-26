#!/bin/bash
# Run from the project root after makepkg.
set -euo pipefail
root=${1:-pkg/wavefiles}/usr
desktop="$root/share/applications"
desktop-file-validate "$desktop/wavefiles.desktop" "$desktop/slintcommander.desktop"
grep -qx 'NoDisplay=true' "$desktop/slintcommander.desktop"
for field in 'Name=WaveFiles' 'Icon=wavefiles' 'Exec=wavefiles %f' 'StartupWMClass=wavefiles'; do
    grep -Fxq "$field" "$desktop/wavefiles.desktop"
done
test -x "$root/bin/wavefiles"
test "$root/bin/wavefiles" -ef "$root/bin/slintcommander"
for s in 16 24 32 48 64 128 256 512; do
    icon="$root/share/icons/hicolor/${s}x${s}/apps/wavefiles.png"
    test "$(magick identify -format '%wx%h' "$icon")" = "${s}x${s}"
done
cmp crates/ui/ui/app-icon.png "$root/share/icons/hicolor/256x256/apps/wavefiles.png"
cmp packaging/icons/wavefiles.svg "$root/share/icons/hicolor/scalable/apps/wavefiles.svg"
