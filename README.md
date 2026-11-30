# Bluevia

A Rust foundation for Bluetooth device tooling, independent of headphone brands
and application UIs. This first increment implements BLE central/GATT access.
It is not a Bluetooth stack or a headphone driver.

## Install

Homebrew (Apple Silicon macOS, x86_64/ARM64 Linux):

```sh
brew install leue21/tap/bluevia
```

Or install the latest release to `~/.local/bin` without sudo:

```sh
curl -fsSL https://raw.githubusercontent.com/leue21/bluevia/main/install.sh | sh
```

The installer verifies the archive against the release's `SHA256SUMS`. Requires
`curl`, `tar`, and `sha256sum` or `shasum`; add `~/.local/bin` to `PATH` if needed.
To pin a version, download `install.sh` and run `sh install.sh v0.1.0`.
Linux requires GNU libc, BlueZ and `libdbus-1.so.3` (Debian/Ubuntu:
`sudo apt-get install bluez libdbus-1-3`). The installer does not install system
packages. Intel Macs can build from source.

## Run

Rust 1.100.1 is pinned in `rust-toolchain.toml`. Cargo through rustup selects it;
the older Rust 1.73 installation cannot build this workspace.

```sh
make check
cargo run -p bluevia-cli -- --mock scan
cargo run -p bluevia-cli -- --mock inspect mock:battery --read-all
cargo run -p bluevia-cli -- --mock watch mock:battery --service 180f --characteristic 2a19
cargo run -p bluevia-cli -- help inspect

# Real Bluetooth: scan first, then use an exact device ID from its output.
mkdir -p captures
cargo run -p bluevia-cli -- scan --duration 5s --name UGREEN
cargo run -p bluevia-cli -- inspect '<device-id>' --discovery-timeout 10s

# One characteristic; UUIDs accept 16/32-bit shorthand.
cargo run -p bluevia-cli -- read '<device-id>' --service 180f --characteristic 2a19

# Stream notifications until Ctrl-C (or --duration), one JSON event per line.
cargo run -p bluevia-cli -- --format ndjson watch '<device-id>' \
    --service 180f --characteristic 2a19 > captures/battery.ndjson

# Write once, never retried. --mode is required and must match the characteristic.
cargo run -p bluevia-cli -- write '<device-id>' --service <uuid> --characteristic <uuid> \
    --hex '01 02 ff' --mode with-response

# Battery levels: OPO protocol (some OnePlus/OPPO earbuds) or Battery Service 180f.
cargo run -p bluevia-cli -- battery '<device-id>'

# Noise control (OPO protocol): show, or set and confirm by reading back.
cargo run -p bluevia-cli -- anc '<device-id>'
cargo run -p bluevia-cli -- anc '<device-id>' transparency

# Keep a device connected and show battery and noise mode as they change,
# including changes the device reports on its own (Ctrl-C to stop).
cargo run -p bluevia-cli -- monitor '<device-id>'

# Classic Bluetooth devices paired with this Mac (asks the OS only).
cargo run -p bluevia-cli -- paired

# Sony headphones over RFCOMM (macOS): a paired device's address as the ID.
# Not yet tried on Sony hardware.
cargo run -p bluevia-cli -- battery 00-00-5e-00-53-01
cargo run -p bluevia-cli -- anc 00-00-5e-00-53-01

# Tap-gesture assignments per bud and context (read only).
cargo run -p bluevia-cli -- gestures '<device-id>'

# Several steps on ONE connection (handshakes need this): preview, then run.
cargo run -p bluevia-cli -- exchange '<device-id>' --script captures/hello.txt --dry-run
cargo run -p bluevia-cli -- --format ndjson exchange '<device-id>' --script captures/hello.txt

# Read every readable characteristic and save a JSON report locally.
cargo run -p bluevia-cli -- --format json inspect '<device-id>' --read-all > captures/device.json
```

Output is readable text by default; `--format json` prints JSON with
`schema_version: 3` and an explicit `mock` or `bluest` backend. Byte values are
arrays of integers in JSON and hex in text. Scan reports deduplicate by device
ID and retain the last advertisement in the time window. `--service` accepts a
full UUID or 16/32-bit shorthand such as `180f`, can repeat, and matches any
listed advertised service. `--name` filters by a case-insensitive substring and
never selects a device; commands that connect take an exact device ID.

```sh
cargo run -p bluevia-cli -- scan --service 180f
```

Durations need a unit (`500ms`, `5s`, `1m`, max `5m`). `scan --duration` is the
scan window (default 5s). `inspect --discovery-timeout` bounds the wait for the
device to advertise (default 5s); scanning stops as soon as the ID matches.
`--timeout` (default 10s) applies separately to each Bluetooth operation:
opening the adapter, connecting, service discovery, each read and disconnect.

`read` and `watch` address a characteristic by `--service` and
`--characteristic`. UUIDs are types, not instances: when the pair matches more
than one characteristic on the device the command fails with code `ambiguous`
rather than picking one. `watch` accepts `--format text|ndjson` (the other
commands `text|json`); values go to stdout and status messages to stderr. Its
NDJSON stream is a `start` event (device, UUIDs, properties), one
`notification` event per value (`timestamp` in RFC 3339 UTC, `elapsed_ms` since
subscribing, `value`), and an `end` event whose `reason` is `interrupted`,
`duration`, `stream_ended` or `failed`. Ctrl-C, an elapsed `--duration` (up to
24h) and a stream the device ends cleanly exit 0; the subscription is dropped
and the device disconnected before exiting in every case.

`write` takes `--hex` (1 to 512 bytes, as `01 02 ff`, `0102ff`, `01:02:ff` or
`0x0102ff`) and a required `--mode with-response|without-response`; it fails
with `unsupported` when the characteristic lacks that mode. The write is sent
once. Success means GATT-level acceptance (`acknowledged: true` in JSON) or
hand-off to the Bluetooth stack (`acknowledged: false`), not that the device
acted on it; read back or watch to verify. A timed-out write has an unknown
outcome. Mock mode adds a writable scratch characteristic
(`b1e0a000-0000-4000-8000-000000000001` / `...0002`) next to the battery.

`exchange` runs a script over a single connection: `subscribe SERVICE
CHARACTERISTIC` lines first, then `write MODE SERVICE CHARACTERISTIC HEX...` and
`wait DURATION` steps; `#` starts a comment. Every target is resolved and
checked before anything is subscribed or written, so an invalid script sends
nothing; `--dry-run` prints the exact bytes without connecting. Writes are sent
once; the exchange stops at the first failed write, stream error or Ctrl-C and
disconnects. Notifications from all subscriptions are recorded throughout,
including during waits; end with a `wait` to collect late replies. Output is
text (`>` writes, `<` notifications) or NDJSON (`start`, `write`,
`notification`, `end` events with `"kind": "exchange"`). Exchange captures are
not replayable yet, and `exchange` is refused under `--replay`.

Exit status: 0 success, 1 operation failed, 2 usage error, 3 partial result
(data was printed but a read, discovery or disconnect failed).
With `--format json`, failures also print `{"schema_version", "backend",
"error": {"code", "message"}}` on stdout; usage errors use code `usage`. A
readable message always goes to stderr.

Mock mode uses a synthetic battery sensor with a scratch characteristic. It is not a simulated UGREEN device.
To build the CLI without OS Bluetooth dependencies:

```sh
cargo run -p bluevia-cli --no-default-features -- --mock scan
```

## Supported devices

| Device | Feature | Transport | Evidence |
| --- | --- | --- | --- |
| OnePlus Nord Buds 4 | `battery` (left, right, case, charging) | BLE, OPO service `0000079a-…`, no pairing | Hardware: capability and battery queries answered, buds out of and inside the open case; captures in the gitignored `captures/` |
| OnePlus Nord Buds 4 | `gestures` (read only) | same | Query and 24-entry reply captured from HeyMelody on iOS, matched against its gesture screen; not yet sent by bluevia |
| OnePlus Nord Buds 4 | `anc` (on, transparency, off) | same, no token | Frames captured from HeyMelody on iOS; bluevia set all three modes over BLE and read each back; their meaning checked against HeyMelody's display (2026-11-30) |
| OnePlus Nord Buds 4 | `monitor`: live battery and noise mode, including the buds' own noise pushes (`0x0204`) | the identity macOS holds connected (shown as held in `scan`); another advertised identity connects but never answers | Hardware: battery and noise read in 0.6 s, each press-and-hold reported within milliseconds (sent twice by the buds, shown once) |
| Sony WH-1000XM5 (and other Sony models) | `battery`, `anc` (noise cancelling, ambient sound, off) | RFCOMM on macOS, Sony service `956c7b26-…` (else `96cc203e-…`), paired device | None yet: built from PairFree's documented facts and tested against constructed frames only |

The OPO protocol is HeyMelody's: frames start with `aa`, a varint length and a
fragment kind, and carry 16-bit commands (`0x0100` capabilities, `0x0106`
battery, `0x0108` gestures, `0x010C` noise mode, `0x0404` set noise mode) whose
replies set bit 15. The opening request is the capability query, whose reply is
a status byte and a capability bitmap. `bluevia-opo` reassembles split and
fragmented replies. These facts agree with PairFree's documentation
(GPL-3.0, see [existing-code review](docs/existing-code-review.md)); bluevia
implements them independently and includes none of its code or data. Only the
frames listed above have been sent to real hardware. Observed on Nord Buds 4, from replies with both buds out of the case,
both inside the open case, and only the left bud inside:

- Component 1 is the left bud, 2 the right bud, 3 the case. With only the left
  bud in the case, only component 1 reported charging. The case reports a real
  level only while the buds are in it; its `0 %` while they are out means
  unknown, not empty. bluevia shows it as unknown (`"known": false` in JSON,
  the raw `0` kept in `percent`); `monitor` and the macOS app show the last
  known case level instead, marked "earlier", once a bud has been in the case
  while they ran.
- A level byte's top bit means charging, per bud: `0xe4` (charging, 100 %) while
  that bud is in the case, `0x64` (100 %) while it is out.

Noise control: the mode is a bitmap of the mode's index. It is set with `02`
noise cancelling, `04` transparency, `01` off, and reported with `10` noise
cancelling (presumably the bit of the sub-mode the buds choose; `02` is also
read as noise cancelling), `04` transparency, `01` off. Until 2026-11-30
bluevia had noise cancelling and transparency swapped with off: each mode was
set and read back consistently, but only the comparison with HeyMelody showed
what the buds actually did. The values agree with PairFree's facts from
HeyMelody's code. Gestures: each entry is `side context gesture action`. Side `01`/`02` is
left/right; context `01` is "not in a call" and `06` "in a call". Gestures
`01`-`03` are single/double/triple tap; `04` (press and hold) and `06` (touch
and hold longer) are deduced from HeyMelody's screen order and call settings;
`05` does not appear in HeyMelody. Actions: `00` none, `05` previous song, `06`
next song, `08` noise cancelling / transparency, `1d` answer/end call, `1c`
reject/end call. Changing gestures is not implemented: the set frame has not
been captured.

HeyMelody also sends a REGISTER frame with a per-device
token, but noise control worked without it. Unparsable
replies are reported with their raw bytes.

## Offline replay

`--replay FILE` (repeatable, instead of `--mock` or Bluetooth) serves devices
recorded in earlier bluevia output, so `scan`, `inspect`, `read` and `watch` can
be developed against captures without hardware. Nothing is sent anywhere, so
`write` is refused. Accepted files, all `schema_version: 3`:

| File | Provides |
| --- | --- |
| `inspect --format json` | Device, full GATT inventory, values read with `--read-all` |
| `read --format json` | One characteristic value |
| `watch --format ndjson` | Notifications at their recorded offsets from subscribing |

Files are merged per device ID in any order; a read result or capture for a
characteristic the inventory lacks adds it. Reads of a characteristic with no
recorded value fail with `not_found`. After the last notification, a replayed
stream ends if the capture ended with `stream_ended`, fails with the recorded
error if it ended with `failed`, and otherwise (Ctrl-C, `--duration`, a cut-off
file) stays open until Ctrl-C or `--duration`, like the device did.

```sh
cargo run -p bluevia-cli -- --replay captures/device.json \
    --replay captures/battery.ndjson watch '<device-id>' --service 180f --characteristic 2a19
```

## Components

| Crate | Responsibility |
| --- | --- |
| `bluevia-core` | Runtime-independent traits, advertisements, identities, GATT handles, errors |
| `bluevia-bluest` | Native BLE adapter using published Bluest 0.6.9 |
| `bluevia-mock` | Configurable in-memory devices, values and scripted notification streams |
| `bluevia-device` | Brand-neutral feature model (battery, noise, gestures), GATT drivers (OPO, Battery Service) and Classic drivers (Sony) with SDP service selection, one session runner for all protocols, live device handles with state and change subscriptions; runtime-independent |
| `bluevia-iobluetooth` | Classic Bluetooth on macOS through IOBluetooth: paired devices, SDP lookup, RFCOMM channels as byte links; the only crate allowed `unsafe` |
| `bluevia-opo` | OPO frame encoding/decoding and battery parsing for some OnePlus/OPPO earbuds; no I/O |
| `bluevia-sony` | Sony headphone protocol over RFCOMM: frames, acknowledgements and resends, connect sequence, battery and noise control as a sans-IO session; not yet tried on hardware |
| `bluevia-ffi` | UniFFI bindings for Swift: device list, live device handles, state subscriptions; owns the Tokio runtime; `Bluevia.mock()` for UI work without hardware |
| `bluevia-cli` | Bounded scanning, service discovery, opt-in reads, text and JSON output |

Library APIs include read, write-with-response, write-without-response, and
notification subscriptions. The CLI exposes scan, inspect, read, watch,
write, exchange and battery.
Characteristic handles borrow their connection; repeated UUIDs are not collapsed.
Discovery and inspection failures still trigger an explicit disconnect attempt.

Discovery returns connectable device handles rather than populating a device-ID
registry. Handles from the same adapter share exclusive session ownership;
duplicate connections and subscriptions return `Busy`, including after rediscovery.

Inspection preserves its inventory and successful reads when another read fails.
Each characteristic includes `read_status` and optional `value`/`error` fields.
Reports include `complete`, `inspection_error`, and `cleanup_error`; every error
in JSON is an object with a stable `code` and a readable `message`. Schema
version 3 introduced these error objects and the top-level `error` for failures;
consumers should check the version.

## Status and limits

- Built and tested on Apple Silicon macOS, using mocks for behavioral tests.
- Actual device communication and macOS permission prompts have not been tested.
- Native backend is intended for macOS, Linux and Windows; only macOS has been
  compiled locally. Linux requires BlueZ and D-Bus development libraries.
- macOS CLI includes a Bluetooth usage description. The launching terminal/app
  still needs Bluetooth permission. Nothing enables Bluetooth or changes pairing.
- iOS and Android integration, RFCOMM, descriptor inspection, connection event
  streams, reconnection and Swift/Kotlin bindings are future work.
- No supported headphone models yet. EchoBuds Plus transport and commands remain
  unknown. Being discoverable over BLE does not establish a usable control path.
- Inspect requires the device to advertise again. Connected-only discovery is
  not implemented. Names and IDs are backend-local, not cross-platform identity.
- Explicit disconnect is required by library consumers. Async cleanup is not
  promised by `Drop`. Cancellation during native connect and OS-level disconnect
  behavior need hardware validation; see [architecture](docs/architecture.md).
- The API and JSON schema are experimental. All crates have publishing disabled.

## Research

[Existing-code review](docs/existing-code-review.md) records pinned source
revisions, selected files inspected, observed licenses, and concrete lessons.
This covers the open-source projects from the shared discussion plus related
backend and DeviceDeck implementations; it is not an exhaustive audit of every
file or every Bluetooth project.

Original code here is MIT licensed. No vendor protocol implementation or test
vectors were copied. Dependencies retain their own licenses. Project-name
availability has not been checked.

## Local verification toolchain

Initial verification used a temporary Rust installation, leaving the existing
user toolchain unchanged. While those temporary directories remain available:

```sh
RUSTUP_HOME=/tmp/bluevia-rustup CARGO_HOME=/tmp/bluevia-cargo make check CARGO='cargo +stable'
```

## macOS app: BlueBud

`apps/macos` is BlueBud, a SwiftUI menu-bar app on `bluevia-ffi`: device list, live
battery and noise mode, noise switching, connected devices opened automatically.
`apps/macos/build.sh` builds `BlueBud.app`; `--mock` runs it with the demo device. See
[apps/macos/README.md](apps/macos/README.md).

## Swift bindings

`bluevia-ffi` exposes a small API through [UniFFI](https://github.com/mozilla/uniffi-rs)
(MPL-2.0, used unmodified as a dependency): `Bluevia.native()` or `Bluevia.mock()`,
`listDevices`, `open`, and per device `state`, `battery`, `noise`, `gestures`,
`subscribe` (a `StateListener` receives every new state) and `close`. It owns a Tokio
runtime; Swift only awaits. `make bindings` writes `bluevia_ffi.swift`, its C header and
module map to `target/bindings/swift`; link `target/debug/libbluevia_ffi.a` with the
CoreBluetooth, IOBluetooth and Foundation frameworks.

## Releasing

Pushing a version tag releases the `bluevia` CLI:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

`.github/workflows/release.yml` checks that the tag matches the version in
`Cargo.toml`, builds the CLI for macOS (Apple Silicon) and Linux (x86_64 and
ARM64) on GitHub-hosted runners, packs each with `scripts/package.sh` and
publishes a GitHub Release with the archives and `SHA256SUMS`. Each archive holds
the binary, `LICENSE`, this README and `THIRD_PARTY_LICENSES.txt`, the licences of
every compiled-in crate, generated by `cargo-about` (`about.toml`, `about.hbs`); a
dependency under a licence not listed in `about.toml` fails the release. On Linux
the binary needs the D-Bus library (`libdbus-1-3`), which BlueZ systems have.
`scripts/package.sh <target>` builds the same archive locally. Intel Macs get no
prebuilt binary (v0.1.0 still has one); `cargo install --git
https://github.com/leue21/bluevia bluevia-cli` builds it there.

After publication, the `homebrew` release job regenerates `Formula/bluevia.rb`
in `leue21/homebrew-tap` from the published checksums. Configure the repository
secret `HOMEBREW_TAP_TOKEN` with a fine-grained token granting **Contents: write**
on that tap. The default `GITHUB_TOKEN` cannot write to another repository.
The tap must permit the token to push to its default branch. A failed tap update
does not remove the published release; rerun the failed job after fixing access.
Generate a formula locally with:

```sh
python3 scripts/homebrew-formula.py 0.1.0 /path/to/SHA256SUMS > bluevia.rb
```

## Continuous integration

`.github/workflows/ci.yml` runs `make check` on every push to `main` and every
pull request, on GitHub-hosted Ubuntu and macOS runners. Linux installs
`libdbus-1-dev` for the BlueZ backend; macOS also builds the IOBluetooth
(Classic Bluetooth) code. The toolchain comes from `rust-toolchain.toml`. The
macOS app (BlueBud) is not built in CI.

`third_party/bluer` is bluer 0.16.1, the BlueZ binding Bluest 0.6.9 requires
on Linux, with twelve one-line fixes so it compiles with Rust 1.100.1. See
`third_party/bluer/BLUEVIA-PATCH.md`; it goes once Bluest moves to bluer 0.17.
