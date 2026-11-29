//! Classic Bluetooth (BR/EDR): paired devices and RFCOMM serial channels.
//!
//! Separate from the GATT API: Classic devices are addressed by their Bluetooth address,
//! services are found through SDP, and an RFCOMM channel is a byte stream
//! ([`crate::link::ByteLink`]).

use crate::link::ByteLink;
use crate::{Operation, Uuid};
use serde::{Deserialize, Serialize};

/// A device paired with this computer, as the OS reports it. Nothing is sent to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassicDevice {
    /// Bluetooth address as the OS formats it, e.g. `00-00-5e-00-53-01`.
    pub address: String,
    pub name: Option<String>,
    /// Whether the OS currently has a baseband connection to it.
    pub connected: bool,
}

pub trait ClassicAdapter: Send + Sync {
    fn paired(&self) -> Operation<'_, Vec<ClassicDevice>>;

    /// The RFCOMM channel of `service` on the device, `None` when it does not offer it.
    /// May query the device over SDP, which connects to it.
    fn rfcomm_channel<'a>(&'a self, address: &'a str, service: Uuid) -> Operation<'a, Option<u8>>;

    /// Opens an RFCOMM channel to `service`. Closing the link also closes the baseband
    /// connection if opening it created that connection; an existing one (for example
    /// audio) is left alone.
    fn open_rfcomm<'a>(
        &'a self,
        address: &'a str,
        service: Uuid,
    ) -> Operation<'a, Box<dyn ByteLink>>;
}
