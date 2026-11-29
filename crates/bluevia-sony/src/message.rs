//! Message payloads: the command byte first, then its parameters.

use std::fmt;

/// Which of Sony's two command table sets the device speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableSet {
    One,
    Two,
}

impl TableSet {
    pub fn number(self) -> u8 {
        match self {
            Self::One => 1,
            Self::Two => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub what: &'static str,
    pub detail: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.what, self.detail)
    }
}

impl std::error::Error for ParseError {}

fn error(what: &'static str, detail: impl Into<String>) -> ParseError {
    ParseError {
        what,
        detail: detail.into(),
    }
}

/// Command bytes of table 1 used here. Both sets share these numbers.
pub mod command {
    pub const PROTOCOL_GET: u8 = 0x00;
    pub const PROTOCOL_RET: u8 = 0x01;
    pub const INFO_GET: u8 = 0x04;
    pub const INFO_RET: u8 = 0x05;
    pub const FUNCTIONS_GET: u8 = 0x06;
    pub const FUNCTIONS_RET: u8 = 0x07;
    pub const NOISE_GET: u8 = 0x66;
    pub const NOISE_RET: u8 = 0x67;
    pub const NOISE_SET: u8 = 0x68;
    pub const NOISE_NTFY: u8 = 0x69;
}

/// Battery commands differ between the sets: get, reply, notification.
pub fn battery_commands(set: TableSet) -> (u8, u8, u8) {
    match set {
        TableSet::One => (0x10, 0x11, 0x13),
        TableSet::Two => (0x22, 0x23, 0x25),
    }
}

pub const PROTOCOL_REQUEST: [u8; 2] = [command::PROTOCOL_GET, 0x00];
pub const MODEL_REQUEST: [u8; 2] = [command::INFO_GET, INFO_MODEL];
pub const FIRMWARE_REQUEST: [u8; 2] = [command::INFO_GET, INFO_FIRMWARE];
pub const FUNCTIONS_REQUEST: [u8; 2] = [command::FUNCTIONS_GET, 0x00];
pub const INFO_MODEL: u8 = 0x01;
pub const INFO_FIRMWARE: u8 = 0x02;

/// The reply to the protocol request, which also says the table set: a 2-byte version in
/// set 1, a 4-byte version and two enable/disable bytes in set 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolInfo {
    pub set: TableSet,
    /// The bytes after `01 00`.
    pub version: Vec<u8>,
}

pub fn parse_protocol(payload: &[u8]) -> Result<ProtocolInfo, ParseError> {
    const WHAT: &str = "protocol reply";
    let [command::PROTOCOL_RET, 0x00, rest @ ..] = payload else {
        return Err(error(WHAT, "does not start with 01 00"));
    };
    let set = match rest.len() {
        2 => TableSet::One,
        6 => TableSet::Two,
        n => return Err(error(WHAT, format!("{} bytes, expected 4 or 8", n + 2))),
    };
    Ok(ProtocolInfo {
        set,
        version: rest.to_vec(),
    })
}

/// `05 TYPE LEN TEXT`, the model name or firmware version.
pub fn parse_text(payload: &[u8], kind: u8) -> Result<String, ParseError> {
    const WHAT: &str = "device information reply";
    let [command::INFO_RET, got, length, text @ ..] = payload else {
        return Err(error(WHAT, "too short"));
    };
    if *got != kind {
        return Err(error(
            WHAT,
            format!("type {got:#04x}, expected {kind:#04x}"),
        ));
    }
    let text = text.get(..usize::from(*length)).ok_or_else(|| {
        error(
            WHAT,
            format!("announces {length} bytes, has {}", text.len()),
        )
    })?;
    String::from_utf8(text.to_vec()).map_err(|_| error(WHAT, "text is not UTF-8"))
}

/// One entry of the device's support-function list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    pub id: u8,
    /// Set 2 lists a version per function; set 1 does not.
    pub version: Option<u8>,
}

/// `07 00 COUNT FUNCTIONS...`: one byte each in set 1, two in set 2.
pub fn parse_functions(payload: &[u8], set: TableSet) -> Result<Vec<Function>, ParseError> {
    const WHAT: &str = "support function reply";
    let [command::FUNCTIONS_RET, 0x00, count, rest @ ..] = payload else {
        return Err(error(WHAT, "does not start with 07 00"));
    };
    let width = match set {
        TableSet::One => 1,
        TableSet::Two => 2,
    };
    let count = usize::from(*count);
    if rest.len() != count * width {
        return Err(error(
            WHAT,
            format!(
                "announces {count} functions of {width} bytes, has {} bytes",
                rest.len()
            ),
        ));
    }
    Ok(rest
        .chunks(width)
        .map(|entry| Function {
            id: entry[0],
            version: entry.get(1).copied(),
        })
        .collect())
}

fn lists(functions: &[Function], id: u8) -> bool {
    functions.iter().any(|f| f.id == id)
}

// --- Battery ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// The only battery of a headphone.
    Single,
    Left,
    Right,
    Case,
}

impl Component {
    pub fn name(self) -> &'static str {
        match self {
            Self::Single => "battery",
            Self::Left => "left",
            Self::Right => "right",
            Self::Case => "case",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryLevel {
    pub component: Component,
    pub percent: u8,
    pub charging: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatteryShape {
    One(Component),
    Pair,
}

/// Battery types and the function that announces each, by set. Plain types come before
/// their threshold variants; one type is asked per shape.
const BATTERY_TYPES: [(TableSet, u8, u8, BatteryShape); 9] = [
    (
        TableSet::One,
        0x11,
        0x00,
        BatteryShape::One(Component::Single),
    ),
    (TableSet::One, 0x15, 0x01, BatteryShape::Pair),
    (
        TableSet::One,
        0x18,
        0x02,
        BatteryShape::One(Component::Case),
    ),
    (
        TableSet::Two,
        0x20,
        0x00,
        BatteryShape::One(Component::Single),
    ),
    (
        TableSet::Two,
        0x28,
        0x08,
        BatteryShape::One(Component::Single),
    ),
    (TableSet::Two, 0x21, 0x01, BatteryShape::Pair),
    (TableSet::Two, 0x29, 0x09, BatteryShape::Pair),
    (
        TableSet::Two,
        0x22,
        0x02,
        BatteryShape::One(Component::Case),
    ),
    (
        TableSet::Two,
        0x2a,
        0x0a,
        BatteryShape::One(Component::Case),
    ),
];

fn battery_shape(set: TableSet, kind: u8) -> Option<BatteryShape> {
    BATTERY_TYPES
        .iter()
        .find(|(s, _, k, _)| *s == set && *k == kind)
        .map(|(_, _, _, shape)| *shape)
}

/// The battery types to ask, in order: the device's own battery or the buds, then the case.
pub fn battery_types(set: TableSet, functions: &[Function]) -> Vec<u8> {
    let mut chosen: Vec<(u8, BatteryShape)> = Vec::new();
    for (s, function, kind, shape) in BATTERY_TYPES {
        if s == set && lists(functions, function) && !chosen.iter().any(|(_, c)| *c == shape) {
            chosen.push((kind, shape));
        }
    }
    chosen.into_iter().map(|(kind, _)| kind).collect()
}

pub fn battery_request(set: TableSet, kind: u8) -> Vec<u8> {
    vec![battery_commands(set).0, kind]
}

/// Whether `payload` is the reply or notification for battery type `kind`.
pub fn is_battery_report(set: TableSet, kind: u8, payload: &[u8]) -> bool {
    let (_, reply, notify) = battery_commands(set);
    matches!(payload, [c, k, ..] if (*c == reply || *c == notify) && *k == kind)
}

/// The levels in a battery reply. A bud reporting 0 % is left out: that is how a missing
/// bud shows. Threshold types carry two more bytes, which are not read.
pub fn parse_battery(set: TableSet, payload: &[u8]) -> Result<Vec<BatteryLevel>, ParseError> {
    const WHAT: &str = "battery reply";
    let [_, kind, values @ ..] = payload else {
        return Err(error(WHAT, "too short"));
    };
    let shape = battery_shape(set, *kind)
        .ok_or_else(|| error(WHAT, format!("unknown battery type {kind:#04x}")))?;
    let level = |component, at: usize| -> Result<BatteryLevel, ParseError> {
        let (Some(&percent), Some(&charging)) = (values.get(at), values.get(at + 1)) else {
            return Err(error(WHAT, "too short"));
        };
        if percent > 100 {
            return Err(error(WHAT, format!("level {percent} is above 100")));
        }
        Ok(BatteryLevel {
            component,
            percent,
            charging: charging == 1,
        })
    };
    Ok(match shape {
        BatteryShape::One(component) => vec![level(component, 0)?],
        BatteryShape::Pair => [level(Component::Left, 0)?, level(Component::Right, 2)?]
            .into_iter()
            .filter(|l| l.percent > 0)
            .collect(),
    })
}

// --- Noise control ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoiseMode {
    NoiseCancelling,
    Ambient,
    Off,
}

impl NoiseMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoiseCancelling => "noise cancelling",
            Self::Ambient => "ambient sound",
            Self::Off => "off",
        }
    }
}

/// How the bytes after the type are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    /// Set 1 type 02: effect, NC setting type, NC value, ambient setting type, voice, level.
    S1Both,
    /// Set 1 type 01: NC setting type, NC on.
    S1NoiseCancelling,
    /// Set 1 type 03: effect, ambient setting type, voice, level.
    S1Ambient,
    /// Set 2 types 15, 16 (and 17 when it is this long): changed, on, mode, NC value, voice,
    /// level.
    S2WithValue,
    /// Set 2 types 17, 18, 19: changed, on, mode, voice, level (19: two more bytes).
    S2Mode,
    /// Set 2 type 13: changed, on, NC on, voice, level.
    S2Switch,
    /// Set 2 type 22: changed, on, voice, level.
    S2Ambient,
}

/// Noise-control types and the function announcing each, in the order they are preferred.
/// Set 2 follows Open Sound Connect (MIT), which uses `6D` (type 19) before `6B` (17) and
/// `67` (22) last; the types it does not use come between, by PairFree's notes.
const NOISE_TYPES: [(TableSet, u8, u8); 10] = [
    (TableSet::One, 0x62, 0x02),
    (TableSet::One, 0x61, 0x01),
    (TableSet::One, 0x63, 0x03),
    (TableSet::Two, 0x6d, 0x19),
    (TableSet::Two, 0x6b, 0x17),
    (TableSet::Two, 0x6c, 0x18),
    (TableSet::Two, 0x6a, 0x16),
    (TableSet::Two, 0x68, 0x15),
    (TableSet::Two, 0x64, 0x13),
    (TableSet::Two, 0x67, 0x22),
];

/// The noise-control type to use, from the functions the device lists.
pub fn noise_type(set: TableSet, functions: &[Function]) -> Option<u8> {
    NOISE_TYPES
        .iter()
        .find(|(s, function, _)| *s == set && lists(functions, *function))
        .map(|(_, _, kind)| *kind)
}

pub fn noise_request(kind: u8) -> Vec<u8> {
    vec![command::NOISE_GET, kind]
}

/// The noise-control state as the device reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoiseState {
    pub set: TableSet,
    pub kind: u8,
    /// The bytes after the type.
    pub values: Vec<u8>,
}

fn layout(set: TableSet, kind: u8, len: usize) -> Option<Layout> {
    let (layout, minimum) = match (set, kind) {
        (TableSet::One, 0x02) => (Layout::S1Both, 6),
        (TableSet::One, 0x01) => (Layout::S1NoiseCancelling, 2),
        (TableSet::One, 0x03) => (Layout::S1Ambient, 4),
        (TableSet::Two, 0x15 | 0x16) => (Layout::S2WithValue, 6),
        // Sony's app reads type 17 with five values; the WF-1000XM4 sends six, laid out
        // like type 15.
        (TableSet::Two, 0x17) if len >= 6 => (Layout::S2WithValue, 6),
        (TableSet::Two, 0x17 | 0x18) => (Layout::S2Mode, 5),
        (TableSet::Two, 0x19) => (Layout::S2Mode, 7),
        (TableSet::Two, 0x13) => (Layout::S2Switch, 5),
        (TableSet::Two, 0x22) => (Layout::S2Ambient, 4),
        _ => return None,
    };
    (len >= minimum).then_some(layout)
}

/// A reply (`67`) or notification (`69`) for noise type `kind`.
pub fn is_noise_report(kind: u8, payload: &[u8]) -> bool {
    matches!(payload, [c, k, ..] if matches!(*c, command::NOISE_RET | command::NOISE_NTFY) && *k == kind)
}

pub fn parse_noise(set: TableSet, payload: &[u8]) -> Result<NoiseState, ParseError> {
    const WHAT: &str = "noise control reply";
    let [_, kind, values @ ..] = payload else {
        return Err(error(WHAT, "too short"));
    };
    if layout(set, *kind, values.len()).is_none() {
        return Err(error(
            WHAT,
            format!(
                "type {kind:#04x} with {} values is not a known layout",
                values.len()
            ),
        ));
    }
    Ok(NoiseState {
        set,
        kind: *kind,
        values: values.to_vec(),
    })
}

const S1_EFFECT_ON: u8 = 0x11;

impl NoiseState {
    fn layout(&self) -> Layout {
        layout(self.set, self.kind, self.values.len()).expect("checked when parsed")
    }

    /// The mode, or `None` when the bytes name a setting outside the three modes (such as
    /// wind noise reduction).
    pub fn mode(&self) -> Option<NoiseMode> {
        let v = &self.values;
        let from_mode_byte = |on: u8, mode: u8| match (on, mode) {
            (0, _) => Some(NoiseMode::Off),
            (_, 0) => Some(NoiseMode::NoiseCancelling),
            (_, 1) => Some(NoiseMode::Ambient),
            _ => None,
        };
        match self.layout() {
            Layout::S1Both => match (v[0], v[1], v[2]) {
                (0, _, _) => Some(NoiseMode::Off),
                (_, 0, 1) | (_, 2, 2) => Some(NoiseMode::NoiseCancelling),
                (_, 0 | 2, 0) => Some(NoiseMode::Ambient),
                _ => None,
            },
            Layout::S1NoiseCancelling => match v[1] {
                0 => Some(NoiseMode::Off),
                _ => Some(NoiseMode::NoiseCancelling),
            },
            Layout::S1Ambient => match v[0] {
                0 => Some(NoiseMode::Off),
                _ => Some(NoiseMode::Ambient),
            },
            Layout::S2WithValue | Layout::S2Mode => from_mode_byte(v[1], v[2]),
            Layout::S2Switch => match (v[1], v[2]) {
                (0, _) => Some(NoiseMode::Off),
                (_, 0) => Some(NoiseMode::Ambient),
                _ => Some(NoiseMode::NoiseCancelling),
            },
            Layout::S2Ambient => match v[1] {
                0 => Some(NoiseMode::Off),
                _ => Some(NoiseMode::Ambient),
            },
        }
    }

    /// The mode's name, or the raw values when it is none of the three.
    pub fn describe(&self) -> String {
        match self.mode() {
            Some(mode) => mode.name().to_owned(),
            None => format!("unknown ({})", crate::hex(&self.values)),
        }
    }

    /// The set message for `target` in this state's layout, with only the needed bytes
    /// changed. `None` when the layout cannot express `target`.
    pub fn set_request(&self, target: NoiseMode) -> Option<Vec<u8>> {
        let mut v = self.values.clone();
        let on = u8::from(target != NoiseMode::Off);
        match self.layout() {
            Layout::S1Both => {
                v[0] = if on == 1 { S1_EFFECT_ON } else { 0 };
                match target {
                    NoiseMode::NoiseCancelling => v[2] = if v[1] == 2 { 2 } else { 1 },
                    NoiseMode::Ambient => v[2] = 0,
                    NoiseMode::Off => {}
                }
            }
            Layout::S1NoiseCancelling => match target {
                NoiseMode::Ambient => return None,
                _ => v[1] = on,
            },
            Layout::S1Ambient => match target {
                NoiseMode::NoiseCancelling => return None,
                _ => v[0] = if on == 1 { S1_EFFECT_ON } else { 0 },
            },
            Layout::S2WithValue | Layout::S2Mode => {
                v[0] = 1;
                v[1] = on;
                match target {
                    NoiseMode::NoiseCancelling => {
                        v[2] = 0;
                        if self.layout() == Layout::S2WithValue && v[3] == 0 {
                            v[3] = 2;
                        }
                    }
                    NoiseMode::Ambient => v[2] = 1,
                    NoiseMode::Off => {}
                }
            }
            Layout::S2Switch => {
                v[0] = 1;
                v[1] = on;
                match target {
                    NoiseMode::NoiseCancelling => v[2] = 1,
                    NoiseMode::Ambient => v[2] = 0,
                    NoiseMode::Off => {}
                }
            }
            Layout::S2Ambient => match target {
                NoiseMode::NoiseCancelling => return None,
                _ => {
                    v[0] = 1;
                    v[1] = on;
                }
            },
        }
        let mut payload = vec![command::NOISE_SET, self.kind];
        payload.extend(v);
        Some(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::h;

    fn set2(ids: &[u8]) -> Vec<Function> {
        ids.iter()
            .map(|&id| Function {
                id,
                version: Some(0x10),
            })
            .collect()
    }

    #[test]
    fn protocol_reply_says_the_table_set() {
        // Replies quoted in PairFree's notes from Gadgetbridge: WH-1000XM3 and WH-1000XM5.
        assert_eq!(
            parse_protocol(&h("01 00 40 10")).unwrap(),
            ProtocolInfo {
                set: TableSet::One,
                version: h("40 10")
            }
        );
        assert_eq!(
            parse_protocol(&h("01 00 03 00 00 00 00 00")).unwrap().set,
            TableSet::Two
        );
        assert!(parse_protocol(&h("01 00 01")).is_err());
        assert!(parse_protocol(&h("02 00 40 10")).is_err());
    }

    #[test]
    fn text_and_functions() {
        assert_eq!(
            parse_text(&h("05 01 0a 57 48 2d 31 30 30 30 58 4d 35"), INFO_MODEL).unwrap(),
            "WH-1000XM5"
        );
        assert!(parse_text(&h("05 02 03 31 2e"), INFO_FIRMWARE).is_err());
        assert!(parse_text(&h("05 02 01 31"), INFO_MODEL).is_err());

        assert_eq!(
            parse_functions(&h("07 00 02 20 10 68 21"), TableSet::Two).unwrap(),
            [
                Function {
                    id: 0x20,
                    version: Some(0x10)
                },
                Function {
                    id: 0x68,
                    version: Some(0x21)
                }
            ]
        );
        assert_eq!(
            parse_functions(&h("07 00 02 15 62"), TableSet::One).unwrap()[1],
            Function {
                id: 0x62,
                version: None
            }
        );
        assert!(parse_functions(&h("07 00 02 20 10 68"), TableSet::Two).is_err());
    }

    #[test]
    fn battery_types_follow_the_functions() {
        assert_eq!(battery_types(TableSet::Two, &set2(&[0x20])), [0x00]);
        assert_eq!(
            battery_types(TableSet::Two, &set2(&[0x22, 0x29, 0x21])),
            [0x01, 0x02]
        );
        assert_eq!(
            battery_types(TableSet::Two, &set2(&[0x68])),
            Vec::<u8>::new()
        );
        assert_eq!(battery_request(TableSet::Two, 0x01), [0x22, 0x01]);
        assert_eq!(battery_request(TableSet::One, 0x00), [0x10, 0x00]);
    }

    #[test]
    fn battery_replies() {
        // A ULT FIELD speaker's reply quoted in PairFree's notes: 90 %, charging state 3.
        assert_eq!(
            parse_battery(TableSet::Two, &h("23 00 5a 03")).unwrap(),
            [BatteryLevel {
                component: Component::Single,
                percent: 90,
                charging: false
            }]
        );
        assert_eq!(
            parse_battery(TableSet::Two, &h("23 01 50 01 00 00")).unwrap(),
            [BatteryLevel {
                component: Component::Left,
                percent: 80,
                charging: true
            }]
        );
        assert_eq!(
            parse_battery(TableSet::Two, &h("25 0a 40 00 0a 14")).unwrap()[0].component,
            Component::Case
        );
        assert!(parse_battery(TableSet::Two, &h("23 00 65 00")).is_err());
        assert!(parse_battery(TableSet::Two, &h("23 01 50 01 40")).is_err());
        assert!(is_battery_report(
            TableSet::Two,
            0x01,
            &h("25 01 50 01 40 00")
        ));
        assert!(!is_battery_report(
            TableSet::Two,
            0x02,
            &h("23 01 50 01 40 00")
        ));
    }

    #[test]
    fn noise_type_prefers_the_documented_order() {
        assert_eq!(noise_type(TableSet::Two, &set2(&[0x67, 0x6b])), Some(0x17));
        assert_eq!(
            noise_type(TableSet::Two, &set2(&[0x68, 0x6b, 0x6d])),
            Some(0x19)
        );
        assert_eq!(noise_type(TableSet::Two, &set2(&[0x20])), None);
        assert_eq!(
            noise_type(
                TableSet::One,
                &[Function {
                    id: 0x62,
                    version: None
                }]
            ),
            Some(0x02)
        );
    }

    fn state(set: TableSet, payload: &str) -> NoiseState {
        parse_noise(set, &h(payload)).unwrap()
    }

    #[test]
    fn set_2_modes_and_set_messages() {
        let nc = state(TableSet::Two, "67 15 01 01 00 00 00 14");
        assert_eq!(nc.mode(), Some(NoiseMode::NoiseCancelling));
        // Noise cancelling on with an NC value of 0 writes dual (2).
        assert_eq!(
            nc.set_request(NoiseMode::NoiseCancelling).unwrap(),
            h("68 15 01 01 00 02 00 14")
        );
        assert_eq!(
            nc.set_request(NoiseMode::Ambient).unwrap(),
            h("68 15 01 01 01 00 00 14")
        );
        assert_eq!(
            nc.set_request(NoiseMode::Off).unwrap(),
            h("68 15 01 00 00 00 00 14")
        );

        let ambient = state(TableSet::Two, "69 17 01 01 01 01 0a");
        assert_eq!(ambient.mode(), Some(NoiseMode::Ambient));
        assert_eq!(
            ambient.set_request(NoiseMode::NoiseCancelling).unwrap(),
            h("68 17 01 01 00 01 0a")
        );
        // Type 17 with six values is read like 15.
        let long = state(TableSet::Two, "67 17 01 01 00 00 00 05");
        assert_eq!(
            long.set_request(NoiseMode::NoiseCancelling).unwrap(),
            h("68 17 01 01 00 02 00 05")
        );

        assert_eq!(
            state(TableSet::Two, "67 15 01 00 00 02 00 00").mode(),
            Some(NoiseMode::Off)
        );
        // NcSS (mode 2) is none of the three.
        let ss = state(TableSet::Two, "67 18 01 01 02 00 00");
        assert_eq!(ss.mode(), None);
        assert_eq!(ss.describe(), "unknown (01 01 02 00 00)");

        let only_ambient = state(TableSet::Two, "67 22 01 01 00 05");
        assert_eq!(only_ambient.set_request(NoiseMode::NoiseCancelling), None);
        assert_eq!(
            only_ambient.set_request(NoiseMode::Off).unwrap(),
            h("68 22 01 00 00 05")
        );
        assert!(parse_noise(TableSet::Two, &h("67 15 01 01 00")).is_err());
        assert!(parse_noise(TableSet::Two, &h("67 30 01 01 00 00 00 00")).is_err());
    }

    #[test]
    fn set_1_modes_and_set_messages() {
        let ambient = state(TableSet::One, "67 02 01 02 00 00 00 0a");
        assert_eq!(ambient.mode(), Some(NoiseMode::Ambient));
        assert_eq!(
            ambient.set_request(NoiseMode::NoiseCancelling).unwrap(),
            h("68 02 11 02 02 00 00 0a")
        );
        assert_eq!(
            state(TableSet::One, "67 02 01 02 01 00 00 0a").mode(),
            None,
            "the single setting (wind noise reduction) is none of the three"
        );
        assert_eq!(
            state(TableSet::One, "67 02 01 00 01 00 00 0a").mode(),
            Some(NoiseMode::NoiseCancelling)
        );
        assert_eq!(
            ambient.set_request(NoiseMode::Off).unwrap(),
            h("68 02 00 02 00 00 00 0a")
        );
        assert_eq!(
            state(TableSet::One, "67 01 00 00").set_request(NoiseMode::Ambient),
            None
        );
    }
}
