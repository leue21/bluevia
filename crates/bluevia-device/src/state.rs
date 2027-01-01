//! The live state of one device and subscriptions to its changes.

use crate::feature::{BatteryStatus, Capabilities, GestureTable, Report, ReportedMode};
use crate::runner::Answer;
use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Poll, Waker};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Connection {
    /// Looking up services and opening the link; nothing has been sent yet.
    Opening,
    Open,
    /// The link ended. `reason` is `None` when it was closed on request.
    Closed {
        reason: Option<String>,
    },
}

/// How a value became known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The device's reply to a request.
    Reply,
    /// A report the device sent on its own.
    Report,
}

/// A value with where and when it came from. `at` is the handle's timer time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed<T> {
    pub value: T,
    pub origin: Origin,
    pub at: Duration,
}

/// The last known level of one battery part, kept while the part reports unknown (such as
/// the case once both buds are out of it). Held in memory only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastKnown {
    pub id: Option<u8>,
    pub name: Option<&'static str>,
    pub percent: u8,
    /// When that level was reported, on the handle's timer.
    pub at: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceState {
    pub connection: Connection,
    /// The driver serving the device, once chosen.
    pub driver: Option<&'static str>,
    pub capabilities: Capabilities,
    /// Whether a live view has to ask for the battery from time to time.
    pub battery_needs_polling: bool,
    pub battery: Option<Observed<BatteryStatus>>,
    /// The last known level of each battery part that reported one.
    pub battery_last_known: Vec<LastKnown>,
    pub noise: Option<Observed<ReportedMode>>,
    pub gestures: Option<Observed<GestureTable>>,
}

impl Default for DeviceState {
    fn default() -> Self {
        Self {
            connection: Connection::Opening,
            driver: None,
            capabilities: Capabilities::default(),
            battery_needs_polling: false,
            battery: None,
            battery_last_known: Vec::new(),
            noise: None,
            gestures: None,
        }
    }
}

impl DeviceState {
    /// The last known level of `id`/`name`, if the part ever reported one.
    pub fn last_known(&self, id: Option<u8>, name: Option<&str>) -> Option<&LastKnown> {
        self.battery_last_known
            .iter()
            .find(|k| k.id == id && k.name == name)
    }

    fn remember(&mut self, status: &BatteryStatus, at: Duration) {
        for part in status.components.iter().filter(|c| c.known) {
            let entry = LastKnown {
                id: part.id,
                name: part.name,
                percent: part.percent,
                at,
            };
            match self
                .battery_last_known
                .iter_mut()
                .find(|k| k.id == part.id && k.name == part.name)
            {
                Some(known) => *known = entry,
                None => self.battery_last_known.push(entry),
            }
        }
    }

    pub(crate) fn apply_answer(&mut self, answer: &Answer, at: Duration) {
        let origin = Origin::Reply;
        match answer {
            Answer::Battery(status) => {
                self.remember(status, at);
                self.battery = Some(Observed {
                    value: status.clone(),
                    origin,
                    at,
                });
            }
            Answer::Noise(status) => {
                self.noise = Some(Observed {
                    value: status.mode.clone(),
                    origin,
                    at,
                });
            }
            // Presets are read on demand and have no live notification stream.
            Answer::Equalizer { .. } => {}
            Answer::Gestures(table) => {
                self.gestures = Some(Observed {
                    value: table.clone(),
                    origin,
                    at,
                });
            }
        }
    }

    pub(crate) fn apply_report(&mut self, report: Report, at: Duration) {
        let origin = Origin::Report;
        match report {
            Report::Battery(status) => {
                self.remember(&status, at);
                self.battery = Some(Observed {
                    value: status,
                    origin,
                    at,
                });
            }
            Report::Noise(mode) => {
                self.noise = Some(Observed {
                    value: mode,
                    origin,
                    at,
                });
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Updates are short and leave consistent data even if one panicked.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The state shared by a device's handle, its driver future and its subscriptions.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    version: u64,
    state: DeviceState,
    next_subscriber: u64,
    wakers: HashMap<u64, Waker>,
}

impl Shared {
    pub(crate) fn snapshot(&self) -> DeviceState {
        lock(&self.inner).state.clone()
    }

    /// Applies `change` and wakes every subscription.
    pub(crate) fn update(&self, change: impl FnOnce(&mut DeviceState)) {
        let mut inner = lock(&self.inner);
        change(&mut inner.state);
        inner.version += 1;
        for (_, waker) in inner.wakers.drain() {
            waker.wake();
        }
    }

    pub(crate) fn subscribe(self: &Arc<Self>) -> Subscription {
        let mut inner = lock(&self.inner);
        let id = inner.next_subscriber;
        inner.next_subscriber += 1;
        Subscription {
            shared: self.clone(),
            id,
            seen: inner.version,
            closed_seen: false,
        }
    }
}

/// Yields the device's state after changes. A slow reader skips intermediate states and
/// gets the newest one.
#[derive(Debug)]
pub struct Subscription {
    shared: Arc<Shared>,
    id: u64,
    seen: u64,
    closed_seen: bool,
}

impl Subscription {
    /// The state after the next change, or `None` once the closed state was delivered.
    /// Cancel-safe.
    pub async fn changed(&mut self) -> Option<DeviceState> {
        poll_fn(|cx| {
            let mut inner = lock(&self.shared.inner);
            if inner.version != self.seen {
                self.seen = inner.version;
                let state = inner.state.clone();
                inner.wakers.remove(&self.id);
                if matches!(state.connection, Connection::Closed { .. }) {
                    self.closed_seen = true;
                }
                return Poll::Ready(Some(state));
            }
            if self.closed_seen || matches!(inner.state.connection, Connection::Closed { .. }) {
                return Poll::Ready(None);
            }
            inner.wakers.insert(self.id, cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        lock(&self.shared.inner).wakers.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::{NoiseMode, Protocol};
    use std::future::Future;
    use std::pin::pin;
    use std::task::Context;

    fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
        let mut future = pin!(future);
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn subscriptions_see_the_newest_state_then_end_after_closing() {
        let shared = Arc::new(Shared::default());
        let mut subscription = shared.subscribe();
        assert!(poll_once(subscription.changed()).is_pending());

        shared.update(|s| s.connection = Connection::Open);
        shared.update(|s| {
            s.apply_report(
                Report::Noise(ReportedMode::from_opo(0x10)),
                Duration::from_secs(1),
            )
        });
        let Poll::Ready(Some(state)) = poll_once(subscription.changed()) else {
            panic!("expected a change");
        };
        // Both updates arrive as one, newest state.
        assert_eq!(state.connection, Connection::Open);
        let noise = state.noise.unwrap();
        assert_eq!(noise.value.mode, Some(NoiseMode::On));
        assert_eq!(
            (noise.origin, noise.at),
            (Origin::Report, Duration::from_secs(1))
        );
        assert!(poll_once(subscription.changed()).is_pending());

        shared.update(|s| s.connection = Connection::Closed { reason: None });
        assert!(matches!(
            poll_once(subscription.changed()),
            Poll::Ready(Some(DeviceState {
                connection: Connection::Closed { .. },
                ..
            }))
        ));
        assert_eq!(poll_once(subscription.changed()), Poll::Ready(None));
        // A late subscriber ends at once.
        assert_eq!(poll_once(shared.subscribe().changed()), Poll::Ready(None));
    }

    #[test]
    fn an_unknown_case_level_keeps_the_last_known_one() {
        use crate::feature::BatteryComponent;
        let case = |percent, known| BatteryStatus {
            protocol: Protocol::Opo,
            components: vec![BatteryComponent {
                id: Some(3),
                name: Some("case"),
                percent,
                charging: Some(false),
                known,
            }],
            raw: Vec::new(),
        };
        let mut state = DeviceState::default();
        state.apply_report(Report::Battery(case(0, false)), Duration::from_secs(1));
        assert_eq!(state.last_known(Some(3), Some("case")), None);
        state.apply_report(Report::Battery(case(80, true)), Duration::from_secs(2));
        // Both buds taken out: the case turns unknown, its last level stays.
        state.apply_report(Report::Battery(case(0, false)), Duration::from_secs(3));
        let known = state.last_known(Some(3), Some("case")).unwrap();
        assert_eq!((known.percent, known.at), (80, Duration::from_secs(2)));
        assert!(!state.battery.unwrap().value.components[0].known);
    }

    #[test]
    fn answers_and_reports_replace_values_with_their_origin() {
        let mut state = DeviceState::default();
        let status = BatteryStatus {
            protocol: Protocol::Opo,
            components: Vec::new(),
            raw: vec![1],
        };
        state.apply_answer(&Answer::Battery(status.clone()), Duration::from_secs(2));
        assert_eq!(state.battery.as_ref().unwrap().origin, Origin::Reply);
        state.apply_report(Report::Battery(status), Duration::from_secs(3));
        let battery = state.battery.unwrap();
        assert_eq!(
            (battery.origin, battery.at),
            (Origin::Report, Duration::from_secs(3))
        );
    }
}
