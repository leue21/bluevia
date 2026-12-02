<img src="Resources/AppIcon.svg" width="128" alt="BlueBud icon: a white earbud with two green leaves on blue">

# BlueBud for macOS

BlueBud is a menu-bar app on top of `bluevia-ffi`: it lists BLE and paired Classic devices, keeps
one open, and shows its battery and noise-control mode live, including changes the device
reports on its own (marked "reported by the device"). Choosing a noise mode is the only
write; it counts only when the device reports the new mode.

Expanded device details show a labeled Model row. Hovering over the open device's
name or Model row shows its firmware version when supplied by the driver (currently Sony).
Displaying this information does not send an additional query to the device.

A capsule below the menu bar briefly shows the device name, noise mode, and a
battery ring when supported headphones connect or a confirmed noise mode changes.
It disappears after three seconds, never takes focus, and does not intercept
clicks. Initial noise reads and repeated reports do not produce change alerts.
The ring uses the lowest known earphone battery level, excluding the case;
unknown battery is shown as a dash. It uses existing discovery/state updates and
does not send extra device commands or require Notification Center permission.

Install on Apple Silicon macOS 14+ once a release includes a BlueBud archive:

```sh
brew install --cask leue21/tap/bluebud
```

Published archives are ad hoc signed and not notarized. macOS may require
first-launch approval in System Settings → Privacy & Security; see
[Apple's guidance](https://support.apple.com/en-us/102445). Bluetooth permission
may need to be granted again after an update. The cask keeps macOS quarantine
checks enabled.

Or build from source:

```sh
./build.sh                               # Rust library, bindings, app -> build/BlueBud.app
open build/BlueBud.app                   # real Bluetooth; macOS asks for permission once
open build/BlueBud.app --args --mock     # the demo device, no Bluetooth
```

BlueBud is the app's name; the CLI and the libraries stay `bluevia`.

Needs macOS 14 and the Swift toolchain (Xcode or the Command Line Tools). The build is
SwiftPM plus a bundle step, no Xcode project: `build.sh` runs `cargo build --release -p
bluevia-ffi`, generates the Swift bindings into `Sources/BlueviaFFI` and
`Sources/bluevia_ffiFFI` (not committed), builds the app with `swift build` and assembles
the bundle with `Resources/Info.plist` (menu-bar only, Bluetooth usage text). It signs
with an installed Apple Development certificate, so the Bluetooth permission survives
rebuilds, and ad hoc otherwise (`SIGN_IDENTITY` overrides). It is not notarized.

Devices macOS connects show as connected within about 5 s (an OS query, no scan);
devices opened by hand are remembered and opened automatically when macOS connects them.
Classic devices no bluevia driver serves are hidden.
Connect Sony and other Classic headphones through macOS Bluetooth or Sound first;
BlueBud opens their control channel after macOS establishes the connection.

Device grouping is resolved by `bluevia-device::identity` in Rust, shared with
`bluevia devices`. Profile rules link Sony `LE_WH-…` / `LE_WF-…` aliases to a
single matching supported Classic peer; known OnePlus/OPPO profiles can link one
BLE endpoint to one matching Classic peer. Equal names alone never merge rows,
and ambiguous matches remain separate. Sony and Enco Air4 prefer their known
Classic control transport; Nord Buds 4 retain the connected BLE preference.

When an automatically remembered group answers a query successfully, BlueBud
stores its endpoint keys and the working endpoint in local UserDefaults. These
links preserve grouping across name changes; no device identifiers are committed
to the repository. A profile alias is still a heuristic, not proof of physical
identity. Conflicting saved associations are ignored. The CLI uses the same
resolver with discovery evidence, but does not read BlueBud's local preferences.

Auto-open preferences now use endpoint-based group IDs. Old name-based
preferences are retained but not applied: re-enable automatic opening for each
device once, to avoid silently binding an old name to a different physical unit.
After building, `swift test` runs grouping/binding/persistence regression tests
without accessing Bluetooth hardware.

The icon (a centered, compact earbud with two broad leaves) is drawn in `Resources/AppIcon.svg`;
`make-icon.sh` regenerates the committed `Resources/AppIcon.icns` from it (needs
`rsvg-convert`). The menu-bar icon is the same bud as an outline, drawn in code
(`MenuBarIcon.swift`) as a template image. Checked on hardware with OnePlus Nord
Buds 4; CI builds the app and runs its Swift tests on macOS.
