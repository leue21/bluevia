#!/bin/sh
# Builds the `bluevia` CLI for one target and packs it for a release:
#   scripts/package.sh <target> [out-dir]
# writes <out-dir>/bluevia-<version>-<target>.tar.gz (the binary, LICENSE, README.md and
# THIRD_PARTY_LICENSES.txt) and its .sha256 next to it. <out-dir> defaults to dist.
# THIRD_PARTY_LICENSES.txt needs cargo-about; without it a local run skips the file
# and CI (CI set) fails.
set -eu
cd "$(dirname "$0")/.."

TARGET=${1:?usage: scripts/package.sh <target> [out-dir]}
OUT=${2:-dist}
VERSION=$(cargo pkgid -p bluevia-cli | sed 's/.*[#@]//')
NAME="bluevia-$VERSION-$TARGET"
STAGE="$OUT/$NAME"

# Smaller binaries; too slow for everyday release builds.
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
cargo build --release --locked -p bluevia-cli --target "$TARGET"

rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "target/$TARGET/release/bluevia" "$STAGE/bluevia"
cp LICENSE README.md "$STAGE/"
# Keep the README's app screenshots available when reading an extracted archive.
mkdir -p "$STAGE/docs"
cp -R docs/screenshots "$STAGE/docs/"
cp CHANGELOG.md "$STAGE/"
if command -v cargo-about >/dev/null 2>&1; then
    cargo about generate --fail about.hbs -o "$STAGE/THIRD_PARTY_LICENSES.txt"
elif [ -n "${CI:-}" ]; then
    echo "cargo-about is required to package a release" >&2
    exit 1
else
    echo "warning: cargo-about not installed; THIRD_PARTY_LICENSES.txt left out" >&2
fi

tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
(cd "$OUT" && shasum -a 256 "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
rm -rf "$STAGE"
echo "$OUT/$NAME.tar.gz"
