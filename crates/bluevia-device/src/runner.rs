//! Drives a sans-IO protocol session over a [`ByteLink`]: the only async glue between
//! sessions and transports.
//!
//! A [`Machine`] is a protocol session seen through brand-neutral [`Query`]s and
//! [`Answer`]s. [`serve`] keeps a link open and runs queries from a stream one after
//! another, reading all the time so that messages the device sends between requests are
//! acknowledged and reported at once. [`run`] is `serve` for a single query.

use crate::feature::{
    BatteryStatus, Capabilities, EqualizerStatus, EqualizerTarget, GestureTable, NoiseMode,
    NoiseStatus, Report,
};
use crate::time::{Timer, format_duration};
use bluevia_core::link::ByteLink;
use bluevia_core::*;
use futures_util::future::{Either, select};
use futures_util::stream::{self, Stream, StreamExt};
use std::sync::{Arc, Mutex};
use std::{future::pending, pin::pin, time::Duration};

/// A brand-neutral request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Battery,
    /// Read the noise mode, or set this one and confirm it.
    Noise(Option<NoiseMode>),
    /// Read the equalizer, or set it and confirm it.
    Equalizer(Option<EqualizerTarget>),
    Gestures,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Battery(BatteryStatus),
    Noise(NoiseStatus),
    Equalizer(EqualizerStatus),
    Gestures(GestureTable),
}

/// One instruction from a machine.
pub enum Step {
    /// Send these bytes once.
    Send(Vec<u8>),
    /// Call `on_time` at (or after) this time. A later wake-up replaces an earlier one.
    WakeAt(Duration),
    /// The device reported a change on its own.
    Report(Report),
    /// The running query finished.
    Done(Result<Answer>),
}

/// A protocol session that runs one query at a time. Times are durations since the
/// session's start, and only grow.
pub trait Machine: Send {
    fn request(&mut self, query: Query, now: Duration) -> Vec<Step>;
    fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Step>;
    fn on_time(&mut self, now: Duration) -> Vec<Step>;

    /// What the device said it can do, once the session learned it; `None` leaves the
    /// driver's own answer.
    fn capabilities(&self) -> Option<Capabilities> {
        None
    }
}

/// Something learned besides a query's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The device reported a change on its own.
    Report(Report),
    /// The machine learned what the device can do (after a query finished).
    Capabilities(Capabilities),
}

/// Receives the result of a [`Job`].
pub type Respond = Box<dyn FnOnce(Result<Answer>) + Send>;

/// A query with the place its result goes.
pub struct Job {
    pub query: Query,
    pub respond: Respond,
}

/// Runs one query over `link` and returns its answer. Notices go to `notices`.
pub async fn run(
    link: &mut dyn ByteLink,
    machine: &mut dyn Machine,
    query: Query,
    timer: &dyn Timer,
    limit: Duration,
    notices: &mut (dyn FnMut(Notice) + Send),
) -> Result<Answer> {
    let slot: Arc<Mutex<Option<Result<Answer>>>> = Arc::default();
    let into = slot.clone();
    let job = Job {
        query,
        respond: Box::new(move |result| {
            *into.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
        }),
    };
    let mut jobs = stream::iter([job]);
    serve(link, machine, &mut jobs, timer, limit, notices).await?;
    let result = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
    result.unwrap_or_else(|| {
        Err(Error::new(
            ErrorKind::Backend,
            "the session ended without answering",
        ))
    })
}

/// Runs the jobs from `jobs` over `link` in order until the stream ends and the last job
/// is answered, reading the link all the time; notices go to `notices`. Returns an error
/// when the link fails or closes; a job still running then gets the same error.
pub async fn serve(
    link: &mut dyn ByteLink,
    machine: &mut dyn Machine,
    jobs: &mut (dyn Stream<Item = Job> + Unpin + Send),
    timer: &dyn Timer,
    limit: Duration,
    notices: &mut (dyn FnMut(Notice) + Send),
) -> Result<()> {
    let start = timer.now();
    let elapsed = || timer.now().saturating_sub(start);
    let mut running: Option<Respond> = None;
    let mut open = true;
    let mut wake: Option<Duration> = None;
    let mut steps: Vec<Step> = Vec::new();
    let fail = |running: &mut Option<Respond>, error: &Error| {
        if let Some(respond) = running.take() {
            respond(Err(Error::new(error.kind, error.context.clone())));
        }
    };
    loop {
        for step in steps.drain(..) {
            match step {
                Step::Send(bytes) => {
                    if let Err(error) = send(link, &bytes, timer, limit).await {
                        fail(&mut running, &error);
                        return Err(error);
                    }
                }
                Step::WakeAt(at) => wake = Some(at),
                Step::Report(report) => notices(Notice::Report(report)),
                Step::Done(result) => {
                    if let Some(capabilities) = machine.capabilities() {
                        notices(Notice::Capabilities(capabilities));
                    }
                    if let Some(respond) = running.take() {
                        respond(result);
                    }
                }
            }
        }
        if !open && running.is_none() {
            return Ok(());
        }
        let alarm = match wake {
            Some(at) => timer.sleep_until(start + at),
            None => Box::pin(pending()),
        };
        let idle = running.is_none() && open;
        let next_job = async {
            if idle {
                jobs.next().await
            } else {
                pending().await
            }
        };
        // The next job comes first while idle, so a finished stream ends `serve` without
        // another read. Dropping the receive future or the stream's `next` when another
        // branch wins loses nothing: both are cancel-safe.
        let event = match select(pin!(next_job), select(link.receive(), alarm)).await {
            Either::Left((job, _)) => Event::Job(job),
            Either::Right((Either::Left((received, _)), _)) => Event::Received(received),
            Either::Right((Either::Right(((), _)), _)) => Event::Alarm,
        };
        steps = match event {
            Event::Received(Ok(Some(bytes))) => machine.on_bytes(&bytes, elapsed()),
            Event::Received(Ok(None)) => {
                let error = Error::new(ErrorKind::Disconnected, "the device closed the link");
                fail(&mut running, &error);
                return Err(error);
            }
            Event::Received(Err(error)) => {
                fail(&mut running, &error);
                return Err(error);
            }
            Event::Alarm => {
                wake = None;
                machine.on_time(elapsed())
            }
            Event::Job(Some(job)) => {
                running = Some(job.respond);
                machine.request(job.query, elapsed())
            }
            Event::Job(None) => {
                open = false;
                Vec::new()
            }
        };
    }
}

enum Event {
    Received(Result<Option<Vec<u8>>>),
    Alarm,
    Job(Option<Job>),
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
