//! Brand-independent device features over protocol drivers.
//!
//! A [`Driver`] recognises a device from its GATT services and serves features (battery,
//! noise control, gestures) through its protocol. The top-level functions pick the first
//! registered driver offering a feature, for one request each. A [`DeviceHandle`] keeps a
//! device connected instead, runs requests in order and keeps a [`DeviceState`] that
//! follows replies and the device's own reports (see [`handle`]). Time comes from a
//! caller-provided [`time::Timer`], so this crate does not depend on an async runtime.

pub mod classic;
pub mod diagnostics;
pub mod discovery;
pub mod drivers;
pub mod feature;
pub mod handle;
pub mod identity;
pub mod manager;
pub mod profiles;
pub mod runner;
pub mod state;
pub mod time;

pub use handle::{DeviceHandle, Driving, open_classic, open_gatt};
pub use state::{DeviceState, LastKnown, Observed, Origin, Subscription};

use bluevia_core::*;
use feature::{BatteryStatus, Feature, GestureTable, NoiseMode, NoiseStatus};
use std::time::Duration;
use time::{Timer, bounded};

/// What a driver call may use.
pub struct Context<'a> {
    pub timer: &'a dyn Timer,
    /// Bound for each operation and each reply wait.
    pub limit: Duration,
    /// False for replayed recordings, which cannot answer commands.
    pub allow_writes: bool,
}

pub trait Driver: Sync {
    fn name(&self) -> &'static str;

    /// Whether this driver serves `feature` on a device with these services.
    fn offers(&self, services: &[Service<'_>], feature: Feature) -> bool;

    fn battery<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        let _ = (services, cx);
        unsupported(self.name(), "battery")
    }

    /// Reads the noise mode, or sets `requested` and confirms it.
    fn noise<'a>(
        &'a self,
        services: &'a [Service<'a>],
        requested: Option<NoiseMode>,
        cx: &'a Context<'a>,
    ) -> Operation<'a, NoiseStatus> {
        let _ = (services, requested, cx);
        unsupported(self.name(), "noise control")
    }

    fn gestures<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, GestureTable> {
        let _ = (services, cx);
        unsupported(self.name(), "gestures")
    }
}

fn unsupported<'a, T: 'a>(driver: &'static str, feature: &'static str) -> Operation<'a, T> {
    Box::pin(async move {
        Err(Error::new(
            ErrorKind::Unsupported,
            format!("the {driver} driver has no {feature}"),
        ))
    })
}

static OPO: drivers::opo::OpoDriver = drivers::opo::OpoDriver;
static BATTERY_SERVICE: drivers::battery_service::BatteryServiceDriver =
    drivers::battery_service::BatteryServiceDriver;

/// Registered drivers, most specific first.
pub fn drivers() -> [&'static dyn Driver; 2] {
    [&OPO, &BATTERY_SERVICE]
}

/// The first driver serving `feature` on a device with these services.
pub fn driver_for(services: &[Service<'_>], feature: Feature) -> Option<&'static dyn Driver> {
    drivers()
        .into_iter()
        .find(|driver| driver.offers(services, feature))
}

async fn discover<'c>(
    connection: &'c dyn Connection,
    cx: &Context<'_>,
) -> Result<Vec<Service<'c>>> {
    bounded(
        cx.timer,
        cx.limit,
        "service discovery",
        connection.services(),
    )
    .await
}

pub async fn battery(connection: &dyn Connection, cx: &Context<'_>) -> Result<BatteryStatus> {
    let services = discover(connection, cx).await?;
    let Some(driver) = driver_for(&services, Feature::Battery) else {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "no supported battery source: neither the OPO service \
             (0000079a-d102-11e1-9b23-00025b00a5a5) nor the standard Battery Service (180f) \
             is present",
        ));
    };
    driver.battery(&services, cx).await
}

pub async fn noise(
    connection: &dyn Connection,
    requested: Option<NoiseMode>,
    cx: &Context<'_>,
) -> Result<NoiseStatus> {
    let services = discover(connection, cx).await?;
    let Some(driver) = driver_for(&services, Feature::Noise) else {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "noise control needs the OPO service (0000079a-d102-11e1-9b23-00025b00a5a5), \
             which this device does not offer",
        ));
    };
    if drivers::opo::OpoDriver.offers(&services, Feature::Noise) {
        drivers::opo::noise_with_profile(
            &services,
            requested,
            cx,
            bluevia_opo::NoiseProfile::for_name(connection.device_name()),
        )
        .await
    } else {
        driver.noise(&services, requested, cx).await
    }
}

pub async fn gestures(connection: &dyn Connection, cx: &Context<'_>) -> Result<GestureTable> {
    let services = discover(connection, cx).await?;
    let Some(driver) = driver_for(&services, Feature::Gestures) else {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "gestures need the OPO service (0000079a-d102-11e1-9b23-00025b00a5a5), \
             which this device does not offer",
        ));
    };
    driver.gestures(&services, cx).await
}

/// The single characteristic `characteristic` in service `service`, across repeated service
/// instances. Repeated matches are ambiguous rather than resolved by position.
fn select_characteristic<'s, 'c>(
    services: &'s [Service<'c>],
    service: Uuid,
    characteristic: Uuid,
) -> Result<&'s (dyn Characteristic + 'c)> {
    let mut matches = services
        .iter()
        .filter(|s| s.uuid == service)
        .flat_map(|s| &s.characteristics)
        .filter(|c| c.uuid() == characteristic);
    let Some(first) = matches.next() else {
        return Err(Error::new(
            ErrorKind::NotFound,
            format!("characteristic {characteristic} not found in service {service}"),
        ));
    };
    if matches.next().is_some() {
        return Err(Error::new(
            ErrorKind::Ambiguous,
            format!("more than one characteristic {characteristic} in service {service}"),
        ));
    }
    Ok(first.as_ref())
}

#[cfg(test)]
pub(crate) mod testing {
    use std::future::Future;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;

    /// Polls `future` to completion on this thread, parking between wake-ups.
    pub fn block_on<F: Future>(future: F) -> F::Output {
        struct Unpark(std::thread::Thread);
        impl Wake for Unpark {
            fn wake(self: Arc<Self>) {
                self.0.unpark();
            }
        }
        let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
            std::thread::park_timeout(Duration::from_secs(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bluevia_mock::{MockAdapter, MockCharacteristic, MockDevice, MockService};
    use futures_util::FutureExt;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A timer whose sleeps complete at once and advance its clock to the wake-up time.
    #[derive(Default)]
    pub(crate) struct InstantTimer(AtomicU64);

    impl Timer for InstantTimer {
        fn now(&self) -> Duration {
            Duration::from_millis(self.0.load(Ordering::SeqCst))
        }
        fn sleep_until(&self, at: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            self.0.fetch_max(at.as_millis() as u64, Ordering::SeqCst);
            Box::pin(async {})
        }
    }

    fn uuid(short: u32) -> Uuid {
        Uuid::from_u128((u128::from(short) << 96) | 0x0000_0000_0000_1000_8000_0080_5f9b_34fb)
    }

    fn device(services: Vec<MockService>) -> MockAdapter {
        let mut advertisement = bluevia_core::Advertisement {
            id: DeviceId("dev".into()),
            name: None,
            rssi: None,
            services: vec![],
            manufacturer_data: Default::default(),
            service_data: Default::default(),
            connectable: true,
            system_connected: false,
        };
        advertisement.name = Some("test".into());
        MockAdapter::new(vec![MockDevice {
            advertisement,
            services,
        }])
    }

    fn service(uuid: Uuid, characteristics: Vec<MockCharacteristic>) -> MockService {
        MockService {
            uuid,
            characteristics,
        }
    }

    fn battery_level(value: u8) -> MockCharacteristic {
        MockCharacteristic::new(
            uuid(0x2a19),
            Properties {
                read: true,
                ..Properties::default()
            },
            vec![value],
        )
    }

    /// Connects to the single mock device; mock operations complete immediately.
    fn connect(adapter: &MockAdapter) -> Box<dyn Connection> {
        use futures_util::StreamExt;
        let filter = ScanFilter::default();
        let mut scan = adapter.scan(&filter).now_or_never().unwrap().unwrap();
        let found = scan.next().now_or_never().unwrap().unwrap().unwrap();
        found.device.connect().now_or_never().unwrap().unwrap()
    }

    #[test]
    fn registry_prefers_opo_and_falls_back_to_the_battery_service() {
        let opo_and_bas = device(vec![
            service(uuid(0x180f), vec![battery_level(50)]),
            service(Uuid::from_u128(bluevia_opo::SERVICE), vec![]),
        ]);
        let connection = connect(&opo_and_bas);
        let services = connection.services().now_or_never().unwrap().unwrap();
        assert_eq!(
            driver_for(&services, Feature::Battery).unwrap().name(),
            "opo"
        );
        assert_eq!(driver_for(&services, Feature::Noise).unwrap().name(), "opo");

        let bas_only = device(vec![service(uuid(0x180f), vec![battery_level(50)])]);
        let connection = connect(&bas_only);
        let services = connection.services().now_or_never().unwrap().unwrap();
        assert_eq!(
            driver_for(&services, Feature::Battery).unwrap().name(),
            "battery_service"
        );
        assert!(driver_for(&services, Feature::Noise).is_none());
        assert!(driver_for(&services, Feature::Gestures).is_none());
    }

    #[test]
    fn battery_service_reads_one_level_and_unserved_features_are_unsupported() {
        let adapter = device(vec![service(uuid(0x180f), vec![battery_level(73)])]);
        let connection = connect(&adapter);
        let timer = InstantTimer::default();
        let cx = Context {
            timer: &timer,
            limit: Duration::from_secs(10),
            allow_writes: false,
        };
        let status = battery(connection.as_ref(), &cx)
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(status.protocol.code(), "battery_service");
        assert_eq!(status.components[0].percent, 73);
        assert_eq!(status.components[0].charging, None);

        let error = noise(connection.as_ref(), None, &cx)
            .now_or_never()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported);
        let error = gestures(connection.as_ref(), &cx)
            .now_or_never()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported);
    }

    #[test]
    fn a_gatt_handle_reads_the_battery_service_and_disconnects_on_close() {
        use crate::state::{Connection, Origin};
        let adapter = device(vec![service(uuid(0x180f), vec![battery_level(64)])]);
        let connection = connect(&adapter);
        let (handle, driving) = open_gatt(
            connection,
            Arc::new(InstantTimer::default()),
            Duration::from_secs(10),
        );
        let script = async {
            let status = handle.battery().await.unwrap();
            assert_eq!(status.components[0].percent, 64);
            let state = handle.state();
            assert_eq!(state.connection, Connection::Open);
            assert_eq!(state.driver, Some("battery_service"));
            assert_eq!(state.capabilities.features, [Feature::Battery]);
            assert_eq!(state.battery.unwrap().origin, Origin::Reply);
            let error = handle.noise(None).await.unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported);
            handle.close();
        };
        testing::block_on(futures_util::future::join(driving, script));
        assert_eq!(
            handle.state().connection,
            Connection::Closed { reason: None }
        );
    }

    #[test]
    fn bounded_reports_the_limit_and_passes_results_through() {
        let timer = InstantTimer::default();
        let ok = bounded(&timer, Duration::from_secs(5), "read", async { Ok(7) })
            .now_or_never()
            .unwrap();
        assert_eq!(ok.unwrap(), 7);
        let late = bounded(
            &timer,
            Duration::from_millis(1500),
            "read",
            std::future::pending::<Result<()>>(),
        )
        .now_or_never()
        .unwrap()
        .unwrap_err();
        assert_eq!(late.kind, ErrorKind::Timeout);
        assert_eq!(late.context, "read exceeded 1500ms");
    }
}
