# Development and releases

[Back to README](../README.md)

Use the Rust toolchain pinned in `rust-toolchain.toml`. On Linux, install
`libdbus-1-dev` and `pkg-config` before building.

```sh
make check
cargo run -p bluevia-cli -- --mock scan
```

## Components

| Crate | Responsibility |
| --- | --- |
| `bluevia-core` | Runtime-independent traits, advertisements, identities, GATT handles, errors |
| `bluevia-bluest` | Native BLE adapter using published Bluest 0.6.9 |
| `bluevia-mock` | Configurable in-memory devices, values and scripted notification streams |
| `bluevia-device` | Brand-neutral feature model (battery, noise, gestures), GATT drivers (OPO, Battery Service) and Classic drivers (Sony) with SDP service selection, one session runner for all protocols, live device handles with state and change subscriptions; runtime-independent |
| `bluevia-iobluetooth` | Classic Bluetooth on macOS through IOBluetooth: paired devices, SDP lookup, RFCOMM channels as byte links; one of two crates allowed `unsafe` (with `bluevia-ffi`) |
| `bluevia-opo` | OPO frame encoding/decoding and battery parsing for some OnePlus/OPPO earbuds; no I/O |
| `bluevia-sony` | Sony headphone protocol over RFCOMM: frames, acknowledgements and resends, connect sequence, battery and noise control as a sans-IO session; WH-1000XM5 status and controls verified in BlueBud on macOS |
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

## Swift bindings

`bluevia-ffi` exposes a small API through [UniFFI](https://github.com/mozilla/uniffi-rs)
(MPL-2.0, used unmodified as a dependency): `Bluevia.native()` or `Bluevia.mock()`,
`listDevices`, `open`, and per device `state`, `battery`, `noise`, `gestures`,
`subscribe` (a `StateListener` receives every new state) and `close`. It owns a Tokio
runtime; Swift only awaits. `make bindings` writes `bluevia_ffi.swift`, its C header and
module map to `target/bindings/swift`; link `target/debug/libbluevia_ffi.a` with the
CoreBluetooth, IOBluetooth and Foundation frameworks.

## Releasing

Update the workspace version in `Cargo.toml` and the app version/build number in
`apps/macos/Resources/Info.plist`, refresh `Cargo.lock`, and run `make check`.
Update `CHANGELOG.md` and build/test BlueBud separately. Commit those changes
before tagging. Use `vX.Y.Z` tags matching
the workspace version; leave existing release tags unchanged.

`.github/workflows/audit.yml` checks `Cargo.lock` against the RustSec advisories when
it changes and every week. Run it locally with `cargo audit`. The `random_input` tests
feed damaged messages to the protocol decoders; a failure names the seed to repeat.

Pushing a version tag releases the `bluevia` CLI and BlueBud:

```sh
version=$(cargo pkgid -p bluevia-cli | sed 's/.*[#@]//')
git tag -a "v$version" -m "bluevia $version"
git push origin "v$version"
```

`.github/workflows/release.yml` checks that the tag matches the version in
`Cargo.toml`, builds the CLI for macOS (Apple Silicon) and Linux (x86_64 and
ARM64) on GitHub-hosted runners, packs each with `scripts/package.sh` and
builds/tests BlueBud on the macOS runner. `scripts/package-bluebud.sh` creates
`BlueBud-<version>-aarch64-apple-darwin.zip`, containing `BlueBud.app` with the MIT
license and third-party licenses in `Contents/Resources`. It requires
`cargo-about`, validates the app/workspace versions and arm64 architecture, and
uses an ad hoc signature by default (`SIGN_IDENTITY` may override it). Packaging
uses `apps/macos/build/distribution/BlueBud.app`, preserving the developer-signed
bundle at `apps/macos/build/BlueBud.app`. Rust source paths are remapped to avoid
embedding the build user's home directory in the executable. No signing
certificate or notarization secrets are required for this initial distribution.
The app remains unnotarized; first launch may require manual macOS approval,
and Bluetooth permission may need to be granted again after updates.

The workflow publishes a GitHub Release with all archives and `SHA256SUMS`.
Each CLI archive holds the binary, `LICENSE`, this README and
`THIRD_PARTY_LICENSES.txt`, the licences of
every compiled-in crate, generated by `cargo-about` (`about.toml`, `about.hbs`); a
dependency under a licence not listed in `about.toml` fails the release. On Linux
the binary needs the D-Bus library (`libdbus-1-3`), which BlueZ systems have.
`scripts/package.sh <target>` builds the same archive locally. Intel Macs get no
prebuilt binary (v0.1.0 still has one); `cargo install --git
https://github.com/leue21/bluevia bluevia-cli` builds it there.

After publication, the `homebrew` release job regenerates `Formula/bluevia.rb`
and `Casks/bluebud.rb` in `leue21/homebrew-tap` from the published checksums.
Configure the repository
secret `HOMEBREW_TAP_TOKEN` with a fine-grained token granting **Contents: write**
on that tap. The default `GITHUB_TOKEN` cannot write to another repository.
The tap must permit the token to push to its default branch. A failed tap update
does not remove the published release; rerun the failed job after fixing access.
Generate a formula locally with:

```sh
python3 scripts/homebrew-formula.py 0.6.0 /path/to/SHA256SUMS > bluevia.rb
python3 scripts/homebrew-formula.py 0.6.0 /path/to/SHA256SUMS --cask > bluebud.rb
```

## Continuous integration

`.github/workflows/ci.yml` runs `make check` on every push to `main` and every
pull request, on GitHub-hosted Ubuntu and macOS runners. Linux installs
`libdbus-1-dev` for the BlueZ backend; macOS also builds the IOBluetooth
(Classic Bluetooth) code. The toolchain comes from `rust-toolchain.toml`. The
macOS app (BlueBud) is also built and tested on macOS, with an ad hoc signature
and synthetic-device Swift tests.

`third_party/bluer` is bluer 0.16.1, the BlueZ binding Bluest 0.6.9 requires
on Linux, with twelve one-line fixes so it compiles with Rust 1.100.1. See
`third_party/bluer/BLUEVIA-PATCH.md`; it goes once Bluest moves to bluer 0.17.

## BlueBud website

Run `make site` and `python3 -m http.server 8000 --bind 127.0.0.1 --directory target/site`
to preview the site at <http://127.0.0.1:8000/>. Edit the template, CSS and
browser script in `website/`. The build generates static HTML from the same
validated hardware records as the CLI. Refresh the 128px web icon after app
icon changes with `sips -Z 128 apps/macos/Resources/AppIcon.png --out website/icon.png`.

The BlueBud website workflow deploys to `https://leue21.github.io/bluevia/`
on relevant pushes to main. GitHub Pages must use GitHub Actions as its source.
Only the generated files in `target/site` are uploaded. Run the workflow manually
from main to redeploy without a source change.
