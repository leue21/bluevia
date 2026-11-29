//! Tap-gesture assignments through whichever driver serves them (see `bluevia_device`).

use crate::timer::TokioTimer;
use bluevia_core::*;
pub use bluevia_device::feature::GestureTable as GestureReport;
use bluevia_device::{Context, gestures};
use std::time::Duration;

/// Reads the gesture table; nothing is changed.
pub async fn read(connection: &dyn Connection, limit: Duration) -> Result<GestureReport> {
    let timer = TokioTimer::new();
    let cx = Context {
        timer: &timer,
        limit,
        allow_writes: true,
    };
    gestures(connection, &cx).await
}
