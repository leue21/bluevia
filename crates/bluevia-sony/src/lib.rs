//! Sony headphone and earbud control protocol ("MDR", spoken over RFCOMM). Pure byte logic:
//! no I/O.
//!
//! Evidence: the frame layout, acknowledgement rules, command numbers and payload layouts
//! follow the protocol facts documented by PairFree (GPL-3.0,
//! github.com/Omega-Destroyer/PairFree, commit 643a992a3025, `docs/sony/PROTOCOL.md`), which
//! derived them from Sony | Sound Connect 13.3.0 and cross-checked them with Gadgetbridge.
//! The framing, acknowledgement rules, set 2 battery types and set 2 noise layouts were
//! cross-checked against Open Sound Connect (MIT, github.com/rolottr/open-sound-connect,
//! commit 9adeafc2b739), which also supplied three adjustments: other data types are
//! acknowledged, noise type 19 is preferred over 17, and model and firmware are optional.
//! This is an independent implementation; no code or data from either project is included.
//! Nothing here has been tried on a Sony device yet.

pub mod frame;
pub mod message;
pub mod session;

pub use frame::{DataType, DecodeError, Frame, Reassembler};
pub use message::{BatteryLevel, Component, Function, NoiseMode, NoiseState, TableSet};

/// RFCOMM service of table set 1.
pub const SERVICE_SET_1: u128 = 0x96cc203e_5068_46ad_b32d_e316f5e069ba;
/// RFCOMM service of table set 2, tried first.
pub const SERVICE_SET_2: u128 = 0x956c7b26_d49a_4ba8_b03f_b17d393cb6e2;

pub(crate) fn hex(bytes: &[u8]) -> String {
    let parts: Vec<_> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    parts.join(" ")
}

#[cfg(test)]
pub(crate) mod tests {
    pub fn h(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }
}
