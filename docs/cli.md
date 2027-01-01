# CLI reference

[Back to README](../README.md)

## Logical device listing

```sh
bluevia devices --duration 5s
bluevia --format json devices
bluevia --mock devices --duration 1ms
```

This combines BLE discovery with supported paired Classic devices and applies
profile-specific, unambiguous alias hints. Equal names alone do not merge
endpoints. JSON includes each logical group's `id`, `primary_key`, and `entries`.
Feature commands still take a raw endpoint `id` from `entries`, not the group ID.
The command does not open control connections or send vendor commands. BlueBud
uses the same Rust resolver, with additional associations saved in its local
preferences; those preferences are not read by the CLI. Raw `scan` and `paired`
output is unchanged.

On macOS, a paired Classic device with a cached Audio Sink, Handsfree or
Headset service can use the read-only `headset` driver. Sony and OPO service
matches take priority. The device name is not used to identify this fallback.
The X08 driver identifier changes from `x08` to `headset`. The battery protocol
identifier remains `headset_battery`.

Connect the headset in macOS first. Use the address from its Classic entry.

```sh
bluevia --format json devices | jq '.groups[].entries[] | select(.driver == "headset")'
bluevia battery 00-00-5e-00-53-01
bluevia monitor 00-00-5e-00-53-01 --duration 30s
```

The monitor polls the OS cache every five seconds. The hardware may update
less frequently. A missing battery reading does not imply a disconnected
headset. In JSON, check `known` before using a component percentage.

## Command examples

```sh
bluevia --mock scan
bluevia --mock inspect mock:battery --read-all
bluevia --mock watch mock:battery --service 180f --characteristic 2a19
bluevia help inspect

# Real Bluetooth: scan first, then use an exact device ID from its output.
mkdir -p captures
bluevia scan --duration 5s --name UGREEN
bluevia inspect '<device-id>' --discovery-timeout 10s

# One characteristic; UUIDs accept 16/32-bit shorthand.
bluevia read '<device-id>' --service 180f --characteristic 2a19

# Stream notifications until Ctrl-C (or --duration), one JSON event per line.
bluevia --format ndjson watch '<device-id>' \
    --service 180f --characteristic 2a19 > captures/battery.ndjson

# Write once, never retried. --mode is required and must match the characteristic.
bluevia write '<device-id>' --service <uuid> --characteristic <uuid> \
    --hex '01 02 ff' --mode with-response

# Battery levels: OPO protocol (some OnePlus/OPPO earbuds) or Battery Service 180f.
bluevia battery '<device-id>'

# Noise control (OPO protocol): show, or set and confirm by reading back.
bluevia anc '<device-id>'
bluevia anc '<device-id>' transparency

# Keep a device connected and show battery and noise mode as they change,
# including changes the device reports on its own (Ctrl-C to stop).
bluevia monitor '<device-id>'

# Classic Bluetooth devices paired with this Mac (asks the OS only).
bluevia paired

# Sony headphones over RFCOMM (macOS): a paired device's address as the ID.
# Experimental: WH-1000XM5 connection is blocked; see GitHub issue #1.
bluevia battery 00-00-5e-00-53-01
bluevia anc 00-00-5e-00-53-01

# Soundcore Life Q30 on macOS. Use the address from bluevia paired.
bluevia anc '<paired-address>'
bluevia anc '<paired-address>' transparency

# Tap-gesture assignments per bud and context (read only).
bluevia gestures '<device-id>'

# Several steps on ONE connection (handshakes need this): preview, then run.
bluevia exchange '<device-id>' --script captures/hello.txt --dry-run
bluevia --format ndjson exchange '<device-id>' --script captures/hello.txt

# Read every readable characteristic and save a JSON report locally.
bluevia --format json inspect '<device-id>' --read-all > captures/device.json
```

Output is readable text by default; `--format json` prints JSON with
`schema_version: 3` and an explicit `mock` or `bluest` backend. Byte values are
arrays of integers in JSON and hex in text. Scan reports deduplicate by device
ID and retain the last advertisement in the time window. `--service` accepts a
full UUID or 16/32-bit shorthand such as `180f`, can repeat, and matches any
listed advertised service. `--name` filters by a case-insensitive substring and
never selects a device; commands that connect take an exact device ID.

```sh
bluevia scan --service 180f
```

Durations need a unit (`500ms`, `5s`, `1m`, max `5m`). `scan --duration` is the
scan window (default 5s). `inspect --discovery-timeout` bounds the wait for the
device to advertise (default 5s); scanning stops as soon as the ID matches.
`--timeout` (default 10s) applies separately to each Bluetooth operation:
opening the adapter, connecting, service discovery, each read and disconnect.

`read` and `watch` address a characteristic by `--service` and
`--characteristic`. UUIDs are types, not instances: when the pair matches more
than one characteristic on the device the command fails with code `ambiguous`
rather than picking one. `watch` accepts `--format text|ndjson` (the other
commands `text|json`); values go to stdout and status messages to stderr. Its
NDJSON stream is a `start` event (device, UUIDs, properties), one
`notification` event per value (`timestamp` in RFC 3339 UTC, `elapsed_ms` since
subscribing, `value`), and an `end` event whose `reason` is `interrupted`,
`duration`, `stream_ended` or `failed`. Ctrl-C, an elapsed `--duration` (up to
24h) and a stream the device ends cleanly exit 0; the subscription is dropped
and the device disconnected before exiting in every case.

`write` takes `--hex` (1 to 512 bytes, as `01 02 ff`, `0102ff`, `01:02:ff` or
`0x0102ff`) and a required `--mode with-response|without-response`; it fails
with `unsupported` when the characteristic lacks that mode. The write is sent
once. Success means GATT-level acceptance (`acknowledged: true` in JSON) or
hand-off to the Bluetooth stack (`acknowledged: false`), not that the device
acted on it; read back or watch to verify. A timed-out write has an unknown
outcome. Mock mode adds a writable scratch characteristic
(`b1e0a000-0000-4000-8000-000000000001` / `...0002`) next to the battery.

`exchange` runs a script over a single connection: `subscribe SERVICE
CHARACTERISTIC` lines first, then `write MODE SERVICE CHARACTERISTIC HEX...` and
`wait DURATION` steps; `#` starts a comment. Every target is resolved and
checked before anything is subscribed or written, so an invalid script sends
nothing; `--dry-run` prints the exact bytes without connecting. Writes are sent
once; the exchange stops at the first failed write, stream error or Ctrl-C and
disconnects. Notifications from all subscriptions are recorded throughout,
including during waits; end with a `wait` to collect late replies. Output is
text (`>` writes, `<` notifications) or NDJSON (`start`, `write`,
`notification`, `end` events with `"kind": "exchange"`). Exchange captures are
not replayable yet, and `exchange` is refused under `--replay`.

Exit status: 0 success, 1 operation failed, 2 usage error, 3 partial result
(data was printed but a read, discovery or disconnect failed).
With `--format json`, failures also print `{"schema_version", "backend",
"error": {"code", "message"}}` on stdout; usage errors use code `usage`. A
readable message always goes to stderr.

Mock mode uses a synthetic battery sensor with a scratch characteristic. It is not a simulated UGREEN device.
To build the CLI without OS Bluetooth dependencies:

```sh
cargo run -p bluevia-cli --no-default-features -- --mock scan
```

## Offline replay

`--replay FILE` (repeatable, instead of `--mock` or Bluetooth) serves devices
recorded in earlier bluevia output, so `scan`, `inspect`, `read` and `watch` can
be developed against captures without hardware. Nothing is sent anywhere, so
`write` is refused. Accepted files, all `schema_version: 3`:

| File | Provides |
| --- | --- |
| `inspect --format json` | Device, full GATT inventory, values read with `--read-all` |
| `read --format json` | One characteristic value |
| `watch --format ndjson` | Notifications at their recorded offsets from subscribing |

Files are merged per device ID in any order; a read result or capture for a
characteristic the inventory lacks adds it. Reads of a characteristic with no
recorded value fail with `not_found`. After the last notification, a replayed
stream ends if the capture ended with `stream_ended`, fails with the recorded
error if it ended with `failed`, and otherwise (Ctrl-C, `--duration`, a cut-off
file) stays open until Ctrl-C or `--duration`, like the device did.

```sh
cargo run -p bluevia-cli -- --replay captures/device.json \
    --replay captures/battery.ndjson watch '<device-id>' --service 180f --characteristic 2a19
```


## Diagnostics

```sh
bluevia diagnose
bluevia --format json diagnose '<endpoint-id>'
bluevia diagnose '<endpoint-id>' --export bluevia-report.json
bluevia diagnose '<ble-endpoint-id>' --inspect
```

Use `bluevia devices` to find a local endpoint ID. Without an ID the native
preview covers connected endpoints. Export requires one endpoint and a new
file path. The command never uploads a report.

The default scan does not open a control session. With an explicit BLE ID,
`--inspect` connects to enumerate GATT metadata and disconnects. The report
includes counts and known protocol hints. It omits characteristic values,
custom UUIDs, raw endpoint IDs and personal names.

A public model appears only on an exact catalog match. Catalog tests describe
previous results for that platform and transport. Firmware in those results
belongs to the earlier test. A null observation means unknown. Review the JSON
before sharing it via the [contribution forms](../CONTRIBUTING.md).
