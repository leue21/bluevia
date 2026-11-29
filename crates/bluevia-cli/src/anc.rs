//! Noise control over the OPO protocol: read the mode, or set it and read it back.

use crate::commands::bounded;
use crate::opo_link::{OpoLink, has_service};
use crate::render::hex;
use bluevia_core::*;
use bluevia_opo::{self as opo, NoiseMode};
use std::time::Duration;
use tokio::time::sleep;

/// Pause between the set acknowledgement and the first read-back.
pub const VERIFY_DELAY: Duration = Duration::from_secs(1);
/// Extra pause before the single second read-back when the first does not match yet.
pub const VERIFY_RETRY_DELAY: Duration = Duration::from_secs(2);

/// A mode as reported by the buds: the raw byte and its meaning when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reported {
    pub raw: u8,
    pub mode: Option<NoiseMode>,
}

impl Reported {
    fn new(raw: u8) -> Self {
        Self {
            raw,
            mode: NoiseMode::from_reported(raw),
        }
    }

    pub fn describe(self) -> String {
        match self.mode {
            Some(mode) => mode.name().to_owned(),
            None => format!("unknown ({:#04x})", self.raw),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AncReport {
    pub requested: Option<NoiseMode>,
    /// The mode before a set; `None` when only reading.
    pub previous: Option<Reported>,
    /// The current mode: read back after a set.
    pub mode: Reported,
    /// Whether a set command was sent.
    pub changed: bool,
}

/// Reads the noise mode, or sets `requested` and confirms it by reading it back. No set is
/// sent when the buds already report the requested mode.
pub async fn run(
    connection: &dyn Connection,
    requested: Option<NoiseMode>,
    limit: Duration,
) -> Result<AncReport> {
    let services = bounded(limit, "service discovery", connection.services()).await?;
    if !has_service(&services) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "noise control needs the OPO service (0000079a-d102-11e1-9b23-00025b00a5a5), \
             which this device does not offer",
        ));
    }
    let mut link = OpoLink::open(&services, limit).await?;
    let current = query(&mut link, opo::NOISE_QUERY_SEQUENCE).await?;
    let Some(target) = requested else {
        return Ok(AncReport {
            requested: None,
            previous: None,
            mode: current,
            changed: false,
        });
    };
    if current.mode == Some(target) {
        return Ok(AncReport {
            requested: Some(target),
            previous: Some(current),
            mode: current,
            changed: false,
        });
    }
    let (ack, raw) = link
        .request(
            &opo::noise_mode_set(target, opo::NOISE_SET_SEQUENCE),
            opo::CATEGORY_NOISE_CONTROL,
            opo::COMMAND_SET_REPLY,
            opo::NOISE_SET_SEQUENCE,
            "set noise mode",
        )
        .await?;
    opo::parse_set_reply(&ack.payload).map_err(|error| {
        Error::new(
            ErrorKind::Backend,
            format!("set noise mode: {error}; raw reply: {}", hex(&raw)),
        )
    })?;
    sleep(VERIFY_DELAY).await;
    let mut after = query(&mut link, opo::NOISE_VERIFY_SEQUENCE).await?;
    if after.mode != Some(target) {
        sleep(VERIFY_RETRY_DELAY).await;
        after = query(&mut link, opo::NOISE_VERIFY_AGAIN_SEQUENCE).await?;
    }
    if after.mode != Some(target) {
        return Err(Error::new(
            ErrorKind::Backend,
            format!(
                "buds acknowledged {} but still report {}",
                target.name(),
                after.describe()
            ),
        ));
    }
    Ok(AncReport {
        requested: Some(target),
        previous: Some(current),
        mode: after,
        changed: true,
    })
}

async fn query(link: &mut OpoLink<'_>, sequence: u8) -> Result<Reported> {
    let (frame, raw) = link
        .request(
            &opo::noise_mode_query(sequence),
            opo::CATEGORY_SETTINGS,
            opo::COMMAND_REPLY,
            sequence,
            "noise mode",
        )
        .await?;
    let byte = opo::parse_noise_mode(&frame.payload).map_err(|error| {
        Error::new(
            ErrorKind::Backend,
            format!("noise mode reply: {error}; raw reply: {}", hex(&raw)),
        )
    })?;
    Ok(Reported::new(byte))
}
