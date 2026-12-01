//! BLE backend using Bluest's native OS integrations.

use bluevia_core::ownership::{Lease, LeaseSet};
use bluevia_core::*;
use futures_util::StreamExt;

pub struct BluestAdapter {
    native: bluest::Adapter,
    connections: LeaseSet<bluest::DeviceId>,
}

impl BluestAdapter {
    pub async fn new() -> Result<Self> {
        let native = bluest::Adapter::default()
            .await
            .ok_or_else(|| Error::new(ErrorKind::Unavailable, "no Bluetooth adapter"))?;
        native
            .wait_available()
            .await
            .map_err(|e| backend("wait for Bluetooth adapter", e))?;
        Ok(Self {
            native,
            connections: LeaseSet::default(),
        })
    }
}

fn advertisement(item: &bluest::AdvertisingDevice) -> Advertisement {
    Advertisement {
        id: DeviceId(item.device.id().to_string()),
        name: item.adv_data.local_name.clone(),
        rssi: item.rssi,
        services: item.adv_data.services.clone(),
        manufacturer_data: item
            .adv_data
            .manufacturer_data
            .iter()
            .map(|data| (data.company_id, data.data.clone()))
            .collect(),
        service_data: item.adv_data.service_data.clone().into_iter().collect(),
        connectable: item.adv_data.is_connectable,
        system_connected: false,
    }
}

fn properties(p: bluest::CharacteristicProperties) -> Properties {
    Properties {
        read: p.read,
        write: p.write,
        write_without_response: p.write_without_response,
        notify: p.notify,
        indicate: p.indicate,
    }
}

impl Adapter for BluestAdapter {
    fn scan<'a>(&'a self, filter: &'a ScanFilter) -> Operation<'a, Events<'a, DiscoveredDevice>> {
        Box::pin(async move {
            let scan = self
                .native
                .scan(&filter.services)
                .await
                .map_err(|e| backend("start scan", e))?;
            let events = scan.filter_map(move |item| {
                let advertisement = advertisement(&item);
                let result = filter.matches(&advertisement).then(|| {
                    Ok(DiscoveredDevice {
                        advertisement,
                        device: Box::new(BluestDevice {
                            native: item.device,
                            adapter: self.native.clone(),
                            connections: self.connections.clone(),
                        }),
                    })
                });
                std::future::ready(result)
            });
            Ok(Box::pin(events) as Events<'a, DiscoveredDevice>)
        })
    }

    fn connected<'a>(&'a self, services: &'a [Uuid]) -> Operation<'a, Vec<DiscoveredDevice>> {
        Box::pin(async move {
            if services.is_empty() {
                // CoreBluetooth requires at least one service to look up connections.
                return Ok(Vec::new());
            }
            let devices = self
                .native
                .connected_devices_with_services(services)
                .await
                .map_err(|e| backend("list connected devices", e))?;
            let mut found = Vec::with_capacity(devices.len());
            for native in devices {
                let advertisement = Advertisement {
                    id: DeviceId(native.id().to_string()),
                    name: native.name_async().await.ok(),
                    rssi: None,
                    services: Vec::new(),
                    manufacturer_data: Default::default(),
                    service_data: Default::default(),
                    connectable: true,
                    system_connected: true,
                };
                found.push(DiscoveredDevice {
                    advertisement,
                    device: Box::new(BluestDevice {
                        native,
                        adapter: self.native.clone(),
                        connections: self.connections.clone(),
                    }),
                });
            }
            Ok(found)
        })
    }
}

struct BluestDevice {
    native: bluest::Device,
    adapter: bluest::Adapter,
    connections: LeaseSet<bluest::DeviceId>,
}

impl Device for BluestDevice {
    fn connect(&self) -> Operation<'_, Box<dyn Connection>> {
        Box::pin(async move {
            let lease = self.connections.acquire(self.native.id())?;
            self.adapter
                .connect_device(&self.native)
                .await
                .map_err(|e| backend("connect", e))?;
            Ok(Box::new(BluestConnection {
                adapter: self.adapter.clone(),
                name: self.native.name_async().await.ok(),
                device: Some(self.native.clone()),
                lease: Some(lease),
                subscriptions: LeaseSet::default(),
            }) as Box<dyn Connection>)
        })
    }
}

struct BluestConnection {
    adapter: bluest::Adapter,
    name: Option<String>,
    device: Option<bluest::Device>,
    lease: Option<Lease<bluest::DeviceId>>,
    subscriptions: LeaseSet<bluest::Characteristic>,
}

impl Connection for BluestConnection {
    fn device_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    fn services(&self) -> Operation<'_, Vec<Service<'_>>> {
        Box::pin(async move {
            let device = self
                .device
                .as_ref()
                .ok_or_else(|| Error::new(ErrorKind::Disconnected, "session closed"))?;
            let native_services = device
                .discover_services()
                .await
                .map_err(|e| backend("discover services", e))?;
            let mut services = Vec::new();
            for service in native_services {
                let uuid = service
                    .uuid_async()
                    .await
                    .map_err(|e| backend("service UUID", e))?;
                let mut characteristics: Vec<Box<dyn Characteristic>> = Vec::new();
                for native in service
                    .discover_characteristics()
                    .await
                    .map_err(|e| backend("discover characteristics", e))?
                {
                    let uuid = native
                        .uuid_async()
                        .await
                        .map_err(|e| backend("characteristic UUID", e))?;
                    let p = native
                        .properties()
                        .await
                        .map_err(|e| backend("characteristic properties", e))?;
                    let properties = properties(p);
                    characteristics.push(Box::new(BluestCharacteristic {
                        native,
                        uuid,
                        properties,
                        subscriptions: self.subscriptions.clone(),
                    }));
                }
                services.push(Service {
                    uuid,
                    characteristics,
                });
            }
            Ok(services)
        })
    }

    fn disconnect(&mut self) -> Operation<'_, ()> {
        Box::pin(async move {
            if let Some(device) = &self.device {
                // CoreBluetooth sends no disconnect callback for a peripheral that is already
                // gone, so cancelling it would wait forever. Skip the call in that case.
                if device.is_connected().await {
                    let result = self
                        .adapter
                        .disconnect_device(device)
                        .await
                        .map_err(|e| backend("disconnect", e));
                    already_disconnected_is_success(result)?;
                }
                self.device = None;
                self.lease = None;
            }
            Ok(())
        })
    }
}

struct BluestCharacteristic {
    native: bluest::Characteristic,
    uuid: Uuid,
    properties: Properties,
    subscriptions: LeaseSet<bluest::Characteristic>,
}

impl Characteristic for BluestCharacteristic {
    fn uuid(&self) -> Uuid {
        self.uuid
    }
    fn properties(&self) -> Properties {
        self.properties
    }
    fn read(&self) -> Operation<'_, Vec<u8>> {
        Box::pin(async move {
            if !self.properties.read {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "characteristic is not readable",
                ));
            }
            self.native.read().await.map_err(|e| backend("read", e))
        })
    }
    fn write<'a>(&'a self, value: &'a [u8], mode: WriteMode) -> Operation<'a, ()> {
        Box::pin(async move {
            if !self.properties.supports_write(mode) {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "characteristic does not support requested write mode",
                ));
            }
            match mode {
                WriteMode::WithResponse => self.native.write(value).await,
                WriteMode::WithoutResponse => self.native.write_without_response(value).await,
            }
            .map_err(|e| backend("write", e))
        })
    }
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>> {
        Box::pin(async move {
            if !self.properties.notify && !self.properties.indicate {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "characteristic has no notifications or indications",
                ));
            }
            let lease = self.subscriptions.acquire(self.native.clone())?;
            let stream = self
                .native
                .notify()
                .await
                .map_err(|e| backend("subscribe", e))?;
            Ok(Box::pin(stream.map(move |value| {
                let _keep_lease = &lease;
                value.map_err(|e| backend("notification", e))
            })) as Events<'_, Vec<u8>>)
        })
    }
}

/// A device that dropped the link between the connection check and the cancel call has
/// reached the state disconnect asks for; report that as success. A disconnect that never
/// gets a callback still ends at the caller's deadline.
fn already_disconnected_is_success(result: Result<()>) -> Result<()> {
    match result {
        Err(error) if error.kind == ErrorKind::Disconnected => Ok(()),
        other => other,
    }
}

fn backend(context: &str, error: bluest::Error) -> Error {
    use bluest::error::ErrorKind as Native;
    let kind = match error.kind() {
        Native::AdapterUnavailable | Native::NotReady => ErrorKind::Unavailable,
        Native::NotAuthorized => ErrorKind::PermissionDenied,
        Native::AlreadyScanning => ErrorKind::Busy,
        Native::NotConnected => ErrorKind::Disconnected,
        Native::NotSupported => ErrorKind::Unsupported,
        Native::NotFound => ErrorKind::NotFound,
        Native::InvalidParameter => ErrorKind::InvalidInput,
        Native::Timeout => ErrorKind::Timeout,
        _ => ErrorKind::Backend,
    };
    Error::new(kind, context).with_source(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_disconnected_errors_count_as_a_completed_disconnect() {
        assert!(already_disconnected_is_success(Ok(())).is_ok());
        let gone = Error::new(ErrorKind::Disconnected, "device isn't connected");
        assert!(already_disconnected_is_success(Err(gone)).is_ok());
        for kind in [
            ErrorKind::Timeout,
            ErrorKind::Backend,
            ErrorKind::Unavailable,
        ] {
            let error = already_disconnected_is_success(Err(Error::new(kind, "x"))).unwrap_err();
            assert_eq!(error.kind, kind);
        }
    }
}
