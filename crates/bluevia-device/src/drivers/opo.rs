//! OnePlus/OPPO earbuds over the OPO protocol, on a GATT characteristic pair.

use crate::feature::{
    BatteryComponent, BatteryStatus, Feature, GestureTable, NoiseMode, NoiseStatus, Protocol,
    Report, ReportedMode,
};
use crate::runner::{self, Answer, Machine, Query, Step};
use crate::time::{bounded, format_duration};
use crate::{Context, Driver};
use bluevia_core::link::{ByteLink, GattLink};
use bluevia_core::*;
use bluevia_opo as opo;
use bluevia_opo::session::{Action, Report as OpoReport, Request, Response, Session, SessionError};
use std::time::Duration;

pub struct OpoDriver;

const REPLAY_REFUSAL: &str =
    "the OPO protocol sends commands, which a replayed recording cannot answer";

impl Driver for OpoDriver {
    fn name(&self) -> &'static str {
        "opo"
    }

    fn offers(&self, services: &[Service<'_>], feature: Feature) -> bool {
        let service = Uuid::from_u128(opo::SERVICE);
        let present = services.iter().any(|s| s.uuid == service);
        present
            && matches!(
                feature,
                Feature::Battery | Feature::Noise | Feature::Gestures
            )
    }

    fn battery<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        Box::pin(async move {
            match exchange(services, Query::Battery, cx).await? {
                Answer::Battery(status) => Ok(status),
                _ => Err(unexpected("battery")),
            }
        })
    }

    fn noise<'a>(
        &'a self,
        services: &'a [Service<'a>],
        requested: Option<NoiseMode>,
        cx: &'a Context<'a>,
    ) -> Operation<'a, NoiseStatus> {
        Box::pin(async move {
            match exchange(services, Query::Noise(requested), cx).await? {
                Answer::Noise(status) => Ok(status),
                _ => Err(unexpected("noise")),
            }
        })
    }

    fn gestures<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, GestureTable> {
        Box::pin(async move {
            match exchange(services, Query::Gestures, cx).await? {
                Answer::Gestures(table) => Ok(table),
                _ => Err(unexpected("gestures")),
            }
        })
    }
}

/// The OPO protocol over the vendor's Classic Bluetooth serial service.
pub struct OpoClassicDriver;

impl crate::classic::ClassicDriver for OpoClassicDriver {
    fn name(&self) -> &'static str {
        "opo"
    }

    fn services(&self) -> Vec<Uuid> {
        vec![Uuid::from_u128(opo::SERVICE)]
    }

    fn offers(&self, feature: Feature) -> bool {
        matches!(
            feature,
            Feature::Battery | Feature::Noise | Feature::Gestures
        )
    }

    fn machine(&self, limit: Duration) -> Box<dyn Machine> {
        Box::new(OpoMachine::new(limit))
    }

    fn battery<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        Box::pin(async move {
            match exchange_link(link, Query::Battery, cx).await? {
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
            match exchange_link(link, Query::Noise(requested), cx).await? {
                Answer::Noise(status) => Ok(status),
                _ => Err(unexpected("noise")),
            }
        })
    }
}

fn unexpected(what: &str) -> Error {
    Error::new(
        ErrorKind::Backend,
        format!("OPO session returned a response other than {what}"),
    )
}

/// Opens a link over the OPO characteristics and runs one query on a fresh session.
async fn exchange(services: &[Service<'_>], query: Query, cx: &Context<'_>) -> Result<Answer> {
    if !cx.allow_writes {
        let refusal = match query {
            Query::Battery => {
                "the OPO battery query sends commands, which a replayed recording cannot answer"
            }
            _ => REPLAY_REFUSAL,
        };
        return Err(Error::new(ErrorKind::Unsupported, refusal));
    }
    let mut link = open_link(services, cx).await?;
    exchange_link(&mut link, query, cx).await
}

async fn exchange_link(link: &mut dyn ByteLink, query: Query, cx: &Context<'_>) -> Result<Answer> {
    if !cx.allow_writes {
        return Err(Error::new(ErrorKind::Unsupported, REPLAY_REFUSAL));
    }
    let mut machine = OpoMachine::new(cx.limit);
    // One-shot calls have no state to update, so reports are dropped.
    runner::run(link, &mut machine, query, cx.timer, cx.limit, &mut |_| {}).await
}

/// Subscribes to the OPO response characteristic and returns a link over the pair.
pub(crate) async fn open_link<'a>(
    services: &'a [Service<'a>],
    cx: &Context<'_>,
) -> Result<GattLink<'a>> {
    let service = Uuid::from_u128(opo::SERVICE);
    let command = crate::select_characteristic(services, service, Uuid::from_u128(opo::COMMAND))?;
    if !command.properties().write_without_response {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "OPO command characteristic does not support write without-response",
        ));
    }
    let response = crate::select_characteristic(services, service, Uuid::from_u128(opo::RESPONSE))?;
    bounded(
        cx.timer,
        cx.limit,
        "subscribe",
        GattLink::open(command, WriteMode::WithoutResponse, response),
    )
    .await
}

/// An OPO session seen through brand-neutral queries.
pub struct OpoMachine {
    session: Session,
    limit: Duration,
    /// The running query, to build its answer.
    query: Option<Query>,
}

impl OpoMachine {
    /// `limit` bounds each reply wait.
    pub fn new(limit: Duration) -> Self {
        Self {
            session: Session::new(limit),
            limit,
            query: None,
        }
    }

    fn steps(&mut self, actions: Vec<Action>) -> Vec<Step> {
        actions
            .into_iter()
            .map(|action| match action {
                Action::Send(bytes) => Step::Send(bytes),
                Action::WakeAt(at) => Step::WakeAt(at),
                Action::Report(OpoReport::Battery { levels, raw }) => {
                    Step::Report(Report::Battery(battery_status(&levels, raw)))
                }
                Action::Report(OpoReport::Noise { reported }) => {
                    Step::Report(Report::Noise(ReportedMode::from_opo(reported)))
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

impl Machine for OpoMachine {
    fn request(&mut self, query: Query, now: Duration) -> Vec<Step> {
        let request = match query {
            Query::Battery => Request::Battery,
            Query::Noise(None) => Request::ReadNoise,
            Query::Noise(Some(mode)) => Request::SetNoise(mode.to_opo()),
            Query::Gestures => Request::Gestures,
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
}

fn answer(query: Option<Query>, response: Response) -> Result<Answer> {
    Ok(match response {
        Response::Battery { levels, raw } => Answer::Battery(battery_status(&levels, raw)),
        Response::Noise { reported } => Answer::Noise(NoiseStatus {
            protocol: Protocol::Opo,
            requested: None,
            previous: None,
            mode: ReportedMode::from_opo(reported),
            changed: false,
        }),
        Response::NoiseSet {
            previous,
            current,
            changed,
        } => Answer::Noise(NoiseStatus {
            protocol: Protocol::Opo,
            requested: match query {
                Some(Query::Noise(requested)) => requested,
                _ => return Err(unexpected("the requested noise mode")),
            },
            previous: Some(ReportedMode::from_opo(previous)),
            mode: ReportedMode::from_opo(current),
            changed,
        }),
        Response::Gestures { bindings, raw } => Answer::Gestures(GestureTable {
            bindings: bindings.into_iter().map(Into::into).collect(),
            raw,
        }),
    })
}

/// The case component (*observed* on Nord Buds 4).
const CASE: u8 = 3;

fn battery_status(levels: &[opo::BatteryLevel], raw: Vec<u8>) -> BatteryStatus {
    // The case reports its level only while a bud sits in it and charges; otherwise it
    // reports 0, which means unknown (observed on Nord Buds 4).
    let bud_in_case = levels.iter().any(|l| l.component != CASE && l.charging);
    BatteryStatus {
        protocol: Protocol::Opo,
        components: levels
            .iter()
            .map(|level| BatteryComponent {
                id: Some(level.component),
                name: level.name(),
                percent: level.percent,
                charging: Some(level.charging),
                known: !(level.component == CASE && level.percent == 0 && !bud_in_case),
            })
            .collect(),
        raw,
    }
}

fn to_error(error: SessionError, limit: Duration) -> Error {
    match error {
        SessionError::Timeout { what } => Error::new(
            ErrorKind::Timeout,
            format!("no {what} reply within {}", format_duration(limit)),
        ),
        SessionError::Busy => Error::new(ErrorKind::Busy, error.to_string()),
        other => Error::new(ErrorKind::Backend, other.to_string()),
    }
}

#[cfg(test)]
mod case_tests {
    use super::*;

    fn level(component: u8, percent: u8, charging: bool) -> opo::BatteryLevel {
        opo::BatteryLevel {
            component,
            percent,
            charging,
        }
    }

    #[test]
    fn the_case_is_unknown_only_while_no_bud_is_in_it() {
        // Nord Buds 4, both buds out: the case reports 0.
        let out = battery_status(
            &[
                level(1, 100, false),
                level(2, 100, false),
                level(3, 0, false),
            ],
            Vec::new(),
        );
        assert_eq!(
            out.components.iter().map(|c| c.known).collect::<Vec<_>>(),
            [true, true, false]
        );
        // The left bud in the case: the case reports its real level.
        let left_in = battery_status(
            &[
                level(1, 100, true),
                level(2, 100, false),
                level(3, 80, false),
            ],
            Vec::new(),
        );
        assert!(left_in.components.iter().all(|c| c.known));
        // A bud reporting 0 stays a known 0.
        let empty_bud = battery_status(&[level(1, 0, false)], Vec::new());
        assert!(empty_bud.components[0].known);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Timer;
    use bluevia_core::link::ByteLink;
    use futures_util::FutureExt;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    fn h(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    struct Clock;

    impl Timer for Clock {
        fn now(&self) -> Duration {
            Duration::ZERO
        }
        fn sleep_until(&self, _: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(std::future::pending())
        }
    }

    /// Answers each write with the next scripted chunk.
    struct Script {
        answers: Mutex<VecDeque<Vec<u8>>>,
        pending: VecDeque<Vec<u8>>,
        sent: Arc<Mutex<Vec<Vec<u8>>>>,
        closed: Arc<AtomicBool>,
    }

    impl ByteLink for Script {
        fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()> {
            self.sent.lock().unwrap().push(bytes.to_vec());
            Box::pin(async { Ok(()) })
        }

        fn close(&mut self) -> Operation<'_, ()> {
            self.closed.store(true, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
        // Takes data only when polled, as the ByteLink contract requires: a dropped
        // receive future loses nothing.
        fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
            Box::pin(async move {
                if let Some(next) = self.answers.get_mut().unwrap().pop_front() {
                    self.pending.push_back(next);
                }
                Ok(self.pending.pop_front())
            })
        }
    }

    struct ClassicAdapter {
        link: Mutex<Option<Script>>,
    }

    impl bluevia_core::classic::ClassicAdapter for ClassicAdapter {
        fn paired(&self) -> Operation<'_, Vec<bluevia_core::classic::ClassicDevice>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn cached_services<'a>(
            &'a self,
            _: &'a str,
            services: &'a [Uuid],
        ) -> Operation<'a, Vec<Uuid>> {
            Box::pin(async move {
                Ok(services
                    .iter()
                    .copied()
                    .filter(|s| *s == Uuid::from_u128(opo::SERVICE))
                    .collect())
            })
        }

        fn rfcomm_channel<'a>(&'a self, _: &'a str, service: Uuid) -> Operation<'a, Option<u8>> {
            assert_eq!(
                service,
                Uuid::from_u128(opo::SERVICE),
                "cached OPO service must be tried before Sony SDP lookups"
            );
            Box::pin(async { Ok(Some(1)) })
        }

        fn open_rfcomm<'a>(
            &'a self,
            _: &'a str,
            service: Uuid,
        ) -> Operation<'a, Box<dyn ByteLink>> {
            assert_eq!(service, Uuid::from_u128(opo::SERVICE));
            let link = self.link.lock().unwrap().take().unwrap();
            Box::pin(async move { Ok(Box::new(link) as Box<dyn ByteLink>) })
        }
    }

    #[test]
    fn classic_reads_select_opo_send_only_queries_and_close_the_channel() {
        for query in [Query::Battery, Query::Noise(None)] {
            let (command, sequence, payload) = match query {
                Query::Battery => (
                    opo::command::BATTERY,
                    opo::BATTERY_SEQUENCE,
                    h("00 03 01 64 02 64 03 00"),
                ),
                Query::Noise(None) => (
                    opo::command::TYPED_NOISE,
                    opo::NOISE_QUERY_SEQUENCE,
                    h("00 01 01 04"),
                ),
                _ => unreachable!(),
            };
            let reply = opo::Frame {
                command: command | 0x8000,
                sequence,
                payload,
            }
            .encode()
            .unwrap();
            let sent = Arc::default();
            let closed = Arc::default();
            let adapter = ClassicAdapter {
                link: Mutex::new(Some(Script {
                    answers: Mutex::new(VecDeque::from([
                        h("aa 10 00 00 00 81 23 09 00 00 ff 77 d0 ab 45 14 02 8e"),
                        reply,
                    ])),
                    pending: VecDeque::new(),
                    sent: Arc::clone(&sent),
                    closed: Arc::clone(&closed),
                })),
            };
            let cx = Context {
                timer: &Clock,
                limit: Duration::from_secs(5),
                allow_writes: true,
            };
            let address = "00-00-5e-00-53-01";
            match query {
                Query::Battery => {
                    let result = crate::classic::battery(&adapter, address, &cx)
                        .now_or_never()
                        .unwrap();
                    assert_eq!(result.result.unwrap().components.len(), 3);
                    result.cleanup.unwrap();
                }
                Query::Noise(None) => {
                    let result = crate::classic::noise(&adapter, address, None, &cx)
                        .now_or_never()
                        .unwrap();
                    assert_eq!(
                        result.result.unwrap().mode.mode,
                        Some(NoiseMode::Transparency)
                    );
                    result.cleanup.unwrap();
                }
                _ => unreachable!(),
            }
            let requests = sent.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[0], opo::CAPABILITIES_QUERY);
            assert_eq!(opo::Frame::decode(&requests[1]).unwrap().command, command);
            assert!(closed.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn pushes_during_a_request_reach_the_report_callback() {
        // Nord Buds 4 frames: capabilities reply, then a battery push before the reply.
        let capabilities = h("aa 10 00 00 00 81 23 09 00 00 ff 77 d0 ab 45 14 02 8e");
        let push = h("aa 0f 00 00 04 02 00 08 00 01 03 01 64 02 64 03 00");
        let reply = h("aa 0f 00 00 06 81 25 08 00 00 03 01 64 02 64 03 00");
        let mut link = Script {
            answers: Mutex::new(VecDeque::from([capabilities, [push, reply].concat()])),
            pending: VecDeque::new(),
            sent: Arc::default(),
            closed: Arc::default(),
        };
        let mut machine = OpoMachine::new(Duration::from_secs(5));
        let mut reports = Vec::new();
        let answer = runner::run(
            &mut link,
            &mut machine,
            Query::Battery,
            &Clock,
            Duration::from_secs(5),
            &mut |report| reports.push(report),
        )
        .now_or_never()
        .unwrap()
        .unwrap();
        assert!(matches!(answer, Answer::Battery(_)));
        let [runner::Notice::Report(Report::Battery(status))] = reports.as_slice() else {
            panic!("expected one battery report, got {reports:?}");
        };
        assert_eq!(status.protocol, Protocol::Opo);
        let parts: Vec<_> = status
            .components
            .iter()
            .map(|c| (c.name, c.percent))
            .collect();
        assert_eq!(
            parts,
            [(Some("left"), 100), (Some("right"), 100), (Some("case"), 0)]
        );
    }
}
