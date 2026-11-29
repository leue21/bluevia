//! Frame codec: start and end markers, escaping, length and checksum.
//!
//! ```text
//! 3e TYPE SEQ LEN(4, big-endian) PAYLOAD... CHECKSUM 3c
//! ```
//!
//! The checksum is the low byte of the sum of every byte from `TYPE` to the payload's end.
//! Between the markers, `3c`, `3d` and `3e` are sent as `3d` followed by the byte with bit 4
//! cleared.

use std::fmt;

const START: u8 = 0x3e;
const END: u8 = 0x3c;
const ESCAPE: u8 = 0x3d;
const ESCAPE_BIT: u8 = 0x10;
/// Type, sequence, four length bytes and the checksum.
const OVERHEAD: usize = 7;
/// Bound on one unescaped frame; settings traffic is far smaller.
pub const MAX_FRAME: usize = 4096;

/// What a frame carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataType {
    /// An acknowledgement, with an empty payload.
    Ack,
    /// A message of the first command table.
    Table1,
    /// A message of the second command table.
    Table2,
    /// Another message type. Sony's app defines more (Open Sound Connect lists 16); they are
    /// acknowledged like any message but not read.
    Other(u8),
}

impl DataType {
    pub fn byte(self) -> u8 {
        match self {
            Self::Ack => 0x01,
            Self::Table1 => 0x0c,
            Self::Table2 => 0x0e,
            Self::Other(byte) => byte,
        }
    }

    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0x01 => Self::Ack,
            0x0c => Self::Table1,
            0x0e => Self::Table2,
            other => Self::Other(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub data_type: DataType,
    pub sequence: u8,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The bytes do not start with `3e` and end with `3c`.
    Markers,
    /// An escape byte is followed by something other than `2c`, `2d` or `2e`.
    Escape,
    TooShort,
    Length {
        declared: usize,
        actual: usize,
    },
    Checksum {
        expected: u8,
        actual: u8,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Markers => write!(f, "frame does not start with 3e and end with 3c"),
            Self::Escape => write!(f, "invalid escape sequence"),
            Self::TooShort => write!(f, "frame is shorter than its header"),
            Self::Length { declared, actual } => {
                write!(
                    f,
                    "frame declares {declared} payload bytes but has {actual}"
                )
            }
            Self::Checksum { expected, actual } => {
                write!(f, "checksum {actual:#04x} does not match {expected:#04x}")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b))
}

fn escape_into(out: &mut Vec<u8>, byte: u8) {
    if matches!(byte, START | END | ESCAPE) {
        out.push(ESCAPE);
        out.push(byte & !ESCAPE_BIT);
    } else {
        out.push(byte);
    }
}

impl Frame {
    pub fn new(data_type: DataType, sequence: u8, payload: Vec<u8>) -> Self {
        Self {
            data_type,
            sequence,
            payload,
        }
    }

    /// The acknowledgement of a message received with `received`: the other sequence number.
    pub fn ack_for(received: u8) -> Self {
        Self::new(DataType::Ack, flip(received), Vec::new())
    }

    pub fn encode(&self) -> Vec<u8> {
        let length = u32::try_from(self.payload.len()).expect("payload fits in four bytes");
        let mut body = Vec::with_capacity(self.payload.len() + OVERHEAD);
        body.push(self.data_type.byte());
        body.push(self.sequence);
        body.extend_from_slice(&length.to_be_bytes());
        body.extend_from_slice(&self.payload);
        body.push(checksum(&body));

        let mut out = Vec::with_capacity(body.len() + 4);
        out.push(START);
        for byte in body {
            escape_into(&mut out, byte);
        }
        out.push(END);
        out
    }

    /// Decodes exactly one frame, markers included.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let [START, inner @ .., END] = bytes else {
            return Err(DecodeError::Markers);
        };
        let body = unescape(inner)?;
        if body.len() < OVERHEAD {
            return Err(DecodeError::TooShort);
        }
        let data_type = DataType::from_byte(body[0]);
        let declared = u32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
        let (content, check) = body.split_at(body.len() - 1);
        let payload = &content[6..];
        if payload.len() != declared {
            return Err(DecodeError::Length {
                declared,
                actual: payload.len(),
            });
        }
        let expected = checksum(content);
        if check[0] != expected {
            return Err(DecodeError::Checksum {
                expected,
                actual: check[0],
            });
        }
        Ok(Self::new(data_type, body[1], payload.to_vec()))
    }
}

/// The other of the two sequence numbers.
pub fn flip(sequence: u8) -> u8 {
    if sequence == 0 { 1 } else { 0 }
}

fn unescape(bytes: &[u8]) -> Result<Vec<u8>, DecodeError> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut iter = bytes.iter();
    while let Some(&byte) = iter.next() {
        match byte {
            ESCAPE => match iter.next() {
                Some(&next) if matches!(next | ESCAPE_BIT, START | END | ESCAPE) => {
                    out.push(next | ESCAPE_BIT);
                }
                _ => return Err(DecodeError::Escape),
            },
            START | END => return Err(DecodeError::Markers),
            _ => out.push(byte),
        }
    }
    Ok(out)
}

/// Cuts a received byte stream into frames. Chunk boundaries carry no meaning.
#[derive(Debug, Default)]
pub struct Reassembler {
    buffer: Vec<u8>,
}

impl Reassembler {
    /// Frames completed by `bytes`. Bytes outside frames and frames that fail to decode are
    /// returned as errors, so the caller can report them; decoding continues after them.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Result<Frame, DecodeError>> {
        self.buffer.extend_from_slice(bytes);
        let mut frames = Vec::new();
        loop {
            let Some(start) = self.buffer.iter().position(|&b| b == START) else {
                self.buffer.clear();
                break;
            };
            self.buffer.drain(..start);
            // A start marker never appears inside a frame, so a second one means the first
            // frame was cut off.
            match self.buffer[1..]
                .iter()
                .position(|&b| b == END || b == START)
            {
                Some(offset) if self.buffer[offset + 1] == END => {
                    let frame: Vec<u8> = self.buffer.drain(..offset + 2).collect();
                    frames.push(Frame::decode(&frame));
                }
                Some(offset) => {
                    self.buffer.drain(..offset + 1);
                    frames.push(Err(DecodeError::Markers));
                }
                None if self.buffer.len() > 2 * MAX_FRAME + 2 => {
                    self.buffer.clear();
                    frames.push(Err(DecodeError::Markers));
                    break;
                }
                None => break,
            }
        }
        frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::h;

    #[test]
    fn acknowledgements_match_the_documented_constants() {
        assert_eq!(Frame::ack_for(0).encode(), h("3e 01 01 00 00 00 00 02 3c"));
        assert_eq!(Frame::ack_for(1).encode(), h("3e 01 00 00 00 00 00 01 3c"));
    }

    #[test]
    fn protocol_request_encodes_and_round_trips() {
        let frame = Frame::new(DataType::Table1, 0, vec![0x00, 0x00]);
        // Checksum: 0c + 00 + 00 00 00 02 + 00 00 = 0e.
        assert_eq!(frame.encode(), h("3e 0c 00 00 00 00 02 00 00 0e 3c"));
        assert_eq!(Frame::decode(&frame.encode()), Ok(frame));
    }

    #[test]
    fn escapes_markers_in_payload_and_checksum() {
        let frame = Frame::new(DataType::Table1, 1, vec![0x3c, 0x3d, 0x3e, 0x05]);
        let encoded = frame.encode();
        // Sum: 0c + 01 + 04 + 3c + 3d + 3e + 05 = cd.
        assert_eq!(
            encoded,
            h("3e 0c 01 00 00 00 04 3d 2c 3d 2d 3d 2e 05 cd 3c")
        );
        assert_eq!(Frame::decode(&encoded), Ok(frame));

        // A checksum that needs escaping: 0c + 00 + 01 + 2f = 3c.
        let frame = Frame::new(DataType::Table1, 0, vec![0x2f]);
        assert_eq!(frame.encode(), h("3e 0c 00 00 00 00 01 2f 3d 2c 3c"));
        assert_eq!(Frame::decode(&frame.encode()), Ok(frame));
    }

    #[test]
    fn rejects_bad_checksum_length_and_escape() {
        assert_eq!(
            Frame::decode(&h("3e 0c 00 00 00 00 02 00 00 0f 3c")),
            Err(DecodeError::Checksum {
                expected: 0x0e,
                actual: 0x0f
            })
        );
        assert_eq!(
            Frame::decode(&h("3e 0c 00 00 00 00 03 00 00 0f 3c")),
            Err(DecodeError::Length {
                declared: 3,
                actual: 2
            })
        );
        assert_eq!(
            Frame::decode(&h("3e 0c 00 00 00 00 01 3d 01 0e 3c")),
            Err(DecodeError::Escape)
        );
        assert_eq!(
            Frame::decode(&h("3e 1c 00 00 00 00 00 1c 3c")),
            Ok(Frame::new(DataType::Other(0x1c), 0, Vec::new()))
        );
    }

    #[test]
    fn reassembles_split_and_joined_frames() {
        let ack = h("3e 01 01 00 00 00 00 02 3c");
        let reply = Frame::new(DataType::Table1, 1, vec![0x01, 0x00, 0x40, 0x10]).encode();
        let mut stream = h("ff");
        stream.extend_from_slice(&ack);
        stream.extend_from_slice(&reply);

        let mut reassembler = Reassembler::default();
        assert!(reassembler.feed(&stream[..5]).is_empty());
        let frames = reassembler.feed(&stream[5..14]);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].as_ref().unwrap().data_type, DataType::Ack);
        let frames = reassembler.feed(&stream[14..]);
        assert_eq!(frames.len(), 1);
        assert_eq!(
            frames[0].as_ref().unwrap().payload,
            [0x01, 0x00, 0x40, 0x10]
        );
    }

    #[test]
    fn a_cut_off_frame_does_not_swallow_the_next() {
        let mut stream = h("3e 0c 00 00");
        stream.extend_from_slice(&h("3e 01 00 00 00 00 00 01 3c"));
        let frames = Reassembler::default().feed(&stream);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0], Err(DecodeError::Markers));
        assert_eq!(frames[1], Ok(Frame::ack_for(1)));
    }
}
