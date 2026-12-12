//! Finding devices: BLE advertisements, devices the OS already holds (headphones connected
//! for audio, which often do not advertise) and paired Classic devices. Nothing here
//! connects to a device or sends it anything.

use crate::time::{Timer, bounded, format_duration};
use bluevia_core::classic::{ClassicAdapter, ClassicDevice};
use bluevia_core::*;
use futures_util::StreamExt;
use futures_util::future::{Either, select};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

/// Services used to look up devices the OS is already connected to. CoreBluetooth needs at
/// least one: GAP, GATT and Battery cover most peripherals; the OPO service covers the
/// OnePlus/OPPO earbuds bluevia supports.
pub fn lookup_services() -> Vec<Uuid> {
    vec![
        Uuid::from_u128(0x00001800_0000_1000_8000_00805f9b34fb),
        Uuid::from_u128(0x00001801_0000_1000_8000_00805f9b34fb),
        Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb),
        Uuid::from_u128(bluevia_opo::SERVICE),
    ]
}

/// Whether the advertised name contains `filter`, ignoring case; no filter matches all.
pub fn name_matches(advertisement: &Advertisement, filter: Option<&str>) -> bool {
    let Some(filter) = filter else { return true };
    advertisement
        .name
        .as_deref()
        .is_some_and(|name| name.to_lowercase().contains(&filter.to_lowercase()))
}

/// Adds devices the OS holds to scan results: an advertising device is marked
/// `system_connected`, a silent one is appended with what the OS knows about it.
pub fn merge_held(devices: &mut Vec<Advertisement>, held: Vec<DiscoveredDevice>) {
    for device in held {
        match devices.iter_mut().find(|d| d.id == device.advertisement.id) {
            Some(advertised) => advertised.system_connected = true,
            None => devices.push(device.advertisement),
        }
    }
}

/// `future`'s output, or `None` once `timer` reaches `deadline`.
async fn before<T>(
    timer: &dyn Timer,
    deadline: Duration,
    future: impl Future<Output = T>,
) -> Option<T> {
    match select(pin!(future), timer.sleep_until(deadline)).await {
        Either::Left((output, _)) => Some(output),
        Either::Right(((), _)) => None,
    }
}

/// Scans for `window` and returns each advertising device once, by ID.
pub async fn scan(
    adapter: &dyn Adapter,
    filter: &ScanFilter,
    window: Duration,
    timer: &dyn Timer,
) -> Result<Vec<DiscoveredDevice>> {
    let deadline = timer.now() + window;
    let mut stream = before(timer, deadline, adapter.scan(filter))
        .await
        .ok_or_else(|| Error::new(ErrorKind::Timeout, "starting scan timed out"))??;
    let mut devices = BTreeMap::new();
    while let Some(Some(item)) = before(timer, deadline, stream.next()).await {
        let found = item?;
        devices.insert(found.advertisement.id.clone(), found);
    }
    Ok(devices.into_values().collect())
}

/// What `bluevia scan` lists: devices advertising during `window`, plus the devices the OS
/// holds for `services` (the [`lookup_services`] when empty), filtered by name.
pub async fn nearby(
    adapter: &dyn Adapter,
    filter: &ScanFilter,
    name: Option<&str>,
    window: Duration,
    timer: &dyn Timer,
    limit: Duration,
) -> Result<Vec<Advertisement>> {
    let mut devices: Vec<Advertisement> = scan(adapter, filter, window, timer)
        .await?
        .into_iter()
        .map(|device| device.advertisement)
        .collect();
    let lookup = if filter.services.is_empty() {
        lookup_services()
    } else {
        filter.services.clone()
    };
    let held = bounded(
        timer,
        limit,
        "list connected devices",
        adapter.connected(&lookup),
    )
    .await?;
    merge_held(&mut devices, held);
    devices.retain(|advertisement| name_matches(advertisement, name));
    Ok(devices)
}

/// The device `id`: one the OS holds, or else the first matching advertisement within
/// `limit`.
pub async fn find(
    adapter: &dyn Adapter,
    id: &DeviceId,
    limit: Duration,
    timer: &dyn Timer,
) -> Result<DiscoveredDevice> {
    let held = bounded(
        timer,
        limit,
        "list connected devices",
        adapter.connected(&lookup_services()),
    )
    .await?;
    if let Some(device) = held.into_iter().find(|d| d.advertisement.id == *id) {
        return Ok(device);
    }
    let deadline = timer.now() + limit;
    let filter = ScanFilter::default();
    let mut stream = before(timer, deadline, adapter.scan(&filter))
        .await
        .ok_or_else(|| Error::new(ErrorKind::Timeout, "starting scan timed out"))??;
    let window = loop {
        match before(timer, deadline, stream.next()).await {
            Some(Some(item)) => {
                let discovered = item?;
                if discovered.advertisement.id == *id {
                    return Ok(discovered);
                }
            }
            Some(None) => break "before the scan ended".to_owned(),
            None => break format!("within {}", format_duration(limit)),
        }
    };
    Err(Error::new(
        ErrorKind::NotFound,
        format!(
            "device {} did not advertise {window}; run scan to obtain a current ID",
            id.0
        ),
    ))
}

/// The Classic devices paired with this computer, as the OS lists them.
pub async fn paired(
    adapter: &dyn ClassicAdapter,
    timer: &dyn Timer,
    limit: Duration,
) -> Result<Vec<ClassicDevice>> {
    bounded(timer, limit, "list paired devices", adapter.paired()).await
}

/// A paired Classic device and the driver that serves it, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassicEntry {
    pub device: ClassicDevice,
    /// The first registered Classic driver whose service the OS's cached service records
    /// list for the device; `None` when no driver's service is cached (the device was never
    /// queried, or bluevia does not support it).
    pub driver: Option<&'static str>,
}

/// Every device bluevia can reach, for one overview (such as a GUI's device list).
#[derive(Debug, Default)]
pub struct Listing {
    /// Advertising and OS-held BLE devices.
    pub ble: Vec<Advertisement>,
    /// Paired Classic devices.
    pub classic: Vec<ClassicEntry>,
}

/// The paired Classic devices with the driver for each, from cached service records only.
pub async fn classic_entries(
    adapter: &dyn ClassicAdapter,
    timer: &dyn Timer,
    limit: Duration,
) -> Result<Vec<ClassicEntry>> {
    let mut entries = Vec::new();
    for device in paired(adapter, timer, limit).await? {
        if crate::drivers::x08::matches_device(&device) {
            entries.push(ClassicEntry {
                device,
                driver: Some(crate::drivers::x08::DRIVER),
            });
            continue;
        }
        let mut driver = None;
        for candidate in crate::classic::drivers() {
            let services = candidate.services();
            let cached = bounded(
                timer,
                limit,
                "read cached services",
                adapter.cached_services(&device.address, &services),
            )
            .await?;
            if !cached.is_empty() {
                driver = Some(candidate.name());
                break;
            }
        }
        entries.push(ClassicEntry { device, driver });
    }
    Ok(entries)
}

/// What the OS holds right now, without scanning: BLE devices it is connected to and
/// the paired Classic devices with their connection state. Only asks the OS; quick enough
/// to repeat every few seconds.
pub async fn held(
    ble: Option<&dyn Adapter>,
    classic: Option<&dyn ClassicAdapter>,
    timer: &dyn Timer,
    limit: Duration,
) -> Result<Listing> {
    let mut listing = Listing::default();
    if let Some(adapter) = ble {
        let held = bounded(
            timer,
            limit,
            "list connected devices",
            adapter.connected(&lookup_services()),
        )
        .await?;
        merge_held(&mut listing.ble, held);
    }
    if let Some(adapter) = classic {
        listing.classic = classic_entries(adapter, timer, limit).await?;
    }
    Ok(listing)
}

/// [`nearby`] and [`paired`] together; either adapter may be absent.
pub async fn list(
    ble: Option<&dyn Adapter>,
    classic: Option<&dyn ClassicAdapter>,
    window: Duration,
    timer: &dyn Timer,
    limit: Duration,
) -> Result<Listing> {
    let mut listing = Listing::default();
    if let Some(adapter) = ble {
        listing.ble = nearby(adapter, &ScanFilter::default(), None, window, timer, limit).await?;
    }
    if let Some(adapter) = classic {
        listing.classic = classic_entries(adapter, timer, limit).await?;
    }
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::block_on;
    use bluevia_mock::MockAdapter;
    use std::pin::Pin;
    use std::sync::Mutex;

    /// A clock that jumps to each wake-up time.
    #[derive(Default)]
    struct Jumping(Mutex<Duration>);

    impl Timer for Jumping {
        fn now(&self) -> Duration {
            *self.0.lock().unwrap()
        }
        fn sleep_until(&self, at: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(async move {
                let mut now = self.0.lock().unwrap();
                *now = (*now).max(at);
            })
        }
    }

    struct Paired;

    impl ClassicAdapter for Paired {
        fn paired(&self) -> Operation<'_, Vec<ClassicDevice>> {
            Box::pin(async {
                Ok(vec![ClassicDevice {
                    address: "00-00-5e-00-53-01".into(),
                    name: Some("WH-1000XM5".into()),
                    connected: false,
                }])
            })
        }
        /// Its service records list Sony's table set 2 service.
        fn cached_services<'a>(
            &'a self,
            _: &'a str,
            services: &'a [Uuid],
        ) -> Operation<'a, Vec<Uuid>> {
            let sony = Uuid::from_u128(bluevia_sony::SERVICE_SET_2);
            let found = services.iter().copied().filter(|s| *s == sony).collect();
            Box::pin(async move { Ok(found) })
        }
        fn rfcomm_channel<'a>(&'a self, _: &'a str, _: Uuid) -> Operation<'a, Option<u8>> {
            unreachable!("discovery never looks up services")
        }
        fn open_rfcomm<'a>(
            &'a self,
            _: &'a str,
            _: Uuid,
        ) -> Operation<'a, Box<dyn bluevia_core::link::ByteLink>> {
            unreachable!("discovery never opens a channel")
        }
    }

    #[test]
    fn lists_ble_and_classic_devices_without_connecting() {
        let adapter = MockAdapter::demo();
        let timer = Jumping::default();
        let listing = block_on(list(
            Some(&adapter),
            Some(&Paired),
            Duration::from_secs(1),
            &timer,
            Duration::from_secs(5),
        ))
        .unwrap();
        assert_eq!(listing.ble.len(), 1);
        assert_eq!(listing.ble[0].id.0, "mock:battery");
        assert_eq!(
            listing.classic[0].device.name.as_deref(),
            Some("WH-1000XM5")
        );
        assert_eq!(listing.classic[0].driver, Some("sony"));

        let named = block_on(nearby(
            &adapter,
            &ScanFilter::default(),
            Some("nothing like it"),
            Duration::from_secs(1),
            &timer,
            Duration::from_secs(5),
        ))
        .unwrap();
        assert!(named.is_empty());
    }

    #[test]
    fn held_lists_without_scanning() {
        // The mock holds nothing; its only device advertises, which `held` does not wait for.
        let adapter = MockAdapter::demo();
        let timer = Jumping::default();
        let listing = block_on(held(
            Some(&adapter),
            Some(&Paired),
            &timer,
            Duration::from_secs(5),
        ))
        .unwrap();
        assert!(listing.ble.is_empty());
        assert_eq!(listing.classic.len(), 1);
        assert_eq!(timer.now(), Duration::ZERO, "no scan window elapsed");
    }

    #[test]
    fn find_reports_a_missing_device_within_the_limit() {
        let adapter = MockAdapter::demo();
        let timer = Jumping::default();
        let found = block_on(find(
            &adapter,
            &DeviceId("mock:battery".into()),
            Duration::from_secs(5),
            &timer,
        ))
        .unwrap();
        assert_eq!(found.advertisement.id.0, "mock:battery");
        let error = block_on(find(
            &adapter,
            &DeviceId("absent".into()),
            Duration::from_secs(5),
            &timer,
        ))
        .err()
        .unwrap();
        assert_eq!(error.kind, ErrorKind::NotFound);
        assert!(error.context.starts_with("device absent did not advertise"));
    }
}
