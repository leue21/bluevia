//! Notification streaming. Events are handed to a sink as they arrive.

use crate::args::{Session, Source, Target};
use crate::commands::{bounded, connect, select};
use crate::render::short_uuid;
use bluevia_core::*;
use futures_util::StreamExt;
use std::{
    future::Future,
    io,
    pin::{Pin, pin},
    time::{Duration, SystemTime},
};
use tokio::time::{Instant, sleep_until};

pub enum WatchEvent<'a> {
    Start {
        device: &'a Advertisement,
        target: Target,
        properties: Properties,
    },
    Notification {
        timestamp: SystemTime,
        elapsed: Duration,
        value: &'a [u8],
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    Interrupted,
    Duration,
    StreamEnded,
    Failed,
}

impl EndReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Interrupted => "interrupted",
            Self::Duration => "duration",
            Self::StreamEnded => "stream_ended",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug)]
pub struct WatchSummary {
    pub reason: EndReason,
    pub notifications: usize,
    pub error: Option<Error>,
    /// Writing to stdout failed, e.g. a closed pipe. Watching stops; cleanup still runs.
    pub output_error: Option<io::Error>,
    pub cleanup_error: Option<Error>,
}

impl WatchSummary {
    fn new(reason: EndReason) -> Self {
        Self {
            reason,
            notifications: 0,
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
        self.reason != EndReason::Failed && self.output_error.is_none()
    }
}

pub type Sink<'s> = dyn FnMut(WatchEvent<'_>) -> io::Result<()> + 's;

/// Connects, subscribes and streams until `interrupt` resolves, `duration` elapses after
/// subscribing, or the stream ends. Disconnect is attempted whenever a connection was made;
/// it is not interruptible but is bounded by `session.timeout`.
pub async fn watch(
    source: &Source,
    id: &DeviceId,
    target: Target,
    session: Session,
    duration: Option<Duration>,
    interrupt: impl Future<Output = ()>,
    sink: &mut Sink<'_>,
) -> WatchSummary {
    let mut interrupt = pin!(interrupt);
    let mut connected = match race(interrupt.as_mut(), connect(source, id, session)).await {
        None => return WatchSummary::new(EndReason::Interrupted),
        Some(Err(error)) => return WatchSummary::failed(error),
        Some(Ok(connected)) => connected,
    };
    let mut summary = subscribed(
        connected.connection.as_ref(),
        &connected.advertisement,
        target,
        session.timeout,
        duration,
        interrupt.as_mut(),
        sink,
    )
    .await;
    summary.cleanup_error = connected.disconnect(session.timeout).await.err();
    summary
}

async fn subscribed(
    connection: &dyn Connection,
    device: &Advertisement,
    target: Target,
    limit: Duration,
    duration: Option<Duration>,
    mut interrupt: Pin<&mut impl Future<Output = ()>>,
    sink: &mut Sink<'_>,
) -> WatchSummary {
    let discovery = bounded(limit, "service discovery", connection.services());
    let services = match race(interrupt.as_mut(), discovery).await {
        None => return WatchSummary::new(EndReason::Interrupted),
        Some(Err(error)) => return WatchSummary::failed(error),
        Some(Ok(services)) => services,
    };
    let characteristic = match select(&services, target) {
        Ok(characteristic) => characteristic,
        Err(error) => return WatchSummary::failed(error),
    };
    let properties = characteristic.properties();
    if !properties.notify && !properties.indicate {
        return WatchSummary::failed(Error::new(
            ErrorKind::Unsupported,
            format!(
                "characteristic {} supports neither notify nor indicate",
                short_uuid(target.characteristic)
            ),
        ));
    }
    let subscription = bounded(limit, "subscribe", characteristic.subscribe());
    let mut stream = match race(interrupt.as_mut(), subscription).await {
        None => return WatchSummary::new(EndReason::Interrupted),
        Some(Err(error)) => return WatchSummary::failed(error),
        Some(Ok(stream)) => stream,
    };
    let start = WatchEvent::Start {
        device,
        target,
        properties,
    };
    if let Err(error) = sink(start) {
        return WatchSummary {
            output_error: Some(error),
            ..WatchSummary::new(EndReason::Failed)
        };
    }
    // Dropping the stream on return unsubscribes before the caller disconnects.
    stream_notifications(&mut stream, duration, interrupt, sink).await
}

pub async fn stream_notifications(
    stream: &mut Events<'_, Vec<u8>>,
    duration: Option<Duration>,
    mut interrupt: Pin<&mut impl Future<Output = ()>>,
    sink: &mut Sink<'_>,
) -> WatchSummary {
    let started = Instant::now();
    let expiry = async {
        match duration {
            Some(duration) => sleep_until(started + duration).await,
            None => std::future::pending().await,
        }
    };
    let mut expiry = pin!(expiry);
    let mut summary = WatchSummary::new(EndReason::StreamEnded);
    loop {
        tokio::select! {
            biased;
            () = interrupt.as_mut() => {
                summary.reason = EndReason::Interrupted;
                return summary;
            }
            () = expiry.as_mut() => {
                summary.reason = EndReason::Duration;
                return summary;
            }
            item = stream.next() => match item {
                None => return summary,
                Some(Err(error)) => {
                    summary.reason = EndReason::Failed;
                    summary.error = Some(error);
                    return summary;
                }
                Some(Ok(value)) => {
                    summary.notifications += 1;
                    let event = WatchEvent::Notification {
                        timestamp: SystemTime::now(),
                        elapsed: started.elapsed(),
                        value: &value,
                    };
                    if let Err(error) = sink(event) {
                        summary.reason = EndReason::Failed;
                        summary.output_error = Some(error);
                        return summary;
                    }
                }
            }
        }
    }
}

/// Runs `future` unless `interrupt` resolves first.
pub async fn race<T>(
    interrupt: Pin<&mut impl Future<Output = ()>>,
    future: impl Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        () = interrupt => None,
        value = future => Some(value),
    }
}
