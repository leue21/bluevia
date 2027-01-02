#!/bin/sh
# Package BlueBud for Apple Silicon with an ad hoc signature by default.
# Usage: scripts/package-bluebud.sh [out-dir]
set -eu
cd "$(dirname "$0")/.."

if [ "$(uname -s)/$(uname -m)" != "Darwin/arm64" ]; then
    echo "BlueBud releases must be built on Apple Silicon macOS" >&2
    exit 1
fi
command -v cargo-about >/dev/null 2>&1 || {
    echo "cargo-about is required to package BlueBud" >&2
    exit 1
}

OUT=${1:-dist}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
VERSION=$(cargo pkgid -p bluevia-cli | sed 's/.*[#@]//')
APP_VERSION=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' apps/macos/Resources/Info.plist)
if [ "$VERSION" != "$APP_VERSION" ]; then
    echo "workspace version $VERSION does not match app version $APP_VERSION" >&2
    exit 1
fi

# Release archives never implicitly use a developer's personal signing certificate.
SIGN_IDENTITY=${SIGN_IDENTITY:--}
export SIGN_IDENTITY
# Rust diagnostics can retain source paths even in stripped binaries.
RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build --remap-path-prefix=$PWD=/bluevia"
export RUSTFLAGS
# Smaller binaries; too slow for everyday release builds.
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
BLUEBUD_APP_PATH=build/distribution/BlueBud.app apps/macos/build.sh
APP=apps/macos/build/distribution/BlueBud.app
if [ "$(lipo -archs "$APP/Contents/MacOS/BlueBud")" != "arm64" ]; then
    echo "BlueBud executable must contain the arm64 architecture only" >&2
    exit 1
fi
# Swift's release executable can retain object-file paths in debug symbols.
strip -S "$APP/Contents/MacOS/BlueBud"
cp LICENSE "$APP/Contents/Resources/LICENSE"
cargo about generate --fail about.hbs -o "$APP/Contents/Resources/THIRD_PARTY_LICENSES.txt"
# Adding resources changes the bundle signature; sign the final contents.
codesign --force --options runtime --sign "$SIGN_IDENTITY" "$APP"
codesign --verify --deep --strict "$APP"
codesign -dv "$APP" 2>&1 | grep -q 'flags=.*runtime' || {
    echo "BlueBud must be signed with the hardened runtime" >&2
    exit 1
}

NAME="BlueBud-$VERSION-aarch64-apple-darwin.zip"
rm -f "$OUT/$NAME"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$OUT/$NAME"
(cd "$OUT" && shasum -a 256 "$NAME" > "$NAME.sha256")
echo "$OUT/$NAME"
