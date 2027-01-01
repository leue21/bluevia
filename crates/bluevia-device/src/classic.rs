//! Features of paired Classic Bluetooth devices, over RFCOMM or the OS battery cache.
//!
//! A [`ClassicDriver`] names the RFCOMM services its protocol runs on. The entry points
//! look the services up on the device (SDP), open the first one found, run the request and
//! close the channel. Nothing is sent before a service is found.

use crate::Context;
use crate::drivers::{headset, soundcore};
use crate::feature::{BatteryStatus, Feature, NoiseMode, NoiseStatus};
use crate::time::bounded;
use bluevia_core::classic::ClassicAdapter;
use bluevia_core::link::ByteLink;
use bluevia_core::*;

pub trait ClassicDriver: Sync {
    fn name(&self) -> &'static str;

    /// An optional model-specific variant, selected from the OS's paired-device metadata.
    fn for_device(
        &self,
        _device: &bluevia_core::classic::ClassicDevice,
    ) -> Option<&'static dyn ClassicDriver> {
        None
    }

    /// RFCOMM services this driver speaks over, most preferred first.
    fn services(&self) -> Vec<Uuid>;

    fn offers(&self, feature: Feature) -> bool;

    /// Whether the device leaves changes to its battery unreported, so that a live view has
    /// to ask again from time to time.
    fn battery_needs_polling(&self) -> bool {
        false
    }

    /// A fresh session for a long-lived link (see [`crate::handle`]).
    fn machine(&self, limit: std::time::Duration) -> Box<dyn crate::runner::Machine>;

    fn battery<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus>;

    /// Reads the noise mode, or sets `requested` and confirms it.
    fn noise<'a>(
        &'a self,
        link: &'a mut dyn ByteLink,
        requested: Option<NoiseMode>,
        cx: &'a Context<'a>,
    ) -> Operation<'a, NoiseStatus>;
}

static SONY: crate::drivers::sony::SonyDriver = crate::drivers::sony::SonyDriver;

static OPO: crate::drivers::opo::OpoClassicDriver = crate::drivers::opo::OpoClassicDriver::DEFAULT;

/// Registered Classic drivers, most specific first.
pub fn drivers() -> [&'static dyn ClassicDriver; 2] {
    [&SONY, &OPO]
}

/// A Classic operation's result and the result of closing its channel.
#[derive(Debug)]
pub struct Finished<T> {
    pub result: Result<T>,
    /// `Ok` when no channel was opened.
    pub cleanup: Result<()>,
}

pub async fn battery(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
) -> Finished<BatteryStatus> {
    let (driver, mut link) = match open(adapter, address, Feature::Battery, cx).await {
        Ok(Opened::Headset { .. }) => {
            return Finished {
                result: headset::headset_battery(adapter, address, cx).await,
                cleanup: Ok(()),
            };
        }
        Ok(Opened::Rfcomm(driver, link)) => (driver, link),
        Err(error) => return failed(error),
    };
    let result = driver.battery(link.as_mut(), cx).await;
    let cleanup = close(link.as_mut(), cx).await;
    Finished { result, cleanup }
}

pub async fn noise(
    adapter: &dyn ClassicAdapter,
    address: &str,
    requested: Option<NoiseMode>,
    cx: &Context<'_>,
) -> Finished<NoiseStatus> {
    let (driver, mut link) = match open(adapter, address, Feature::Noise, cx).await {
        Ok(Opened::Headset { soundcore: Some(_) }) => {
            return soundcore::noise(adapter, address, requested, cx).await;
        }
        Ok(Opened::Headset { .. }) => return failed(headset::unsupported()),
        Ok(Opened::Rfcomm(driver, link)) => (driver, link),
        Err(error) => return failed(error),
    };
    let result = driver.noise(link.as_mut(), requested, cx).await;
    let cleanup = close(link.as_mut(), cx).await;
    Finished { result, cleanup }
}

pub(crate) fn failed<T>(error: Error) -> Finished<T> {
    Finished {
        result: Err(error),
        cleanup: Ok(()),
    }
}

pub(crate) enum Opened {
    Headset { soundcore: Option<Feature> },
    Rfcomm(&'static dyn ClassicDriver, Box<dyn ByteLink>),
}

/// Discovery and opening use the same service preference order. Query all
/// cached UUIDs in one worker call, never treating a serial port as audio.
pub(crate) async fn cached_services(
    adapter: &dyn ClassicAdapter,
    address: &str,
    timer: &dyn crate::time::Timer,
    limit: std::time::Duration,
) -> Result<Vec<Uuid>> {
    let services: Vec<_> = drivers()
        .into_iter()
        .flat_map(|d| d.services())
        .chain(headset::services())
        .chain([soundcore::SPP])
        .collect();
    bounded(
        timer,
        limit,
        "read cached services",
        adapter.cached_services(address, &services),
    )
    .await
}

pub(crate) fn named_driver(cached: &[Uuid], name: Option<&str>) -> Option<&'static str> {
    match cached_driver(cached) {
        Some(headset::DRIVER) if soundcore::control(cached, name).is_some() => {
            Some(soundcore::DRIVER)
        }
        driver => driver,
    }
}

pub(crate) fn cached_driver(cached: &[Uuid]) -> Option<&'static str> {
    for driver in drivers() {
        if driver
            .services()
            .iter()
            .any(|service| cached.contains(service))
        {
            return Some(driver.name());
        }
    }
    headset::services()
        .iter()
        .any(|service| cached.contains(service))
        .then_some(headset::DRIVER)
}

/// Opens the first service of the first driver offering `feature` (any driver when `None`)
/// that the device lists.
pub(crate) async fn open(
    adapter: &dyn ClassicAdapter,
    address: &str,
    feature: impl Into<Option<Feature>>,
    cx: &Context<'_>,
) -> Result<Opened> {
    let feature = feature.into();
    let cached = cached_services(adapter, address, cx.timer, cx.limit).await?;
    if cached_driver(&cached) == Some(headset::DRIVER) {
        let soundcore = if feature != Some(Feature::Battery) && cached.contains(&soundcore::SPP) {
            paired_device(adapter, address, cx)
                .await?
                .and_then(|device| soundcore::control(&cached, device.name.as_deref()))
        } else {
            None
        };
        return Ok(Opened::Headset { soundcore });
    }
    let mut looked_for = Vec::new();
    let candidates: Vec<_> = drivers()
        .into_iter()
        .filter(|d| feature.is_none_or(|f| d.offers(f)))
        .flat_map(|driver| {
            driver
                .services()
                .into_iter()
                .map(move |service| (driver, service))
        })
        .collect();
    // Avoid querying unrelated services before a service the OS already knows exists.
    let ordered = candidates
        .iter()
        .filter(|(_, s)| cached.contains(s))
        .chain(candidates.iter().filter(|(_, s)| !cached.contains(s)));
    for &(driver, service) in ordered {
        let channel = bounded(
            cx.timer,
            cx.limit,
            "SDP service lookup",
            adapter.rfcomm_channel(address, service),
        )
        .await?;
        if channel.is_some() {
            let driver = paired_device(adapter, address, cx)
                .await?
                .and_then(|device| driver.for_device(&device))
                .unwrap_or(driver);
            let link = bounded(
                cx.timer,
                cx.limit,
                "RFCOMM open",
                adapter.open_rfcomm(address, service),
            )
            .await?;
            return Ok(Opened::Rfcomm(driver, link));
        }
        looked_for.push(format!("{} {service}", driver.name()));
    }
    Err(Error::new(
        ErrorKind::Unsupported,
        format!(
            "{address} lists no supported RFCOMM service (looked for: {})",
            looked_for.join(", ")
        ),
    ))
}

pub(crate) async fn paired_device(
    adapter: &dyn ClassicAdapter,
    address: &str,
    cx: &Context<'_>,
) -> Result<Option<bluevia_core::classic::ClassicDevice>> {
    let paired = bounded(cx.timer, cx.limit, "list paired devices", adapter.paired()).await?;
    Ok(paired.into_iter().find(|device| device.address == address))
}

pub(crate) async fn close(link: &mut dyn ByteLink, cx: &Context<'_>) -> Result<()> {
    bounded(cx.timer, cx.limit, "RFCOMM close", link.close()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::Protocol;
    use crate::tests::InstantTimer;
    use bluevia_core::classic::ClassicDevice;
    use bluevia_sony::{DataType, Frame, Reassembler};
    use futures_util::FutureExt;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn h(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    /// A set 2 headphone that acknowledges and answers at once.
    #[derive(Default)]
    struct Headphone {
        reassembler: Reassembler,
        sequence: u8,
        noise: Vec<u8>,
        outbox: VecDeque<Vec<u8>>,
        received: Vec<Vec<u8>>,
        closed: bool,
        /// Woken when the headphone sends something on its own.
        reader: Option<std::task::Waker>,
    }

    impl Headphone {
        fn reply(&mut self, payload: Vec<u8>) {
            let frame = Frame::new(DataType::Table1, self.sequence, payload);
            self.sequence ^= 1;
            self.outbox.push_back(frame.encode());
        }

        /// A message the headphone sends on its own.
        fn notify(&mut self, payload: Vec<u8>) {
            self.reply(payload);
            if let Some(reader) = self.reader.take() {
                reader.wake();
            }
        }

        fn take(&mut self, bytes: &[u8]) {
            for frame in self.reassembler.feed(bytes) {
                let frame = frame.expect("bluevia sends valid frames");
                if frame.data_type == DataType::Ack {
                    continue;
                }
                self.received.push(frame.payload.clone());
                self.outbox
                    .push_back(Frame::ack_for(frame.sequence).encode());
                let answer = match frame.payload.as_slice() {
                    [0x00, 0x00] => h("01 00 03 00 00 00 00 00"),
                    [0x04, 0x01] => [h("05 01 0a"), b"WH-1000XM5".to_vec()].concat(),
                    [0x04, 0x02] => [h("05 02 05"), b"2.1.0".to_vec()].concat(),
                    [0x06, 0x00] => h("07 00 03 21 10 22 10 68 10"),
                    [0x22, 0x01] => h("23 01 46 00 50 01"),
                    [0x22, 0x02] => h("23 02 1e 00"),
                    [0x66, 0x15] => [h("67 15"), self.noise.clone()].concat(),
                    [0x68, 0x15, values @ ..] => {
                        self.noise = values.to_vec();
                        [h("69 15"), self.noise.clone()].concat()
                    }
                    other => panic!("unexpected message {other:02x?}"),
                };
                self.reply(answer);
            }
        }
    }

    struct Link(Arc<Mutex<Headphone>>);

    impl ByteLink for Link {
        fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()> {
            self.0.lock().unwrap().take(bytes);
            Box::pin(async { Ok(()) })
        }
        // Takes data only when polled (ByteLink contract); waits for the headphone when
        // idle.
        fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
            Box::pin(std::future::poll_fn(|cx| {
                let mut headphone = self.0.lock().unwrap();
                match headphone.outbox.pop_front() {
                    Some(bytes) => std::task::Poll::Ready(Ok(Some(bytes))),
                    None => {
                        headphone.reader = Some(cx.waker().clone());
                        std::task::Poll::Pending
                    }
                }
            }))
        }
        fn close(&mut self) -> Operation<'_, ()> {
            self.0.lock().unwrap().closed = true;
            Box::pin(async { Ok(()) })
        }
    }

    struct Adapter {
        headphone: Arc<Mutex<Headphone>>,
        services: Vec<Uuid>,
    }

    impl ClassicAdapter for Adapter {
        fn paired(&self) -> Operation<'_, Vec<ClassicDevice>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn rfcomm_channel<'a>(&'a self, _: &'a str, service: Uuid) -> Operation<'a, Option<u8>> {
            let found = self.services.contains(&service).then_some(9);
            Box::pin(async move { Ok(found) })
        }
        fn open_rfcomm<'a>(
            &'a self,
            _: &'a str,
            service: Uuid,
        ) -> Operation<'a, Box<dyn ByteLink>> {
            assert!(self.services.contains(&service));
            let link: Box<dyn ByteLink> = Box::new(Link(self.headphone.clone()));
            Box::pin(async move { Ok(link) })
        }
    }

    fn adapter(services: &[u128], noise: &str) -> Adapter {
        Adapter {
            headphone: Arc::new(Mutex::new(Headphone {
                noise: h(noise),
                ..Headphone::default()
            })),
            services: services.iter().map(|s| Uuid::from_u128(*s)).collect(),
        }
    }

    fn cx(timer: &InstantTimer) -> Context<'_> {
        Context {
            timer,
            limit: Duration::from_secs(5),
            allow_writes: true,
        }
    }

    const ADDRESS: &str = "00-00-5e-00-53-01";

    #[test]
    fn cached_audio_roles_use_the_fallback_only_without_a_vendor_service() {
        let service = |short: u128| {
            Uuid::from_u128((short << 96) | 0x0000_0000_0000_1000_8000_0080_5f9b_34fb)
        };
        for role in [0x110b, 0x111e, 0x1108, 0x1131] {
            let audio = service(role);
            assert_eq!(cached_driver(&[audio]), Some("headset"));
            for vendor in drivers() {
                for uuid in vendor.services() {
                    assert_eq!(cached_driver(&[audio, uuid]), Some(vendor.name()));
                }
            }
        }
        // A phone, a keyboard and a serial port alone do not identify a headset.
        for role in [0x110a, 0x111f, 0x1112, 0x1124, 0x1101] {
            assert_eq!(cached_driver(&[service(role)]), None);
        }
        assert_eq!(cached_driver(&[]), None);
    }

    struct Headset(Mutex<VecDeque<Option<u8>>>);

    impl ClassicAdapter for Headset {
        fn paired(&self) -> Operation<'_, Vec<ClassicDevice>> {
            Box::pin(async {
                Ok(vec![ClassicDevice {
                    address: ADDRESS.into(),
                    name: Some("Any headphones".into()),
                    connected: true,
                }])
            })
        }

        fn cached_services<'a>(
            &'a self,
            _: &'a str,
            services: &'a [Uuid],
        ) -> Operation<'a, Vec<Uuid>> {
            let sink = Uuid::from_u128(0x0000110b_0000_1000_8000_00805f9b34fb);
            assert!(services.contains(&sink));
            Box::pin(async move { Ok(vec![sink]) })
        }

        fn headset_battery<'a>(&'a self, address: &'a str) -> Operation<'a, Option<u8>> {
            assert_eq!(address, ADDRESS);
            Box::pin(async {
                self.0
                    .lock()
                    .unwrap()
                    .pop_front()
                    .ok_or_else(|| Error::new(ErrorKind::Disconnected, "disconnected"))
            })
        }

        fn rfcomm_channel<'a>(&'a self, _: &'a str, _: Uuid) -> Operation<'a, Option<u8>> {
            panic!("Headset should not query SDP")
        }

        fn open_rfcomm<'a>(&'a self, _: &'a str, _: Uuid) -> Operation<'a, Box<dyn ByteLink>> {
            panic!("Headset should not open RFCOMM")
        }
    }

    #[test]
    fn headset_uses_cached_battery_only() {
        let adapter = Headset(Mutex::new([Some(90), None].into()));
        let timer = InstantTimer::default();
        let cx = cx(&timer);
        crate::testing::block_on(async {
            let entries = crate::discovery::classic_entries(&adapter, &timer, cx.limit)
                .await
                .unwrap();
            assert_eq!(entries[0].driver, Some("headset"));
            assert!(entries[0].device.connected);
            let status = battery(&adapter, ADDRESS, &cx).await.result.unwrap();
            assert_eq!(status.protocol, Protocol::HeadsetBattery);
            assert_eq!(status.components[0].percent, 90);
            assert!(status.components[0].known);
            let missing = battery(&adapter, ADDRESS, &cx).await.result.unwrap();
            assert!(!missing.components[0].known);
            let error = noise(&adapter, ADDRESS, Some(NoiseMode::On), &cx)
                .await
                .result
                .unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported);
        });
    }

    #[test]
    fn headset_refreshes_until_disconnect() {
        let adapter = Arc::new(Headset(Mutex::new([Some(90), Some(80)].into())));
        let (handle, driving) = crate::open_classic(
            adapter,
            ADDRESS.into(),
            Arc::new(InstantTimer::default()),
            Duration::from_secs(1),
        );
        driving
            .now_or_never()
            .expect("ends after the last cached reading");
        let state = handle.state();
        assert_eq!(state.driver, Some("headset"));
        assert_eq!(state.capabilities.model, None);
        assert_eq!(state.capabilities.features, [Feature::Battery]);
        assert_eq!(state.battery.unwrap().value.components[0].percent, 80);
        assert!(matches!(
            state.connection,
            crate::state::Connection::Closed { reason: Some(_) }
        ));
    }

    #[test]
    fn battery_over_the_set_2_service() {
        let adapter = adapter(&[bluevia_sony::SERVICE_SET_2], "01 01 00 02 00 14");
        let timer = InstantTimer::default();
        let finished = battery(&adapter, ADDRESS, &cx(&timer))
            .now_or_never()
            .unwrap();
        let status = finished.result.unwrap();
        finished.cleanup.unwrap();
        assert_eq!(status.protocol, Protocol::Sony);
        let levels: Vec<_> = status
            .components
            .iter()
            .map(|c| (c.name.unwrap(), c.percent, c.charging.unwrap()))
            .collect();
        assert_eq!(
            levels,
            [
                ("left", 70, false),
                ("right", 80, true),
                ("case", 30, false)
            ]
        );
        assert_eq!(status.raw, h("23 01 46 00 50 01 23 02 1e 00"));
        let headphone = adapter.headphone.lock().unwrap();
        assert!(headphone.closed);
        assert_eq!(headphone.received.len(), 6);
    }

    #[test]
    fn noise_set_falls_back_to_the_set_1_service_and_confirms() {
        // Only the set 1 service is listed; the reply still decides the table set.
        let adapter = adapter(&[bluevia_sony::SERVICE_SET_1], "01 01 00 02 00 14");
        let timer = InstantTimer::default();
        let finished = noise(
            &adapter,
            ADDRESS,
            Some(NoiseMode::Transparency),
            &cx(&timer),
        )
        .now_or_never()
        .unwrap();
        let status = finished.result.unwrap();
        assert!(status.changed);
        assert_eq!(status.previous.unwrap().mode, Some(NoiseMode::On));
        assert_eq!(status.mode.mode, Some(NoiseMode::Transparency));
        assert_eq!(status.mode.raw, h("15 01 01 01 02 00 14"));
        let headphone = adapter.headphone.lock().unwrap();
        assert_eq!(
            headphone.received.last().unwrap(),
            &h("68 15 01 01 01 02 00 14")
        );
    }

    #[test]
    fn nothing_is_opened_without_a_known_service() {
        let adapter = adapter(&[], "");
        let timer = InstantTimer::default();
        let finished = battery(&adapter, ADDRESS, &cx(&timer))
            .now_or_never()
            .unwrap();
        let error = finished.result.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported);
        assert!(
            error
                .context
                .contains("sony 956c7b26-d49a-4ba8-b03f-b17d393cb6e2")
        );
        assert!(adapter.headphone.lock().unwrap().received.is_empty());
    }

    #[test]
    fn a_classic_handle_keeps_one_session_and_follows_notifications() {
        use crate::state::{Connection, Origin};
        let adapter = Arc::new(adapter(&[bluevia_sony::SERVICE_SET_2], "01 01 00 02 00 14"));
        let headphone = adapter.headphone.clone();
        let timer = Arc::new(InstantTimer::default());
        let (handle, driving) = crate::open_classic(
            adapter.clone(),
            ADDRESS.to_owned(),
            timer,
            Duration::from_secs(5),
        );
        assert_eq!(handle.state().connection, Connection::Opening);
        let script = async {
            let status = handle.battery().await.unwrap();
            assert_eq!(status.components.len(), 3);
            let state = handle.state();
            assert_eq!(state.connection, Connection::Open);
            assert_eq!(state.driver, Some("sony"));
            assert_eq!(state.capabilities.model.as_deref(), Some("WH-1000XM5"));
            assert_eq!(
                state.capabilities.features,
                [Feature::Battery, Feature::Noise]
            );
            assert_eq!(state.battery.unwrap().origin, Origin::Reply);

            // The headphones switch to ambient sound on their own (NC/AMB button).
            let mut changes = handle.subscribe();
            {
                let mut headphone = headphone.lock().unwrap();
                headphone.noise = h("01 01 01 02 00 14");
                headphone.notify(h("69 15 01 01 01 02 00 14"));
            }
            let state = changes.changed().await.unwrap();
            let noise = state.noise.unwrap();
            assert_eq!(noise.origin, Origin::Report);
            assert_eq!(noise.value.mode, Some(NoiseMode::Transparency));

            let set = handle.noise(Some(NoiseMode::On)).await.unwrap();
            assert!(set.changed);
            assert_eq!(
                handle.state().noise.unwrap().value.mode,
                Some(NoiseMode::On)
            );
            assert_eq!(
                handle.gestures().await.unwrap_err().kind,
                ErrorKind::Unsupported
            );
            handle.close();
        };
        crate::testing::block_on(futures_util::future::join(driving, script));

        let state = handle.state();
        assert_eq!(state.connection, Connection::Closed { reason: None });
        let headphone = headphone.lock().unwrap();
        assert!(headphone.closed);
        // One connect sequence for all requests: protocol, model, firmware, functions,
        // two battery queries, the noise read before the change and the change.
        let sent: Vec<_> = headphone.received.iter().map(|p| p[0]).collect();
        assert_eq!(sent, [0x00, 0x04, 0x04, 0x06, 0x22, 0x22, 0x66, 0x68]);
        drop(headphone);
        let after = crate::testing::block_on(handle.battery());
        assert_eq!(after.unwrap_err().kind, ErrorKind::Disconnected);
    }
}
