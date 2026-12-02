# Changelog

## Unreleased

- Centered app and menu-bar icons with two broad leaves and a smaller earbud
  for better recognition at small sizes.
- Transient macOS capsule notifications for headphone connections and confirmed
  noise-mode changes, with a device icon and battery ring; duplicate mode reports
  and initial noise reads do not generate change alerts.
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
