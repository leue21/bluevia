//! Live device handles: one connection kept open, requests run in order, and a state that
//! follows every reply and every report the device sends on its own.
//!
//! [`open_gatt`] and [`open_classic`] return a [`DeviceHandle`] and the device's driver
//! future. The future owns the connection and the protocol session; the caller runs it on
//! any executor, so this crate stays runtime-free. It ends, closing what it opened, when
//! the link fails, when [`DeviceHandle::close`] is called or when every handle is dropped.
//! Opening sends nothing to the device; only requests do.

use crate::Context;
use crate::classic::{self, ClassicDriver};
use crate::drivers::opo::{self, OpoDriver};
use crate::feature::{
    BatteryStatus, EqualizerStatus, EqualizerTarget, Feature, GestureTable, NoiseMode, NoiseStatus,
};
use crate::runner::{self, Answer, Job, Notice, Query};
use crate::state::{Connection as Link, DeviceState, Shared, Subscription};
use crate::time::{Timer, bounded};
use crate::{BATTERY_SERVICE, Driver};
use bluevia_core::classic::ClassicAdapter;
use bluevia_core::*;
use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// The future that drives one device. Run it to completion; it outputs nothing, the
/// outcome is in the final state.
pub type Driving = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A cheap, cloneable reference to a device whose driver future is running.
#[derive(Clone)]
pub struct DeviceHandle {
    jobs: mpsc::UnboundedSender<Job>,
    shared: Arc<Shared>,
    timer: Arc<dyn Timer>,
}

impl DeviceHandle {
    fn new(timer: Arc<dyn Timer>) -> (Self, mpsc::UnboundedReceiver<Job>) {
        let (jobs, receiver) = mpsc::unbounded();
        let handle = Self {
            jobs,
            shared: Arc::default(),
            timer,
        };
        (handle, receiver)
    }

    /// The current state.
    pub fn state(&self) -> DeviceState {
        self.shared.snapshot()
    }

    /// Changes after this call.
    pub fn subscribe(&self) -> Subscription {
        self.shared.subscribe()
    }

    pub async fn battery(&self) -> Result<BatteryStatus> {
        match self.ask(Query::Battery).await? {
            Answer::Battery(status) => Ok(status),
            _ => Err(mismatch()),
        }
    }

    /// Reads the noise mode, or sets `requested` and confirms it.
    pub async fn noise(&self, requested: Option<NoiseMode>) -> Result<NoiseStatus> {
        match self.ask(Query::Noise(requested)).await? {
            Answer::Noise(status) => Ok(status),
            _ => Err(mismatch()),
        }
    }

    /// Reads the equalizer, or sets `target` and confirms it.
    pub async fn equalizer(&self, target: Option<EqualizerTarget>) -> Result<EqualizerStatus> {
        match self.ask(Query::Equalizer(target)).await? {
            Answer::Equalizer(status) => Ok(status),
            _ => Err(mismatch()),
        }
    }

    pub async fn gestures(&self) -> Result<GestureTable> {
        match self.ask(Query::Gestures).await? {
            Answer::Gestures(table) => Ok(table),
            _ => Err(mismatch()),
        }
    }

    /// Ends the driver future once the running request (if any) is answered; queued
    /// requests still run first.
    pub fn close(&self) {
        self.jobs.close_channel();
    }

    /// Queues `query`; its answer updates the state before it is returned.
    async fn ask(&self, query: Query) -> Result<Answer> {
        let (sender, receiver) = oneshot::channel();
        let shared = self.shared.clone();
        let timer = self.timer.clone();
        let job = Job {
            query,
            respond: Box::new(move |result: Result<Answer>| {
                if let Ok(answer) = &result {
                    shared.update(|state| state.apply_answer(answer, timer.now()));
                }
                let _ = sender.send(result);
            }),
        };
        self.jobs.unbounded_send(job).map_err(|_| closed())?;
        receiver.await.map_err(|_| closed())?
    }
}

fn closed() -> Error {
    Error::new(ErrorKind::Disconnected, "the device's link is closed")
}

fn mismatch() -> Error {
    Error::new(
        ErrorKind::Backend,
        "the driver answered a different request",
    )
}

/// Records notices from the session in the state.
fn notices(shared: &Arc<Shared>, timer: &Arc<dyn Timer>) -> impl FnMut(Notice) + Send + use<> {
    let (shared, timer) = (shared.clone(), timer.clone());
    move |notice| match notice {
        Notice::Report(report) => shared.update(|state| state.apply_report(report, timer.now())),
        // Sent after every request; waking subscribers is only worth it for a change.
        Notice::Capabilities(capabilities) => {
            if shared.snapshot().capabilities != capabilities {
                shared.update(|state| state.capabilities = capabilities)
            }
        }
    }
}

fn finish(shared: &Shared, result: Result<()>, cleanup: Result<()>) {
    let reason = match (result, cleanup) {
        (Ok(()), Ok(())) => None,
        (Err(error), _) => Some(error.to_string()),
        (Ok(()), Err(error)) => Some(format!("closing failed: {error}")),
    };
    shared.update(|state| state.connection = Link::Closed { reason });
}

/// Answers every job with `error` until the stream ends.
async fn refuse_all(jobs: &mut mpsc::UnboundedReceiver<Job>, error: impl Fn() -> Error) {
    while let Some(job) = jobs.next().await {
        (job.respond)(Err(error()));
    }
}

/// A handle for a connected GATT device. The OPO driver keeps a session open; the
/// standard Battery Service is read per request. `limit` bounds each operation and reply.
pub fn open_gatt(
    mut connection: Box<dyn Connection>,
    timer: Arc<dyn Timer>,
    limit: Duration,
) -> (DeviceHandle, Driving) {
    let (handle, mut jobs) = DeviceHandle::new(timer.clone());
    let shared = handle.shared.clone();
    let driving = Box::pin(async move {
        let result = drive_gatt(connection.as_ref(), &mut jobs, &shared, &timer, limit).await;
        jobs.close();
        let cleanup = bounded(&*timer, limit, "disconnect", connection.disconnect()).await;
        finish(&shared, result, cleanup);
        refuse_all(&mut jobs, closed).await;
    });
    (handle, driving)
}

async fn drive_gatt(
    connection: &dyn Connection,
    jobs: &mut mpsc::UnboundedReceiver<Job>,
    shared: &Arc<Shared>,
    timer: &Arc<dyn Timer>,
    limit: Duration,
) -> Result<()> {
    let cx = Context {
        timer: &**timer,
        limit,
        allow_writes: true,
    };
    let services = bounded(&**timer, limit, "service discovery", connection.services()).await?;
    if OpoDriver.offers(&services, Feature::Battery) {
        let profile = bluevia_opo::NoiseProfile::for_name(connection.device_name());
        let mut machine = opo::OpoMachine::with_noise_profile(limit, profile);
        let capabilities = runner::Machine::capabilities(&machine).unwrap_or_default();
        let mut link = opo::open_link(&services, &cx).await?;
        shared.update(|state| {
            state.driver = Some(OpoDriver.name());
            state.capabilities = capabilities;
            state.connection = Link::Open;
        });
        return runner::serve(
            &mut link,
            &mut machine,
            jobs,
            &**timer,
            limit,
            &mut notices(shared, timer),
        )
        .await;
    }
    if BATTERY_SERVICE.offers(&services, Feature::Battery) {
        shared.update(|state| {
            state.driver = Some(BATTERY_SERVICE.name());
            state.capabilities.features = vec![Feature::Battery];
            state.connection = Link::Open;
        });
        while let Some(job) = jobs.next().await {
            let result = match job.query {
                Query::Battery => BATTERY_SERVICE
                    .battery(&services, &cx)
                    .await
                    .map(Answer::Battery),
                _ => Err(Error::new(
                    ErrorKind::Unsupported,
                    "the standard Battery Service offers only the battery level",
                )),
            };
            (job.respond)(result);
        }
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::Unsupported,
        "no supported protocol: neither the OPO service nor the standard Battery Service \
         (180f) is present",
    ))
}

/// A paired Classic device uses a vendor RFCOMM session or cached OS readings.
/// `limit` bounds each operation and reply.
pub fn open_classic(
    adapter: Arc<dyn ClassicAdapter>,
    address: String,
    timer: Arc<dyn Timer>,
    limit: Duration,
) -> (DeviceHandle, Driving) {
    let (handle, mut jobs) = DeviceHandle::new(timer.clone());
    let shared = handle.shared.clone();
    let driving = Box::pin(async move {
        let cx = Context {
            timer: &*timer,
            limit,
            allow_writes: true,
        };
        let (driver, mut link) = match classic::open(&*adapter, &address, None, &cx).await {
            Ok(classic::Opened::Headset { soundcore }) => {
                let result = crate::drivers::headset::serve(
                    &*adapter, &address, &cx, &mut jobs, &shared, soundcore,
                )
                .await;
                jobs.close();
                finish(&shared, result, Ok(()));
                refuse_all(&mut jobs, closed).await;
                return;
            }
            Ok(classic::Opened::Rfcomm(driver, link)) => (driver, link),
            Err(error) => {
                jobs.close();
                finish(&shared, Err(error), Ok(()));
                refuse_all(&mut jobs, closed).await;
                return;
            }
        };
        let mut machine = driver.machine(limit);
        let features = machine
            .capabilities()
            .map_or_else(|| classic_features(driver), |caps| caps.features);
        shared.update(|state| {
            state.driver = Some(driver.name());
            state.capabilities.features = features;
            state.battery_needs_polling = driver.battery_needs_polling();
            state.connection = Link::Open;
        });
        let result = runner::serve(
            link.as_mut(),
            machine.as_mut(),
            &mut jobs,
            &*timer,
            limit,
            &mut notices(&shared, &timer),
        )
        .await;
        jobs.close();
        let cleanup = bounded(&*timer, limit, "RFCOMM close", link.close()).await;
        finish(&shared, result, cleanup);
        refuse_all(&mut jobs, closed).await;
    });
    (handle, driving)
}

fn classic_features(driver: &dyn ClassicDriver) -> Vec<Feature> {
    Feature::ALL
        .into_iter()
        .filter(|f| driver.offers(*f))
        .collect()
}
