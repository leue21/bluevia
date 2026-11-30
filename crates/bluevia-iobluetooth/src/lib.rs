//! Classic Bluetooth (RFCOMM) for bluevia through Apple's IOBluetooth framework.
//!
//! This is the one crate allowed to use `unsafe`: it is the FFI boundary to IOBluetooth.
//! Every unsafe block states why it is sound. On other platforms it is empty.

// Only the macOS backend uses the handoff; its tests run everywhere.
#[cfg(any(target_os = "macos", test))]
mod sync;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{IoBluetoothAdapter, with_main_run_loop};
