//! Command execution. Produces outcomes; rendering happens elsewhere.

use crate::args::{Command, Session, Source, Target, format_duration};
use crate::render::short_uuid;
use bluevia_core::*;
use futures_util::StreamExt;
use serde::Serialize;
use std::{collections::BTreeMap, future::Future, time::Duration};
use tokio::time::{Instant, timeout, timeout_at};

pub enum Outcome {
    Scan {
        devices: Vec<Advertisement>,
    },
    // Classic Bluetooth commands run only with the native macOS backend.
    #[cfg_attr(not(all(feature = "native", target_os = "macos")), allow(dead_code))]
    Paired {
        devices: Vec<bluevia_core::classic::ClassicDevice>,
    },
    Inspect {
        device: Box<Advertisement>,
        report: InspectionReport,
    },
    Read {
        device: Box<Advertisement>,
        target: Target,
        properties: Properties,
        value: Vec<u8>,
        cleanup_error: Option<ErrorReport>,
    },
    Write {
        device: Box<Advertisement>,
        target: Target,
        mode: WriteMode,
        value: Vec<u8>,
        cleanup_error: Option<ErrorReport>,
    },
    Battery {
        device: Peer,
        report: crate::battery::BatteryReport,
        cleanup_error: Option<ErrorReport>,
    },
    Anc {
        device: Peer,
        report: crate::anc::AncReport,
        cleanup_error: Option<ErrorReport>,
    },
    Gestures {
        device: Box<Advertisement>,
        report: crate::gestures::GestureReport,
        cleanup_error: Option<ErrorReport>,
    },
}

/// The device a feature command talked to.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Peer {
    Ble(Box<Advertisement>),
    #[cfg_attr(not(all(feature = "native", target_os = "macos")), allow(dead_code))]
    Classic(bluevia_core::classic::ClassicDevice),
}

impl Peer {
    /// The ID as given on the command line, with the name for Classic devices.
    pub fn label(&self) -> String {
        match self {
            Self::Ble(advertisement) => advertisement.id.0.clone(),
            Self::Classic(device) => match &device.name {
                Some(name) => format!("{} ({name})", device.address),
                None => device.address.clone(),
            },
        }
    }
}

/// Whether `id` is a Bluetooth address such as `00-00-5e-00-53-01` (or with colons).
pub fn is_classic_address(id: &str) -> bool {
    let parts: Vec<&str> = id.split(['-', ':']).collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|part| part.len() == 2 && part.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(all(feature = "native", target_os = "macos"))]
fn normalized_address(address: &str) -> String {
    address.to_ascii_lowercase().replace(':', "-")
}

/// Whether `id` goes to a paired Classic device. Only on macOS with the native backend:
/// CoreBluetooth names BLE devices by UUID, so an address never means a BLE device there.
pub fn is_classic_target(source: &Source, id: &DeviceId) -> bool {
    cfg!(all(feature = "native", target_os = "macos"))
        && matches!(source, Source::Native)
        && is_classic_address(&id.0)
}

/// The backend `command` uses with `source`.
pub fn backend_for(command: &Command, source: &Source) -> &'static str {
    match command {
        Command::Battery { id, .. } | Command::Anc { id, .. } | Command::Monitor { id, .. }
            if is_classic_target(source, id) =>
        {
            "iobluetooth"
        }
        _ => backend_name(source),
    }
}

impl Outcome {
    pub fn complete(&self) -> bool {
        match self {
            Self::Scan { .. } | Self::Paired { .. } => true,
            Self::Inspect { report, .. } => report.complete(),
            Self::Read { cleanup_error, .. }
            | Self::Write { cleanup_error, .. }
            | Self::Battery { cleanup_error, .. }
            | Self::Anc { cleanup_error, .. }
            | Self::Gestures { cleanup_error, .. } => cleanup_error.is_none(),
        }
    }
}

/// An operation failure, plus a disconnect failure if cleanup also went wrong.
#[derive(Debug)]
pub struct Failure {
    pub error: Error,
    pub cleanup_error: Option<Error>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            error,
            cleanup_error: None,
        }
    }
}

pub fn backend_name(source: &Source) -> &'static str {
    match source {
        Source::Native => "bluest",
        Source::Mock => "mock",
        Source::Replay(_) => "replay",
    }
}

/// Runs every command except `watch`, which streams; see [`crate::watch`].
pub async fn execute(command: Command, source: &Source) -> std::result::Result<Outcome, Failure> {
    match command {
        Command::Paired { timeout } => paired(source, timeout).await,
        Command::Scan {
            filter,
            name,
            duration,
            timeout,
        } => {
            let adapter = open_adapter(source, timeout).await?;
            let mut devices: Vec<Advertisement> = scan(adapter.as_ref(), &filter, duration)
                .await?
                .into_iter()
                .map(|device| device.advertisement)
                .collect();
            let lookup = if filter.services.is_empty() {
                connection_lookup_services()
            } else {
                filter.services.clone()
            };
            let held = bounded(
                timeout,
                "list connected devices",
                adapter.connected(&lookup),
            )
            .await?;
            merge_held(&mut devices, held);
            devices.retain(|advertisement| name_matches(advertisement, name.as_deref()));
            Ok(Outcome::Scan { devices })
        }
        Command::Inspect {
            id,
            session,
            read_all,
        } => {
            let mut connected = connect(source, &id, session).await?;
            let report = inspect(connected.connection.as_mut(), read_all, session.timeout).await;
            Ok(Outcome::Inspect {
                device: Box::new(connected.advertisement),
                report,
            })
        }
        Command::Read {
            id,
            target,
            session,
        } => {
            let mut connected = connect(source, &id, session).await?;
            let result = read_target(connected.connection.as_ref(), target, session.timeout).await;
            let cleanup = connected.disconnect(session.timeout).await;
            match result {
                Ok((properties, value)) => Ok(Outcome::Read {
                    device: Box::new(connected.advertisement),
                    target,
                    properties,
                    value,
                    cleanup_error: cleanup.as_ref().err().map(ErrorReport::from),
                }),
                Err(error) => Err(Failure {
                    error,
                    cleanup_error: cleanup.err(),
                }),
            }
        }
        Command::Write {
            id,
            target,
            session,
            value,
            mode,
        } => {
            let mut connected = connect(source, &id, session).await?;
            let result = write_target(
                connected.connection.as_ref(),
                target,
                &value,
                mode,
                session.timeout,
            )
            .await;
            let cleanup = connected.disconnect(session.timeout).await;
            match result {
                Ok(()) => Ok(Outcome::Write {
                    device: Box::new(connected.advertisement),
                    target,
                    mode,
                    value,
                    cleanup_error: cleanup.as_ref().err().map(ErrorReport::from),
                }),
                Err(error) => Err(Failure {
                    error,
                    cleanup_error: cleanup.err(),
                }),
            }
        }
        Command::Battery { id, session } if is_classic_target(source, &id) => {
            classic(ClassicOp::Battery, &id, session).await
        }
        Command::Anc { id, session, mode } if is_classic_target(source, &id) => {
            classic(ClassicOp::Noise(mode), &id, session).await
        }
        Command::Battery { id, session } => {
            let mut connected = connect(source, &id, session).await?;
            let allow_writes = !matches!(source, Source::Replay(_));
            let result =
                crate::battery::query(connected.connection.as_ref(), allow_writes, session.timeout)
                    .await;
            let cleanup = connected.disconnect(session.timeout).await;
            match result {
                Ok(report) => Ok(Outcome::Battery {
                    device: Peer::Ble(Box::new(connected.advertisement)),
                    report,
                    cleanup_error: cleanup.as_ref().err().map(ErrorReport::from),
                }),
                Err(error) => Err(Failure {
                    error,
                    cleanup_error: cleanup.err(),
                }),
            }
        }
        Command::Anc { id, session, mode } => {
            let mut connected = connect(source, &id, session).await?;
            let result =
                crate::anc::run(connected.connection.as_ref(), mode, session.timeout).await;
            let cleanup = connected.disconnect(session.timeout).await;
            match result {
                Ok(report) => Ok(Outcome::Anc {
                    device: Peer::Ble(Box::new(connected.advertisement)),
                    report,
                    cleanup_error: cleanup.as_ref().err().map(ErrorReport::from),
                }),
                Err(error) => Err(Failure {
                    error,
                    cleanup_error: cleanup.err(),
                }),
            }
        }
        Command::Gestures { id, session } => {
            let mut connected = connect(source, &id, session).await?;
            let result =
                crate::gestures::read(connected.connection.as_ref(), session.timeout).await;
            let cleanup = connected.disconnect(session.timeout).await;
            match result {
                Ok(report) => Ok(Outcome::Gestures {
                    device: Box::new(connected.advertisement),
                    report,
                    cleanup_error: cleanup.as_ref().err().map(ErrorReport::from),
                }),
                Err(error) => Err(Failure {
                    error,
                    cleanup_error: cleanup.err(),
                }),
            }
        }
        Command::Watch { .. } | Command::Exchange { .. } | Command::Monitor { .. } => {
            unreachable!(
                "streaming commands run in crate::watch, crate::exchange and crate::monitor"
            )
        }
    }
}

/// An established connection. Fields drop in order: connection, device, adapter.
pub struct Connected {
    pub connection: Box<dyn Connection>,
    pub advertisement: Advertisement,
    _device: Box<dyn Device>,
    _adapter: Box<dyn Adapter>,
}

impl Connected {
    pub async fn disconnect(&mut self, limit: Duration) -> Result<()> {
        bounded(limit, "disconnect", self.connection.disconnect()).await
    }

    /// Hands out the connection; the guard keeps the device and adapter alive and must
    /// outlive every use of the connection.
    pub fn into_parts(self) -> (Box<dyn Connection>, Advertisement, KeepAlive) {
        let keep = KeepAlive {
            _device: self._device,
            _adapter: self._adapter,
        };
        (self.connection, self.advertisement, keep)
    }
}

/// Keeps a connection's device and adapter alive (see [`Connected::into_parts`]).
pub struct KeepAlive {
    _device: Box<dyn Device>,
    _adapter: Box<dyn Adapter>,
}

/// Opens the adapter, waits for `id` to advertise, and connects.
pub async fn connect(source: &Source, id: &DeviceId, session: Session) -> Result<Connected> {
    let adapter = open_adapter(source, session.timeout).await?;
    let discovered = find_device(adapter.as_ref(), id, session.discovery_timeout).await?;
    let connection = bounded(session.timeout, "connect", discovered.device.connect()).await?;
    Ok(Connected {
        connection,
        advertisement: discovered.advertisement,
        _device: discovered.device,
        _adapter: adapter,
    })
}

/// Finds the single characteristic matching `target` across all service instances.
pub fn select<'s, 'c>(
    services: &'s [Service<'c>],
    target: Target,
) -> Result<&'s (dyn Characteristic + 'c)> {
    let service = short_uuid(target.service);
    let characteristic = short_uuid(target.characteristic);
    let instances: Vec<_> = services
        .iter()
        .filter(|s| s.uuid == target.service)
        .collect();
    if instances.is_empty() {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("service {service} not found on device"),
        ));
    }
    let mut matches = instances
        .iter()
        .flat_map(|s| &s.characteristics)
        .filter(|c| c.uuid() == target.characteristic);
    let Some(first) = matches.next() else {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("characteristic {characteristic} not found in service {service}"),
        ));
    };
    let others = matches.count();
    if others > 0 {
        return Err(Error::new(
            ErrorKind::Ambiguous,
            format!(
                "{} characteristics match service {service} / characteristic {characteristic}; \
                 selecting one instance is not supported yet",
                others + 1
            ),
        ));
    }
    Ok(first.as_ref())
}

pub async fn read_target(
    connection: &dyn Connection,
    target: Target,
    limit: Duration,
) -> Result<(Properties, Vec<u8>)> {
    let services = bounded(limit, "service discovery", connection.services()).await?;
    let characteristic = select(&services, target)?;
    let properties = characteristic.properties();
    if !properties.read {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!(
                "characteristic {} is not readable",
                short_uuid(target.characteristic)
            ),
        ));
    }
    let value = bounded(limit, "read characteristic", characteristic.read()).await?;
    Ok((properties, value))
}

async fn open_adapter(source: &Source, limit: Duration) -> Result<Box<dyn Adapter>> {
    match source {
        Source::Mock => return Ok(Box::new(bluevia_mock::MockAdapter::demo())),
        Source::Replay(paths) => return Ok(Box::new(crate::replay::load(paths)?)),
        Source::Native => (),
    }
    #[cfg(feature = "native")]
    {
        let adapter = bounded(limit, "open adapter", bluevia_bluest::BluestAdapter::new()).await?;
        Ok(Box::new(adapter))
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = limit;
        Err(Error::new(
            ErrorKind::Unsupported,
            "native backend disabled; pass --mock or --replay, or build with default features",
        ))
    }
}

pub fn mode_name(mode: WriteMode) -> &'static str {
    match mode {
        WriteMode::WithResponse => "with-response",
        WriteMode::WithoutResponse => "without-response",
    }
}

/// Writes once, never retrying: a replayed write could duplicate a device command.
pub async fn write_target(
    connection: &dyn Connection,
    target: Target,
    value: &[u8],
    mode: WriteMode,
    limit: Duration,
) -> Result<()> {
    let services = bounded(limit, "service discovery", connection.services()).await?;
    let characteristic = select(&services, target)?;
    check_write_mode(characteristic, target, mode)?;
    write_once(characteristic, value, mode, limit).await
}

pub fn check_write_mode(
    characteristic: &dyn Characteristic,
    target: Target,
    mode: WriteMode,
) -> Result<()> {
    if characteristic.properties().supports_write(mode) {
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::Unsupported,
        format!(
            "characteristic {} does not support write {}",
            short_uuid(target.characteristic),
            mode_name(mode)
        ),
    ))
}

/// One write attempt. A timeout leaves the outcome unknown and says so.
pub async fn write_once(
    characteristic: &dyn Characteristic,
    value: &[u8],
    mode: WriteMode,
    limit: Duration,
) -> Result<()> {
    timeout(limit, characteristic.write(value, mode))
        .await
        .map_err(|_| {
            Error::new(
                ErrorKind::Timeout,
                format!(
                    "write exceeded {}; whether the device applied it is unknown",
                    format_duration(limit)
                ),
            )
        })?
}

pub fn name_matches(advertisement: &Advertisement, filter: Option<&str>) -> bool {
    let Some(filter) = filter else { return true };
    advertisement
        .name
        .as_deref()
        .is_some_and(|name| name.to_lowercase().contains(&filter.to_lowercase()))
}

pub async fn bounded<T>(
    limit: Duration,
    operation: &str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    timeout(limit, future).await.map_err(|_| {
        Error::new(
            ErrorKind::Timeout,
            format!("{operation} exceeded {}", format_duration(limit)),
        )
    })?
}

/// Scans for the whole duration, keeping the last advertisement per device.
pub async fn scan(
    adapter: &dyn Adapter,
    filter: &ScanFilter,
    duration: Duration,
) -> Result<Vec<DiscoveredDevice>> {
    let deadline = Instant::now() + duration;
    let mut stream = timeout_at(deadline, adapter.scan(filter))
        .await
        .map_err(|_| Error::new(ErrorKind::Timeout, "starting scan timed out"))??;
    let mut devices = BTreeMap::new();
    while let Ok(Some(item)) = timeout_at(deadline, stream.next()).await {
        let ad = item?;
        devices.insert(ad.advertisement.id.clone(), ad);
    }
    Ok(devices.into_values().collect())
}

/// Scans until `id` advertises, then stops scanning by dropping the stream.
/// The paired Classic device `id` names.
#[cfg(all(feature = "native", target_os = "macos"))]
pub async fn paired_device(
    adapter: &dyn bluevia_core::classic::ClassicAdapter,
    id: &DeviceId,
    limit: Duration,
) -> Result<bluevia_core::classic::ClassicDevice> {
    let paired = bounded(limit, "list paired devices", adapter.paired()).await?;
    let wanted = normalized_address(&id.0);
    paired
        .into_iter()
        .find(|d| normalized_address(&d.address) == wanted)
        .ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                format!(
                    "{} is not a paired Classic device (see bluevia paired)",
                    id.0
                ),
            )
        })
}

// Without the native macOS backend no Classic command runs, so the variants go unread.
#[cfg_attr(not(all(feature = "native", target_os = "macos")), allow(dead_code))]
enum ClassicOp {
    Battery,
    Noise(Option<bluevia_device::feature::NoiseMode>),
}

/// Runs a feature command on a paired Classic device over RFCOMM.
async fn classic(
    op: ClassicOp,
    id: &DeviceId,
    session: Session,
) -> std::result::Result<Outcome, Failure> {
    #[cfg(all(feature = "native", target_os = "macos"))]
    {
        use bluevia_device::{Context, classic::Finished};
        let adapter = bluevia_iobluetooth::IoBluetoothAdapter;
        let device = paired_device(&adapter, id, session.timeout).await?;
        let timer = crate::timer::TokioTimer::new();
        let cx = Context {
            timer: &timer,
            limit: session.timeout,
            allow_writes: true,
        };
        fn finish<T>(
            finished: Finished<T>,
            make: impl FnOnce(T, Option<ErrorReport>) -> Outcome,
        ) -> std::result::Result<Outcome, Failure> {
            match finished.result {
                Ok(value) => Ok(make(
                    value,
                    finished.cleanup.as_ref().err().map(ErrorReport::from),
                )),
                Err(error) => Err(Failure {
                    error,
                    cleanup_error: finished.cleanup.err(),
                }),
            }
        }
        let address = device.address.clone();
        let peer = Peer::Classic(device);
        match op {
            ClassicOp::Battery => finish(
                bluevia_device::classic::battery(&adapter, &address, &cx).await,
                |report, cleanup_error| Outcome::Battery {
                    device: peer,
                    report,
                    cleanup_error,
                },
            ),
            ClassicOp::Noise(mode) => finish(
                bluevia_device::classic::noise(&adapter, &address, mode, &cx).await,
                |report, cleanup_error| Outcome::Anc {
                    device: peer,
                    report,
                    cleanup_error,
                },
            ),
        }
    }
    #[cfg(not(all(feature = "native", target_os = "macos")))]
    {
        let _ = (op, id, session);
        unreachable!("Classic targets exist only on macOS with the native backend")
    }
}

async fn paired(source: &Source, limit: Duration) -> std::result::Result<Outcome, Failure> {
    if !matches!(source, Source::Native) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "paired lists real paired devices and is unavailable with --mock or --replay",
        )
        .into());
    }
    #[cfg(all(feature = "native", target_os = "macos"))]
    {
        use bluevia_core::classic::ClassicAdapter;
        let adapter = bluevia_iobluetooth::IoBluetoothAdapter;
        let devices = bounded(limit, "list paired devices", adapter.paired()).await?;
        Ok(Outcome::Paired { devices })
    }
    #[cfg(not(all(feature = "native", target_os = "macos")))]
    {
        let _ = limit;
        Err(Error::new(
            ErrorKind::Unsupported,
            "Classic Bluetooth is implemented on macOS only (with the native backend)",
        )
        .into())
    }
}

/// Adds devices the OS holds to scan results: an advertising device is marked
/// `system_connected`, a silent one is appended with what the OS knows about it.
pub fn merge_held(devices: &mut Vec<Advertisement>, held: Vec<DiscoveredDevice>) {
    for device in held {
        match devices.iter_mut().find(|d| d.id == device.advertisement.id) {
            Some(advertised) => advertised.system_connected = true,
            None => devices.push(device.advertisement),
        }
    }
}

/// Services used to look up devices the OS is already connected to. CoreBluetooth needs at
/// least one: GAP, GATT and Battery cover most peripherals; the OPO service covers the
/// OnePlus/OPPO earbuds this tool supports.
pub fn connection_lookup_services() -> Vec<Uuid> {
    vec![
        Uuid::from_u128(0x00001800_0000_1000_8000_00805f9b34fb),
        Uuid::from_u128(0x00001801_0000_1000_8000_00805f9b34fb),
        Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb),
        Uuid::from_u128(bluevia_opo::SERVICE),
    ]
}

/// Returns the device with `id`: from the OS's existing connections first (devices held for
/// audio may not advertise), otherwise from a scan that stops at the first match.
pub async fn find_device(
    adapter: &dyn Adapter,
    id: &DeviceId,
    limit: Duration,
) -> Result<DiscoveredDevice> {
    let lookup = connection_lookup_services();
    let held = bounded(limit, "list connected devices", adapter.connected(&lookup)).await?;
    if let Some(device) = held.into_iter().find(|d| d.advertisement.id == *id) {
        return Ok(device);
    }
    let deadline = Instant::now() + limit;
    let filter = ScanFilter::default();
    let mut stream = timeout_at(deadline, adapter.scan(&filter))
        .await
        .map_err(|_| Error::new(ErrorKind::Timeout, "starting scan timed out"))??;
    let window = loop {
        match timeout_at(deadline, stream.next()).await {
            Ok(Some(item)) => {
                let discovered = item?;
                if discovered.advertisement.id == *id {
                    return Ok(discovered);
                }
            }
            Ok(None) => break "before the scan ended".to_owned(),
            Err(_) => break format!("within {}", format_duration(limit)),
        }
    };
    Err(Error::new(
        ErrorKind::NotFound,
        format!(
            "device {} did not advertise {window}; run scan to obtain a current ID",
            id.0
        ),
    ))
}

#[derive(Debug, Serialize, PartialEq)]
pub struct ErrorReport {
    pub code: &'static str,
    pub message: String,
}

impl From<&Error> for ErrorReport {
    fn from(error: &Error) -> Self {
        Self {
            code: error.kind.code(),
            message: error.to_string(),
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ReadStatus {
    NotRequested,
    NotReadable,
    NotAttempted,
    Success,
    Failed,
}

#[derive(Serialize)]
pub struct CharacteristicReport {
    pub uuid: Uuid,
    pub properties: Properties,
    pub read_status: ReadStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorReport>,
}

#[derive(Serialize)]
pub struct ServiceReport {
    pub uuid: Uuid,
    pub characteristics: Vec<CharacteristicReport>,
}

#[derive(Default, Serialize)]
pub struct InspectionReport {
    pub services: Vec<ServiceReport>,
    pub inspection_error: Option<ErrorReport>,
    pub cleanup_error: Option<ErrorReport>,
}

impl InspectionReport {
    pub fn complete(&self) -> bool {
        self.inspection_error.is_none()
            && self.cleanup_error.is_none()
            && self
                .services
                .iter()
                .flat_map(|s| &s.characteristics)
                .all(|c| !matches!(c.read_status, ReadStatus::Failed | ReadStatus::NotAttempted))
    }
}

async fn describe(
    connection: &dyn Connection,
    read_all: bool,
    limit: Duration,
    report: &mut InspectionReport,
) -> Result<()> {
    let services = bounded(limit, "service discovery", connection.services()).await?;
    // Capture the complete discovered inventory before attempting fallible reads.
    report.services = services
        .iter()
        .map(|service| ServiceReport {
            uuid: service.uuid,
            characteristics: service
                .characteristics
                .iter()
                .map(|c| CharacteristicReport {
                    uuid: c.uuid(),
                    properties: c.properties(),
                    value: None,
                    error: None,
                    read_status: if !read_all {
                        ReadStatus::NotRequested
                    } else if !c.properties().read {
                        ReadStatus::NotReadable
                    } else {
                        ReadStatus::NotAttempted
                    },
                })
                .collect(),
        })
        .collect();
    if read_all {
        for (service, output) in services.iter().zip(&mut report.services) {
            for (characteristic, output) in service
                .characteristics
                .iter()
                .zip(&mut output.characteristics)
            {
                if !characteristic.properties().read {
                    continue;
                }
                match bounded(limit, "read characteristic", characteristic.read()).await {
                    Ok(value) => {
                        output.value = Some(value);
                        output.read_status = ReadStatus::Success;
                    }
                    Err(error) => {
                        output.error = Some((&error).into());
                        output.read_status = ReadStatus::Failed;
                    }
                }
            }
        }
    }
    Ok(())
}

/// Every operation gets its own `limit`; disconnect is attempted even after failures.
pub async fn inspect(
    connection: &mut dyn Connection,
    read_all: bool,
    limit: Duration,
) -> InspectionReport {
    let mut report = InspectionReport::default();
    report.inspection_error = describe(connection, read_all, limit, &mut report)
        .await
        .err()
        .map(|error| (&error).into());
    report.cleanup_error = bounded(limit, "disconnect", connection.disconnect())
        .await
        .err()
        .map(|error| (&error).into());
    report
}
