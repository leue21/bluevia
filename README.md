# Bluevia

Bluetooth headphone and earbud controls for the command line and the macOS menu
bar: battery levels, noise cancellation, transparency, and live updates.

[![CI](https://github.com/leue21/bluevia/actions/workflows/ci.yml/badge.svg)](https://github.com/leue21/bluevia/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/leue21/bluevia)](https://github.com/leue21/bluevia/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Bluevia provides a CLI, reusable Rust libraries, and Swift bindings.
[BlueBud](apps/macos/README.md) is the companion macOS menu-bar app for live
battery and noise-control status.

<table>
  <tr>
    <td valign="top"><img src="docs/screenshots/bluebud-sony-controls.png" width="320" alt="BlueBud showing Sony WH-1000XM5 noise controls, battery level, and model information"><br>Noise controls and live battery status</td>
    <td valign="top"><img src="docs/screenshots/bluebud-compact.png" width="320" alt="BlueBud's compact device view showing the Sony WH-1000XM5 and its battery level"><br>Compact device view</td>
  </tr>
</table>

Screenshots show BlueBud connected to a Sony WH-1000XM5 on macOS.
BlueBud is the macOS app; `bluevia` is the CLI. See their separate installation
commands below.

> **Early development:** Bluevia and BlueBud are experimental. Hardware validation
> currently covers OnePlus Nord Buds 4, OPPO Enco Air4, and Sony WH-1000XM5 on macOS.
> Device support is narrow, features may be incomplete, and APIs and command
> output may change. See [what changed in v0.2.0](CHANGELOG.md#020).

- **Headphone controls:** battery levels, charging status, active noise
  cancellation (ANC), transparency mode, and live device updates.
- **BLE tools:** scan advertisements, inspect GATT services, read and write
  characteristics, and stream notifications.
- **Scriptable output:** text, JSON, and NDJSON; in-memory mocks and offline
  capture replay for development without Bluetooth hardware.

See [supported devices](#supported-devices) for features and hardware validation.

## Install

BlueBud app on Apple Silicon macOS 14+ (requires a release with a BlueBud archive):

```sh
brew install --cask leue21/tap/bluebud
```

The app is ad hoc signed and not notarized. macOS may require first-launch
approval in System Settings → Privacy & Security; see [Apple's guidance](https://support.apple.com/en-us/102445).
Bluetooth permission may need to be granted again after updates.

CLI on Apple Silicon macOS or x86_64/ARM64 Linux:

```sh
brew install leue21/tap/bluevia
```

Or install the latest CLI release to `~/.local/bin`, without sudo:

```sh
curl -fsSL https://raw.githubusercontent.com/leue21/bluevia/main/install.sh | sh
```

The installer verifies the archive against the release's `SHA256SUMS`. It needs
`curl`, `tar`, and `sha256sum` or `shasum`. Add `~/.local/bin` to `PATH` if needed.
To pin a version, download [install.sh](install.sh) and run `sh install.sh v0.2.0`.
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
bluevia devices --duration 5s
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
| **OPPO Enco Air4** | Left/right battery and noise controls | Status queries tested over RFCOMM on macOS; corrected mode mapping compared with HeyMelody by the user |
| OnePlus Nord Buds 4 gestures | Read gesture assignments | Implemented from a captured HeyMelody reply; querying with bluevia has not been validated on hardware |
| Other OnePlus / OPPO earbuds | OPO protocol driver | Compatibility unverified; sharing a brand does not establish protocol support |
| BLE Battery Service (`180f`) | Battery level | Generic driver; requires an exposed Battery Service |
| **Sony WH-1000XM5** | Battery and current noise-control status over Classic Bluetooth RFCOMM | Status read successfully in BlueBud on macOS (firmware 2.5.1); controls confirmed by the user. Resolved connection investigation: [issue #1](https://github.com/leue21/bluevia/issues/1) |

On Nord Buds 4, use the identity macOS holds connected, shown as connected in
scan results; a second advertised identity accepts a connection but does not
answer protocol queries. Case battery is unknown when neither bud is in the
case. Live monitoring retains the last known case level, marked as earlier.
Duplicate noise-mode pushes are deduplicated.

Unknown OnePlus/OPPO models can return battery and raw noise status, but noise-mode
writes require a recognized device profile. Product-ID discovery for unknown
names is implemented and covered by simulated tests; hardware validation is pending.

[Protocol notes](docs/protocols.md) document the observed frames and hardware
findings. Capture files are local and gitignored.

**UGREEN EchoBuds Plus is under investigation, not supported yet.** Its RFCOMM
channel opens, but a candidate status query received no reply. No driver or
noise controls are enabled. See the [investigation status](docs/protocols.md#ugreen-echobuds-plus-investigation-only).

## BlueBud for macOS

BlueBud shows live battery levels and noise mode in the menu bar, with controls
for noise cancellation, transparency, and off. It uses the same drivers as the
CLI through UniFFI and SwiftUI.

Build from source with macOS 14+, the pinned Rust toolchain, and Xcode or the
Command Line Tools. See the [BlueBud build guide](apps/macos/README.md).
Homebrew uses the `bluebud` cask for the app and the `bluevia` formula for the CLI.
App releases are Apple Silicon only and are not notarized; Intel Macs can build
from source.

For Sony and other Classic Bluetooth devices, connect the headphones through
macOS Bluetooth or Sound first. BlueBud opens their control channel; it does not
establish the macOS audio connection. Hover over the open device name or Model
row to see its firmware version when reported by the driver.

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

BlueBud and `bluevia devices` share logical-device grouping in Rust. Known,
unambiguous profile aliases can share a row; identical names alone cannot.
BlueBud remembers successful endpoint associations locally. After upgrading from
name-based preferences, re-enable automatic opening once for each device.

## Development and contributions

```sh
git clone https://github.com/leue21/bluevia.git
cd bluevia
make check
```

The Rust version is pinned in `rust-toolchain.toml`. Linux builds additionally
need `libdbus-1-dev` and `pkg-config`. CI runs formatting, Clippy, builds, and
tests on Ubuntu and macOS, plus a BlueBud build and Swift tests on macOS.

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
