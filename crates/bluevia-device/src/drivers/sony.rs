//! Sony headphones and earbuds over their RFCOMM protocol (see `bluevia_sony`).

use crate::Context;
use crate::classic::ClassicDriver;
use crate::feature::{
    BatteryComponent, BatteryStatus, Capabilities, Feature, NoiseMode, NoiseStatus, Protocol,
    Report, ReportedMode,
};
use crate::runner::{self, Answer, Machine, Query, Step};
use crate::time::format_duration;
use bluevia_core::link::ByteLink;
use bluevia_core::*;
use bluevia_sony::message;
use bluevia_sony::session::{
    Action, DeviceInfo, Report as SonyReport, Request, Response, Session, SessionError,
};
use std::time::Duration;

pub struct SonyDriver;

impl ClassicDriver for SonyDriver {
    fn name(&self) -> &'static str {
        "sony"
    }

    /// Table set 2's service first, as Sony's app tries it.
    fn services(&self) -> Vec<Uuid> {
        vec![
            Uuid::from_u128(bluevia_sony::SERVICE_SET_2),
            Uuid::from_u128(bluevia_sony::SERVICE_SET_1),
        ]
    }

    fn offers(&self, feature: Feature) -> bool {
        matches!(feature, Feature::Battery | Feature::Noise)
    }

    fn machine(&self, limit: Duration) -> Box<dyn Machine> {
        Box::new(SonyMachine::new(limit))
    }

    fn battery<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        Box::pin(async move {
            match exchange(link, Query::Battery, cx).await? {
                Answer::Battery(status) => Ok(status),
                _ => Err(unexpected("battery")),
            }
        })
    }

    fn noise<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        requested: Option<NoiseMode>,
        cx: &'a Context<'a>,
    ) -> Operation<'a, NoiseStatus> {
        Box::pin(async move {
            match exchange(link, Query::Noise(requested), cx).await? {
                Answer::Noise(status) => Ok(status),
                _ => Err(unexpected("noise")),
            }
        })
    }
}

fn unexpected(what: &str) -> Error {
    Error::new(
        ErrorKind::Backend,
        format!("Sony session returned a response other than {what}"),
    )
}

/// Connects a fresh session on `link` and runs one query.
async fn exchange(link: &mut dyn ByteLink, query: Query, cx: &Context<'_>) -> Result<Answer> {
    let mut machine = SonyMachine::new(cx.limit);
    // One-shot calls have no state to update, so reports are dropped.
    runner::run(link, &mut machine, query, cx.timer, cx.limit, &mut |_| {}).await
}

/// A Sony session seen through brand-neutral queries.
pub struct SonyMachine {
    session: Session,
    limit: Duration,
    query: Option<Query>,
}

impl SonyMachine {
    /// `limit` bounds each reply wait once its message is acknowledged.
    pub fn new(limit: Duration) -> Self {
        Self {
            session: Session::new(limit),
            limit,
            query: None,
        }
    }

    /// What the device said about itself, once connected.
    pub fn info(&self) -> Option<&DeviceInfo> {
        self.session.info()
    }

    fn steps(&mut self, actions: Vec<Action>) -> Vec<Step> {
        actions
            .into_iter()
            .map(|action| match action {
                Action::Send(bytes) => Step::Send(bytes),
                Action::WakeAt(at) => Step::WakeAt(at),
                Action::Report(SonyReport::Battery { levels, raw }) => {
                    Step::Report(Report::Battery(battery_status(&levels, raw)))
                }
                Action::Report(SonyReport::Noise(state)) => {
                    Step::Report(Report::Noise(ReportedMode::from_sony(&state)))
                }
                Action::Done(result) => {
                    let query = self.query.take();
                    Step::Done(
                        result
                            .map_err(|error| to_error(error, self.limit))
                            .and_then(|response| answer(query, response)),
                    )
                }
            })
            .collect()
    }
}

impl Machine for SonyMachine {
    fn request(&mut self, query: Query, now: Duration) -> Vec<Step> {
        let request = match query {
            Query::Battery => Request::Battery,
            Query::Noise(None) => Request::ReadNoise,
            Query::Noise(Some(mode)) => Request::SetNoise(mode.to_sony()),
            Query::Equalizer(_) => {
                return vec![Step::Done(Err(Error::new(
                    ErrorKind::Unsupported,
                    "the Sony driver has no equalizer controls",
                )))];
            }
            Query::Gestures => {
                return vec![Step::Done(Err(Error::new(
                    ErrorKind::Unsupported,
                    "the Sony driver has no gestures",
                )))];
            }
        };
        self.query = Some(query);
        let actions = self.session.request(request, now);
        self.steps(actions)
    }

    fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Step> {
        let actions = self.session.on_bytes(bytes, now);
        self.steps(actions)
    }

    fn on_time(&mut self, now: Duration) -> Vec<Step> {
        let actions = self.session.on_time(now);
        self.steps(actions)
    }

    /// From the support-function list: battery when a battery type is listed, noise
    /// control when a readable noise type is.
    fn capabilities(&self) -> Option<Capabilities> {
        let info = self.session.info()?;
        let set = info.protocol.set;
        let mut features = Vec::new();
        if !message::battery_types(set, &info.functions).is_empty() {
            features.push(Feature::Battery);
        }
        if message::noise_type(set, &info.functions).is_some() {
            features.push(Feature::Noise);
        }
        Some(Capabilities {
            features,
            model: info.model.clone(),
            firmware: info.firmware.clone(),
        })
    }
}

fn answer(query: Option<Query>, response: Response) -> Result<Answer> {
    Ok(match response {
        Response::Battery { levels, raw } => Answer::Battery(battery_status(&levels, raw.concat())),
        Response::Noise(state) => Answer::Noise(NoiseStatus {
            protocol: Protocol::Sony,
            requested: None,
            previous: None,
            mode: ReportedMode::from_sony(&state),
            changed: false,
        }),
        Response::NoiseSet {
            previous,
            current,
            changed,
        } => Answer::Noise(NoiseStatus {
            protocol: Protocol::Sony,
            requested: match query {
                Some(Query::Noise(requested)) => requested,
                _ => return Err(unexpected("the requested noise mode")),
            },
            previous: Some(ReportedMode::from_sony(&previous)),
            mode: ReportedMode::from_sony(&current),
            changed,
        }),
        Response::Info(_) => return Err(unexpected("a feature")),
    })
}

fn battery_status(levels: &[bluevia_sony::BatteryLevel], raw: Vec<u8>) -> BatteryStatus {
    BatteryStatus {
        protocol: Protocol::Sony,
        components: levels
            .iter()
            .map(|level| BatteryComponent {
                id: None,
                name: Some(level.component.name()),
                percent: level.percent,
                charging: Some(level.charging),
                known: true,
            })
            .collect(),
        raw,
    }
}

fn to_error(error: SessionError, limit: Duration) -> Error {
    let kind = match &error {
        SessionError::NotAcknowledged { .. } => ErrorKind::Timeout,
        SessionError::Timeout { what } => {
            return Error::new(
                ErrorKind::Timeout,
                format!("no {what} reply within {}", format_duration(limit)),
            );
        }
        SessionError::Unsupported { .. } => ErrorKind::Unsupported,
        SessionError::Busy => ErrorKind::Busy,
        SessionError::Invalid { .. } | SessionError::NotApplied { .. } => ErrorKind::Backend,
    };
    Error::new(kind, error.to_string())
}
