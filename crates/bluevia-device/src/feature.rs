//! Brand-independent feature results. Drivers fill these from their protocols.

use bluevia_opo::NoiseMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Battery,
    Noise,
    Gestures,
}

/// Which protocol a battery result came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatterySource {
    Opo,
    BatteryService,
}

impl BatterySource {
    pub fn code(self) -> &'static str {
        match self {
            Self::Opo => "opo",
            Self::BatteryService => "battery_service",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryComponent {
    /// Protocol-specific component ID; `None` for a single device-wide level.
    pub id: Option<u8>,
    /// Meaning of `id`, when known.
    pub name: Option<&'static str>,
    pub percent: u8,
    /// `None` when the source does not report charging.
    pub charging: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryStatus {
    pub protocol: BatterySource,
    pub components: Vec<BatteryComponent>,
    /// The bytes the levels were decoded from.
    pub raw: Vec<u8>,
}

/// A noise mode as reported by the device: the raw byte and its meaning when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportedMode {
    pub raw: u8,
    pub mode: Option<NoiseMode>,
}

impl ReportedMode {
    pub fn from_opo(raw: u8) -> Self {
        Self {
            raw,
            mode: NoiseMode::from_reported(raw),
        }
    }

    pub fn describe(self) -> String {
        bluevia_opo::session::describe_reported(self.raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoiseStatus {
    pub requested: Option<NoiseMode>,
    /// The mode before a set; `None` when only reading.
    pub previous: Option<ReportedMode>,
    /// The current mode, read back after a set.
    pub mode: ReportedMode,
    /// Whether a set command was sent.
    pub changed: bool,
}

/// One tap-gesture assignment with the protocol's codes and their names when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GestureBinding {
    pub side: u8,
    pub context: u8,
    pub gesture: u8,
    pub action: u8,
    names: [Option<&'static str>; 4],
}

impl GestureBinding {
    pub fn side_name(&self) -> Option<&'static str> {
        self.names[0]
    }
    pub fn context_name(&self) -> Option<&'static str> {
        self.names[1]
    }
    pub fn gesture_name(&self) -> Option<&'static str> {
        self.names[2]
    }
    pub fn action_name(&self) -> Option<&'static str> {
        self.names[3]
    }
}

impl From<bluevia_opo::GestureBinding> for GestureBinding {
    fn from(binding: bluevia_opo::GestureBinding) -> Self {
        Self {
            side: binding.side,
            context: binding.context,
            gesture: binding.gesture,
            action: binding.action,
            names: [
                binding.side_name(),
                binding.context_name(),
                binding.gesture_name(),
                binding.action_name(),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GestureTable {
    pub bindings: Vec<GestureBinding>,
    pub raw: Vec<u8>,
}
