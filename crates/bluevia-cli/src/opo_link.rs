//! Runs OPO sessions over a GATT link: opens the link and drives the sans-IO session from
//! received bytes and the clock. Moves into `bluevia-device` with the feature model.

use crate::args::{Target, format_duration};
use crate::commands::{bounded, check_write_mode, select};
use bluevia_core::link::{ByteLink, GattLink};
use bluevia_core::*;
use bluevia_opo::{
    self as opo,
    session::{Action, Request, Response, Session, SessionError},
};
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};

/// Whether the device offers the OPO service.
pub fn has_service(services: &[Service<'_>]) -> bool {
    let service = Uuid::from_u128(opo::SERVICE);
    services.iter().any(|s| s.uuid == service)
}

/// Opens a byte link over the OPO command and response characteristics.
pub async fn open<'a>(services: &'a [Service<'a>], limit: Duration) -> Result<GattLink<'a>> {
    let service = Uuid::from_u128(opo::SERVICE);
    let command_target = Target {
        service,
        characteristic: Uuid::from_u128(opo::COMMAND),
    };
    let command = select(services, command_target)?;
    check_write_mode(command, command_target, WriteMode::WithoutResponse)?;
    let response = select(
        services,
        Target {
            service,
            characteristic: Uuid::from_u128(opo::RESPONSE),
        },
    )?;
    bounded(
        limit,
        "subscribe",
        GattLink::open(command, WriteMode::WithoutResponse, response),
    )
    .await
}

/// Runs one request: executes the session's actions, feeds it received bytes, and wakes it
/// when it asked. `limit` bounds each send; the session bounds each reply wait.
pub async fn run(
    link: &mut dyn ByteLink,
    session: &mut Session,
    request: Request,
    limit: Duration,
) -> Result<Response> {
    let start = Instant::now();
    let mut actions = session.request(request, start.elapsed());
    let mut wake: Option<Duration> = None;
    loop {
        for action in actions.drain(..) {
            match action {
                Action::Send(bytes) => send(link, &bytes, limit).await?,
                Action::WakeAt(at) => wake = Some(at),
                Action::Done(result) => return result.map_err(|error| to_error(error, limit)),
            }
        }
        let alarm = wake.map(|at| start + at);
        tokio::select! {
            received = link.receive() => match received? {
                Some(bytes) => actions = session.on_bytes(&bytes, start.elapsed()),
                None => {
                    return Err(Error::new(
                        ErrorKind::Disconnected,
                        "the device closed the link before replying",
                    ));
                }
            },
            () = sleep_until(alarm.unwrap_or(start)), if alarm.is_some() => {
                wake = None;
                actions = session.on_time(start.elapsed());
            }
        }
    }
}

/// One write attempt; a timeout leaves the outcome unknown and says so.
async fn send(link: &dyn ByteLink, bytes: &[u8], limit: Duration) -> Result<()> {
    timeout(limit, link.send(bytes)).await.map_err(|_| {
        Error::new(
            ErrorKind::Timeout,
            format!(
                "write exceeded {}; whether the device applied it is unknown",
                format_duration(limit)
            ),
        )
    })?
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
