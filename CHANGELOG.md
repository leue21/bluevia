# Changelog

## 0.6.0

### Equalizer for the Soundcore Life Q30

- Choose from 22 presets or set your own curve with eight bands in BlueBud.
  Changes count once the headphones report them. Checked on a Life Q30.
- Keep your own curve on the Mac when you try a preset, which replaces it on the
  headphones. **Custom** brings it back.

### Shortcuts

- Switch noise modes from any app with a keyboard shortcut. Choose it with
  **Set Noise Mode Shortcut…** in the BlueBud options menu.
- Add **Set Noise Mode**, **Get Headphone Battery** and **Connect Headphones** to
  Apple's Shortcuts. These actions are not yet confirmed on hardware.

### Security and size

- Sign BlueBud with the hardened runtime, which keeps other software from loading
  code into it and using its Bluetooth permission.
- End the connection when a Classic device on macOS sends more data than can be
  read, instead of keeping it all in memory.
- Update serde_json, whose advisories include a crash when `bluevia` replays a
  manipulated recording. CI now checks dependencies for known vulnerabilities.
- Make the CLI about a third and BlueBud about a fifth smaller.

### Verified on hardware

- Noise control over the connection BlueBud keeps open to the Life Q30, added in
  0.5.0, including changes made with the button on the headphones.

## 0.5.0

### Several devices at once

- Control several devices at once in BlueBud. Each open device keeps its own
  connection, battery, noise control and settings. Every remembered device
  opens when macOS connects it, and a failed connection offers **Try Again**.
- Show Classic devices and audio output changes as soon as macOS reports them,
  instead of within five seconds.
- Retry a failed automatic opening twice. Stop reopening a device whose link
  drops three times in a row soon after opening. Open it by hand to start over.
- Show connection notifications one after another when devices connect together.
- Show the battery of the device in use in the menu bar, or the lowest level
  among open devices.
- Add **About BlueBud** and **Check for Updates…**. BlueBud contacts GitHub only
  when you choose to check.

### Fixes and performance

- Fix a memory leak of a few megabytes per minute on macOS, which grew BlueBud
  to hundreds of megabytes within hours. Refreshes with 12 paired
  devices now take about 5 ms instead of 320 ms.
- Keep other Classic devices responsive while one is connecting, and close an
  RFCOMM channel that opens after its request timed out.

### More devices

- Switch between cancellation, transparency and off on Soundcore Life Q30.
  Seven more Soundcore models have experimental read-only support. BlueBud
  keeps the control connection open and reopens it when it drops; this is not
  yet tested on hardware.
- Add ten experimental OnePlus and OPPO profiles with read-only noise-mode
  decoding. List them separately from tested devices in compatibility search.
- Add experimental hardware EQ presets for OPPO Enco Air4 and OnePlus Nord
  Buds 4 in BlueBud. Read touch assignments on supported OPO devices.
  [Hardware verification is pending](docs/protocols.md#opo-equalizer-presets-experimental).
- Group Sony WI and LinkBuds LE aliases with matching Classic devices when
  the Sony control service is present.

### For developers

- Move the rules for opening, retrying and replacing connections from BlueBud
  to `bluevia-device::manager`, with a `DeviceManager` in the Swift bindings.
- Simulate earbuds with noise control, equalizer and touch controls in demo
  mode. Tests can drop their link, delay replies and take them out of range.

## 0.4.0

### Generic Bluetooth headsets and community reports

- Add a [compatibility table](docs/compatibility.md) generated from validated
  device records and [GitHub forms](CONTRIBUTING.md) for hardware reports.
- Preview and export local diagnostics with `bluevia diagnose` or record
  feature results in BlueBud with **Report Compatibility…**.
- Verified Soundcore Life Q30 detection, connection status and a 50% battery
  reading on macOS over Bluetooth Classic with the generic headset driver.
- Identify paired Classic audio devices on macOS by cached services. The
  read-only `headset` driver replaces `x08` and reports single or per-earbud
  and case levels when available. Sony and OPO drivers take precedence.
- Include generic headsets in BlueBud connection alerts and show cached levels
  for audio outputs with a Bluetooth address even without a control session.

## 0.3.0

### Shared Audio for macOS

- Play the Mac’s default audio through two Bluetooth headsets at once. Connect
  exactly two outputs and turn on **Shared Audio** in the BlueBud menu bar.
- Adjust volume separately on supported headsets. Select a speaker icon to
  return to one output without changing the expanded device controls.
- See which outputs are active, including those in an existing macOS
  Multi-Output Device. BlueBud preserves external audio configurations.
- Verified routing and independent volume settings with OPPO Enco Air4 and X08.
  Bluetooth latency can differ between devices. Apps with their own output
  selection may bypass the default route.

### BlueBud and device support

- Show connected devices first, with battery levels and charging indicators.
  Expand a device for compact noise controls, per-earbud readings and device
  information. Enable optional alerts for battery levels below 20%.
- Add read-only X08 support in BlueBud and the CLI on macOS. The driver uses
  an undocumented macOS getter for the single headset level. Missing or zero
  readings appear as unknown. Noise controls are unavailable for X08.
- Refresh the app icon and show a native earbuds symbol with monospaced
  battery digits in the menu bar.
- Transient macOS capsule notifications for headphone connections and confirmed
  noise-mode changes, with a device icon and battery ring; duplicate mode reports
  and initial noise reads do not generate change alerts.

### Distribution

- Apple Silicon BlueBud app archives with bundled licenses, checksums, and an
  ad hoc signature; notarization remains pending.
- A `bluebud` cask in `leue21/tap`, generated from release checksums alongside
  the CLI formula. macOS CI also builds BlueBud and runs its Swift tests.

## 0.2.0

### Device support

- Sony WH-1000XM5 battery, noise controls, and firmware reporting verified in
  BlueBud on macOS. Connect the headphones through macOS first, then open them
  in BlueBud.
- OPPO Enco Air4 support over Classic Bluetooth RFCOMM, with its own noise-mode
  mapping. Air4 and Nord Buds 4 use different bytes for off and cancellation.
- OnePlus/OPPO device profiles select the noise-mode mapping. Unknown models
  can report raw status, but noise-mode writes require a recognized profile.

### BlueBud and discovery

- Shared Rust grouping for BLE and Classic endpoints, also exposed through the
  new `bluevia devices` command. Profile aliases must be unambiguous; identical
  names alone do not merge devices.
- Local endpoint associations and successful transport preferences in BlueBud.
  Re-enable automatic opening once per device after upgrading from name-based
  preferences.
- Labeled model information and firmware available immediately on hover over
  the open device name or Model row, when reported by the driver.
- README screenshots showing live Sony controls and the compact device view.

### Installation

- Checksum-verifying installer for Apple Silicon macOS and x86_64/ARM64 Linux.
- Homebrew formula updates automatically after a release using its published
  checksums.
- macOS release archives target Apple Silicon. Intel Macs can build from source;
  the v0.1.0 Intel archive remains available.

BlueBud remains a source build and is not notarized. Linux device behavior is
not yet hardware-validated. UGREEN EchoBuds Plus is under investigation and has
no supported driver.

## 0.1.0

Initial CLI release for macOS and Linux, with Rust protocol libraries and the
BlueBud macOS app available from source.
