//! OnePlus/OPPO earbuds over the OPO protocol, on a GATT characteristic pair.

use crate::feature::{
    BatteryComponent, BatteryStatus, Feature, GestureTable, NoiseMode, NoiseStatus, Protocol,
    Report, ReportedMode,
};
use crate::runner::{self, Exchange, Step};
use crate::time::{Timer, bounded, format_duration};
use crate::{Context, Driver};
use bluevia_core::link::{ByteLink, GattLink};
use bluevia_core::*;
use bluevia_opo as opo;
use bluevia_opo::session::{Action, Report as OpoReport, Request, Response, Session, SessionError};
use std::time::Duration;

pub struct OpoDriver;

const REPLAY_REFUSAL: &str =
    "the OPO protocol sends commands, which a replayed recording cannot answer";

impl Driver for OpoDriver {
    fn name(&self) -> &'static str {
        "opo"
    }

    fn offers(&self, services: &[Service<'_>], feature: Feature) -> bool {
        let service = Uuid::from_u128(opo::SERVICE);
        let present = services.iter().any(|s| s.uuid == service);
        present
            && matches!(
                feature,
                Feature::Battery | Feature::Noise | Feature::Gestures
            )
    }

    fn battery<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        Box::pin(async move {
            if !cx.allow_writes {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "the OPO battery query sends commands, which a replayed recording cannot answer",
                ));
            }
            let Response::Battery { levels, raw } =
                exchange(services, Request::Battery, cx).await?
            else {
                return Err(unexpected("battery"));
            };
            Ok(battery_status(&levels, raw))
        })
    }

    fn noise<'a>(
        &'a self,
        services: &'a [Service<'a>],
        requested: Option<NoiseMode>,
        cx: &'a Context<'a>,
    ) -> Operation<'a, NoiseStatus> {
        Box::pin(async move {
            if !cx.allow_writes {
                return Err(Error::new(ErrorKind::Unsupported, REPLAY_REFUSAL));
            }
            let request = match requested {
                Some(mode) => Request::SetNoise(mode.to_opo()),
                None => Request::ReadNoise,
            };
            match exchange(services, request, cx).await? {
                Response::Noise { reported } => Ok(NoiseStatus {
                    protocol: Protocol::Opo,
                    requested: None,
                    previous: None,
                    mode: ReportedMode::from_opo(reported),
                    changed: false,
                }),
                Response::NoiseSet {
                    previous,
                    current,
                    changed,
                } => Ok(NoiseStatus {
                    protocol: Protocol::Opo,
                    requested,
                    previous: Some(ReportedMode::from_opo(previous)),
                    mode: ReportedMode::from_opo(current),
                    changed,
                }),
                _ => Err(unexpected("noise")),
            }
        })
    }

    fn gestures<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, GestureTable> {
        Box::pin(async move {
            if !cx.allow_writes {
                return Err(Error::new(ErrorKind::Unsupported, REPLAY_REFUSAL));
            }
            match exchange(services, Request::Gestures, cx).await? {
                Response::Gestures { bindings, raw } => Ok(GestureTable {
                    bindings: bindings.into_iter().map(Into::into).collect(),
                    raw,
                }),
                _ => Err(unexpected("gestures")),
            }
        })
    }
}

fn unexpected(what: &str) -> Error {
    Error::new(
        ErrorKind::Backend,
        format!("OPO session returned a response other than {what}"),
    )
}

/// Opens a link over the OPO characteristics and runs one request on a fresh session.
async fn exchange(
    services: &[Service<'_>],
    request: Request,
    cx: &Context<'_>,
) -> Result<Response> {
    let mut link = open_link(services, cx).await?;
    let mut session = Session::new(cx.limit);
    // One-shot calls have no state to update, so reports are dropped.
    run(
        &mut link,
        &mut session,
        request,
        cx.timer,
        cx.limit,
        &mut |_| {},
    )
    .await
}

async fn open_link<'a>(services: &'a [Service<'a>], cx: &Context<'_>) -> Result<GattLink<'a>> {
    let service = Uuid::from_u128(opo::SERVICE);
    let command = crate::select_characteristic(services, service, Uuid::from_u128(opo::COMMAND))?;
    if !command.properties().write_without_response {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "OPO command characteristic does not support write without-response",
        ));
    }
    let response = crate::select_characteristic(services, service, Uuid::from_u128(opo::RESPONSE))?;
    bounded(
        cx.timer,
        cx.limit,
        "subscribe",
        GattLink::open(command, WriteMode::WithoutResponse, response),
    )
    .await
}

/// One OPO request on a session, for the shared runner.
pub struct OpoExchange<'s> {
    pub session: &'s mut Session,
    pub request: Request,
}

fn battery_status(levels: &[opo::BatteryLevel], raw: Vec<u8>) -> BatteryStatus {
    BatteryStatus {
        protocol: Protocol::Opo,
        components: levels
            .iter()
            .map(|level| BatteryComponent {
                id: Some(level.component),
                name: level.name(),
                percent: level.percent,
                charging: Some(level.charging),
            })
            .collect(),
        raw,
    }
}

fn steps(actions: Vec<Action>) -> Vec<Step<std::result::Result<Response, SessionError>>> {
    actions
        .into_iter()
        .map(|action| match action {
            Action::Send(bytes) => Step::Send(bytes),
            Action::WakeAt(at) => Step::WakeAt(at),
            Action::Report(OpoReport::Battery { levels, raw }) => {
                Step::Report(Report::Battery(battery_status(&levels, raw)))
            }
            Action::Report(OpoReport::Noise { reported }) => {
                Step::Report(Report::Noise(ReportedMode::from_opo(reported)))
            }
            Action::Done(result) => Step::Done(result),
        })
        .collect()
}

impl Exchange for OpoExchange<'_> {
    type Output = std::result::Result<Response, SessionError>;

    fn start(&mut self, now: Duration) -> Vec<Step<Self::Output>> {
        steps(self.session.request(self.request, now))
    }

    fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Step<Self::Output>> {
        steps(self.session.on_bytes(bytes, now))
    }

    fn on_time(&mut self, now: Duration) -> Vec<Step<Self::Output>> {
        steps(self.session.on_time(now))
    }
}

/// Drives `session` over `link` for one request; reports go to `reports`.
pub async fn run(
    link: &mut dyn ByteLink,
    session: &mut Session,
    request: Request,
    timer: &dyn Timer,
    limit: Duration,
    reports: &mut (dyn FnMut(Report) + Send),
) -> Result<Response> {
    let mut exchange = OpoExchange { session, request };
    runner::run(link, &mut exchange, timer, limit, reports)
        .await?
        .map_err(|error| to_error(error, limit))
}

fn to_error(error: SessionError, limit: Duration) -> Error {
    match error {
        SessionError::Timeout { what } => Error::new(
            ErrorKind::Timeout,
            format!("no {what} reply within {}", format_duration(limit)),
        ),
        SessionError::Busy => Error::new(ErrorKind::Busy, error.to_string()),
        other => Error::new(ErrorKind::Backend, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;

    fn h(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    struct Clock;

    impl Timer for Clock {
        fn now(&self) -> Duration {
            Duration::ZERO
        }
        fn sleep_until(&self, _: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(std::future::pending())
        }
    }

    /// Answers each write with the next scripted chunk.
    struct Script {
        answers: Mutex<VecDeque<Vec<u8>>>,
        pending: VecDeque<Vec<u8>>,
    }

    impl ByteLink for Script {
        fn send<'a>(&'a self, _: &'a [u8]) -> Operation<'a, ()> {
            Box::pin(async { Ok(()) })
        }
        fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
            if let Some(next) = self.answers.get_mut().unwrap().pop_front() {
                self.pending.push_back(next);
            }
            let next = self.pending.pop_front();
            Box::pin(async move { Ok(next) })
        }
    }

    #[test]
    fn pushes_during_a_request_reach_the_report_callback() {
        // Nord Buds 4 frames: capabilities reply, then a battery push before the reply.
        let capabilities = h("aa 10 00 00 00 81 23 09 00 00 ff 77 d0 ab 45 14 02 8e");
        let push = h("aa 0f 00 00 04 02 00 08 00 01 03 01 64 02 64 03 00");
        let reply = h("aa 0f 00 00 06 81 25 08 00 00 03 01 64 02 64 03 00");
        let mut link = Script {
            answers: Mutex::new(VecDeque::from([capabilities, [push, reply].concat()])),
            pending: VecDeque::new(),
        };
        let mut session = Session::new(Duration::from_secs(5));
        let mut reports = Vec::new();
        let response = run(
            &mut link,
            &mut session,
            Request::Battery,
            &Clock,
            Duration::from_secs(5),
            &mut |report| reports.push(report),
        )
        .now_or_never()
        .unwrap()
        .unwrap();
        assert!(matches!(response, Response::Battery { .. }));
        let [Report::Battery(status)] = reports.as_slice() else {
            panic!("expected one battery report, got {reports:?}");
        };
        assert_eq!(status.protocol, Protocol::Opo);
        let parts: Vec<_> = status
            .components
            .iter()
            .map(|c| (c.name, c.percent))
            .collect();
        assert_eq!(
            parts,
            [(Some("left"), 100), (Some("right"), 100), (Some("case"), 0)]
        );
    }
}
