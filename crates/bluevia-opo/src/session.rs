//! An OPO session as a sans-IO state machine: bytes and time in, actions out.
//!
//! The caller owns the transport and the clock. It passes a request, every received chunk
//! and every wake-up time it was asked for, and executes the returned actions. Time is the
//! duration since the caller's chosen start. One request runs at a time; the first one also
//! sends the opening capability query.
//!
//! The frames and timing reproduce the exchanges verified on OnePlus Nord Buds 4: the
//! capability query, then the request's frames. A noise change is confirmed by the buds'
//! own noise push with the new mode (which HeyMelody traffic shows just before the
//! acknowledgement); without one, by a mode read-back 1 s after the acknowledgement and,
//! if the mode is not reported yet, once more 2 s later.

use crate::NoiseProfile;
use crate::{
    BatteryLevel, CAPABILITIES_QUERY, CAPABILITIES_SEQUENCE, Frame, GESTURE_SEQUENCE,
    GestureBinding, NOISE_QUERY_SEQUENCE, NOISE_SET_SEQUENCE, NOISE_VERIFY_AGAIN_SEQUENCE,
    NOISE_VERIFY_SEQUENCE, NoiseMode, Notification, Reassembler, battery_query, capability_bits,
    command, gesture_query, noise_mode_query, noise_mode_set_with_profile, parse_battery,
    parse_gestures, parse_noise_mode, parse_notification, parse_set_reply,
};
use std::fmt;
use std::time::Duration;

/// Pause between a noise change's acknowledgement and the first read-back.
pub const VERIFY_DELAY: Duration = Duration::from_secs(1);
/// Extra pause before the single second read-back.
pub const VERIFY_RETRY_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Battery,
    ReadNoise,
    /// Set the mode and confirm it by reading it back; nothing is set when it is active.
    SetNoise(NoiseMode),
    Gestures,
    /// None reads the preset. A change always starts with a read.
    Equalizer(Option<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Battery {
        levels: Vec<BatteryLevel>,
        raw: Vec<u8>,
    },
    /// The reported mode byte.
    Noise { reported: u8 },
    NoiseSet {
        previous: u8,
        current: u8,
        /// Whether a set frame was sent.
        changed: bool,
    },
    Equalizer {
        current: u8,
        presets: &'static [&'static str],
    },
    Gestures {
        bindings: Vec<GestureBinding>,
        raw: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// No reply to `what` within the session's reply limit.
    Timeout {
        what: &'static str,
    },
    /// A reply arrived but could not be used.
    Invalid {
        what: &'static str,
        detail: String,
        raw: Vec<u8>,
    },
    /// The set was acknowledged, but the device still reports another mode.
    NotApplied {
        requested: NoiseMode,
        reported: u8,
        profile: NoiseProfile,
    },
    /// No verified mode mapping exists for the selected model.
    UnknownNoiseProfile,
    UnsupportedPreset,
    /// A request is already running.
    Busy,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout { what } => write!(f, "no {what} reply"),
            Self::Invalid { what, detail, raw } => {
                write!(f, "{what}: {detail}; raw reply: {}", hex(raw))
            }
            Self::NotApplied {
                requested,
                reported,
                profile,
            } => write!(
                f,
                "buds acknowledged {} but still report {}",
                requested.name(),
                profile.from_reported(*reported).map_or_else(
                    || format!("unknown ({reported:#04x})"),
                    |mode| mode.name().to_owned()
                )
            ),
            Self::UnknownNoiseProfile => {
                write!(f, "noise-mode writes require a verified device profile")
            }
            Self::UnsupportedPreset => {
                write!(f, "no known equalizer preset for this device or selection")
            }
            Self::Busy => write!(f, "another request is still running"),
        }
    }
}

impl std::error::Error for SessionError {}

/// A change the buds reported on their own, outside any request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Battery {
        levels: Vec<BatteryLevel>,
        /// The notification frame.
        raw: Vec<u8>,
    },
    /// The reported mode byte.
    Noise { reported: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send these bytes once.
    Send(Vec<u8>),
    /// The buds reported a change on their own; it may arrive at any time, also between
    /// requests, and does not affect the running request.
    Report(Report),
    /// Call `on_time` at (or after) this time. A later wake-up replaces an earlier one.
    WakeAt(Duration),
    /// The running request finished.
    Done(Result<Response, SessionError>),
}

/// A noise mode byte as text: its name, or the raw value when unknown.
pub fn describe_reported(byte: u8) -> String {
    match NoiseMode::from_reported(byte) {
        Some(mode) => mode.name().to_owned(),
        None => format!("unknown ({byte:#04x})"),
    }
}

fn hex(bytes: &[u8]) -> String {
    let parts: Vec<_> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    parts.join(" ")
}

/// Why a noise-mode read is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoiseRead {
    Report,
    BeforeSet(NoiseMode),
    Verify {
        target: NoiseMode,
        previous: u8,
        last_try: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Capabilities,
    Product,
    Battery,
    Noise {
        sequence: u8,
        purpose: NoiseRead,
    },
    SetAck {
        target: NoiseMode,
        previous: u8,
    },
    /// Waiting before a read-back; no reply is outstanding.
    Settle {
        target: NoiseMode,
        previous: u8,
        sequence: u8,
        last_try: bool,
        until: Duration,
    },
    Gestures,
    PresetRead,
    PresetAck(u8),
    PresetVerify(u8),
}

impl Step {
    /// The reply this step waits for: command, sequence and a name for messages.
    fn expects(self) -> Option<(u16, u8, &'static str)> {
        match self {
            Self::Capabilities => {
                Some((command::CAPABILITIES, CAPABILITIES_SEQUENCE, "capabilities"))
            }
            Self::Product => Some((command::PRODUCT, 0x24, "product ID")),
            Self::Battery => Some((command::BATTERY, crate::BATTERY_SEQUENCE, "battery")),
            Self::Noise { sequence, .. } => Some((command::TYPED_NOISE, sequence, "noise mode")),
            Self::SetAck { .. } => Some((command::SET_NOISE, NOISE_SET_SEQUENCE, "set noise mode")),
            Self::PresetRead => Some((command::EQ_PRESET, 0xa1, "equalizer preset")),
            Self::PresetAck(_) => Some((command::SET_EQ_PRESET, 0xa2, "equalizer acknowledgement")),
            Self::PresetVerify(_) => Some((command::EQ_PRESET, 0xa3, "equalizer verification")),
            Self::Gestures => Some((command::KEYS, GESTURE_SEQUENCE, "gesture")),
            Self::Settle { .. } => None,
        }
    }
}

#[derive(Debug)]
pub struct Session {
    reply_limit: Duration,
    noise_profile: NoiseProfile,
    product_attempted: bool,
    reassembler: Reassembler,
    capabilities: Option<Vec<usize>>,
    request: Option<Request>,
    step: Option<Step>,
    deadline: Duration,
    /// The last noise mode the buds pushed while a change was running.
    noise_push: Option<u8>,
}

impl Session {
    /// `reply_limit` bounds the wait for each reply.
    pub fn new(reply_limit: Duration) -> Self {
        Self::with_noise_profile(reply_limit, NoiseProfile::Unknown)
    }

    pub fn with_noise_profile(reply_limit: Duration, noise_profile: NoiseProfile) -> Self {
        Self {
            reply_limit,
            noise_profile,
            product_attempted: false,
            reassembler: Reassembler::default(),
            capabilities: None,
            request: None,
            step: None,
            deadline: Duration::ZERO,
            noise_push: None,
        }
    }

    /// Capability bits from the opening reply, once received.
    pub fn noise_profile(&self) -> NoiseProfile {
        self.noise_profile
    }

    pub fn capabilities(&self) -> Option<&[usize]> {
        self.capabilities.as_deref()
    }

    pub fn request(&mut self, request: Request, now: Duration) -> Vec<Action> {
        if self.request.is_some() {
            return vec![Action::Done(Err(SessionError::Busy))];
        }
        self.request = Some(request);
        if self.capabilities.is_none() {
            return self.send(Step::Capabilities, CAPABILITIES_QUERY.to_vec(), now);
        }
        self.begin(now)
    }

    pub fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Action> {
        let mut actions = Vec::new();
        for frame in self.reassembler.feed(bytes) {
            if frame.command == command::NOTIFY {
                if let Some(notification) = parse_notification(&frame.payload) {
                    let pushed_mode = match notification {
                        Notification::Noise(reported) => Some(reported),
                        Notification::Battery(_) => None,
                    };
                    actions.push(Action::Report(match notification {
                        Notification::Battery(levels) => Report::Battery {
                            levels,
                            raw: frame.encode().unwrap_or_default(),
                        },
                        Notification::Noise(reported) => Report::Noise { reported },
                    }));
                    if let Some(reported) = pushed_mode {
                        actions.extend(self.on_noise_push(reported));
                    }
                }
                continue;
            }
            let Some((command, sequence, _)) = self.step.and_then(Step::expects) else {
                continue;
            };
            if frame.answers(command, sequence) {
                actions.extend(self.advance(frame, now));
            }
        }
        actions
    }

    pub fn on_time(&mut self, now: Duration) -> Vec<Action> {
        match self.step {
            Some(Step::Settle {
                target,
                previous,
                sequence,
                last_try,
                until,
            }) if now >= until => self.send(
                Step::Noise {
                    sequence,
                    purpose: NoiseRead::Verify {
                        target,
                        previous,
                        last_try,
                    },
                },
                noise_mode_query(sequence),
                now,
            ),
            Some(Step::Product) if now >= self.deadline => self.begin(now),
            Some(step) if now >= self.deadline => match step.expects() {
                Some((_, _, what)) => self.finish(Err(SessionError::Timeout { what })),
                None => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// A noise push confirms a running change to the same mode: at once while waiting
    /// before the read-back, or with the acknowledgement when it comes first.
    fn on_noise_push(&mut self, reported: u8) -> Vec<Action> {
        match self.step {
            Some(Step::SetAck { .. }) => {
                self.noise_push = Some(reported);
                Vec::new()
            }
            Some(Step::Settle {
                target, previous, ..
            }) if self.noise_profile.from_reported(reported) == Some(target) => {
                self.finish(Ok(Response::NoiseSet {
                    previous,
                    current: reported,
                    changed: true,
                }))
            }
            _ => Vec::new(),
        }
    }

    fn begin(&mut self, now: Duration) -> Vec<Action> {
        if self.noise_profile == NoiseProfile::Unknown && !self.product_attempted {
            self.product_attempted = true;
            let actions = self.send(
                Step::Product,
                Frame::new(command::PRODUCT, 0x24, Vec::new())
                    .encode()
                    .expect("an empty payload fits"),
                now,
            );
            // Identification is optional; an unrecognized device must still serve battery.
            self.deadline = now + self.reply_limit.min(Duration::from_secs(2));
            return actions
                .into_iter()
                .map(|action| match action {
                    Action::WakeAt(_) => Action::WakeAt(self.deadline),
                    other => other,
                })
                .collect();
        }
        match self.request.expect("a request is running") {
            Request::Battery => self.send(Step::Battery, battery_query(), now),
            Request::ReadNoise => self.read_noise(NoiseRead::Report, now),
            Request::SetNoise(target) if self.noise_profile.set_byte(target).is_none() => {
                self.finish(Err(SessionError::UnknownNoiseProfile))
            }
            Request::SetNoise(target) => self.read_noise(NoiseRead::BeforeSet(target), now),
            Request::Equalizer(target) => {
                let presets = self.noise_profile.presets();
                if presets.is_empty() || target.is_some_and(|id| usize::from(id) >= presets.len()) {
                    return self.finish(Err(SessionError::UnsupportedPreset));
                }
                self.preset_command(Step::PresetRead, vec![], now)
            }
            Request::Gestures => self.send(Step::Gestures, gesture_query(), now),
        }
    }

    fn preset_command(&mut self, step: Step, payload: Vec<u8>, now: Duration) -> Vec<Action> {
        let (command, sequence, _) = step.expects().expect("preset commands require replies");
        let bytes = Frame::new(command, sequence, payload)
            .encode()
            .expect("at most one byte");
        self.send(step, bytes, now)
    }

    fn read_noise(&mut self, purpose: NoiseRead, now: Duration) -> Vec<Action> {
        let sequence = NOISE_QUERY_SEQUENCE;
        self.send(
            Step::Noise { sequence, purpose },
            noise_mode_query(sequence),
            now,
        )
    }

    fn send(&mut self, step: Step, frame: Vec<u8>, now: Duration) -> Vec<Action> {
        self.step = Some(step);
        self.deadline = now + self.reply_limit;
        vec![Action::Send(frame), Action::WakeAt(self.deadline)]
    }

    fn settle(&mut self, step: Step, until: Duration) -> Vec<Action> {
        self.step = Some(step);
        vec![Action::WakeAt(until)]
    }

    fn finish(&mut self, result: Result<Response, SessionError>) -> Vec<Action> {
        self.request = None;
        self.step = None;
        self.noise_push = None;
        vec![Action::Done(result)]
    }

    fn invalid(&mut self, what: &'static str, detail: String, frame: &Frame) -> Vec<Action> {
        let raw = frame.encode().unwrap_or_default();
        self.finish(Err(SessionError::Invalid { what, detail, raw }))
    }

    fn advance(&mut self, frame: Frame, now: Duration) -> Vec<Action> {
        let raw = || frame.encode().unwrap_or_default();
        match self.step.expect("only called while a reply is expected") {
            Step::Capabilities => {
                self.capabilities = Some(capability_bits(&frame.payload).unwrap_or_default());
                self.begin(now)
            }
            Step::Product => {
                if let [0, low, middle, high, ..] = frame.payload.as_slice() {
                    let id = u32::from_le_bytes([*low, *middle, *high, 0]);
                    self.noise_profile = NoiseProfile::for_product_id(id);
                }
                self.begin(now)
            }
            Step::Battery => match parse_battery(&frame.payload) {
                Ok(levels) => self.finish(Ok(Response::Battery { levels, raw: raw() })),
                Err(error) => self.invalid("battery reply", error.to_string(), &frame),
            },
            Step::PresetAck(target) => match parse_set_reply(&frame.payload) {
                Ok(()) => self.preset_command(Step::PresetVerify(target), vec![], now),
                Err(err) => self.invalid("equalizer acknowledgement", err.to_string(), &frame),
            },
            step @ (Step::PresetRead | Step::PresetVerify(_)) => {
                let presets = self.noise_profile.presets();
                let &[0, current] = frame.payload.as_slice() else {
                    return self.invalid(
                        "equalizer preset",
                        "expected success and a preset index".into(),
                        &frame,
                    );
                };
                if usize::from(current) >= presets.len() {
                    return self.finish(Err(SessionError::UnsupportedPreset));
                }
                if let Step::PresetVerify(target) = step {
                    if current != target {
                        return self.invalid(
                            "equalizer verification",
                            format!("expected {target}, received {current}"),
                            &frame,
                        );
                    }
                } else if let Some(Request::Equalizer(Some(target))) = self.request
                    && target != current
                {
                    return self.preset_command(Step::PresetAck(target), vec![target], now);
                }
                self.finish(Ok(Response::Equalizer { current, presets }))
            }
            Step::Gestures => match parse_gestures(&frame.payload) {
                Ok(bindings) => self.finish(Ok(Response::Gestures {
                    bindings,
                    raw: raw(),
                })),
                Err(error) => self.invalid("gesture reply", error.to_string(), &frame),
            },
            Step::SetAck { target, previous } => match parse_set_reply(&frame.payload) {
                // The buds pushed the new mode before acknowledging (*observed*: HeyMelody
                // traffic with Nord Buds 4, about 2 ms before the acknowledgement).
                Ok(())
                    if self
                        .noise_push
                        .and_then(|raw| self.noise_profile.from_reported(raw))
                        == Some(target) =>
                {
                    let current = self.noise_push.take().unwrap_or_default();
                    self.finish(Ok(Response::NoiseSet {
                        previous,
                        current,
                        changed: true,
                    }))
                }
                Ok(()) => self.settle(
                    Step::Settle {
                        target,
                        previous,
                        sequence: NOISE_VERIFY_SEQUENCE,
                        last_try: false,
                        until: now + VERIFY_DELAY,
                    },
                    now + VERIFY_DELAY,
                ),
                Err(error) => self.invalid("set noise mode", error.to_string(), &frame),
            },
            Step::Noise { purpose, .. } => {
                let reported = match parse_noise_mode(&frame.payload) {
                    Ok(reported) => reported,
                    Err(error) => {
                        return self.invalid("noise mode reply", error.to_string(), &frame);
                    }
                };
                match purpose {
                    NoiseRead::Report => self.finish(Ok(Response::Noise { reported })),
                    NoiseRead::BeforeSet(target)
                        if self.noise_profile.from_reported(reported) == Some(target) =>
                    {
                        self.finish(Ok(Response::NoiseSet {
                            previous: reported,
                            current: reported,
                            changed: false,
                        }))
                    }
                    NoiseRead::BeforeSet(target) => {
                        self.noise_push = None;
                        self.send(
                            Step::SetAck {
                                target,
                                previous: reported,
                            },
                            noise_mode_set_with_profile(
                                target,
                                NOISE_SET_SEQUENCE,
                                self.noise_profile,
                            )
                            .expect("unknown profiles are refused before starting a write"),
                            now,
                        )
                    }
                    NoiseRead::Verify {
                        target, previous, ..
                    } if self.noise_profile.from_reported(reported) == Some(target) => {
                        self.finish(Ok(Response::NoiseSet {
                            previous,
                            current: reported,
                            changed: true,
                        }))
                    }
                    NoiseRead::Verify {
                        target,
                        previous,
                        last_try: false,
                    } => self.settle(
                        Step::Settle {
                            target,
                            previous,
                            sequence: NOISE_VERIFY_AGAIN_SEQUENCE,
                            last_try: true,
                            until: now + VERIFY_RETRY_DELAY,
                        },
                        now + VERIFY_RETRY_DELAY,
                    ),
                    NoiseRead::Verify {
                        target,
                        last_try: true,
                        ..
                    } => self.finish(Err(SessionError::NotApplied {
                        requested: target,
                        reported,
                        profile: self.noise_profile,
                    })),
                }
            }
            Step::Settle { .. } => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    fn h(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    const CAPABILITIES_REPLY: &str = "aa 10 00 00 00 81 23 09 00 00 ff 77 d0 ab 45 14 02 8e";

    fn sends(actions: &[Action]) -> Vec<Vec<u8>> {
        actions
            .iter()
            .filter_map(|a| match a {
                Action::Send(bytes) => Some(bytes.clone()),
                _ => None,
            })
            .collect()
    }

    fn done(actions: &[Action]) -> Option<&Result<Response, SessionError>> {
        actions.iter().find_map(|a| match a {
            Action::Done(result) => Some(result),
            _ => None,
        })
    }

    #[test]
    fn preset_changes_require_read_ack_and_independent_verification() {
        let now = Duration::ZERO;
        for (profile, label) in [
            (NoiseProfile::NordBuds4, "Serenade"),
            (NoiseProfile::EncoAir4, "Bass Boost"),
        ] {
            let mut s = Session::with_noise_profile(LIMIT, profile);
            s.request(Request::Equalizer(Some(1)), now);
            assert_eq!(
                sends(&s.on_bytes(&h(CAPABILITIES_REPLY), now)),
                [h("aa 07 00 00 0f 01 a1 00 00")]
            );
            let read = h("aa 09 00 00 0f 81 a1 02 00 00 00");
            assert_eq!(
                sends(&s.on_bytes(&read, now)),
                [h("aa 08 00 00 06 04 a2 01 00 01")]
            );
            assert_eq!(
                sends(&s.on_bytes(&h("aa 08 00 00 06 84 a2 01 00 00"), now)),
                [h("aa 07 00 00 0f 01 a3 00 00")]
            );
            assert!(s.on_bytes(&read, now).is_empty());
            let result = s.on_bytes(&h("aa 09 00 00 0f 81 a3 02 00 00 01"), now);
            assert!(
                matches!(done(&result),Some(Ok(Response::Equalizer{current:1,presets})) if presets[1]==label)
            );
        }
    }

    #[test]
    fn rejected_or_unconfirmed_preset_is_not_retried() {
        let now = Duration::ZERO;
        for ack in [0, 1] {
            let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
            session.request(Request::Equalizer(Some(2)), now);
            session.on_bytes(&h(CAPABILITIES_REPLY), now);
            session.on_bytes(&h("aa 09 00 00 0f 81 a1 02 00 00 00"), now);
            let reply = Frame::new(0x8406, 0xa2, vec![ack]).encode().unwrap();
            let mut result = session.on_bytes(&reply, now);
            if ack == 0 {
                result = session.on_bytes(&h("aa 09 00 00 0f 81 a3 02 00 00 00"), now);
            }
            assert!(matches!(
                done(&result),
                Some(Err(SessionError::Invalid { .. }))
            ));
            assert!(sends(&result).is_empty());
            assert!(session.on_time(LIMIT).is_empty());
        }
    }

    #[test]
    fn invalid_or_unchanged_presets_never_write() {
        let now = Duration::ZERO;
        for (profile, target) in [
            (NoiseProfile::NordBuds4, Some(3)),
            (NoiseProfile::Unknown, None),
        ] {
            let mut s = Session::with_noise_profile(LIMIT, profile);
            s.product_attempted = true;
            s.request(Request::Equalizer(target), now);
            assert_eq!(
                done(&s.on_bytes(&h(CAPABILITIES_REPLY), now)),
                Some(&Err(SessionError::UnsupportedPreset))
            );
        }
        for (payload, ok) in [
            (vec![0, 0], true),
            (vec![0], false),
            (vec![0, 99], false),
            (vec![1, 0], false),
        ] {
            let mut s = Session::with_noise_profile(LIMIT, NoiseProfile::EncoAir4);
            s.request(Request::Equalizer(Some(0)), now);
            s.on_bytes(&h(CAPABILITIES_REPLY), now);
            let reply = Frame::new(0x810f, 0xa1, payload).encode().unwrap();
            let result = s.on_bytes(&reply, now);
            assert!(sends(&result).is_empty());
            assert_eq!(done(&result).unwrap().is_ok(), ok);
        }
    }

    #[test]
    fn unknown_models_identify_by_product_id_before_any_noise_write() {
        for (id, expected) in [
            (0x067014u32, NoiseProfile::NordBuds4),
            (0x069010, NoiseProfile::EncoAir4),
            (0xffffff, NoiseProfile::Unknown),
        ] {
            let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::Unknown);
            session.request(Request::SetNoise(NoiseMode::On), Duration::ZERO);
            let identify = session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
            assert_eq!(
                Frame::decode(&sends(&identify)[0]).unwrap().command,
                command::PRODUCT
            );
            let bytes = id.to_le_bytes();
            let reply = Frame::new(
                command::PRODUCT | 0x8000,
                0x24,
                vec![0, bytes[0], bytes[1], bytes[2]],
            )
            .encode()
            .unwrap();
            let next = session.on_bytes(&reply, Duration::ZERO);
            assert_eq!(session.noise_profile(), expected);
            if expected == NoiseProfile::Unknown {
                assert!(sends(&next).is_empty());
                assert_eq!(done(&next), Some(&Err(SessionError::UnknownNoiseProfile)));
            } else {
                assert_eq!(
                    Frame::decode(&sends(&next)[0]).unwrap().command,
                    command::TYPED_NOISE
                );
            }
        }
    }

    #[test]
    fn missing_or_invalid_product_ids_preserve_battery_and_block_noise_writes() {
        for response in [
            None,
            Some(vec![0xff]),
            Some(vec![0]),
            Some(vec![0, 0xff, 0xff, 0xff]),
        ] {
            for request in [Request::Battery, Request::SetNoise(NoiseMode::On)] {
                let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::Unknown);
                session.request(request, Duration::ZERO);
                session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
                let actions = match &response {
                    Some(payload) => session.on_bytes(
                        &Frame::new(command::PRODUCT | 0x8000, 0x24, payload.clone())
                            .encode()
                            .unwrap(),
                        Duration::ZERO,
                    ),
                    None => session.on_time(Duration::from_secs(2)),
                };
                if request == Request::Battery {
                    assert_eq!(
                        Frame::decode(&sends(&actions)[0]).unwrap().command,
                        command::BATTERY
                    );
                } else {
                    assert!(sends(&actions).is_empty());
                    assert_eq!(
                        done(&actions),
                        Some(&Err(SessionError::UnknownNoiseProfile))
                    );
                }
                assert_eq!(session.noise_profile(), NoiseProfile::Unknown);
            }
        }
        for name in [
            None,
            Some("Unknown earbuds"),
            Some("OnePlus Nord Buds 4 Pro"),
            Some("OPPO Enco Air4 Pro Plus"),
        ] {
            assert_eq!(NoiseProfile::for_name(name), NoiseProfile::Unknown);
        }
        assert!(
            crate::noise_mode_set_with_profile(NoiseMode::On, 0, NoiseProfile::Unknown).is_none()
        );
    }

    #[test]
    fn experimental_profiles_are_read_only_by_name_and_product_id() {
        for model in crate::EXPERIMENTAL_PROFILES {
            let profile = model.noise;
            assert!(profile.is_read_only());
            assert_eq!(NoiseProfile::for_name(Some(model.name)), profile);
            assert_eq!(NoiseProfile::for_product_id(model.product_id), profile);
            assert_eq!(profile.from_reported(4), Some(NoiseMode::Transparency));
            assert_eq!(profile.from_reported(0x10), None);
            for mode in NoiseMode::ALL {
                assert!(crate::noise_mode_set_with_profile(mode, 0, profile).is_none());
            }
            let mut session = Session::new(LIMIT);
            session.request(Request::SetNoise(NoiseMode::On), Duration::ZERO);
            session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
            let mut id = vec![0];
            id.extend_from_slice(&model.product_id.to_le_bytes()[..3]);
            let reply = Frame::new(command::PRODUCT | 0x8000, 0x24, id)
                .encode()
                .unwrap();
            let rejected = session.on_bytes(&reply, Duration::ZERO);
            assert!(sends(&rejected).is_empty());
            assert_eq!(
                done(&rejected),
                Some(&Err(SessionError::UnknownNoiseProfile))
            );
            assert_eq!(session.noise_profile(), profile);
            for target in [None, Some(0)] {
                let rejected = session.request(Request::Equalizer(target), Duration::ZERO);
                assert!(sends(&rejected).is_empty());
                assert_eq!(done(&rejected), Some(&Err(SessionError::UnsupportedPreset)));
            }
        }
    }

    #[test]
    fn model_profiles_encode_confirm_and_skip_each_mode_consistently() {
        for (profile, on, off) in [
            (NoiseProfile::NordBuds4, 0x02, 0x01),
            (NoiseProfile::EncoAir4, 0x01, 0x02),
        ] {
            for (target, reported) in [
                (NoiseMode::On, on),
                (NoiseMode::Off, off),
                (NoiseMode::Transparency, 0x04),
            ] {
                let mut session = Session::with_noise_profile(LIMIT, profile);
                session.request(Request::SetNoise(target), Duration::ZERO);
                session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
                let previous = if reported == on { off } else { on };
                let read = Frame::new(
                    command::TYPED_NOISE | 0x8000,
                    NOISE_QUERY_SEQUENCE,
                    vec![0, 1, 1, previous],
                )
                .encode()
                .unwrap();
                let actions = session.on_bytes(&read, Duration::ZERO);
                let writes = sends(&actions);
                assert_eq!(writes.len(), 1);
                assert_eq!(Frame::decode(&writes[0]).unwrap().payload, [1, 1, reported]);
                let push = Frame::new(command::NOTIFY, 0, vec![3, 1, 1, reported])
                    .encode()
                    .unwrap();
                session.on_bytes(&push, Duration::ZERO);
                let ack = Frame::new(command::SET_NOISE | 0x8000, NOISE_SET_SEQUENCE, vec![0])
                    .encode()
                    .unwrap();
                let finished = session.on_bytes(&ack, Duration::ZERO);
                assert_eq!(
                    done(&finished),
                    Some(&Ok(Response::NoiseSet {
                        previous,
                        current: reported,
                        changed: true
                    }))
                );

                // A subsequent request for the reported mode must send no set frame.
                session.request(Request::SetNoise(target), Duration::ZERO);
                let current = Frame::new(
                    command::TYPED_NOISE | 0x8000,
                    NOISE_QUERY_SEQUENCE,
                    vec![0, 1, 1, reported],
                )
                .encode()
                .unwrap();
                let finished = session.on_bytes(&current, Duration::ZERO);
                assert!(sends(&finished).is_empty());
                assert_eq!(
                    done(&finished),
                    Some(&Ok(Response::NoiseSet {
                        previous: reported,
                        current: reported,
                        changed: false
                    }))
                );
            }
        }
        assert_eq!(NoiseProfile::EncoAir4.from_reported(0x10), None);
        assert_eq!(
            NoiseProfile::NordBuds4.from_reported(0x10),
            Some(NoiseMode::On)
        );
    }

    #[test]
    fn opens_with_the_capability_query_once() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        let start = session.request(Request::Battery, Duration::ZERO);
        assert_eq!(sends(&start), [CAPABILITIES_QUERY.to_vec()]);
        assert!(start.contains(&Action::WakeAt(LIMIT)));

        let next = session.on_bytes(&h(CAPABILITIES_REPLY), Duration::from_millis(50));
        assert_eq!(sends(&next), [h("aa 07 00 00 06 01 25 00 00")]);
        assert!(session.capabilities().unwrap().contains(&1));

        let reply = h("aa 0f 00 00 06 81 25 08 00 00 03 01 64 02 64 03 00");
        // Split across two notifications.
        assert!(
            session
                .on_bytes(&reply[..6], Duration::from_millis(90))
                .is_empty()
        );
        let finished = session.on_bytes(&reply[6..], Duration::from_millis(100));
        let Some(Ok(Response::Battery { levels, raw })) = done(&finished) else {
            panic!("expected battery, got {finished:?}");
        };
        assert_eq!(levels.len(), 3);
        assert_eq!(*raw, reply);

        // A second request on the same session skips the capability query.
        let again = session.request(Request::Gestures, Duration::from_millis(200));
        assert_eq!(sends(&again), [h("aa 07 00 00 08 01 a0 00 00")]);
    }

    #[test]
    fn set_noise_reproduces_the_verified_exchange() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        let at = |ms: u64| Duration::from_millis(ms);
        let mut sent = sends(&session.request(Request::SetNoise(NoiseMode::On), at(0)));
        sent.extend(sends(&session.on_bytes(&h(CAPABILITIES_REPLY), at(40))));
        sent.extend(sends(
            &session.on_bytes(&h("aa 0b 00 00 0c 81 40 04 00 00 01 01 01"), at(80)),
        ));
        let acked = session.on_bytes(&h("aa 08 00 00 04 84 41 01 00 00"), at(120));
        assert_eq!(acked, [Action::WakeAt(at(1120))]);
        // Too early: nothing happens.
        assert!(session.on_time(at(1000)).is_empty());
        sent.extend(sends(&session.on_time(at(1120))));
        let finished = session.on_bytes(&h("aa 0b 00 00 0c 81 42 04 00 00 01 01 10"), at(1160));
        assert_eq!(
            done(&finished),
            Some(&Ok(Response::NoiseSet {
                previous: 0x01,
                current: 0x10,
                changed: true
            }))
        );
        assert_eq!(
            sent,
            [
                CAPABILITIES_QUERY.to_vec(),
                h("aa 09 00 00 0c 01 40 02 00 01 01"),
                h("aa 0a 00 00 04 04 41 03 00 01 01 02"),
                h("aa 09 00 00 0c 01 42 02 00 01 01"),
            ]
        );
    }

    #[test]
    fn set_noise_reads_back_once_more_then_gives_up_without_resending() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        let at = |ms: u64| Duration::from_millis(ms);
        session.request(Request::SetNoise(NoiseMode::Transparency), at(0));
        session.on_bytes(&h(CAPABILITIES_REPLY), at(10));
        session.on_bytes(&h("aa 0b 00 00 0c 81 40 04 00 00 01 01 01"), at(20));
        session.on_bytes(&h("aa 08 00 00 04 84 41 01 00 00"), at(30));
        session.on_time(at(1030));
        let retry = session.on_bytes(&h("aa 0b 00 00 0c 81 42 04 00 00 01 01 01"), at(1040));
        assert_eq!(retry, [Action::WakeAt(at(3040))]);
        let verify = session.on_time(at(3040));
        assert_eq!(sends(&verify), [h("aa 09 00 00 0c 01 44 02 00 01 01")]);
        let finished = session.on_bytes(&h("aa 0b 00 00 0c 81 44 04 00 00 01 01 01"), at(3050));
        let Some(Err(error)) = done(&finished) else {
            panic!("expected failure");
        };
        assert_eq!(
            error.to_string(),
            "buds acknowledged transparency but still report off"
        );
    }

    #[test]
    fn no_set_when_the_mode_is_already_active() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        session.request(Request::SetNoise(NoiseMode::Off), Duration::ZERO);
        session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
        let finished =
            session.on_bytes(&h("aa 0b 00 00 0c 81 40 04 00 00 01 01 01"), Duration::ZERO);
        assert_eq!(sends(&finished), Vec::<Vec<u8>>::new());
        assert_eq!(
            done(&finished),
            Some(&Ok(Response::NoiseSet {
                previous: 0x01,
                current: 0x01,
                changed: false
            }))
        );
    }

    #[test]
    fn times_out_ignores_strangers_and_rejects_concurrent_requests() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        session.request(Request::Battery, Duration::ZERO);
        assert_eq!(
            done(&session.request(Request::Gestures, Duration::ZERO)),
            Some(&Err(SessionError::Busy))
        );
        // A reply to something else does not complete the capability step.
        assert!(
            session
                .on_bytes(
                    &h("aa 0f 00 00 06 81 25 08 00 00 03 01 64 02 64 03 00"),
                    Duration::ZERO
                )
                .is_empty()
        );
        assert!(session.on_time(Duration::from_secs(9)).is_empty());
        let timed_out = session.on_time(LIMIT);
        assert_eq!(
            done(&timed_out),
            Some(&Err(SessionError::Timeout {
                what: "capabilities"
            }))
        );
        // The session accepts a new request afterwards.
        assert!(!session.request(Request::Battery, LIMIT).is_empty());
    }

    const PUSH_NOISE_CANCELLING: &str = "aa 0b 00 00 04 02 00 04 00 03 01 01 10";
    const SET_ACK: &str = "aa 08 00 00 04 84 41 01 00 00";

    /// A session that read mode "off" and just sent the change to noise cancelling.
    fn changing_to_noise_cancelling() -> Session {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        session.request(Request::SetNoise(NoiseMode::On), Duration::ZERO);
        session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
        let sent = session.on_bytes(
            &h("aa 0b 00 00 0c 81 40 04 00 00 01 01 01"),
            Duration::from_millis(50),
        );
        assert_eq!(sends(&sent), [h("aa 0a 00 00 04 04 41 03 00 01 01 02")]);
        session
    }

    #[test]
    fn a_push_before_the_acknowledgement_confirms_the_change_at_once() {
        // HeyMelody traffic with Nord Buds 4: the push arrives about 2 ms before the
        // acknowledgement, 0.6 to 0.9 s after the change.
        let mut session = changing_to_noise_cancelling();
        let mut bytes = h(PUSH_NOISE_CANCELLING);
        bytes.extend(h(SET_ACK));
        let actions = session.on_bytes(&bytes, Duration::from_millis(750));
        assert!(sends(&actions).is_empty(), "no read-back: {actions:?}");
        assert_eq!(
            done(&actions),
            Some(&Ok(Response::NoiseSet {
                previous: 0x01,
                current: 0x10,
                changed: true
            }))
        );
    }

    #[test]
    fn a_push_while_waiting_for_the_read_back_confirms_at_once() {
        let mut session = changing_to_noise_cancelling();
        let acked = session.on_bytes(&h(SET_ACK), Duration::from_millis(100));
        assert_eq!(acked, [Action::WakeAt(Duration::from_millis(1100))]);
        let actions = session.on_bytes(&h(PUSH_NOISE_CANCELLING), Duration::from_millis(300));
        assert!(matches!(
            done(&actions),
            Some(Ok(Response::NoiseSet {
                current: 0x10,
                changed: true,
                ..
            }))
        ));
        // Nothing left to wake for.
        assert!(session.on_time(Duration::from_millis(1100)).is_empty());
    }

    #[test]
    fn a_push_of_another_mode_leaves_the_read_back() {
        let mut session = changing_to_noise_cancelling();
        let mut bytes = h("aa 0b 00 00 04 02 00 04 00 03 01 01 01");
        bytes.extend(h(SET_ACK));
        let actions = session.on_bytes(&bytes, Duration::from_millis(100));
        assert!(done(&actions).is_none());
        assert!(actions.contains(&Action::WakeAt(Duration::from_millis(1100))));
        let verify = session.on_time(Duration::from_millis(1100));
        assert_eq!(sends(&verify), [h("aa 09 00 00 0c 01 42 02 00 01 01")]);
    }

    #[test]
    fn device_pushes_become_reports_without_affecting_the_request() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        // Outside any request.
        let pushed = session.on_bytes(&h("aa 0b 00 00 04 02 00 04 00 03 01 01 10"), Duration::ZERO);
        assert_eq!(pushed, [Action::Report(Report::Noise { reported: 0x10 })]);

        // During the battery request: the push is reported, the reply still completes it.
        session.request(Request::Battery, Duration::ZERO);
        session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
        let battery_push = h("aa 0f 00 00 04 02 00 08 00 01 03 01 64 02 64 03 00");
        let mut bytes = battery_push.clone();
        bytes.extend(h("aa 0f 00 00 06 81 25 08 00 00 03 01 64 02 64 03 00"));
        let actions = session.on_bytes(&bytes, Duration::from_millis(10));
        let Some(Action::Report(Report::Battery { levels, raw })) = actions.first() else {
            panic!("expected a battery report first, got {actions:?}");
        };
        assert_eq!(levels.len(), 3);
        assert_eq!(*raw, battery_push);
        assert!(matches!(done(&actions), Some(Ok(Response::Battery { .. }))));
        // Unknown subtypes are not reported.
        assert!(
            session
                .on_bytes(&h("aa 0a 00 00 04 02 00 03 00 06 01 c3"), Duration::ZERO)
                .is_empty()
        );
    }

    #[test]
    fn invalid_replies_keep_their_raw_bytes() {
        let mut session = Session::with_noise_profile(LIMIT, NoiseProfile::NordBuds4);
        session.request(Request::Gestures, Duration::ZERO);
        session.on_bytes(&h(CAPABILITIES_REPLY), Duration::ZERO);
        let finished = session.on_bytes(
            &h("aa 0c 00 00 08 81 a0 05 00 00 02 01 01 01"),
            Duration::ZERO,
        );
        let Some(Err(error)) = done(&finished) else {
            panic!("expected failure");
        };
        let text = error.to_string();
        assert!(text.starts_with("gesture reply: gesture reply announces 2 entries"));
        assert!(text.ends_with("raw reply: aa 0c 00 00 08 81 a0 05 00 00 02 01 01 01"));
    }
}
