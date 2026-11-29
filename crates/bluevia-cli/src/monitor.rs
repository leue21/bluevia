//! Live device state: opens a device handle, reads battery and noise once, then hands
//! every state change to a sink until interrupted, the duration ends or the link closes.

use crate::args::{Session, Source};
use crate::commands::{KeepAlive, connect, is_classic_target};
use crate::timer::TokioTimer;
use crate::watch::EndReason;
use bluevia_core::*;
use bluevia_device::state::Connection as Link;
use bluevia_device::{DeviceHandle, DeviceState, Driving};
use std::future::Future;
use std::io;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, sleep_until, timeout};

pub enum MonitorEvent<'a> {
    Start {
        device: &'a str,
    },
    State {
        elapsed: Duration,
        state: &'a DeviceState,
    },
    /// A read that did not succeed, such as a feature the device does not offer.
    Note {
        elapsed: Duration,
        message: &'a str,
    },
}

#[derive(Debug)]
pub struct MonitorSummary {
    pub reason: EndReason,
    pub error: Option<Error>,
    pub output_error: Option<io::Error>,
    /// The link ended with an error while closing on request.
    pub cleanup_error: Option<String>,
}

impl MonitorSummary {
    fn new(reason: EndReason) -> Self {
        Self {
            reason,
            error: None,
            output_error: None,
            cleanup_error: None,
        }
    }

    fn failed(error: Error) -> Self {
        Self {
            error: Some(error),
            ..Self::new(EndReason::Failed)
        }
    }

    pub fn succeeded(&self) -> bool {
        self.error.is_none() && self.output_error.is_none()
    }
}

pub type Sink<'a> = dyn FnMut(MonitorEvent<'_>) -> io::Result<()> + 'a;

/// The opened device: its handle, driver future, a label for output and what must stay
/// alive while the driver runs.
struct Opened {
    handle: DeviceHandle,
    driving: Driving,
    label: String,
    _keep: Option<KeepAlive>,
}

async fn open(
    source: &Source,
    id: &DeviceId,
    session: Session,
    timer: Arc<TokioTimer>,
) -> Result<Opened> {
    if is_classic_target(source, id) {
        return open_classic(id, session, timer).await;
    }
    let connected = connect(source, id, session).await?;
    let (connection, advertisement, keep) = connected.into_parts();
    let (handle, driving) = bluevia_device::open_gatt(connection, timer, session.timeout);
    Ok(Opened {
        handle,
        driving,
        label: advertisement.id.0,
        _keep: Some(keep),
    })
}

#[cfg(all(feature = "native", target_os = "macos"))]
async fn open_classic(id: &DeviceId, session: Session, timer: Arc<TokioTimer>) -> Result<Opened> {
    let adapter = Arc::new(bluevia_iobluetooth::IoBluetoothAdapter);
    let device = crate::commands::paired_device(adapter.as_ref(), id, session.timeout).await?;
    let label = match &device.name {
        Some(name) => format!("{} ({name})", device.address),
        None => device.address.clone(),
    };
    let (handle, driving) =
        bluevia_device::open_classic(adapter, device.address, timer, session.timeout);
    Ok(Opened {
        handle,
        driving,
        label,
        _keep: None,
    })
}

#[cfg(not(all(feature = "native", target_os = "macos")))]
async fn open_classic(_: &DeviceId, _: Session, _: Arc<TokioTimer>) -> Result<Opened> {
    unreachable!("Classic targets exist only on macOS with the native backend")
}

/// Whether two states show the same values, ignoring when each value arrived.
fn same_values(a: &DeviceState, b: &DeviceState) -> bool {
    fn untimed(state: &DeviceState) -> DeviceState {
        let mut state = state.clone();
        for at in [
            state.battery.as_mut().map(|v| &mut v.at),
            state.noise.as_mut().map(|v| &mut v.at),
            state.gestures.as_mut().map(|v| &mut v.at),
        ]
        .into_iter()
        .flatten()
        {
            *at = Duration::ZERO;
        }
        state
    }
    untimed(a) == untimed(b)
}

/// Why a read did not succeed, for a note.
fn note(feature: &str, error: &Error) -> String {
    match error.kind {
        ErrorKind::Unsupported => format!("{feature}: not offered ({})", error.context),
        _ => format!("{feature}: {error}"),
    }
}

pub async fn monitor(
    source: &Source,
    id: &DeviceId,
    session: Session,
    duration: Option<Duration>,
    interrupt: impl Future<Output = ()>,
    sink: &mut Sink<'_>,
) -> MonitorSummary {
    let mut interrupt = pin!(interrupt);
    let started = Instant::now();
    let timer = Arc::new(TokioTimer::new());
    let opened = tokio::select! {
        () = interrupt.as_mut() => return MonitorSummary::new(EndReason::Interrupted),
        opened = open(source, id, session, timer) => opened,
    };
    let Opened {
        handle,
        driving,
        label,
        _keep,
    } = match opened {
        Ok(opened) => opened,
        Err(error) => return MonitorSummary::failed(error),
    };
    let mut changes = handle.subscribe();
    let driver = tokio::spawn(driving);
    let mut summary = MonitorSummary::new(EndReason::StreamEnded);
    let mut emit = |event: MonitorEvent<'_>, summary: &mut MonitorSummary| {
        if summary.output_error.is_none()
            && let Err(error) = sink(event)
        {
            summary.output_error = Some(error);
        }
    };
    emit(MonitorEvent::Start { device: &label }, &mut summary);
    let initial = handle.state();
    emit(
        MonitorEvent::State {
            elapsed: started.elapsed(),
            state: &initial,
        },
        &mut summary,
    );

    // The same read-only queries as `battery` and `anc` without a mode.
    let reads = {
        let handle = handle.clone();
        tokio::spawn(async move {
            let battery = handle.battery().await.err();
            let noise = handle.noise(None).await.err();
            (battery, noise)
        })
    };
    let mut reads = pin!(reads);
    let mut reads_done = false;
    let deadline = duration.map(|d| started + d);
    let mut last: Option<DeviceState> = Some(initial);
    loop {
        if summary.output_error.is_some() {
            summary.reason = EndReason::Failed;
            break;
        }
        tokio::select! {
            changed = changes.changed() => match changed {
                // Updates that leave the visible state as it was are not repeated, such as
                // a report the device sends twice in a row (Nord Buds 4 do).
                Some(state) if last.as_ref().is_some_and(|last| same_values(last, &state)) => {}
                Some(state) => {
                    emit(MonitorEvent::State { elapsed: started.elapsed(), state: &state }, &mut summary);
                    last = Some(state);
                }
                None => {
                    summary.reason = EndReason::StreamEnded;
                    break;
                }
            },
            joined = &mut reads, if !reads_done => {
                reads_done = true;
                if let Ok((battery, noise)) = joined {
                    for (feature, error) in [("battery", battery), ("noise", noise)] {
                        if let Some(error) = error {
                            let message = note(feature, &error);
                            emit(MonitorEvent::Note { elapsed: started.elapsed(), message: &message }, &mut summary);
                        }
                    }
                }
            }
            () = interrupt.as_mut() => {
                summary.reason = EndReason::Interrupted;
                break;
            }
            () = async { sleep_until(deadline.unwrap_or(started)).await }, if deadline.is_some() => {
                summary.reason = EndReason::Duration;
                break;
            }
        }
    }

    handle.close();
    // Closing waits for a running request, then for the link to close.
    let _ = timeout(session.timeout * 3, driver).await;
    let closed = handle.state();
    if last.as_ref() != Some(&closed) {
        emit(
            MonitorEvent::State {
                elapsed: started.elapsed(),
                state: &closed,
            },
            &mut summary,
        );
    }
    if let Link::Closed {
        reason: Some(reason),
    } = closed.connection
    {
        if summary.reason == EndReason::StreamEnded {
            summary.reason = EndReason::Failed;
            summary.error = Some(Error::new(ErrorKind::Disconnected, reason));
        } else {
            summary.cleanup_error = Some(reason);
        }
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluevia_device::feature::ReportedMode;
    use bluevia_device::{Observed, Origin};

    fn with_noise(raw: u8, at_ms: u64) -> DeviceState {
        DeviceState {
            noise: Some(Observed {
                value: ReportedMode::from_opo(raw),
                origin: Origin::Report,
                at: Duration::from_millis(at_ms),
            }),
            ..DeviceState::default()
        }
    }

    #[test]
    fn a_repeated_report_is_the_same_state_but_a_new_mode_is_not() {
        // Nord Buds 4 send each noise push twice, about a millisecond apart.
        assert!(same_values(
            &with_noise(0x04, 33758),
            &with_noise(0x04, 33760)
        ));
        assert!(!same_values(
            &with_noise(0x04, 33758),
            &with_noise(0x10, 38733)
        ));
    }
}
