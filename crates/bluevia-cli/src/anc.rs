//! Noise control over the OPO protocol: read the mode, or set it and read it back. The flow
//! (query, set only when different, timed read-backs) lives in `bluevia_opo::session`.

use crate::commands::bounded;
use crate::opo_link::{self, has_service};
use bluevia_core::*;
use bluevia_opo::NoiseMode;
use bluevia_opo::session::{Request, Response, Session, describe_reported};
use std::time::Duration;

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
        describe_reported(self.raw)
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
    let mut link = opo_link::open(&services, limit).await?;
    let mut session = Session::new(limit);
    let request = match requested {
        Some(mode) => Request::SetNoise(mode),
        None => Request::ReadNoise,
    };
    match opo_link::run(&mut link, &mut session, request, limit).await? {
        Response::Noise { reported } => Ok(AncReport {
            requested: None,
            previous: None,
            mode: Reported::new(reported),
            changed: false,
        }),
        Response::NoiseSet {
            previous,
            current,
            changed,
        } => Ok(AncReport {
            requested,
            previous: Some(Reported::new(previous)),
            mode: Reported::new(current),
            changed,
        }),
        other => Err(unexpected(&other)),
    }
}

fn unexpected(response: &Response) -> Error {
    Error::new(
        ErrorKind::Backend,
        format!("session returned an unexpected response: {response:?}"),
    )
}
