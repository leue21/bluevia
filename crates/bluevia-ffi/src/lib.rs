//! Bindings for Swift (and later Kotlin) through UniFFI: list devices, open one, read its
//! state, subscribe to changes, read and set features.
//!
//! This is the only bluevia crate that owns an async runtime: every async call runs on its
//! Tokio runtime, so foreign callers only await. Opening a device sends nothing; reading
//! sends the same read-only queries as the CLI; setting a noise mode is the only write and
//! succeeds only when the device reports the new mode.

use bluevia_core::classic::ClassicAdapter;
use bluevia_core::{Adapter, Device as BleDevice, DeviceId};
use bluevia_device::feature::{self, Feature};
use bluevia_device::state::Connection;
use bluevia_device::time::{Timer, TokioTimer};
use bluevia_device::{DeviceHandle, DeviceState, Origin, discovery};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

/// How long each operation and each reply may take.
const LIMIT: Duration = Duration::from_secs(10);

// --- Errors ----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ErrorKind {
    Unavailable,
    PermissionDenied,
    Busy,
    NotFound,
    Disconnected,
    Unsupported,
    InvalidInput,
    Timeout,
    Ambiguous,
    Backend,
}

#[derive(Debug, uniffi::Error)]
pub enum BlueviaError {
    Failed { kind: ErrorKind, message: String },
}

impl fmt::Display for BlueviaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Failed { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for BlueviaError {}

impl From<bluevia_core::Error> for BlueviaError {
    fn from(error: bluevia_core::Error) -> Self {
        use bluevia_core::ErrorKind as K;
        let kind = match error.kind {
            K::Unavailable => ErrorKind::Unavailable,
            K::PermissionDenied => ErrorKind::PermissionDenied,
            K::Busy => ErrorKind::Busy,
            K::NotFound => ErrorKind::NotFound,
            K::Disconnected => ErrorKind::Disconnected,
            K::Unsupported => ErrorKind::Unsupported,
            K::InvalidInput => ErrorKind::InvalidInput,
            K::Timeout => ErrorKind::Timeout,
            K::Ambiguous => ErrorKind::Ambiguous,
            // `ErrorKind` is non-exhaustive: kinds added later arrive as backend errors.
            _ => ErrorKind::Backend,
        };
        Self::Failed {
            kind,
            message: error.to_string(),
        }
    }
}

fn failed(kind: ErrorKind, message: impl Into<String>) -> BlueviaError {
    BlueviaError::Failed {
        kind,
        message: message.into(),
    }
}

type Result<T> = std::result::Result<T, BlueviaError>;

// --- Records ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Transport {
    /// Bluetooth Low Energy (GATT).
    Ble,
    /// A paired Classic Bluetooth device, with vendor controls or cached battery readings.
    Classic,
}

/// One device in a listing. `id` is what [`Bluevia::open`] takes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceEntry {
    pub id: String,
    pub name: Option<String>,
    pub transport: Transport,
    /// The OS holds a connection to it (for example for audio).
    pub connected: bool,
    /// Whether a bluevia driver may serve it: always for BLE (known only once connected);
    /// for Classic, when the OS's cached service records list a supported service.
    pub supported: bool,
    pub rssi: Option<i16>,
    /// Cached driver identity, when known; not proof that endpoints are one physical unit.
    pub driver: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NoiseMode {
    /// Noise cancelling on.
    On,
    /// Transparency (Sony's ambient sound).
    Transparency,
    Off,
}

impl From<feature::NoiseMode> for NoiseMode {
    fn from(mode: feature::NoiseMode) -> Self {
        match mode {
            feature::NoiseMode::On => Self::On,
            feature::NoiseMode::Transparency => Self::Transparency,
            feature::NoiseMode::Off => Self::Off,
        }
    }
}

impl From<NoiseMode> for feature::NoiseMode {
    fn from(mode: NoiseMode) -> Self {
        match mode {
            NoiseMode::On => Self::On,
            NoiseMode::Transparency => Self::Transparency,
            NoiseMode::Off => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FeatureKind {
    Battery,
    Noise,
    Gestures,
}

impl From<Feature> for FeatureKind {
    fn from(feature: Feature) -> Self {
        match feature {
            Feature::Battery => Self::Battery,
            Feature::Noise => Self::Noise,
            Feature::Gestures => Self::Gestures,
        }
    }
}

/// How a value became known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ValueOrigin {
    /// The device's reply to a request.
    Reply,
    /// A report the device sent on its own.
    Report,
}

impl From<Origin> for ValueOrigin {
    fn from(origin: Origin) -> Self {
        match origin {
            Origin::Reply => Self::Reply,
            Origin::Report => Self::Report,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BatteryPart {
    /// `left`, `right`, `case` or `battery`, when known.
    pub name: Option<String>,
    /// The reported level; meaningless when `known` is false.
    pub percent: u8,
    /// `None` when the source does not report charging.
    pub charging: Option<bool>,
    /// False when the device reports the level as unknown (an OnePlus/OPPO case while
    /// no bud is in it).
    pub known: bool,
    /// For an unknown part in a [`State`]: the last level it reported while this app ran,
    /// and when (milliseconds since the device was opened).
    pub last_known_percent: Option<u8>,
    pub last_known_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Battery {
    /// `opo`, `sony`, `headset_battery` or `battery_service`.
    pub protocol: String,
    pub parts: Vec<BatteryPart>,
}

impl From<&feature::BatteryStatus> for Battery {
    fn from(status: &feature::BatteryStatus) -> Self {
        Self {
            protocol: status.protocol.code().to_owned(),
            parts: status
                .components
                .iter()
                .map(|c| BatteryPart {
                    name: c.name.map(str::to_owned),
                    percent: c.percent,
                    charging: c.charging,
                    known: c.known,
                    last_known_percent: None,
                    last_known_at_ms: None,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Noise {
    /// `None` when the device reports a setting outside the three modes.
    pub mode: Option<NoiseMode>,
    /// The mode's name, or the raw bytes when unknown.
    pub description: String,
}

impl From<&feature::ReportedMode> for Noise {
    fn from(mode: &feature::ReportedMode) -> Self {
        Self {
            mode: mode.mode.map(Into::into),
            description: mode.describe(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoiseChange {
    pub previous: Option<Noise>,
    pub current: Noise,
    /// Whether a change was sent (false when the mode was already set).
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Gesture {
    pub side: Option<String>,
    pub context: Option<String>,
    pub gesture: Option<String>,
    pub action: Option<String>,
    /// The protocol's codes: side, context, gesture, action.
    pub codes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkState {
    Opening,
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimedBattery {
    pub value: Battery,
    pub origin: ValueOrigin,
    /// Milliseconds since the device was opened.
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimedNoise {
    pub value: Noise,
    pub origin: ValueOrigin,
    /// Milliseconds since the device was opened.
    pub at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct State {
    pub link: LinkState,
    /// Why the link closed, when it closed with an error.
    pub closed_reason: Option<String>,
    /// The driver serving the device (`opo`, `sony`, `headset`, `battery_service`), once chosen.
    pub driver: Option<String>,
    pub features: Vec<FeatureKind>,
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub battery: Option<TimedBattery>,
    pub noise: Option<TimedNoise>,
}

fn millis(at: Duration) -> u64 {
    u64::try_from(at.as_millis()).unwrap_or(u64::MAX)
}

impl From<&DeviceState> for State {
    fn from(state: &DeviceState) -> Self {
        let (link, closed_reason) = match &state.connection {
            Connection::Opening => (LinkState::Opening, None),
            Connection::Open => (LinkState::Open, None),
            Connection::Closed { reason } => (LinkState::Closed, reason.clone()),
        };
        Self {
            link,
            closed_reason,
            driver: state.driver.map(str::to_owned),
            features: state
                .capabilities
                .features
                .iter()
                .map(|f| (*f).into())
                .collect(),
            model: state.capabilities.model.clone(),
            firmware: state.capabilities.firmware.clone(),
            battery: state.battery.as_ref().map(|b| {
                let mut value: Battery = (&b.value).into();
                for (part, component) in value.parts.iter_mut().zip(&b.value.components) {
                    if !component.known
                        && let Some(known) = state.last_known(component.id, component.name)
                    {
                        part.last_known_percent = Some(known.percent);
                        part.last_known_at_ms = Some(millis(known.at));
                    }
                }
                TimedBattery {
                    value,
                    origin: b.origin.into(),
                    at_ms: millis(b.at),
                }
            }),
            noise: state.noise.as_ref().map(|n| TimedNoise {
                value: (&n.value).into(),
                origin: n.origin.into(),
                at_ms: millis(n.at),
            }),
        }
    }
}

/// Receives a device's state after every change, on a background thread.
#[uniffi::export(with_foreign)]
pub trait StateListener: Send + Sync {
    fn on_state(&self, state: State);
}

// --- Entry point -----------------------------------------------------------------------

enum Backend {
    Native {
        ble: Mutex<Option<Arc<dyn Adapter>>>,
    },
    Mock(Arc<bluevia_mock::MockAdapter>),
}

/// The entry point: owns the runtime and the Bluetooth adapters.
#[derive(uniffi::Object)]
pub struct Bluevia {
    runtime: Runtime,
    backend: Backend,
}

#[uniffi::export]
impl Bluevia {
    /// Real Bluetooth: BLE through Bluest, Classic through IOBluetooth on macOS.
    #[uniffi::constructor]
    pub fn native() -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            runtime: runtime()?,
            backend: Backend::Native {
                ble: Mutex::new(None),
            },
        }))
    }

    /// The in-memory demo device (`mock:battery`, Battery Service at 85 %), for UI work
    /// and tests without hardware.
    #[uniffi::constructor]
    pub fn mock() -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            runtime: runtime()?,
            backend: Backend::Mock(Arc::new(bluevia_mock::MockAdapter::demo())),
        }))
    }

    /// BLE devices advertising within `window_ms` or held by the OS, then paired Classic
    /// devices. Connects to nothing.
    pub async fn list_devices(&self, window_ms: u64) -> Result<Vec<DeviceEntry>> {
        let ble = self.ble().await?;
        let classic = self.classic();
        let window = Duration::from_millis(window_ms);
        let listing = self
            .spawn(async move {
                let timer = TokioTimer::new();
                discovery::list(
                    Some(ble.as_ref()),
                    classic.as_deref(),
                    window,
                    &timer,
                    LIMIT,
                )
                .await
            })
            .await??;
        Ok(entries(listing))
    }

    /// The devices the OS holds right now: connected BLE devices and the paired Classic
    /// devices with their connection state. No scan; quick enough to call every few
    /// seconds.
    pub async fn list_connected_devices(&self) -> Result<Vec<DeviceEntry>> {
        let ble = self.ble().await?;
        let classic = self.classic();
        let listing = self
            .spawn(async move {
                let timer = TokioTimer::new();
                discovery::held(Some(ble.as_ref()), classic.as_deref(), &timer, LIMIT).await
            })
            .await??;
        Ok(entries(listing))
    }

    /// Lowest known earbud level or the single macOS headset level, excluding the case.
    /// Does not open a control session or issue a headset command.
    pub async fn cached_headset_battery(&self, address: String) -> Result<Option<u8>> {
        let Some(adapter) = self.classic() else {
            return Ok(None);
        };
        let level = self
            .spawn(async move {
                let timer = TokioTimer::new();
                bluevia_device::time::bounded(
                    &timer,
                    LIMIT,
                    "cached headset battery",
                    adapter.headset_battery(&address),
                )
                .await
            })
            .await??;
        Ok(level)
    }

    /// Opens the device `id` from a listing and keeps it connected until
    /// [`Device::close`]. Sends nothing to the device.
    pub async fn open(&self, id: String, transport: Transport) -> Result<Arc<Device>> {
        let timer: Arc<dyn Timer> = {
            // Tokio's clock is read inside the runtime's context.
            let _context = self.runtime.enter();
            Arc::new(TokioTimer::new())
        };
        let runtime = self.runtime.handle().clone();
        match transport {
            Transport::Classic => {
                let adapter = self.classic().ok_or_else(|| {
                    failed(
                        ErrorKind::Unsupported,
                        "Classic Bluetooth needs the native backend on macOS",
                    )
                })?;
                let (handle, driving) =
                    bluevia_device::open_classic(adapter, id, timer.clone(), LIMIT);
                self.runtime.spawn(driving);
                Ok(Arc::new(Device {
                    handle,
                    timer,
                    runtime,
                    _keep: None,
                }))
            }
            Transport::Ble => {
                let ble = self.ble().await?;
                let device_id = DeviceId(id);
                let (connection, keep) = self
                    .spawn(async move {
                        let timer = TokioTimer::new();
                        let found =
                            discovery::find(ble.as_ref(), &device_id, LIMIT, &timer).await?;
                        let connection = bluevia_device::time::bounded(
                            &timer,
                            LIMIT,
                            "connect",
                            found.device.connect(),
                        )
                        .await?;
                        Ok::<_, bluevia_core::Error>((connection, (found.device, ble)))
                    })
                    .await??;
                let (handle, driving) = bluevia_device::open_gatt(connection, timer.clone(), LIMIT);
                self.runtime.spawn(driving);
                Ok(Arc::new(Device {
                    handle,
                    timer,
                    runtime,
                    _keep: Some(keep),
                }))
            }
        }
    }
}

impl Bluevia {
    /// The Classic adapter: none for the mock, IOBluetooth on macOS.
    fn classic(&self) -> Option<Arc<dyn ClassicAdapter>> {
        match self.backend {
            Backend::Mock(_) => None,
            Backend::Native { .. } => classic_adapter(),
        }
    }

    /// The BLE adapter, opened on first use.
    async fn ble(&self) -> Result<Arc<dyn Adapter>> {
        match &self.backend {
            Backend::Mock(adapter) => Ok(adapter.clone()),
            Backend::Native { ble } => {
                if let Some(adapter) = ble.lock().unwrap_or_else(|p| p.into_inner()).clone() {
                    return Ok(adapter);
                }
                // CoreBluetooth reports nothing until the app may use Bluetooth, and the
                // adapter waits for that; bound it so a missing permission is an error.
                let opened = self
                    .spawn(async {
                        tokio::time::timeout(LIMIT, bluevia_bluest::BluestAdapter::new()).await
                    })
                    .await?;
                let adapter: Arc<dyn Adapter> = Arc::new(opened.map_err(|_| {
                    failed(
                        ErrorKind::Unavailable,
                        "Bluetooth did not become available within 10 s. Check that Bluetooth \
                         is on and that Bluevia may use it (System Settings > Privacy & \
                         Security > Bluetooth).",
                    )
                })??);
                *ble.lock().unwrap_or_else(|p| p.into_inner()) = Some(adapter.clone());
                Ok(adapter)
            }
        }
    }

    /// Runs `future` on the runtime and waits for it from any executor.
    async fn spawn<T: Send + 'static>(
        &self,
        future: impl std::future::Future<Output = T> + Send + 'static,
    ) -> Result<T> {
        self.runtime
            .spawn(future)
            .await
            .map_err(|error| failed(ErrorKind::Backend, format!("task failed: {error}")))
    }
}

fn entries(listing: discovery::Listing) -> Vec<DeviceEntry> {
    listing.endpoints().into_iter().map(Into::into).collect()
}

impl From<Transport> for bluevia_device::identity::Transport {
    fn from(value: Transport) -> Self {
        match value {
            Transport::Ble => Self::Ble,
            Transport::Classic => Self::Classic,
        }
    }
}

impl From<bluevia_device::identity::Endpoint> for DeviceEntry {
    fn from(entry: bluevia_device::identity::Endpoint) -> Self {
        Self {
            id: entry.id,
            name: entry.name,
            transport: match entry.transport {
                bluevia_device::identity::Transport::Ble => Transport::Ble,
                bluevia_device::identity::Transport::Classic => Transport::Classic,
            },
            connected: entry.connected,
            supported: entry.supported,
            rssi: entry.rssi,
            driver: entry.driver,
        }
    }
}

impl From<DeviceEntry> for bluevia_device::identity::Endpoint {
    fn from(entry: DeviceEntry) -> Self {
        Self {
            id: entry.id,
            name: entry.name,
            transport: entry.transport.into(),
            connected: entry.connected,
            supported: entry.supported,
            rssi: entry.rssi,
            driver: entry.driver,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DeviceAssociation {
    pub id: String,
    pub endpoint_keys: Vec<String>,
    pub preferred_key: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DeviceGroupInfo {
    pub id: String,
    pub name: Option<String>,
    pub entries: Vec<DeviceEntry>,
    pub primary_key: String,
    pub connected: bool,
}

#[uniffi::export]
pub fn device_endpoint_key(transport: Transport, id: String) -> String {
    bluevia_device::identity::endpoint_key(transport.into(), &id)
}

/// Builds a local compatibility snapshot using the CLI's privacy allowlist.
#[uniffi::export]
pub fn diagnostic_report(
    entry: DeviceEntry,
    mock: bool,
    battery_reading: Option<bool>,
    volume_control: Option<bool>,
) -> String {
    use bluevia_device::diagnostics::{Diagnostic, Report, ReportSource};
    let mut device = Diagnostic::new(&entry.into(), &[]);
    device.battery_reading = battery_reading;
    device.volume_control = volume_control;
    let source = if mock {
        ReportSource::Mock
    } else {
        ReportSource::Native
    };
    Report::new(source, vec![device]).json()
}

#[uniffi::export]
pub fn group_devices(
    entries: Vec<DeviceEntry>,
    associations: Vec<DeviceAssociation>,
) -> Vec<DeviceGroupInfo> {
    let endpoints: Vec<_> = entries.into_iter().map(Into::into).collect();
    let associations: Vec<_> = associations
        .into_iter()
        .map(|association| bluevia_device::identity::Association {
            id: association.id,
            endpoint_keys: association.endpoint_keys,
            preferred_key: association.preferred_key,
        })
        .collect();
    bluevia_device::identity::group(&endpoints, &associations)
        .into_iter()
        .map(|group| DeviceGroupInfo {
            id: group.id,
            name: group.name,
            entries: group.entries.into_iter().map(Into::into).collect(),
            primary_key: group.primary_key,
            connected: group.connected,
        })
        .collect()
}

fn runtime() -> Result<Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("bluevia")
        .enable_time()
        .build()
        .map_err(|error| {
            failed(
                ErrorKind::Unavailable,
                format!("starting the runtime: {error}"),
            )
        })
}

#[cfg(target_os = "macos")]
fn classic_adapter() -> Option<Arc<dyn ClassicAdapter>> {
    Some(Arc::new(bluevia_iobluetooth::IoBluetoothAdapter))
}

#[cfg(not(target_os = "macos"))]
fn classic_adapter() -> Option<Arc<dyn ClassicAdapter>> {
    None
}

// --- Devices ---------------------------------------------------------------------------

/// Keeps a BLE device and its adapter alive while the connection is in use.
type KeepAlive = (Box<dyn BleDevice>, Arc<dyn Adapter>);

/// An open device. Requests run in order on one connection.
#[derive(uniffi::Object)]
pub struct Device {
    handle: DeviceHandle,
    timer: Arc<dyn Timer>,
    runtime: tokio::runtime::Handle,
    _keep: Option<KeepAlive>,
}

#[uniffi::export]
impl Device {
    pub fn state(&self) -> State {
        (&self.handle.state()).into()
    }

    pub async fn battery(&self) -> Result<Battery> {
        Ok((&self.handle.battery().await?).into())
    }

    /// Reads the noise mode (`set` is `None`), or sets it and confirms it.
    pub async fn noise(&self, set: Option<NoiseMode>) -> Result<NoiseChange> {
        let status = self.handle.noise(set.map(Into::into)).await?;
        Ok(NoiseChange {
            previous: status.previous.as_ref().map(Into::into),
            current: (&status.mode).into(),
            changed: status.changed,
        })
    }

    pub async fn gestures(&self) -> Result<Vec<Gesture>> {
        let table = self.handle.gestures().await?;
        Ok(table
            .bindings
            .iter()
            .map(|b| Gesture {
                side: b.side_name().map(str::to_owned),
                context: b.context_name().map(str::to_owned),
                gesture: b.gesture_name().map(str::to_owned),
                action: b.action_name().map(str::to_owned),
                codes: vec![b.side, b.context, b.gesture, b.action],
            })
            .collect())
    }

    /// Calls `listener` with the state after every change until the device is closed,
    /// starting with the current state.
    pub fn subscribe(&self, listener: Arc<dyn StateListener>) {
        let mut changes = self.handle.subscribe();
        listener.on_state((&self.handle.state()).into());
        self.runtime.spawn(async move {
            while let Some(state) = changes.changed().await {
                listener.on_state((&state).into());
            }
        });
    }

    /// Milliseconds since the device was opened, on the clock `at_ms` uses.
    pub fn now_ms(&self) -> u64 {
        millis(self.timer.now())
    }

    /// Ends the connection once the running request is answered.
    pub fn close(&self) {
        self.handle.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::task::{Context, Poll, Wake, Waker};

    /// Polls `future` to completion on this thread; the work itself runs on the
    /// `Bluevia` runtime.
    fn block_on<F: Future>(future: F) -> F::Output {
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
            std::thread::park_timeout(Duration::from_secs(1));
        }
    }

    #[derive(Default)]
    struct Collect(Mutex<Vec<State>>);

    impl StateListener for Collect {
        fn on_state(&self, state: State) {
            self.0.lock().unwrap().push(state);
        }
    }

    #[test]
    fn the_mock_device_through_the_exported_api() {
        let bluevia = Bluevia::mock().unwrap();
        let devices = block_on(bluevia.list_devices(200)).unwrap();
        let entry = devices
            .iter()
            .find(|d| d.id == "mock:battery")
            .expect("the demo device is listed");
        assert_eq!(entry.transport, Transport::Ble);

        // The mock holds nothing and has no Classic adapter.
        assert!(
            block_on(bluevia.list_connected_devices())
                .unwrap()
                .is_empty()
        );

        let device = block_on(bluevia.open(entry.id.clone(), Transport::Ble)).unwrap();
        let states = Arc::new(Collect::default());
        device.subscribe(states.clone());

        let battery = block_on(device.battery()).unwrap();
        assert_eq!(battery.protocol, "battery_service");
        assert_eq!(battery.parts[0].percent, 85);
        let Err(BlueviaError::Failed { kind, .. }) = block_on(device.noise(None)) else {
            panic!("the Battery Service has no noise control");
        };
        assert_eq!(kind, ErrorKind::Unsupported);

        let state = device.state();
        assert_eq!(state.link, LinkState::Open);
        assert_eq!(state.driver.as_deref(), Some("battery_service"));
        assert_eq!(state.features, [FeatureKind::Battery]);
        let timed = state.battery.unwrap();
        assert_eq!(timed.origin, ValueOrigin::Reply);
        assert!(timed.at_ms <= device.now_ms());

        device.close();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while device.state().link != LinkState::Closed {
            assert!(
                std::time::Instant::now() < deadline,
                "the device did not close"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        // The listener saw the battery and, last, the closed state.
        std::thread::sleep(Duration::from_millis(50));
        let seen = states.0.lock().unwrap();
        assert!(seen.iter().any(|s| s.battery.is_some()));
        assert_eq!(seen.last().unwrap().link, LinkState::Closed);
        drop(seen);
        let error = block_on(device.battery()).err().unwrap();
        assert!(matches!(
            error,
            BlueviaError::Failed {
                kind: ErrorKind::Disconnected,
                ..
            }
        ));
    }
}
