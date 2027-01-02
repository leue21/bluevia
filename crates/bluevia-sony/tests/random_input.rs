//! Whatever a device sends, decoding must not panic and a request finishes at most once.

#[path = "../../../test-support/random.rs"]
mod random;

use bluevia_sony::session::{Action, Request, Session};
use bluevia_sony::{DataType, Frame, NoiseMode, Reassembler, TableSet, message};
use random::Random;
use std::time::Duration;

/// Messages of the documented layouts: protocol, model, functions, battery and noise.
const PAYLOADS: [&[u8]; 8] = [
    &[0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00],
    &[0x01, 0x00, 0x01, 0x00],
    &[0x05, 0x01, 0x03, b'W', b'H', b'1'],
    &[0x05, 0x02, 0x03, b'2', b'.', b'1'],
    &[0x07, 0x00, 0x02, 0x20, 0x10, 0x68, 0x21],
    &[0x23, 0x00, 0x50, 0x00],
    &[0x67, 0x17, 0x01, 0x01, 0x00, 0x00, 0x00, 0x0a],
    &[0x69, 0x17, 0x01, 0x01, 0x01, 0x00, 0x00, 0x0a],
];

fn message(random: &mut Random) -> Vec<u8> {
    let valid = PAYLOADS[random.below(PAYLOADS.len())];
    random.mutate(valid)
}

fn frame(random: &mut Random) -> Vec<u8> {
    let kind = match random.below(6) {
        0 => DataType::Ack,
        1 => DataType::Table2,
        _ => DataType::Table1,
    };
    let payload = message(random);
    // Encoded after the change, so the checksum is right and the message gets parsed.
    Frame::new(kind, random.byte() % 2, payload).encode()
}

fn stream(random: &mut Random) -> Vec<u8> {
    let mut bytes = Vec::new();
    for _ in 0..1 + random.below(4) {
        let frame = frame(random);
        bytes.extend(if random.below(3) == 0 {
            random.mutate(&frame)
        } else {
            frame
        });
        if random.below(4) == 0 {
            bytes.extend(random.bytes(20));
        }
    }
    bytes
}

#[test]
fn chunk_boundaries_do_not_change_the_frames() {
    for seed in 0..20_000 {
        let mut random = Random::new(seed);
        let bytes = stream(&mut random);
        let whole = Reassembler::default().feed(&bytes);
        let mut split = Reassembler::default();
        let pieces: Vec<_> = random
            .chunks(&bytes)
            .iter()
            .flat_map(|chunk| split.feed(chunk))
            .collect();
        assert_eq!(whole, pieces, "seed {seed}");
    }
}

#[test]
fn any_payload_survives_encoding() {
    for seed in 0..20_000 {
        let mut random = Random::new(seed);
        let frame = Frame::new(DataType::Table1, random.byte(), random.bytes(60));
        assert_eq!(Frame::decode(&frame.encode()), Ok(frame), "seed {seed}");
    }
}

#[test]
fn message_parsers_accept_any_bytes() {
    for seed in 0..50_000 {
        let mut random = Random::new(seed);
        let bytes = if random.below(2) == 0 {
            random.bytes(40)
        } else {
            message(&mut random)
        };
        let _ = message::parse_protocol(&bytes);
        let _ = message::parse_text(&bytes, random.byte() % 4);
        for set in [TableSet::One, TableSet::Two] {
            let _ = message::parse_functions(&bytes, set);
            let _ = message::parse_battery(set, &bytes);
            if let Ok(state) = message::parse_noise(set, &bytes) {
                let _ = state.describe();
                for mode in [
                    NoiseMode::NoiseCancelling,
                    NoiseMode::Ambient,
                    NoiseMode::Off,
                ] {
                    let _ = state.set_request(mode);
                }
            }
        }
    }
}

#[test]
fn sessions_finish_at_most_once() {
    let requests = [
        Request::Info,
        Request::Battery,
        Request::ReadNoise,
        Request::SetNoise(NoiseMode::Ambient),
    ];
    let mut finished = 0;
    for seed in 0..20_000 {
        let mut random = Random::new(seed);
        let mut session = Session::new(Duration::from_secs(5));
        let mut now = Duration::ZERO;
        let mut done = 0;
        let mut actions = session.request(requests[random.below(requests.len())], now);
        for step in 0..60u8 {
            let mut answer = Vec::new();
            for action in actions.drain(..) {
                match action {
                    Action::Send(bytes) => {
                        let sent = Frame::decode(&bytes)
                            .unwrap_or_else(|error| panic!("seed {seed}: sent {error:?}"));
                        if sent.data_type == DataType::Ack {
                            continue;
                        }
                        answer = Frame::ack_for(sent.sequence).encode();
                        // Usually the documented reply, so that later steps are reached.
                        let reply = match sent.payload.as_slice() {
                            [0x00, ..] => PAYLOADS[random.below(2)],
                            [0x04, 0x01] => PAYLOADS[2],
                            [0x04, ..] => PAYLOADS[3],
                            [0x06, ..] => PAYLOADS[4],
                            [0x22, ..] => PAYLOADS[5],
                            _ => PAYLOADS[6],
                        };
                        let reply = if random.below(3) == 0 {
                            random.mutate(reply)
                        } else {
                            reply.to_vec()
                        };
                        answer.extend(Frame::new(DataType::Table1, step % 2, reply).encode());
                    }
                    Action::Done(_) => done += 1,
                    Action::Report(_) | Action::WakeAt(_) => {}
                }
            }
            now += Duration::from_millis(random.below(900) as u64);
            actions = if answer.is_empty() {
                session.on_time(now)
            } else {
                session.on_bytes(&answer, now)
            };
            if random.below(6) == 0 {
                let noise = stream(&mut random);
                actions.extend(session.on_bytes(&noise, now));
            }
        }
        assert!(done <= 1, "seed {seed}: finished {done} times");
        finished += done;
    }
    assert!(finished > 15_000, "only {finished} requests finished");
}
