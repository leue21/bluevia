# Architecture decisions

## Keep device logic above transports

Bluevia owns BLE discovery and GATT I/O. Headphone capabilities, manufacturer
framing, retries, command acknowledgements and model profiles belong to a
separate consumer. An eventual protocol engine should accept bytes and explicit
time, returning actions for the host to execute. That makes captures and timing
testable without a radio, as illustrated by QuickBuds' Rust driver.

Do not equate a successful GATT write with a confirmed device setting. A future
driver needs protocol acknowledgements or read-back verification.

## Reuse native backends

The first implementation wraps published Bluest 0.6.9 rather than implementing
CoreBluetooth delegates ourselves. Bluest gives service/characteristic objects,
scans whose lifetime is tied to streams, and asynchronous UUID accessors. The
latter avoid its synchronous Linux accessors' runtime constraints. Tokio is
used by the CLI; the core interfaces do not depend on Tokio.

Upstream main was version 0.6.10 at review time and has incompatible adapter
initialization APIs. The dependency is pinned to the published 0.6.9 API and the
workspace lockfile records exact dependencies. btleplug remains a plausible
alternative backend; its existing central abstraction alone does not provide
Classic RFCOMM.

## Identity and lifetime

Device IDs are opaque strings supplied by a backend, never assumed to be MAC
addresses. Discovery returns advertisement data with a connectable device handle
retaining the original platform object. There is no permanent device registry or
ID lookup. A fresh CLI invocation rescans; persisting IDs across machines/backends
is not supported.

GATT UUIDs identify types, not unique instances. Services are lists and each
characteristic retains its own backend handle. Handles borrow the connection,
and notification streams borrow the characteristic. Disconnect takes exclusive
access, so callers must drop these handles first. Explicit disconnect is
idempotent and makes a session terminal.

Device handles from one adapter share a set of active connection leases keyed by
native device identity. Acquisition reserves the key before awaiting the native
connection, and success retains the lease until disconnect or wrapper drop.
Another attempt returns `Busy`. Subscription leases are keyed by native
characteristic identity, so rediscovered handles share ownership while repeated
UUIDs on distinct instances remain independent. Failed or cancelled acquisition
releases the lease. Native and mock backends use the same lease utility.

Remote disconnection and service-change errors are delegated to Bluest. No
automatic retry occurs; silently replaying writes could duplicate commands.
There is not yet a unified connection-event or service-change event API.

## Cancellation and OS differences

Dropping an established scan/notification stream uses Bluest's stream cleanup.
CLI scanning has a bounded deadline. Inspection waits for the device's first
matching advertisement up to a discovery timeout, then drops the scan stream
before connecting. Opening the adapter, connecting, service discovery, each read
and disconnect each have their own deadline (`--timeout`); there is no hidden
overall deadline. Discovery/read failures and timeouts still attempt cleanup.
`watch` races connection setup, discovery and subscribing against Ctrl-C, then
streams until Ctrl-C, its optional duration, a stream error or the stream's
end. It drops the subscription stream before an explicit disconnect, which is
bounded by `--timeout` and not itself interruptible. An interrupt during native
connection establishment has the same cancellation caveat as below. Inspection stores the discovered inventory before reading and
keeps completed values and per-characteristic errors. Cleanup errors are separate
report fields, not replacements for collected data. An incomplete report is
printed with a failing exit status.

Dropping a connection is **not** guaranteed to disconnect at the OS level.
Cancellation during native connection establishment is not yet guaranteed to
abort that OS operation. A production session manager must validate this with
hardware and implement cancellation/reconnection ownership before integration
into a long-lived app. Exclusive ownership is local to one adapter instance;
independent adapter instances and other applications are not coordinated.
Dropping a wrapper releases its software lease, not necessarily its OS connection.

Bluest documents that Linux disconnect can affect other applications using the
device, while Windows connections are OS-managed. The first hardware validation
target is macOS. Mock tests cannot establish any of these native behaviors.

## Writes and replay

CLI writes are sent once with an explicit mode and never retried, for the same
reason as above. A write timeout leaves the outcome unknown and says so.

Offline replay builds `bluevia-mock` devices from saved CLI output. The mock
crate stays runtime-independent: it accepts a per-characteristic notification
source, and the CLI supplies a Tokio-paced stream that reproduces recorded
offsets relative to subscription, then the recorded ending. Replayed devices
reflect what was observed, not device behavior: they do not react to writes,
so the CLI refuses `write` under `--replay`. A protocol engine that accepts
bytes and explicit time can consume the same captures directly.

## Multiple devices: byte links, sans-IO sessions, drivers

Decided after OnePlus/OPPO (OPO) support worked over GATT and Sony (RFCOMM) became
the next target. Before this, protocol flow lived in the CLI (`opo_link`,
`battery`, `anc`, `gestures`), each command chose its protocol itself, and only
GATT existed as a transport.

Layers, bottom up:

```
bluevia-cli            battery / noise / gestures / devices: speaks only features
bluevia-device         feature model, driver registry and detection, session runner
bluevia-opo, -sony …   protocol codecs and sans-IO sessions: bytes and time in, actions out
ByteLink               send bytes, receive byte chunks, close
GattLink · RfcommLink  a write + notify characteristic pair · a serial channel
bluevia-bluest, bluevia-iobluetooth (macOS RFCOMM), later Linux/Windows backends
```

- **ByteLink** (`bluevia-core`): `send`, `receive` (chunks split or joined
  arbitrarily, `None` when closed) and `close`. This refines the earlier rule
  that GATT must not pose as a serial socket: the GATT API stays as it is for
  `inspect`, `read`, `watch` and `exchange`. `GattLink` exists only for
  protocols that are themselves defined as a byte stream over either transport
  and reassemble their own frames. OPO is one: HeyMelody runs it over RFCOMM on
  Android and over a characteristic pair on iOS.
- **Sessions** (protocol crates): pure state machines with explicit time, as
  planned above. `request(request, now)`, `on_bytes(bytes, now)` and
  `on_time(now)` return actions: send bytes, wake at a time, or finish a request
  with a result. Opening handshakes, request/reply matching, read-back
  verification, acknowledgements and resends live here and are tested with
  captured bytes and simulated time, without hardware or a runtime.
- **Runner**: the only async glue. It feeds a session from a `ByteLink` and a
  clock and executes its actions. It moves into `bluevia-device` with the
  feature model.
- **Feature model and drivers** (`bluevia-device`): brand-independent requests
  and results (battery, noise mode, gestures, later equalizer). A driver detects
  devices from what is known without sending anything (name, GATT and SDP
  services, vendor/product ID) and opens the transport and session. Feature
  availability comes from the device itself (OPO's capability bitmap, Sony's
  support-function list), not from copied model catalogs.
- **Platform code** stays thin. `unsafe` is forbidden everywhere except in
  platform crates that need FFI (planned: `bluevia-iobluetooth` for RFCOMM on
  macOS); each `unsafe` block there carries a justification.

Migration, each step keeping hardware-verified frames byte for byte:

1. Done: `ByteLink` and `GattLink`; the OPO session moved out of the CLI into
   `bluevia-opo` as a sans-IO session.
2. Done: `bluevia-device` with the feature model, driver registry and runner;
   drivers for OPO and the standard Battery Service. Time comes from a
   caller-provided `Timer`, so the crate needs no async runtime; the CLI passes
   a Tokio timer. Drivers recognise devices by GATT services for now; profiles
   with SDP services and vendor/product IDs arrive with the RFCOMM transport.
3. In progress: `bluevia-iobluetooth` implements `ClassicAdapter` (paired devices,
   SDP channel lookup, RFCOMM channels as `ByteLink`) on one worker thread that
   owns all IOBluetooth objects and runs their run loop. Listing paired devices
   is verified on hardware; opening, writing and closing RFCOMM channels are not
   yet. Closing only ends a baseband connection that opening created.
4. In progress: `bluevia-sony` has the frame codec (markers, escaping, checksum),
   the acknowledgement rules (one message in flight, 750 ms resends, at most 10,
   duplicate detection) and a sans-IO session that connects (protocol request,
   model, firmware, support functions) and then reads the battery and reads or
   sets noise control in the layout the device reports. It follows PairFree's
   documented facts and is tested with constructed frames only; no Sony device has
   answered it yet. `bluevia-device` runs it through Classic drivers: a driver
   names its RFCOMM services, the entry points look them up by SDP, open the
   first one listed, run the request and close the channel; nothing is sent
   before a service is found. The feature model is brand-neutral (noise modes on,
   transparency, off; reported modes keep their raw bytes), and one runner drives
   every sans-IO session. The CLI sends `battery` and `anc` to the Classic path
   when the device ID is a paired device's Bluetooth address (macOS, native
   backend; CoreBluetooth IDs are UUIDs, so the two never collide).

   First runs on a WH-1000XM5 (2026-11-29, nothing sent in any of them): SDP
   lists Sony's set 2 service as "Serial HPC" on RFCOMM channel 9 (set 1 is not
   offered). `openRFCOMMChannelSync` fails with `kIOReturnError` on this macOS
   even for channel 11, which opens asynchronously, so `bluevia-iobluetooth`
   now opens asynchronously with a 12 s deadline. Channel 9 itself never
   completes an asynchronous open (no callback within 60 s), with the iPhone's
   Bluetooth off and after restarting the headphones. The cause is unknown;
   next: a PacketLogger trace of the channel 9 request.

The Classic transports follow the reviewed implementations: SDP service
selection, partial frames and model-specific startup sequences. RFCOMM backends
are added per platform when a device needs them: IOBluetooth on macOS, BlueR on
Linux, a native Windows adapter. iOS offers no access to the same Classic control
path.

## Live device handles: the base for a GUI

Decided 2026-11-29, before any GUI work. The layers above are already
GUI-neutral: the CLI only parses arguments and renders results, protocol logic
is sans-IO, features are brand-neutral, and no library crate depends on a
runtime. What a GUI needs and the libraries lack is a device that stays
connected and reports what changes.

Gaps today:

- **One-shot calls.** `battery`, `noise` and `gestures` connect, run one request
  and disconnect. A GUI keeps the connection and shows state continuously.
- **Device-initiated changes are dropped.** Sony sends a notification when the
  NC button is pressed, and OPO devices push battery updates; the sessions
  acknowledge or ignore them.
- **No state object.** Results are returned once; nothing holds the current
  battery, noise mode and settings, or signals a change.
- **Capabilities stay inside the sessions.** OPO's capability bitmap and Sony's
  support-function list decide what a device can do, but are not exposed, so a
  UI cannot decide which controls to show.
- **No per-device ordering.** Sessions run one request at a time; a UI issues
  actions concurrently.
- **Discovery lives in the CLI.** Merging BLE scan results, devices the OS holds
  and paired Classic devices is in `bluevia-cli`'s `commands.rs`.

Design:

- **Sessions report changes.** Besides `Done`, a session action can carry a
  state report: a reply or notification the device sent on its own (Sony
  `..NTFY..`, OPO pushes), parsed into the feature model. Each protocol's codec
  stays responsible for parsing; tests stay byte-exact with simulated time.
- **`DeviceHandle` in `bluevia-device`.** Opening a device returns a handle and a
  driver future. The future owns the link and the session, executes requests in
  order and folds every reply and report into the state; the caller spawns it
  on any runtime, so the crate stays runtime-free. The handle is cheap to clone
  and sends requests to the driver future (read, set, refresh) without holding
  any Bluetooth object.
- **State and events.** `DeviceState` holds the connection status, capabilities
  and the last known value of each feature, each marked with where it came from
  (reply, notification, read-back) and when. The handle gives a snapshot and a
  subscription that yields a new snapshot or change after every update, so a
  slow UI only ever sees the latest state.
- **Capabilities.** Drivers turn the device's own answer into a brand-neutral
  `Capabilities` (which features, which noise modes, which battery parts). No
  model catalogs, as decided above.
- **Writes keep their rules.** A set still succeeds only when the device reports
  the requested value (reply, notification or read-back), and every write stays
  a deliberate user action; a GUI control does not retry by itself.
- **Connection lifecycle.** The handle distinguishes connections bluevia opened
  from ones the OS holds for audio; closing only ends what bluevia opened. A link
  that drops ends the driver future with a reason; reconnecting is the caller's
  policy (a GUI reconnects when the OS reports the device again; the CLI does
  not).
- **Discovery service.** One library call lists devices across BLE scanning,
  OS-held connections and paired Classic devices, with the driver that would
  serve each. The CLI's `scan` and `paired` become thin renderings of it.
- **Bindings.** A `bluevia-ffi` crate exposes a small, stable API through UniFFI:
  list devices, open a handle, read the state, subscribe, set a feature. It owns
  a Tokio runtime and the timer; the libraries below stay runtime-free.
- **GUI.** For macOS, a SwiftUI menu-bar app on top of `bluevia-ffi`, in its own
  directory or repository; a bundled app also gets its own Bluetooth permission.

Steps, each keeping the CLI and all tests working:

1. Done: sessions emit state reports (`Action::Report`) for what the device
   sends on its own, and the runner passes them to a callback as a
   brand-neutral `feature::Report`; the one-shot paths drop them. OPO: command
   `0x0204`, subtype `01` battery (the reply's records without the status byte)
   and `03` noise mode (`03 01 01 MODE`), observed in HeyMelody traffic with Nord
   Buds 4; other subtypes are ignored (`06` carries the phone's name). Sony:
   battery (`13`, `25`) and noise (`69`) notifications once the protocol reply
   said the table set; replies are not reports.
2. Done: `DeviceState` (connection, driver, `Capabilities`, battery, noise and
   gestures, each `Observed` with its origin and time), `Subscription` (always
   the newest snapshot, `None` after the closed state) and `DeviceHandle` from
   `open_gatt` or `open_classic` with its driver future. The runner's
   `Machine` (one per protocol, brand-neutral `Query` and `Answer`) is driven
   by `serve` for a handle, reading between requests so device messages are
   acknowledged and reported at once, and by `run` for one query. Deviation
   from the plan: the one-shot `battery`, `noise` and `gestures` call `run` on
   the same machines instead of opening a handle, which avoids spawning a
   driver future for one request. Sony's capabilities and model name come from
   its support-function list; OPO's from the GATT services, since the meaning
   of its capability bits is not known. `bluevia monitor` shows the live state
   (text or NDJSON); verified with the mock, a scripted OPO connection and a
   scripted Sony headphone, and on OnePlus Nord Buds 4 (2026-11-29): over the
   identity macOS holds, battery and noise were read in 0.6 s, and each
   press-and-hold arrived as a noise report (`0x0204` subtype `03`), sent twice
   by the buds about 1 ms apart; `monitor` shows a change once, ignoring
   arrival times. Another advertised identity of the same buds connected but
   never answered.
3. Done: `bluevia_device::discovery` holds scanning, finding a device (OS-held
   first, then advertisements), the OS-held lookup services, merging held
   devices into scan results, the name filter, paired Classic devices, and
   `list` for one overview of both. It uses the caller's `Timer`, connects to
   nothing and sends nothing. The CLI's `scan`, `paired` and device lookup are
   thin calls into it.
4. Done: `bluevia-ffi` with UniFFI 0.33 (proc macros, no UDL): `Bluevia`
   (`native`, `mock`, `list_devices`, `open`), `Device` (`state`, `battery`,
   `noise`, `gestures`, `subscribe`, `close`), the foreign `StateListener`
   trait, records and enums for state, values and errors. It owns a Tokio
   runtime; async calls run there and are awaited from any executor. UniFFI's
   generated scaffolding uses `unsafe`, so the crate sets its own lints instead
   of the workspace's `forbid`; bluevia's code in it has none. `Bluevia.mock()`
   has no Classic adapter, so tests never touch the machine's Bluetooth.
   Verified by a Rust test of the exported API and a Swift program linked
   against the static library, both on the mock; `make bindings` generates
   the Swift files.
5. Done (first version): `apps/macos`, BlueBud (named Bluevia until 2026-11-30;
   the CLI and libraries keep `bluevia`), a SwiftUI `MenuBarExtra` app built with
   SwiftPM and `build.sh` (no Xcode project). It lists devices, opens
   several at once, shows battery and noise mode live, and switches noise mode
   on the user's choice; `--mock` uses the demo devices. It uses
   `ObservableObject` rather than the `@Observable` macro, so it builds without
   macro plugins. Hardware checks now cover Nord Buds 4, Enco Air4, and
   WH-1000XM5. macOS CI builds the app and runs Swift tests with synthetic data.
   Release tooling packages an Apple Silicon app with licenses and generates
   the `bluebud` Homebrew cask; signing is ad hoc until notarization is set up.

## Device manager: which connections to keep (2027-01-01)

`bluevia-device::manager` decides which devices are open: automatic opening of
remembered devices, retries, the change from BLE to Classic when BLE stays
silent, and one session per logical device. It performs no I/O. Callers pass in
listings, link events and the time, and carry out the returned actions, so each
rule is tested without a runtime or waiting. This is the caller's reconnection
policy mentioned under "Connection lifecycle".

`DeviceManager` in `bluevia-ffi` carries the actions out, takes the first
readings and refreshes batteries that a driver marks as not reported by the
device (`battery_needs_polling`). The app calls `poll` regularly and after
system events, shows the `overview` and stores the preferences. The CLI does not
use the manager; its commands open one device and end.

The app contains no brand checks. Drivers report features, and
`bluevia-device::profiles` tells headphones from earbuds.

`bluevia-mock::SimulatedEarbuds` answers the OPO protocol and can drop its link,
hold back replies, leave and report changes on its own. `Bluevia.simulator()`
exposes it to Swift tests. It reproduces documented frames, not real timing.

## Next milestones

1. Finish the migration above, then add Sony over RFCOMM on macOS.
2. Use devices the OS already holds (headphones connected for audio) from every
   command, and verify which protocols answer over such connections.
3. Live device handles, then UniFFI bindings and a macOS menu-bar app (see
   "Live device handles: the base for a GUI").
4. Validate Linux/Windows, then Kotlin bindings.

## Logical devices and endpoint identity (2026-12-01)

`bluevia-device::identity` resolves backend-local endpoints into logical groups
without I/O. Endpoint keys include transport; group IDs anchor on endpoint keys,
not names or product IDs. Raw scan/paired APIs remain available. A new CLI
`devices` command and the UniFFI `group_devices` function share this resolver.
Swift presents its result rather than implementing alias or transport rules.

`bluevia-device::profiles` owns the current identity hints and control transport
preferences. Alias matching requires a supported Classic driver, a known family
rule and uniqueness in both directions. Sony LE aliases prefer Classic controls;
Enco Air4 prefers Classic and Nord Buds 4 retains the connected BLE preference.
Two same-named devices, unknown aliases and ambiguous profile matches stay
separate. These hints do not establish a cryptographically verified unit identity.

BlueBud stores opaque endpoint associations and working preferences locally after
a remembered group answers successfully. Stable endpoint links survive renames;
conflicting associations are rejected by the resolver. Old name-based auto-open
preferences are not migrated by name, so users must enable auto-open once using
the new endpoint-based group IDs. The CLI accepts no such implicit app-specific
preferences and currently groups discovery evidence only.

Tests cover same-name units, alias ambiguity, driver evidence, endpoint-key
transport scope, profile preferences, missing endpoints, renames and conflicting
associations, plus the Swift binding/storage round trip and mock CLI output.
No cross-transport identity probes or private macOS APIs were added.
