# Bluevia

Bluetooth headphone and earbud tooling in Rust: monitor battery levels, control
noise cancellation, and inspect BLE devices from the command line.

[![CI](https://github.com/leue21/bluevia/actions/workflows/ci.yml/badge.svg)](https://github.com/leue21/bluevia/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/leue21/bluevia)](https://github.com/leue21/bluevia/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

> **Early development:** Bluevia and BlueBud are experimental. Hardware validation
> currently covers OnePlus Nord Buds 4 and read-only OPPO Enco Air4 queries on macOS.
> Device support is narrow, features may be incomplete, and APIs and command
> output may change.

Bluevia provides a CLI, reusable Rust libraries, and Swift bindings.
[BlueBud](apps/macos/README.md) is the companion macOS menu-bar app for live
battery and noise-control status.

- **Headphone controls:** battery levels, charging status, active noise
  cancellation (ANC), transparency mode, and live device updates.
- **BLE tools:** scan advertisements, inspect GATT services, read and write
  characteristics, and stream notifications.
- **Scriptable output:** text, JSON, and NDJSON; in-memory mocks and offline
  capture replay for development without Bluetooth hardware.

Hardware support is experimental. OnePlus Nord Buds 4 have been tested on
macOS; Sony support is in development. See [supported devices](#supported-devices).

## Install

Homebrew on Apple Silicon macOS or x86_64/ARM64 Linux:

```sh
brew install leue21/tap/bluevia
```

Or install the latest CLI release to `~/.local/bin`, without sudo:

```sh
curl -fsSL https://raw.githubusercontent.com/leue21/bluevia/main/install.sh | sh
```

The installer verifies the archive against the release's `SHA256SUMS`. It needs
`curl`, `tar`, and `sha256sum` or `shasum`. Add `~/.local/bin` to `PATH` if needed.
To pin a version, download [install.sh](install.sh) and run `sh install.sh v0.1.0`.
[Release archives](https://github.com/leue21/bluevia/releases/latest) are also
available for manual installation.

Linux requires GNU libc, BlueZ, and `libdbus-1.so.3` (Debian/Ubuntu:
`sudo apt-get install bluez libdbus-1-3`). The installer does not install system
packages. macOS requires Bluetooth permission for the launching terminal or app.

Intel Macs can build from source with the pinned Rust toolchain:

```sh
cargo install --locked --git https://github.com/leue21/bluevia bluevia-cli
```

## Quick start

Try the demo without accessing Bluetooth hardware:

```sh
bluevia --mock scan
bluevia --mock inspect mock:battery --read-all
```

Find your earbuds, then use the exact device ID shown by `scan`:

```sh
bluevia scan --duration 5s
bluevia battery '<device-id>'
bluevia anc '<device-id>'
bluevia monitor '<device-id>'
```

On supported devices, change noise mode explicitly:

```sh
bluevia anc '<device-id>' on
bluevia anc '<device-id>' transparency
bluevia anc '<device-id>' off
```

For scripts or BLE inspection:

```sh
bluevia --format json battery '<device-id>'
bluevia inspect '<device-id>' --discovery-timeout 10s
bluevia read '<device-id>' --service 180f --characteristic 2a19
bluevia --format ndjson watch '<device-id>' --service 180f --characteristic 2a19
```

See the [CLI reference](docs/cli.md) for capture replay, exchange scripts, output
schemas, timeouts, and exit codes. Run `bluevia help <command>` for command options.

## Supported devices

| Device or protocol | Features | Status |
| --- | --- | --- |
| **OnePlus Nord Buds 4** | Left/right/case battery, charging, ANC/transparency/off, live battery and noise-mode updates | Tested on macOS over BLE, including setting all three noise modes and confirming their meaning against HeyMelody |
| **OPPO Enco Air4** | Left/right battery and current noise-mode queries | Tested on macOS over RFCOMM; mode changes not yet validated |
| OnePlus Nord Buds 4 gestures | Read gesture assignments | Implemented from a captured HeyMelody reply; querying with bluevia has not been validated on hardware |
| Other OnePlus / OPPO earbuds | OPO protocol driver | Compatibility unverified; sharing a brand does not establish protocol support |
| BLE Battery Service (`180f`) | Battery level | Generic driver; requires an exposed Battery Service |
| Sony WH-1000XM5 | Battery and noise-control protocol over Classic Bluetooth RFCOMM | Experimental; connection currently blocked by [issue #1](https://github.com/leue21/bluevia/issues/1) |

On Nord Buds 4, use the identity macOS holds connected, shown as connected in
scan results; a second advertised identity accepts a connection but does not
answer protocol queries. Case battery is unknown when neither bud is in the
case. Live monitoring retains the last known case level, marked as earlier.
Duplicate noise-mode pushes are deduplicated.

[Protocol notes](docs/protocols.md) document the observed frames and hardware
findings. Capture files are local and gitignored.

## BlueBud for macOS

BlueBud shows live battery levels and noise mode in the menu bar, with controls
for noise cancellation, transparency, and off. It uses the same drivers as the
CLI through UniFFI and SwiftUI.

Build from source with macOS 14+, the pinned Rust toolchain, and Xcode or the
Command Line Tools. See the [BlueBud build guide](apps/macos/README.md).
The app is not notarized or distributed through Homebrew; the formula installs
the CLI only.

## Platforms and limitations

| Platform | CLI releases | Verification |
| --- | --- | --- |
| macOS, Apple Silicon | Prebuilt archive, Homebrew, installer | CI and Nord Buds 4 hardware testing |
| Linux, x86_64 / ARM64 | Prebuilt archives, Homebrew, installer | CI; device behavior not yet validated on hardware |
| macOS, Intel | Source build; v0.1.0 also has a legacy archive | No current release target |
| Windows | No release yet | Planned CI and release support |

Classic Bluetooth transport is currently macOS-only. BLE discovery can depend
on the device advertising; device IDs are specific to the backend. Bluetooth
must already be enabled, and devices requiring pairing must already be paired.
The Rust APIs and JSON schema are experimental; crates are not published to
crates.io.

## Development and contributions

```sh
git clone https://github.com/leue21/bluevia.git
cd bluevia
make check
```

The Rust version is pinned in `rust-toolchain.toml`. Linux builds additionally
need `libdbus-1-dev` and `pkg-config`. CI runs formatting, Clippy, builds, and
tests on Ubuntu and macOS; it does not build BlueBud.

Device compatibility reports, protocol investigations, and fixes are welcome.
When [opening an issue](https://github.com/leue21/bluevia/issues/new), include
the device model, firmware version if known, OS, bluevia version or commit,
command, and observed behavior. Remove personal device names, Bluetooth
addresses, and device IDs from logs before sharing them. Use mock or replay
mode when developing behavior that does not need hardware.

- [Development, workspace crates, Swift bindings, and releases](docs/development.md)
- [Architecture and implementation status](docs/architecture.md)
- [CLI reference and offline replay](docs/cli.md)
- [Protocol notes](docs/protocols.md)
- [Research and existing-code review](docs/existing-code-review.md)

## License

[MIT](LICENSE). Release archives include `THIRD_PARTY_LICENSES.txt` for compiled
dependencies. Vendor protocol implementations were written independently from
observed behavior and documented facts; no GPL implementation code was copied.
