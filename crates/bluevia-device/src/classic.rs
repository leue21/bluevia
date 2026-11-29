//! Features of paired Classic Bluetooth devices, over RFCOMM.
//!
//! A [`ClassicDriver`] names the RFCOMM services its protocol runs on. The entry points
//! look the services up on the device (SDP), open the first one found, run the request and
//! close the channel. Nothing is sent before a service is found.

use crate::Context;
use crate::feature::{BatteryStatus, Feature, NoiseMode, NoiseStatus};
use crate::time::bounded;
use bluevia_core::classic::ClassicAdapter;
use bluevia_core::link::ByteLink;
use bluevia_core::*;

pub trait ClassicDriver: Sync {
    fn name(&self) -> &'static str;

    /// RFCOMM services this driver speaks over, most preferred first.
    fn services(&self) -> Vec<Uuid>;

    fn offers(&self, feature: Feature) -> bool;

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

/// Registered Classic drivers, most specific first.
pub fn drivers() -> [&'static dyn ClassicDriver; 1] {
    [&SONY]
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
        Ok(opened) => opened,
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
        Ok(opened) => opened,
        Err(error) => return failed(error),
    };
    let result = driver.noise(link.as_mut(), requested, cx).await;
    let cleanup = close(link.as_mut(), cx).await;
    Finished { result, cleanup }
}

fn failed<T>(error: Error) -> Finished<T> {
    Finished {
        result: Err(error),
        cleanup: Ok(()),
    }
}

/// Opens the first service of the first driver offering `feature` that the device lists.
async fn open(
    adapter: &dyn ClassicAdapter,
    address: &str,
    feature: Feature,
    cx: &Context<'_>,
) -> Result<(&'static dyn ClassicDriver, Box<dyn ByteLink>)> {
    let mut looked_for = Vec::new();
    for driver in drivers().into_iter().filter(|d| d.offers(feature)) {
        for service in driver.services() {
            let channel = bounded(
                cx.timer,
                cx.limit,
                "SDP service lookup",
                adapter.rfcomm_channel(address, service),
            )
            .await?;
            if channel.is_some() {
                let link = bounded(
                    cx.timer,
                    cx.limit,
                    "RFCOMM open",
                    adapter.open_rfcomm(address, service),
                )
                .await?;
                return Ok((driver, link));
            }
            looked_for.push(format!("{} {service}", driver.name()));
        }
    }
    Err(Error::new(
        ErrorKind::Unsupported,
        format!(
            "{address} lists no supported RFCOMM service (looked for: {})",
            looked_for.join(", ")
        ),
    ))
}

async fn close(link: &mut dyn ByteLink, cx: &Context<'_>) -> Result<()> {
    bounded(cx.timer, cx.limit, "RFCOMM close", link.close()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feature::Protocol;
    use crate::time::Timer;
    use bluevia_core::classic::ClassicDevice;
    use bluevia_sony::{DataType, Frame, Reassembler};
    use futures_util::FutureExt;
    use std::collections::VecDeque;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[derive(Default)]
    struct InstantTimer(AtomicU64);

    impl Timer for InstantTimer {
        fn now(&self) -> Duration {
            Duration::from_millis(self.0.load(Ordering::SeqCst))
        }
        fn sleep_until(&self, at: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            self.0.fetch_max(at.as_millis() as u64, Ordering::SeqCst);
            Box::pin(async {})
        }
    }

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
    }

    impl Headphone {
        fn reply(&mut self, payload: Vec<u8>) {
            let frame = Frame::new(DataType::Table1, self.sequence, payload);
            self.sequence ^= 1;
            self.outbox.push_back(frame.encode());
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
        fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
            let next = self.0.lock().unwrap().outbox.pop_front();
            Box::pin(async move {
                match next {
                    Some(bytes) => Ok(Some(bytes)),
                    None => std::future::pending().await,
                }
            })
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
}
