#!/bin/sh
# Regenerate the bundled icon from the full-resolution artwork with macOS tools.
set -eu
cd "$(dirname "$0")"
SET=build/AppIcon.iconset
mkdir -p "$SET"
for size in 16 32 128 256 512; do
    sips -Z "$size" Resources/AppIcon.png --out "$SET/icon_${size}x${size}.png" >/dev/null
    sips -Z "$((size * 2))" Resources/AppIcon.png --out "$SET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o Resources/AppIcon.icns
echo "wrote Resources/AppIcon.icns"
