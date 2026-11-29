//! Drives a sans-IO protocol session over a [`ByteLink`]: the only async glue between
//! sessions and transports.

use crate::feature::Report;
use crate::time::{Timer, format_duration};
use bluevia_core::link::ByteLink;
use bluevia_core::*;
use futures_util::future::{Either, select};
use std::{future::pending, pin::pin, time::Duration};

/// One instruction from a session.
pub enum Step<T> {
    /// Send these bytes once.
    Send(Vec<u8>),
    /// Call `on_time` at (or after) this time. A later wake-up replaces an earlier one.
    WakeAt(Duration),
    /// The device reported a change on its own.
    Report(Report),
    /// The request finished.
    Done(T),
}

/// A session with one request to run, seen through [`Step`]s.
pub trait Exchange {
    type Output;
    /// Starts the request.
    fn start(&mut self, now: Duration) -> Vec<Step<Self::Output>>;
    fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Step<Self::Output>>;
    fn on_time(&mut self, now: Duration) -> Vec<Step<Self::Output>>;
}

/// Runs `exchange` over `link` until it finishes: executes its steps in order (so bytes it
/// sends before finishing, such as acknowledgements, go out), feeds it received bytes and
/// wakes it when asked. Reports go to `reports` as they arrive. `limit` bounds each send;
/// the session bounds its own waits.
pub async fn run<E: Exchange>(
    link: &mut dyn ByteLink,
    exchange: &mut E,
    timer: &dyn Timer,
    limit: Duration,
    reports: &mut (dyn FnMut(Report) + Send),
) -> Result<E::Output> {
    let start = timer.now();
    let elapsed = || timer.now().saturating_sub(start);
    let mut steps = exchange.start(elapsed());
    let mut wake: Option<Duration> = None;
    loop {
        for step in steps.drain(..) {
            match step {
                Step::Send(bytes) => send(link, &bytes, timer, limit).await?,
                Step::WakeAt(at) => wake = Some(at),
                Step::Report(report) => reports(report),
                Step::Done(output) => return Ok(output),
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
        steps = match outcome {
            Either::Left(Some(bytes)) => exchange.on_bytes(&bytes, elapsed()),
            Either::Left(None) => {
                return Err(Error::new(
                    ErrorKind::Disconnected,
                    "the device closed the link before replying",
                ));
            }
            Either::Right(()) => {
                wake = None;
                exchange.on_time(elapsed())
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
