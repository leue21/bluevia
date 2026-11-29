//! Deterministic, in-memory BLE backend. No Bluetooth access or background tasks.

use bluevia_core::ownership::{Lease, LeaseSet};
use bluevia_core::*;
use futures_core::Stream;
use futures_util::{StreamExt, stream};
use std::{
    collections::BTreeMap,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
};

/// Produces a fresh notification stream for each subscription.
pub type NotificationSource = Arc<dyn Fn() -> Events<'static, Vec<u8>> + Send + Sync>;

#[derive(Clone)]
pub struct MockCharacteristic {
    pub uuid: Uuid,
    pub properties: Properties,
    /// Yielded immediately on subscribe, unless `notification_source` is set.
    pub notifications: Vec<Vec<u8>>,
    /// Overrides `notifications`, e.g. to pace values with a runtime timer this crate lacks.
    pub notification_source: Option<NotificationSource>,
    value: Arc<Mutex<Option<Vec<u8>>>>,
    subscriptions: LeaseSet<()>,
}

impl MockCharacteristic {
    pub fn new(uuid: Uuid, properties: Properties, value: Vec<u8>) -> Self {
        Self::with_value(uuid, properties, Some(value))
    }

    /// A characteristic with no stored value: reads fail with `NotFound` until a write.
    pub fn unread(uuid: Uuid, properties: Properties) -> Self {
        Self::with_value(uuid, properties, None)
    }

    fn with_value(uuid: Uuid, properties: Properties, value: Option<Vec<u8>>) -> Self {
        Self {
            uuid,
            properties,
            notifications: Vec::new(),
            notification_source: None,
            value: Arc::new(Mutex::new(value)),
            subscriptions: LeaseSet::default(),
        }
    }

    /// Replaces the stored value, as if the device had changed it.
    pub fn set_value(&self, value: Vec<u8>) {
        if let Ok(mut stored) = self.value.lock() {
            *stored = Some(value);
        }
    }
}

#[derive(Clone)]
pub struct MockService {
    pub uuid: Uuid,
    pub characteristics: Vec<MockCharacteristic>,
}

#[derive(Clone)]
pub struct MockDevice {
    pub advertisement: Advertisement,
    pub services: Vec<MockService>,
}

/// Custom 128-bit UUIDs of the demo's writable scratch characteristic.
pub const DEMO_SCRATCH_SERVICE: Uuid = Uuid::from_u128(0xb1e0_a000_0000_4000_8000_0000_0000_0001);
pub const DEMO_SCRATCH_CHARACTERISTIC: Uuid =
    Uuid::from_u128(0xb1e0_a000_0000_4000_8000_0000_0000_0002);

pub struct MockAdapter {
    devices: Vec<MockDevice>,
    scanning: Arc<AtomicBool>,
    connections: LeaseSet<DeviceId>,
}

impl MockAdapter {
    pub fn new(devices: Vec<MockDevice>) -> Self {
        Self {
            devices,
            scanning: Arc::new(AtomicBool::new(false)),
            connections: LeaseSet::default(),
        }
    }

    /// Synthetic Battery Service plus a writable scratch characteristic in a custom
    /// service, explicitly unrelated to any headphone model.
    pub fn demo() -> Self {
        let service = Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);
        let characteristic = Uuid::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);
        let mut battery = MockCharacteristic::new(
            characteristic,
            Properties {
                read: true,
                notify: true,
                ..Properties::default()
            },
            vec![85],
        );
        battery.notifications = vec![vec![84], vec![83]];
        let scratch = MockCharacteristic::new(
            DEMO_SCRATCH_CHARACTERISTIC,
            Properties {
                read: true,
                write: true,
                write_without_response: true,
                ..Properties::default()
            },
            vec![0],
        );
        Self::new(vec![MockDevice {
            advertisement: Advertisement {
                id: DeviceId("mock:battery".into()),
                name: Some("Bluevia demo sensor".into()),
                rssi: Some(-42),
                services: vec![service],
                manufacturer_data: BTreeMap::new(),
                service_data: BTreeMap::new(),
                connectable: true,
                system_connected: false,
            },
            services: vec![
                MockService {
                    uuid: service,
                    characteristics: vec![battery],
                },
                MockService {
                    uuid: DEMO_SCRATCH_SERVICE,
                    characteristics: vec![scratch],
                },
            ],
        }])
    }

    pub fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::SeqCst)
    }
}

struct MockScan {
    items: std::vec::IntoIter<DiscoveredDevice>,
    scanning: Arc<AtomicBool>,
}

impl Stream for MockScan {
    type Item = Result<DiscoveredDevice>;
    fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.items.next().map(Ok))
    }
}

impl Drop for MockScan {
    fn drop(&mut self) {
        self.scanning.store(false, Ordering::SeqCst);
    }
}

impl Adapter for MockAdapter {
    fn scan<'a>(&'a self, filter: &'a ScanFilter) -> Operation<'a, Events<'a, DiscoveredDevice>> {
        Box::pin(async move {
            if self.scanning.swap(true, Ordering::SeqCst) {
                return Err(Error::new(ErrorKind::Busy, "scan already running"));
            }
            // Devices marked `system_connected` model a peer held by the OS: they do not
            // advertise and are only reachable through `connected`.
            let items = self
                .devices
                .iter()
                .filter(|device| !device.advertisement.system_connected)
                .filter(|device| filter.matches(&device.advertisement))
                .map(|device| self.discovered(device))
                .collect::<Vec<_>>()
                .into_iter();
            Ok(Box::pin(MockScan {
                items,
                scanning: self.scanning.clone(),
            }) as Events<'a, DiscoveredDevice>)
        })
    }

    fn connected<'a>(&'a self, services: &'a [Uuid]) -> Operation<'a, Vec<DiscoveredDevice>> {
        Box::pin(async move {
            Ok(self
                .devices
                .iter()
                .filter(|device| device.advertisement.system_connected)
                .filter(|device| {
                    device
                        .services
                        .iter()
                        .any(|service| services.contains(&service.uuid))
                })
                .map(|device| self.discovered(device))
                .collect())
        })
    }
}

impl MockAdapter {
    fn discovered(&self, device: &MockDevice) -> DiscoveredDevice {
        DiscoveredDevice {
            advertisement: device.advertisement.clone(),
            device: Box::new(MockDeviceHandle {
                fixture: device.clone(),
                connections: self.connections.clone(),
            }),
        }
    }
}

struct MockDeviceHandle {
    fixture: MockDevice,
    connections: LeaseSet<DeviceId>,
}

impl Device for MockDeviceHandle {
    fn connect(&self) -> Operation<'_, Box<dyn Connection>> {
        Box::pin(async move {
            let device = &self.fixture;
            if !device.advertisement.connectable {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "mock device is not connectable",
                ));
            }
            let lease = self.connections.acquire(device.advertisement.id.clone())?;
            Ok(Box::new(MockConnection {
                services: device.services.clone(),
                lease: Some(lease),
            }) as Box<dyn Connection>)
        })
    }
}

struct MockConnection {
    services: Vec<MockService>,
    lease: Option<Lease<DeviceId>>,
}

impl Connection for MockConnection {
    fn services(&self) -> Operation<'_, Vec<Service<'_>>> {
        Box::pin(async move {
            if self.lease.is_none() {
                return Err(Error::new(ErrorKind::Disconnected, "mock session closed"));
            }
            Ok(self
                .services
                .iter()
                .map(|service| Service {
                    uuid: service.uuid,
                    characteristics: service
                        .characteristics
                        .iter()
                        .cloned()
                        .map(|c| Box::new(c) as Box<dyn Characteristic>)
                        .collect(),
                })
                .collect())
        })
    }
    fn disconnect(&mut self) -> Operation<'_, ()> {
        Box::pin(async move {
            self.lease = None;
            Ok(())
        })
    }
}

impl Characteristic for MockCharacteristic {
    fn uuid(&self) -> Uuid {
        self.uuid
    }
    fn properties(&self) -> Properties {
        self.properties
    }
    fn read(&self) -> Operation<'_, Vec<u8>> {
        Box::pin(async move {
            if !self.properties.read {
                return Err(Error::new(ErrorKind::Unsupported, "not readable"));
            }
            self.value
                .lock()
                .map_err(|_| Error::new(ErrorKind::Backend, "mock value poisoned"))?
                .clone()
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "no value recorded"))
        })
    }
    fn write<'a>(&'a self, value: &'a [u8], mode: WriteMode) -> Operation<'a, ()> {
        Box::pin(async move {
            if !self.properties.supports_write(mode) {
                return Err(Error::new(ErrorKind::Unsupported, "unsupported write mode"));
            }
            *self
                .value
                .lock()
                .map_err(|_| Error::new(ErrorKind::Backend, "mock value poisoned"))? =
                Some(value.to_vec());
            Ok(())
        })
    }
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>> {
        Box::pin(async move {
            if !self.properties.notify && !self.properties.indicate {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "no notification support",
                ));
            }
            let lease = self.subscriptions.acquire(())?;
            // The closure owns the lease, so dropping the stream releases the subscription.
            let keep_lease = move |item| {
                let _keep_lease = &lease;
                item
            };
            let events = match &self.notification_source {
                Some(source) => source().map(keep_lease).boxed(),
                None => stream::iter(self.notifications.clone().into_iter().map(Ok))
                    .map(keep_lease)
                    .boxed(),
            };
            Ok(events as Events<'_, Vec<u8>>)
        })
    }
}
