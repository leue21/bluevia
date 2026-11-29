//! Tap-gesture assignments over the OPO protocol (read only).

use crate::commands::bounded;
use crate::opo_link::{OpoLink, has_service};
use crate::render::hex;
use bluevia_core::*;
use bluevia_opo::{self as opo, GestureBinding};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GestureReport {
    pub bindings: Vec<GestureBinding>,
    /// The reply the bindings were decoded from.
    pub raw: Vec<u8>,
}

/// Queries the gesture table: HELLO, then one query. Nothing is changed.
pub async fn read(connection: &dyn Connection, limit: Duration) -> Result<GestureReport> {
    let services = bounded(limit, "service discovery", connection.services()).await?;
    if !has_service(&services) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "gestures need the OPO service (0000079a-d102-11e1-9b23-00025b00a5a5), \
             which this device does not offer",
        ));
    }
    let mut link = OpoLink::open(&services, limit).await?;
    let (frame, raw) = link
        .request(
            &opo::gesture_query(),
            opo::CATEGORY_GESTURES,
            opo::COMMAND_REPLY,
            opo::GESTURE_SEQUENCE,
            "gesture",
        )
        .await?;
    let bindings = opo::parse_gestures(&frame.payload).map_err(|error| {
        Error::new(
            ErrorKind::Backend,
            format!("gesture reply: {error}; raw reply: {}", hex(&raw)),
        )
    })?;
    Ok(GestureReport { bindings, raw })
}
