#!/usr/bin/env python3
"""Generate the tap formula or cask from release checksums (no network access)."""
import argparse
import pathlib
import re


def release_checksums(version, manifest):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise ValueError("expected version X.Y.Z")
    checksums = {}
    for line in manifest.splitlines():
        digest, filename = line.split()
        if not re.fullmatch(r"[0-9a-f]{64}", digest) or filename in checksums:
            raise ValueError("invalid or duplicate checksum")
        checksums[filename] = digest
    return checksums


def generate(version, manifest):
    checksums = release_checksums(version, manifest)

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


def generate_cask(version, manifest):
    checksums = release_checksums(version, manifest)
    filename = f"BlueBud-{version}-aarch64-apple-darwin.zip"
    return f'''cask "bluebud" do
  version "{version}"
  sha256 "{checksums[filename]}"

  url "https://github.com/leue21/bluevia/releases/download/v#{{version}}/BlueBud-#{{version}}-aarch64-apple-darwin.zip"
  name "BlueBud"
  desc "Bluetooth headphone battery and noise controls in the menu bar"
  homepage "https://github.com/leue21/bluevia"

  depends_on arch: :arm64
  depends_on macos: :sonoma

  app "BlueBud.app"

  uninstall quit: "app.bluebud.menubar"

  zap trash: "~/Library/Preferences/app.bluebud.menubar.plist"

  caveats <<~EOS
    BlueBud is ad hoc signed and not notarized. macOS may require first-launch
    approval in System Settings > Privacy & Security. Bluetooth permission may
    need to be granted again after updates.
  EOS
end
'''


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", metavar="X.Y.Z")
    parser.add_argument("manifest", type=pathlib.Path, metavar="SHA256SUMS")
    parser.add_argument("--cask", action="store_true", help="generate the BlueBud cask")
    args = parser.parse_args()
    generator = generate_cask if args.cask else generate
    print(generator(args.version, args.manifest.read_text()), end="")
