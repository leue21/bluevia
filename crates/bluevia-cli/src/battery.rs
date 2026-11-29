//! Battery levels through whichever driver serves them (see `bluevia_device`).

use crate::timer::TokioTimer;
use bluevia_core::*;
pub use bluevia_device::feature::{BatterySource as Protocol, BatteryStatus as BatteryReport};
use bluevia_device::{Context, battery};
use std::time::Duration;

/// `allow_writes` is false for recordings, which cannot answer protocol commands.
pub async fn query(
    connection: &dyn Connection,
    allow_writes: bool,
    limit: Duration,
) -> Result<BatteryReport> {
    let timer = TokioTimer::new();
    let cx = Context {
        timer: &timer,
        limit,
        allow_writes,
    };
    battery(connection, &cx).await
}
