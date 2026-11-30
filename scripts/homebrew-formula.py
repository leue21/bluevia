#!/usr/bin/env python3
"""Generate the tap formula from a release's SHA256SUMS (no network access)."""
import pathlib
import re
import sys


def generate(version, manifest):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("expected version X.Y.Z")
    checksums = {}
    for line in manifest.splitlines():
        digest, filename = line.split()
        if not re.fullmatch(r"[0-9a-f]{64}", digest) or filename in checksums:
            raise ValueError("invalid or duplicate checksum")
        checksums[filename] = digest

    def artifact(target, indent):
        filename = f"bluevia-{version}-{target}.tar.gz"
        return (f'{indent}url "https://github.com/leue21/bluevia/releases/download/v{version}/{filename}"\n'
                f'{indent}sha256 "{checksums[filename]}"')

    return f'''class Bluevia < Formula
  desc "Bluetooth device tooling for headphones and earbuds"
  homepage "https://github.com/leue21/bluevia"
  version "{version}"
  license "MIT"

  on_macos do
    depends_on arch: :arm64
    on_arm do
{artifact("aarch64-apple-darwin", "      ")}
    end
  end

  on_linux do
    depends_on "dbus"
    on_intel do
{artifact("x86_64-unknown-linux-gnu", "      ")}
    end
    on_arm do
{artifact("aarch64-unknown-linux-gnu", "      ")}
    end
  end

  def install
    bin.install "bluevia"
    pkgshare.install "THIRD_PARTY_LICENSES.txt"
  end

  def caveats
    on_linux do
      "Requires BlueZ and the system libdbus-1.so.3 (Debian/Ubuntu: libdbus-1-3)."
    end
  end

  test do
    assert_match "mock", shell_output("#{{bin}}/bluevia --mock scan")
  end
end
'''


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: homebrew-formula.py X.Y.Z SHA256SUMS")
    print(generate(sys.argv[1], pathlib.Path(sys.argv[2]).read_text()), end="")
