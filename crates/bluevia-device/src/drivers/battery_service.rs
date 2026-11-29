//! The standard GATT Battery Service (180f): one level, read without writing anything.

use crate::feature::{BatteryComponent, BatteryStatus, Feature, Protocol};
use crate::time::bounded;
use crate::{Context, Driver};
use bluevia_core::*;

pub const SERVICE: Uuid = Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);
pub const LEVEL: Uuid = Uuid::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);

pub struct BatteryServiceDriver;

impl Driver for BatteryServiceDriver {
    fn name(&self) -> &'static str {
        "battery_service"
    }

    fn offers(&self, services: &[Service<'_>], feature: Feature) -> bool {
        feature == Feature::Battery && services.iter().any(|s| s.uuid == SERVICE)
    }

    fn battery<'a>(
        &'a self,
        services: &'a [Service<'a>],
        cx: &'a Context<'a>,
    ) -> Operation<'a, BatteryStatus> {
        Box::pin(async move {
            let level = crate::select_characteristic(services, SERVICE, LEVEL)?;
            if !level.properties().read {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    "Battery Level (2a19) is not readable",
                ));
            }
            let raw = bounded(cx.timer, cx.limit, "read battery level", level.read()).await?;
            let percent = match raw.as_slice() {
                [percent] if *percent <= 100 => *percent,
                _ => {
                    return Err(Error::new(
                        ErrorKind::Backend,
                        format!("Battery Level must be one byte from 0 to 100, got {raw:?}"),
                    ));
                }
            };
            Ok(BatteryStatus {
                protocol: Protocol::BatteryService,
                components: vec![BatteryComponent {
                    id: None,
                    name: None,
                    percent,
                    charging: None,
                    known: true,
                }],
                raw,
            })
        })
    }
}
