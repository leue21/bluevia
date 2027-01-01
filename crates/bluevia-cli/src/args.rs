//! Command-line parsing and help text. No I/O.

use bluevia_core::{DeviceId, ScanFilter, Uuid, WriteMode};
use bluevia_device::feature::NoiseMode;
use std::{path::PathBuf, time::Duration};

const MAX_OPERATION: Duration = Duration::from_secs(300);
const MAX_WATCH: Duration = Duration::from_secs(24 * 3600);
const DEFAULT_DISCOVERY: Duration = Duration::from_secs(5);
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// ATT's maximum attribute value length.
pub const MAX_WRITE_BYTES: usize = 512;
/// Bluetooth Base UUID: 0000xxxx-0000-1000-8000-00805f9b34fb.
pub const BLUETOOTH_BASE: u128 = 0x0000_0000_0000_1000_8000_0080_5f9b_34fb;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
    Ndjson,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    General,
    Devices,
    Diagnose,
    Scan,
    Inspect,
    Read,
    Watch,
    Write,
    Exchange,
    Battery,
    Anc,
    Gestures,
    Paired,
    Monitor,
}

/// A characteristic addressed by type. Matches must be unique on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub service: Uuid,
    pub characteristic: Uuid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub discovery_timeout: Duration,
    pub timeout: Duration,
}

#[derive(Debug)]
pub enum Command {
    Diagnose {
        id: Option<DeviceId>,
        duration: Duration,
        timeout: Duration,
        export: Option<PathBuf>,
        inspect: bool,
    },
    Devices {
        duration: Duration,
        timeout: Duration,
    },
    Scan {
        filter: ScanFilter,
        name: Option<String>,
        duration: Duration,
        timeout: Duration,
    },
    Inspect {
        id: DeviceId,
        session: Session,
        read_all: bool,
    },
    Read {
        id: DeviceId,
        target: Target,
        session: Session,
    },
    Watch {
        id: DeviceId,
        target: Target,
        session: Session,
        duration: Option<Duration>,
    },
    Write {
        id: DeviceId,
        target: Target,
        session: Session,
        value: Vec<u8>,
        mode: WriteMode,
    },
    Exchange {
        id: DeviceId,
        session: Session,
        script: PathBuf,
        dry_run: bool,
    },
    Battery {
        id: DeviceId,
        session: Session,
    },
    Anc {
        id: DeviceId,
        session: Session,
        /// `None` reads the mode without changing it.
        mode: Option<NoiseMode>,
    },
    Gestures {
        id: DeviceId,
        session: Session,
    },
    Paired {
        timeout: Duration,
    },
    Monitor {
        id: DeviceId,
        session: Session,
        duration: Option<Duration>,
    },
}

/// Where devices come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Native,
    Mock,
    /// Saved bluevia output, applied together; see `crate::replay`.
    Replay(Vec<PathBuf>),
}

#[derive(Debug)]
pub struct Options {
    pub command: Command,
    pub source: Source,
    pub format: Format,
}

#[derive(Debug)]
pub enum Parsed {
    Help(Topic),
    Run(Options),
}

#[derive(Debug, PartialEq)]
pub struct UsageError {
    pub message: String,
    pub topic: Topic,
}

impl Topic {
    pub fn help_command(self) -> &'static str {
        match self {
            Self::General => "bluevia help",
            Self::Devices => "bluevia help devices",
            Self::Diagnose => "bluevia help diagnose",
            Self::Scan => "bluevia help scan",
            Self::Inspect => "bluevia help inspect",
            Self::Read => "bluevia help read",
            Self::Watch => "bluevia help watch",
            Self::Write => "bluevia help write",
            Self::Exchange => "bluevia help exchange",
            Self::Battery => "bluevia help battery",
            Self::Anc => "bluevia help anc",
            Self::Gestures => "bluevia help gestures",
            Self::Paired => "bluevia help paired",
            Self::Monitor => "bluevia help monitor",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Self::General => HELP,
            Self::Devices => DEVICES_HELP,
            Self::Diagnose => DIAGNOSE_HELP,
            Self::Scan => SCAN_HELP,
            Self::Inspect => INSPECT_HELP,
            Self::Read => READ_HELP,
            Self::Watch => WATCH_HELP,
            Self::Write => WRITE_HELP,
            Self::Exchange => EXCHANGE_HELP,
            Self::Battery => BATTERY_HELP,
            Self::Anc => ANC_HELP,
            Self::Gestures => GESTURES_HELP,
            Self::Paired => PAIRED_HELP,
            Self::Monitor => MONITOR_HELP,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::General => "bluevia",
            Self::Devices => "devices",
            Self::Diagnose => "diagnose",
            Self::Scan => "scan",
            Self::Inspect => "inspect",
            Self::Read => "read",
            Self::Watch => "watch",
            Self::Write => "write",
            Self::Exchange => "exchange",
            Self::Battery => "battery",
            Self::Anc => "anc",
            Self::Gestures => "gestures",
            Self::Paired => "paired",
            Self::Monitor => "monitor",
        }
    }

    fn from_command(name: &str) -> Option<Self> {
        match name {
            "devices" => Some(Self::Devices),
            "diagnose" => Some(Self::Diagnose),
            "scan" => Some(Self::Scan),
            "inspect" => Some(Self::Inspect),
            "read" => Some(Self::Read),
            "watch" => Some(Self::Watch),
            "write" => Some(Self::Write),
            "exchange" => Some(Self::Exchange),
            "battery" => Some(Self::Battery),
            "anc" => Some(Self::Anc),
            "gestures" => Some(Self::Gestures),
            "paired" => Some(Self::Paired),
            "monitor" => Some(Self::Monitor),
            _ => None,
        }
    }

    /// Command-specific options this command accepts.
    fn accepts(self, flag: &str) -> bool {
        const SESSION: [&str; 2] = ["--discovery-timeout", "--timeout"];
        match self {
            Self::Diagnose => matches!(flag, "--duration" | "--timeout" | "--export" | "--inspect"),
            Self::Devices => matches!(flag, "--duration" | "--timeout"),
            Self::Scan => matches!(flag, "--duration" | "--service" | "--name" | "--timeout"),
            Self::Inspect => SESSION.contains(&flag) || flag == "--read-all",
            Self::Read => {
                SESSION.contains(&flag) || matches!(flag, "--service" | "--characteristic")
            }
            Self::Watch => {
                SESSION.contains(&flag)
                    || matches!(flag, "--service" | "--characteristic" | "--duration")
            }
            Self::Write => {
                SESSION.contains(&flag)
                    || matches!(flag, "--service" | "--characteristic" | "--hex" | "--mode")
            }
            Self::Exchange => SESSION.contains(&flag) || matches!(flag, "--script" | "--dry-run"),
            Self::Battery | Self::Anc | Self::Gestures => SESSION.contains(&flag),
            Self::Paired => flag == "--timeout",
            Self::Monitor => SESSION.contains(&flag) || flag == "--duration",
            Self::General => false,
        }
    }

    fn accepts_format(self, format: Format) -> bool {
        match self {
            Self::Watch | Self::Exchange | Self::Monitor => format != Format::Json,
            _ => format != Format::Ndjson,
        }
    }
}

const HELP: &str = "\
Bluevia BLE inspector

Usage: bluevia [--mock] [--format text|json|ndjson] <command> [options]

Commands:
  diagnose   Preview or export a privacy-filtered compatibility report
  devices    List logical devices across BLE and Classic Bluetooth
  scan       List advertising BLE devices
  inspect    Connect to one device and list its GATT services
  read       Read one characteristic
  watch      Stream notifications from one characteristic
  write      Write bytes to one characteristic
  exchange   Run a scripted subscribe/write sequence over one connection
  battery    Show battery levels (OPO, Sony, headset or Battery Service)
  anc        Read noise status or set supported OPO and Sony modes
  gestures   Show tap-gesture assignments (OPO protocol)
  paired     List Classic Bluetooth devices paired with this computer (macOS)
  monitor    Keep a device connected and show its state as it changes
  help       Show help for a command

Global options:
  --mock                      Use synthetic devices; never accesses Bluetooth
  --replay FILE               Serve devices recorded in saved bluevia output
                              instead of Bluetooth. May repeat. Accepts
                              inspect/read --format json and watch --format
                              ndjson output. write is unavailable.
  --format text|json|ndjson   Output format (default: text). watch supports
                              text and ndjson; the others text and json.
  -h, --help                  Show help

Run 'bluevia help <command>' for command options and examples.

Exit status:
  0  success
  1  operation failed
  2  usage error
  3  partial result: data was printed, but a read, service discovery or
     disconnect failed

With --format json, failures print {\"schema_version\", \"backend\", \"error\":
{\"code\", \"message\"}} on stdout. A readable message always goes to stderr.
";

const DIAGNOSE_HELP: &str =
    "Usage: bluevia diagnose [DEVICE_ID] [--inspect] [--export FILE] [--duration D] [--timeout D]

Show connected endpoints or select one raw endpoint ID from bluevia devices.
An explicit ID may also select a paired or nearby device. By default, discovery
does not connect. --inspect connects to one BLE device for GATT metadata and
disconnects. No characteristic values are read or written. No uploads. --duration bounds scanning (default 5s). Reports omit raw
names, identifiers and payloads. Only exact public catalog names are included.
Catalog results are prior observations, not test results for this unit.
--export creates a new JSON file for a single endpoint. Review before sharing.

Examples:
  bluevia diagnose
  bluevia --mock diagnose mock:battery --export report.json
";

const DEVICES_HELP: &str = "Usage: bluevia devices [--duration D] [--timeout D]

List logical devices with their BLE and supported Classic endpoints. Uses the same
profile alias rules as BlueBud; equal names alone do not merge devices. No
connections or vendor commands. --duration bounds BLE scanning (default 5s).
Use --format json to inspect groups and their primary_key. Commands such as
battery still take a raw endpoint ID from the group's entries. Saved BlueBud
associations are local to the app; this command uses discovery evidence only.
";

const SCAN_HELP: &str = "\
Usage: bluevia scan [--duration D] [--service UUID]... [--name TEXT] [--timeout D]

Listen for advertisements for the whole duration and print each device once.
The last advertisement seen for a device wins.

Options:
  --duration D     How long to scan (default 5s, max 5m)
  --service UUID   Only devices advertising this service. May repeat; any
                   listed service matches. Accepts shorthand such as 180f.
  --name TEXT      Only devices whose name contains TEXT, ignoring case.
                   Filters output only; it never selects a device.
  --timeout D      Deadline for opening the Bluetooth adapter (default 10s)

Durations need a unit: 500ms, 5s, 1m.

Examples:
  bluevia scan
  bluevia scan --duration 10s --name UGREEN
  bluevia scan --service 180f --format json
";

const INSPECT_HELP: &str = "\
Usage: bluevia inspect DEVICE_ID [--discovery-timeout D] [--timeout D] [--read-all]

Scan until DEVICE_ID advertises, connect, list GATT services and
characteristics, then disconnect. DEVICE_ID must match a 'bluevia scan' ID
exactly; scanning stops as soon as it is seen.

Options:
  --discovery-timeout D  How long to wait for the device to advertise
                         (default 5s, max 5m)
  --timeout D            Deadline for each Bluetooth operation on its own:
                         opening the adapter, connecting, service discovery,
                         each read and disconnect (default 10s, max 5m)
  --read-all             Read every readable characteristic

A failed read does not stop the others. When a read, service discovery or
disconnect fails, the collected data is still printed and the exit status is 3.

Durations need a unit: 500ms, 5s, 1m.

Examples:
  bluevia inspect '<device-id>'
  bluevia inspect '<device-id>' --read-all --timeout 20s
  bluevia --format json inspect '<device-id>' --read-all > captures/device.json
";

const READ_HELP: &str = "\
Usage: bluevia read DEVICE_ID --service UUID --characteristic UUID
                    [--discovery-timeout D] [--timeout D]

Connect, read one characteristic, then disconnect.

Options:
  --service UUID         Service containing the characteristic (required)
  --characteristic UUID  Characteristic to read (required)
  --discovery-timeout D  How long to wait for the device to advertise
                         (default 5s, max 5m)
  --timeout D            Deadline for each Bluetooth operation on its own
                         (default 10s, max 5m)

UUIDs accept 16/32-bit shorthand such as 180f. UUIDs name types, not
instances: if the pair matches more than one characteristic on the device,
the command fails with an 'ambiguous' error instead of picking one. If the
value was read but disconnect failed, the exit status is 3.

Examples:
  bluevia read '<device-id>' --service 180f --characteristic 2a19
  bluevia --format json read '<device-id>' --service 180f --characteristic 2a19
";

const WATCH_HELP: &str = "\
Usage: bluevia watch DEVICE_ID --service UUID --characteristic UUID
                     [--duration D] [--discovery-timeout D] [--timeout D]

Subscribe to notifications or indications from one characteristic and print
each value as it arrives. Stops on Ctrl-C, when --duration runs out, or when
the device ends the stream; then unsubscribes and disconnects before exiting.

Options:
  --service UUID         Service containing the characteristic (required)
  --characteristic UUID  Characteristic to watch (required)
  --duration D           Stop after this long, counted from subscribing
                         (default: until Ctrl-C, max 24h)
  --discovery-timeout D  How long to wait for the device to advertise
                         (default 5s, max 5m)
  --timeout D            Deadline for connecting, discovery, subscribing and
                         disconnect, each on its own (default 10s, max 5m)

Values go to stdout; status messages go to stderr. With --format ndjson each
line is one JSON event: a 'start' event, one 'notification' event per value
(with an RFC 3339 UTC timestamp and milliseconds since subscribing), and a
final 'end' event with the reason: interrupted, duration, stream_ended,
or failed. Ctrl-C, an elapsed --duration and a stream the device ends cleanly
exit 0; a disconnect failure afterwards exits 3.

Durations need a unit: 500ms, 5s, 1m, 2h.

Examples:
  bluevia watch '<device-id>' --service 180f --characteristic 2a19
  bluevia --format ndjson watch '<device-id>' --service 180f \\
      --characteristic 2a19 --duration 10m > captures/battery.ndjson
";

const WRITE_HELP: &str = "\
Usage: bluevia write DEVICE_ID --service UUID --characteristic UUID
                     --hex BYTES --mode with-response|without-response
                     [--discovery-timeout D] [--timeout D]

Connect, write one value to one characteristic, then disconnect. The write is
sent exactly once and never retried.

Options:
  --service UUID         Service containing the characteristic (required)
  --characteristic UUID  Characteristic to write (required)
  --hex BYTES            Value as hex, 1 to 512 bytes: '01 02 ff', '0102ff',
                         '01:02:ff' or '0x0102ff' (required)
  --mode MODE            with-response: the device acknowledges receipt.
                         without-response: no acknowledgement at all.
                         Required; the characteristic must support it.
  --discovery-timeout D  How long to wait for the device to advertise
                         (default 5s, max 5m)
  --timeout D            Deadline for each Bluetooth operation on its own
                         (default 10s, max 5m)

A successful write only means the bytes were accepted at the GATT level
(with-response) or handed to the Bluetooth stack (without-response). It does
not confirm that the device acted on them; read the value back or watch for a
reply to verify. If a write times out, whether the device applied it is
unknown. If the write succeeded but disconnect failed, the exit status is 3.

Examples:
  bluevia write '<device-id>' --service <uuid> --characteristic <uuid> \\
      --hex '01 02 ff' --mode with-response
  bluevia --format json write '<device-id>' --service <uuid> \\
      --characteristic <uuid> --hex 00 --mode without-response
";

const PAIRED_HELP: &str = "\
Usage: bluevia paired [--timeout D]

List the Classic Bluetooth (BR/EDR) devices paired with this computer: address,
name and whether the OS is connected to each right now. Asks the OS only;
nothing is sent to any device. Classic devices are the ones reached over RFCOMM
serial channels (for example Sony headphones). macOS only for now; unavailable
with --mock and --replay.

Examples:
  bluevia paired
  bluevia --format json paired
";

const MONITOR_HELP: &str = "\
Usage: bluevia monitor DEVICE_ID [--duration D] [--discovery-timeout D] [--timeout D]

Keep one connection open and show the device's state as it changes: the
connection, the driver and what the device can do, the battery levels and the
noise-control mode, each marked with whether it came from a reply or from a
report the device sent on its own (an NC button press, a battery update).

At the start it sends the same read-only queries as `battery` and `anc` without
a mode, once; it changes no settings. Features the device does not offer are
shown as notes. Ends on Ctrl-C, after --duration (up to 24h) or when the link
closes, and closes what it opened. With a paired device's Bluetooth address as
DEVICE_ID (macOS), it uses the Classic path. Generic headsets poll the OS every five
seconds. Unavailable with
--replay. --format text or ndjson; ndjson emits start, state, note and end
events.

Examples:
  bluevia monitor '<device-id>'
  bluevia --format ndjson monitor '<device-id>' --duration 10m
";

const GESTURES_HELP: &str = "\
Usage: bluevia gestures DEVICE_ID [--discovery-timeout D] [--timeout D]

Show which action each tap gesture triggers, per bud and per context (not in a
call, in a call). Read only: over one connection it sends the capability query and one gesture
query, and changes nothing. Needs the OPO protocol (service
0000079a-d102-11e1-9b23-00025b00a5a5); names match HeyMelody for OnePlus Nord
Buds 4. Codes without a known name are shown as raw bytes. Unavailable with
--replay.

Examples:
  bluevia gestures '<device-id>'
  bluevia --format json gestures '<device-id>'
";

const ANC_HELP: &str = "\
Usage: bluevia anc DEVICE_ID [on|off|transparency] [--discovery-timeout D] [--timeout D]

Without a mode, show the current noise-control mode. With a mode, set it and
confirm it by reading it back. The Soundcore Life Q30 supports all three modes
on macOS. Other listed Soundcore models support experimental reads only.

Some OnePlus and OPPO earbuds, including OnePlus Nord Buds 4, use the OPO
service 0000079a-d102-11e1-9b23-00025b00a5a5. No pairing or token is needed there.

Over one connection: the capability query, then a mode query. Setting sends one set command
only if the mode differs, waits 1s and queries again (once more after 2s if the
buds do not report the new mode yet). Success requires the buds to report the
requested mode; an acknowledgement alone is not enough. Frames are never
repeated otherwise. Unavailable with --replay.

Modes: on (noise cancelling), transparency, off.

Sony (macOS): with a paired device's Bluetooth address as DEVICE_ID (see
bluevia paired), bluevia opens Sony's RFCOMM service (table set 2, else 1),
connects (protocol, model, firmware and support-function queries) and reads
the noise-control type the device lists; transparency is Sony's ambient sound.
Setting writes the device's own last-reported layout with only the mode bytes
changed, sent once and resent only when unacknowledged (every 750ms, at most
10 times), then requires the device to report the requested mode, by
notification or a read-back after 1s. Not yet tried on Sony hardware.

Examples:
  bluevia anc '<device-id>'
  bluevia anc '<device-id>' transparency
  bluevia --format json anc '<device-id>' off
  bluevia anc 00-00-5e-00-53-01
";

const BATTERY_HELP: &str = "\
Usage: bluevia battery DEVICE_ID [--discovery-timeout D] [--timeout D]

Read battery levels, closing any link opened for the query. The source depends on what the
device offers:

  OPO protocol      Service 0000079a-d102-11e1-9b23-00025b00a5a5, used by some
                    OnePlus/OPPO earbuds. Sends two query frames (capabilities, then a
                    battery query) without response and waits for the reply to
                    each; no settings are changed. Observed on OnePlus Nord
                    Buds 4: components 1/2/3 are left/right/case. The case
                    reports 0% while the buds are out of it, meaning unknown;
                    it is shown as unknown.
                    A bud in the case is shown as (charging).
  Headset (macOS)   Reads cached battery levels for connected Classic audio devices.
                    No control channel is opened. Missing readings are unknown.
  Battery Service   Standard service 180f: reads Battery Level (2a19).
  Sony (macOS)      With a paired device's Bluetooth address as DEVICE_ID (see
                    bluevia paired): opens Sony's RFCOMM service (table set 2,
                    else 1), runs the protocol, model, firmware and
                    support-function queries, then the battery queries the
                    device lists (single battery, or left/right, then case).
                    Unacknowledged messages are resent every 750ms, at most
                    10 times. Not yet tried on Sony hardware.

Frames are sent once and never retried; --timeout bounds each step, including
the wait for each reply. The OPO path is unavailable with --replay.

Options:
  --discovery-timeout D  How long to wait for the device to advertise
                         (default 5s, max 5m)
  --timeout D            Deadline for each operation and reply (default 10s)

Examples:
  bluevia battery '<device-id>'
  bluevia --format json battery '<device-id>'
  bluevia battery 00-00-5e-00-53-01
";

const EXCHANGE_HELP: &str = "\
Usage: bluevia exchange DEVICE_ID --script FILE [--dry-run]
                        [--discovery-timeout D] [--timeout D]

Connect once, subscribe to the script's characteristics, run its writes and
waits in order, and record every write and notification. Protocols that need
a handshake before commands only work within one connection, which separate
write and watch invocations cannot provide.

Script format, one step per line; # starts a comment:
  subscribe SERVICE CHARACTERISTIC
  write with-response|without-response SERVICE CHARACTERISTIC HEX...
  wait DURATION
All subscribe lines come first. UUIDs accept shorthand such as 180f. End with a
wait to collect late replies: the exchange ends after the last step.

Options:
  --script FILE          The script to run (required)
  --dry-run              Print what would be sent; do not connect
  --discovery-timeout D  How long to wait for the device to advertise
                         (default 5s, max 5m)
  --timeout D            Deadline for each Bluetooth operation on its own,
                         including each write (default 10s, max 5m)

Before subscribing or writing anything, every target is resolved and checked
(notify support, write mode), so an invalid script sends nothing. Writes are
sent once and never retried. The exchange stops at the first failed write or
stream error, or on Ctrl-C, and then disconnects. Output is text (writes '>',
notifications '<') or --format ndjson: start, write, notification and end
events. Exit status: 0 completed or interrupted, 1 failed, 3 if only
disconnect failed.

Examples:
  bluevia exchange '<device-id>' --script hello.txt --dry-run
  bluevia --format ndjson exchange '<device-id>' --script hello.txt > captures/hello.ndjson
";

#[derive(Default)]
struct Raw {
    mock: bool,
    replay: Vec<PathBuf>,
    help: bool,
    format: Option<Format>,
    duration: Option<Duration>,
    discovery_timeout: Option<Duration>,
    timeout: Option<Duration>,
    read_all: bool,
    inspect: bool,
    services: Vec<Uuid>,
    characteristic: Option<Uuid>,
    hex: Option<Vec<u8>>,
    script: Option<PathBuf>,
    export: Option<PathBuf>,
    dry_run: bool,
    mode: Option<WriteMode>,
    name: Option<String>,
    flags: Vec<&'static str>,
    positional: Vec<String>,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Parsed, UsageError> {
    let mut raw = Raw::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let flag: &'static str = match arg.as_str() {
            "-h" | "--help" => {
                raw.help = true;
                continue;
            }
            "--mock" => {
                raw.mock = true;
                continue;
            }
            "--replay" => {
                let path = args
                    .next()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| general("--replay requires a file path"))?;
                raw.replay.push(PathBuf::from(path));
                continue;
            }
            "--format" => {
                let format = match args.next().as_deref() {
                    Some("text") => Format::Text,
                    Some("json") => Format::Json,
                    Some("ndjson") => Format::Ndjson,
                    _ => return Err(general("--format requires text, json or ndjson")),
                };
                set_once("--format", &mut raw.format, format)?;
                continue;
            }
            "--duration" => {
                let value = parse_duration("--duration", args.next())?;
                set_once("--duration", &mut raw.duration, value)?;
                "--duration"
            }
            "--discovery-timeout" => {
                let value = parse_duration("--discovery-timeout", args.next())?;
                set_once("--discovery-timeout", &mut raw.discovery_timeout, value)?;
                "--discovery-timeout"
            }
            "--timeout" => {
                let value = parse_duration("--timeout", args.next())?;
                set_once("--timeout", &mut raw.timeout, value)?;
                "--timeout"
            }
            "--read-all" => {
                raw.read_all = true;
                "--read-all"
            }
            "--service" => {
                raw.services.push(uuid_value("--service", args.next())?);
                "--service"
            }
            "--characteristic" => {
                let uuid = uuid_value("--characteristic", args.next())?;
                set_once("--characteristic", &mut raw.characteristic, uuid)?;
                "--characteristic"
            }
            "--inspect" => {
                raw.inspect = true;
                "--inspect"
            }
            "--export" => {
                let path = args
                    .next()
                    .filter(|path| !path.is_empty() && !path.starts_with('-'))
                    .ok_or_else(|| general("--export requires a file path"))?;
                set_once("--export", &mut raw.export, PathBuf::from(path))?;
                "--export"
            }
            "--script" => {
                let path = args
                    .next()
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| general("--script requires a file path"))?;
                set_once("--script", &mut raw.script, PathBuf::from(path))?;
                "--script"
            }
            "--dry-run" => {
                raw.dry_run = true;
                "--dry-run"
            }
            "--hex" => {
                let value = args
                    .next()
                    .ok_or_else(|| general("--hex requires a value such as '01 02 ff'"))
                    .and_then(|value| parse_hex(&value).map_err(general))?;
                set_once("--hex", &mut raw.hex, value)?;
                "--hex"
            }
            "--mode" => {
                let mode = match args.next().as_deref() {
                    Some("with-response") => WriteMode::WithResponse,
                    Some("without-response") => WriteMode::WithoutResponse,
                    _ => {
                        return Err(general("--mode requires with-response or without-response"));
                    }
                };
                set_once("--mode", &mut raw.mode, mode)?;
                "--mode"
            }
            "--name" => {
                let name = args
                    .next()
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| general("--name requires non-empty text"))?;
                set_once("--name", &mut raw.name, name)?;
                "--name"
            }
            "--seconds" => {
                return Err(general(
                    "--seconds was replaced by 'scan --duration D' and 'inspect --discovery-timeout D'",
                ));
            }
            "--read" => return Err(general("--read was renamed to --read-all")),
            _ if arg.starts_with('-') => return Err(general(format!("unknown option: {arg}"))),
            _ => {
                raw.positional.push(arg);
                continue;
            }
        };
        raw.flags.push(flag);
    }
    build(raw)
}

fn build(raw: Raw) -> Result<Parsed, UsageError> {
    let (topic, rest) = match raw.positional.split_first() {
        None if raw.help => return Ok(Parsed::Help(Topic::General)),
        None if !raw.mock
            && raw.replay.is_empty()
            && raw.format.is_none()
            && raw.flags.is_empty() =>
        {
            return Ok(Parsed::Help(Topic::General));
        }
        None => return Err(general("missing command")),
        Some((command, rest)) if command == "help" => {
            return match rest {
                [] => Ok(Parsed::Help(Topic::General)),
                [name] => Topic::from_command(name)
                    .map(Parsed::Help)
                    .ok_or_else(|| general(format!("unknown command: {name}"))),
                _ => Err(general("help takes at most one command name")),
            };
        }
        Some((command, rest)) => (
            Topic::from_command(command)
                .ok_or_else(|| general(format!("unknown command: {command}")))?,
            rest,
        ),
    };
    if raw.help {
        return Ok(Parsed::Help(topic));
    }
    let name = topic.name();
    let usage = |message: String| UsageError { message, topic };
    if let Some(flag) = raw.flags.iter().find(|flag| !topic.accepts(flag)) {
        return Err(usage(format!("{flag} is not an option of {name}")));
    }
    let source = match (raw.mock, raw.replay.is_empty()) {
        (true, false) => return Err(general("--mock and --replay cannot be combined")),
        (true, true) => Source::Mock,
        (false, true) => Source::Native,
        (false, false) => Source::Replay(raw.replay.clone()),
    };
    if matches!(
        topic,
        Topic::Write
            | Topic::Exchange
            | Topic::Anc
            | Topic::Gestures
            | Topic::Paired
            | Topic::Monitor
    ) && matches!(source, Source::Replay(_))
    {
        return Err(usage(format!(
            "{} is unavailable with --replay: a recording cannot receive commands",
            topic.name()
        )));
    }
    let format = raw.format.unwrap_or(Format::Text);
    if !topic.accepts_format(format) {
        let supported = if matches!(topic, Topic::Watch | Topic::Exchange | Topic::Monitor) {
            "text or ndjson"
        } else {
            "text or json"
        };
        return Err(usage(format!("{name} supports --format {supported}")));
    }
    let mut noise_mode = None;
    let rest = match (topic, rest) {
        (Topic::Anc, [id, mode]) => {
            noise_mode = Some(
                NoiseMode::ALL
                    .into_iter()
                    .find(|m| m.name() == mode.as_str())
                    .ok_or_else(|| {
                        usage(format!(
                            "unknown noise mode {mode}; expected on, off or transparency"
                        ))
                    })?,
            );
            std::slice::from_ref(id)
        }
        _ => rest,
    };
    let id = match (topic, rest) {
        (Topic::Scan | Topic::Paired | Topic::Devices | Topic::Diagnose, []) => None,
        (Topic::Devices, [extra, ..]) => {
            return Err(usage(format!("devices takes no arguments, got {extra}")));
        }
        (Topic::Paired, [extra, ..]) => {
            return Err(usage(format!("paired takes no arguments, got {extra}")));
        }
        (Topic::Scan, [extra, ..]) => {
            return Err(usage(format!("scan takes no arguments, got {extra}")));
        }
        (_, [id]) => Some(DeviceId(id.clone())),
        (_, []) => return Err(usage(format!("{name} requires a DEVICE_ID"))),
        (_, _) => return Err(usage(format!("{name} takes exactly one DEVICE_ID"))),
    };
    let timeout = within(&usage, "--timeout", raw.timeout, MAX_OPERATION)?;
    let timeout = timeout.unwrap_or(DEFAULT_TIMEOUT);
    let session = Session {
        discovery_timeout: within(
            &usage,
            "--discovery-timeout",
            raw.discovery_timeout,
            MAX_OPERATION,
        )?
        .unwrap_or(DEFAULT_DISCOVERY),
        timeout,
    };
    let target = || -> Result<Target, UsageError> {
        match (raw.services.as_slice(), raw.characteristic) {
            ([service], Some(characteristic)) => Ok(Target {
                service: *service,
                characteristic,
            }),
            ([_, _, ..], _) => Err(usage(format!("{name} takes one --service"))),
            _ => Err(usage(format!(
                "{name} requires --service UUID and --characteristic UUID"
            ))),
        }
    };
    let command = match (topic, id) {
        (Topic::Diagnose, None) if raw.inspect => {
            return Err(usage("--inspect requires a BLE DEVICE_ID".into()));
        }
        (Topic::Diagnose, id) => Command::Diagnose {
            inspect: raw.inspect,
            id,
            export: raw.export,
            duration: within(&usage, "--duration", raw.duration, MAX_OPERATION)?
                .unwrap_or(DEFAULT_DISCOVERY),
            timeout,
        },
        (Topic::Devices, _) => Command::Devices {
            duration: within(&usage, "--duration", raw.duration, MAX_OPERATION)?
                .unwrap_or(DEFAULT_DISCOVERY),
            timeout,
        },
        (Topic::Scan, _) => Command::Scan {
            filter: ScanFilter {
                services: raw.services.clone(),
            },
            name: raw.name.clone(),
            duration: within(&usage, "--duration", raw.duration, MAX_OPERATION)?
                .unwrap_or(DEFAULT_DISCOVERY),
            timeout,
        },
        (Topic::Inspect, Some(id)) => Command::Inspect {
            id,
            session,
            read_all: raw.read_all,
        },
        (Topic::Read, Some(id)) => Command::Read {
            id,
            target: target()?,
            session,
        },
        (Topic::Watch, Some(id)) => Command::Watch {
            id,
            target: target()?,
            session,
            duration: within(&usage, "--duration", raw.duration, MAX_WATCH)?,
        },
        (Topic::Write, Some(id)) => Command::Write {
            id,
            target: target()?,
            session,
            value: raw
                .hex
                .clone()
                .ok_or_else(|| usage("write requires --hex BYTES".into()))?,
            mode: raw.mode.ok_or_else(|| {
                usage("write requires --mode with-response or --mode without-response".into())
            })?,
        },
        (Topic::Paired, _) => Command::Paired { timeout },
        (Topic::Monitor, Some(id)) => Command::Monitor {
            id,
            session,
            duration: within(&usage, "--duration", raw.duration, MAX_WATCH)?,
        },
        (Topic::Battery, Some(id)) => Command::Battery { id, session },
        (Topic::Gestures, Some(id)) => Command::Gestures { id, session },
        (Topic::Anc, Some(id)) => Command::Anc {
            id,
            session,
            mode: noise_mode,
        },
        (Topic::Exchange, Some(id)) => Command::Exchange {
            id,
            session,
            script: raw
                .script
                .clone()
                .ok_or_else(|| usage("exchange requires --script FILE".into()))?,
            dry_run: raw.dry_run,
        },
        _ => unreachable!("device commands always have an ID"),
    };
    Ok(Parsed::Run(Options {
        command,
        source,
        format,
    }))
}

fn within(
    usage: &impl Fn(String) -> UsageError,
    flag: &str,
    value: Option<Duration>,
    max: Duration,
) -> Result<Option<Duration>, UsageError> {
    match value {
        Some(value) if value > max => Err(usage(format!(
            "{flag} must be at most {}",
            format_duration(max)
        ))),
        value => Ok(value),
    }
}

/// Best-effort format detection for reporting usage errors in the requested format.
pub fn requested_format(args: &[String]) -> Format {
    match args.windows(2).rev().find(|pair| pair[0] == "--format") {
        Some(pair) if pair[1] == "json" => Format::Json,
        Some(pair) if pair[1] == "ndjson" => Format::Ndjson,
        _ => Format::Text,
    }
}

fn general(message: impl Into<String>) -> UsageError {
    UsageError {
        message: message.into(),
        topic: Topic::General,
    }
}

fn set_once<T>(flag: &str, slot: &mut Option<T>, value: T) -> Result<(), UsageError> {
    if slot.replace(value).is_some() {
        return Err(general(format!("{flag} given more than once")));
    }
    Ok(())
}

fn uuid_value(flag: &str, value: Option<String>) -> Result<Uuid, UsageError> {
    value.as_deref().and_then(parse_uuid).ok_or_else(|| {
        general(format!(
            "{flag} requires a UUID: full form, or 16/32-bit shorthand such as 180f"
        ))
    })
}

/// Parses `500ms`, `5s`, `1m` or `2h`. Per-flag maximums are checked by the caller.
pub fn parse_duration(flag: &str, value: Option<String>) -> Result<Duration, UsageError> {
    let invalid = || {
        general(format!(
            "{flag} requires a duration with a unit (ms, s, m, h), such as 5s"
        ))
    };
    let value = value.ok_or_else(invalid)?;
    let split = value
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(invalid)?;
    let (number, unit) = value.split_at(split);
    let number: u64 = number.parse().map_err(|_| invalid())?;
    let seconds = |factor: u64| number.checked_mul(factor).ok_or_else(invalid);
    let duration = match unit {
        "ms" => Duration::from_millis(number),
        "s" => Duration::from_secs(number),
        "m" => Duration::from_secs(seconds(60)?),
        "h" => Duration::from_secs(seconds(3600)?),
        _ => return Err(invalid()),
    };
    if duration.is_zero() {
        return Err(general(format!("{flag} must be greater than zero")));
    }
    Ok(duration)
}

pub use bluevia_device::time::format_duration;

/// Accepts full UUIDs and 16/32-bit Bluetooth shorthand (`180f`, `0x2a19`, `0000180f`).
pub fn parse_uuid(value: &str) -> Option<Uuid> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    if matches!(hex.len(), 4 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let short = u32::from_str_radix(hex, 16).ok()?;
        return Some(Uuid::from_u128((u128::from(short) << 96) | BLUETOOTH_BASE));
    }
    if hex.len() != value.len() {
        return None;
    }
    Uuid::parse_str(value).ok()
}

/// Parses hex bytes separated by whitespace or colons, each group optionally `0x`-prefixed.
pub fn parse_hex(value: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for group in value.split(|c: char| c.is_whitespace() || c == ':') {
        let digits = group
            .strip_prefix("0x")
            .or_else(|| group.strip_prefix("0X"))
            .unwrap_or(group);
        if digits.len() % 2 != 0 || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!(
                "--hex: '{group}' is not whole bytes of hex; use pairs of digits such as '01 02 ff'"
            ));
        }
        for pair in digits.as_bytes().chunks(2) {
            let pair = std::str::from_utf8(pair).expect("hex digits are ASCII");
            bytes.push(u8::from_str_radix(pair, 16).expect("validated hex digits"));
        }
    }
    match bytes.len() {
        0 => Err("--hex requires at least one byte".into()),
        n if n > MAX_WRITE_BYTES => Err(format!(
            "--hex is {n} bytes; the maximum attribute value is {MAX_WRITE_BYTES} bytes"
        )),
        _ => Ok(bytes),
    }
}
