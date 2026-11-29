//! OPO control protocol framing used by some OnePlus/OPPO earbuds. Pure byte logic: no I/O.
//!
//! Evidence, so far: the frame layout and command bytes follow a public write-up for the
//! OnePlus Nord Buds 3 Pro. Replies decoded here were observed on OnePlus Nord Buds 4:
//! identical HELLO replies on separate connections, and battery replies with the buds out
//! of their case and inside the open case. Meanings marked *observed* are backed by those
//! replies; meanings marked *inferred* are not yet.
//!
//! Frame, as observed:
//!
//! ```text
//! aa LEN 00 00 CAT CMD SEQ PLEN_LO PLEN_HI PAYLOAD...
//! ```
//!
//! `LEN` counts the bytes after itself (`7 + payload`); `PLEN` is the payload length,
//! little-endian. There is no checksum.

use std::fmt;

/// GATT service carrying the protocol.
pub const SERVICE: u128 = 0x0000079a_d102_11e1_9b23_00025b00a5a5;
/// Commands are written here, without response.
pub const COMMAND: u128 = 0x0100079a_d102_11e1_9b23_00025b00a5a5;
/// Replies arrive here as notifications.
pub const RESPONSE: u128 = 0x0200079a_d102_11e1_9b23_00025b00a5a5;

const START: u8 = 0xaa;
const HEADER: usize = 9;

pub const CATEGORY_SYSTEM: u8 = 0x00;
pub const CATEGORY_BATTERY: u8 = 0x06;
pub const COMMAND_QUERY: u8 = 0x01;
pub const COMMAND_REPLY: u8 = 0x81;

/// HELLO exactly as sent and answered on hardware. Its trailing `0x12` lies outside the
/// declared length; it is kept because this byte sequence is the verified one.
pub const HELLO: [u8; 10] = [0xaa, 0x07, 0x00, 0x00, 0x00, 0x01, 0x23, 0x00, 0x00, 0x12];
pub const HELLO_SEQUENCE: u8 = 0x23;
pub const BATTERY_SEQUENCE: u8 = 0x25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub category: u8,
    pub command: u8,
    pub sequence: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    TooShort(usize),
    BadStart(u8),
    LengthMismatch { declared: usize, actual: usize },
    PayloadMismatch { declared: usize, actual: usize },
    PayloadTooLong(usize),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "frame is {n} bytes; the header alone is {HEADER}"),
            Self::BadStart(b) => write!(f, "frame starts with {b:#04x}, expected 0xaa"),
            Self::LengthMismatch { declared, actual } => write!(
                f,
                "frame declares {declared} bytes after its length field but has {actual}"
            ),
            Self::PayloadMismatch { declared, actual } => {
                write!(
                    f,
                    "frame declares a {declared}-byte payload but carries {actual}"
                )
            }
            Self::PayloadTooLong(n) => write!(f, "payload of {n} bytes does not fit a frame"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Frame {
    pub fn query(category: u8, sequence: u8) -> Self {
        Self {
            category,
            command: COMMAND_QUERY,
            sequence,
            payload: Vec::new(),
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, DecodeError> {
        let payload = self.payload.len();
        let length = u8::try_from(7 + payload).map_err(|_| DecodeError::PayloadTooLong(payload))?;
        let [low, high] = (payload as u16).to_le_bytes();
        let mut bytes = vec![
            START,
            length,
            0x00,
            0x00,
            self.category,
            self.command,
            self.sequence,
            low,
            high,
        ];
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    /// Decodes exactly one frame. Bytes beyond the declared length are rejected, except that
    /// the declared length must match the notification as received.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() < HEADER {
            return Err(DecodeError::TooShort(bytes.len()));
        }
        if bytes[0] != START {
            return Err(DecodeError::BadStart(bytes[0]));
        }
        let declared = usize::from(bytes[1]);
        if declared != bytes.len() - 2 {
            return Err(DecodeError::LengthMismatch {
                declared,
                actual: bytes.len() - 2,
            });
        }
        let payload = &bytes[HEADER..];
        let declared_payload = usize::from(u16::from_le_bytes([bytes[7], bytes[8]]));
        if declared_payload != payload.len() {
            return Err(DecodeError::PayloadMismatch {
                declared: declared_payload,
                actual: payload.len(),
            });
        }
        Ok(Self {
            category: bytes[4],
            command: bytes[5],
            sequence: bytes[6],
            payload: payload.to_vec(),
        })
    }

    /// Whether this is the reply to a query sent with `category` and `sequence`.
    pub fn answers(&self, category: u8, sequence: u8) -> bool {
        self.is_reply(category, COMMAND_REPLY, sequence)
    }

    /// Whether this frame has the given category, reply command and echoed sequence.
    pub fn is_reply(&self, category: u8, command: u8, sequence: u8) -> bool {
        self.category == category && self.command == command && self.sequence == sequence
    }
}

pub fn battery_query() -> Vec<u8> {
    Frame::query(CATEGORY_BATTERY, BATTERY_SEQUENCE)
        .encode()
        .expect("an empty payload always fits")
}

/// One battery entry.
///
/// Components, Nord Buds 4 (*observed*): 1 is the left bud, 2 the right bud and 3 the
/// case. With only the left bud in the case, only component 1 reported charging. The
/// case reports a real level only while the buds are in it; its `0` while they are out
/// means unknown, not empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryLevel {
    pub component: u8,
    pub percent: u8,
    /// Bit 7 of the level byte (*observed*): set per bud while that bud is in the case
    /// (`0xe4`, i.e. charging at 100 %), clear while it is out (`0x64`).
    pub charging: bool,
}

const CHARGING_BIT: u8 = 0x80;

impl BatteryLevel {
    pub fn name(&self) -> Option<&'static str> {
        match self.component {
            1 => Some("left"),
            2 => Some("right"),
            3 => Some("case"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatteryError {
    Empty,
    Status(u8),
    Truncated {
        count: usize,
        bytes: usize,
    },
    /// The level byte, after removing the charging bit, exceeds 100.
    OutOfRange {
        component: u8,
        raw: u8,
    },
}

impl fmt::Display for BatteryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "battery reply has no payload"),
            Self::Status(status) => write!(f, "battery reply status {status:#04x}, expected 0x00"),
            Self::Truncated { count, bytes } => write!(
                f,
                "battery reply announces {count} entries but has {bytes} entry bytes"
            ),
            Self::OutOfRange { component, raw } => write!(
                f,
                "component {component} reports level byte {raw:#04x}, which is over 100 percent \
                 even without the charging bit"
            ),
        }
    }
}

impl std::error::Error for BatteryError {}

/// Parses a battery reply payload: `status count (component level){count}`, where `level`
/// is a percentage in bits 0-6 plus the charging bit. The status byte meaning
/// (`0x00` = OK) is *inferred*.
pub fn parse_battery(payload: &[u8]) -> Result<Vec<BatteryLevel>, BatteryError> {
    let (&status, rest) = payload.split_first().ok_or(BatteryError::Empty)?;
    if status != 0 {
        return Err(BatteryError::Status(status));
    }
    let (&count, entries) = rest.split_first().ok_or(BatteryError::Empty)?;
    let count = usize::from(count);
    if entries.len() != count * 2 {
        return Err(BatteryError::Truncated {
            count,
            bytes: entries.len(),
        });
    }
    entries
        .chunks(2)
        .map(|pair| {
            let (component, raw) = (pair[0], pair[1]);
            let percent = raw & !CHARGING_BIT;
            if percent > 100 {
                return Err(BatteryError::OutOfRange { component, raw });
            }
            Ok(BatteryLevel {
                component,
                percent,
                charging: raw & CHARGING_BIT != 0,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Replies captured from OnePlus Nord Buds 4.
    const HELLO_REPLY: [u8; 18] = [
        0xaa, 0x10, 0x00, 0x00, 0x00, 0x81, 0x23, 0x09, 0x00, 0x00, 0xff, 0x77, 0xd0, 0xab, 0x45,
        0x14, 0x02, 0x8e,
    ];
    const BATTERY_REPLY: [u8; 17] = [
        0xaa, 0x0f, 0x00, 0x00, 0x06, 0x81, 0x25, 0x08, 0x00, 0x00, 0x03, 0x01, 0x64, 0x02, 0x64,
        0x03, 0x00,
    ];

    #[test]
    fn battery_query_matches_the_bytes_verified_on_hardware() {
        assert_eq!(
            battery_query(),
            [0xaa, 0x07, 0x00, 0x00, 0x06, 0x01, 0x25, 0x00, 0x00]
        );
    }

    #[test]
    fn decodes_captured_replies() {
        let hello = Frame::decode(&HELLO_REPLY).unwrap();
        assert!(hello.answers(CATEGORY_SYSTEM, HELLO_SEQUENCE));
        assert_eq!(hello.payload.len(), 9);

        let battery = Frame::decode(&BATTERY_REPLY).unwrap();
        assert!(battery.answers(CATEGORY_BATTERY, BATTERY_SEQUENCE));
        assert!(!battery.answers(CATEGORY_BATTERY, HELLO_SEQUENCE));
        assert_eq!(battery.encode().unwrap(), BATTERY_REPLY);
        let levels = parse_battery(&battery.payload).unwrap();
        let named: Vec<_> = levels
            .iter()
            .map(|l| (l.name(), l.percent, l.charging))
            .collect();
        assert_eq!(
            named,
            [
                (Some("left"), 100, false),
                (Some("right"), 100, false),
                (Some("case"), 0, false)
            ]
        );
    }

    #[test]
    fn decodes_the_in_case_battery_reply() {
        // Captured from Nord Buds 4 inside the open case.
        let reply = [
            0xaa, 0x0f, 0x00, 0x00, 0x06, 0x81, 0x25, 0x08, 0x00, 0x00, 0x03, 0x01, 0xe4, 0x02,
            0xe4, 0x03, 0x3c,
        ];
        let frame = Frame::decode(&reply).unwrap();
        assert!(frame.answers(CATEGORY_BATTERY, BATTERY_SEQUENCE));
        let levels: Vec<_> = parse_battery(&frame.payload)
            .unwrap()
            .iter()
            .map(|l| (l.name(), l.percent, l.charging))
            .collect();
        assert_eq!(
            levels,
            [
                (Some("left"), 100, true),
                (Some("right"), 100, true),
                (Some("case"), 60, false)
            ]
        );
    }

    #[test]
    fn decodes_the_left_bud_only_in_case_reply() {
        // Captured from Nord Buds 4 with only the left bud in the open case.
        let reply = [
            0xaa, 0x0f, 0x00, 0x00, 0x06, 0x81, 0x25, 0x08, 0x00, 0x00, 0x03, 0x01, 0xe4, 0x02,
            0x64, 0x03, 0x3c,
        ];
        let frame = Frame::decode(&reply).unwrap();
        let levels: Vec<_> = parse_battery(&frame.payload)
            .unwrap()
            .iter()
            .map(|l| (l.name(), l.charging))
            .collect();
        assert_eq!(
            levels,
            [
                (Some("left"), true),
                (Some("right"), false),
                (Some("case"), false)
            ]
        );
    }

    #[test]
    fn charging_bit_is_separated_from_the_percentage() {
        // 0xe4 was reported for a bud in its case on Nord Buds 4.
        let levels = parse_battery(&[0x00, 0x02, 0x01, 0xe4, 0x03, 0x32]).unwrap();
        assert_eq!(
            levels,
            [
                BatteryLevel {
                    component: 1,
                    percent: 100,
                    charging: true
                },
                BatteryLevel {
                    component: 3,
                    percent: 50,
                    charging: false
                },
            ]
        );
    }

    #[test]
    fn rejects_malformed_frames() {
        assert_eq!(Frame::decode(&[0xaa; 4]), Err(DecodeError::TooShort(4)));
        let mut bad_start = BATTERY_REPLY;
        bad_start[0] = 0xab;
        assert_eq!(Frame::decode(&bad_start), Err(DecodeError::BadStart(0xab)));
        assert!(matches!(
            Frame::decode(&BATTERY_REPLY[..16]),
            Err(DecodeError::LengthMismatch {
                declared: 15,
                actual: 14
            })
        ));
        let mut bad_payload = BATTERY_REPLY;
        bad_payload[7] = 0x07;
        assert!(matches!(
            Frame::decode(&bad_payload),
            Err(DecodeError::PayloadMismatch {
                declared: 7,
                actual: 8
            })
        ));
        // HELLO's trailing byte lies outside its declared length.
        assert!(matches!(
            Frame::decode(&HELLO),
            Err(DecodeError::LengthMismatch { .. })
        ));
        let huge = Frame {
            payload: vec![0; 300],
            ..Frame::query(0, 0)
        };
        assert_eq!(huge.encode(), Err(DecodeError::PayloadTooLong(300)));
    }

    #[test]
    fn rejects_malformed_battery_payloads() {
        assert_eq!(parse_battery(&[]), Err(BatteryError::Empty));
        assert_eq!(parse_battery(&[0x00]), Err(BatteryError::Empty));
        assert_eq!(parse_battery(&[0x01, 0x00]), Err(BatteryError::Status(1)));
        assert_eq!(
            parse_battery(&[0x00, 0x02, 0x01, 0x64]),
            Err(BatteryError::Truncated { count: 2, bytes: 2 })
        );
        assert_eq!(
            parse_battery(&[0x00, 0x01, 0x01, 0x65]),
            Err(BatteryError::OutOfRange {
                component: 1,
                raw: 0x65
            })
        );
        // The charging bit is removed before the range check.
        assert_eq!(
            parse_battery(&[0x00, 0x01, 0x01, 0xe5]),
            Err(BatteryError::OutOfRange {
                component: 1,
                raw: 0xe5
            })
        );
        assert_eq!(parse_battery(&[0x00, 0x00]), Ok(vec![]));
        let unknown = BatteryLevel {
            component: 9,
            percent: 5,
            charging: false,
        };
        assert_eq!(unknown.name(), None);
    }
}

// --- Noise control -------------------------------------------------------------------------
//
// Frames below were captured from the HeyMelody iOS app driving Nord Buds 4, then sent by
// bluevia over BLE and answered by the same buds (with these sequence numbers).

pub const CATEGORY_NOISE_CONTROL: u8 = 0x04;
pub const CATEGORY_SETTINGS: u8 = 0x0c;
pub const COMMAND_SET: u8 = 0x04;
pub const COMMAND_SET_REPLY: u8 = 0x84;
/// Sequence numbers of the hardware-verified noise-control exchange.
pub const NOISE_QUERY_SEQUENCE: u8 = 0x40;
pub const NOISE_SET_SEQUENCE: u8 = 0x41;
pub const NOISE_VERIFY_SEQUENCE: u8 = 0x42;
pub const NOISE_VERIFY_AGAIN_SEQUENCE: u8 = 0x44;

/// Selector of the settings query that returns the noise mode (*observed*: the reply's
/// value tracks every mode change).
const NOISE_SETTING: [u8; 2] = [0x01, 0x01];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    /// Byte sent to set this mode (*observed* in HeyMelody traffic).
    pub fn set_byte(self) -> u8 {
        match self {
            Self::On => 0x01,
            Self::Transparency => 0x02,
            Self::Off => 0x04,
        }
    }

    /// Mode for a byte the buds report (*observed*: each mode set by bluevia was read back
    /// as `0x01` on, `0x10` transparency and `0x04` off). Transparency is set with `0x02`
    /// but reported as `0x10`.
    pub fn from_reported(byte: u8) -> Option<Self> {
        match byte {
            0x01 => Some(Self::On),
            0x10 => Some(Self::Transparency),
            0x04 => Some(Self::Off),
            _ => None,
        }
    }
}

/// `aa 09 00 00 0c 01 SEQ 02 00 01 01`
pub fn noise_mode_query(sequence: u8) -> Vec<u8> {
    Frame {
        category: CATEGORY_SETTINGS,
        command: COMMAND_QUERY,
        sequence,
        payload: NOISE_SETTING.to_vec(),
    }
    .encode()
    .expect("a two-byte payload always fits")
}

/// `aa 0a 00 00 04 04 SEQ 03 00 01 01 MODE`
pub fn noise_mode_set(mode: NoiseMode, sequence: u8) -> Vec<u8> {
    Frame {
        category: CATEGORY_NOISE_CONTROL,
        command: COMMAND_SET,
        sequence,
        payload: vec![0x01, 0x01, mode.set_byte()],
    }
    .encode()
    .expect("a three-byte payload always fits")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoiseError {
    /// The reply payload does not have the observed layout.
    Malformed(Vec<u8>),
    Status(u8),
}

impl fmt::Display for NoiseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(payload) => {
                write!(f, "unexpected noise-control reply payload {payload:02x?}")
            }
            Self::Status(status) => {
                write!(f, "buds rejected the request with status {status:#04x}")
            }
        }
    }
}

impl std::error::Error for NoiseError {}

/// Reported mode byte from a settings-query reply payload: `00 01 01 MODE`.
pub fn parse_noise_mode(payload: &[u8]) -> Result<u8, NoiseError> {
    match payload {
        [0x00, 0x01, 0x01, mode] => Ok(*mode),
        [status, ..] if *status != 0 => Err(NoiseError::Status(*status)),
        _ => Err(NoiseError::Malformed(payload.to_vec())),
    }
}

/// Acknowledgement of a set: payload `00` on success (*observed*).
pub fn parse_set_reply(payload: &[u8]) -> Result<(), NoiseError> {
    match payload {
        [0x00] => Ok(()),
        [status] => Err(NoiseError::Status(*status)),
        _ => Err(NoiseError::Malformed(payload.to_vec())),
    }
}

#[cfg(test)]
mod noise_tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    #[test]
    fn frames_match_the_bytes_verified_on_hardware() {
        assert_eq!(
            noise_mode_query(NOISE_QUERY_SEQUENCE),
            hex("aa 09 00 00 0c 01 40 02 00 01 01")
        );
        assert_eq!(
            noise_mode_set(NoiseMode::Transparency, NOISE_SET_SEQUENCE),
            hex("aa 0a 00 00 04 04 41 03 00 01 01 02")
        );
        assert_eq!(
            noise_mode_set(NoiseMode::On, 0x43),
            hex("aa 0a 00 00 04 04 43 03 00 01 01 01")
        );
        // Captured from HeyMelody: off with its own sequence number.
        assert_eq!(
            noise_mode_set(NoiseMode::Off, 0xc1),
            hex("aa 0a 00 00 04 04 c1 03 00 01 01 04")
        );
    }

    #[test]
    fn parses_captured_replies() {
        let query = Frame::decode(&hex("aa 0b 00 00 0c 81 42 04 00 00 01 01 10")).unwrap();
        assert!(query.is_reply(CATEGORY_SETTINGS, COMMAND_REPLY, 0x42));
        let mode = parse_noise_mode(&query.payload).unwrap();
        assert_eq!(
            NoiseMode::from_reported(mode),
            Some(NoiseMode::Transparency)
        );

        let ack = Frame::decode(&hex("aa 08 00 00 04 84 41 01 00 00")).unwrap();
        assert!(ack.is_reply(
            CATEGORY_NOISE_CONTROL,
            COMMAND_SET_REPLY,
            NOISE_SET_SEQUENCE
        ));
        assert_eq!(parse_set_reply(&ack.payload), Ok(()));
    }

    #[test]
    fn set_and_reported_bytes_differ_only_for_transparency() {
        for mode in NoiseMode::ALL {
            let reported = if mode == NoiseMode::Transparency {
                0x10
            } else {
                mode.set_byte()
            };
            assert_eq!(NoiseMode::from_reported(reported), Some(mode));
        }
        assert_eq!(NoiseMode::from_reported(0x02), None);
    }

    #[test]
    fn rejects_unexpected_replies() {
        assert_eq!(parse_noise_mode(&[0x05]), Err(NoiseError::Status(5)));
        assert!(matches!(
            parse_noise_mode(&[0x00, 0x02, 0x03, 0x06]),
            Err(NoiseError::Malformed(_))
        ));
        assert_eq!(parse_set_reply(&[0x01]), Err(NoiseError::Status(1)));
        assert!(matches!(
            parse_set_reply(&[]),
            Err(NoiseError::Malformed(_))
        ));
    }
}

// --- Gestures --------------------------------------------------------------------------------
//
// Query and reply captured from HeyMelody (iOS) on Nord Buds 4. Meanings come from matching
// the 24-entry reply against HeyMelody's "Ohrhörersteuerung" screen for both buds.

pub const CATEGORY_GESTURES: u8 = 0x08;
/// HeyMelody's sequence number for this query, kept so the frame is byte-identical.
pub const GESTURE_SEQUENCE: u8 = 0xa0;

/// `aa 07 00 00 08 01 a0 00 00`
pub fn gesture_query() -> Vec<u8> {
    Frame::query(CATEGORY_GESTURES, GESTURE_SEQUENCE)
        .encode()
        .expect("an empty payload always fits")
}

/// One gesture assignment: `side context gesture action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GestureBinding {
    pub side: u8,
    pub context: u8,
    pub gesture: u8,
    pub action: u8,
}

impl GestureBinding {
    /// `01` left, `02` right (*observed*: same IDs as the battery components).
    pub fn side_name(&self) -> Option<&'static str> {
        match self.side {
            0x01 => Some("left"),
            0x02 => Some("right"),
            _ => None,
        }
    }

    /// `01` while not in a call, `06` during a call (*observed* against HeyMelody).
    pub fn context_name(&self) -> Option<&'static str> {
        match self.context {
            0x01 => Some("not in a call"),
            0x06 => Some("in a call"),
            _ => None,
        }
    }

    /// Gestures `01`-`03` match HeyMelody directly. `04` (press and hold) and `06` (touch
    /// and hold longer) are deduced from the screen order and the call context. `05` does
    /// not appear in HeyMelody for this model.
    pub fn gesture_name(&self) -> Option<&'static str> {
        match self.gesture {
            0x01 => Some("single tap"),
            0x02 => Some("double tap"),
            0x03 => Some("triple tap"),
            0x04 => Some("press and hold"),
            0x06 => Some("touch and hold longer"),
            _ => None,
        }
    }

    /// Actions shown by HeyMelody for this model (*observed*).
    pub fn action_name(&self) -> Option<&'static str> {
        match self.action {
            0x00 => Some("none"),
            0x05 => Some("previous song"),
            0x06 => Some("next song"),
            0x08 => Some("noise cancelling / transparency"),
            0x1c => Some("reject/end call"),
            0x1d => Some("answer/end call"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GestureError {
    Empty,
    Status(u8),
    Truncated { count: usize, bytes: usize },
}

impl fmt::Display for GestureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "gesture reply has no payload"),
            Self::Status(status) => write!(f, "gesture reply status {status:#04x}, expected 0x00"),
            Self::Truncated { count, bytes } => write!(
                f,
                "gesture reply announces {count} entries but has {bytes} entry bytes"
            ),
        }
    }
}

impl std::error::Error for GestureError {}

/// Parses a gesture reply payload: `status count (side context gesture action){count}`.
pub fn parse_gestures(payload: &[u8]) -> Result<Vec<GestureBinding>, GestureError> {
    let (&status, rest) = payload.split_first().ok_or(GestureError::Empty)?;
    if status != 0 {
        return Err(GestureError::Status(status));
    }
    let (&count, entries) = rest.split_first().ok_or(GestureError::Empty)?;
    let count = usize::from(count);
    if entries.len() != count * 4 {
        return Err(GestureError::Truncated {
            count,
            bytes: entries.len(),
        });
    }
    Ok(entries
        .chunks(4)
        .map(|entry| GestureBinding {
            side: entry[0],
            context: entry[1],
            gesture: entry[2],
            action: entry[3],
        })
        .collect())
}

#[cfg(test)]
mod gesture_tests {
    use super::*;

    /// Full reply captured from HeyMelody on Nord Buds 4.
    const REPLY: &str = "aa 69 00 00 08 81 a0 62 00 00 18 01 01 01 00 01 01 02 06 01 01 03 05 \
        01 01 04 08 01 01 05 00 01 01 06 00 02 01 01 00 02 01 02 06 02 01 03 05 02 01 04 08 \
        02 01 05 00 02 01 06 00 01 06 01 00 01 06 02 1d 01 06 03 00 01 06 04 00 01 06 05 00 \
        01 06 06 1c 02 06 01 00 02 06 02 1d 02 06 03 00 02 06 04 00 02 06 05 00 02 06 06 1c";

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    #[test]
    fn query_matches_heymelody() {
        assert_eq!(gesture_query(), hex("aa 07 00 00 08 01 a0 00 00"));
    }

    #[test]
    fn parses_the_captured_table() {
        let frame = Frame::decode(&hex(REPLY)).unwrap();
        assert!(frame.answers(CATEGORY_GESTURES, GESTURE_SEQUENCE));
        let bindings = parse_gestures(&frame.payload).unwrap();
        assert_eq!(bindings.len(), 24);
        let named = |side, context, gesture| {
            bindings
                .iter()
                .find(|b| b.side == side && b.context == context && b.gesture == gesture)
                .and_then(GestureBinding::action_name)
        };
        // HeyMelody: double tap = Weiter, triple tap = Zurück, press and hold = ANC.
        for side in [0x01, 0x02] {
            assert_eq!(named(side, 0x01, 0x01), Some("none"));
            assert_eq!(named(side, 0x01, 0x02), Some("next song"));
            assert_eq!(named(side, 0x01, 0x03), Some("previous song"));
            assert_eq!(
                named(side, 0x01, 0x04),
                Some("noise cancelling / transparency")
            );
            assert_eq!(named(side, 0x06, 0x02), Some("answer/end call"));
            assert_eq!(named(side, 0x06, 0x06), Some("reject/end call"));
        }
        let unnamed = bindings.iter().find(|b| b.gesture == 0x05).unwrap();
        assert_eq!(unnamed.gesture_name(), None);
        assert_eq!(unnamed.side_name(), Some("left"));
        assert_eq!(unnamed.context_name(), Some("not in a call"));
    }

    #[test]
    fn rejects_malformed_payloads() {
        assert_eq!(parse_gestures(&[]), Err(GestureError::Empty));
        assert_eq!(parse_gestures(&[0x02, 0x00]), Err(GestureError::Status(2)));
        assert_eq!(
            parse_gestures(&[0x00, 0x02, 0x01, 0x01, 0x01, 0x00]),
            Err(GestureError::Truncated { count: 2, bytes: 4 })
        );
        assert_eq!(parse_gestures(&[0x00, 0x00]), Ok(vec![]));
    }
}
