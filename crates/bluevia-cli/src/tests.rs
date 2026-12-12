use crate::args::*;
use crate::commands::*;
use crate::render;
use bluevia_core::*;
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(10);
const SESSION: Session = Session {
    discovery_timeout: LIMIT,
    timeout: LIMIT,
};

fn parse_args(args: &[&str]) -> std::result::Result<Parsed, UsageError> {
    parse(args.iter().map(|arg| arg.to_string()))
}

fn run_options(args: &[&str]) -> Options {
    match parse_args(args).unwrap() {
        Parsed::Run(options) => options,
        Parsed::Help(topic) => panic!("expected a command, got help for {topic:?}"),
    }
}

#[test]
fn parses_scan_options() {
    let options = run_options(&[
        "--mock",
        "scan",
        "--duration",
        "1500ms",
        "--service",
        "180f",
        "--name",
        "UGREEN",
        "--format",
        "json",
    ]);
    assert_eq!(options.source, Source::Mock);
    assert_eq!(options.format, Format::Json);
    let Command::Scan {
        filter,
        name,
        duration,
        timeout,
    } = options.command
    else {
        panic!("expected scan");
    };
    assert_eq!(duration, Duration::from_millis(1500));
    assert_eq!(timeout, Duration::from_secs(10));
    assert_eq!(name.as_deref(), Some("UGREEN"));
    assert_eq!(
        filter.services,
        vec![Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb)]
    );
}

#[test]
fn parses_inspect_options_and_defaults() {
    let options = run_options(&["inspect", "device", "--read-all", "--timeout", "1m"]);
    assert_eq!(options.format, Format::Text);
    assert!(matches!(
        options.command,
        Command::Inspect { id, session, read_all: true }
            if id.0 == "device"
                && session.discovery_timeout == Duration::from_secs(5)
                && session.timeout == Duration::from_secs(60)
    ));
}

#[test]
fn rejects_invalid_arguments() {
    for args in [
        vec!["--mock"],
        vec!["scan", "--read-all"],
        vec!["scan", "--discovery-timeout", "5s"],
        vec!["scan", "--duration", "0s"],
        vec!["scan", "--duration", "301s"],
        vec!["scan", "--duration", "5"],
        vec!["scan", "--duration", "5h"],
        vec!["scan", "--duration", "1s", "--duration", "2s"],
        vec!["scan", "--service", "oops"],
        vec!["scan", "--service", "18f"],
        vec!["scan", "--name", ""],
        vec!["scan", "extra"],
        vec!["scan", "--format", "yaml"],
        vec!["inspect"],
        vec!["inspect", "a", "b"],
        vec!["inspect", "device", "--duration", "5s"],
        vec!["inspect", "device", "--service", "180f"],
        vec!["inspect", "device", "--name", "x"],
        vec!["connect", "device"],
        vec!["help", "connect"],
        vec!["--unknown"],
        vec!["inspect", "device", "--format", "ndjson"],
        vec!["read", "device"],
        vec!["read", "device", "--service", "180f"],
        vec!["read", "device", "--characteristic", "2a19"],
        vec![
            "read",
            "device",
            "--service",
            "180f",
            "--service",
            "180a",
            "--characteristic",
            "2a19",
        ],
        vec![
            "read",
            "device",
            "--service",
            "180f",
            "--characteristic",
            "2a19",
            "--duration",
            "5s",
        ],
        vec!["read", "--service", "180f", "--characteristic", "2a19"],
        vec![
            "watch",
            "device",
            "--service",
            "180f",
            "--characteristic",
            "2a19",
            "--format",
            "json",
        ],
        vec![
            "watch",
            "device",
            "--service",
            "180f",
            "--characteristic",
            "2a19",
            "--duration",
            "25h",
        ],
        vec![
            "watch",
            "device",
            "--service",
            "180f",
            "--characteristic",
            "2a19",
            "--read-all",
        ],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
}

#[test]
fn removed_flags_explain_their_replacement() {
    let error = parse_args(&["scan", "--seconds", "5"]).unwrap_err();
    assert!(error.message.contains("--duration"));
    let error = parse_args(&["inspect", "device", "--read"]).unwrap_err();
    assert!(error.message.contains("--read-all"));
}

#[test]
fn usage_errors_point_to_command_help() {
    let error = parse_args(&["inspect", "device", "--duration", "5s"]).unwrap_err();
    assert_eq!(error.topic, Topic::Inspect);
    assert_eq!(error.topic.help_command(), "bluevia help inspect");
}

#[test]
fn resolves_help_topics() {
    for (args, topic) in [
        (vec![], Topic::General),
        (vec!["--help"], Topic::General),
        (vec!["help"], Topic::General),
        (vec!["help", "scan"], Topic::Scan),
        (vec!["scan", "--help"], Topic::Scan),
        (vec!["inspect", "-h"], Topic::Inspect),
    ] {
        assert!(
            matches!(parse_args(&args), Ok(Parsed::Help(t)) if t == topic),
            "{args:?}"
        );
    }
    assert!(Topic::Scan.help().contains("Examples:"));
    assert!(Topic::Inspect.help().contains("Examples:"));
}

#[test]
fn detects_requested_format_for_usage_errors() {
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        requested_format(&args(&["--format", "json", "bogus"])),
        Format::Json
    );
    assert_eq!(requested_format(&args(&["bogus"])), Format::Text);
}

#[test]
fn uuid_shorthand_round_trips() {
    let battery = parse_uuid("180f").unwrap();
    assert_eq!(battery.to_string(), "0000180f-0000-1000-8000-00805f9b34fb");
    assert_eq!(parse_uuid("0x2A19"), parse_uuid("2a19"));
    assert_eq!(parse_uuid("0000180f"), Some(battery));
    assert_eq!(
        parse_uuid("0000180f-0000-1000-8000-00805f9b34fb"),
        Some(battery)
    );
    assert_eq!(parse_uuid("0x0000180f-0000-1000-8000-00805f9b34fb"), None);
    assert_eq!(render::short_uuid(battery), "180f");
    assert_eq!(
        render::short_uuid(parse_uuid("12345678").unwrap()),
        "12345678"
    );
    let custom = Uuid::from_u128(0x1234);
    assert_eq!(render::short_uuid(custom), custom.to_string());
}

#[test]
fn formats_durations() {
    assert_eq!(format_duration(Duration::from_secs(5)), "5s");
    assert_eq!(format_duration(Duration::from_millis(1500)), "1500ms");
    assert_eq!(format_duration(Duration::from_secs(300)), "5m");
    assert_eq!(format_duration(Duration::from_secs(7200)), "2h");
}

#[tokio::test]
async fn demo_inspection_reads_battery_and_closes_session() {
    let adapter = bluevia_mock::MockAdapter::demo();
    let device = find_device(&adapter, &DeviceId("mock:battery".into()), LIMIT)
        .await
        .unwrap();
    assert!(!adapter.is_scanning());
    let mut connection = device.device.connect().await.unwrap();
    let report = inspect(connection.as_mut(), true, LIMIT).await;
    assert!(report.complete());
    assert_eq!(report.services[0].characteristics[0].value, Some(vec![85]));
    assert_eq!(
        connection.services().await.err().unwrap().kind,
        ErrorKind::Disconnected
    );
}

#[tokio::test]
async fn scan_filters_names_case_insensitively() {
    let outcome = execute(
        Command::Scan {
            filter: ScanFilter::default(),
            name: Some("DEMO".into()),
            duration: Duration::from_millis(10),
            timeout: LIMIT,
        },
        &Source::Mock,
    )
    .await
    .unwrap();
    let Outcome::Scan { devices } = &outcome else {
        panic!("expected scan");
    };
    assert_eq!(devices.len(), 1);
    let mut out = Vec::new();
    let mut status = Vec::new();
    render::outcome(&mut out, &mut status, Format::Text, "mock", &outcome).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.starts_with("ID "));
    assert!(out.contains("mock:battery"));
    assert!(out.contains("[services: 180f]"));
    assert_eq!(
        String::from_utf8(status).unwrap(),
        "1 device found (backend: mock)\n"
    );

    let outcome = execute(
        Command::Scan {
            filter: ScanFilter::default(),
            name: Some("UGREEN".into()),
            duration: Duration::from_millis(10),
            timeout: LIMIT,
        },
        &Source::Mock,
    )
    .await
    .unwrap();
    assert!(matches!(outcome, Outcome::Scan { devices } if devices.is_empty()));
}

#[tokio::test]
async fn inspect_renders_text_and_json() {
    let outcome = execute(
        Command::Inspect {
            id: DeviceId("mock:battery".into()),
            session: SESSION,
            read_all: true,
        },
        &Source::Mock,
    )
    .await
    .unwrap();
    assert!(outcome.complete());
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "mock", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Service 180f"));
    assert!(text.contains("  2a19  [read, notify]  value: 55"));

    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "mock", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["schema_version"], 3);
    assert_eq!(json["complete"], true);
    assert_eq!(json["services"][0]["characteristics"][0]["value"][0], 85);
}

#[tokio::test]
async fn unknown_device_is_a_structured_not_found_failure() {
    let error = execute(
        Command::Inspect {
            id: DeviceId("missing".into()),
            session: Session {
                discovery_timeout: Duration::from_millis(10),
                timeout: LIMIT,
            },
            read_all: false,
        },
        &Source::Mock,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(error.error.kind, ErrorKind::NotFound);
    let mut out = Vec::new();
    render::failure(&mut out, "mock", &error).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["schema_version"], 3);
    assert_eq!(json["backend"], "mock");
    assert_eq!(json["error"]["code"], "not_found");
    assert!(
        json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("missing")
    );
}

#[test]
fn usage_failure_json_uses_usage_code() {
    let error = parse_args(&["scan", "--read-all"]).unwrap_err();
    let mut out = Vec::new();
    render::usage_failure(&mut out, Format::Json, &error).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["error"]["code"], "usage");
    assert!(json["backend"].is_null());
}

#[derive(Clone, Copy)]
enum Behavior {
    Value(u8),
    Fail,
    Pending,
}

struct TestCharacteristic(Behavior);
impl Characteristic for TestCharacteristic {
    fn uuid(&self) -> Uuid {
        Uuid::nil()
    }
    fn properties(&self) -> Properties {
        Properties {
            read: true,
            ..Properties::default()
        }
    }
    fn read(&self) -> Operation<'_, Vec<u8>> {
        Box::pin(async move {
            match self.0 {
                Behavior::Value(value) => Ok(vec![value]),
                Behavior::Fail => Err(Error::new(
                    ErrorKind::PermissionDenied,
                    "injected read failure",
                )),
                Behavior::Pending => std::future::pending().await,
            }
        })
    }
    fn write<'a>(&'a self, _: &'a [u8], _: WriteMode) -> Operation<'a, ()> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "test is read-only")) })
    }
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "test is read-only")) })
    }
}

struct TestConnection {
    reads: Vec<Behavior>,
    discovery: Behavior,
    cleanup: Behavior,
    cleanup_attempted: bool,
}

impl TestConnection {
    fn new(reads: Vec<Behavior>) -> Self {
        Self {
            reads,
            discovery: Behavior::Value(0),
            cleanup: Behavior::Value(0),
            cleanup_attempted: false,
        }
    }
}

impl Connection for TestConnection {
    fn services(&self) -> Operation<'_, Vec<Service<'_>>> {
        Box::pin(async move {
            match self.discovery {
                Behavior::Fail => {
                    return Err(Error::new(ErrorKind::Backend, "injected discovery failure"));
                }
                Behavior::Pending => return std::future::pending().await,
                Behavior::Value(_) => (),
            }
            Ok(vec![Service {
                uuid: Uuid::nil(),
                characteristics: self
                    .reads
                    .iter()
                    .map(|b| Box::new(TestCharacteristic(*b)) as Box<dyn Characteristic>)
                    .collect(),
            }])
        })
    }
    fn disconnect(&mut self) -> Operation<'_, ()> {
        Box::pin(async move {
            self.cleanup_attempted = true;
            match self.cleanup {
                Behavior::Fail => Err(Error::new(ErrorKind::Backend, "injected cleanup failure")),
                Behavior::Pending => std::future::pending().await,
                Behavior::Value(_) => Ok(()),
            }
        })
    }
}

#[tokio::test]
async fn failed_read_and_cleanup_preserve_inventory_and_other_values() {
    let mut connection =
        TestConnection::new(vec![Behavior::Value(1), Behavior::Fail, Behavior::Value(3)]);
    connection.cleanup = Behavior::Fail;
    let report = inspect(&mut connection, true, LIMIT).await;
    assert!(!report.complete());
    let entries = &report.services[0].characteristics;
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].value, Some(vec![1]));
    assert_eq!(entries[1].read_status, ReadStatus::Failed);
    let error = entries[1].error.as_ref().unwrap();
    assert_eq!(error.code, "permission_denied");
    assert!(error.message.contains("injected read failure"));
    assert_eq!(entries[2].value, Some(vec![3]));
    let cleanup = report.cleanup_error.unwrap();
    assert_eq!(cleanup.code, "backend");
    assert!(cleanup.message.contains("injected cleanup failure"));
    assert!(connection.cleanup_attempted);
}

#[tokio::test(start_paused = true)]
async fn each_read_has_its_own_deadline() {
    let mut connection = TestConnection::new(vec![Behavior::Value(7)]);
    connection.reads.extend([Behavior::Pending; 8]);
    connection.reads.push(Behavior::Value(9));
    let started = tokio::time::Instant::now();
    let report = inspect(&mut connection, true, LIMIT).await;
    let entries = &report.services[0].characteristics;
    assert_eq!(entries.len(), 10);
    assert_eq!(entries[0].value, Some(vec![7]));
    for entry in &entries[1..9] {
        assert_eq!(entry.read_status, ReadStatus::Failed);
        assert_eq!(entry.error.as_ref().unwrap().code, "timeout");
    }
    assert_eq!(entries[9].value, Some(vec![9]));
    assert!(report.inspection_error.is_none());
    assert_eq!(started.elapsed(), LIMIT * 8);
    assert!(connection.cleanup_attempted);
}

#[tokio::test(start_paused = true)]
async fn discovery_failure_or_timeout_still_attempts_cleanup() {
    for (discovery, code) in [(Behavior::Fail, "backend"), (Behavior::Pending, "timeout")] {
        let mut connection = TestConnection::new(vec![]);
        connection.discovery = discovery;
        let report = inspect(&mut connection, false, LIMIT).await;
        assert_eq!(report.inspection_error.unwrap().code, code);
        assert!(connection.cleanup_attempted);
    }
}

#[tokio::test(start_paused = true)]
async fn cleanup_timeout_keeps_successful_results() {
    let mut connection = TestConnection::new(vec![Behavior::Value(1)]);
    connection.cleanup = Behavior::Pending;
    let report = inspect(&mut connection, true, LIMIT).await;
    assert_eq!(report.services[0].characteristics[0].value, Some(vec![1]));
    assert_eq!(report.cleanup_error.unwrap().code, "timeout");
}

/// Yields scripted advertisements, then stays pending like a live scan.
struct ScriptedScan {
    items: VecDeque<DiscoveredDevice>,
    dropped: Arc<AtomicBool>,
}
impl Drop for ScriptedScan {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}
impl futures_util::Stream for ScriptedScan {
    type Item = Result<DiscoveredDevice>;
    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        match self.items.pop_front() {
            Some(item) => std::task::Poll::Ready(Some(Ok(item))),
            None => std::task::Poll::Pending,
        }
    }
}

struct UnusedDevice;
impl Device for UnusedDevice {
    fn connect(&self) -> Operation<'_, Box<dyn Connection>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "not connectable")) })
    }
}

fn advertised(id: &str) -> DiscoveredDevice {
    DiscoveredDevice {
        advertisement: Advertisement {
            id: DeviceId(id.into()),
            name: None,
            rssi: None,
            services: vec![],
            manufacturer_data: Default::default(),
            service_data: Default::default(),
            connectable: true,
            system_connected: false,
        },
        device: Box::new(UnusedDevice),
    }
}

struct ScriptedAdapter {
    ids: Vec<&'static str>,
    dropped: Arc<AtomicBool>,
}
impl Adapter for ScriptedAdapter {
    fn scan<'a>(&'a self, _: &'a ScanFilter) -> Operation<'a, Events<'a, DiscoveredDevice>> {
        Box::pin(async {
            let scan = ScriptedScan {
                items: self.ids.iter().map(|id| advertised(id)).collect(),
                dropped: self.dropped.clone(),
            };
            Ok(Box::pin(scan) as Events<'a, DiscoveredDevice>)
        })
    }
}

fn scripted(ids: Vec<&'static str>) -> (ScriptedAdapter, Arc<AtomicBool>) {
    let dropped = Arc::new(AtomicBool::new(false));
    let adapter = ScriptedAdapter {
        ids,
        dropped: dropped.clone(),
    };
    (adapter, dropped)
}

#[tokio::test(start_paused = true)]
async fn scan_deadline_drops_pending_stream() {
    let (adapter, dropped) = scripted(vec![]);
    let devices = bluevia_device::discovery::scan(
        &adapter,
        &ScanFilter::default(),
        Duration::from_secs(1),
        &crate::timer::TokioTimer::new(),
    )
    .await
    .unwrap();
    assert!(devices.is_empty());
    assert!(dropped.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn find_device_stops_scanning_on_exact_match() {
    let (adapter, dropped) = scripted(vec!["target-2", "target", "other"]);
    let started = tokio::time::Instant::now();
    let device = find_device(
        &adapter,
        &DeviceId("target".into()),
        Duration::from_secs(300),
    )
    .await
    .unwrap();
    assert_eq!(device.advertisement.id.0, "target");
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert!(dropped.load(Ordering::SeqCst));
}

#[tokio::test(start_paused = true)]
async fn find_device_reports_not_found_after_discovery_timeout() {
    let (adapter, dropped) = scripted(vec!["other"]);
    let error = find_device(&adapter, &DeviceId("target".into()), Duration::from_secs(2))
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::NotFound);
    assert!(error.context.contains("within 2s"));
    assert!(dropped.load(Ordering::SeqCst));
}

fn battery_target() -> Target {
    Target {
        service: parse_uuid("180f").unwrap(),
        characteristic: parse_uuid("2a19").unwrap(),
    }
}

#[test]
fn parses_read_and_watch_options() {
    let options = run_options(&[
        "read",
        "device",
        "--service",
        "180f",
        "--characteristic",
        "0x2a19",
        "--timeout",
        "3s",
    ]);
    assert!(matches!(
        options.command,
        Command::Read { id, target, session }
            if id.0 == "device" && target == battery_target()
                && session.timeout == Duration::from_secs(3)
    ));
    let options = run_options(&[
        "--format",
        "ndjson",
        "watch",
        "device",
        "--service",
        "180f",
        "--characteristic",
        "2a19",
        "--duration",
        "2h",
    ]);
    assert_eq!(options.format, Format::Ndjson);
    assert!(matches!(
        options.command,
        Command::Watch { target, duration: Some(d), .. }
            if target == battery_target() && d == Duration::from_secs(7200)
    ));
    let options = run_options(&[
        "watch",
        "device",
        "--service",
        "180f",
        "--characteristic",
        "2a19",
    ]);
    assert!(matches!(
        options.command,
        Command::Watch { duration: None, .. }
    ));
    for topic in ["read", "watch"] {
        assert!(matches!(
            parse_args(&["help", topic]),
            Ok(Parsed::Help(t)) if t.help().contains("Examples:")
        ));
    }
}

struct TypedCharacteristic(Uuid);
impl Characteristic for TypedCharacteristic {
    fn uuid(&self) -> Uuid {
        self.0
    }
    fn properties(&self) -> Properties {
        Properties::default()
    }
    fn read(&self) -> Operation<'_, Vec<u8>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "not readable")) })
    }
    fn write<'a>(&'a self, _: &'a [u8], _: WriteMode) -> Operation<'a, ()> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "not writable")) })
    }
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no notifications")) })
    }
}

fn service(uuid: &str, characteristics: &[&str]) -> Service<'static> {
    Service {
        uuid: parse_uuid(uuid).unwrap(),
        characteristics: characteristics
            .iter()
            .map(|c| {
                Box::new(TypedCharacteristic(parse_uuid(c).unwrap())) as Box<dyn Characteristic>
            })
            .collect(),
    }
}

#[test]
fn select_requires_a_unique_match() {
    let kind = |services: &[Service<'_>]| select(services, battery_target()).err().map(|e| e.kind);
    assert_eq!(
        kind(&[service("180a", &["2a19"])]),
        Some(ErrorKind::NotFound)
    );
    assert_eq!(
        kind(&[service("180f", &["2a1a"])]),
        Some(ErrorKind::NotFound)
    );
    assert_eq!(
        kind(&[service("180f", &["2a19", "2a19"])]),
        Some(ErrorKind::Ambiguous)
    );
    assert_eq!(
        kind(&[service("180f", &["2a19"]), service("180f", &["2a19"])]),
        Some(ErrorKind::Ambiguous)
    );
    // A repeated service is fine while only one instance has the characteristic.
    let services = [
        service("180f", &[]),
        service("180f", &["2a1a", "2a19"]),
        service("180a", &["2a19"]),
    ];
    assert_eq!(
        select(&services, battery_target()).unwrap().uuid(),
        battery_target().characteristic
    );
    let error = select(&[service("180f", &["2a19", "2a19"])], battery_target())
        .err()
        .unwrap();
    assert!(
        error
            .context
            .contains("2 characteristics match service 180f")
    );
    assert_eq!(ErrorKind::Ambiguous.code(), "ambiguous");
}

#[tokio::test]
async fn read_target_rejects_unreadable_characteristics() {
    struct Fixed;
    impl Connection for Fixed {
        fn services(&self) -> Operation<'_, Vec<Service<'_>>> {
            Box::pin(async { Ok(vec![service("180f", &["2a19"])]) })
        }
        fn disconnect(&mut self) -> Operation<'_, ()> {
            Box::pin(async { Ok(()) })
        }
    }
    let error = read_target(&Fixed, battery_target(), LIMIT)
        .await
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.context.contains("2a19 is not readable"));
}

#[tokio::test]
async fn read_renders_text_and_json() {
    let outcome = execute(
        Command::Read {
            id: DeviceId("mock:battery".into()),
            target: battery_target(),
            session: SESSION,
        },
        &Source::Mock,
    )
    .await
    .unwrap();
    assert!(outcome.complete());
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "mock", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Characteristic  2a19\n"));
    assert!(text.contains("Value           55\n"));

    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "mock", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["value"], serde_json::json!([85]));
    assert_eq!(json["service"], "0000180f-0000-1000-8000-00805f9b34fb");
    assert_eq!(json["complete"], true);
    assert!(json["cleanup_error"].is_null());
}

#[tokio::test]
async fn read_of_missing_characteristic_fails_with_not_found() {
    let failure = execute(
        Command::Read {
            id: DeviceId("mock:battery".into()),
            target: Target {
                characteristic: parse_uuid("2a1a").unwrap(),
                ..battery_target()
            },
            session: SESSION,
        },
        &Source::Mock,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(failure.error.kind, ErrorKind::NotFound);
    assert!(failure.cleanup_error.is_none());
    let mut out = Vec::new();
    render::failure(&mut out, "mock", &failure).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["error"]["code"], "not_found");
    assert!(json["cleanup_error"].is_null());
}

#[test]
fn formats_rfc3339_timestamps() {
    use std::time::UNIX_EPOCH;
    let at = |millis: u64| render::rfc3339(UNIX_EPOCH + Duration::from_millis(millis));
    assert_eq!(at(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(at(951_782_400_000), "2000-02-29T00:00:00.000Z");
    assert_eq!(at(1_798_761_599_999), "2026-12-31T23:59:59.999Z");
}

/// Records rendered watch output the way the CLI would print it.
#[derive(Default)]
struct Recorded {
    out: Vec<u8>,
    status: Vec<u8>,
}

impl Recorded {
    fn lines(&self) -> Vec<serde_json::Value> {
        self.out
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect()
    }
}

async fn watch_mock(
    format: Format,
    interrupt: impl std::future::Future<Output = ()>,
) -> (crate::watch::WatchSummary, Recorded) {
    let mut recorded = Recorded::default();
    let summary = {
        let mut sink = |event: crate::watch::WatchEvent<'_>| {
            render::watch_event(
                &mut recorded.out,
                &mut recorded.status,
                format,
                "mock",
                &event,
            )
        };
        crate::watch::watch(
            &Source::Mock,
            &DeviceId("mock:battery".into()),
            battery_target(),
            SESSION,
            None,
            interrupt,
            &mut sink,
        )
        .await
    };
    render::watch_end(
        &mut recorded.out,
        &mut recorded.status,
        format,
        "mock",
        &summary,
    )
    .unwrap();
    (summary, recorded)
}

#[tokio::test]
async fn watch_streams_ndjson_events_until_the_stream_ends() {
    use crate::watch::EndReason;
    let (summary, recorded) = watch_mock(Format::Ndjson, std::future::pending()).await;
    assert_eq!(summary.reason, EndReason::StreamEnded);
    assert!(summary.succeeded());
    assert!(summary.cleanup_error.is_none());
    let lines = recorded.lines();
    let types: Vec<_> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["start", "notification", "notification", "end"]);
    assert_eq!(lines[0]["schema_version"], 3);
    assert_eq!(lines[0]["device"]["id"], "mock:battery");
    assert_eq!(lines[1]["value"], serde_json::json!([84]));
    assert_eq!(lines[2]["value"], serde_json::json!([83]));
    assert!(lines[1]["timestamp"].as_str().unwrap().ends_with('Z'));
    assert!(lines[1]["elapsed_ms"].is_u64());
    assert_eq!(lines[3]["reason"], "stream_ended");
    assert_eq!(lines[3]["notifications"], 2);
    assert!(lines[3]["error"].is_null());
}

#[tokio::test]
async fn watch_text_puts_values_on_stdout_and_status_on_stderr() {
    let (_, recorded) = watch_mock(Format::Text, std::future::pending()).await;
    let out = String::from_utf8(recorded.out).unwrap();
    let values: Vec<_> = out
        .lines()
        .map(|l| l.rsplit("  ").next().unwrap())
        .collect();
    assert_eq!(values, ["54", "53"]);
    let status = String::from_utf8(recorded.status).unwrap();
    assert!(status.starts_with("Watching 180f/2a19 on mock:battery"));
    assert!(status.ends_with("Stopped (stream_ended) after 2 notifications\n"));
}

#[tokio::test]
async fn watch_interrupted_before_subscribing_emits_only_an_end_event() {
    use crate::watch::EndReason;
    let (summary, recorded) = watch_mock(Format::Ndjson, std::future::ready(())).await;
    assert_eq!(summary.reason, EndReason::Interrupted);
    assert!(summary.succeeded());
    let lines = recorded.lines();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["reason"], "interrupted");
}

#[tokio::test(start_paused = true)]
async fn stream_stops_on_duration_interrupt_or_error() {
    use crate::watch::{EndReason, stream_notifications};
    use futures_util::{StreamExt, stream};
    let mut events = Vec::new();
    let mut sink = |event: crate::watch::WatchEvent<'_>| {
        if let crate::watch::WatchEvent::Notification { value, elapsed, .. } = event {
            events.push((value.to_vec(), elapsed));
        }
        Ok(())
    };

    let mut live: Events<'_, Vec<u8>> =
        Box::pin(stream::iter([Ok(vec![1])]).chain(stream::pending()));
    let interrupt = std::pin::pin!(std::future::pending::<()>());
    let summary = stream_notifications(
        &mut live,
        Some(Duration::from_secs(30)),
        interrupt,
        &mut sink,
    )
    .await;
    assert_eq!(summary.reason, EndReason::Duration);
    assert_eq!(summary.notifications, 1);

    let mut live: Events<'_, Vec<u8>> = Box::pin(stream::pending());
    let interrupt = std::pin::pin!(tokio::time::sleep(Duration::from_secs(5)));
    let summary = stream_notifications(&mut live, None, interrupt, &mut sink).await;
    assert_eq!(summary.reason, EndReason::Interrupted);

    let mut failing: Events<'_, Vec<u8>> = Box::pin(stream::iter([
        Ok(vec![2]),
        Err(Error::new(ErrorKind::Disconnected, "link lost")),
    ]));
    let interrupt = std::pin::pin!(std::future::pending::<()>());
    let summary = stream_notifications(&mut failing, None, interrupt, &mut sink).await;
    assert_eq!(summary.reason, EndReason::Failed);
    assert_eq!(summary.error.unwrap().kind, ErrorKind::Disconnected);
    assert!(!summary.output_error.is_some());

    assert_eq!(
        events,
        [(vec![1], Duration::ZERO), (vec![2], Duration::ZERO)]
    );
}

#[tokio::test]
async fn closed_output_stops_watching() {
    use crate::watch::{EndReason, stream_notifications};
    use futures_util::{StreamExt, stream};
    let mut sink = |_: crate::watch::WatchEvent<'_>| -> std::io::Result<()> {
        Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
    };
    let mut live: Events<'_, Vec<u8>> =
        Box::pin(stream::iter([Ok(vec![1])]).chain(stream::pending()));
    let interrupt = std::pin::pin!(std::future::pending::<()>());
    let summary = stream_notifications(&mut live, None, interrupt, &mut sink).await;
    assert_eq!(summary.reason, EndReason::Failed);
    assert!(summary.output_error.is_some());
    assert!(!summary.succeeded());
}

fn scratch_target() -> Target {
    Target {
        service: bluevia_mock::DEMO_SCRATCH_SERVICE,
        characteristic: bluevia_mock::DEMO_SCRATCH_CHARACTERISTIC,
    }
}

#[test]
fn parses_write_options() {
    let options = run_options(&[
        "write",
        "device",
        "--service",
        "180f",
        "--characteristic",
        "2a19",
        "--hex",
        "01 02 ff",
        "--mode",
        "without-response",
    ]);
    assert!(matches!(
        options.command,
        Command::Write { target, value, mode: WriteMode::WithoutResponse, .. }
            if target == battery_target() && value == [1, 2, 0xff]
    ));
    let base = [
        "write",
        "device",
        "--service",
        "180f",
        "--characteristic",
        "2a19",
    ];
    let with = |extra: &[&'static str]| [&base[..], extra].concat();
    for args in [
        with(&["--hex", "01"]),
        with(&["--mode", "with-response"]),
        with(&["--hex", "01", "--mode", "fast"]),
        with(&["--hex", "", "--mode", "with-response"]),
        with(&["--hex", "1", "--mode", "with-response"]),
        with(&["--hex", "zz", "--mode", "with-response"]),
        with(&["--hex", "01", "--hex", "02", "--mode", "with-response"]),
        with(&[
            "--hex",
            "01",
            "--mode",
            "with-response",
            "--format",
            "ndjson",
        ]),
        with(&["--hex", "01", "--mode", "with-response", "--duration", "1s"]),
        vec![
            "read",
            "device",
            "--service",
            "180f",
            "--characteristic",
            "2a19",
            "--hex",
            "01",
        ],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
    assert!(matches!(
        parse_args(&["help", "write"]),
        Ok(Parsed::Help(t)) if t.help().contains("never retried")
    ));
}

#[test]
fn parses_hex_values() {
    assert_eq!(parse_hex("01 02 ff").unwrap(), [1, 2, 0xff]);
    assert_eq!(parse_hex("0102FF").unwrap(), [1, 2, 0xff]);
    assert_eq!(parse_hex("01:02:ff").unwrap(), [1, 2, 0xff]);
    assert_eq!(parse_hex("0x0102 0xff").unwrap(), [1, 2, 0xff]);
    assert_eq!(parse_hex("  00  ").unwrap(), [0]);
    assert!(parse_hex("0x").is_err());
    assert!(parse_hex("012").is_err());
    assert!(parse_hex("0g").is_err());
    assert!(parse_hex(&"00".repeat(MAX_WRITE_BYTES)).is_ok());
    let error = parse_hex(&"00".repeat(MAX_WRITE_BYTES + 1)).unwrap_err();
    assert!(error.contains("513 bytes"));
}

async fn mock_write(target: Target, mode: WriteMode) -> std::result::Result<Outcome, Failure> {
    execute(
        Command::Write {
            id: DeviceId("mock:battery".into()),
            target,
            session: SESSION,
            value: vec![1, 2, 0xff],
            mode,
        },
        &Source::Mock,
    )
    .await
}

#[tokio::test]
async fn write_renders_text_and_json() {
    let outcome = mock_write(scratch_target(), WriteMode::WithResponse)
        .await
        .unwrap();
    assert!(outcome.complete());
    let (mut out, mut status) = (Vec::new(), Vec::new());
    render::outcome(&mut out, &mut status, Format::Text, "mock", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Mode            with-response\n"));
    assert!(text.contains("Wrote           3 bytes: 01 02 ff\n"));
    assert!(String::from_utf8(status).unwrap().contains("acknowledged"));

    let outcome = mock_write(scratch_target(), WriteMode::WithoutResponse)
        .await
        .unwrap();
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "mock", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["mode"], "without_response");
    assert_eq!(json["acknowledged"], false);
    assert_eq!(json["value"], serde_json::json!([1, 2, 255]));
    assert_eq!(json["complete"], true);
}

#[tokio::test]
async fn write_requires_the_requested_mode() {
    let failure = mock_write(battery_target(), WriteMode::WithResponse)
        .await
        .err()
        .unwrap();
    assert_eq!(failure.error.kind, ErrorKind::Unsupported);
    assert!(
        failure
            .error
            .context
            .contains("2a19 does not support write with-response")
    );
    assert!(failure.cleanup_error.is_none());
}

#[derive(Default)]
struct WriteProbe {
    attempts: std::sync::atomic::AtomicUsize,
    hang: bool,
}
impl Characteristic for &'static WriteProbe {
    fn uuid(&self) -> Uuid {
        battery_target().characteristic
    }
    fn properties(&self) -> Properties {
        Properties {
            write: true,
            ..Properties::default()
        }
    }
    fn read(&self) -> Operation<'_, Vec<u8>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "not readable")) })
    }
    fn write<'a>(&'a self, _: &'a [u8], _: WriteMode) -> Operation<'a, ()> {
        Box::pin(async move {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            if self.hang {
                std::future::pending::<()>().await;
            }
            Err(Error::new(ErrorKind::Backend, "injected write failure"))
        })
    }
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>> {
        Box::pin(async { Err(Error::new(ErrorKind::Unsupported, "no notifications")) })
    }
}

struct ProbeConnection(&'static WriteProbe);
impl Connection for ProbeConnection {
    fn services(&self) -> Operation<'_, Vec<Service<'_>>> {
        Box::pin(async move {
            Ok(vec![Service {
                uuid: battery_target().service,
                characteristics: vec![Box::new(self.0) as Box<dyn Characteristic>],
            }])
        })
    }
    fn disconnect(&mut self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test(start_paused = true)]
async fn write_is_attempted_once_and_timeouts_are_flagged_as_unknown() {
    for (hang, kind) in [(false, ErrorKind::Backend), (true, ErrorKind::Timeout)] {
        let probe: &'static WriteProbe = Box::leak(Box::new(WriteProbe {
            hang,
            ..WriteProbe::default()
        }));
        let error = write_target(
            &ProbeConnection(probe),
            battery_target(),
            &[1],
            WriteMode::WithResponse,
            LIMIT,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(error.kind, kind);
        assert_eq!(probe.attempts.load(Ordering::SeqCst), 1);
        if hang {
            assert!(
                error
                    .context
                    .contains("whether the device applied it is unknown")
            );
        }
    }
}

/// A per-test directory under the system temp dir, removed on drop.
struct TempDir(std::path::PathBuf);
impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bluevia-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str, contents: &[u8]) -> std::path::PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn mock_inspect_json() -> Vec<u8> {
    let outcome = execute(
        Command::Inspect {
            id: DeviceId("mock:battery".into()),
            session: SESSION,
            read_all: true,
        },
        &Source::Mock,
    )
    .await
    .unwrap();
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "mock", &outcome).unwrap();
    out
}

async fn replay_read(source: &Source, target: Target) -> std::result::Result<Outcome, Failure> {
    execute(
        Command::Read {
            id: DeviceId("mock:battery".into()),
            target,
            session: SESSION,
        },
        source,
    )
    .await
}

#[tokio::test]
async fn replays_an_inspect_report() {
    let dir = TempDir::new("inspect");
    let source = Source::Replay(vec![dir.file("device.json", &mock_inspect_json().await)]);
    assert_eq!(crate::commands::backend_name(&source), "replay");

    let outcome = replay_read(&source, battery_target()).await.unwrap();
    assert!(matches!(outcome, Outcome::Read { value, .. } if value == [85]));
    let outcome = replay_read(&source, scratch_target()).await.unwrap();
    assert!(matches!(outcome, Outcome::Read { value, .. } if value == [0]));

    let outcome = execute(
        Command::Scan {
            filter: ScanFilter::default(),
            name: None,
            duration: Duration::from_millis(10),
            timeout: LIMIT,
        },
        &source,
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, Outcome::Scan { devices } if devices.len() == 1
            && devices[0].name.as_deref() == Some("Bluevia demo sensor"))
    );
}

#[tokio::test]
async fn replays_a_watch_capture_and_merges_it_with_a_read_result() {
    let (_, recorded) = watch_mock(Format::Ndjson, std::future::pending()).await;
    let read = replay_read(&Source::Mock, battery_target()).await.unwrap();
    let mut read_json = Vec::new();
    render::outcome(&mut read_json, &mut Vec::new(), Format::Json, "mock", &read).unwrap();
    let dir = TempDir::new("watch");
    let source = Source::Replay(vec![
        dir.file("battery.ndjson", &recorded.out),
        dir.file("battery.json", &read_json),
    ]);

    let outcome = replay_read(&source, battery_target()).await.unwrap();
    assert!(matches!(outcome, Outcome::Read { value, .. } if value == [85]));

    let mut values = Vec::new();
    let mut sink = |event: crate::watch::WatchEvent<'_>| {
        if let crate::watch::WatchEvent::Notification { value, .. } = event {
            values.push(value.to_vec());
        }
        Ok(())
    };
    let summary = crate::watch::watch(
        &source,
        &DeviceId("mock:battery".into()),
        battery_target(),
        SESSION,
        None,
        std::future::pending(),
        &mut sink,
    )
    .await;
    // The recording ended with stream_ended, so the replay ends the same way.
    assert_eq!(summary.reason, crate::watch::EndReason::StreamEnded);
    assert_eq!(values, [vec![84], vec![83]]);
    // The capture holds no value for characteristics it did not read.
    let failure = replay_read(&source, scratch_target()).await.err().unwrap();
    assert_eq!(failure.error.kind, ErrorKind::NotFound);
}

const CAPTURE_START: &str = r#"{"type":"start","schema_version":3,"backend":"bluest","device":{"id":"dev","name":null,"rssi":null,"services":[],"manufacturer_data":{},"service_data":{},"connectable":true},"service":"0000180f-0000-1000-8000-00805f9b34fb","characteristic":"00002a19-0000-1000-8000-00805f9b34fb","properties":{"read":false,"write":false,"write_without_response":false,"notify":true,"indicate":false}}"#;

fn capture(lines: &[&str]) -> String {
    let mut text = format!("{CAPTURE_START}\n");
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text
}

fn single_source(text: &str) -> bluevia_mock::NotificationSource {
    let mut recording = crate::replay::Recording::default();
    crate::replay::parse_into(&mut recording, text).unwrap();
    let devices = recording.into_devices().unwrap();
    let characteristic = &devices[0].services[0].characteristics[0];
    characteristic.notification_source.clone().unwrap()
}

#[tokio::test(start_paused = true)]
async fn replay_keeps_recorded_timing_and_stays_open_after_an_interrupted_capture() {
    use crate::watch::{EndReason, stream_notifications};
    let source = single_source(&capture(&[
        r#"{"type":"notification","timestamp":"x","elapsed_ms":0,"value":[1]}"#,
        r#"{"type":"notification","timestamp":"x","elapsed_ms":1500,"value":[2]}"#,
        r#"{"type":"notification","timestamp":"x","elapsed_ms":4000,"value":[3]}"#,
        r#"{"type":"end","reason":"interrupted","notifications":3,"error":null,"cleanup_error":null}"#,
    ]));
    let mut seen = Vec::new();
    let mut sink = |event: crate::watch::WatchEvent<'_>| {
        if let crate::watch::WatchEvent::Notification { value, elapsed, .. } = event {
            seen.push((value[0], elapsed.as_millis()));
        }
        Ok(())
    };
    let mut stream = source();
    let interrupt = std::pin::pin!(std::future::pending::<()>());
    let summary = stream_notifications(
        &mut stream,
        Some(Duration::from_secs(10)),
        interrupt,
        &mut sink,
    )
    .await;
    assert_eq!(seen, [(1, 0), (2, 1500), (3, 4000)]);
    assert_eq!(summary.reason, EndReason::Duration);
}

#[tokio::test(start_paused = true)]
async fn replay_reproduces_a_recorded_stream_failure() {
    let source = single_source(&capture(&[
        r#"{"type":"notification","timestamp":"x","elapsed_ms":5,"value":[1]}"#,
        r#"{"type":"end","reason":"failed","notifications":1,"error":{"code":"disconnected","message":"Disconnected: link lost"},"cleanup_error":null}"#,
    ]));
    use futures_util::StreamExt;
    let mut stream = source();
    assert_eq!(stream.next().await.unwrap().unwrap(), [1]);
    let error = stream.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind, ErrorKind::Disconnected);
    assert!(error.context.contains("replayed from capture"));
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn replay_rejects_inputs_it_cannot_represent() {
    let inspect = String::from_utf8(mock_inspect_json().await).unwrap();
    let write = mock_write(scratch_target(), WriteMode::WithResponse)
        .await
        .unwrap();
    let mut write_json = Vec::new();
    render::outcome(
        &mut write_json,
        &mut Vec::new(),
        Format::Json,
        "mock",
        &write,
    )
    .unwrap();
    let cases: [(&[String], &str); 8] = [
        (
            &[r#"{"schema_version":3,"backend":"mock","devices":[]}"#.into()],
            "scan output has no GATT data",
        ),
        (&[String::from_utf8(write_json).unwrap()], "write results"),
        (
            &[
                r#"{"schema_version":3,"backend":"mock","error":{"code":"timeout","message":"x"}}"#
                    .into(),
            ],
            "failure report",
        ),
        (
            &[inspect.replace("\"schema_version\": 3", "\"schema_version\": 2")],
            "schema_version 2",
        ),
        (
            &[r#"{"type":"notification","timestamp":"x","elapsed_ms":0,"value":[1]}"#.into()],
            "line 1: notification before a start event",
        ),
        (&[capture(&["not json"])], "line 2: not JSON"),
        (
            &[inspect.clone(), inspect.clone()],
            "more than one inspect report",
        ),
        (&[capture(&[]), capture(&[])], "more than one watch capture"),
    ];
    for (files, expected) in cases {
        let mut recording = crate::replay::Recording::default();
        let result = files
            .iter()
            .try_for_each(|text| crate::replay::parse_into(&mut recording, text))
            .and_then(|()| recording.into_devices().map(drop));
        let error = result
            .err()
            .unwrap_or_else(|| panic!("accepted: {expected}"));
        assert!(
            error.context.contains(expected),
            "{expected}: {}",
            error.context
        );
    }

    let dir = TempDir::new("missing");
    let missing = Source::Replay(vec![dir.0.join("nope.json")]);
    let failure = replay_read(&missing, battery_target()).await.err().unwrap();
    assert_eq!(failure.error.kind, ErrorKind::InvalidInput);
    assert!(failure.error.context.contains("cannot read replay file"));
}

#[test]
fn replay_flag_rules() {
    let options = run_options(&["--replay", "a.json", "--replay", "b.ndjson", "scan"]);
    assert_eq!(
        options.source,
        Source::Replay(vec!["a.json".into(), "b.ndjson".into()])
    );
    assert!(parse_args(&["--mock", "--replay", "a.json", "scan"]).is_err());
    assert!(parse_args(&["--replay"]).is_err());
    let error = parse_args(&[
        "--replay",
        "a.json",
        "write",
        "device",
        "--service",
        "180f",
        "--characteristic",
        "2a19",
        "--hex",
        "01",
        "--mode",
        "with-response",
    ])
    .unwrap_err();
    assert!(error.message.contains("write is unavailable with --replay"));
}

const SCRATCH: &str = "b1e0a000-0000-4000-8000-000000000001 b1e0a000-0000-4000-8000-000000000002";

#[test]
fn parses_exchange_scripts() {
    use crate::exchange::{Step, parse_script};
    let script = parse_script(&format!(
        "# hello\n\nsubscribe 180f 2a19\nwrite without-response {SCRATCH} AA 07 00 01\n  wait 1500ms  \nwrite with-response {SCRATCH} 0x0102\n"
    ))
    .unwrap();
    assert_eq!(script.subscriptions, [battery_target()]);
    assert_eq!(
        script.steps,
        [
            Step::Write {
                target: scratch_target(),
                mode: WriteMode::WithoutResponse,
                value: vec![0xaa, 0x07, 0x00, 0x01],
            },
            Step::Wait(Duration::from_millis(1500)),
            Step::Write {
                target: scratch_target(),
                mode: WriteMode::WithResponse,
                value: vec![1, 2],
            },
        ]
    );
    for (text, expected) in [
        ("", "script is empty"),
        ("# only a comment", "script is empty"),
        (
            "wait 1s\nsubscribe 180f 2a19",
            "line 2: subscribe must come before",
        ),
        (
            "subscribe 180f 2a19\nsubscribe 180f 2a19",
            "line 2: duplicate subscription",
        ),
        ("subscribe 180f", "line 1: expected: subscribe"),
        ("subscribe 180f nope", "line 1: 'nope' is not a UUID"),
        ("wait", "line 1: expected: wait"),
        ("wait 5", "line 1: wait requires a duration"),
        ("wait 6m", "line 1: wait must be at most 5m"),
        ("write fast 180f 2a19 01", "line 1: write mode must be"),
        (
            "write with-response 180f 2a19",
            "line 1: expected: write MODE",
        ),
        ("write with-response 180f 2a19 0g", "line 1: write value"),
        ("send 01", "line 1: unknown keyword send"),
    ] {
        let error = parse_script(text).unwrap_err();
        assert!(error.contains(expected), "{text:?}: {error}");
    }
}

#[test]
fn exchange_plan_lists_every_byte_without_connecting() {
    let script = crate::exchange::parse_script(&format!(
        "subscribe 180f 2a19\nwrite without-response {SCRATCH} aa 07\nwait 2s\n"
    ))
    .unwrap();
    let plan = crate::exchange::plan(&DeviceId("dev".into()), &script);
    assert!(plan.starts_with("Plan for dev (dry run: nothing connected or sent)\n"));
    assert!(plan.contains("  subscribe  180f/2a19\n"));
    assert!(plan.contains("without-response b1e0a000-0000-4000-8000-000000000001/b1e0a000-0000-4000-8000-000000000002  aa 07  (2 bytes)"));
    assert!(plan.contains("  wait       2s\n"));
    assert!(plan.ends_with("1 subscription(s), 1 write(s), 2 step(s)\n"));
}

#[test]
fn parses_exchange_options() {
    let options = run_options(&["exchange", "dev", "--script", "s.txt", "--dry-run"]);
    assert!(matches!(
        options.command,
        Command::Exchange { id, script, dry_run: true, .. }
            if id.0 == "dev" && script == std::path::Path::new("s.txt")
    ));
    for args in [
        vec!["exchange", "dev"],
        vec!["exchange", "dev", "--script", "a", "--script", "b"],
        vec!["exchange", "dev", "--script", "a", "--format", "json"],
        vec!["exchange", "dev", "--script", "a", "--hex", "01"],
        vec!["--replay", "x.json", "exchange", "dev", "--script", "a"],
        vec![
            "watch",
            "dev",
            "--service",
            "180f",
            "--characteristic",
            "2a19",
            "--dry-run",
        ],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
    assert!(matches!(
        parse_args(&["help", "exchange"]),
        Ok(Parsed::Help(t)) if t.help().contains("--dry-run")
    ));
}

async fn mock_exchange(
    text: &str,
    interrupt: impl std::future::Future<Output = ()>,
) -> (crate::exchange::ExchangeSummary, Recorded) {
    let script = crate::exchange::parse_script(text).unwrap();
    let mut recorded = Recorded::default();
    let summary = {
        let mut sink = |event: crate::exchange::ExchangeEvent<'_>| {
            render::exchange_event(
                &mut recorded.out,
                &mut recorded.status,
                Format::Ndjson,
                "mock",
                &event,
            )
        };
        crate::exchange::exchange(
            &Source::Mock,
            &DeviceId("mock:battery".into()),
            SESSION,
            &script,
            interrupt,
            &mut sink,
        )
        .await
    };
    render::exchange_end(
        &mut recorded.out,
        &mut recorded.status,
        Format::Ndjson,
        "mock",
        &summary,
    )
    .unwrap();
    (summary, recorded)
}

#[tokio::test]
async fn exchange_records_writes_and_notifications_on_one_connection() {
    use crate::exchange::ExchangeEnd;
    let (summary, recorded) = mock_exchange(
        &format!(
            "subscribe 180f 2a19\nwrite with-response {SCRATCH} aa 07\nwait 20ms\nwrite without-response {SCRATCH} 01\n"
        ),
        std::future::pending(),
    )
    .await;
    assert_eq!(summary.reason, ExchangeEnd::Completed);
    assert!(summary.succeeded());
    assert_eq!((summary.writes, summary.notifications), (2, 2));
    assert!(summary.cleanup_error.is_none());
    let lines = recorded.lines();
    let types: Vec<_> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(types.first(), Some(&"start"));
    assert_eq!(types.last(), Some(&"end"));
    assert_eq!(types.iter().filter(|t| **t == "write").count(), 2);
    assert_eq!(types.iter().filter(|t| **t == "notification").count(), 2);
    assert_eq!(lines[0]["kind"], "exchange");
    assert_eq!(
        lines[0]["subscriptions"][0]["characteristic"],
        "00002a19-0000-1000-8000-00805f9b34fb"
    );
    let writes: Vec<_> = lines.iter().filter(|l| l["type"] == "write").collect();
    assert_eq!(writes[0]["value"], serde_json::json!([0xaa, 0x07]));
    assert_eq!(writes[0]["mode"], "with_response");
    assert_eq!(writes[1]["mode"], "without_response");
    let notification = lines.iter().find(|l| l["type"] == "notification").unwrap();
    assert_eq!(
        notification["service"],
        "0000180f-0000-1000-8000-00805f9b34fb"
    );
    let end = lines.last().unwrap();
    assert_eq!(end["reason"], "completed");
    assert_eq!(end["writes"], 2);
}

#[tokio::test]
async fn exchange_checks_every_target_before_sending_anything() {
    use crate::exchange::ExchangeEnd;
    for (text, kind) in [
        (
            format!("write with-response {SCRATCH} 01\nwrite with-response 180f 2a19 01"),
            ErrorKind::Unsupported,
        ),
        (
            format!("write with-response {SCRATCH} 01\nwrite with-response 180f 2a1a 01"),
            ErrorKind::NotFound,
        ),
        (
            format!("subscribe {SCRATCH}\nwait 1ms"),
            ErrorKind::Unsupported,
        ),
    ] {
        let (summary, recorded) = mock_exchange(&text, std::future::pending()).await;
        assert_eq!(summary.reason, ExchangeEnd::Failed, "{text}");
        assert_eq!(summary.error.unwrap().kind, kind, "{text}");
        assert_eq!(summary.writes, 0, "{text}");
        let lines = recorded.lines();
        assert_eq!(lines.len(), 1, "only an end event: {text}");
        assert_eq!(lines[0]["writes"], 0);
    }
}

#[tokio::test(start_paused = true)]
async fn exchange_interrupt_stops_before_later_writes() {
    use crate::exchange::ExchangeEnd;
    let (summary, recorded) = mock_exchange(
        &format!("write with-response {SCRATCH} 01\nwait 60s\nwrite with-response {SCRATCH} 02"),
        tokio::time::sleep(Duration::from_secs(5)),
    )
    .await;
    assert_eq!(summary.reason, ExchangeEnd::Interrupted);
    assert!(summary.succeeded());
    assert_eq!(summary.writes, 1);
    assert_eq!(recorded.lines().last().unwrap()["reason"], "interrupted");
}

#[tokio::test]
async fn replay_rejects_exchange_captures() {
    let (_, recorded) =
        mock_exchange("subscribe 180f 2a19\nwait 1ms", std::future::pending()).await;
    let mut recording = crate::replay::Recording::default();
    let error =
        crate::replay::parse_into(&mut recording, std::str::from_utf8(&recorded.out).unwrap())
            .unwrap_err();
    assert!(
        error
            .context
            .contains("exchange captures cannot be replayed yet")
    );
}

/// A fake OPO device: writes to the command characteristic queue canned replies on the
/// response characteristic, keyed by the exact bytes written.
#[derive(Default)]
struct OpoFake {
    replies: Vec<(Vec<u8>, Vec<Vec<u8>>)>,
    written: std::sync::Mutex<Vec<Vec<u8>>>,
    queue: std::sync::Mutex<VecDeque<Vec<u8>>>,
    waker: std::sync::Mutex<Option<std::task::Waker>>,
}

struct OpoCharacteristic(Arc<OpoFake>, bool);
impl Characteristic for OpoCharacteristic {
    fn uuid(&self) -> Uuid {
        Uuid::from_u128(if self.1 {
            bluevia_opo::COMMAND
        } else {
            bluevia_opo::RESPONSE
        })
    }
    fn properties(&self) -> Properties {
        if self.1 {
            Properties {
                write: true,
                write_without_response: true,
                ..Properties::default()
            }
        } else {
            Properties {
                read: true,
                notify: true,
                ..Properties::default()
            }
        }
    }
    fn read(&self) -> Operation<'_, Vec<u8>> {
        Box::pin(async { Ok(vec![]) })
    }
    fn write<'a>(&'a self, value: &'a [u8], _: WriteMode) -> Operation<'a, ()> {
        Box::pin(async move {
            let fake = &self.0;
            fake.written.lock().unwrap().push(value.to_vec());
            if let Some((_, replies)) = fake.replies.iter().find(|(trigger, _)| trigger == value) {
                fake.queue.lock().unwrap().extend(replies.iter().cloned());
                if let Some(waker) = fake.waker.lock().unwrap().take() {
                    waker.wake();
                }
            }
            Ok(())
        })
    }
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>> {
        let fake = self.0.clone();
        Box::pin(async move {
            let stream = futures_util::stream::poll_fn(move |cx| {
                if let Some(value) = fake.queue.lock().unwrap().pop_front() {
                    return std::task::Poll::Ready(Some(Ok(value)));
                }
                *fake.waker.lock().unwrap() = Some(cx.waker().clone());
                std::task::Poll::Pending
            });
            Ok(Box::pin(stream) as Events<'_, Vec<u8>>)
        })
    }
}

struct OpoConnection(Arc<OpoFake>);
impl Connection for OpoConnection {
    fn device_name(&self) -> Option<&str> {
        Some("OnePlus Nord Buds 4")
    }

    fn services(&self) -> Operation<'_, Vec<Service<'_>>> {
        Box::pin(async move {
            Ok(vec![Service {
                uuid: Uuid::from_u128(bluevia_opo::SERVICE),
                characteristics: vec![
                    Box::new(OpoCharacteristic(self.0.clone(), true)) as Box<dyn Characteristic>,
                    Box::new(OpoCharacteristic(self.0.clone(), false)),
                ],
            }])
        })
    }
    fn disconnect(&mut self) -> Operation<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

const NORD_HELLO_REPLY: [u8; 18] = [
    0xaa, 0x10, 0x00, 0x00, 0x00, 0x81, 0x23, 0x09, 0x00, 0x00, 0xff, 0x77, 0xd0, 0xab, 0x45, 0x14,
    0x02, 0x8e,
];
const NORD_BATTERY_REPLY: [u8; 17] = [
    0xaa, 0x0f, 0x00, 0x00, 0x06, 0x81, 0x25, 0x08, 0x00, 0x00, 0x03, 0x01, 0x64, 0x02, 0x64, 0x03,
    0x00,
];

fn nord_fake() -> Arc<OpoFake> {
    Arc::new(OpoFake {
        replies: vec![
            // An unrelated frame and garbage first: the query must skip both.
            (
                bluevia_opo::CAPABILITIES_QUERY.to_vec(),
                vec![
                    vec![0x01, 0x02],
                    NORD_BATTERY_REPLY.to_vec(),
                    NORD_HELLO_REPLY.to_vec(),
                ],
            ),
            (
                bluevia_opo::battery_query(),
                vec![NORD_BATTERY_REPLY.to_vec()],
            ),
        ],
        ..OpoFake::default()
    })
}

#[tokio::test]
async fn opo_battery_sends_only_the_verified_frames_and_parses_the_reply() {
    use crate::battery::{Protocol, query};
    let fake = nord_fake();
    let report = query(&OpoConnection(fake.clone()), true, LIMIT)
        .await
        .unwrap();
    assert_eq!(report.protocol, Protocol::Opo);
    let levels: Vec<_> = report
        .components
        .iter()
        .map(|c| (c.id, c.name, c.percent))
        .collect();
    assert_eq!(
        levels,
        [
            (Some(1), Some("left"), 100),
            (Some(2), Some("right"), 100),
            (Some(3), Some("case"), 0)
        ]
    );
    assert_eq!(report.raw, NORD_BATTERY_REPLY);
    assert_eq!(
        *fake.written.lock().unwrap(),
        [
            vec![0xaa, 0x07, 0x00, 0x00, 0x00, 0x01, 0x23, 0x00, 0x00],
            vec![0xaa, 0x07, 0x00, 0x00, 0x06, 0x01, 0x25, 0x00, 0x00],
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn opo_battery_stops_after_hello_when_no_reply_arrives() {
    let fake = Arc::new(OpoFake::default());
    let error = crate::battery::query(&OpoConnection(fake.clone()), true, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert!(error.context.contains("no capabilities reply within 10s"));
    assert_eq!(
        fake.written.lock().unwrap().len(),
        1,
        "battery query never sent"
    );
}

#[tokio::test]
async fn opo_battery_refuses_to_write_to_recordings() {
    let fake = nord_fake();
    let error = crate::battery::query(&OpoConnection(fake.clone()), false, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(fake.written.lock().unwrap().is_empty());
}

#[tokio::test]
async fn battery_falls_back_to_the_battery_service_and_renders() {
    let outcome = execute(
        Command::Battery {
            id: DeviceId("mock:battery".into()),
            session: SESSION,
        },
        &Source::Mock,
    )
    .await
    .unwrap();
    assert!(outcome.complete());
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "mock", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Source   Battery Service (180f)\n"));
    assert!(text.contains("Battery  85%\n"));
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "mock", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["protocol"], "battery_service");
    assert_eq!(json["components"][0]["percent"], 85);
    assert!(json["components"][0]["id"].is_null());
}

#[tokio::test]
async fn battery_text_names_opo_components() {
    let report = crate::battery::query(&OpoConnection(nord_fake()), true, LIMIT)
        .await
        .unwrap();
    let outcome = Outcome::Battery {
        device: crate::commands::Peer::Ble(Box::new(advertised("dev").advertisement)),
        report,
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "bluest", &outcome).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        // Captured with both buds out of the case: the case reports 0, meaning unknown.
        "Device   dev\nSource   OPO protocol (OnePlus/OPPO)\nLeft     100%\nRight    100%\nCase     unknown (no bud in the case)\n"
    );
}

#[tokio::test]
async fn battery_reports_devices_without_a_battery_source() {
    let error = crate::battery::query(&TestConnection::new(vec![]), true, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert!(error.context.contains("no supported battery source"));
    assert!(matches!(
        run_options(&["battery", "dev", "--timeout", "3s"]).command,
        Command::Battery { id, session } if id.0 == "dev" && session.timeout == Duration::from_secs(3)
    ));
    assert!(parse_args(&["battery", "dev", "--format", "ndjson"]).is_err());
    assert!(parse_args(&["battery", "dev", "--read-all"]).is_err());
}

fn fake_answering_battery_with(reply: Vec<u8>) -> Arc<OpoFake> {
    Arc::new(OpoFake {
        replies: vec![
            (
                bluevia_opo::CAPABILITIES_QUERY.to_vec(),
                vec![NORD_HELLO_REPLY.to_vec()],
            ),
            (bluevia_opo::battery_query(), vec![reply]),
        ],
        ..OpoFake::default()
    })
}

#[tokio::test]
async fn battery_shows_the_inferred_charging_bit() {
    // Left reports 0xe4 (charging bit + 100), right 0x64, case 0x32.
    let reply = vec![
        0xaa, 0x0f, 0x00, 0x00, 0x06, 0x81, 0x25, 0x08, 0x00, 0x00, 0x03, 0x01, 0xe4, 0x02, 0x64,
        0x03, 0x32,
    ];
    let report = crate::battery::query(
        &OpoConnection(fake_answering_battery_with(reply)),
        true,
        LIMIT,
    )
    .await
    .unwrap();
    let outcome = Outcome::Battery {
        device: crate::commands::Peer::Ble(Box::new(advertised("dev").advertisement)),
        report,
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "bluest", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Left     100% (charging)\n"), "{text}");
    assert!(text.contains("Right    100%\n"));
    assert!(text.contains("Case     50%\n"));
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "bluest", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["components"][0]["charging"], true);
    assert_eq!(json["components"][1]["charging"], false);
}

#[tokio::test]
async fn unparsable_battery_replies_keep_their_raw_bytes() {
    let reply = vec![
        0xaa, 0x0b, 0x00, 0x00, 0x06, 0x81, 0x25, 0x04, 0x00, 0x00, 0x01, 0x01, 0xff,
    ];
    let error = crate::battery::query(
        &OpoConnection(fake_answering_battery_with(reply)),
        true,
        LIMIT,
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Backend);
    assert!(
        error
            .context
            .contains("raw reply: aa 0b 00 00 06 81 25 04 00 00 01 01 ff"),
        "{}",
        error.context
    );
}

fn h(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

const Q40: &str = "aa 09 00 00 0c 01 40 02 00 01 01";
const Q42: &str = "aa 09 00 00 0c 01 42 02 00 01 01";
const Q44: &str = "aa 09 00 00 0c 01 44 02 00 01 01";
const SET41_NOISE_CANCELLING: &str = "aa 0a 00 00 04 04 41 03 00 01 01 02";

fn mode_reply(sequence: u8, mode: u8) -> Vec<u8> {
    h(&format!(
        "aa 0b 00 00 0c 81 {sequence:02x} 04 00 00 01 01 {mode:02x}"
    ))
}

fn anc_fake(replies: Vec<(&str, Vec<Vec<u8>>)>) -> Arc<OpoFake> {
    let mut all = vec![(
        bluevia_opo::CAPABILITIES_QUERY.to_vec(),
        vec![NORD_HELLO_REPLY.to_vec()],
    )];
    all.extend(replies.into_iter().map(|(trigger, r)| (h(trigger), r)));
    Arc::new(OpoFake {
        replies: all,
        ..OpoFake::default()
    })
}

fn written(fake: &OpoFake) -> Vec<Vec<u8>> {
    fake.written.lock().unwrap().clone()
}

#[tokio::test]
async fn anc_reads_the_mode_without_setting_anything() {
    let fake = anc_fake(vec![(Q40, vec![mode_reply(0x40, 0x01)])]);
    let report = crate::anc::run(&OpoConnection(fake.clone()), None, LIMIT)
        .await
        .unwrap();
    assert_eq!(
        report.mode.mode,
        Some(bluevia_device::feature::NoiseMode::Off)
    );
    assert!(!report.changed);
    assert_eq!(
        written(&fake),
        [bluevia_opo::CAPABILITIES_QUERY.to_vec(), h(Q40)]
    );
}

#[tokio::test(start_paused = true)]
async fn anc_sets_the_mode_and_confirms_it_by_reading_back() {
    use bluevia_device::feature::NoiseMode;
    let fake = anc_fake(vec![
        (Q40, vec![mode_reply(0x40, 0x01)]),
        (
            SET41_NOISE_CANCELLING,
            vec![h("aa 08 00 00 04 84 41 01 00 00")],
        ),
        (Q42, vec![mode_reply(0x42, 0x10)]),
    ]);
    let report = crate::anc::run(&OpoConnection(fake.clone()), Some(NoiseMode::On), LIMIT)
        .await
        .unwrap();
    assert!(report.changed);
    assert_eq!(report.previous.unwrap().mode, Some(NoiseMode::Off));
    assert_eq!(report.mode.mode, Some(NoiseMode::On));
    assert_eq!(report.mode.raw, [0x10]);
    // Byte for byte the exchange verified on Nord Buds 4.
    assert_eq!(
        written(&fake),
        [
            bluevia_opo::CAPABILITIES_QUERY.to_vec(),
            h(Q40),
            h(SET41_NOISE_CANCELLING),
            h(Q42)
        ]
    );
}

#[tokio::test]
async fn anc_does_not_set_a_mode_that_is_already_active() {
    let fake = anc_fake(vec![(Q40, vec![mode_reply(0x40, 0x10)])]);
    let report = crate::anc::run(
        &OpoConnection(fake.clone()),
        Some(bluevia_device::feature::NoiseMode::On),
        LIMIT,
    )
    .await
    .unwrap();
    assert!(!report.changed);
    assert_eq!(
        written(&fake),
        [bluevia_opo::CAPABILITIES_QUERY.to_vec(), h(Q40)]
    );
}

#[tokio::test(start_paused = true)]
async fn anc_reads_back_once_more_before_giving_up() {
    use bluevia_device::feature::NoiseMode;
    let ack = vec![h("aa 08 00 00 04 84 41 01 00 00")];
    // Late switch: second read-back confirms.
    let fake = anc_fake(vec![
        (Q40, vec![mode_reply(0x40, 0x01)]),
        (SET41_NOISE_CANCELLING, ack.clone()),
        (Q42, vec![mode_reply(0x42, 0x01)]),
        (Q44, vec![mode_reply(0x44, 0x10)]),
    ]);
    let report = crate::anc::run(&OpoConnection(fake.clone()), Some(NoiseMode::On), LIMIT)
        .await
        .unwrap();
    assert_eq!(report.mode.mode, Some(NoiseMode::On));
    assert_eq!(written(&fake).len(), 5);
    // Never switches: fails after exactly two read-backs, without resending the set.
    let fake = anc_fake(vec![
        (Q40, vec![mode_reply(0x40, 0x01)]),
        (SET41_NOISE_CANCELLING, ack),
        (Q42, vec![mode_reply(0x42, 0x01)]),
        (Q44, vec![mode_reply(0x44, 0x01)]),
    ]);
    let error = crate::anc::run(&OpoConnection(fake.clone()), Some(NoiseMode::On), LIMIT)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Backend);
    assert!(
        error
            .context
            .contains("acknowledged on but still report off")
    );
    let sets = written(&fake)
        .iter()
        .filter(|w| **w == h(SET41_NOISE_CANCELLING))
        .count();
    assert_eq!(sets, 1);
}

#[tokio::test]
async fn anc_reports_rejections_and_unknown_modes_with_raw_bytes() {
    let fake = anc_fake(vec![
        (Q40, vec![mode_reply(0x40, 0x01)]),
        (
            SET41_NOISE_CANCELLING,
            vec![h("aa 08 00 00 04 84 41 01 00 02")],
        ),
    ]);
    let error = crate::anc::run(
        &OpoConnection(fake),
        Some(bluevia_device::feature::NoiseMode::On),
        LIMIT,
    )
    .await
    .unwrap_err();
    assert!(error.context.contains("status 0x02"), "{}", error.context);
    assert!(
        error
            .context
            .contains("raw reply: aa 08 00 00 04 84 41 01 00 02")
    );

    let fake = anc_fake(vec![(Q40, vec![mode_reply(0x40, 0x08)])]);
    let report = crate::anc::run(&OpoConnection(fake), None, LIMIT)
        .await
        .unwrap();
    assert_eq!(report.mode.mode, None);
    assert_eq!(report.mode.describe(), "unknown (0x08)");

    let error = crate::anc::run(&TestConnection::new(vec![]), None, LIMIT)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
}

#[tokio::test(start_paused = true)]
async fn anc_renders_text_and_json() {
    use bluevia_device::feature::NoiseMode;
    let fake = anc_fake(vec![
        (Q40, vec![mode_reply(0x40, 0x01)]),
        (
            SET41_NOISE_CANCELLING,
            vec![h("aa 08 00 00 04 84 41 01 00 00")],
        ),
        (Q42, vec![mode_reply(0x42, 0x10)]),
    ]);
    let report = crate::anc::run(&OpoConnection(fake), Some(NoiseMode::On), LIMIT)
        .await
        .unwrap();
    let outcome = Outcome::Anc {
        device: crate::commands::Peer::Ble(Box::new(advertised("dev").advertisement)),
        report,
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "bluest", &outcome).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Device   dev\nNoise    on (was off)\n"
    );
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "bluest", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["mode"], "on");
    assert_eq!(json["reported"], 0x10);
    assert_eq!(json["raw"], serde_json::json!([0x10]));
    assert_eq!(json["protocol"], "opo");
    assert_eq!(json["previous"]["mode"], "off");
    assert_eq!(json["previous"]["raw"], serde_json::json!([0x01]));
    assert_eq!(json["requested"], "on");
    assert_eq!(json["changed"], true);
}

#[test]
fn parses_anc_options() {
    use bluevia_device::feature::NoiseMode;
    assert!(matches!(
        run_options(&["anc", "dev"]).command,
        Command::Anc { id, mode: None, .. } if id.0 == "dev"
    ));
    for (word, expected) in [
        ("on", NoiseMode::On),
        ("off", NoiseMode::Off),
        ("transparency", NoiseMode::Transparency),
    ] {
        assert!(matches!(
            run_options(&["anc", "dev", word]).command,
            Command::Anc { mode: Some(m), .. } if m == expected
        ));
    }
    for args in [
        vec!["anc"],
        vec!["anc", "dev", "loud"],
        vec!["anc", "dev", "on", "extra"],
        vec!["anc", "dev", "--format", "ndjson"],
        vec!["anc", "dev", "--read-all"],
        vec!["--replay", "x.json", "anc", "dev"],
        vec!["battery", "dev", "on"],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
    assert!(matches!(
        parse_args(&["help", "anc"]),
        Ok(Parsed::Help(t)) if t.help().contains("transparency")
    ));
}

const NORD_GESTURE_REPLY: &str = "aa 69 00 00 08 81 a0 62 00 00 18 01 01 01 00 01 01 02 06 01 01 03 05 01 01 04 08 01 01 05 00 01 01 06 00 02 01 01 00 02 01 02 06 02 01 03 05 02 01 04 08 02 01 05 00 02 01 06 00 01 06 01 00 01 06 02 1d 01 06 03 00 01 06 04 00 01 06 05 00 01 06 06 1c 02 06 01 00 02 06 02 1d 02 06 03 00 02 06 04 00 02 06 05 00 02 06 06 1c";

#[tokio::test]
async fn gestures_sends_only_hello_and_the_query_and_renders_a_table() {
    let fake = anc_fake(vec![(
        "aa 07 00 00 08 01 a0 00 00",
        vec![h(NORD_GESTURE_REPLY)],
    )]);
    let report = crate::gestures::read(&OpoConnection(fake.clone()), LIMIT)
        .await
        .unwrap();
    assert_eq!(report.bindings.len(), 24);
    assert_eq!(
        written(&fake),
        [
            bluevia_opo::CAPABILITIES_QUERY.to_vec(),
            h("aa 07 00 00 08 01 a0 00 00")
        ]
    );
    let outcome = Outcome::Gestures {
        device: Box::new(advertised("dev").advertisement),
        report,
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "bluest", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    let expected_rows = [
        "Not in a call",
        "  Gesture                 Left                              Right",
        "  single tap              none                              none",
        "  double tap              next song                         next song",
        "  triple tap              previous song                     previous song",
        "  press and hold          noise cancelling / transparency   noise cancelling / transparency",
        "  gesture 0x05            none                              none",
        "  touch and hold longer   none                              none",
        "In a call",
        "  double tap              answer/end call                   answer/end call",
        "  touch and hold longer   reject/end call                   reject/end call",
    ];
    for row in expected_rows {
        assert!(
            text.lines().any(|line| line == row),
            "missing {row:?} in\n{text}"
        );
    }
    assert!(text.lines().all(|line| line == line.trim_end()));

    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "bluest", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["bindings"].as_array().unwrap().len(), 24);
    assert_eq!(json["bindings"][1]["action_name"], "next song");
    assert_eq!(json["bindings"][1]["side_name"], "left");
    assert!(json["bindings"][4]["gesture_name"].is_null());
    assert_eq!(json["raw"].as_array().unwrap().len(), 107);
}

#[tokio::test]
async fn gestures_keep_raw_bytes_when_the_reply_is_malformed() {
    let fake = anc_fake(vec![(
        "aa 07 00 00 08 01 a0 00 00",
        vec![h("aa 0c 00 00 08 81 a0 05 00 00 02 01 01 01")],
    )]);
    let error = crate::gestures::read(&OpoConnection(fake), LIMIT)
        .await
        .unwrap_err();
    assert!(
        error.context.contains("announces 2 entries"),
        "{}",
        error.context
    );
    assert!(error.context.contains("raw reply: aa 0c 00 00 08 81 a0"));
    let error = crate::gestures::read(&TestConnection::new(vec![]), LIMIT)
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
}

#[test]
fn parses_gestures_options() {
    assert!(matches!(
        run_options(&["gestures", "dev"]).command,
        Command::Gestures { id, .. } if id.0 == "dev"
    ));
    for args in [
        vec!["gestures"],
        vec!["gestures", "dev", "next"],
        vec!["gestures", "dev", "--format", "ndjson"],
        vec!["--replay", "x.json", "gestures", "dev"],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
}

fn held_battery_device(id: &str, level: u8) -> bluevia_mock::MockDevice {
    use bluevia_mock::{MockCharacteristic, MockDevice, MockService};
    let mut advertisement = advertised(id).advertisement;
    advertisement.name = Some("Held headphones".into());
    advertisement.system_connected = true;
    MockDevice {
        advertisement,
        services: vec![MockService {
            uuid: battery_target().service,
            characteristics: vec![MockCharacteristic::new(
                battery_target().characteristic,
                Properties {
                    read: true,
                    ..Properties::default()
                },
                vec![level],
            )],
        }],
    }
}

#[tokio::test(start_paused = true)]
async fn find_device_uses_devices_the_os_holds_without_scanning() {
    let adapter = bluevia_mock::MockAdapter::new(vec![held_battery_device("held", 42)]);
    let started = tokio::time::Instant::now();
    let device = find_device(&adapter, &DeviceId("held".into()), LIMIT)
        .await
        .unwrap();
    assert_eq!(started.elapsed(), Duration::ZERO);
    assert!(device.advertisement.system_connected);
    assert!(!adapter.is_scanning());
    // The held device is usable like an advertised one.
    let mut connection = device.device.connect().await.unwrap();
    let report = crate::battery::query(connection.as_ref(), true, LIMIT)
        .await
        .unwrap();
    assert_eq!(report.components[0].percent, 42);
    connection.disconnect().await.unwrap();
}

#[tokio::test]
async fn held_devices_are_absent_from_scans_and_need_a_matching_service() {
    use bluevia_core::Adapter;
    let adapter = bluevia_mock::MockAdapter::new(vec![held_battery_device("held", 42)]);
    let devices = bluevia_device::discovery::scan(
        &adapter,
        &ScanFilter::default(),
        Duration::from_millis(10),
        &crate::timer::TokioTimer::new(),
    )
    .await
    .unwrap();
    assert!(devices.is_empty(), "a held device does not advertise");
    let lookup = bluevia_device::discovery::lookup_services();
    assert_eq!(adapter.connected(&lookup).await.unwrap().len(), 1);
    let unrelated = [Uuid::from_u128(0x1234)];
    assert!(adapter.connected(&unrelated).await.unwrap().is_empty());
}

#[test]
fn scan_results_merge_and_render_held_devices() {
    let adapter = bluevia_mock::MockAdapter::new(vec![held_battery_device("held", 42)]);
    let held = futures_util::FutureExt::now_or_never(bluevia_core::Adapter::connected(
        &adapter,
        &bluevia_device::discovery::lookup_services(),
    ))
    .unwrap()
    .unwrap();
    let mut devices = vec![advertised("both").advertisement];
    let mut both = held_battery_device("both", 1);
    both.advertisement.name = None;
    let both_held = bluevia_mock::MockAdapter::new(vec![both]);
    let both_held = futures_util::FutureExt::now_or_never(bluevia_core::Adapter::connected(
        &both_held,
        &bluevia_device::discovery::lookup_services(),
    ))
    .unwrap()
    .unwrap();
    bluevia_device::discovery::merge_held(&mut devices, both_held);
    bluevia_device::discovery::merge_held(&mut devices, held);
    assert_eq!(devices.len(), 2);
    assert!(devices.iter().all(|d| d.system_connected));

    let outcome = Outcome::Scan { devices };
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "bluest", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("held  Held headphones"), "{text}");
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "bluest", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["devices"][1]["system_connected"], true);
}

#[test]
fn advertisements_from_older_captures_default_to_not_held() {
    let advertisement: Advertisement = serde_json::from_str(
        r#"{"id":"dev","name":null,"rssi":null,"services":[],"manufacturer_data":{},"service_data":{},"connectable":true}"#,
    )
    .unwrap();
    assert!(!advertisement.system_connected);
}

#[test]
fn parses_paired_options() {
    assert!(matches!(
        run_options(&["paired"]).command,
        Command::Paired { timeout } if timeout == Duration::from_secs(10)
    ));
    for args in [
        vec!["paired", "extra"],
        vec!["paired", "--name", "x"],
        vec!["--replay", "x.json", "paired"],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
}

#[tokio::test]
async fn paired_is_refused_for_synthetic_sources() {
    let failure = execute(
        Command::Paired {
            timeout: Duration::from_secs(1),
        },
        &Source::Mock,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(failure.error.kind, ErrorKind::Unsupported);
}

#[test]
fn paired_devices_render_as_text_and_json() {
    use bluevia_core::classic::ClassicDevice;
    let outcome = Outcome::Paired {
        devices: vec![
            ClassicDevice {
                address: "00-11-22-33-44-55".into(),
                name: Some("Headphones".into()),
                connected: true,
            },
            ClassicDevice {
                address: "66-77-88-99-aa-bb".into(),
                name: None,
                connected: false,
            },
        ],
    };
    let (mut out, mut status) = (Vec::new(), Vec::new());
    render::outcome(&mut out, &mut status, Format::Text, "bluest", &outcome).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "ADDRESS            CONN  NAME\n\
         00-11-22-33-44-55  yes   Headphones\n\
         66-77-88-99-aa-bb  no    -\n"
    );
    assert_eq!(String::from_utf8(status).unwrap(), "2 paired devices\n");
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "bluest", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["devices"][0]["connected"], true);
    assert!(json["devices"][1]["name"].is_null());
}

#[test]
fn bluetooth_addresses_go_to_classic_devices_only_natively() {
    for id in ["00-00-5e-00-53-01", "00:00:5E:00:53:01"] {
        assert!(is_classic_address(id), "{id}");
    }
    for id in [
        "dev",
        "00-00-5e-00-53",
        "00-00-5e-00-53-0g",
        "00-00-5e-00-53-01-00",
        "0000180f-0000-1000-8000-00805f9b34fb",
    ] {
        assert!(!is_classic_address(id), "{id}");
    }
    let id = DeviceId("00-00-5e-00-53-01".into());
    let Command::Battery { session, .. } = run_options(&["battery", "dev"]).command else {
        panic!("battery parses as battery");
    };
    let battery = Command::Battery {
        id: id.clone(),
        session,
    };
    assert!(!is_classic_target(&Source::Mock, &id));
    assert_eq!(backend_for(&battery, &Source::Mock), "mock");
    let native = if cfg!(all(feature = "native", target_os = "macos")) {
        "iobluetooth"
    } else {
        "bluest"
    };
    assert_eq!(backend_for(&battery, &Source::Native), native);
}

fn sony_headphone() -> Peer {
    Peer::Classic(bluevia_core::classic::ClassicDevice {
        address: "00-00-5e-00-53-01".into(),
        name: Some("WH-1000XM5".into()),
        connected: true,
    })
}

#[test]
fn sony_battery_renders_text_and_json() {
    use bluevia_device::feature::{BatteryComponent, BatteryStatus, Protocol};
    let component = |name, percent, charging| BatteryComponent {
        id: None,
        name: Some(name),
        percent,
        charging: Some(charging),
        known: true,
    };
    let outcome = Outcome::Battery {
        device: sony_headphone(),
        report: BatteryStatus {
            protocol: Protocol::Sony,
            components: vec![component("left", 70, false), component("right", 80, true)],
            raw: h("23 01 46 00 50 01"),
        },
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(
        &mut out,
        &mut Vec::new(),
        Format::Text,
        "iobluetooth",
        &outcome,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Device   00-00-5e-00-53-01 (WH-1000XM5)\nSource   Sony protocol (RFCOMM)\n\
         Left     70%\nRight    80% (charging)\n"
    );
    let mut out = Vec::new();
    render::outcome(
        &mut out,
        &mut Vec::new(),
        Format::Json,
        "iobluetooth",
        &outcome,
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["backend"], "iobluetooth");
    assert_eq!(json["protocol"], "sony");
    assert_eq!(json["device"]["address"], "00-00-5e-00-53-01");
    assert_eq!(json["components"][1]["name"], "right");
    assert_eq!(json["components"][1]["id"], serde_json::Value::Null);
}

#[test]
fn sony_noise_renders_text_and_json() {
    use bluevia_device::feature::{NoiseMode, NoiseStatus, Protocol, ReportedMode};
    use bluevia_sony::{TableSet, message::parse_noise};
    let state =
        |payload| ReportedMode::from_sony(&parse_noise(TableSet::Two, &h(payload)).unwrap());
    let outcome = Outcome::Anc {
        device: sony_headphone(),
        report: NoiseStatus {
            protocol: Protocol::Sony,
            requested: Some(NoiseMode::Transparency),
            previous: Some(state("67 15 01 01 00 02 00 14")),
            mode: state("67 15 01 01 01 02 00 14"),
            changed: true,
        },
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(
        &mut out,
        &mut Vec::new(),
        Format::Text,
        "iobluetooth",
        &outcome,
    )
    .unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "Device   00-00-5e-00-53-01 (WH-1000XM5)\nNoise    transparency (was on)\n"
    );
    let mut out = Vec::new();
    render::outcome(
        &mut out,
        &mut Vec::new(),
        Format::Json,
        "iobluetooth",
        &outcome,
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["protocol"], "sony");
    assert_eq!(json["mode"], "transparency");
    assert_eq!(json["reported"], serde_json::Value::Null);
    assert_eq!(json["raw"], serde_json::json!([0x15, 1, 1, 1, 2, 0, 0x14]));
    assert_eq!(json["previous"]["mode"], "on");

    // A setting outside the three modes keeps its bytes in the text.
    let unknown = state("67 18 01 01 02 00 00");
    assert_eq!(unknown.mode, None);
    assert_eq!(unknown.describe(), "unknown (01 01 02 00 00)");
}

#[test]
fn parses_monitor_options() {
    let options = run_options(&["monitor", "dev", "--duration", "5m", "--timeout", "3s"]);
    assert!(matches!(
        options.command,
        Command::Monitor { id, duration: Some(d), session, .. }
            if id.0 == "dev" && d == Duration::from_secs(300) && session.timeout == Duration::from_secs(3)
    ));
    assert!(matches!(
        run_options(&["--format", "ndjson", "monitor", "dev"]).command,
        Command::Monitor { duration: None, .. }
    ));
    for args in [
        vec!["monitor"],
        vec!["monitor", "dev", "extra"],
        vec!["--format", "json", "monitor", "dev"],
        vec!["--replay", "x.json", "monitor", "dev"],
        vec!["monitor", "dev", "--read-all"],
    ] {
        assert!(parse_args(&args).is_err(), "accepted {args:?}");
    }
    assert!(matches!(
        parse_args(&["help", "monitor"]),
        Ok(Parsed::Help(t)) if t.help().contains("read-only queries")
    ));
}

async fn monitor_mock(format: Format) -> (crate::monitor::MonitorSummary, Recorded) {
    let mut recorded = Recorded::default();
    let summary = {
        let mut sink = |event: crate::monitor::MonitorEvent<'_>| {
            render::monitor_event(
                &mut recorded.out,
                &mut recorded.status,
                format,
                "mock",
                &event,
            )
        };
        crate::monitor::monitor(
            &Source::Mock,
            &DeviceId("mock:battery".into()),
            SESSION,
            Some(Duration::from_secs(2)),
            std::future::pending(),
            &mut sink,
        )
        .await
    };
    render::monitor_end(
        &mut recorded.out,
        &mut recorded.status,
        format,
        "mock",
        &summary,
    )
    .unwrap();
    (summary, recorded)
}

#[tokio::test(start_paused = true)]
async fn monitor_shows_state_changes_until_the_duration_ends() {
    let (summary, recorded) = monitor_mock(Format::Text).await;
    assert!(summary.succeeded(), "{summary:?}");
    assert_eq!(summary.reason, crate::watch::EndReason::Duration);
    let out = String::from_utf8(recorded.out).unwrap();
    let lines: Vec<&str> = out.lines().map(|l| l.split_once("  ").unwrap().1).collect();
    assert!(
        lines.contains(&"open  battery_service  battery 85% [reply]"),
        "{out}"
    );
    assert_eq!(
        *lines.last().unwrap(),
        "closed  battery_service  battery 85% [reply]"
    );
    // Each state is shown once.
    let mut unique = lines.clone();
    unique.dedup();
    assert_eq!(unique, lines);
    let status = String::from_utf8(recorded.status).unwrap();
    assert!(status.starts_with("Monitoring mock:battery"));
    assert!(status.contains("note: noise: not offered"));
    assert!(status.ends_with("Stopped (duration)\n"));
}

#[tokio::test(start_paused = true)]
async fn monitor_emits_ndjson_events() {
    let (_, recorded) = monitor_mock(Format::Ndjson).await;
    let events: Vec<serde_json::Value> = String::from_utf8(recorded.out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let types: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(types.first(), Some(&"start"));
    assert_eq!(types.last(), Some(&"end"));
    assert!(types.contains(&"note"));
    let battery = events
        .iter()
        .find(|e| e["type"] == "state" && !e["battery"].is_null())
        .unwrap();
    assert_eq!(battery["battery"]["components"][0]["percent"], 85);
    assert_eq!(battery["battery"]["origin"], "reply");
    assert_eq!(
        battery["capabilities"]["features"],
        serde_json::json!(["battery"])
    );
    let end = events.last().unwrap();
    assert_eq!(end["reason"], "duration");
    assert_eq!(end["error"], serde_json::Value::Null);
}

#[tokio::test]
async fn an_opo_handle_keeps_one_session_and_records_pushes() {
    use bluevia_device::Origin;
    use bluevia_device::state::Connection as Link;
    let battery_push = h("aa 0f 00 00 04 02 00 08 00 01 03 01 64 02 e4 03 00");
    let fake = anc_fake(vec![
        (
            "aa 07 00 00 06 01 25 00 00",
            vec![NORD_BATTERY_REPLY.to_vec(), battery_push],
        ),
        (Q40, vec![mode_reply(0x40, 0x10)]),
    ]);
    let (handle, driving) = bluevia_device::open_gatt(
        Box::new(OpoConnection(fake.clone())),
        Arc::new(crate::timer::TokioTimer::new()),
        LIMIT,
    );
    let mut changes = handle.subscribe();
    let driver = tokio::spawn(driving);

    let status = handle.battery().await.unwrap();
    assert_eq!(status.components[1].charging, Some(false));
    // The push right after the reply wins: the right bud now charges.
    let pushed = loop {
        let state = changes.changed().await.unwrap();
        if state.battery.as_ref().map(|b| b.origin) == Some(Origin::Report) {
            break state;
        }
    };
    let battery = pushed.battery.unwrap();
    assert_eq!(battery.value.components[1].charging, Some(true));
    assert_eq!(pushed.driver, Some("opo"));

    let noise = handle.noise(None).await.unwrap();
    assert_eq!(
        noise.mode.mode,
        Some(bluevia_device::feature::NoiseMode::On)
    );
    handle.close();
    driver.await.unwrap();
    assert_eq!(handle.state().connection, Link::Closed { reason: None });
    // One session: the capability query went out once.
    assert_eq!(
        written(&fake),
        [
            bluevia_opo::CAPABILITIES_QUERY.to_vec(),
            h("aa 07 00 00 06 01 25 00 00"),
            h(Q40)
        ]
    );
}

fn nord_parts(case_percent: u8, case_known: bool) -> bluevia_device::feature::BatteryStatus {
    use bluevia_device::feature::{BatteryComponent, BatteryStatus, Protocol};
    let part = |id, name, percent, known| BatteryComponent {
        id: Some(id),
        name: Some(name),
        percent,
        charging: Some(false),
        known,
    };
    BatteryStatus {
        protocol: Protocol::Opo,
        components: vec![
            part(1, "left", 100, true),
            part(2, "right", 100, true),
            part(3, "case", case_percent, case_known),
        ],
        raw: Vec::new(),
    }
}

#[test]
fn an_unknown_case_level_is_shown_as_unknown() {
    let outcome = Outcome::Battery {
        device: crate::commands::Peer::Ble(Box::new(advertised("dev").advertisement)),
        report: nord_parts(0, false),
        cleanup_error: None,
    };
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Text, "bluest", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(
        text.ends_with("Case     unknown (no bud in the case)\n"),
        "{text}"
    );
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "bluest", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["components"][2]["percent"], 0);
    assert_eq!(json["components"][2]["known"], false);
    assert_eq!(json["components"][0]["known"], true);
}

#[test]
fn monitor_shows_the_last_known_case_level_as_earlier() {
    use bluevia_device::{DeviceState, LastKnown, Observed, Origin};
    let mut state = DeviceState {
        battery: Some(Observed {
            value: nord_parts(0, false),
            origin: Origin::Report,
            at: Duration::from_secs(9),
        }),
        ..DeviceState::default()
    };
    let line = |state: &DeviceState| {
        let mut out = Vec::new();
        render::monitor_event(
            &mut out,
            &mut Vec::new(),
            Format::Text,
            "bluest",
            &crate::monitor::MonitorEvent::State {
                elapsed: Duration::ZERO,
                state,
            },
        )
        .unwrap();
        String::from_utf8(out).unwrap()
    };
    assert!(line(&state).contains("case ? [report]"), "{}", line(&state));
    state.battery_last_known.push(LastKnown {
        id: Some(3),
        name: Some("case"),
        percent: 80,
        at: Duration::from_secs(2),
    });
    assert!(
        line(&state).contains("case 80% (earlier) [report]"),
        "{}",
        line(&state)
    );

    let mut out = Vec::new();
    render::monitor_event(
        &mut out,
        &mut Vec::new(),
        Format::Ndjson,
        "bluest",
        &crate::monitor::MonitorEvent::State {
            elapsed: Duration::ZERO,
            state: &state,
        },
    )
    .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let case = &json["battery"]["components"][2];
    assert_eq!(case["known"], false);
    assert_eq!(case["last_known"]["percent"], 80);
    assert_eq!(case["last_known"]["at_ms"], 2000);
}

#[tokio::test]
async fn logical_devices_list_and_render_endpoint_ids_without_connecting() {
    let options = run_options(&["--mock", "devices", "--duration", "1ms", "--format", "json"]);
    let outcome = execute(options.command, &options.source).await.unwrap();
    let Outcome::Devices { groups } = &outcome else {
        panic!("expected logical devices")
    };
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id, "ble:mock:battery");
    assert_eq!(groups[0].primary_key, "ble:mock:battery");
    assert_eq!(groups[0].entries[0].id, "mock:battery");
    let mut out = Vec::new();
    let mut status = Vec::new();
    render::outcome(&mut out, &mut status, Format::Json, "mock", &outcome).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["groups"][0]["entries"][0]["transport"], "ble");
    assert_eq!(json["groups"][0]["primary_key"], "ble:mock:battery");
    out.clear();
    render::outcome(&mut out, &mut status, Format::Text, "mock", &outcome).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("PRIMARY_ID"));
    assert!(text.contains("mock:battery"));
    for args in [
        vec!["devices", "unexpected"],
        vec!["devices", "--name", "Earbuds"],
        vec!["devices", "--format", "ndjson"],
    ] {
        assert!(parse_args(&args).is_err());
    }
}

#[tokio::test]
async fn diagnosis_is_sanitized_and_does_not_replace_existing_reports() {
    let directory = std::env::temp_dir().join(format!("bluevia-diagnostic-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let file = directory.join("report.json");
    let args = [
        "--mock",
        "diagnose",
        "mock:battery",
        "--duration",
        "1s",
        "--inspect",
        "--export",
        file.to_str().unwrap(),
    ];
    let options = run_options(&args);
    let outcome = execute(options.command, &options.source).await.unwrap();
    let exported = std::fs::read_to_string(&file).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(doc["source"], "mock");
    assert_eq!(doc["devices"][0]["gatt"]["readable_battery_level"], true);
    assert_eq!(doc["devices"][0]["gatt"]["characteristic_count"], 2);
    for private in [
        "mock:battery",
        "Bluevia demo sensor",
        "rssi",
        "manufacturer_data",
        "b1e0a000",
    ] {
        assert!(!exported.contains(private));
    }
    let mut out = Vec::new();
    render::outcome(&mut out, &mut Vec::new(), Format::Json, "mock", &outcome).unwrap();
    assert_eq!(out, exported.as_bytes());
    std::fs::write(&file, "preserve").unwrap();
    let options = run_options(&args);
    assert!(execute(options.command, &options.source).await.is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "preserve");
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[tokio::test]
async fn diagnosis_requires_explicit_inspection_and_omits_unmatched_ids() {
    let options = run_options(&["--mock", "diagnose", "--duration", "1ms"]);
    let Outcome::Diagnose(report) = execute(options.command, &options.source).await.unwrap() else {
        panic!("expected diagnostics")
    };
    assert!(report.devices[0].gatt.is_none());
    assert_eq!(report.devices[0].services, ["battery_service"]);
    let options = run_options(&["--mock", "diagnose", "private-id", "--duration", "1ms"]);
    let Err(failure) = execute(options.command, &options.source).await else {
        panic!("expected not found")
    };
    assert_eq!(failure.error.kind, ErrorKind::NotFound);
    assert!(!failure.error.to_string().contains("private-id"));
    for args in [
        vec!["diagnose", "--inspect"],
        vec!["diagnose", "--export"],
        vec!["diagnose", "--export", "a", "--export", "b"],
        vec!["diagnose", "--format", "ndjson"],
        vec!["devices", "--export", "a"],
        vec!["diagnose", "a", "b"],
    ] {
        assert!(parse_args(&args).is_err());
    }
}
