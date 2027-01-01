//! Classic Bluetooth (BR/EDR): paired devices and RFCOMM serial channels.
//!
//! Separate from the GATT API: Classic devices are addressed by their Bluetooth address,
//! services are found through SDP, and an RFCOMM channel is a byte stream
//! ([`crate::link::ByteLink`]).

use crate::link::ByteLink;
use crate::{Operation, Uuid};
use serde::{Deserialize, Serialize};

/// The standard Serial Port service. Unrelated devices share it, so it identifies none.
pub const SERIAL_PORT: Uuid = Uuid::from_u128(0x00001101_0000_1000_8000_00805f9b34fb);

/// A device paired with this computer, as the OS reports it. Nothing is sent to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassicDevice {
    /// Bluetooth address as the OS formats it, e.g. `00-00-5e-00-53-01`.
    pub address: String,
    pub name: Option<String>,
    /// Whether the OS currently has a baseband connection to it.
    pub connected: bool,
}

/// Percentages reported by the host. An absent value is unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeadsetLevels {
    pub single: Option<u8>,
    pub left: Option<u8>,
    pub right: Option<u8>,
    pub case: Option<u8>,
}

impl HeadsetLevels {
    pub fn summary(self) -> Option<u8> {
        self.left
            .into_iter()
            .chain(self.right)
            .min()
            .or(self.single)
    }
}

pub trait ClassicAdapter: Send + Sync {
    fn paired(&self) -> Operation<'_, Vec<ClassicDevice>>;

    /// Single headset level cached by the OS. None means no reading is available.
    fn headset_battery<'a>(&'a self, _address: &'a str) -> Operation<'a, Option<u8>> {
        Box::pin(async { Ok(None) })
    }

    /// Cached component levels when the host distinguishes individual earbuds.
    fn headset_levels<'a>(&'a self, address: &'a str) -> Operation<'a, HeadsetLevels> {
        Box::pin(async move {
            Ok(HeadsetLevels {
                single: self.headset_battery(address).await?,
                ..Default::default()
            })
        })
    }

    /// Which of `services` the OS's cached service records list for the device, from its
    /// last service query. Never contacts the device; an adapter without a cache returns
    /// none.
    fn cached_services<'a>(
        &'a self,
        address: &'a str,
        services: &'a [Uuid],
    ) -> Operation<'a, Vec<Uuid>> {
        let _ = (address, services);
        Box::pin(async { Ok(Vec::new()) })
    }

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
