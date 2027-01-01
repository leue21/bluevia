//! Carries out what [`bluevia_device::manager`] decides: opens and closes devices, takes the
//! first readings and keeps batteries current.

use crate::{
    Bluevia, BlueviaError, Device, DeviceAssociation, DeviceEntry, DeviceGroupInfo, ErrorKind,
    Result,
};
use bluevia_device::manager::{self as policy, Action, Phase, SessionId};
use bluevia_device::state::Connection;
use bluevia_device::time::{Timer, TokioTimer};
use bluevia_device::{DeviceState, Subscription, identity::Endpoint};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

/// What the user chose and what was learned about devices; the app stores it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ManagerPreferences {
    /// IDs of the groups opened automatically when the OS connects them, sorted.
    pub remembered: Vec<String>,
    pub associations: Vec<DeviceAssociation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SessionPhase {
    Opening,
    Open,
    /// The connection was never established.
    Failed,
    /// The link ended after it was open; the next poll reopens or removes the session.
    Dropped,
}

/// One connection to one device. Reopening makes a new session.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionInfo {
    pub id: u64,
    pub entry: DeviceEntry,
    /// Opened because the OS connected the device, not by hand.
    pub automatic: bool,
    /// The session this one continues, after a drop, a retry or a change of transport.
    pub replaces: Option<u64>,
    pub phase: SessionPhase,
    /// Why the connection failed.
    pub reason: Option<String>,
    /// Why the first battery or noise reading failed.
    pub battery_error: Option<String>,
    pub noise_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Overview {
    pub groups: Vec<DeviceGroupInfo>,
    /// At most one per group.
    pub sessions: Vec<SessionInfo>,
    pub preferences: ManagerPreferences,
}

/// Told on a background thread that [`DeviceManager::overview`] changed.
#[uniffi::export(with_foreign)]
pub trait ManagerListener: Send + Sync {
    fn on_change(&self);
}

/// Keeps remembered devices open. Does nothing on its own: call [`DeviceManager::poll`]
/// regularly and after system events.
#[derive(uniffi::Object)]
pub struct DeviceManager(Arc<Core>);

struct Core {
    bluevia: Arc<Bluevia>,
    listener: Arc<dyn ManagerListener>,
    timer: TokioTimer,
    /// Polls run one after another, so an older listing never replaces a newer one.
    polls: tokio::sync::Mutex<()>,
    inner: Mutex<Inner>,
}

struct Inner {
    policy: policy::Manager,
    live: HashMap<SessionId, Live>,
}

/// What belongs to a session beyond the policy's view of it.
#[derive(Default)]
struct Live {
    device: Option<Arc<Device>>,
    battery_error: Option<String>,
    noise_error: Option<String>,
}

#[uniffi::export]
impl Bluevia {
    /// A manager for this backend's devices. `retry_delay_ms` is the pause before a failed
    /// automatic open is tried again (3 s by default).
    pub fn manager(
        self: Arc<Self>,
        preferences: ManagerPreferences,
        listener: Arc<dyn ManagerListener>,
        retry_delay_ms: Option<u64>,
    ) -> Arc<DeviceManager> {
        let timer = {
            let _context = self.runtime.enter();
            TokioTimer::new()
        };
        let preferences = policy::Preferences {
            remembered: preferences.remembered.into_iter().collect(),
            associations: preferences
                .associations
                .into_iter()
                .map(Into::into)
                .collect(),
        };
        let retry_delay = retry_delay_ms.map_or(policy::RETRY_DELAY, Duration::from_millis);
        Arc::new(DeviceManager(Arc::new(Core {
            bluevia: self,
            listener,
            timer,
            polls: tokio::sync::Mutex::default(),
            inner: Mutex::new(Inner {
                policy: policy::Manager::new(preferences, retry_delay),
                live: HashMap::new(),
            }),
        })))
    }
}

#[uniffi::export]
impl DeviceManager {
    pub fn overview(&self) -> Overview {
        let inner = self.0.lock();
        let preferences = inner.policy.preferences();
        Overview {
            groups: inner
                .policy
                .groups()
                .iter()
                .cloned()
                .map(Into::into)
                .collect(),
            sessions: inner
                .policy
                .sessions()
                .iter()
                .map(|session| info(session, inner.live.get(&session.id)))
                .collect(),
            preferences: ManagerPreferences {
                remembered: preferences.remembered.iter().cloned().collect(),
                associations: preferences
                    .associations
                    .iter()
                    .cloned()
                    .map(Into::into)
                    .collect(),
            },
        }
    }

    /// The open device of a session, for requests and its live state; `None` until the
    /// connection is made.
    pub fn device(&self, session: u64) -> Option<Arc<Device>> {
        self.0.lock().live.get(&session)?.device.clone()
    }

    /// Scans for `window_ms`. Connects to nothing.
    pub async fn scan(&self, window_ms: u64) -> Result<()> {
        let found = self.0.bluevia.list_devices(window_ms).await?;
        self.0.apply(|policy, _| {
            policy.scanned(found);
            Vec::new()
        });
        Ok(())
    }

    /// Looks at what the OS holds: opens remembered devices that connected, ends sessions
    /// whose device went away and asks for battery levels devices do not report themselves.
    pub async fn poll(&self) -> Result<()> {
        let core = &self.0;
        let _turn = core.polls.lock().await;
        let held = core.bluevia.list_connected_devices().await?;
        let mut regrouped = false;
        let acted = core.update(|policy, now| {
            let before = policy.groups().to_vec();
            let actions = policy.held(held, now);
            regrouped = before != policy.groups();
            actions
        });
        // Most polls find nothing new.
        if acted || regrouped {
            core.listener.on_change();
        }
        core.refresh_batteries();
        Ok(())
    }

    /// Opens a device by hand, beside what is open already, and returns its session at
    /// once. `remember` also opens it automatically from now on.
    pub fn open(&self, entry: DeviceEntry, remember: bool) -> u64 {
        let mut id = 0;
        self.0.apply(|policy, _| {
            let (session, actions) = policy.open(entry.into(), remember);
            id = session;
            actions
        });
        id
    }

    /// Closes a session by hand; the device is not reopened during this connection.
    pub fn close(&self, session: u64) {
        self.0.apply(|policy, _| policy.close(session));
    }

    /// Turns automatic opening of a group on or off.
    pub fn set_remembered(&self, group: String, on: bool) {
        {
            let inner = &mut *self.0.lock();
            let answered = inner
                .policy
                .sessions()
                .iter()
                .filter(|s| {
                    inner
                        .policy
                        .group_of(&s.endpoint)
                        .is_some_and(|g| g.id == group)
                })
                .filter_map(|s| inner.live.get(&s.id)?.device.as_ref())
                .map(|device| device.handle.state())
                .any(|state| state.battery.is_some() || state.noise.is_some());
            inner.policy.set_remembered(&group, on, answered);
        }
        self.0.listener.on_change();
    }
}

fn info(session: &policy::Session, live: Option<&Live>) -> SessionInfo {
    let (phase, reason) = match &session.phase {
        Phase::Opening => (SessionPhase::Opening, None),
        Phase::Open { .. } => (SessionPhase::Open, None),
        Phase::Failed { reason, .. } => (SessionPhase::Failed, reason.clone()),
        Phase::Dropped { .. } => (SessionPhase::Dropped, None),
    };
    SessionInfo {
        id: session.id,
        entry: session.endpoint.clone().into(),
        automatic: session.automatic,
        replaces: session.replaces,
        phase,
        reason,
        battery_error: live.and_then(|live| live.battery_error.clone()),
        noise_error: live.and_then(|live| live.noise_error.clone()),
    }
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Updates the policy, carries out what it decided and tells the listener.
    fn apply(self: &Arc<Self>, change: impl FnOnce(&mut policy::Manager, Duration) -> Vec<Action>) {
        self.update(change);
        self.listener.on_change();
    }

    /// [`Core::apply`] without telling the listener. Returns whether there was anything to
    /// carry out.
    fn update(
        self: &Arc<Self>,
        change: impl FnOnce(&mut policy::Manager, Duration) -> Vec<Action>,
    ) -> bool {
        let mut ended = Vec::new();
        let acted;
        {
            let mut inner = self.lock();
            let actions = change(&mut inner.policy, self.timer.now());
            acted = !actions.is_empty();
            for action in actions {
                match action {
                    Action::Close(id) => ended.extend(inner.live.remove(&id)),
                    Action::Open { session, endpoint } => {
                        inner.live.insert(session, Live::default());
                        let (core, bluevia) = (Arc::downgrade(self), self.bluevia.clone());
                        self.bluevia
                            .runtime
                            .spawn(run(core, bluevia, session, endpoint));
                    }
                }
            }
        }
        for device in ended.into_iter().filter_map(|live| live.device) {
            device.close();
        }
        acted
    }

    /// Asks open devices that do not report battery changes, unless they are busy.
    fn refresh_batteries(&self) {
        let inner = self.lock();
        for session in inner.policy.sessions() {
            let connected = inner
                .policy
                .group_of(&session.endpoint)
                .is_some_and(|g| g.connected);
            let device = inner.live.get(&session.id).and_then(|l| l.device.clone());
            let Some(device) = device.filter(|_| connected) else {
                continue;
            };
            if needs_refresh(&device.handle.state()) && device.is_idle() {
                // The reply updates the state; a failed refresh keeps the last level.
                self.bluevia.runtime.spawn(async move {
                    let _ = device.battery().await;
                });
            }
        }
    }

    /// Hands a new connection to its session. False when that ended in the meantime.
    fn attach(&self, id: SessionId, device: &Arc<Device>) -> bool {
        match self.lock().live.get_mut(&id) {
            Some(live) => live.device = Some(device.clone()),
            None => return false,
        }
        self.listener.on_change();
        true
    }
}

/// Only batteries that were read once and whose changes the device may not report.
fn needs_refresh(state: &DeviceState) -> bool {
    state.connection == Connection::Open && state.battery_needs_polling && state.battery.is_some()
}

/// One session from connecting to the end of its link. Holds the manager weakly, so that
/// dropping the manager ends its connections.
async fn run(core: Weak<Core>, bluevia: Arc<Bluevia>, id: SessionId, endpoint: Endpoint) {
    let entry: DeviceEntry = endpoint.into();
    let opened = bluevia.open(entry.id, entry.transport).await;
    drop(bluevia);
    let device = match opened {
        Ok(device) => device,
        Err(error) => {
            if let Some(core) = core.upgrade() {
                core.apply(|policy, now| {
                    policy.link_closed(id, Some(error.to_string()), now);
                    policy.finished(id, false)
                });
            }
            return;
        }
    };
    if !core.upgrade().is_some_and(|core| core.attach(id, &device)) {
        device.close();
        return;
    }
    let watching = watch(
        core.clone(),
        id,
        device.handle.subscribe(),
        device.handle.state(),
    );
    tokio::join!(watching, read(core, id, device));
}

/// Passes the link's progress on to the policy.
async fn watch(core: Weak<Core>, id: SessionId, mut changes: Subscription, mut state: DeviceState) {
    let mut last = Connection::Opening;
    loop {
        if state.connection != last {
            last = state.connection.clone();
            let Some(core) = core.upgrade() else { return };
            core.apply(|policy, now| {
                match &last {
                    Connection::Opening => {}
                    Connection::Open => policy.link_opened(id, now),
                    Connection::Closed { reason } => policy.link_closed(id, reason.clone(), now),
                }
                Vec::new()
            });
        }
        match changes.changed().await {
            Some(new) => state = new,
            None => return,
        }
    }
}

/// Reads battery and noise mode once (read-only queries).
async fn read(core: Weak<Core>, id: SessionId, device: Arc<Device>) {
    let battery = device.battery().await.map(drop);
    let noise = device.noise(None).await.map(drop);
    drop(device);
    let Some(core) = core.upgrade() else { return };
    let answered = battery.is_ok() || noise.is_ok();
    if let Some(live) = core.lock().live.get_mut(&id) {
        live.battery_error = failure(battery);
        live.noise_error = failure(noise);
    }
    core.apply(|policy, _| policy.finished(id, answered));
}

/// The error to show. A feature the device does not offer is not one.
fn failure(result: Result<()>) -> Option<String> {
    match result {
        Ok(())
        | Err(BlueviaError::Failed {
            kind: ErrorKind::Unsupported,
            ..
        }) => None,
        Err(error) => Some(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::block_on;
    use crate::{NoiseMode, Transport};

    #[derive(Default)]
    struct Count(std::sync::atomic::AtomicUsize);

    impl ManagerListener for Count {
        fn on_change(&self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn polls_that_find_nothing_new_are_silent() {
        let bluevia = Bluevia::mock().unwrap();
        let changes = Arc::new(Count::default());
        let preferences = ManagerPreferences {
            remembered: Vec::new(),
            associations: Vec::new(),
        };
        let manager = bluevia.clone().manager(preferences, changes.clone(), None);
        let count = || changes.0.load(std::sync::atomic::Ordering::SeqCst);
        block_on(manager.poll()).unwrap();
        assert_eq!(count(), 1);
        block_on(manager.poll()).unwrap();
        assert_eq!(count(), 1);
        bluevia.simulator().unwrap().set_present(false);
        block_on(manager.poll()).unwrap();
        assert_eq!(count(), 2);
    }

    #[derive(Default)]
    struct Ignore;

    impl ManagerListener for Ignore {
        fn on_change(&self) {}
    }

    const EARBUDS: &str = "ble:mock:earbuds";
    const HEADPHONES: &str = "ble:mock:headphones";

    fn manager(bluevia: &Arc<Bluevia>, remembered: &[&str]) -> Arc<DeviceManager> {
        bluevia.clone().manager(
            ManagerPreferences {
                remembered: remembered.iter().map(|id| id.to_string()).collect(),
                associations: Vec::new(),
            },
            Arc::new(Ignore),
            Some(0),
        )
    }

    fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn session(manager: &DeviceManager, id: &str) -> Option<SessionInfo> {
        let sessions = manager.overview().sessions;
        sessions.into_iter().find(|s| s.entry.id == id)
    }

    /// The device of an open session once its first battery level arrived.
    fn ready(manager: &DeviceManager, id: &str) -> (u64, Arc<Device>) {
        wait(id, || {
            let session = session(manager, id)?;
            let device = manager.device(session.id)?;
            let open = session.phase == SessionPhase::Open && device.state().battery.is_some();
            open.then_some((session.id, device))
        })
    }

    #[test]
    fn only_open_devices_that_do_not_report_their_battery_are_asked_again() {
        use bluevia_device::feature::{BatteryStatus, Protocol};
        use bluevia_device::{Observed, Origin};
        let due = DeviceState {
            connection: Connection::Open,
            battery_needs_polling: true,
            battery: Some(Observed {
                value: BatteryStatus {
                    protocol: Protocol::Opo,
                    components: Vec::new(),
                    raw: Vec::new(),
                },
                origin: Origin::Reply,
                at: Duration::ZERO,
            }),
            ..DeviceState::default()
        };
        assert!(needs_refresh(&due));
        for state in [
            DeviceState {
                connection: Connection::Opening,
                ..due.clone()
            },
            DeviceState {
                battery_needs_polling: false,
                ..due.clone()
            },
            DeviceState {
                battery: None,
                ..due
            },
        ] {
            assert!(!needs_refresh(&state));
        }
    }

    #[test]
    fn a_dropped_device_comes_back_without_disturbing_another() {
        let bluevia = Bluevia::mock().unwrap();
        let simulator = bluevia.simulator().unwrap();
        let manager = manager(&bluevia, &[EARBUDS, HEADPHONES]);
        block_on(manager.poll()).unwrap();
        let (headphones, _) = ready(&manager, "mock:headphones");
        let (first, device) = ready(&manager, "mock:earbuds");
        block_on(device.noise(Some(NoiseMode::On))).unwrap();

        simulator.drop_link();
        wait("drop", || {
            (session(&manager, "mock:earbuds")?.phase == SessionPhase::Dropped).then_some(())
        });
        block_on(manager.poll()).unwrap();
        let (second, device) = ready(&manager, "mock:earbuds");
        assert_ne!(first, second);
        // The earbuds kept their mode.
        let noise = block_on(device.noise(None)).unwrap();
        assert_eq!(noise.current.mode, Some(NoiseMode::On));
        assert_eq!(ready(&manager, "mock:headphones").0, headphones);

        // Out of range and back.
        simulator.set_present(false);
        wait("loss", || {
            (session(&manager, "mock:earbuds")?.phase == SessionPhase::Dropped).then_some(())
        });
        block_on(manager.poll()).unwrap();
        assert!(session(&manager, "mock:earbuds").is_none());
        simulator.set_present(true);
        block_on(manager.poll()).unwrap();
        ready(&manager, "mock:earbuds");
    }

    #[test]
    fn a_slow_device_delays_neither_others_nor_closing() {
        let bluevia = Bluevia::mock().unwrap();
        let simulator = bluevia.simulator().unwrap();
        simulator.pause();
        let manager = manager(&bluevia, &[EARBUDS, HEADPHONES]);
        block_on(manager.poll()).unwrap();
        let (_, headphones) = ready(&manager, "mock:headphones");
        assert_eq!(block_on(headphones.battery()).unwrap().parts[0].percent, 18);
        let slow = session(&manager, "mock:earbuds").unwrap();
        let device = wait("link", || manager.device(slow.id));
        assert!(device.state().battery.is_none());
        simulator.resume();
        assert_eq!(ready(&manager, "mock:earbuds").0, slow.id);

        simulator.pause();
        manager.close(slow.id);
        assert!(session(&manager, "mock:earbuds").is_none());
        block_on(manager.poll()).unwrap();
        assert!(session(&manager, "mock:earbuds").is_none());
    }

    #[test]
    fn what_the_earbuds_report_arrives_without_a_request() {
        let bluevia = Bluevia::mock().unwrap();
        let simulator = bluevia.simulator().unwrap();
        let manager = manager(&bluevia, &[EARBUDS]);
        block_on(manager.poll()).unwrap();
        let (_, device) = ready(&manager, "mock:earbuds");
        let mode = || device.state().noise?.value.mode;
        wait("first mode", || {
            (mode() == Some(NoiseMode::Off)).then_some(())
        });
        simulator.press();
        wait("press", || (mode() == Some(NoiseMode::On)).then_some(()));
        simulator.set_battery(40, 50, true);
        wait("battery", || {
            (device.state().battery?.value.parts[0].percent == 40).then_some(())
        });
    }

    #[test]
    fn opening_by_hand_remembers_and_links_the_device_once_it_answered() {
        let bluevia = Bluevia::mock().unwrap();
        let manager = manager(&bluevia, &[]);
        block_on(manager.poll()).unwrap();
        assert!(manager.overview().sessions.is_empty());
        let entry = manager.overview().groups[0].entries[0].clone();
        let id = manager.open(entry.clone(), true);
        assert_eq!(manager.open(entry, true), id);
        let preferences = wait("association", || {
            let preferences = manager.overview().preferences;
            (!preferences.associations.is_empty()).then_some(preferences)
        });
        assert_eq!(preferences.remembered, [EARBUDS]);
        assert_eq!(preferences.associations[0].id, EARBUDS);
    }

    #[test]
    fn a_missing_device_fails_with_a_reason_and_dropping_the_manager_closes_devices() {
        let bluevia = Bluevia::mock().unwrap();
        bluevia.simulator().unwrap().set_present(false);
        let manager = manager(&bluevia, &[HEADPHONES]);
        block_on(manager.poll()).unwrap();
        let (_, device) = ready(&manager, "mock:headphones");
        let absent = DeviceEntry {
            id: "absent".into(),
            name: None,
            transport: Transport::Ble,
            connected: false,
            supported: true,
            rssi: None,
            driver: None,
        };
        let id = manager.open(absent, true);
        let failed = wait("failure", || {
            let sessions = manager.overview().sessions;
            sessions
                .into_iter()
                .find(|s| s.id == id && s.phase == SessionPhase::Failed)
        });
        assert!(failed.reason.is_some());

        // Only the connection's own state is left to look at.
        let mut changes = device.handle.subscribe();
        drop((manager, device));
        let closed = bluevia.spawn(async move {
            tokio::time::timeout(Duration::from_secs(5), async {
                while changes.changed().await.is_some() {}
            })
            .await
        });
        assert!(block_on(closed).unwrap().is_ok(), "the device stayed open");
    }
}
