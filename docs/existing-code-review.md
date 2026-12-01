# Existing-code review

Reviewed 2026-11-29. Scope: the open-source projects named in the shared discussion, plus Bluest and two distinct DeviceDeck implementations. Selected source files and root license files were inspected in **20 repositories**. This is an architectural survey, not a complete code/security/license audit. No upstream applications were built or exercised on hardware.

The DeviceDeck Android/Windows fork was not separately reviewed; its upstream QuickBuds was. Tokio was checked through its upstream repository documentation as the CLI runtime, not included in the source-audit count. ANCBuddy was mentioned as a commercial comparison; no source implementation from it was inspected.

## Decision

Use Bluest 0.6.9 for the first native BLE backend. Keep Bluevia interfaces independent of backend and runtime, preserve concrete GATT instances, and build a deterministic mock and inspector before any headphone protocol. Keep Classic RFCOMM separate. Borrow architectural ideas, without copying vendor implementations or test vectors.

## Pinned source inventory

| Project | Revision | License observed |
| --- | --- | --- |
| [btleplug](https://github.com/deviceplug/btleplug) | [`1af8299c291f`](https://github.com/deviceplug/btleplug/commit/1af8299c291f24fca68dfb6b7ef1b5c0475892e1) | BSD-3-Clause license file; Cargo advertises MIT/Apache-2.0/BSD-3-Clause |
| [bluest](https://github.com/alexmoon/bluest) | [`de787d02a45d`](https://github.com/alexmoon/bluest/commit/de787d02a45dbc93ef9bbff6e387dc31651ec882) | BSD-2-Clause OR Apache-2.0 |
| [bluer](https://github.com/bluez/bluer) | [`57ec70450341`](https://github.com/bluez/bluer/commit/57ec704503417a6476bca5d3bb01122686583709) | BSD-2-Clause |
| [uniffi-rs](https://github.com/mozilla/uniffi-rs) | [`f853c77aed38`](https://github.com/mozilla/uniffi-rs/commit/f853c77aed38fd2c92aa92a98e6f3df3e5238be5) | MPL-2.0 |
| [QuickBuds](https://github.com/spizganed/QuickBuds) | [`62613fe8078a`](https://github.com/spizganed/QuickBuds/commit/62613fe8078ac7fd5673c4782014263ddd01cca4) | GPLv3 license text |
| [PairFree](https://github.com/Omega-Destroyer/PairFree) | [`643a992a3025`](https://github.com/Omega-Destroyer/PairFree/commit/643a992a3025d393d800dba4c6dc2008077f05c6) | GPLv3 license text |
| [BudsControl](https://github.com/amarsakore/BudsControl) | [`a373ca633f38`](https://github.com/amarsakore/BudsControl/commit/a373ca633f3868b8402c3650713803ad680ff405) | MIT at repository root |
| [BudsDeck](https://github.com/notacp/BudsDeck) | [`61d931659c7e`](https://github.com/notacp/BudsDeck/commit/61d931659c7e4e44b5fabed8fc567297c82201f1) | MIT |
| [Pinna](https://github.com/ZASAonSK/Pinna) | [`45a83b9d3f02`](https://github.com/ZASAonSK/Pinna/commit/45a83b9d3f026f0f2404a09151a4404e4f99e91e) | MIT |
| [OBudsManager](https://github.com/thesidproject/OBudsManager) | [`5defc3d088ce`](https://github.com/thesidproject/OBudsManager/commit/5defc3d088ce5ccc40fc3d11f7a0deb2a2b0b2a6) | GPLv3 license text |
| [SonyBridge](https://github.com/AmitRajput-Dev/SonyBridge) | [`d0ecd561ebf6`](https://github.com/AmitRajput-Dev/SonyBridge/commit/d0ecd561ebf6f1cb87ffbf29528107b2221724d5) | MIT |
| [OpenPeats](https://github.com/Wasabules/OpenPeats) | [`3d029db5cfc3`](https://github.com/Wasabules/OpenPeats/commit/3d029db5cfc3c5ba86aaf18653fd27cfc94d40af) | MIT |
| [OpenQCY](https://github.com/HttpKiwi/OpenQCY) | [`4e09a38d828f`](https://github.com/HttpKiwi/OpenQCY/commit/4e09a38d828f3065fe8d905955f6ee15f91898d1) | MIT |
| [earshot](https://github.com/HellzYeahh/earshot) | [`2da98aa09abc`](https://github.com/HellzYeahh/earshot/commit/2da98aa09abc8e7ec567e91097d1ee654168202e) | MIT at repository root |
| [HeadBridge](https://github.com/herenickname/HeadBridge) | [`e2b9ff3547f2`](https://github.com/herenickname/HeadBridge/commit/e2b9ff3547f2f1dbd9a0dcaff76092959857efeb) | MIT |
| [Gadgetbridge](https://codeberg.org/Freeyourgadget/Gadgetbridge) | [`c4d337211123`](https://codeberg.org/Freeyourgadget/Gadgetbridge/commit/c4d337211123c3f9bef8a589d1af83aed27b02fd) | AGPLv3 license text; inspected Sony file says v3-or-later |
| [DeviceDeck](https://github.com/Basil-AS/DeviceDeck) | [`9de24bf9cd90`](https://github.com/Basil-AS/DeviceDeck/commit/9de24bf9cd90bb44a94a56a3ac63ee0fbf41f024) | CC0 for umbrella documentation/data/original assets only |
| [DeviceDeck-macOS](https://github.com/Basil-AS/DeviceDeck-macOS) | [`22124bce3229`](https://github.com/Basil-AS/DeviceDeck-macOS/commit/22124bce322966f2cd7f9e1527ddc0488dc3e41d) | GPL-3.0-or-later stated in LICENSE |
| [DeviceDeck-Baseus](https://github.com/Basil-AS/DeviceDeck-Baseus) | [`ab2f1c4d4fef`](https://github.com/Basil-AS/DeviceDeck-Baseus/commit/ab2f1c4d4fef73baa96cbdcdd870533447362925) | MIT |
| [open-sound-connect](https://github.com/rolottr/open-sound-connect) | [`9adeafc2b739`](https://github.com/rolottr/open-sound-connect/commit/9adeafc2b7391c88d8be2d196271a7f9431b3c89) | MIT at repository root |

## Findings by project

### btleplug

[Inspected source](https://github.com/deviceplug/btleplug/blob/1af8299c291f24fca68dfb6b7ef1b5c0475892e1/src/api/mod.rs). Central/peripheral API, explicit write modes, opaque peripheral identity and advertisement metadata. README explicitly excludes Classic Bluetooth. Viable alternate BLE backend; do not create a second full platform implementation.

### bluest

[Inspected source](https://github.com/alexmoon/bluest/blob/de787d02a45dbc93ef9bbff6e387dc31651ec882/src/adapter.rs). Stream-owned scanning and object-based GATT access fit the first backend. Also inspected src/device.rs, src/service.rs, src/characteristic.rs, src/error.rs and examples/scan.rs. Repository main is 0.6.10; use published 0.6.9, whose Adapter::default returns Option and availability uses wait_available.

### bluer

[Inspected source](https://github.com/bluez/bluer/blob/57ec704503417a6476bca5d3bb01122686583709/bluer/examples/rfcomm_client.rs). Linux-specific GATT/RFCOMM foundation. The example treats RFCOMM as an asynchronous byte stream, with separate read/write halves. Useful for a later Linux Classic backend; not a cross-platform replacement.

### uniffi-rs

[Inspected source](https://github.com/mozilla/uniffi-rs/blob/f853c77aed38fd2c92aa92a98e6f3df3e5238be5/examples/futures/src/lib.rs). Async exported Rust functions plus generated foreign-language bindings. Defer integration until the core API and session lifecycle have real-device validation; keep FFI ownership separate from borrowed Rust handles.

### QuickBuds

[Inspected source](https://github.com/spizganed/QuickBuds/blob/62613fe8078ac7fd5673c4782014263ddd01cca4/core/src/oppo/driver.rs). I/O-free Rust protocol engine: bytes, commands and clock input produce effects. Inspected core/tests/driver.rs for deterministic startup timing and queued commands. Strong architectural reference; no driver code or vectors imported.

### PairFree

Android and Windows app for earbuds of many brands, including a full OnePlus/OPPO
implementation derived from HeyMelody 117.6.6. The first review inspected only
[ControlLink.kt](https://github.com/Omega-Destroyer/PairFree/blob/643a992a3025d393d800dba4c6dc2008077f05c6/android/core/src/main/kotlin/io/github/omegadestroyer/pairfree/bluetooth/ControlLink.kt)
for connection lifecycle and missed the device support; it was revisited after
bluevia had independently reverse-engineered parts of the same protocol from
hardware captures. Files read at the same pinned commit:
`docs/devices/oneplus.md`, `docs/oneplus/CAPABILITIES.md`,
`data/oneplus/commands.json`, `data/oneplus/devices.json` and
`android/protocol/.../oneplus/OneplusPacket.kt` and `OneplusSession.kt`.

Findings that changed bluevia:

- Wire layout: `aa`, a one- or two-byte varint length, a fragment kind (low two
  bits: single, first, middle, last), a reserved byte, a fragment index on
  fragments, then a 16-bit little-endian command (bit 15 marks replies),
  sequence, 16-bit payload length and payload. bluevia had assumed one-byte
  lengths, unfragmented frames and separate "category/command" bytes.
- The request bluevia called HELLO is the capability query (`0x0100`); its reply
  is a capability bitmap, not a device secret.
- Command numbers for battery, keys (gestures), typed noise read, noise set,
  equalizer, switches and more; PairFree opens sessions without any
  registration token.
- A model catalog with HeyMelody product ids. It lists OnePlus Nord Buds 4 as
  `067014` (matching the bytes bluevia read from the buds) and OPPO Enco Air4
  as `069010`. Per its README, only OnePlus Buds 4 and OPPO Enco Buds2 Pro had
  user reports; everything else was checked virtually or not at all.
- Transport: the serial channel (RFCOMM) on Android and Windows. There is no
  macOS client; bluevia's GATT transport over BLE and over macOS's existing
  connections is complementary.

Reuse boundary: GPL-3.0. bluevia reimplements protocol facts (layout, command
numbers, bit meanings) with attribution and includes no PairFree code, data files
or catalog. Using the catalog itself would require a separate licensing decision.

### BudsControl

[Inspected source](https://github.com/amarsakore/BudsControl/blob/a373ca633f3868b8402c3650713803ad680ff405/Sources/Protocol.swift). OPPO/OnePlus RFCOMM framing and incremental buffering. Useful reminder to handle fragmented/coalesced frames and length validation. Comments reference Gadgetbridge-derived command information: root licensing alone is not a provenance audit.

### BudsDeck

[Inspected source](https://github.com/notacp/BudsDeck/blob/61d931659c7e4e44b5fabed8fc567297c82201f1/docs/PROTOCOL.md). Separates hardware-verified OnePlus Buds 3 commands from inferred behavior, records startup delay and model-specific noise-mode bits. A good protocol-evidence format. Reviewed protocol documentation, not the whole app.

### Pinna

[Inspected source](https://github.com/ZASAonSK/Pinna/blob/45a83b9d3f026f0f2404a09151a4404e4f99e91e/Sources/Bluetooth/BudsController.swift). Native iOS CoreBluetooth implementation distinguishes available control paths and battery sources. Its comments report a tested Samsung model with writable BLE control but no query replies on that path. Do not assume command delivery implies observable state.

### OBudsManager

[Inspected source](https://github.com/thesidproject/OBudsManager/blob/5defc3d088ce5ccc40fc3d11f7a0deb2a2b0b2a6/BluetoothManager.cs). Windows BLE discovery, characteristic-specific writes/notifications, cancellation and reconnect logic. Shows why the same brand can expose different control paths by model/platform; hard-coded packets are not universal protocol evidence.

### SonyBridge

[Inspected source](https://github.com/AmitRajput-Dev/SonyBridge/blob/d0ecd561ebf6f1cb87ffbf29528107b2221724d5/Client/IBluetoothConnector.h). Explicit platform connector contract, partial send/receive counts, disconnect semantics and protocol-version selection via service UUID. Keep version negotiation in device integration rather than generic BLE.

### OpenPeats

[Inspected source](https://github.com/Wasabules/OpenPeats/blob/3d029db5cfc3c5ba86aaf18653fd27cfc94d40af/desktop/internal/peats/transport.go). RFCOMM abstraction distinguishes busy, refused, unreachable and timeout outcomes. Inspected Android VectorsTest.kt: shared JSON golden vectors drive independent Kotlin and Go parsers. Adopt fixture methodology, not model commands.

### OpenQCY

[Inspected source](https://github.com/HttpKiwi/OpenQCY/blob/4e09a38d828f3065fe8d905955f6ee15f91898d1/lib/core/qcy/packet.dart). Compact BLE packet encoder/decoder with envelope length checks and multiple commands. A useful small example for future parser tests; avoid accepting a valid prefix of a malformed frame without an explicit policy.

### earshot

[Inspected source](https://github.com/HellzYeahh/earshot/blob/2da98aa09abc8e7ec567e91097d1ee654168202e/protocol/src/main/kotlin/dev/earshot/protocol/sony/SonyWriteGuard.kt). Separates model-command validation from raw transport. Only relevant to the future device layer; a generic Bluetooth SDK should not contain Sony-specific write policy. Vendored docs/reference material has separate provenance to inspect.

### HeadBridge

[Inspected source](https://github.com/herenickname/HeadBridge/blob/e2b9ff3547f2f1dbd9a0dcaff76092959857efeb/Sources/HeadBridge/Providers/Sony/SonyRFCOMMTransport.swift). Single-owner channel lifecycle, generation counters for stale callbacks and SDP service lookup. Important native session-management reference; future reconnect logic must not leak old channels.

### Gadgetbridge

[Inspected source](https://codeberg.org/Freeyourgadget/Gadgetbridge/blob/c4d337211123c3f9bef8a589d1af83aed27b02fd/app/src/main/java/nodomain/freeyourgadget/gadgetbridge/service/devices/ugreen/UgreenProtocol.kt). Inspected Sony protocol separation, Bose golden-vector tests, and UgreenHituneMax5cSupport.kt. UGREEN HiTune Max 5c uses a Classic support class and model-specific framing; this does not establish EchoBuds Plus support. No implementation imported.

### DeviceDeck

[Inspected source](https://github.com/Basil-AS/DeviceDeck/blob/9de24bf9cd90bb44a94a56a3ac63ee0fbf41f024/docs/ARCHITECTURE.md). Separates transport, vendor protocol, model profile, normalized state and UI. The umbrella links independent app submodules: its CC0 dedication explicitly excludes their code. Reviewed architecture, license, file inventory and submodule references.

### DeviceDeck-macOS

[Inspected source](https://github.com/Basil-AS/DeviceDeck-macOS/blob/22124bce322966f2cd7f9e1527ddc0488dc3e41d/Sources/HeyBudsBluetooth/ControlTransportFactory.swift). Routes specific model families to BLE, RFCOMM or system battery transports. Reinforces that feature support is per model and transport, not simply per brand. This is a code reference distinct from the CC0 umbrella.

### DeviceDeck-Baseus

[Inspected source](https://github.com/Basil-AS/DeviceDeck-Baseus/blob/ab2f1c4d4fef73baa96cbdcdd870533447362925/apps/baseus-app/src-tauri/src/device.rs). Rust protocol/transport split and app-side command orchestration. Re-reads device state after changes and refuses commands while disconnected to avoid replaying them on reconnect. Reviewed orchestration and crate layout, not every parser.

### open-sound-connect

[Inspected source](https://github.com/rolottr/open-sound-connect/blob/9adeafc2b7391c88d8be2d196271a7f9431b3c89/Sources/SoundConnect/Transport/RFCOMMTransport.swift). Native Swift RFCOMM implementation with bounded SDP/open operations, one-shot completion and ignored late callbacks. Useful lifecycle reference for macOS Classic; frontend and commercial distribution are outside the first Bluevia milestone.

Sony protocol cross-check (2026-11-29, same revision; facts only, no code copied): its framing, checksum, escaping, sequence and acknowledgement rules (one message in flight, the acknowledgement carries the other number and becomes the next one), the set 2 battery types and the set 2 noise layouts for types 17, 19 and 22 agree with `bluevia-sony`. Adopted from it: frames of other data types are acknowledged and ignored instead of rejected; set 2 noise control prefers function `6D` (type 19), then `6B` (17); the model name and firmware replies are optional (2 s). Not adopted: its acknowledgement timing (1 s, 4 attempts); `bluevia-sony` keeps Sony's app's 750 ms and 10 resends from PairFree's notes, and keeps duplicate detection, which it does not do. Caution: its set 2 driver says it is not hardware-verified in that project (layouts from the MIT libmdr), although the README lists the WH-1000XM5 as tested.

## What this changes from the earlier discussion

- BLE and RFCOMM must remain distinct. Existing applications demonstrate both; a universal BLE wrapper cannot make every headphone controllable.
- Gadgetbridge already contains UGREEN HiTune Max 5c support. EchoBuds Plus compatibility remains unknown; no matching implementation was found in the reviewed source search.
- DeviceDeck is an umbrella, not one uniformly licensed cross-platform library. Its linked app code has different terms.
- Current btleplug upstream explicitly lists iOS, but that is an upstream statement, not local hardware validation. Bluevia does not claim iOS support yet.
- Protocol support matrices and advertised features are not hardware evidence. Record model, firmware, transport and observed replies for every supported feature.

## Reuse boundaries

Bluevia contains original generic transport code and uses published dependencies. No vendor packet tables, drivers, parsers, assets or captured test data were copied. The GPL/AGPL projects were used as architectural references only. The license labels above report files inspected, not a blanket determination covering every vendored file or dependency. Before importing any implementation later, inspect its file headers, history and dependency notices and retain required attribution.

## Backend selection details

Bluest preserves service and characteristic objects rather than requiring Bluevia to reconstruct instance identity from UUIDs. Its scan stream cleanup is directly useful for bounded CLI scans. btleplug offers a broad central API and remains an alternative, but wrapping both now would add unvalidated lifecycle paths. BlueR is useful for Linux-specific RFCOMM later. UniFFI belongs at the application boundary once object ownership is settled.

Published Bluest 0.6.9 was downloaded and its adapter source inspected after the repository survey revealed unreleased API changes. Cargo.lock pins the actual dependency graph; the table pins research snapshots and does not imply those Git revisions are dependencies.

## Follow-up evidence

First capture a real GATT service inventory for the intended headphones. If their control service is Classic-only, implement and test an IOBluetooth RFCOMM backend before a driver. Build independent parser fixtures from authorized captures, recording model, firmware, transport, action, expected reply and source provenance. Do not extrapolate commands between models from names alone.

## UGREEN EchoBuds Plus investigation

UGREEN's [product support list](https://uk.ugreen.com/pages/ugreen-product-support-status)
identifies EchoBuds Plus as WS222. HiTune T8 is a candidate regional name, not
a reason to reuse another model's commands. After the user connected the buds,
a read-only SDP query found the standard SPP UUID (`00001101-0000-1000-8000-00805f9b34fb`)
on RFCOMM channel 6, with a `fff0` service on that same channel. The channel is
an observation for this connection, not a constant to hardcode. A BLE scan did
not find an advertising UGREEN device. No vendor protocol reply is captured yet.

Relevant external work reviewed (2026-11-30):

| Project | Evidence | Reuse boundary |
| --- | --- | --- |
| [ugreen-headphone-control](https://github.com/tzy3454u/ugreen-headphone-control) | HiTune Max5c RFCOMM controller; README reports Windows testing; ANC commands, framing and checksums inspected | MIT; no code imported |
| [ugreen-desktop-gui](https://github.com/tung1883/ugreen-desktop-gui) | Studio Pro RFCOMM controls and status/battery layout documented | No license found; protocol facts only |
| [hitune](https://github.com/TeKuV/hitune) | Max6 Web Bluetooth implementation; protocol.js inspected; command IDs and CRC differ from Max5c research | No license found; protocol facts only |
| [ugreen-hitune-unlock](https://github.com/luqin2007/ugreen-hitune-unlock) | UGREEN Android app research distinguishes protocol families; gesture UI patch reports HiTune S5 hardware testing | MIT for the project's own code/docs; no vendor assets or model tables imported |

These establish useful protocol-family leads, not EchoBuds Plus compatibility.
A single read-only candidate status request was prepared: command `04`, length
`01`, payload `00`, CRC-16/MODBUS, yielding `aa bb cc 04 01 00 31 91`. It has
now been sent once with explicit user authorization. SDP and RFCOMM opening
succeeded on channel 6, the write returned success, but no reply arrived during
a ten-second capture. No settings were changed.

A follow-up facts-only comparison with Gadgetbridge's current
[UgreenProtocol.kt](https://codeberg.org/Freeyourgadget/Gadgetbridge/src/branch/master/app/src/main/java/nodomain/freeyourgadget/gadgetbridge/service/devices/ugreen/UgreenProtocol.kt)
and `CheckSums.getCRC16ansi` confirms that the candidate is the same Max5c
status request, including the CRC-16/MODBUS parameters. Its Max5c initialization
sends status before version, so that source provides no evidence that this
query requires a preceding version handshake. No implementation was imported.

EchoBuds compatibility remains unestablished. Capture manufacturer-app startup
traffic to identify the actual transport, initialization and read request before
adding a device driver or enabling mode changes.
