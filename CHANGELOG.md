# Changelog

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
