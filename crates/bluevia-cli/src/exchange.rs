//! Scripted exchange over one connection: subscribe, send timed writes, record everything.
//!
//! Device protocols often need several steps on the same connection (a handshake, then
//! commands), which separate `write` and `watch` invocations cannot provide.

use crate::args::{
    Session, Source, Target, format_duration, parse_duration, parse_hex, parse_uuid,
};
use crate::commands::{bounded, check_write_mode, connect, mode_name, select, write_once};
use crate::render::{hex, short_uuid};
use crate::watch::race;
use bluevia_core::*;
use futures_util::{StreamExt, stream::SelectAll};
use std::{
    fmt::Write as _,
    future::Future,
    io,
    pin::{Pin, pin},
    time::{Duration, SystemTime},
};
use tokio::time::{Instant, sleep};

const MAX_WAIT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Write {
        target: Target,
        mode: WriteMode,
        value: Vec<u8>,
    },
    Wait(Duration),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    pub subscriptions: Vec<Target>,
    pub steps: Vec<Step>,
}

/// Parses the line-based script format. Errors name the 1-based line.
///
/// ```text
/// # comment
/// subscribe SERVICE CHARACTERISTIC
/// write with-response|without-response SERVICE CHARACTERISTIC HEX...
/// wait DURATION
/// ```
pub fn parse_script(text: &str) -> std::result::Result<Script, String> {
    let mut script = Script::default();
    for (index, line) in text.lines().enumerate() {
        let at = |message: String| format!("line {}: {message}", index + 1);
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let Some((&keyword, args)) = tokens.split_first() else {
            continue;
        };
        if keyword.starts_with('#') {
            continue;
        }
        let target = |service: &str, characteristic: &str| {
            let uuid = |value: &str| {
                parse_uuid(value).ok_or_else(|| at(format!("'{value}' is not a UUID")))
            };
            Ok::<_, String>(Target {
                service: uuid(service)?,
                characteristic: uuid(characteristic)?,
            })
        };
        match (keyword, args) {
            ("subscribe", [service, characteristic]) => {
                if !script.steps.is_empty() {
                    return Err(at("subscribe must come before write and wait".into()));
                }
                let target = target(service, characteristic)?;
                if script.subscriptions.contains(&target) {
                    return Err(at("duplicate subscription".into()));
                }
                script.subscriptions.push(target);
            }
            ("subscribe", _) => {
                return Err(at("expected: subscribe SERVICE CHARACTERISTIC".into()));
            }
            ("wait", [duration]) => {
                let duration = parse_duration("wait", Some(duration.to_string()))
                    .map_err(|error| at(error.message))?;
                if duration > MAX_WAIT {
                    return Err(at(format!(
                        "wait must be at most {}",
                        format_duration(MAX_WAIT)
                    )));
                }
                script.steps.push(Step::Wait(duration));
            }
            ("wait", _) => return Err(at("expected: wait DURATION, such as 2s".into())),
            ("write", [mode, service, characteristic, bytes @ ..]) if !bytes.is_empty() => {
                let mode = match *mode {
                    "with-response" => WriteMode::WithResponse,
                    "without-response" => WriteMode::WithoutResponse,
                    other => {
                        return Err(at(format!(
                            "write mode must be with-response or without-response, got {other}"
                        )));
                    }
                };
                let value = parse_hex(&bytes.join(" "))
                    .map_err(|error| at(error.replace("--hex", "write value")))?;
                script.steps.push(Step::Write {
                    target: target(service, characteristic)?,
                    mode,
                    value,
                });
            }
            ("write", _) => {
                return Err(at(
                    "expected: write MODE SERVICE CHARACTERISTIC HEX...".into()
                ));
            }
            (other, _) => {
                return Err(at(format!(
                    "unknown keyword {other}; expected subscribe, write or wait"
                )));
            }
        }
    }
    if script.subscriptions.is_empty() && script.steps.is_empty() {
        return Err("script is empty".into());
    }
    Ok(script)
}

fn target_text(target: Target) -> String {
    format!(
        "{}/{}",
        short_uuid(target.service),
        short_uuid(target.characteristic)
    )
}

/// Human-readable plan for `--dry-run`. Nothing is connected or sent.
pub fn plan(id: &DeviceId, script: &Script) -> String {
    let mut text = format!("Plan for {} (dry run: nothing connected or sent)\n", id.0);
    for target in &script.subscriptions {
        let _ = writeln!(text, "  subscribe  {}", target_text(*target));
    }
    for step in &script.steps {
        let _ = match step {
            Step::Wait(duration) => writeln!(text, "  wait       {}", format_duration(*duration)),
            Step::Write {
                target,
                mode,
                value,
            } => writeln!(
                text,
                "  write      {} {}  {}  ({} byte{})",
                mode_name(*mode),
                target_text(*target),
                hex(value),
                value.len(),
                if value.len() == 1 { "" } else { "s" }
            ),
        };
    }
    let writes = script
        .steps
        .iter()
        .filter(|step| matches!(step, Step::Write { .. }))
        .count();
    let _ = writeln!(
        text,
        "{} subscription(s), {writes} write(s), {} step(s)",
        script.subscriptions.len(),
        script.steps.len()
    );
    text
}

pub enum ExchangeEvent<'a> {
    Start {
        device: &'a Advertisement,
        subscriptions: &'a [(Target, Properties)],
    },
    Write {
        timestamp: SystemTime,
        elapsed: Duration,
        target: Target,
        mode: WriteMode,
        value: &'a [u8],
    },
    Notification {
        timestamp: SystemTime,
        elapsed: Duration,
        target: Target,
        value: &'a [u8],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeEnd {
    Completed,
    Interrupted,
    Failed,
}

impl ExchangeEnd {
    pub fn code(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug)]
pub struct ExchangeSummary {
    pub reason: ExchangeEnd,
    pub writes: usize,
    pub notifications: usize,
    pub error: Option<Error>,
    pub output_error: Option<io::Error>,
    pub cleanup_error: Option<Error>,
}

impl ExchangeSummary {
    fn new(reason: ExchangeEnd) -> Self {
        Self {
            reason,
            writes: 0,
            notifications: 0,
            error: None,
            output_error: None,
            cleanup_error: None,
        }
    }

    fn failed(error: Error) -> Self {
        Self {
            error: Some(error),
            ..Self::new(ExchangeEnd::Failed)
        }
    }

    pub fn succeeded(&self) -> bool {
        self.reason != ExchangeEnd::Failed && self.output_error.is_none()
    }
}

pub type Sink<'s> = dyn FnMut(ExchangeEvent<'_>) -> io::Result<()> + 's;

/// Connects once and runs `script`; disconnect is attempted whenever a connection was made.
pub async fn exchange(
    source: &Source,
    id: &DeviceId,
    session: Session,
    script: &Script,
    interrupt: impl Future<Output = ()>,
    sink: &mut Sink<'_>,
) -> ExchangeSummary {
    let mut interrupt = pin!(interrupt);
    let mut connected = match race(interrupt.as_mut(), connect(source, id, session)).await {
        None => return ExchangeSummary::new(ExchangeEnd::Interrupted),
        Some(Err(error)) => return ExchangeSummary::failed(error),
        Some(Ok(connected)) => connected,
    };
    let mut summary = run(
        connected.connection.as_ref(),
        &connected.advertisement,
        script,
        session.timeout,
        interrupt.as_mut(),
        sink,
    )
    .await;
    summary.cleanup_error = connected.disconnect(session.timeout).await.err();
    summary
}

/// Runs a script on an established connection. Every target is resolved and checked before
/// the first subscription or write, so an invalid script sends nothing.
pub async fn run(
    connection: &dyn Connection,
    device: &Advertisement,
    script: &Script,
    limit: Duration,
    mut interrupt: Pin<&mut impl Future<Output = ()>>,
    sink: &mut Sink<'_>,
) -> ExchangeSummary {
    let discovery = bounded(limit, "service discovery", connection.services());
    let services = match race(interrupt.as_mut(), discovery).await {
        None => return ExchangeSummary::new(ExchangeEnd::Interrupted),
        Some(Err(error)) => return ExchangeSummary::failed(error),
        Some(Ok(services)) => services,
    };
    let mut subscribed = Vec::new();
    for target in &script.subscriptions {
        let characteristic = match select(&services, *target) {
            Ok(characteristic) => characteristic,
            Err(error) => return ExchangeSummary::failed(error),
        };
        let properties = characteristic.properties();
        if !properties.notify && !properties.indicate {
            return ExchangeSummary::failed(Error::new(
                ErrorKind::Unsupported,
                format!(
                    "characteristic {} supports neither notify nor indicate",
                    short_uuid(target.characteristic)
                ),
            ));
        }
        subscribed.push((*target, characteristic));
    }
    let mut writers = Vec::new();
    for step in &script.steps {
        writers.push(match step {
            Step::Wait(_) => None,
            Step::Write { target, mode, .. } => {
                let checked = select(&services, *target)
                    .and_then(|c| check_write_mode(c, *target, *mode).map(|()| c));
                match checked {
                    Ok(characteristic) => Some(characteristic),
                    Err(error) => return ExchangeSummary::failed(error),
                }
            }
        });
    }

    let mut merged = SelectAll::new();
    for (index, (target, characteristic)) in subscribed.iter().enumerate() {
        let subscription = bounded(limit, "subscribe", characteristic.subscribe());
        let stream = match race(interrupt.as_mut(), subscription).await {
            None => return ExchangeSummary::new(ExchangeEnd::Interrupted),
            Some(Err(error)) => {
                let context = format!("{} ({})", error.context, target_text(*target));
                return ExchangeSummary::failed(Error::new(error.kind, context));
            }
            Some(Ok(stream)) => stream,
        };
        merged.push(stream.map(move |item| (index, item)));
    }
    let subscriptions: Vec<_> = subscribed
        .iter()
        .map(|(target, c)| (*target, c.properties()))
        .collect();
    let mut summary = ExchangeSummary::new(ExchangeEnd::Completed);
    if let Err(error) = sink(ExchangeEvent::Start {
        device,
        subscriptions: &subscriptions,
    }) {
        summary.reason = ExchangeEnd::Failed;
        summary.output_error = Some(error);
        return summary;
    }

    let started = Instant::now();
    for (step, writer) in script.steps.iter().zip(&writers) {
        let action = async {
            match (step, writer) {
                (Step::Write { value, mode, .. }, Some(characteristic)) => {
                    let sent = (SystemTime::now(), started.elapsed());
                    write_once(*characteristic, value, *mode, limit)
                        .await
                        .map(|()| Some(sent))
                }
                _ => {
                    if let Step::Wait(duration) = step {
                        sleep(*duration).await;
                    }
                    Ok(None)
                }
            }
        };
        let mut action = pin!(action);
        loop {
            tokio::select! {
                biased;
                () = interrupt.as_mut() => {
                    summary.reason = ExchangeEnd::Interrupted;
                    return summary;
                }
                Some((index, item)) = merged.next(), if !merged.is_empty() => {
                    let target = subscriptions[index].0;
                    match item {
                        Ok(value) => {
                            summary.notifications += 1;
                            let event = ExchangeEvent::Notification {
                                timestamp: SystemTime::now(),
                                elapsed: started.elapsed(),
                                target,
                                value: &value,
                            };
                            if let Err(error) = sink(event) {
                                summary.reason = ExchangeEnd::Failed;
                                summary.output_error = Some(error);
                                return summary;
                            }
                        }
                        Err(error) => {
                            let context = format!("{} ({})", error.context, target_text(target));
                            summary.reason = ExchangeEnd::Failed;
                            summary.error = Some(Error::new(error.kind, context));
                            return summary;
                        }
                    }
                }
                result = action.as_mut() => {
                    match result {
                        Ok(None) => (),
                        Ok(Some((timestamp, elapsed))) => {
                            let Step::Write { target, mode, value } = step else {
                                unreachable!("only writes report a send time");
                            };
                            summary.writes += 1;
                            let event = ExchangeEvent::Write {
                                timestamp,
                                elapsed,
                                target: *target,
                                mode: *mode,
                                value,
                            };
                            if let Err(error) = sink(event) {
                                summary.reason = ExchangeEnd::Failed;
                                summary.output_error = Some(error);
                                return summary;
                            }
                        }
                        Err(error) => {
                            summary.reason = ExchangeEnd::Failed;
                            summary.error = Some(error);
                            return summary;
                        }
                    }
                    break;
                }
            }
        }
    }
    summary
}
