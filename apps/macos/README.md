<img src="Resources/AppIcon.png" width="128" alt="BlueBud icon: a white earbud with two green leaves on blue">

# BlueBud for macOS

BlueBud shows connected devices first. **My Devices** contains paired Classic
and remembered devices that are offline. **Nearby** contains other BLE devices.
Expand a device by name to open its controls. Several devices can be open at
once, each with its own connection and controls; collapsing a device keeps it
open. The noise picker shows the selected mode while awaiting confirmation.
If a device cannot be reached, its details say why and offer **Try Again**.
**Device Information** contains model, firmware, driver and automatic opening
preferences. Closing controls leaves Bluetooth audio connected.

The speaker button selects a single output without changing the open devices.
A filled speaker marks the Mac’s default route, including active members of a
Multi-Output Device. Apps with their own output selection can play elsewhere.
When exactly two Bluetooth outputs are available, **Shared Audio** routes default
playback to both. Bluetooth latency can differ. Adjust each supported output’s
volume by expanding its controls or while sharing.

Turning sharing off returns to the previous individual headset, then falls back
to the headset opened or expanded last, the last output explicitly selected in BlueBud or the
first available headset in the pair. BlueBud remembers that preference locally.
For sharing managed by macOS, turning the switch off selects one headset and
leaves the external Multi-Output Device intact. Quitting or losing a headset
ends BlueBud’s temporary session and attempts to restore the previous output.
Manual output changes take precedence.

Generic Classic headsets appear under **My Devices** when macOS has cached
their audio services. Connect them in macOS to see available battery data.
The generic driver can display separate left, right and case levels when macOS
supplies them. ANC controls require a compatible manufacturer driver.

A row shows the lowest known earphone level or the macOS cached headset level.
Expand for individual readings when available. Unknown case levels are hidden.
Battery icons turn yellow below 20% and red below 10%. Charging shows a bolt.
The menu bar shows the open device that plays the Mac’s audio, or else the one
with the lowest level. The menu bar and device row show a bolt when either earbud
reports charging. The percentage still shows the lowest earbud level. For an open OPPO or OnePlus
Classic session, BlueBud refreshes charging flags about every five seconds.
If the case closes and Bluetooth disconnects, live charging status is unavailable.
Enable **Low Battery Alerts** in the ellipsis menu for one alert per device
when a noncharging earbud falls below 20%. Recovery or disconnection resets it.

A capsule below the menu bar briefly shows the device name, noise mode, and a
battery ring when supported headphones connect or a confirmed noise mode changes.
Devices that connect together are shown one after another. It disappears after
three seconds, never takes focus, and does not intercept
clicks. Initial noise reads and repeated reports do not produce change alerts.
The ring uses the lowest known earphone battery level, excluding the case;
unknown battery is shown as a dash. It uses existing discovery/state updates and
does not send extra device commands or require Notification Center permission.

### Keyboard shortcut and Apple's Shortcuts

Choose **Set Noise Mode Shortcut…** in the ellipsis menu and press a combination
with Control, Option or Command, or a function key. It works in any app, needs no
Accessibility permission and goes from cancellation to transparency to off.

Shortcuts offers three BlueBud actions: **Set Noise Mode**, **Get Headphone
Battery** (percent, the lower earbud) and **Connect Headphones** (paired Classic
devices). macOS starts BlueBud for them when needed.

Without a chosen device, both act on connected headphones in this order: playing
the Mac’s audio, opened or expanded last, open, any other. Changing the noise mode
prefers a device that is open and supports it. A device that is not open yet is
opened without being remembered. A change counts once the device confirms it.

Install on Apple Silicon macOS 14+ with BlueBud v0.3.0 or later:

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
open build/BlueBud.app --args --mock     # three demo devices, no Bluetooth
```

BlueBud is the app's name; the CLI and the libraries stay `bluevia`.

Needs macOS 14 and the Swift toolchain. Xcode is needed for the actions in Shortcuts:
`build.sh` extracts their metadata with its tool, and skips them with only the Command Line Tools. The build is
SwiftPM plus a bundle step, no Xcode project: `build.sh` runs `cargo build --release -p
bluevia-ffi`, generates the Swift bindings into `Sources/BlueviaFFI` and
`Sources/bluevia_ffiFFI` (not committed), builds the app with `swift build` and assembles
the bundle with `Resources/Info.plist` (menu-bar only, Bluetooth usage text). It signs
with an installed Apple Development certificate, so the Bluetooth permission survives
rebuilds, and ad hoc otherwise (`SIGN_IDENTITY` overrides), always with the hardened
runtime. It is not notarized.

Classic devices show as connected as soon as macOS reports them, BLE devices within
about 5 s (an OS query, no scan). If an automatic opening fails, it is tried twice more;
devices opened by hand are remembered and opened automatically when macOS connects them.
Classic devices no bluevia driver serves are hidden.
Connect Sony and other Classic headphones through macOS Bluetooth or Sound first;
BlueBud opens their control channel after macOS establishes the connection.

The Rust `DeviceManager` decides which devices are open, retried and grouped.
The app presents that: `DeviceSession` is one open device, `AppModel` the device
list and notifications, `AudioModel` routing and volume, and
`DevicePreferences` what is stored. Views observe only
what they show, and repeated readings with unchanged values redraw nothing.
In Rust, one IOBluetooth thread serves all Classic devices. It sleeps until a
request or callback arrives and connects different devices side by side.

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

`make-icon.sh` uses macOS tools to regenerate `Resources/AppIcon.icns` from
`Resources/AppIcon.png`. The menu bar uses the native earbuds symbol with monospaced
battery digits. The symbol dims when no devices are connected. Checked on hardware with OnePlus Nord
Buds 4; CI builds the app and runs its Swift tests on macOS.

## Report device compatibility

Use **Report Compatibility…** in Device Information or the device context menu.
Review any matching catalog results, mark only the features you tried and
choose **Preview Report**. **Export JSON…** saves the reviewed file locally.
**Open GitHub Form** sends no report data. Add the public model and firmware
yourself and paste the reviewed results if desired.

The menu also links to **Device Compatibility…** and **Request Device Support…**
for devices that never appear. See the [contributor guide](../../CONTRIBUTING.md).

## Experimental earbud controls

Expand OPPO Enco Air4 or OnePlus Nord Buds 4 to read the current hardware
preset automatically. Select a different preset to change
the earbuds’ sound. Use the refresh button after changes from another app.
A failed confirmation leaves the current setting unknown. Read it again
before trying another change.

| Model | Expected presets |
| --- | --- |
| OPPO Enco Air4 | Original Sound, Bass Boost, Clear Vocals |
| OnePlus Nord Buds 4 | Balanced, Serenade, Bass Mode |

Preset writes and names still need comparison with HeyMelody on hardware.
Custom curves and BassWave are outside this first implementation.

**Touch Controls** reads the earbud assignments, including the side and call
context. The list is read-only. Some gesture codes have provisional labels.

## Soundcore equalizer

On a connected Life Q30, choose a preset under **Equalizer**, or open the bands with the
slider button and drag them. Double-click a band for 0 dB. BlueBud writes the setting
to the headphones, not to the Mac’s sound.

The headphones hold one curve, so a preset replaces your own, also one made in the
Soundcore app. BlueBud keeps a copy of your own curve on the Mac once it has read it.
Choose **Custom** to bring it back.

## Soundcore noise control

On a connected Life Q30, choose **Cancellation**, **Transparency** or **Off**
under **Noise Control**. BlueBud checks the mode reported by the headphones
after each change. Other Soundcore profiles are read-only. The control
connection stays open while the device is open in BlueBud.

BlueBud can request the current noise mode on
[listed Soundcore models](../../docs/protocols.md#experimental-soundcore-profiles)
when connected under a recognized name with the Bluetooth serial service.
Battery readings continue to come from macOS.
