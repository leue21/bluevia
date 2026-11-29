//! Sony headphones and earbuds over their RFCOMM protocol (see `bluevia_sony`).

use crate::Context;
use crate::classic::ClassicDriver;
use crate::feature::{
    BatteryComponent, BatteryStatus, Feature, NoiseMode, NoiseStatus, Protocol, Report,
    ReportedMode,
};
use crate::runner::{self, Exchange, Step};
use crate::time::format_duration;
use bluevia_core::link::ByteLink;
use bluevia_core::*;
use bluevia_sony::session::{
    Action, Report as SonyReport, Request, Response, Session, SessionError,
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

    fn battery<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        Box::pin(async move {
            let Response::Battery { levels, raw } = exchange(link, Request::Battery, cx).await?
            else {
                return Err(unexpected("battery"));
            };
            Ok(battery_status(&levels, raw.concat()))
        })
    }

    fn noise<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        requested: Option<NoiseMode>,
        cx: &'a Context<'a>,
    ) -> Operation<'a, NoiseStatus> {
        Box::pin(async move {
            let request = match requested {
                Some(mode) => Request::SetNoise(mode.to_sony()),
                None => Request::ReadNoise,
            };
            match exchange(link, request, cx).await? {
                Response::Noise(state) => Ok(NoiseStatus {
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
                } => Ok(NoiseStatus {
                    protocol: Protocol::Sony,
                    requested,
                    previous: Some(ReportedMode::from_sony(&previous)),
                    mode: ReportedMode::from_sony(&current),
                    changed,
                }),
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

/// Connects a fresh session on `link` and runs one request.
async fn exchange(link: &mut dyn ByteLink, request: Request, cx: &Context<'_>) -> Result<Response> {
    let mut session = Session::new(cx.limit);
    let mut exchange = SonyExchange {
        session: &mut session,
        request,
    };
    // One-shot calls have no state to update, so reports are dropped.
    runner::run(link, &mut exchange, cx.timer, cx.limit, &mut |_| {})
        .await?
        .map_err(|error| to_error(error, cx.limit))
}

/// One Sony request on a session, for the shared runner.
pub struct SonyExchange<'s> {
    pub session: &'s mut Session,
    pub request: Request,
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
            })
            .collect(),
        raw,
    }
}

fn steps(actions: Vec<Action>) -> Vec<Step<std::result::Result<Response, SessionError>>> {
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
            Action::Done(result) => Step::Done(result),
        })
        .collect()
}

impl Exchange for SonyExchange<'_> {
    type Output = std::result::Result<Response, SessionError>;

    fn start(&mut self, now: Duration) -> Vec<Step<Self::Output>> {
        steps(self.session.request(self.request, now))
    }

    fn on_bytes(&mut self, bytes: &[u8], now: Duration) -> Vec<Step<Self::Output>> {
        steps(self.session.on_bytes(bytes, now))
    }

    fn on_time(&mut self, now: Duration) -> Vec<Step<Self::Output>> {
        steps(self.session.on_time(now))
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
