#!/bin/sh
# Usage: curl -fsSL https://raw.githubusercontent.com/leue21/bluevia/main/install.sh | sh
# Pin a release: sh install.sh v0.1.0
set -eu

fail() { printf 'bluevia: %s\n' "$*" >&2; exit 1; }
[ "$#" -le 1 ] || fail 'usage: install.sh [vX.Y.Z]'
version=${1:-latest}
if [ "$version" != latest ]; then
    printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail 'expected vX.Y.Z'
fi
case "$(uname -s)/$(uname -m)" in
    Darwin/arm64|Darwin/aarch64) target=aarch64-apple-darwin ;;
    Linux/x86_64|Linux/amd64) target=x86_64-unknown-linux-gnu ;;
    Linux/aarch64|Linux/arm64) target=aarch64-unknown-linux-gnu ;;
    *) fail 'supported platforms: Apple Silicon macOS and x86_64/ARM64 GNU/Linux' ;;
esac
for tool in curl tar awk mktemp install; do
    command -v "$tool" >/dev/null 2>&1 || fail "required command: $tool"
done
if command -v sha256sum >/dev/null 2>&1; then
    checksum() { sha256sum "$1"; }
elif command -v shasum >/dev/null 2>&1; then
    checksum() { shasum -a 256 "$1"; }
else
    fail 'sha256sum or shasum is required'
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
base=https://github.com/leue21/bluevia/releases
if [ "$version" = latest ]; then
    # Resolve once so both downloads use the same release even during publication.
    url=$(curl --proto '=https' --tlsv1.2 -fsSL -o /dev/null -w '%{url_effective}' "$base/latest")
    version=${url##*/}
    printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail 'cannot resolve latest release'
fi
name="bluevia-${version#v}-$target"
archive="$name.tar.gz"
fetch() { curl --proto '=https' --tlsv1.2 -fsSL "$base/download/$version/$1" -o "$work/$1"; }
fetch SHA256SUMS
expected=$(awk -v file="$archive" '$2 == file { count++; hash=$1 } END { if (count == 1 && length(hash) == 64 && hash !~ /[^0-9a-f]/) print hash; else exit 1 }' "$work/SHA256SUMS") || fail 'missing or invalid checksum'
fetch "$archive"
actual=$(checksum "$work/$archive")
actual=${actual%% *}
[ "$actual" = "$expected" ] || fail 'checksum mismatch; nothing installed'
# Extract only the binary from the verified archive.
tar -xzf "$work/$archive" -C "$work" "$name/bluevia"
mkdir -p "$HOME/.local/bin"
install -m 755 "$work/$name/bluevia" "$HOME/.local/bin/bluevia"
printf 'Installed bluevia %s to %s/.local/bin/bluevia\n' "$version" "$HOME"
case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) printf 'Add ~/.local/bin to your PATH.\n' ;;
esac
case "$target" in
    *linux*) printf 'Linux runtime requirements: BlueZ and libdbus-1.so.3 (Debian/Ubuntu: libdbus-1-3).\n' ;;
esac
