//! Protocol drivers.

pub mod battery_service;
pub(crate) mod headset;
pub mod opo;
pub mod sony;
pub(crate) mod soundcore;

/// Every driver's name. Reports contain no others.
pub(crate) const NAMES: [&str; 5] = [
    "sony",
    "opo",
    headset::DRIVER,
    "battery_service",
    soundcore::DRIVER,
];
