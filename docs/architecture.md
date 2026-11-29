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

## Classic Bluetooth is a separate next step

The reviewed Sony, OPPO and SoundPEATS implementations demonstrate RFCOMM byte
streams, SDP service selection, partial frames and model-specific startup
sequences. GATT characteristics must not be presented as a fake serial socket.
Add a separate byte-stream transport when a concrete first device requires it:
IOBluetooth on macOS, BlueR on Linux, and a native Windows adapter. Do not create
empty platform crates or promise iOS access to the same Classic control path.

## Next milestones

1. Run the inspector on a real device, record model/firmware and available GATT
   services, and check permission, timeout, disconnect and subscription cleanup.
2. Identify the EchoBuds Plus control transport from device evidence. Gadgetbridge's
   HiTune Max 5c implementation is a lead for another model, not compatibility proof.
3. Add notification inspection and capture/replay fixtures with provenance.
4. Implement one independently tested device protocol outside `bluevia-core`.
5. Validate Linux/Windows, then add app lifecycle and UniFFI bindings for Swift/Kotlin.
