//! Lets demos and tests act on the mock backend's earbuds.

use crate::{Backend, Bluevia};
use bluevia_core::DeviceId;
use bluevia_mock::{MockAdapter, SimulatedEarbuds};
use std::sync::Arc;

/// The earbuds `mock:earbuds` of [`Bluevia::mock`], from the wearer's side.
#[derive(uniffi::Object)]
pub struct Simulator {
    adapter: Arc<MockAdapter>,
    earbuds: SimulatedEarbuds,
}

#[uniffi::export]
impl Bluevia {
    /// `None` for real Bluetooth.
    pub fn simulator(&self) -> Option<Arc<Simulator>> {
        match &self.backend {
            Backend::Mock { adapter, earbuds } => Some(Arc::new(Simulator {
                adapter: adapter.clone(),
                earbuds: earbuds.clone(),
            })),
            Backend::Native { .. } => None,
        }
    }
}

#[uniffi::export]
impl Simulator {
    /// The control link ends while the OS keeps the earbuds.
    pub fn drop_link(&self) {
        self.earbuds.drop_link();
    }

    /// Out of range, or back.
    pub fn set_present(&self, present: bool) {
        self.adapter
            .set_present(&DeviceId(SimulatedEarbuds::ID.into()), present);
        if !present {
            self.earbuds.drop_link();
        }
    }

    /// Stops answering until [`Simulator::resume`].
    pub fn pause(&self) {
        self.earbuds.pause();
    }

    pub fn resume(&self) {
        self.earbuds.resume();
    }

    /// Switches the noise mode on the earbuds.
    pub fn press(&self) {
        self.earbuds.press();
    }

    pub fn set_battery(&self, left: u8, right: u8, charging: bool) {
        self.earbuds.set_battery(left, right, charging);
    }
}
