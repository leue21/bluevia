//! X08 uses the single headset level cached by macOS, without an RFCOMM session.

use crate::Context;
use crate::feature::{BatteryComponent, BatteryStatus, Feature, Protocol};
use crate::runner::{Answer, Job, Query};
use crate::state::{Connection, Shared};
use crate::time::bounded;
use bluevia_core::classic::{ClassicAdapter, ClassicDevice};
use bluevia_core::{Error, ErrorKind, Result};
use futures_channel::mpsc;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use std::time::Duration;

pub(crate) const DRIVER: &str = "x08";

// The X08 has a generic serial port, which does not establish a vendor protocol.
// Its name only opts it into local OS reads. Never send commands based on it.
pub(crate) fn matches_device(device: &ClassicDevice) -> bool {
    device.name.as_deref() == Some("X08")
}

pub(crate) async fn matches_address(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
) -> Result<bool> {
    let paired = crate::discovery::paired(adapter, cx.timer, cx.limit).await?;
    Ok(paired
        .iter()
        .any(|d| d.address.eq_ignore_ascii_case(address) && matches_device(d)))
}

pub(crate) async fn headset_battery(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
) -> Result<BatteryStatus> {
    let level = bounded(
        cx.timer,
        cx.limit,
        "read headset battery",
        adapter.headset_battery(address),
    )
    .await?;
    Ok(BatteryStatus {
        protocol: Protocol::HeadsetBattery,
        components: vec![BatteryComponent {
            id: None,
            name: None,
            percent: level.unwrap_or_default(),
            known: level.is_some(),
            charging: None,
        }],
        raw: vec![],
    })
}

pub(crate) fn unsupported() -> Error {
    Error::new(ErrorKind::Unsupported, "X08 supports only battery readings")
}

pub(crate) async fn serve(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
    jobs: &mut mpsc::UnboundedReceiver<Job>,
    shared: &Shared,
) -> Result<()> {
    shared.update(|state| {
        state.driver = Some(DRIVER);
        state.capabilities.model = Some("X08".into());
        state.capabilities.features = vec![Feature::Battery];
        state.connection = Connection::Open;
    });
    loop {
        let refresh = cx
            .timer
            .sleep_until(cx.timer.now() + Duration::from_secs(5));
        match select(jobs.next(), refresh).await {
            Either::Left((None, _)) => return Ok(()),
            Either::Left((Some(job), _)) => {
                if !matches!(job.query, Query::Battery) {
                    (job.respond)(Err(unsupported()));
                    continue;
                }
                let result = headset_battery(adapter, address, cx).await;
                let disconnected = matches!(&result, Err(e) if e.kind == ErrorKind::Disconnected);
                (job.respond)(result.map(Answer::Battery));
                if disconnected {
                    return Err(Error::new(ErrorKind::Disconnected, "X08 disconnected"));
                }
            }
            Either::Right(_) => {
                let level = headset_battery(adapter, address, cx).await?;
                if shared
                    .snapshot()
                    .battery
                    .is_none_or(|old| old.value != level)
                {
                    shared.update(|state| {
                        state.apply_answer(&Answer::Battery(level), cx.timer.now())
                    });
                }
            }
        }
    }
}
