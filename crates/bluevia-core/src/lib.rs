//! Runtime-independent BLE central interfaces. Vendor protocols belong in consumers.

use futures_core::Stream;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, future::Future, pin::Pin};
pub use uuid::Uuid;

pub mod classic;
pub mod link;
pub mod ownership;

pub type Result<T> = std::result::Result<T, Error>;
pub type Operation<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub type Events<'a, T> = Pin<Box<dyn Stream<Item = Result<T>> + Send + 'a>>;

/// Backend-local identity, not necessarily a MAC address. Do not transfer between backends.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DeviceId(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advertisement {
    pub id: DeviceId,
    pub name: Option<String>,
    pub rssi: Option<i16>,
    pub services: Vec<Uuid>,
    pub manufacturer_data: BTreeMap<u16, Vec<u8>>,
    pub service_data: BTreeMap<Uuid, Vec<u8>>,
    pub connectable: bool,
    /// Found through the operating system's existing connection (for example headphones
    /// connected for audio) rather than an advertisement. RSSI and advertised data are then
    /// absent. Defaults to false so older captures still load.
    #[serde(default)]
    pub system_connected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ScanFilter {
    /// Match any advertised service UUID. Empty matches every advertisement.
    pub services: Vec<Uuid>,
}

impl ScanFilter {
    pub fn matches(&self, advertisement: &Advertisement) -> bool {
        self.services.is_empty()
            || self
                .services
                .iter()
                .any(|id| advertisement.services.contains(id))
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Properties {
    pub read: bool,
    pub write: bool,
    pub write_without_response: bool,
    pub notify: bool,
    pub indicate: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    WithResponse,
    WithoutResponse,
}

impl Properties {
    pub fn supports_write(self, mode: WriteMode) -> bool {
        match mode {
            WriteMode::WithResponse => self.write,
            WriteMode::WithoutResponse => self.write_without_response,
        }
    }
}

/// Instances remain distinct even when UUIDs repeat. Handles borrow their connection.
pub struct Service<'a> {
    pub uuid: Uuid,
    pub characteristics: Vec<Box<dyn Characteristic + 'a>>,
}

pub trait Characteristic: Send + Sync {
    fn uuid(&self) -> Uuid;
    fn properties(&self) -> Properties;
    fn read(&self) -> Operation<'_, Vec<u8>>;
    fn write<'a>(&'a self, value: &'a [u8], mode: WriteMode) -> Operation<'a, ()>;
    /// Only one subscription per characteristic instance is allowed, including through
    /// rediscovered handles. A duplicate returns `Busy`. Drop the stream to release it.
    fn subscribe(&self) -> Operation<'_, Events<'_, Vec<u8>>>;
}

/// Explicitly disconnect after use, including on failures. Drop alone is not async cleanup.
/// Disconnect requires exclusive access: drop service handles and streams first.
pub trait Connection: Send + Sync {
    /// Cached device name, when available, for model-specific protocol selection.
    fn device_name(&self) -> Option<&str> {
        None
    }

    fn services(&self) -> Operation<'_, Vec<Service<'_>>>;
    fn disconnect(&mut self) -> Operation<'_, ()>;
}

/// A discovered device retains its backend handle; identity is for display and selection.
pub struct DiscoveredDevice {
    pub advertisement: Advertisement,
    pub device: Box<dyn Device>,
}

pub trait Device: Send + Sync {
    /// At most one pending or active session per device on this adapter.
    fn connect(&self) -> Operation<'_, Box<dyn Connection>>;
}

pub trait Adapter: Send + Sync {
    /// Dropping the stream stops scanning. Results may include repeated advertisements.
    /// Backends must apply the filter locally as OS filters can be advisory.
    fn scan<'a>(&'a self, filter: &'a ScanFilter) -> Operation<'a, Events<'a, DiscoveredDevice>>;

    /// Devices the operating system is already connected to that offer any of `services`.
    /// Such devices may not advertise at all while connected. Results are marked
    /// `system_connected`. Backends without this capability return an empty list.
    fn connected<'a>(&'a self, services: &'a [Uuid]) -> Operation<'a, Vec<DiscoveredDevice>> {
        let _ = services;
        Box::pin(async { Ok(Vec::new()) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    Unavailable,
    PermissionDenied,
    Busy,
    NotFound,
    Disconnected,
    Unsupported,
    InvalidInput,
    Timeout,
    /// A selector matched more than one instance, e.g. repeated GATT UUIDs.
    Ambiguous,
    Backend,
}

impl ErrorKind {
    const ALL: [Self; 10] = [
        Self::Unavailable,
        Self::PermissionDenied,
        Self::Busy,
        Self::NotFound,
        Self::Disconnected,
        Self::Unsupported,
        Self::InvalidInput,
        Self::Timeout,
        Self::Ambiguous,
        Self::Backend,
    ];

    /// Inverse of [`ErrorKind::code`].
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }

    /// Stable snake_case identifier for machine-readable output.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::PermissionDenied => "permission_denied",
            Self::Busy => "busy",
            Self::NotFound => "not_found",
            Self::Disconnected => "disconnected",
            Self::Unsupported => "unsupported",
            Self::InvalidInput => "invalid_input",
            Self::Timeout => "timeout",
            Self::Ambiguous => "ambiguous",
            Self::Backend => "backend",
        }
    }
}

#[derive(Debug)]
pub struct Error {
    pub kind: ErrorKind,
    pub context: String,
    source: Option<Box<dyn std::error::Error + Send + Sync>>,
}

impl Error {
    pub fn new(kind: ErrorKind, context: impl Into<String>) -> Self {
        Self {
            kind,
            context: context.into(),
            source: None,
        }
    }

    pub fn with_source(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        self.source = Some(Box::new(source));
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.context)?;
        if let Some(source) = &self.source {
            write!(f, ": {source}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|source| &**source as _)
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorKind;

    #[test]
    fn error_codes_round_trip() {
        for kind in ErrorKind::ALL {
            assert_eq!(ErrorKind::from_code(kind.code()), Some(kind));
        }
        assert_eq!(ErrorKind::from_code("nonsense"), None);
    }
}
