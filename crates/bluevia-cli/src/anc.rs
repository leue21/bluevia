//! Noise control through whichever driver serves it (see `bluevia_device`).

use crate::timer::TokioTimer;
use bluevia_core::*;
use bluevia_device::feature::NoiseMode;
pub use bluevia_device::feature::{NoiseStatus as AncReport, ReportedMode as Reported};
use bluevia_device::{Context, noise};
use std::time::Duration;

/// Reads the noise mode, or sets `requested` and confirms it by reading it back.
pub async fn run(
    connection: &dyn Connection,
    requested: Option<NoiseMode>,
    limit: Duration,
) -> Result<AncReport> {
    let timer = TokioTimer::new();
    let cx = Context {
        timer: &timer,
        limit,
        allow_writes: true,
    };
    noise(connection, requested, &cx).await
}
