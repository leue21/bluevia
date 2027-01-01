//! OPO control protocol used by OnePlus and OPPO earbuds (HeyMelody's protocol). Pure byte
//! logic: no I/O.
//!
//! Evidence: replies decoded here were captured from OnePlus Nord Buds 4, both from
//! HeyMelody on iOS and from bluevia over BLE. The wire layout below (varint length,
//! fragment kinds, 16-bit commands with a response bit) and the command numbers agree with
//! the protocol facts documented by PairFree (GPL-3.0, github.com/Omega-Destroyer/PairFree,
//! commit 643a992a3025), which derived them from HeyMelody 117.6.6. This is an independent
//! implementation; no PairFree code or data is included. Meanings marked *observed* are
//! backed by hardware replies; *inferred* ones are not yet.
//!
//! Wire frame:
//!
//! ```text
//! aa LEN... KIND 00 [INDEX] INNER
//! ```
//!
//! `LEN` is a little-endian base-128 varint (one or two bytes) counting every byte after it.
//! The low two bits of `KIND` say whether `INNER` is a whole packet (`0`) or the first (`1`),
//! a middle (`2`) or the last (`3`) fragment of one; fragments carry an `INDEX` byte counting
//! from zero. Other `KIND` bits are ignored. The reassembled inner packet is:
//!
//! ```text
//! CMD_LO CMD_HI SEQ PLEN_LO PLEN_HI PAYLOAD...
//! ```
//!
//! Replies set bit 15 of the command and echo the sequence number. There is no checksum.

use std::fmt;

pub mod session;

/// GATT service carrying the protocol (also the serial-port UUID on Classic transports).
pub const SERVICE: u128 = 0x0000079a_d102_11e1_9b23_00025b00a5a5;
/// Commands are written here, without response.
pub const COMMAND: u128 = 0x0100079a_d102_11e1_9b23_00025b00a5a5;
/// Replies arrive here as notifications.
pub const RESPONSE: u128 = 0x0200079a_d102_11e1_9b23_00025b00a5a5;

/// Command numbers used by bluevia. A reply has the same number plus [`RESPONSE_BIT`].
pub mod command {
    /// Capability bitmap (sent first; HeyMelody's opening request).
    pub const CAPABILITIES: u16 = 0x0100;
    pub const EQ_PRESET: u16 = 0x010f;
    pub const SET_EQ_PRESET: u16 = 0x0406;
    /// Product identifier (three little-endian bytes after status).
    pub const PRODUCT: u16 = 0x0103;
    pub const BATTERY: u16 = 0x0106;
    /// Tap-gesture assignments.
    pub const KEYS: u16 = 0x0108;
    /// Typed setting read; with payload `01 01` the current noise mode.
    pub const TYPED_NOISE: u16 = 0x010c;
    pub const SET_NOISE: u16 = 0x0404;
    /// Sent by the buds on their own; the first payload byte says what changed
    /// (*observed* in HeyMelody traffic, see [`parse_notification`]).
    pub const NOTIFY: u16 = 0x0204;
}

pub const RESPONSE_BIT: u16 = 0x8000;

const START: u8 = 0xaa;
const KIND_MASK: u8 = 0x03;
const SINGLE: u8 = 0;
const FIRST: u8 = 1;
const MIDDLE: u8 = 2;
const LAST: u8 = 3;
/// Bound on a reassembled inner packet; generous for settings traffic.
pub const MAX_INNER: usize = 4096;
const INNER_HEADER: usize = 5;

/// Capability query with an empty payload. A historical Nord Buds 4 capture included
/// an extra byte outside the declared length; Enco Air4 silently rejects that padding.
pub const CAPABILITIES_QUERY: [u8; 9] = [0xaa, 0x07, 0x00, 0x00, 0x00, 0x01, 0x23, 0x00, 0x00];
pub const CAPABILITIES_SEQUENCE: u8 = 0x23;
pub const BATTERY_SEQUENCE: u8 = 0x25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Command number, including [`RESPONSE_BIT`] on replies.
    pub command: u16,
    pub sequence: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    TooShort(usize),
    BadStart(u8),
    /// The varint length is malformed, non-canonical or out of range.
    BadLength,
    LengthMismatch {
        declared: usize,
        actual: usize,
    },
    /// `decode` handles whole packets only; use [`Reassembler`] for fragments.
    Fragmented,
    PayloadMismatch {
        declared: usize,
        actual: usize,
    },
    PayloadTooLong(usize),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "frame is only {n} bytes"),
            Self::BadStart(b) => write!(f, "frame starts with {b:#04x}, expected 0xaa"),
            Self::BadLength => write!(f, "frame length field is malformed or out of range"),
            Self::LengthMismatch { declared, actual } => write!(
                f,
                "frame declares {declared} bytes after its length field but has {actual}"
            ),
            Self::Fragmented => write!(f, "frame is a fragment of a larger packet"),
            Self::PayloadMismatch { declared, actual } => write!(
                f,
                "packet declares a {declared}-byte payload but carries {actual}"
            ),
            Self::PayloadTooLong(n) => write!(f, "payload of {n} bytes exceeds {MAX_INNER}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Encodes `length` as a one- or two-byte varint.
fn encode_length(length: usize, out: &mut Vec<u8>) {
    if length < 0x80 {
        out.push(length as u8);
    } else {
        out.push((length & 0x7f) as u8 | 0x80);
        out.push((length >> 7) as u8);
    }
}

/// Reads the varint length after the start byte: `Some(Ok((length, bytes_used)))`, `None`
/// when more input is needed.
fn read_length(bytes: &[u8]) -> Option<Result<(usize, usize), DecodeError>> {
    let first = *bytes.first()?;
    if first & 0x80 == 0 {
        return Some(check_length(usize::from(first), 1));
    }
    let second = *bytes.get(1)?;
    if second & 0x80 != 0 {
        return Some(Err(DecodeError::BadLength));
    }
    let length = usize::from(first & 0x7f) | usize::from(second) << 7;
    if length < 0x80 {
        return Some(Err(DecodeError::BadLength)); // non-canonical
    }
    Some(check_length(length, 2))
}

fn check_length(length: usize, used: usize) -> Result<(usize, usize), DecodeError> {
    if (2..=MAX_INNER + 3).contains(&length) {
        Ok((length, used))
    } else {
        Err(DecodeError::BadLength)
    }
}

fn decode_inner(inner: &[u8]) -> Result<Frame, DecodeError> {
    if inner.len() < INNER_HEADER {
        return Err(DecodeError::TooShort(inner.len()));
    }
    let declared = usize::from(u16::from_le_bytes([inner[3], inner[4]]));
    let payload = &inner[INNER_HEADER..];
    if declared != payload.len() {
        return Err(DecodeError::PayloadMismatch {
            declared,
            actual: payload.len(),
        });
    }
    Ok(Frame {
        command: u16::from_le_bytes([inner[0], inner[1]]),
        sequence: inner[2],
        payload: payload.to_vec(),
    })
}

impl Frame {
    pub fn new(command: u16, sequence: u8, payload: Vec<u8>) -> Self {
        Self {
            command,
            sequence,
            payload,
        }
    }

    pub fn query(command: u16, sequence: u8) -> Self {
        Self::new(command, sequence, Vec::new())
    }

    pub fn is_response(&self) -> bool {
        self.command & RESPONSE_BIT != 0
    }

    /// Whether this is the reply to `command` sent with `sequence`.
    pub fn answers(&self, command: u16, sequence: u8) -> bool {
        self.command == command | RESPONSE_BIT && self.sequence == sequence
    }

    /// Encodes the packet as one unfragmented frame.
    pub fn encode(&self) -> Result<Vec<u8>, DecodeError> {
        let payload = self.payload.len();
        if INNER_HEADER + payload > MAX_INNER {
            return Err(DecodeError::PayloadTooLong(payload));
        }
        let mut bytes = vec![START];
        encode_length(2 + INNER_HEADER + payload, &mut bytes);
        bytes.extend_from_slice(&[SINGLE, 0x00]);
        bytes.extend_from_slice(&self.command.to_le_bytes());
        bytes.push(self.sequence);
        bytes.extend_from_slice(&(payload as u16).to_le_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    /// Decodes exactly one unfragmented frame that fills `bytes`.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let (&start, rest) = bytes.split_first().ok_or(DecodeError::TooShort(0))?;
        if start != START {
            return Err(DecodeError::BadStart(start));
        }
        let (length, used) = read_length(rest).ok_or(DecodeError::TooShort(bytes.len()))??;
        let body = &rest[used..];
        if body.len() != length {
            return Err(DecodeError::LengthMismatch {
                declared: length,
                actual: body.len(),
            });
        }
        if body[0] & KIND_MASK != SINGLE {
            return Err(DecodeError::Fragmented);
        }
        decode_inner(&body[2..])
    }
}

/// Turns a byte stream (notifications or serial reads, in any chunking) into packets.
/// Reassembles numbered fragments; skips bytes that cannot start a valid frame and drops
/// fragment sequences that arrive out of order or grow past [`MAX_INNER`].
#[derive(Debug, Default)]
pub struct Reassembler {
    pending: Vec<u8>,
    fragments: Option<(Vec<u8>, u8)>,
}

impl Reassembler {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Frame> {
        self.pending.extend_from_slice(bytes);
        let mut frames = Vec::new();
        loop {
            let Some(start) = self.pending.iter().position(|&b| b == START) else {
                self.pending.clear();
                break;
            };
            self.pending.drain(..start);
            let (length, used) = match read_length(&self.pending[1..]) {
                None => break,
                Some(Err(_)) => {
                    self.skip_start();
                    continue;
                }
                Some(Ok(found)) => found,
            };
            let total = 1 + used + length;
            if self.pending.len() < total {
                break;
            }
            let body: Vec<u8> = self.pending[1 + used..total].to_vec();
            self.pending.drain(..total);
            if let Some(frame) = self.accept(&body) {
                frames.push(frame);
            }
        }
        frames
    }

    /// Drops a start byte that did not begin a valid frame, and any partial fragments.
    fn skip_start(&mut self) {
        self.pending.remove(0);
        self.fragments = None;
    }

    fn accept(&mut self, body: &[u8]) -> Option<Frame> {
        match body[0] & KIND_MASK {
            SINGLE => {
                self.fragments = None;
                decode_inner(&body[2..]).ok()
            }
            kind => {
                let (&index, piece) = body.get(2..)?.split_first()?;
                if kind == FIRST {
                    self.fragments = (index == 0).then(|| (piece.to_vec(), 1));
                    return None;
                }
                let (mut buffer, next) = self.fragments.take()?;
                if index != next || buffer.len() + piece.len() > MAX_INNER {
                    return None;
                }
                buffer.extend_from_slice(piece);
                match kind {
                    MIDDLE => {
                        self.fragments = Some((buffer, next.wrapping_add(1)));
                        None
                    }
                    LAST => decode_inner(&buffer).ok(),
                    _ => unreachable!("kind is masked to two bits"),
                }
            }
        }
    }
}

/// Capability bits set in a capabilities reply payload: a status byte (`00`), then a bitmap
/// with bit 0 as the least significant bit of the first byte.
pub fn capability_bits(payload: &[u8]) -> Option<Vec<usize>> {
    let (&status, bitmap) = payload.split_first()?;
    if status != 0 {
        return None;
    }
    Some(
        (0..bitmap.len() * 8)
            .filter(|bit| bitmap[bit / 8] & (1 << (bit % 8)) != 0)
            .collect(),
    )
}

pub fn battery_query() -> Vec<u8> {
    Frame::query(command::BATTERY, BATTERY_SEQUENCE)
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
    parse_battery_records(rest)
}

/// `count (component level){count}`, shared by the battery reply and notification.
fn parse_battery_records(records: &[u8]) -> Result<Vec<BatteryLevel>, BatteryError> {
    let (&count, entries) = records.split_first().ok_or(BatteryError::Empty)?;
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
    const CAPABILITIES_REPLY: [u8; 18] = [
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
        let capabilities = Frame::decode(&CAPABILITIES_REPLY).unwrap();
        assert!(capabilities.answers(command::CAPABILITIES, CAPABILITIES_SEQUENCE));
        assert_eq!(capabilities.payload.len(), 9);

        let battery = Frame::decode(&BATTERY_REPLY).unwrap();
        assert!(battery.answers(command::BATTERY, BATTERY_SEQUENCE));
        assert!(!battery.answers(command::BATTERY, CAPABILITIES_SEQUENCE));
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
        assert!(frame.answers(command::BATTERY, BATTERY_SEQUENCE));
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
        assert_eq!(Frame::decode(&[0xaa]), Err(DecodeError::TooShort(1)));
        // Two continuation bits in a row: not a one- or two-byte varint.
        assert_eq!(Frame::decode(&[0xaa; 4]), Err(DecodeError::BadLength));
        // Non-canonical: a two-byte varint for a length below 128.
        assert_eq!(
            Frame::decode(&[0xaa, 0x87, 0x00, 0x00, 0x00]),
            Err(DecodeError::BadLength)
        );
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
        // Bytes outside a frame's declared length are not part of the request.
        let mut padded = CAPABILITIES_QUERY.to_vec();
        padded.push(0x12);
        assert!(matches!(
            Frame::decode(&padded),
            Err(DecodeError::LengthMismatch { .. })
        ));
        let mut fragment = BATTERY_REPLY;
        fragment[2] = FIRST;
        assert_eq!(Frame::decode(&fragment), Err(DecodeError::Fragmented));
        let huge = Frame::new(0, 0, vec![0; MAX_INNER]);
        assert_eq!(huge.encode(), Err(DecodeError::PayloadTooLong(MAX_INNER)));
    }

    #[test]
    fn capability_query_is_one_complete_frame_without_padding() {
        let request = Frame::new(command::CAPABILITIES, CAPABILITIES_SEQUENCE, Vec::new());
        assert_eq!(CAPABILITIES_QUERY.to_vec(), request.encode().unwrap());
        assert_eq!(Frame::decode(&CAPABILITIES_QUERY).unwrap(), request);
    }

    #[test]
    fn long_frames_use_a_two_byte_length() {
        let frame = Frame::new(command::KEYS | RESPONSE_BIT, 0x07, vec![0x5a; 200]);
        let bytes = frame.encode().unwrap();
        // 2 kind bytes + 5 header bytes + 200 payload = 207 = 0x4f | 0x80, then 0x01.
        assert_eq!(&bytes[..4], &[0xaa, 0xcf, 0x01, 0x00]);
        assert_eq!(Frame::decode(&bytes), Ok(frame.clone()));
        assert_eq!(Reassembler::default().feed(&bytes), [frame]);
    }

    #[test]
    fn reassembler_handles_chunking_noise_and_fragments() {
        let battery = Frame::decode(&BATTERY_REPLY).unwrap();
        let capabilities = Frame::decode(&CAPABILITIES_REPLY).unwrap();
        // Two frames split at odd places, with noise before and between them.
        let mut stream = vec![0x01, 0x02];
        stream.extend_from_slice(&BATTERY_REPLY);
        stream.push(0x12);
        stream.extend_from_slice(&CAPABILITIES_REPLY);
        let mut reassembler = Reassembler::default();
        let mut frames = Vec::new();
        for chunk in stream.chunks(5) {
            frames.extend(reassembler.feed(chunk));
        }
        assert_eq!(frames, [battery.clone(), capabilities]);

        // The battery reply's inner packet sent as three numbered fragments.
        let inner = &BATTERY_REPLY[4..];
        let fragment = |kind: u8, index: u8, piece: &[u8]| {
            let mut bytes = vec![0xaa, (3 + piece.len()) as u8, kind, 0x00, index];
            bytes.extend_from_slice(piece);
            bytes
        };
        let mut reassembler = Reassembler::default();
        assert!(
            reassembler
                .feed(&fragment(FIRST, 0, &inner[..4]))
                .is_empty()
        );
        assert!(
            reassembler
                .feed(&fragment(MIDDLE, 1, &inner[4..9]))
                .is_empty()
        );
        assert_eq!(
            reassembler.feed(&fragment(LAST, 2, &inner[9..])),
            std::slice::from_ref(&battery)
        );
        // Out of order: dropped, and the next whole frame still decodes.
        assert!(
            reassembler
                .feed(&fragment(FIRST, 0, &inner[..4]))
                .is_empty()
        );
        assert!(reassembler.feed(&fragment(LAST, 2, &inner[4..])).is_empty());
        assert_eq!(reassembler.feed(&BATTERY_REPLY), [battery]);
    }

    #[test]
    fn capability_bits_of_the_nord_buds_4_reply() {
        let frame = Frame::decode(&CAPABILITIES_REPLY).unwrap();
        let bits = capability_bits(&frame.payload).unwrap();
        // Bits behind commands bluevia uses: battery (1), keys (3), noise mode (8).
        for bit in [1, 3, 8] {
            assert!(bits.contains(&bit), "bit {bit} missing from {bits:?}");
        }
        assert_eq!(capability_bits(&[0x01, 0xff]), None);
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

/// Model-specific noise-mode bytes; Air4 differs from Nord Buds 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NoiseProfile {
    #[default]
    Unknown,
    NordBuds4,
    EncoAir4,
    /// Experimental masks. A read mapping never authorizes a write.
    ReadOnlyAnc1,
    ReadOnlyAnc2,
}

pub struct DeviceProfile {
    pub name: &'static str,
    pub product_id: u32,
    pub noise: NoiseProfile,
}

pub const DEVICE_PROFILES: [DeviceProfile; 2] = [
    DeviceProfile {
        name: "OnePlus Nord Buds 4",
        product_id: 0x067014,
        noise: NoiseProfile::NordBuds4,
    },
    DeviceProfile {
        name: "OPPO Enco Air4",
        product_id: 0x069010,
        noise: NoiseProfile::EncoAir4,
    },
];

mod experimental;
pub use experimental::EXPERIMENTAL_PROFILES;

impl NoiseProfile {
    pub fn is_read_only(self) -> bool {
        matches!(self, Self::ReadOnlyAnc1 | Self::ReadOnlyAnc2)
    }

    /// Names of the equalizer presets by index, which means something else in each product
    /// family; empty when unknown.
    pub fn presets(self) -> &'static [&'static str] {
        match self {
            Self::NordBuds4 => &["Balanced", "Serenade", "Bass Mode"],
            Self::EncoAir4 => &["Original Sound", "Bass Boost", "Clear Vocals"],
            Self::Unknown | Self::ReadOnlyAnc1 | Self::ReadOnlyAnc2 => &[],
        }
    }

    pub fn for_name(name: Option<&str>) -> Self {
        DEVICE_PROFILES
            .iter()
            .chain(EXPERIMENTAL_PROFILES)
            .find(|profile| name.is_some_and(|name| name.eq_ignore_ascii_case(profile.name)))
            .map_or(Self::Unknown, |profile| profile.noise)
    }

    pub fn for_product_id(product_id: u32) -> Self {
        DEVICE_PROFILES
            .iter()
            .chain(EXPERIMENTAL_PROFILES)
            .find(|profile| profile.product_id == product_id)
            .map_or(Self::Unknown, |profile| profile.noise)
    }

    pub fn set_byte(self, mode: NoiseMode) -> Option<u8> {
        match (self, mode) {
            (Self::Unknown | Self::ReadOnlyAnc1 | Self::ReadOnlyAnc2, _) => None,
            (Self::EncoAir4, NoiseMode::On) => Some(0x01),
            (Self::EncoAir4, NoiseMode::Off) => Some(0x02),
            _ => Some(mode.set_byte()),
        }
    }

    pub fn from_reported(self, byte: u8) -> Option<NoiseMode> {
        match self {
            Self::Unknown => None,
            Self::NordBuds4 => NoiseMode::from_reported(byte),
            Self::ReadOnlyAnc2 => match byte {
                0x01 => Some(NoiseMode::Off),
                0x02 => Some(NoiseMode::On),
                0x04 => Some(NoiseMode::Transparency),
                _ => None,
            },
            Self::EncoAir4 | Self::ReadOnlyAnc1 => match byte {
                0x01 => Some(NoiseMode::On),
                0x02 => Some(NoiseMode::Off),
                0x04 => Some(NoiseMode::Transparency),
                _ => None,
            },
        }
    }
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
            Self::On => 0x02,
            Self::Transparency => 0x04,
            Self::Off => 0x01,
        }
    }

    /// Mode for a byte the buds report. The byte is a bitmap of the mode's index (facts
    /// from HeyMelody via PairFree; meanings *confirmed* against HeyMelody on Nord Buds 4,
    /// 2026-11-30): `0x01` off, `0x04` transparency, and noise cancelling as `0x02` or, on
    /// Nord Buds 4, `0x10` (*observed* after setting noise cancelling with `0x02`; presumably
    /// the bit of the noise-cancelling sub-mode the buds choose). Other bits are unknown.
    pub fn from_reported(byte: u8) -> Option<Self> {
        match byte {
            0x02 | 0x10 => Some(Self::On),
            0x04 => Some(Self::Transparency),
            0x01 => Some(Self::Off),
            _ => None,
        }
    }
}

/// `aa 09 00 00 0c 01 SEQ 02 00 01 01`
pub fn noise_mode_query(sequence: u8) -> Vec<u8> {
    Frame::new(command::TYPED_NOISE, sequence, NOISE_SETTING.to_vec())
        .encode()
        .expect("a two-byte payload always fits")
}

/// `aa 0a 00 00 04 04 SEQ 03 00 01 01 MODE`
pub fn noise_mode_set(mode: NoiseMode, sequence: u8) -> Vec<u8> {
    noise_mode_set_with_profile(mode, sequence, NoiseProfile::NordBuds4)
        .expect("the Nord Buds 4 mapping is known")
}

pub fn noise_mode_set_with_profile(
    mode: NoiseMode,
    sequence: u8,
    profile: NoiseProfile,
) -> Option<Vec<u8>> {
    Some(
        Frame::new(
            command::SET_NOISE,
            sequence,
            vec![0x01, 0x01, profile.set_byte(mode)?],
        )
        .encode()
        .expect("a three-byte payload always fits"),
    )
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

/// A change the buds report on their own with [`command::NOTIFY`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notification {
    /// Subtype `01`: `01 count (component level){count}`, the battery reply's records
    /// without its status byte (*observed*: `01 03 01 64 02 64 03 00` from Nord Buds 4).
    Battery(Vec<BatteryLevel>),
    /// Subtype `03`: `03 01 01 MODE`, the reported noise-mode byte (*observed*: `01`, `04`
    /// and `10`, the same values the mode query reports).
    Noise(u8),
}

/// Parses a [`command::NOTIFY`] payload. Other subtypes (`06` carries the phone's name)
/// and malformed payloads yield `None`.
pub fn parse_notification(payload: &[u8]) -> Option<Notification> {
    match payload {
        [0x01, records @ ..] => parse_battery_records(records)
            .ok()
            .map(Notification::Battery),
        [0x03, 0x01, 0x01, mode] => Some(Notification::Noise(*mode)),
        _ => None,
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
mod notification_tests {
    use super::*;

    #[test]
    fn parses_battery_and_noise_pushes_and_ignores_other_subtypes() {
        // Payloads of 0x0204 frames from HeyMelody traffic with Nord Buds 4.
        let Some(Notification::Battery(levels)) =
            parse_notification(&[0x01, 0x03, 0x01, 0x64, 0x02, 0x64, 0x03, 0x00])
        else {
            panic!("expected a battery notification");
        };
        assert_eq!(levels.len(), 3);
        assert_eq!((levels[0].component, levels[0].percent), (1, 100));
        assert_eq!(
            parse_notification(&[0x03, 0x01, 0x01, 0x10]),
            Some(Notification::Noise(0x10))
        );
        assert_eq!(parse_notification(&[0x06, 0x01, 0xc3]), None);
        assert_eq!(parse_notification(&[0x01, 0x02, 0x01]), None);
        assert_eq!(parse_notification(&[]), None);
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
            noise_mode_set(NoiseMode::On, NOISE_SET_SEQUENCE),
            hex("aa 0a 00 00 04 04 41 03 00 01 01 02")
        );
        assert_eq!(
            noise_mode_set(NoiseMode::Off, 0x43),
            hex("aa 0a 00 00 04 04 43 03 00 01 01 01")
        );
        // Captured from HeyMelody: transparency with its own sequence number.
        assert_eq!(
            noise_mode_set(NoiseMode::Transparency, 0xc1),
            hex("aa 0a 00 00 04 04 c1 03 00 01 01 04")
        );
    }

    #[test]
    fn parses_captured_replies() {
        let query = Frame::decode(&hex("aa 0b 00 00 0c 81 42 04 00 00 01 01 10")).unwrap();
        assert!(query.answers(command::TYPED_NOISE, 0x42));
        let mode = parse_noise_mode(&query.payload).unwrap();
        assert_eq!(NoiseMode::from_reported(mode), Some(NoiseMode::On));

        let ack = Frame::decode(&hex("aa 08 00 00 04 84 41 01 00 00")).unwrap();
        assert!(ack.answers(command::SET_NOISE, NOISE_SET_SEQUENCE));
        assert_eq!(parse_set_reply(&ack.payload), Ok(()));
    }

    #[test]
    fn set_and_reported_bytes_differ_only_for_noise_cancelling() {
        for mode in NoiseMode::ALL {
            assert_eq!(NoiseMode::from_reported(mode.set_byte()), Some(mode));
        }
        // Nord Buds 4 report noise cancelling, set with 0x02, as 0x10.
        assert_eq!(NoiseMode::from_reported(0x10), Some(NoiseMode::On));
        assert_eq!(NoiseMode::from_reported(0x08), None);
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

/// HeyMelody's sequence number for this query, kept so the frame is byte-identical.
pub const GESTURE_SEQUENCE: u8 = 0xa0;

/// `aa 07 00 00 08 01 a0 00 00`
pub fn gesture_query() -> Vec<u8> {
    Frame::query(command::KEYS, GESTURE_SEQUENCE)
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
        assert!(frame.answers(command::KEYS, GESTURE_SEQUENCE));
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
