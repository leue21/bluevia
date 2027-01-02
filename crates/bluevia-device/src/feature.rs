//! Brand-independent feature results. Drivers fill these from their protocols.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    Battery,
    Noise,
    Gestures,
    Equalizer,
    NoiseStatus,
}

impl Feature {
    pub const ALL: [Self; 5] = [
        Self::Battery,
        Self::Noise,
        Self::Gestures,
        Self::Equalizer,
        Self::NoiseStatus,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Battery => "battery",
            Self::Noise => "noise",
            Self::Gestures => "gestures",
            Self::Equalizer => "equalizer",
            Self::NoiseStatus => "noise_status",
        }
    }
}

/// The bands of an adjustable equalizer.
pub const BANDS: usize = 8;

/// An equalizer setting to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqualizerTarget {
    /// A preset, by its place in [`EqualizerStatus::presets`].
    Preset(u8),
    /// The user's own gains, in tenths of a dB.
    Curve([i16; BANDS]),
}

/// What an equalizer is set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EqualizerStatus {
    /// `None` for the user's own curve.
    pub current: Option<u8>,
    pub presets: &'static [&'static str],
    /// The gains, when the device reports them and takes others.
    pub curve: Option<EqualizerCurve>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EqualizerCurve {
    /// The bands' centres in Hz.
    pub frequencies: [u16; BANDS],
    /// Tenths of a dB.
    pub gains: [i16; BANDS],
    /// The largest gain to set, up or down.
    pub limit: i16,
}

/// Which protocol a result came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Opo,
    BatteryService,
    HeadsetBattery,
    Sony,
    Soundcore,
}

impl Protocol {
    pub fn code(self) -> &'static str {
        match self {
            Self::Opo => "opo",
            Self::HeadsetBattery => "headset_battery",
            Self::BatteryService => "battery_service",
            Self::Sony => "sony",
            Self::Soundcore => "soundcore",
        }
    }
}

/// A noise-control mode across brands: noise cancelling on, transparency (Sony's ambient
/// sound) or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoiseMode {
    On,
    Transparency,
    Off,
}

impl NoiseMode {
    pub const ALL: [Self; 3] = [Self::On, Self::Transparency, Self::Off];

    pub fn name(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Transparency => "transparency",
            Self::Off => "off",
        }
    }

    pub fn to_opo(self) -> bluevia_opo::NoiseMode {
        match self {
            Self::On => bluevia_opo::NoiseMode::On,
            Self::Transparency => bluevia_opo::NoiseMode::Transparency,
            Self::Off => bluevia_opo::NoiseMode::Off,
        }
    }

    pub fn from_opo(mode: bluevia_opo::NoiseMode) -> Self {
        match mode {
            bluevia_opo::NoiseMode::On => Self::On,
            bluevia_opo::NoiseMode::Transparency => Self::Transparency,
            bluevia_opo::NoiseMode::Off => Self::Off,
        }
    }

    pub fn to_sony(self) -> bluevia_sony::NoiseMode {
        match self {
            Self::On => bluevia_sony::NoiseMode::NoiseCancelling,
            Self::Transparency => bluevia_sony::NoiseMode::Ambient,
            Self::Off => bluevia_sony::NoiseMode::Off,
        }
    }

    pub fn from_sony(mode: bluevia_sony::NoiseMode) -> Self {
        match mode {
            bluevia_sony::NoiseMode::NoiseCancelling => Self::On,
            bluevia_sony::NoiseMode::Ambient => Self::Transparency,
            bluevia_sony::NoiseMode::Off => Self::Off,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryComponent {
    /// Protocol-specific component ID; `None` for a single device-wide level.
    pub id: Option<u8>,
    /// Meaning of `id`, when known.
    pub name: Option<&'static str>,
    /// The level as reported; meaningless when `known` is false.
    pub percent: u8,
    /// `None` when the source does not report charging.
    pub charging: Option<bool>,
    /// False when the device reports this part's level as unknown, such as the OPO case
    /// while no bud is in it (it then reports 0).
    pub known: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryStatus {
    pub protocol: Protocol,
    pub components: Vec<BatteryComponent>,
    /// The bytes the levels were decoded from (Sony: each battery reply's payload, in
    /// order).
    pub raw: Vec<u8>,
}

/// A noise mode as reported by the device: its bytes and their meaning when known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedMode {
    /// OPO and Soundcore: the mode byte. Sony: the noise-control type and its values.
    pub raw: Vec<u8>,
    pub mode: Option<NoiseMode>,
    description: String,
}

impl ReportedMode {
    pub fn from_opo(raw: u8) -> Self {
        Self::from_opo_with_profile(raw, bluevia_opo::NoiseProfile::NordBuds4)
    }

    pub fn from_opo_with_profile(raw: u8, profile: bluevia_opo::NoiseProfile) -> Self {
        Self::single_byte(raw, profile.from_reported(raw).map(NoiseMode::from_opo))
    }

    pub(crate) fn single_byte(raw: u8, mode: Option<NoiseMode>) -> Self {
        Self {
            raw: vec![raw],
            mode,
            description: mode.map_or_else(
                || format!("unknown ({raw:#04x})"),
                |mode| mode.name().to_owned(),
            ),
        }
    }

    pub fn from_sony(state: &bluevia_sony::NoiseState) -> Self {
        let mode = state.mode().map(NoiseMode::from_sony);
        let mut raw = vec![state.kind];
        raw.extend_from_slice(&state.values);
        Self {
            raw,
            mode,
            description: match mode {
                Some(mode) => mode.name().to_owned(),
                None => state.describe(),
            },
        }
    }

    /// The mode's name, or the raw value when unknown.
    pub fn describe(&self) -> String {
        self.description.clone()
    }
}

/// What a device can do, from its driver and, where the protocol says, from the device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub features: Vec<Feature>,
    /// The model name and firmware version, when the device reported them.
    pub model: Option<String>,
    pub firmware: Option<String>,
}

/// A change a device reported on its own, outside any request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Battery(BatteryStatus),
    Noise(ReportedMode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoiseStatus {
    pub protocol: Protocol,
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
