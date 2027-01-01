//! Which devices to keep open: automatic opening, retries, transport fallback and one
//! session per logical device.
//!
//! [`Manager`] only decides. Callers feed it what the OS lists and what happens to links,
//! together with the time, and carry out the returned [`Action`]s. It performs no I/O, so
//! every rule can be tested without Bluetooth, a runtime or waiting.

use crate::identity::{Association, DeviceGroup, Endpoint, Transport, group};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// A link that drops sooner than this after opening counts as a setback.
const EARLY: Duration = Duration::from_secs(30);
/// Setbacks in a row after which a device is left alone until it reconnects or is opened
/// by hand.
const MAX_SETBACKS: u32 = 3;
/// Default pause before a failed automatic open is tried again: a device the OS just
/// connected may not accept a control channel yet.
pub const RETRY_DELAY: Duration = Duration::from_secs(3);

pub type SessionId = u64;

/// What the user chose and what was learned; callers store it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preferences {
    /// IDs of the groups opened automatically when the OS connects them.
    pub remembered: BTreeSet<String>,
    pub associations: Vec<Association>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Open {
        since: Duration,
    },
    /// The connection was never established.
    Failed {
        reason: Option<String>,
        at: Duration,
    },
    /// The link ended after it was open; the next listing reopens or removes the session.
    Dropped {
        early: bool,
    },
}

/// One connection to one endpoint. Reopening makes a new session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: SessionId,
    pub endpoint: Endpoint,
    /// Opened because the OS connected the device, not by hand.
    pub automatic: bool,
    /// The session this one continues, after a drop, a retry or a change of transport.
    pub replaces: Option<SessionId>,
    pub phase: Phase,
}

impl Session {
    pub fn failed(&self) -> bool {
        matches!(self.phase, Phase::Failed { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Connect and report with [`Manager::link_opened`], [`Manager::link_closed`] and
    /// [`Manager::finished`].
    Open {
        session: SessionId,
        endpoint: Endpoint,
    },
    /// End the connection, or abandon it if it is still opening.
    Close(SessionId),
}

#[derive(Debug)]
pub struct Manager {
    preferences: Preferences,
    retry_delay: Duration,
    /// The latest scan and the latest look at what the OS holds.
    scanned: Vec<Endpoint>,
    held: Vec<Endpoint>,
    groups: Vec<DeviceGroup>,
    sessions: Vec<Session>,
    last_id: SessionId,
    /// Groups opened during their current connection, so that closing one by hand is not
    /// undone right away.
    opened: BTreeSet<String>,
    /// How often in a row opening failed or the link dropped early, by group.
    setbacks: BTreeMap<String, u32>,
}

impl Manager {
    pub fn new(preferences: Preferences, retry_delay: Duration) -> Self {
        Self {
            preferences,
            retry_delay,
            scanned: Vec::new(),
            held: Vec::new(),
            groups: Vec::new(),
            sessions: Vec::new(),
            last_id: 0,
            opened: BTreeSet::new(),
            setbacks: BTreeMap::new(),
        }
    }

    pub fn groups(&self) -> &[DeviceGroup] {
        &self.groups
    }

    /// At most one per group, oldest first.
    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    /// The group `endpoint` belongs to, while the device is listed.
    pub fn group_of(&self, endpoint: &Endpoint) -> Option<&DeviceGroup> {
        self.groups.iter().find(|group| group.contains(endpoint))
    }

    fn session_in(&self, group: &DeviceGroup) -> Option<&Session> {
        self.sessions.iter().find(|s| group.contains(&s.endpoint))
    }

    fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.id == id)
    }

    // --- Listings ------------------------------------------------------------------------

    /// A finished scan: everything found, connected or not.
    pub fn scanned(&mut self, endpoints: Vec<Endpoint>) {
        self.scanned = endpoints;
        self.regroup();
    }

    /// What the OS holds right now. Ends sessions whose device went away and opens
    /// remembered devices that are connected.
    pub fn held(&mut self, endpoints: Vec<Endpoint>, now: Duration) -> Vec<Action> {
        self.held = endpoints;
        self.regroup();
        let connected: BTreeSet<String> = self
            .groups
            .iter()
            .filter(|group| group.connected)
            .map(|group| group.id.clone())
            .collect();
        self.opened.retain(|id| connected.contains(id));
        self.setbacks.retain(|id, _| connected.contains(id));

        let mut actions = Vec::new();
        for session in self.sessions.clone() {
            self.review(&session, now, &mut actions);
        }
        for group in self.groups.clone() {
            if !group.connected || !self.is_remembered(&group) || self.opened.contains(&group.id) {
                continue;
            }
            let previous = match self.session_in(&group) {
                Some(session) if !session.failed() => continue,
                Some(session) => Some(session.id),
                None => None,
            };
            self.reopen(&group, previous, &mut actions);
        }
        actions
    }

    fn review(&mut self, session: &Session, now: Duration, actions: &mut Vec<Action>) {
        let group = self.group_of(&session.endpoint).cloned();
        // Two endpoints turned out to be one device. Keep the session that is furthest.
        let best = group.as_ref().and_then(|group| self.best_session_in(group));
        if best.is_some_and(|best| best != session.id) {
            return self.end(session.id, actions);
        }
        let connected = group.as_ref().filter(|group| group.connected);
        let remembered = connected.filter(|group| self.is_remembered(group)).cloned();
        match &session.phase {
            Phase::Dropped { early } => {
                // The OS has it again, or never lost it. Stop when the link does not last,
                // such as while another app holds the channel.
                let Some(group) = remembered else {
                    return self.end(session.id, actions);
                };
                let count = if *early { self.setback(&group.id) } else { 0 };
                self.setbacks.insert(group.id.clone(), count);
                if count < MAX_SETBACKS {
                    self.reopen(&group, Some(session.id), actions);
                } else {
                    self.end(session.id, actions);
                }
            }
            Phase::Failed { .. } if session.endpoint.connected && connected.is_none() => {
                self.end(session.id, actions);
            }
            Phase::Failed { at, .. } if session.automatic && now >= *at + self.retry_delay => {
                let Some(group) = remembered else { return };
                let count = self.setback(&group.id);
                // The last failure stays visible.
                if count < MAX_SETBACKS {
                    self.setbacks.insert(group.id.clone(), count);
                    self.reopen(&group, Some(session.id), actions);
                }
            }
            _ => {}
        }
    }

    /// An open session before one that is opening, dropped or failed; then the oldest.
    fn best_session_in(&self, group: &DeviceGroup) -> Option<SessionId> {
        self.sessions
            .iter()
            .filter(|session| group.contains(&session.endpoint))
            .min_by_key(|session| match session.phase {
                Phase::Open { .. } => 0,
                Phase::Opening => 1,
                Phase::Dropped { .. } => 2,
                Phase::Failed { .. } => 3,
            })
            .map(|session| session.id)
    }

    /// The number of setbacks including one that just happened.
    fn setback(&self, group: &str) -> u32 {
        self.setbacks.get(group).copied().unwrap_or_default() + 1
    }

    fn regroup(&mut self) {
        let held: BTreeSet<String> = self.held.iter().map(Endpoint::key).collect();
        let mut endpoints = self.held.clone();
        endpoints.extend(
            self.scanned
                .iter()
                .filter(|endpoint| !held.contains(&endpoint.key()))
                // Found by a scan but not held right now, so not connected.
                .map(|endpoint| Endpoint {
                    connected: false,
                    ..endpoint.clone()
                }),
        );
        self.groups = group(&endpoints, &self.preferences.associations);
    }

    // --- Sessions ------------------------------------------------------------------------

    /// Opens `endpoint` by hand, beside what is open already. `remember` also opens it
    /// automatically from now on. An existing session is kept unless it failed.
    pub fn open(&mut self, endpoint: Endpoint, remember: bool) -> (SessionId, Vec<Action>) {
        let group = self.group_of(&endpoint).cloned();
        let existing = match &group {
            Some(group) => self.session_in(group),
            None => {
                let key = endpoint.key();
                self.sessions.iter().find(|s| s.endpoint.key() == key)
            }
        };
        let mut actions = Vec::new();
        let previous = match existing {
            Some(session) if !session.failed() => return (session.id, actions),
            Some(session) => Some(session.id),
            None => None,
        };
        if let Some(group) = group {
            self.setbacks.remove(&group.id);
            if remember {
                self.preferences.remembered.insert(group.id.clone());
            }
            self.opened.insert(group.id);
        }
        let id = self.begin(endpoint, false, previous, &mut actions);
        (id, actions)
    }

    /// Closes a session by hand; the device is not reopened during this connection.
    pub fn close(&mut self, id: SessionId) -> Vec<Action> {
        let mut actions = Vec::new();
        self.end(id, &mut actions);
        actions
    }

    fn reopen(
        &mut self,
        group: &DeviceGroup,
        previous: Option<SessionId>,
        actions: &mut Vec<Action>,
    ) {
        let Some(endpoint) = group.primary().cloned() else {
            return;
        };
        self.opened.insert(group.id.clone());
        self.begin(endpoint, true, previous, actions);
    }

    /// Starts a session, in the place of `previous` if there is one.
    fn begin(
        &mut self,
        endpoint: Endpoint,
        automatic: bool,
        previous: Option<SessionId>,
        actions: &mut Vec<Action>,
    ) -> SessionId {
        self.last_id += 1;
        let session = Session {
            id: self.last_id,
            endpoint: endpoint.clone(),
            automatic,
            replaces: previous,
            phase: Phase::Opening,
        };
        let place = previous.and_then(|id| self.sessions.iter().position(|s| s.id == id));
        match place {
            Some(index) => {
                actions.push(Action::Close(self.sessions[index].id));
                self.sessions[index] = session;
            }
            None => self.sessions.push(session),
        }
        actions.push(Action::Open {
            session: self.last_id,
            endpoint,
        });
        self.last_id
    }

    fn end(&mut self, id: SessionId, actions: &mut Vec<Action>) {
        let before = self.sessions.len();
        self.sessions.retain(|session| session.id != id);
        if self.sessions.len() != before {
            actions.push(Action::Close(id));
        }
    }

    pub fn link_opened(&mut self, id: SessionId, now: Duration) {
        if let Some(session) = self.session_mut(id)
            && session.phase == Phase::Opening
        {
            session.phase = Phase::Open { since: now };
        }
    }

    /// The link ended, or could not be opened.
    pub fn link_closed(&mut self, id: SessionId, reason: Option<String>, now: Duration) {
        let Some(session) = self.session_mut(id) else {
            return;
        };
        session.phase = match session.phase {
            Phase::Opening => Phase::Failed { reason, at: now },
            Phase::Open { since } => Phase::Dropped {
                early: now.saturating_sub(since) < EARLY,
            },
            _ => return,
        };
    }

    /// The first readings are over. A device that answered is linked to its group; one that
    /// did not over BLE is tried over Classic, if it has that.
    pub fn finished(&mut self, id: SessionId, answered: bool) -> Vec<Action> {
        let mut actions = Vec::new();
        let Some(session) = self.sessions.iter().find(|s| s.id == id).cloned() else {
            return actions;
        };
        let Some(group) = self.group_of(&session.endpoint).cloned() else {
            return actions;
        };
        if answered {
            if self.is_remembered(&group) {
                self.associate(&group, &session.endpoint);
            }
        } else if session.endpoint.transport == Transport::Ble {
            let classic = group
                .entries
                .into_iter()
                .find(|e| e.transport == Transport::Classic && e.connected && e.supported);
            if let Some(classic) = classic {
                self.begin(classic, session.automatic, Some(id), &mut actions);
            }
        }
        actions
    }

    // --- Preferences ---------------------------------------------------------------------

    fn is_remembered(&self, group: &DeviceGroup) -> bool {
        self.preferences.remembered.contains(&group.id)
    }

    /// Turns automatic opening on or off. `answered` tells whether the open session, if
    /// any, has proven to work.
    pub fn set_remembered(&mut self, group: &str, on: bool, answered: bool) {
        if !on {
            self.preferences.remembered.remove(group);
            return;
        }
        self.preferences.remembered.insert(group.to_owned());
        let Some(group) = self.groups.iter().find(|g| g.id == group).cloned() else {
            return;
        };
        if answered && let Some(session) = self.session_in(&group).cloned() {
            self.associate(&group, &session.endpoint);
        }
    }

    /// Links the group's endpoints, preferring the one that answered.
    fn associate(&mut self, group: &DeviceGroup, preferred: &Endpoint) {
        let associations = &self.preferences.associations;
        let mut keys: BTreeSet<String> = group.entries.iter().map(Endpoint::key).collect();
        if let Some(existing) = associations.iter().find(|a| a.id == group.id) {
            keys.extend(existing.endpoint_keys.iter().cloned());
        }
        let mut updated: Vec<Association> = associations
            .iter()
            .filter(|a| a.id != group.id && !a.endpoint_keys.iter().any(|key| keys.contains(key)))
            .cloned()
            .collect();
        updated.push(Association {
            id: group.id.clone(),
            endpoint_keys: keys.into_iter().collect(),
            preferred_key: Some(preferred.key()),
        });
        updated.sort_by(|a, b| a.id.cmp(&b.id));
        if updated != self.preferences.associations {
            self.preferences.associations = updated;
            self.regroup();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: Duration = Duration::from_secs(3);

    fn at(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn endpoint(id: &str, transport: Transport, driver: Option<&str>) -> Endpoint {
        Endpoint {
            id: id.into(),
            name: Some(id.into()),
            transport,
            connected: true,
            supported: true,
            driver: driver.map(str::to_owned),
            rssi: None,
        }
    }

    fn ble(id: &str) -> Endpoint {
        endpoint(id, Transport::Ble, None)
    }

    fn remembering(endpoints: &[&Endpoint]) -> Manager {
        let remembered = endpoints.iter().map(|e| e.key()).collect();
        let preferences = Preferences {
            remembered,
            ..Preferences::default()
        };
        Manager::new(preferences, DELAY)
    }

    /// The sessions the actions open and close.
    fn split(actions: &[Action]) -> (Vec<SessionId>, Vec<SessionId>) {
        let (mut opened, mut closed) = (Vec::new(), Vec::new());
        for action in actions {
            match action {
                Action::Open { session, .. } => opened.push(*session),
                Action::Close(session) => closed.push(*session),
            }
        }
        (opened, closed)
    }

    #[test]
    fn every_remembered_connected_device_opens_once() {
        let (a, b, other) = (ble("a"), ble("b"), ble("other"));
        let mut manager = remembering(&[&a, &b]);
        let listing = vec![a.clone(), b, other];
        let actions = manager.held(listing.clone(), at(0));
        assert_eq!(split(&actions), (vec![1, 2], vec![]));
        assert!(manager.sessions().iter().all(|s| s.automatic));
        assert!(manager.held(listing.clone(), at(5)).is_empty());

        // Closed by hand: stays closed until the device reconnects.
        assert_eq!(manager.close(1), [Action::Close(1)]);
        assert!(manager.held(listing.clone(), at(10)).is_empty());
        manager.held(vec![], at(15));
        let (opened, _) = split(&manager.held(listing, at(20)));
        assert_eq!(opened.len(), 1);
        assert_eq!(manager.sessions().last().unwrap().endpoint, a);
    }

    #[test]
    fn opening_by_hand_keeps_other_sessions_and_one_per_device() {
        let (a, b) = (ble("a"), ble("b"));
        let mut manager = remembering(&[]);
        manager.held(vec![a.clone(), b.clone()], at(0));
        let (first, _) = manager.open(a.clone(), true);
        let (second, _) = manager.open(b.clone(), false);
        assert_ne!(first, second);
        assert_eq!(manager.open(a.clone(), true), (first, vec![]));
        assert_eq!(manager.sessions().len(), 2);
        let remembered: Vec<_> = manager.preferences().remembered.iter().collect();
        assert_eq!(remembered, [&a.key()]);
    }

    #[test]
    fn a_dropped_link_is_reopened_in_place_until_it_keeps_dropping_early() {
        let (a, b) = (ble("a"), ble("b"));
        let listing = vec![a.clone(), b.clone()];
        let mut manager = remembering(&[&a, &b]);
        manager.held(listing.clone(), at(0));
        let mut now = 0;
        // A link that lasted is reopened every time.
        for _ in 0..5 {
            let id = manager.sessions()[0].id;
            manager.link_opened(id, at(now));
            now += 60;
            manager.link_closed(id, None, at(now));
            let (opened, closed) = split(&manager.held(listing.clone(), at(now)));
            assert_eq!((opened.len(), closed), (1, vec![id]));
            assert_eq!(manager.sessions()[0].replaces, Some(id));
            assert_eq!(manager.sessions()[0].endpoint, a);
        }
        let mut reopened = 0;
        for _ in 0..6 {
            let Some(session) = manager.sessions().iter().find(|s| s.endpoint == a) else {
                break;
            };
            let id = session.id;
            manager.link_opened(id, at(now));
            now += 1;
            manager.link_closed(id, None, at(now));
            reopened += split(&manager.held(listing.clone(), at(now))).0.len();
        }
        assert_eq!(reopened, 2);
        assert_eq!(
            manager.sessions().len(),
            1,
            "the other device is unaffected"
        );
        // By hand it starts over.
        assert_eq!(split(&manager.open(a, true).1).0.len(), 1);
    }

    #[test]
    fn a_dropped_device_that_is_gone_or_forgotten_is_removed() {
        let (a, b) = (ble("a"), ble("b"));
        let mut manager = remembering(&[&a]);
        manager.held(vec![a.clone(), b.clone()], at(0));
        let (second, _) = manager.open(b.clone(), false);
        for id in [1, second] {
            manager.link_opened(id, at(0));
            manager.link_closed(id, None, at(60));
        }
        let (opened, closed) = split(&manager.held(vec![b], at(60)));
        assert_eq!((opened, closed), (vec![], vec![1, second]));
        assert!(manager.sessions().is_empty());
    }

    #[test]
    fn a_failed_automatic_open_is_retried_after_a_pause_and_then_stays_visible() {
        let a = ble("a");
        let mut manager = remembering(&[&a]);
        manager.held(vec![a.clone()], at(0));
        let fail = |manager: &mut Manager, now| {
            let id = manager.sessions()[0].id;
            manager.link_closed(id, Some("not ready".into()), at(now));
            assert!(manager.finished(id, false).is_empty());
        };
        fail(&mut manager, 1);
        assert!(manager.held(vec![a.clone()], at(2)).is_empty(), "too soon");
        assert_eq!(manager.held(vec![a.clone()], at(4)).len(), 2);
        fail(&mut manager, 5);
        assert_eq!(manager.held(vec![a.clone()], at(8)).len(), 2);
        fail(&mut manager, 9);
        assert!(manager.held(vec![a.clone()], at(100)).is_empty());
        assert!(manager.sessions()[0].failed());
        // Reconnecting clears the failure and the count.
        manager.held(vec![], at(101));
        assert!(manager.sessions().is_empty());
        assert_eq!(manager.held(vec![a], at(102)).len(), 1);
    }

    #[test]
    fn a_failed_open_by_hand_waits_for_the_user() {
        let mut a = ble("a");
        a.connected = false;
        let mut manager = remembering(&[]);
        manager.scanned(vec![a.clone()]);
        let (id, _) = manager.open(a.clone(), true);
        manager.link_closed(id, None, at(1));
        assert!(manager.held(vec![], at(100)).is_empty());
        assert!(manager.sessions()[0].failed());
        let (retry, actions) = manager.open(a, false);
        assert_eq!(split(&actions), (vec![retry], vec![id]));
    }

    #[test]
    fn a_silent_ble_endpoint_falls_back_to_classic_and_the_working_one_is_remembered() {
        let name = "OnePlus Nord Buds 4";
        let mut over_ble = ble("le");
        let mut classic = endpoint("br", Transport::Classic, Some("opo"));
        over_ble.name = Some(name.into());
        classic.name = Some(name.into());
        let mut manager = remembering(&[&classic]);
        let actions = manager.held(vec![over_ble.clone(), classic.clone()], at(0));
        assert!(matches!(&actions[..], [Action::Open { endpoint, .. }] if *endpoint == over_ble));
        let (opened, closed) = split(&manager.finished(1, false));
        assert_eq!((opened, closed), (vec![2], vec![1]));
        let session = &manager.sessions()[0];
        assert_eq!(session.endpoint, classic);
        assert!(session.automatic);
        assert!(manager.finished(2, true).is_empty());
        let saved = &manager.preferences().associations[0];
        assert_eq!(saved.preferred_key.as_ref(), Some(&classic.key()));
        assert_eq!(saved.endpoint_keys, [over_ble.key(), classic.key()]);
    }

    #[test]
    fn endpoints_that_turn_out_to_be_one_device_keep_the_working_session() {
        let classic = Endpoint {
            name: Some("WH-1000XM5".into()),
            ..endpoint("br", Transport::Classic, Some("sony"))
        };
        let alias = Endpoint {
            name: Some("LE_WH-1000XM5".into()),
            ..ble("le")
        };
        // What happened to the older BLE session, whether the newer Classic one is open,
        // and whether the older one stays.
        for (older, newer_open, keeps_older) in [
            ("opening", false, true),
            ("failed", false, false),
            ("opening", true, false),
            ("dropped", true, false),
            ("open", true, true),
        ] {
            let mut manager = remembering(&[&classic]);
            manager.held(vec![alias.clone()], at(0));
            let (first, _) = manager.open(alias.clone(), false);
            let (second, _) = manager.open(classic.clone(), false);
            match older {
                "open" => manager.link_opened(first, at(2)),
                "failed" => manager.link_closed(first, None, at(2)),
                "dropped" => {
                    manager.link_opened(first, at(2));
                    manager.link_closed(first, None, at(2));
                }
                _ => {}
            }
            if newer_open {
                manager.link_opened(second, at(2));
            }
            let actions = manager.held(vec![alias.clone(), classic.clone()], at(3));
            let redundant = if keeps_older { second } else { first };
            assert_eq!(actions, [Action::Close(redundant)], "older: {older}");
        }
    }

    #[test]
    fn late_news_about_an_ended_session_is_ignored() {
        let a = ble("a");
        let mut manager = remembering(&[&a]);
        manager.held(vec![a], at(0));
        manager.close(1);
        manager.link_opened(1, at(1));
        manager.link_closed(1, None, at(2));
        assert!(manager.finished(1, true).is_empty());
        assert!(manager.sessions().is_empty());
        assert!(manager.preferences().associations.is_empty());
    }
}
