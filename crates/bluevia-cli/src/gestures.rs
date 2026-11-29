//! Tap-gesture assignments over the OPO protocol (read only).

use crate::commands::bounded;
use crate::opo_link::{self, has_service};
use bluevia_core::*;
use bluevia_opo::GestureBinding;
use bluevia_opo::session::{Request, Response, Session};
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
    let mut link = opo_link::open(&services, limit).await?;
    let mut session = Session::new(limit);
    match opo_link::run(&mut link, &mut session, Request::Gestures, limit).await? {
        Response::Gestures { bindings, raw } => Ok(GestureReport { bindings, raw }),
        other => Err(Error::new(
            ErrorKind::Backend,
            format!("session returned an unexpected response: {other:?}"),
        )),
    }
}
