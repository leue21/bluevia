//! Battery levels: the OPO protocol when the device has it, else the standard Battery Service.

use crate::args::Target;
use crate::commands::{bounded, select};
use crate::opo_link::{OpoLink, has_service};
use crate::render::hex;
use bluevia_core::*;
use bluevia_opo as opo;
use std::time::Duration;

const BATTERY_SERVICE: Uuid = Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);
const BATTERY_LEVEL: Uuid = Uuid::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Opo,
    BatteryService,
}

impl Protocol {
    pub fn code(self) -> &'static str {
        match self {
            Self::Opo => "opo",
            Self::BatteryService => "battery_service",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    /// Protocol-specific component ID; `None` for the single Battery Service level.
    pub id: Option<u8>,
    /// Inferred meaning of `id`, when known.
    pub name: Option<&'static str>,
    pub percent: u8,
    /// Inferred from the OPO level byte; `None` when the source does not report it.
    pub charging: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryReport {
    pub protocol: Protocol,
    pub components: Vec<Component>,
    /// The bytes the levels were decoded from, for later re-analysis.
    pub raw: Vec<u8>,
}

/// Queries battery levels over an established connection. The OPO path sends two query
/// frames; `allow_writes` is false for recordings, which cannot answer them.
pub async fn query(
    connection: &dyn Connection,
    allow_writes: bool,
    limit: Duration,
) -> Result<BatteryReport> {
    let services = bounded(limit, "service discovery", connection.services()).await?;
    if has_service(&services) {
        if !allow_writes {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "the OPO battery query sends commands, which a replayed recording cannot answer",
            ));
        }
        return query_opo(&services, limit).await;
    }
    if services.iter().any(|s| s.uuid == BATTERY_SERVICE) {
        return query_battery_service(&services, limit).await;
    }
    Err(Error::new(
        ErrorKind::Unsupported,
        "no supported battery source: neither the OPO service (0000079a-d102-11e1-9b23-00025b00a5a5) \
         nor the standard Battery Service (180f) is present",
    ))
}

async fn query_battery_service(services: &[Service<'_>], limit: Duration) -> Result<BatteryReport> {
    let target = Target {
        service: BATTERY_SERVICE,
        characteristic: BATTERY_LEVEL,
    };
    let level = select(services, target)?;
    if !level.properties().read {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "Battery Level (2a19) is not readable",
        ));
    }
    let raw = bounded(limit, "read battery level", level.read()).await?;
    let percent = match raw.as_slice() {
        [percent] if *percent <= 100 => *percent,
        _ => {
            return Err(Error::new(
                ErrorKind::Backend,
                format!("Battery Level must be one byte from 0 to 100, got {raw:?}"),
            ));
        }
    };
    Ok(BatteryReport {
        protocol: Protocol::BatteryService,
        components: vec![Component {
            id: None,
            name: None,
            percent,
            charging: None,
        }],
        raw,
    })
}

async fn query_opo(services: &[Service<'_>], limit: Duration) -> Result<BatteryReport> {
    let mut link = OpoLink::open(services, limit).await?;
    let (frame, raw) = link
        .request(
            &opo::battery_query(),
            opo::CATEGORY_BATTERY,
            opo::COMMAND_REPLY,
            opo::BATTERY_SEQUENCE,
            "battery",
        )
        .await?;
    let levels = opo::parse_battery(&frame.payload).map_err(|error| {
        Error::new(
            ErrorKind::Backend,
            format!("battery reply: {error}; raw reply: {}", hex(&raw)),
        )
    })?;
    Ok(BatteryReport {
        protocol: Protocol::Opo,
        components: levels
            .iter()
            .map(|level| Component {
                id: Some(level.component),
                name: level.name(),
                percent: level.percent,
                charging: Some(level.charging),
            })
            .collect(),
        raw,
    })
}
