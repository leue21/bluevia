//! Cached Classic audio levels, with an optional Soundcore control channel.

use super::soundcore;
use crate::Context;
use crate::feature::{BatteryComponent, BatteryStatus, Feature, Protocol, Report};
use crate::runner::{Answer, Job, Query};
use crate::state::{Connection, Shared};
use crate::time::bounded;
use bluevia_core::classic::{ClassicAdapter, HeadsetLevels};
use bluevia_core::{Error, ErrorKind, Result};
use futures_channel::mpsc;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use std::future::pending;
use std::pin::pin;
use std::time::Duration;

/// How often the level macOS caches is looked up.
const REFRESH: Duration = Duration::from_secs(5);
/// The pause before a lost or refused Soundcore channel is opened again. It doubles up to
/// the maximum, and starts over after a channel that lasted that long.
const REOPEN: Duration = Duration::from_secs(3);
const REOPEN_MAX: Duration = Duration::from_secs(60);

/// When to open the Soundcore channel again.
struct Reopening {
    at: Option<Duration>,
    pause: Duration,
    /// When the current or last channel was opened.
    opened: Option<Duration>,
}

impl Reopening {
    fn new() -> Self {
        Self {
            at: None,
            pause: REOPEN,
            opened: None,
        }
    }

    /// Follows the channel after something may have changed it.
    fn track(&mut self, open: bool, now: Duration) {
        if open {
            self.at = None;
            self.opened.get_or_insert(now);
            return;
        }
        if let Some(opened) = self.opened.take()
            && now.saturating_sub(opened) >= REOPEN_MAX
        {
            self.pause = REOPEN;
        }
        self.at = Some(now + self.pause);
        self.pause = (self.pause * 2).min(REOPEN_MAX);
    }
}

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
        "this headset does not support the requested operation",
    )
}

pub(crate) async fn serve(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
    jobs: &mut mpsc::UnboundedReceiver<Job>,
    shared: &Shared,
    soundcore: Option<Feature>,
) -> Result<()> {
    shared.update(|state| {
        state.driver = Some(DRIVER);
        state.capabilities.features = vec![Feature::Battery];
        if let Some(feature) = soundcore {
            state.driver = Some(soundcore::DRIVER);
            state.capabilities.features.push(feature);
            // Models that take changes also take equalizer settings.
            if feature == Feature::Noise {
                state.capabilities.features.push(Feature::Equalizer);
            }
        }
        state.connection = Connection::Open;
    });
    let mut channel = None;
    let result = serve_jobs(
        adapter,
        address,
        cx,
        jobs,
        shared,
        soundcore.is_some(),
        &mut channel,
    )
    .await;
    let cleanup = match channel {
        Some(channel) => channel.close(cx).await,
        None => Ok(()),
    };
    result.and(cleanup)
}

/// Answers jobs until the stream ends or the headset disconnects. The Soundcore channel
/// opens with the first noise or equalizer request and stays open, so later requests are quick and
/// changes made on the headphones are noticed. Losing it does not end the device: the mode
/// is unknown until the channel is open again.
async fn serve_jobs(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
    jobs: &mut mpsc::UnboundedReceiver<Job>,
    shared: &Shared,
    has_channel: bool,
    channel: &mut Option<soundcore::Channel>,
) -> Result<()> {
    let mut refresh_at = cx.timer.now() + REFRESH;
    let mut reopening = Reopening::new();
    loop {
        let event = {
            let changed = async {
                match channel.as_mut() {
                    Some(channel) => channel.mode_changed().await,
                    None => pending().await,
                }
            };
            let wake_at = reopening.at.map_or(refresh_at, |at| at.min(refresh_at));
            let wake = cx.timer.sleep_until(wake_at);
            match select(jobs.next(), select(pin!(changed), wake)).await {
                Either::Left((None, _)) => return Ok(()),
                Either::Left((Some(job), _)) => Event::Job(job),
                Either::Right((Either::Left((result, _)), _)) => Event::ModeChanged(result),
                Either::Right((Either::Right(_), _)) if reopening.at == Some(wake_at) => {
                    Event::Reopen
                }
                Either::Right((Either::Right(_), _)) => Event::Refresh,
            }
        };
        match event {
            Event::Job(job) => match job.query {
                Query::Noise(_) | Query::Equalizer(_) if has_channel => {
                    let result = ask(adapter, address, job.query, cx, channel).await;
                    // A refused request says nothing about the channel.
                    if !matches!(&result, Err(error) if refused(error)) {
                        follow(channel, &mut reopening, shared, cx);
                    }
                    (job.respond)(result);
                }
                Query::Battery => {
                    let result = headset_battery(adapter, address, cx).await;
                    let gone = matches!(&result, Err(e) if e.kind == ErrorKind::Disconnected);
                    (job.respond)(result.map(Answer::Battery));
                    if gone {
                        return Err(Error::new(ErrorKind::Disconnected, "headset disconnected"));
                    }
                }
                _ => (job.respond)(Err(unsupported())),
            },
            Event::ModeChanged(Ok(())) => {
                if let Ok(Answer::Noise(status)) =
                    ask(adapter, address, Query::Noise(None), cx, channel).await
                {
                    shared.update(|state| {
                        state.apply_report(Report::Noise(status.mode), cx.timer.now())
                    });
                }
                follow(channel, &mut reopening, shared, cx);
            }
            Event::ModeChanged(Err(_)) => {
                discard(channel, cx).await;
                follow(channel, &mut reopening, shared, cx);
            }
            Event::Reopen => {
                let result = ask(adapter, address, Query::Noise(None), cx, channel).await;
                follow(channel, &mut reopening, shared, cx);
                if let Ok(answer) = result {
                    shared.update(|state| state.apply_answer(&answer, cx.timer.now()));
                }
            }
            Event::Refresh => {
                refresh_at = cx.timer.now() + REFRESH;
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

enum Event {
    Job(Job),
    /// The headphones reported a change, or the channel failed.
    ModeChanged(Result<()>),
    Refresh,
    Reopen,
}

/// Plans to reopen a channel that is gone. Until then the mode is unknown: the button on
/// the headphones may change it unnoticed.
fn follow(
    channel: &Option<soundcore::Channel>,
    reopening: &mut Reopening,
    shared: &Shared,
    cx: &Context<'_>,
) {
    reopening.track(channel.is_some(), cx.timer.now());
    if channel.is_none() && shared.snapshot().noise.is_some() {
        shared.update(|state| state.noise = None);
    }
}

/// The request itself was wrong; nothing was sent and the channel is as before.
fn refused(error: &Error) -> bool {
    matches!(error.kind, ErrorKind::Unsupported | ErrorKind::InvalidInput)
}

/// Runs a noise or equalizer query on the open channel, or on a new one. After any failure
/// the channel is given up, so a late reply cannot answer a later request.
async fn ask(
    adapter: &dyn ClassicAdapter,
    address: &str,
    query: Query,
    cx: &Context<'_>,
    channel: &mut Option<soundcore::Channel>,
) -> Result<Answer> {
    let reused = channel.is_some();
    let result = request(adapter, address, query, cx, channel).await;
    match result {
        // The held channel was already dead. Repeating a request is harmless: it reads the
        // state before changing it.
        Err(error) if reused && error.kind == ErrorKind::Disconnected => {
            discard(channel, cx).await;
            request(adapter, address, query, cx, channel).await
        }
        other => other,
    }
}

async fn request(
    adapter: &dyn ClassicAdapter,
    address: &str,
    query: Query,
    cx: &Context<'_>,
    channel: &mut Option<soundcore::Channel>,
) -> Result<Answer> {
    if channel.is_none() {
        let writes = matches!(query, Query::Noise(Some(_)) | Query::Equalizer(Some(_)));
        *channel = Some(soundcore::open(adapter, address, writes, cx).await?);
    }
    let open = channel.as_mut().expect("opened above");
    let result = match query {
        Query::Noise(requested) => open.noise(requested, cx).await.map(Answer::Noise),
        Query::Equalizer(target) => open.equalizer(target, cx).await.map(Answer::Equalizer),
        Query::Battery | Query::Gestures => return Err(unsupported()),
    };
    if matches!(&result, Err(error) if !refused(error)) {
        discard(channel, cx).await;
    }
    result
}

async fn discard(channel: &mut Option<soundcore::Channel>, cx: &Context<'_>) {
    if let Some(channel) = channel.take() {
        let _ = channel.close(cx).await;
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
