# Protocol notes

[Supported devices and limitations](../README.md#supported-devices)

The OPO protocol is HeyMelody's: frames start with `aa`, a varint length and a
fragment kind, and carry 16-bit commands (`0x0100` capabilities, `0x0106`
battery, `0x0108` gestures, `0x010C` noise mode, `0x0404` set noise mode) whose
replies set bit 15. The opening request is the capability query, whose reply is
a status byte and a capability bitmap. `bluevia-opo` reassembles split and
fragmented replies. These facts agree with PairFree's documentation
(GPL-3.0, see [existing-code review](existing-code-review.md)); bluevia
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


## Enco Air4 on macOS

Read-only capability, battery, and noise-mode queries answered over Classic
Bluetooth RFCOMM on 2026-11-30. BLE exposed the OPO service but did not answer
the queries. BlueBud operation was subsequently confirmed by the user. The
automated hardware checks covered status queries; individual mode transitions
were not recorded.

The capability request is a nine-byte frame with an empty payload. The extra
`12` byte in the historical Nord Buds 4 request is outside its declared length;
Air4 answered the canonical request and stayed silent with that padding.
The CLI must service the native main run loop for IOBluetooth callbacks.
A fresh SDP query precedes opening the serial channel.

Transport cross-check: the MIT-licensed
[Enco Console protocol notes](https://github.com/dev-rajh/enco-console/blob/main/docs/PROTOCOL.md)
document the OPO service UUID over RFCOMM on a different model, Air 5 Pro.
Air4 compatibility above comes from local hardware tests, not that model's
mode mappings. No implementation code was copied.

The user subsequently reported that Off and Noise Cancellation were reversed
on Air4. It now has a model-specific profile: set/report `01` = noise cancelling,
`02` = off, `04` = transparency. Nord Buds 4 retain their separately verified
mapping above. Air4 does not inherit the Nord-specific `10` alias. The profile
is selected from the device's cached model name for both BLE and RFCOMM.
The user subsequently compared the corrected app with HeyMelody and confirmed
that their modes now match. No additional mode changes were sent by the agent
while implementing the correction.

## Device profiles

The registry currently contains only Nord Buds 4 and Enco Air4, with separate
noise-mode mappings. Recognized cached names select those profiles on BLE and
RFCOMM. With an unknown name, a session queries product ID (`0103`) after
capabilities and matches it against the registry. Identification is bounded to
two seconds; a missing, rejected, malformed, or unknown ID leaves the profile
unknown and does not prevent a battery query.

Unknown profiles retain raw noise status without assigning a mode name. Noise
controls are omitted from live capabilities and noise-mode writes return
`Unsupported`; they never inherit the Nord mapping. Capability bit 8 gates
noise-control availability but does not define mode semantics. Firmware-specific
overrides are not implemented. Product-ID discovery is covered by simulated
replies and has not yet been tested on the hardware.

The two product IDs (`067014` and `069010`) were cross-checked as protocol facts
against PairFree's model catalog at revision
`f8b46440069ec1d4c96c29c2e665a6d09872b38b`; none of its catalog or implementation
files are included in bluevia.

## UGREEN EchoBuds Plus: investigation only

Status as of 2026-11-30: **not supported; no EchoBuds driver implemented**.
UGREEN lists the model as WS222; firmware version is unknown. This investigation
does not establish compatibility with HiTune Max5c, Max6 or Studio Pro commands.

Observed on the connected earbuds through macOS IOBluetooth:

| Check | Result |
| --- | --- |
| BLE discovery | No advertising UGREEN device found during the five-second scan; this does not prove BLE is unavailable |
| Fresh SDP query | Completed successfully |
| Standard SPP service | UUID `00001101-0000-1000-8000-00805f9b34fb`, RFCOMM channel 6 |
| Additional service | UUID `0000fff0-0000-1000-8000-00805f9b34fb`, also channel 6 |
| RFCOMM open | Completed successfully |
| Candidate status query | One explicitly authorized request sent; write returned success |
| Reply | No bytes received during the following ten seconds |

The candidate was the Max5c-style status request:

```text
AA BB CC | 04 | 01 | 00 | 31 91
header     cmd  len  data CRC-16/MODBUS, little-endian
```

The CRC covers `04 01 00` (initial value `FFFF`, reflected polynomial `A001`).
This request was cross-checked against Gadgetbridge's Max5c protocol facts.
Successful transmission confirms local transport acceptance, not recognition or
execution by the earbuds. Silence does not establish whether the frame,
checksum, initialization or transport is wrong.

No ANC, EQ, pairing, reset or other setting changes were sent. Device identifiers
and raw observations remain in gitignored `captures/`; no personal device data
is included here. The single-query probe is a local diagnostic, not part of the
shipped CLI or BlueBud.

Next: confirm the manufacturer app recognizes this pair, then capture its initial
connection and status exchange. Establish transport, initialization, framing,
checksum and status fields before implementing the driver. Validate mode
meanings against the manufacturer app before enabling noise-control writes.
Any further hardware commands require explicit authorization.

See the [UGREEN source review](existing-code-review.md#ugreen-echobuds-plus-investigation)
for the external projects and their license boundaries.

## Sony WH-1000XM5 on macOS

On 2026-12-01, BlueBud opened Sony's set-2 service
(`956c7b26-d49a-4ba8-b03f-b17d393cb6e2`) on RFCOMM channel 9 and displayed
model WH-1000XM5, firmware 2.5.1, battery 59%, and enabled noise controls.
The set-1 service was not advertised. This validates status reads through the
existing Sony driver. The user subsequently confirmed that the controls work.

A separate native open/close probe timed out while BlueBud held the channel.
Bluetooth daemon logs showed BlueBud's successful channel-open completion
followed by the probe's failed concurrent open. Thus that probe's timeout is
not evidence that the Sony service cannot open. Do not run standalone RFCOMM
probes against a device already held by BlueBud; use the existing session, or
release it before testing the CLI.

The existing main-run-loop and SDP fixes developed during Enco testing are
present. No Sony protocol or transport code was changed during this check,
and no setting changes were sent. The app's successful reads were observed
through its UI; device identifiers and raw daemon logs remain gitignored.
The historical connection issue is [#1](https://github.com/leue21/bluevia/issues/1);
it was closed as completed on 2026-12-01 after the user confirmed operation.

## OPO equalizer presets (experimental)

The Nord Buds 4 HeyMelody capture contains two empty-payload preset reads
(command `010F`) with a successful status and index zero in both replies.
The capture contains no `0406` preset writes. The implementation uses a single
index byte for a write, requires a success acknowledgement and checks a fresh
read with a different sequence. It rejects unknown profiles and indices, and
never retries a write. The acknowledgement shape and nonzero index meanings
still need hardware verification. Read-back alone cannot verify the label.

[OPPO](https://www.oppo.com/en/accessories/enco-air4/) and
[OnePlus](https://www.oneplus.in/oneplus-nord-buds-4) describe the user-facing
presets. Protocol references include PairFree’s
[command notes](https://github.com/Omega-Destroyer/PairFree/blob/HEAD/docs/oneplus/PROTOCOL.md)
and [model catalog](https://github.com/Omega-Destroyer/PairFree/blob/HEAD/docs/oneplus/MODELS.md).
Preset selection is separate from custom EQ storage. No custom curve is written.

To verify, select each preset in HeyMelody, read it in BlueBud and compare names.
Then select a different preset in BlueBud and check the selection in HeyMelody.
Restore the original preset and record the firmware and transport with the results.

## Experimental OPO profiles

The [experimental profiles](../devices/opo-experimental.json) identify earbuds
by full Bluetooth product name or the three-byte product ID from OPO command
`0103`. The normal OPO service and transport checks still apply. These profiles
use the existing battery query and interpret the basic noise-status bitmap
when available. They have no hardware verification in Bluevia.

The `anc` field gives the mask for noise cancellation. For mask 1, Off is 2.
For mask 2, Off is 1. Transparency is 4 for both groups. Other values, including
the Nord Buds 4 specific value 16, remain unknown. The driver refuses noise
changes and preset selection for these profiles. No control transport preference
is inferred from the brand.

The product identifiers and mode indices were checked against the
[PairFree model reference](https://github.com/Omega-Destroyer/PairFree/blob/401e3771548fe5b93657216fcc9e1f4c8ab21d5d/data/oneplus/devices.json)
and its [protocol documentation](https://github.com/Omega-Destroyer/PairFree/blob/401e3771548fe5b93657216fcc9e1f4c8ab21d5d/docs/oneplus/PROTOCOL.md).
PairFree’s [Buds Pro 2 tests](https://github.com/Omega-Destroyer/PairFree/blob/401e3771548fe5b93657216fcc9e1f4c8ab21d5d/docs/oneplus/VIRTUAL_TESTING.md)
used a virtual device. Bluevia implements its own decoding and tests.

To verify a profile, compare battery levels and each mode with HeyMelody.
Change modes using the earbuds or HeyMelody and read them in BlueBud or with
`bluevia anc <device-id>`. Record transport, firmware and results in a
[compatibility report](../CONTRIBUTING.md). Run `make compatibility` after
editing profiles. The generated Rust file and compatibility list must stay
in sync. Record actual tests separately under the manufacturer's directory.

## Experimental Soundcore profiles

On macOS, the [model list](../devices/soundcore-profiles.json) gives the
canonical Bluetooth name, any accepted aliases and whether the model takes
changes (`control`). Matching ignores
case and requires both a headset audio service and Serial Port (0x1101).
Battery reads still use the macOS cache.

For a connected match, `bluevia anc '<paired-address>'` opens RFCOMM,
requests state (01 01), checks the frame length and additive checksum, and
reads byte 35 of the state payload (0 ANC, 1 transparency, 2 off). Other
values remain unknown. The CLI closes the channel after the request. BlueBud
keeps it open and reads the state again after a mode-update packet (06 01, from
OpenSCQ30). If the channel drops or is refused, the
mode is unknown until it is open again. BlueBud retries after 3 s, doubling the
pause up to 60 s. The driver omits personal settings and serial data from the result. Only the Q30 enables writes. Bluevia reads
the four sound-mode bytes, changes the first byte, sends the block once
with command 06 81, then checks a fresh state reply after 350 ms. Compare the reading with each physical mode before reporting
compatibility, including the exact model and firmware if known.

On a Life Q30 tested with macOS, the battery read returned 50%. The
first serial lookup selected the OTA1 service and timed out. Matching
the Serial Port service class in SDP attribute 0x0001 yielded a 70-byte
state reply. Bluevia reported mode 2 (Off) and closed the channel cleanly.
After noise cancellation was enabled with the physical button, a second
read returned mode 0 (ANC). Switching to transparency returned mode 1.
Bluevia then set Off, ANC and Transparency in sequence. Each state read
confirmed the requested mode. A separate connection confirmed Transparency.
On 2027-01-02 the user confirmed that BlueBud follows the button on the headphones.

### Life Q30 equalizer

Bytes 2 to 11 of the state payload hold the equalizer: a little-endian preset number
(0 to 21, or `FEFE` for the user's own curve) and eight bands from 100 Hz to 12.8 kHz.
A band byte is the gain in tenths of a dB plus 120. Command `02 81` writes the same ten
bytes. A preset is sent together with its gains, as the headphones do not fill them in.
Bluevia limits own curves to ±6 dB, skips a setting that is already active, writes once and
compares a fresh state reply after 350 ms. Only the Q30 offers it.

The layout, the example packets in the tests and the preset table come from the references
below. On 2027-01-02 the user confirmed reading, presets and own curves in BlueBud on a
Life Q30 (firmware not recorded). HearID, which has its own curve, is left as it is; its
effect together with these settings is unknown.

Protocol references include [PairFree's Soundcore notes](https://github.com/Omega-Destroyer/PairFree/blob/401e3771548fe5b93657216fcc9e1f4c8ab21d5d/docs/soundcore/PROTOCOL.md)
and [OpenSCQ30](https://github.com/Oppzippy/OpenSCQ30).
