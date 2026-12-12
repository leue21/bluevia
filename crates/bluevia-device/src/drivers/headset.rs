//! Read-only fallback for standard Classic audio services, without an RFCOMM session.

use crate::Context;
use crate::feature::{BatteryComponent, BatteryStatus, Feature, Protocol};
use crate::runner::{Answer, Job, Query};
use crate::state::{Connection, Shared};
use crate::time::bounded;
use bluevia_core::classic::{ClassicAdapter, HeadsetLevels};
use bluevia_core::{Error, ErrorKind, Result};
use futures_channel::mpsc;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use std::time::Duration;

pub(crate) const DRIVER: &str = "headset";

// Bluetooth SIG service classes for audio sinks, hands-free units and headsets.
// Exclude audio sources and gateways (e.g. phones).
pub(crate) fn services() -> [bluevia_core::Uuid; 4] {
    [0x110b_u128, 0x111e, 0x1108, 0x1131].map(|short| {
        bluevia_core::Uuid::from_u128((short << 96) | 0x0000_0000_0000_1000_8000_0080_5f9b_34fb)
    })
}

pub(crate) async fn headset_battery(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
) -> Result<BatteryStatus> {
    let levels = bounded(
        cx.timer,
        cx.limit,
        "read headset battery",
        adapter.headset_levels(address),
    )
    .await?;
    Ok(status(levels))
}

fn status(levels: HeadsetLevels) -> BatteryStatus {
    let mut components = Vec::new();
    let mut add = |name, level: Option<u8>| {
        components.push(BatteryComponent {
            id: None,
            name,
            percent: level.unwrap_or_default(),
            known: level.is_some(),
            charging: None,
        });
    };
    if levels.left.is_none() && levels.right.is_none() {
        add(None, levels.single);
    } else {
        if levels.left.is_some() {
            add(Some("left"), levels.left);
        }
        if levels.right.is_some() {
            add(Some("right"), levels.right);
        }
    }
    if levels.case.is_some() {
        add(Some("case"), levels.case);
    }
    BatteryStatus {
        protocol: Protocol::HeadsetBattery,
        components,
        raw: vec![],
    }
}

pub(crate) fn unsupported() -> Error {
    Error::new(
        ErrorKind::Unsupported,
        "generic headsets support only cached battery readings",
    )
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
                    return Err(Error::new(ErrorKind::Disconnected, "headset disconnected"));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_buds_replace_the_combined_level_and_case_is_separate() {
        let levels = HeadsetLevels {
            single: Some(88),
            left: Some(84),
            right: Some(93),
            case: Some(21),
        };
        assert_eq!(levels.summary(), Some(84));
        let battery = status(levels);
        let parts: Vec<_> = battery
            .components
            .iter()
            .map(|c| (c.name, c.percent))
            .collect();
        assert_eq!(
            parts,
            [(Some("left"), 84), (Some("right"), 93), (Some("case"), 21)]
        );
        assert!(
            battery
                .components
                .iter()
                .all(|c| c.known && c.charging.is_none())
        );
    }

    #[test]
    fn partial_readings_do_not_invent_a_second_bud_or_use_case_as_headset_level() {
        let levels = HeadsetLevels {
            right: Some(35),
            ..Default::default()
        };
        assert_eq!(levels.summary(), Some(35));
        let battery = status(levels);
        assert_eq!(battery.components.len(), 1);
        assert_eq!(battery.components[0].name, Some("right"));
        let case_only = HeadsetLevels {
            case: Some(90),
            ..Default::default()
        };
        assert_eq!(case_only.summary(), None);
        let battery = status(case_only);
        assert!(!battery.components[0].known);
        assert_eq!(battery.components[1].name, Some("case"));
    }
}
