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
