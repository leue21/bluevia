# Bluevia for macOS

A menu-bar app on top of `bluevia-ffi`: it lists BLE and paired Classic devices, keeps
one open, and shows its battery and noise-control mode live, including changes the device
reports on its own (marked "reported by the device"). Choosing a noise mode is the only
write; it counts only when the device reports the new mode.

```sh
./build.sh                               # Rust library, bindings, app -> build/Bluevia.app
open build/Bluevia.app                   # real Bluetooth; macOS asks for permission once
open build/Bluevia.app --args --mock     # the demo device, no Bluetooth
```

Needs macOS 14 and the Swift toolchain (Xcode or the Command Line Tools). The build is
SwiftPM plus a bundle step, no Xcode project: `build.sh` runs `cargo build --release -p
bluevia-ffi`, generates the Swift bindings into `Sources/BlueviaFFI` and
`Sources/bluevia_ffiFFI` (not committed), builds the app with `swift build`, assembles the
bundle with `Resources/Info.plist` (menu-bar only, Bluetooth usage text) and signs it
ad hoc. It is not notarized.

State: builds and starts; the window and the native backends are not yet checked on
hardware. CI does not build the app.
