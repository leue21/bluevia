//! OnePlus/OPPO earbuds over the OPO protocol, on a GATT characteristic pair.

use crate::feature::{
    BatteryComponent, BatterySource, BatteryStatus, Feature, GestureTable, NoiseStatus,
    ReportedMode,
};
use crate::time::{Timer, bounded, format_duration};
use crate::{Context, Driver};
use bluevia_core::link::{ByteLink, GattLink};
use bluevia_core::*;
use bluevia_opo::session::{Action, Request, Response, Session, SessionError};
use bluevia_opo::{self as opo, NoiseMode};
use futures_util::future::{Either, select};
use std::{future::pending, pin::pin, time::Duration};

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
            Ok(BatteryStatus {
                protocol: BatterySource::Opo,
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
            })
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
                Some(mode) => Request::SetNoise(mode),
                None => Request::ReadNoise,
            };
            match exchange(services, request, cx).await? {
                Response::Noise { reported } => Ok(NoiseStatus {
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
    run(&mut link, &mut session, request, cx.timer, cx.limit).await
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

/// Drives `session` over `link`: executes its actions, feeds it received bytes and wakes it
/// when asked. `limit` bounds each send; the session bounds each reply wait.
pub async fn run(
    link: &mut dyn ByteLink,
    session: &mut Session,
    request: Request,
    timer: &dyn Timer,
    limit: Duration,
) -> Result<Response> {
    let start = timer.now();
    let elapsed = || timer.now().saturating_sub(start);
    let mut actions = session.request(request, elapsed());
    let mut wake: Option<Duration> = None;
    loop {
        for action in actions.drain(..) {
            match action {
                Action::Send(bytes) => send(link, &bytes, timer, limit).await?,
                Action::WakeAt(at) => wake = Some(at),
                Action::Done(result) => return result.map_err(|error| to_error(error, limit)),
            }
        }
        let alarm = match wake {
            Some(at) => timer.sleep_until(start + at),
            None => Box::pin(pending()),
        };
        // Dropping the receive future when the alarm wins loses no data (ByteLink contract).
        let outcome = match select(link.receive(), alarm).await {
            Either::Left((received, _)) => Either::Left(received?),
            Either::Right(((), _)) => Either::Right(()),
        };
        actions = match outcome {
            Either::Left(Some(bytes)) => session.on_bytes(&bytes, elapsed()),
            Either::Left(None) => {
                return Err(Error::new(
                    ErrorKind::Disconnected,
                    "the device closed the link before replying",
                ));
            }
            Either::Right(()) => {
                wake = None;
                session.on_time(elapsed())
            }
        };
    }
}

/// One write attempt; a timeout leaves the outcome unknown and says so.
async fn send(
    link: &mut dyn ByteLink,
    bytes: &[u8],
    timer: &dyn Timer,
    limit: Duration,
) -> Result<()> {
    let deadline = timer.sleep_until(timer.now() + limit);
    match select(pin!(link.send(bytes)), deadline).await {
        Either::Left((result, _)) => result,
        Either::Right(((), _)) => Err(Error::new(
            ErrorKind::Timeout,
            format!(
                "write exceeded {}; whether the device applied it is unknown",
                format_duration(limit)
            ),
        )),
    }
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
