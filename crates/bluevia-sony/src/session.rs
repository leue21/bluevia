//! A Sony session as a sans-IO state machine: bytes and time in, actions out.
//!
//! The caller owns the RFCOMM channel and the clock, passes a request, every received chunk
//! and every wake-up it was asked for, and executes the returned actions. Time is the
//! duration since the caller's chosen start. One request runs at a time.
//!
//! The session keeps one message in flight: it sends it with the current sequence number,
//! sends it again every [`RESEND_INTERVAL`] until acknowledged, at most [`MAX_RESENDS`]
//! times, and takes the acknowledgement's sequence number for the next message. Every
//! received message is acknowledged at once, also outside a request; one received with the
//! same number as the one before is a resend and is not handled twice.
//!
//! The first request connects: protocol request (`00 00`), model name (`04 01`), firmware
//! version (`04 02`) and support functions (`06 00`). Battery and noise control use the
//! types the support functions announce.

use crate::frame::{DataType, Frame, Reassembler, flip};
use crate::hex;
use crate::message::TableSet;
use crate::message::{
    BatteryLevel, FIRMWARE_REQUEST, FUNCTIONS_REQUEST, Function, INFO_FIRMWARE, INFO_MODEL,
    MODEL_REQUEST, NoiseMode, NoiseState, PROTOCOL_REQUEST, ProtocolInfo, battery_commands,
    battery_request, battery_types, command, is_battery_report, is_noise_report, noise_request,
    noise_type, parse_battery, parse_functions, parse_noise, parse_protocol, parse_text,
};
use std::fmt;
use std::time::Duration;

/// Wait for an acknowledgement before sending a message again.
pub const RESEND_INTERVAL: Duration = Duration::from_millis(750);
/// Resends of one message before giving up.
pub const MAX_RESENDS: u8 = 10;
/// Pause after a noise change's acknowledgement before reading the mode back, unless the
/// device reports the new mode first.
pub const VERIFY_DELAY: Duration = Duration::from_secs(1);
/// Wait for the model name and firmware version, which are optional: without a reply the
/// session goes on without them, as Open Sound Connect (MIT) does.
pub const OPTIONAL_REPLY_LIMIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Connect and report what the device said about itself.
    Info,
    Battery,
    ReadNoise,
    /// Set the mode and confirm it; nothing is sent when it is already active.
    SetNoise(NoiseMode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub protocol: ProtocolInfo,
    /// `None` when the device did not answer in time.
    pub model: Option<String>,
    pub firmware: Option<String>,
    pub functions: Vec<Function>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Info(DeviceInfo),
    Battery {
        levels: Vec<BatteryLevel>,
        /// Each battery reply's payload.
        raw: Vec<Vec<u8>>,
    },
    Noise(NoiseState),
    NoiseSet {
        previous: NoiseState,
        current: NoiseState,
        /// Whether a change was sent.
        changed: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// The message for `what` was never acknowledged.
    NotAcknowledged {
        what: &'static str,
    },
    /// Acknowledged, but no reply within the reply limit.
    Timeout {
        what: &'static str,
    },
    Invalid {
        what: &'static str,
        detail: String,
        raw: Vec<u8>,
    },
    /// The device lists no function for `what`, or its layout cannot express the request.
    Unsupported {
        what: String,
    },
    /// The change was acknowledged, but the device reports another mode.
    NotApplied {
        requested: NoiseMode,
        reported: String,
    },
    Busy,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAcknowledged { what } => write!(
                f,
                "the {what} message was not acknowledged after {MAX_RESENDS} resends"
            ),
            Self::Timeout { what } => write!(f, "no {what} reply"),
            Self::Invalid { what, detail, raw } => {
                write!(f, "{what}: {detail}; raw payload: {}", hex(raw))
            }
            Self::Unsupported { what } => write!(f, "the device does not offer {what}"),
            Self::NotApplied {
                requested,
                reported,
            } => write!(
                f,
                "the device acknowledged {} but reports {reported}",
                requested.name()
            ),
            Self::Busy => write!(f, "another request is still running"),
        }
    }
}

impl std::error::Error for SessionError {}

/// A change the device reported on its own (a `..NTFY..` message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Battery {
        levels: Vec<BatteryLevel>,
        /// The notification payload.
        raw: Vec<u8>,
    },
    Noise(NoiseState),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Send these bytes once.
    Send(Vec<u8>),
    /// Call `on_time` at (or after) this time. A later wake-up replaces an earlier one.
    WakeAt(Duration),
    /// The device reported a change on its own; it may arrive at any time once the
    /// protocol reply said the table set, also between requests.
    Report(Report),
    Done(Result<Response, SessionError>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum NoiseRead {
    Report,
    BeforeSet(NoiseMode),
    Verify {
        target: NoiseMode,
        previous: NoiseState,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Protocol,
    Model,
    Firmware,
    Functions,
    Battery {
        kinds: Vec<u8>,
        index: usize,
        levels: Vec<BatteryLevel>,
        raw: Vec<Vec<u8>>,
    },
    Noise {
        kind: u8,
        purpose: NoiseRead,
    },
    /// The change is sent; only its acknowledgement is awaited.
    SetAck {
        target: NoiseMode,
        previous: NoiseState,
    },
    /// Waiting before the read-back; a notification with the target mode ends it early.
    Settle {
        target: NoiseMode,
        previous: NoiseState,
    },
}

impl Step {
    fn what(&self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Model => "model name",
            Self::Firmware => "firmware version",
            Self::Functions => "support function",
            Self::Battery { .. } => "battery",
            Self::Noise { .. } => "noise control",
            Self::SetAck { .. } | Self::Settle { .. } => "noise change",
        }
    }
}

#[derive(Debug)]
struct InFlight {
    frame: Vec<u8>,
    sequence: u8,
    resends: u8,
    resend_at: Duration,
}

#[derive(Debug, Default)]
struct Connecting {
    protocol: Option<ProtocolInfo>,
    model: Option<String>,
    firmware: Option<String>,
}

#[derive(Debug)]
pub struct Session {
    reply_limit: Duration,
    reassembler: Reassembler,
    /// Sequence number for the next message.
    sequence: u8,
    last_received: Option<u8>,
    in_flight: Option<InFlight>,
    connecting: Connecting,
    info: Option<DeviceInfo>,
    request: Option<Request>,
    step: Option<Step>,
    /// The reply deadline, or the end of a settle pause.
    deadline: Option<Duration>,
}

impl Session {
    /// `reply_limit` bounds the wait for each reply once its message is acknowledged.
    pub fn new(reply_limit: Duration) -> Self {
        Self {
            reply_limit,
            reassembler: Reassembler::default(),
            sequence: 0,
            last_received: None,
            in_flight: None,
            connecting: Connecting::default(),
            info: None,
            request: None,
            step: None,
            deadline: None,
        }
    }

    /// What the device said about itself, once connected.
    pub fn info(&self) -> Option<&DeviceInfo> {
        self.info.as_ref()
    }

    pub fn request(&mut self, request: Request, now: Duration) -> Vec<Action> {
        if self.request.is_some() {
            return vec![Action::Done(Err(SessionError::Busy))];
        }
        self.request = Some(request);
        if self.info.is_none() {
            self.connecting = Connecting::default();
            return self.send(Step::Protocol, PROTOCOL_REQUEST.to_vec(), now);
        }
        self.begin(now)
    }

    pub fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Action> {
        let mut actions = Vec::new();
        // Frames that fail to decode are not acknowledged, so the device sends them again.
        for frame in self.reassembler.feed(bytes).into_iter().flatten() {
            match frame.data_type {
                DataType::Ack => self.on_ack(frame.sequence, now),
                DataType::Table1 | DataType::Table2 | DataType::Other(_) => {
                    actions.push(Action::Send(Frame::ack_for(frame.sequence).encode()));
                    if self.last_received == Some(frame.sequence) {
                        continue;
                    }
                    self.last_received = Some(frame.sequence);
                    if frame.data_type == DataType::Table1
                        && let Some(report) = self.report(&frame.payload)
                    {
                        actions.push(Action::Report(report));
                    }
                    if frame.data_type == DataType::Table1 && self.expects(&frame.payload) {
                        if let Some(sent) = self.in_flight.take() {
                            // The reply implies the acknowledgement that may still follow.
                            self.sequence = flip(sent.sequence);
                        }
                        let finished = self.advance(&frame.payload, now);
                        let done = finished.iter().any(|a| matches!(a, Action::Done(_)));
                        actions.extend(finished);
                        if done {
                            return actions;
                        }
                    }
                }
            }
        }
        actions.extend(self.wake());
        actions
    }

    pub fn on_time(&mut self, now: Duration) -> Vec<Action> {
        if let Some(sent) = self.in_flight.as_mut() {
            if now < sent.resend_at {
                return self.wake();
            }
            if sent.resends >= MAX_RESENDS {
                let what = self.step.as_ref().map_or("message", Step::what);
                return self.finish(Err(SessionError::NotAcknowledged { what }));
            }
            sent.resends += 1;
            sent.resend_at = now + RESEND_INTERVAL;
            let mut actions = vec![Action::Send(sent.frame.clone())];
            actions.extend(self.wake());
            return actions;
        }
        match (self.deadline, self.step.take()) {
            (Some(deadline), Some(Step::Settle { target, previous })) if now >= deadline => {
                let kind = previous.kind;
                self.send(
                    Step::Noise {
                        kind,
                        purpose: NoiseRead::Verify { target, previous },
                    },
                    noise_request(kind),
                    now,
                )
            }
            (Some(deadline), Some(Step::Model)) if now >= deadline => {
                self.send(Step::Firmware, FIRMWARE_REQUEST.to_vec(), now)
            }
            (Some(deadline), Some(Step::Firmware)) if now >= deadline => {
                self.send(Step::Functions, FUNCTIONS_REQUEST.to_vec(), now)
            }
            (Some(deadline), Some(step)) if now >= deadline => {
                self.finish(Err(SessionError::Timeout { what: step.what() }))
            }
            (_, step) => {
                self.step = step;
                self.wake()
            }
        }
    }

    fn on_ack(&mut self, sequence: u8, now: Duration) {
        // An acknowledgement carries the other number; anything else is a late one for a
        // message whose reply already arrived.
        if self.in_flight.as_ref().map(|sent| flip(sent.sequence)) != Some(sequence) {
            return;
        }
        self.in_flight = None;
        self.sequence = sequence;
        let limit = match self.step {
            Some(Step::Model | Step::Firmware) => self.reply_limit.min(OPTIONAL_REPLY_LIMIT),
            _ => self.reply_limit,
        };
        self.deadline = Some(now + limit);
        if let Some(Step::SetAck { .. }) = self.step
            && let Some(Step::SetAck { target, previous }) = self.step.take()
        {
            self.step = Some(Step::Settle { target, previous });
            self.deadline = Some(now + VERIFY_DELAY);
        }
    }

    /// The report in a notification, once the table set is known. Unreadable
    /// notifications are left out.
    fn report(&self, payload: &[u8]) -> Option<Report> {
        let set = self.table_set()?;
        let (_, _, battery_notify) = battery_commands(set);
        match *payload.first()? {
            c if c == battery_notify => {
                parse_battery(set, payload)
                    .ok()
                    .map(|levels| Report::Battery {
                        levels,
                        raw: payload.to_vec(),
                    })
            }
            command::NOISE_NTFY => parse_noise(set, payload).ok().map(Report::Noise),
            _ => None,
        }
    }

    fn table_set(&self) -> Option<TableSet> {
        self.info.as_ref().map(|i| i.protocol.set).or(self
            .connecting
            .protocol
            .as_ref()
            .map(|p| p.set))
    }

    fn expects(&self, payload: &[u8]) -> bool {
        let set = self.table_set();
        match &self.step {
            Some(Step::Protocol) => payload.first() == Some(&command::PROTOCOL_RET),
            Some(Step::Model) => payload.starts_with(&[command::INFO_RET, INFO_MODEL]),
            Some(Step::Firmware) => payload.starts_with(&[command::INFO_RET, INFO_FIRMWARE]),
            Some(Step::Functions) => payload.starts_with(&[command::FUNCTIONS_RET, 0x00]),
            Some(Step::Battery { kinds, index, .. }) => {
                set.is_some_and(|set| is_battery_report(set, kinds[*index], payload))
            }
            Some(Step::Noise { kind, .. }) => is_noise_report(*kind, payload),
            Some(Step::Settle { previous, .. }) => {
                payload.starts_with(&[command::NOISE_NTFY, previous.kind])
            }
            Some(Step::SetAck { .. }) | None => false,
        }
    }

    fn begin(&mut self, now: Duration) -> Vec<Action> {
        let info = self.info.as_ref().expect("connected");
        let set = info.protocol.set;
        match self.request.expect("a request is running") {
            Request::Info => {
                let info = info.clone();
                self.finish(Ok(Response::Info(info)))
            }
            Request::Battery => {
                let kinds = battery_types(set, &info.functions);
                let Some(&first) = kinds.first() else {
                    return self.unsupported("a battery level".to_owned());
                };
                let step = Step::Battery {
                    kinds,
                    index: 0,
                    levels: Vec::new(),
                    raw: Vec::new(),
                };
                self.send(step, battery_request(set, first), now)
            }
            Request::ReadNoise | Request::SetNoise(_) => {
                let Some(kind) = noise_type(set, &info.functions) else {
                    return self.unsupported("noise control that bluevia can read".to_owned());
                };
                let purpose = match self.request {
                    Some(Request::SetNoise(target)) => NoiseRead::BeforeSet(target),
                    _ => NoiseRead::Report,
                };
                self.send(Step::Noise { kind, purpose }, noise_request(kind), now)
            }
        }
    }

    fn send(&mut self, step: Step, payload: Vec<u8>, now: Duration) -> Vec<Action> {
        let frame = Frame::new(DataType::Table1, self.sequence, payload).encode();
        self.in_flight = Some(InFlight {
            frame: frame.clone(),
            sequence: self.sequence,
            resends: 0,
            resend_at: now + RESEND_INTERVAL,
        });
        self.step = Some(step);
        self.deadline = None;
        let mut actions = vec![Action::Send(frame)];
        actions.extend(self.wake());
        actions
    }

    fn wake(&self) -> Vec<Action> {
        let at = match &self.in_flight {
            Some(sent) => Some(sent.resend_at),
            None => self.deadline.filter(|_| self.step.is_some()),
        };
        at.map(Action::WakeAt).into_iter().collect()
    }

    fn finish(&mut self, result: Result<Response, SessionError>) -> Vec<Action> {
        self.request = None;
        self.step = None;
        self.deadline = None;
        self.in_flight = None;
        vec![Action::Done(result)]
    }

    fn unsupported(&mut self, what: String) -> Vec<Action> {
        self.finish(Err(SessionError::Unsupported { what }))
    }

    fn invalid(&mut self, error: crate::message::ParseError, payload: &[u8]) -> Vec<Action> {
        self.finish(Err(SessionError::Invalid {
            what: error.what,
            detail: error.detail,
            raw: payload.to_vec(),
        }))
    }

    fn advance(&mut self, payload: &[u8], now: Duration) -> Vec<Action> {
        let step = self
            .step
            .take()
            .expect("only called while a reply is expected");
        match step {
            Step::Protocol => match parse_protocol(payload) {
                Ok(protocol) => {
                    self.connecting.protocol = Some(protocol);
                    self.send(Step::Model, MODEL_REQUEST.to_vec(), now)
                }
                Err(error) => self.invalid(error, payload),
            },
            Step::Model => match parse_text(payload, INFO_MODEL) {
                Ok(model) => {
                    self.connecting.model = Some(model);
                    self.send(Step::Firmware, FIRMWARE_REQUEST.to_vec(), now)
                }
                Err(error) => self.invalid(error, payload),
            },
            Step::Firmware => match parse_text(payload, INFO_FIRMWARE) {
                Ok(firmware) => {
                    self.connecting.firmware = Some(firmware);
                    self.send(Step::Functions, FUNCTIONS_REQUEST.to_vec(), now)
                }
                Err(error) => self.invalid(error, payload),
            },
            Step::Functions => {
                let connecting = std::mem::take(&mut self.connecting);
                let protocol = connecting.protocol.expect("protocol read first");
                match parse_functions(payload, protocol.set) {
                    Ok(functions) => {
                        self.info = Some(DeviceInfo {
                            protocol,
                            model: connecting.model,
                            firmware: connecting.firmware,
                            functions,
                        });
                        self.begin(now)
                    }
                    Err(error) => self.invalid(error, payload),
                }
            }
            Step::Battery {
                kinds,
                index,
                mut levels,
                mut raw,
            } => {
                let set = self.info.as_ref().expect("connected").protocol.set;
                match parse_battery(set, payload) {
                    Ok(found) => {
                        levels.extend(found);
                        raw.push(payload.to_vec());
                        match kinds.get(index + 1) {
                            Some(&next) => {
                                let step = Step::Battery {
                                    kinds,
                                    index: index + 1,
                                    levels,
                                    raw,
                                };
                                self.send(step, battery_request(set, next), now)
                            }
                            None => self.finish(Ok(Response::Battery { levels, raw })),
                        }
                    }
                    Err(error) => self.invalid(error, payload),
                }
            }
            Step::Noise { purpose, .. } => {
                let set = self.info.as_ref().expect("connected").protocol.set;
                let state = match parse_noise(set, payload) {
                    Ok(state) => state,
                    Err(error) => return self.invalid(error, payload),
                };
                match purpose {
                    NoiseRead::Report => self.finish(Ok(Response::Noise(state))),
                    NoiseRead::BeforeSet(target) if state.mode() == Some(target) => {
                        self.finish(Ok(Response::NoiseSet {
                            previous: state.clone(),
                            current: state,
                            changed: false,
                        }))
                    }
                    NoiseRead::BeforeSet(target) => match state.set_request(target) {
                        Some(change) => self.send(
                            Step::SetAck {
                                target,
                                previous: state,
                            },
                            change,
                            now,
                        ),
                        None => self.unsupported(format!(
                            "{} in its noise control type {:#04x}",
                            target.name(),
                            state.kind
                        )),
                    },
                    NoiseRead::Verify { target, previous } if state.mode() == Some(target) => self
                        .finish(Ok(Response::NoiseSet {
                            previous,
                            current: state,
                            changed: true,
                        })),
                    NoiseRead::Verify { target, .. } => {
                        self.finish(Err(SessionError::NotApplied {
                            requested: target,
                            reported: state.describe(),
                        }))
                    }
                }
            }
            Step::Settle { target, previous } => {
                let set = self.info.as_ref().expect("connected").protocol.set;
                match parse_noise(set, payload) {
                    Ok(state) if state.mode() == Some(target) => {
                        self.finish(Ok(Response::NoiseSet {
                            previous,
                            current: state,
                            changed: true,
                        }))
                    }
                    // An intermediate or unreadable report: the read-back decides.
                    _ => {
                        self.step = Some(Step::Settle { target, previous });
                        Vec::new()
                    }
                }
            }
            Step::SetAck { .. } => unreachable!("SetAck expects no message"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Component, TableSet};
    use crate::tests::h;

    const LIMIT: Duration = Duration::from_secs(5);

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn msg(sequence: u8, payload: &str) -> Vec<u8> {
        Frame::new(DataType::Table1, sequence, h(payload)).encode()
    }

    fn ack(sequence: u8) -> Vec<u8> {
        Frame::new(DataType::Ack, sequence, Vec::new()).encode()
    }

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

    /// Model and firmware as length-prefixed text.
    fn text(kind: u8, value: &str) -> String {
        let mut out = format!("05 {kind:02x} {:02x}", value.len());
        for b in value.bytes() {
            out.push_str(&format!(" {b:02x}"));
        }
        out
    }

    /// Runs the connect sequence against a set 2 device listing `functions` (pairs of id
    /// and version). Returns the session, the sends so far and the device's next sequence.
    fn connect(request: Request, functions: &str) -> (Session, Vec<Vec<u8>>, Vec<Action>) {
        let mut session = Session::new(LIMIT);
        let mut sent = sends(&session.request(request, at(0)));
        let device = [
            "01 00 03 00 00 00 00 00".to_owned(),
            text(1, "WH-1000XM5"),
            text(2, "2.1.0"),
            format!("07 00 {functions}"),
        ];
        let mut last = Vec::new();
        for (i, reply) in device.iter().enumerate() {
            let ours = u8::try_from(i % 2).unwrap();
            assert!(sends(&session.on_bytes(&ack(flip(ours)), at(10))).is_empty());
            let theirs = u8::try_from(i % 2).unwrap();
            last = session.on_bytes(&msg(theirs, reply), at(20));
            sent.extend(sends(&last));
        }
        (session, sent, last)
    }

    #[test]
    fn connects_with_alternating_sequences_and_acknowledges_every_message() {
        let (session, sent, last) = connect(Request::Info, "02 20 10 68 21");
        assert_eq!(
            sent,
            [
                msg(0, "00 00"),
                ack(1),
                msg(1, "04 01"),
                ack(0),
                msg(0, "04 02"),
                ack(1),
                msg(1, "06 00"),
                ack(0),
            ]
        );
        let Some(Ok(Response::Info(info))) = done(&last) else {
            panic!("expected info, got {last:?}");
        };
        assert_eq!(info.protocol.set, TableSet::Two);
        assert_eq!(info.model.as_deref(), Some("WH-1000XM5"));
        assert_eq!(info.firmware.as_deref(), Some("2.1.0"));
        assert_eq!(info.functions.len(), 2);
        assert_eq!(session.info(), Some(info));
    }

    #[test]
    fn resends_until_acknowledged_then_gives_up() {
        let mut session = Session::new(LIMIT);
        let first = session.request(Request::Info, at(0));
        assert_eq!(
            first,
            [Action::Send(msg(0, "00 00")), Action::WakeAt(at(750))]
        );
        assert_eq!(session.on_time(at(500)), [Action::WakeAt(at(750))]);
        let mut now = 750;
        for _ in 0..MAX_RESENDS {
            let again = session.on_time(at(now));
            assert_eq!(sends(&again), [msg(0, "00 00")]);
            now += 750;
        }
        let gave_up = session.on_time(at(now));
        assert_eq!(
            done(&gave_up),
            Some(&Err(SessionError::NotAcknowledged { what: "protocol" }))
        );
    }

    #[test]
    fn a_resent_message_is_acknowledged_but_handled_once() {
        let mut session = Session::new(LIMIT);
        session.request(Request::Info, at(0));
        session.on_bytes(&ack(1), at(5));
        let first = session.on_bytes(&msg(0, "01 00 03 00 00 00 00 00"), at(10));
        assert_eq!(sends(&first), [ack(1), msg(1, "04 01")]);
        let again = session.on_bytes(&msg(0, "01 00 03 00 00 00 00 00"), at(20));
        assert_eq!(sends(&again), [ack(1)]);
    }

    #[test]
    fn a_reply_before_its_acknowledgement_counts_as_one() {
        let mut session = Session::new(LIMIT);
        session.request(Request::Info, at(0));
        let next = session.on_bytes(&msg(0, "01 00 03 00 00 00 00 00"), at(10));
        assert_eq!(sends(&next), [ack(1), msg(1, "04 01")]);
        // The protocol request's late acknowledgement does not match the model request in
        // flight and is ignored; the model reply completes it.
        assert!(
            session
                .on_bytes(&ack(1), at(15))
                .iter()
                .all(|a| !matches!(a, Action::Send(_)))
        );
        let model = session.on_bytes(&msg(1, &text(1, "X")), at(20));
        assert_eq!(sends(&model), [ack(0), msg(0, "04 02")]);
    }

    #[test]
    fn notifications_outside_a_request_are_acknowledged() {
        let mut session = Session::new(LIMIT);
        let actions = session.on_bytes(&msg(1, "25 01 50 00 50 00"), at(0));
        assert_eq!(actions, [Action::Send(ack(0))]);
        // Messages of other types are acknowledged too, and otherwise ignored.
        let other = Frame::new(DataType::Other(0x1c), 0, h("01 02")).encode();
        assert_eq!(session.on_bytes(&other, at(10)), [Action::Send(ack(1))]);
    }

    #[test]
    fn notifications_become_reports_once_the_table_set_is_known() {
        // Before the protocol reply the set is unknown: acknowledged, not reported.
        let mut session = Session::new(LIMIT);
        let early = session.on_bytes(&msg(0, "69 15 01 01 01 02 00 14"), at(0));
        assert_eq!(early, [Action::Send(ack(1))]);

        let (mut session, _, _) = connect(Request::Info, "02 21 10 68 10");
        let noise = session.on_bytes(&msg(0, "69 15 01 01 01 02 00 14"), at(30));
        let [Action::Send(_), Action::Report(Report::Noise(state))] = noise.as_slice() else {
            panic!("expected an ack and a noise report, got {noise:?}");
        };
        assert_eq!(state.mode(), Some(NoiseMode::Ambient));
        let battery = session.on_bytes(&msg(1, "25 01 46 00 50 01"), at(40));
        let [
            Action::Send(_),
            Action::Report(Report::Battery { levels, raw }),
        ] = battery.as_slice()
        else {
            panic!("expected an ack and a battery report, got {battery:?}");
        };
        assert_eq!(levels.len(), 2);
        assert_eq!(*raw, h("25 01 46 00 50 01"));
        // Replies (RET) are not reports; unreadable notifications are left out.
        assert_eq!(
            session.on_bytes(&msg(0, "67 15 01 01 01 02 00 14"), at(50)),
            [Action::Send(ack(1))]
        );
        assert_eq!(
            session.on_bytes(&msg(1, "69 30 01"), at(60)),
            [Action::Send(ack(0))]
        );
    }

    #[test]
    fn model_and_firmware_are_optional() {
        let mut session = Session::new(LIMIT);
        session.request(Request::Info, at(0));
        session.on_bytes(&ack(1), at(5));
        session.on_bytes(&msg(0, "01 00 03 00 00 00 00 00"), at(10));
        // The model request is acknowledged but never answered.
        assert_eq!(
            session.on_bytes(&ack(0), at(20)),
            [Action::WakeAt(at(2020))]
        );
        assert_eq!(sends(&session.on_time(at(2020))), [msg(0, "04 02")]);
        session.on_bytes(&ack(1), at(2030));
        assert_eq!(sends(&session.on_time(at(4030))), [msg(1, "06 00")]);
        session.on_bytes(&ack(0), at(4040));
        let finished = session.on_bytes(&msg(1, "07 00 01 21 10"), at(4050));
        let Some(Ok(Response::Info(info))) = done(&finished) else {
            panic!("expected info, got {finished:?}");
        };
        assert_eq!(
            (info.model.as_deref(), info.firmware.as_deref()),
            (None, None)
        );
        // The support functions stay required.
        let mut session = Session::new(LIMIT);
        session.request(Request::Battery, at(0));
        session.on_bytes(&ack(1), at(5));
        session.on_bytes(&msg(0, "01 00 03 00 00 00 00 00"), at(10));
        session.on_bytes(&ack(0), at(20));
        session.on_time(at(2020));
        session.on_bytes(&ack(1), at(2030));
        session.on_time(at(4030));
        session.on_bytes(&ack(0), at(4040));
        assert_eq!(
            done(&session.on_time(at(9040))),
            Some(&Err(SessionError::Timeout {
                what: "support function"
            }))
        );
    }

    #[test]
    fn times_out_after_the_acknowledgement() {
        let mut session = Session::new(LIMIT);
        session.request(Request::Info, at(0));
        let acked = session.on_bytes(&ack(1), at(100));
        assert_eq!(acked, [Action::WakeAt(at(5100))]);
        assert!(done(&session.on_time(at(5000))).is_none());
        assert_eq!(
            done(&session.on_time(at(5100))),
            Some(&Err(SessionError::Timeout { what: "protocol" }))
        );
        assert!(!session.request(Request::Info, at(5200)).is_empty());
    }

    #[test]
    fn battery_reads_buds_then_case() {
        let (mut session, _, last) = connect(Request::Battery, "02 21 10 22 10");
        // After functions (device seq 1) the battery request goes out with our seq 0.
        assert_eq!(sends(&last), [ack(0), msg(0, "22 01")]);
        session.on_bytes(&ack(1), at(30));
        let next = session.on_bytes(&msg(0, "23 01 46 00 50 01"), at(40));
        assert_eq!(sends(&next), [ack(1), msg(1, "22 02")]);
        session.on_bytes(&ack(0), at(50));
        let finished = session.on_bytes(&msg(1, "23 02 1e 00"), at(60));
        let Some(Ok(Response::Battery { levels, raw })) = done(&finished) else {
            panic!("expected battery, got {finished:?}");
        };
        let summary: Vec<_> = levels
            .iter()
            .map(|l| (l.component, l.percent, l.charging))
            .collect();
        assert_eq!(
            summary,
            [
                (Component::Left, 70, false),
                (Component::Right, 80, true),
                (Component::Case, 30, false)
            ]
        );
        assert_eq!(raw.len(), 2);
    }

    #[test]
    fn unsupported_features_are_reported_without_sending() {
        let (_, _, last) = connect(Request::Battery, "01 68 10");
        assert_eq!(sends(&last), [ack(0)]);
        assert_eq!(
            done(&last),
            Some(&Err(SessionError::Unsupported {
                what: "a battery level".to_owned()
            }))
        );
    }

    #[test]
    fn set_noise_reads_changes_and_confirms_by_notification() {
        let (mut session, _, last) = connect(Request::SetNoise(NoiseMode::Ambient), "01 68 10");
        assert_eq!(sends(&last), [ack(0), msg(0, "66 15")]);
        session.on_bytes(&ack(1), at(30));
        let change = session.on_bytes(&msg(0, "67 15 01 01 00 02 00 14"), at(40));
        assert_eq!(sends(&change), [ack(1), msg(1, "68 15 01 01 01 02 00 14")]);
        let acked = session.on_bytes(&ack(0), at(50));
        assert_eq!(acked, [Action::WakeAt(at(1050))]);
        // An intermediate notification is reported but does not end the wait.
        let moving = session.on_bytes(&msg(1, "69 15 00 01 00 02 00 14"), at(60));
        let intermediate = parse_noise(TableSet::Two, &h("69 15 00 01 00 02 00 14")).unwrap();
        assert_eq!(
            moving,
            [
                Action::Send(ack(0)),
                Action::Report(Report::Noise(intermediate)),
                Action::WakeAt(at(1050))
            ]
        );
        let finished = session.on_bytes(&msg(0, "69 15 01 01 01 02 00 14"), at(70));
        let Some(Ok(Response::NoiseSet {
            previous,
            current,
            changed: true,
        })) = done(&finished)
        else {
            panic!("expected a change, got {finished:?}");
        };
        assert_eq!(previous.mode(), Some(NoiseMode::NoiseCancelling));
        assert_eq!(current.mode(), Some(NoiseMode::Ambient));
    }

    #[test]
    fn set_noise_reads_back_when_no_notification_arrives() {
        let (mut session, _, _) = connect(Request::SetNoise(NoiseMode::Off), "01 68 10");
        session.on_bytes(&ack(1), at(30));
        session.on_bytes(&msg(0, "67 15 01 01 00 02 00 14"), at(40));
        session.on_bytes(&ack(0), at(50));
        assert!(sends(&session.on_time(at(1000))).is_empty());
        let verify = session.on_time(at(1050));
        assert_eq!(sends(&verify), [msg(0, "66 15")]);
        session.on_bytes(&ack(1), at(1060));
        let finished = session.on_bytes(&msg(1, "67 15 01 01 00 02 00 14"), at(1070));
        let Some(Err(error)) = done(&finished) else {
            panic!("expected failure, got {finished:?}");
        };
        assert_eq!(
            error.to_string(),
            "the device acknowledged off but reports noise cancelling"
        );
    }

    #[test]
    fn no_change_when_the_mode_is_already_active() {
        let (mut session, _, _) =
            connect(Request::SetNoise(NoiseMode::NoiseCancelling), "01 68 10");
        session.on_bytes(&ack(1), at(30));
        let finished = session.on_bytes(&msg(0, "67 15 01 01 00 02 00 14"), at(40));
        assert_eq!(sends(&finished), [ack(1)]);
        assert!(matches!(
            done(&finished),
            Some(Ok(Response::NoiseSet { changed: false, .. }))
        ));
    }

    #[test]
    fn invalid_replies_keep_their_payload_and_requests_do_not_overlap() {
        let mut session = Session::new(LIMIT);
        session.request(Request::Info, at(0));
        assert_eq!(
            done(&session.request(Request::Battery, at(0))),
            Some(&Err(SessionError::Busy))
        );
        let finished = session.on_bytes(&msg(0, "01 00 01"), at(10));
        let Some(Err(error)) = done(&finished) else {
            panic!("expected failure");
        };
        assert_eq!(
            error.to_string(),
            "protocol reply: 3 bytes, expected 4 or 8; raw payload: 01 00 01"
        );
    }
}
