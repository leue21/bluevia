//! Time without a runtime: callers provide a [`Timer`] (the CLI uses Tokio's).

use bluevia_core::{Error, ErrorKind, Result};
use futures_util::future::{Either, select};
use std::{future::Future, pin::Pin, pin::pin, time::Duration};

pub trait Timer: Send + Sync {
    /// Time elapsed since the timer's own start.
    fn now(&self) -> Duration;

    /// Completes once `now()` reaches `at`.
    fn sleep_until(&self, at: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

/// Runs `future` unless `limit` passes first.
pub async fn bounded<T>(
    timer: &dyn Timer,
    limit: Duration,
    operation: &str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    let deadline = timer.sleep_until(timer.now() + limit);
    match select(pin!(future), deadline).await {
        Either::Left((result, _)) => result,
        Either::Right(((), _)) => Err(Error::new(
            ErrorKind::Timeout,
            format!("{operation} exceeded {}", format_duration(limit)),
        )),
    }
}

/// `5s`, `1500ms`, `5m` or `2h`: the largest unit that divides `duration` exactly.
pub fn format_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if !millis.is_multiple_of(1000) {
        return format!("{millis}ms");
    }
    let seconds = millis / 1000;
    if seconds >= 3600 && seconds.is_multiple_of(3600) {
        format!("{}h", seconds / 3600)
    } else if seconds >= 60 && seconds.is_multiple_of(60) {
        format!("{}m", seconds / 60)
    } else {
        format!("{seconds}s")
    }
}

/// [`Timer`] on Tokio's clock, which also follows Tokio's paused test time.
#[cfg(feature = "tokio")]
pub struct TokioTimer {
    start: tokio::time::Instant,
}

#[cfg(feature = "tokio")]
impl TokioTimer {
    pub fn new() -> Self {
        Self {
            start: tokio::time::Instant::now(),
        }
    }
}

#[cfg(feature = "tokio")]
impl Default for TokioTimer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "tokio")]
impl Timer for TokioTimer {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep_until(&self, at: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(tokio::time::sleep_until(self.start + at))
    }
}
