//! Whatever a device sends, decoding must not panic, and a read must never turn into a write.

#[path = "../../../test-support/random.rs"]
mod random;

use bluevia_opo::session::{Action, Request, Session};
use bluevia_opo::{Frame, NoiseMode, NoiseProfile, RESPONSE_BIT, Reassembler, command};
use random::Random;
use std::time::Duration;

const COMMANDS: [u16; 9] = [
    command::CAPABILITIES,
    command::EQ_PRESET,
    command::SET_EQ_PRESET,
    command::PRODUCT,
    command::BATTERY,
    command::KEYS,
    command::TYPED_NOISE,
    command::SET_NOISE,
    command::NOTIFY,
];

/// Replies as devices sent them, from the protocol notes.
const PAYLOADS: [&[u8]; 6] = [
    &[0x00, 0xff, 0x77, 0xd0, 0xab, 0x45, 0x14, 0x02, 0x8e],
    &[0x00, 0x03, 0x01, 0x50, 0x02, 0x50, 0x03, 0x00],
    &[0x00, 0x01, 0x01, 0x04],
    &[0x00, 0x00],
    &[0x03, 0x01, 0x01, 0x04],
    &[0x00, 0x02, 0x01, 0x00, 0x01, 0x05, 0x02, 0x00, 0x01, 0x05],
];

fn payload(random: &mut Random) -> Vec<u8> {
    let valid = PAYLOADS[random.below(PAYLOADS.len())];
    random.mutate(valid)
}

fn stream(random: &mut Random) -> Vec<u8> {
    let mut bytes = Vec::new();
    for _ in 0..1 + random.below(4) {
        let command = COMMANDS[random.below(COMMANDS.len())] | RESPONSE_BIT;
        let payload = payload(random);
        let frame = Frame::new(command, random.byte(), payload)
            .encode()
            .unwrap();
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
fn payload_parsers_accept_any_bytes() {
    for seed in 0..50_000 {
        let mut random = Random::new(seed);
        let bytes = if random.below(2) == 0 {
            random.bytes(40)
        } else {
            payload(&mut random)
        };
        let _ = bluevia_opo::capability_bits(&bytes);
        let _ = bluevia_opo::parse_battery(&bytes);
        let _ = bluevia_opo::parse_noise_mode(&bytes);
        let _ = bluevia_opo::parse_notification(&bytes);
        let _ = bluevia_opo::parse_set_reply(&bytes);
        let _ = bluevia_opo::parse_gestures(&bytes);
    }
}

#[test]
fn sessions_finish_once_and_reads_never_write() {
    let requests = [
        Request::Battery,
        Request::ReadNoise,
        Request::Gestures,
        Request::Equalizer(None),
        Request::SetNoise(NoiseMode::On),
        Request::Equalizer(Some(1)),
    ];
    let mut finished = 0;
    for seed in 0..20_000 {
        let mut random = Random::new(seed);
        let request = requests[random.below(requests.len())];
        let reads = !matches!(request, Request::SetNoise(_) | Request::Equalizer(Some(_)));
        let mut session =
            Session::with_noise_profile(Duration::from_secs(10), NoiseProfile::NordBuds4);
        let mut now = Duration::ZERO;
        let mut done = 0;
        let mut actions = session.request(request, now);
        for _ in 0..40 {
            let mut answer = Vec::new();
            for action in actions.drain(..) {
                match action {
                    Action::Send(bytes) => {
                        let sent = Reassembler::default().feed(&bytes);
                        assert_eq!(sent.len(), 1, "seed {seed}: sends one whole frame");
                        let writes = [command::SET_NOISE, command::SET_EQ_PRESET];
                        assert!(
                            !(reads && writes.contains(&sent[0].command)),
                            "seed {seed}: {request:?} wrote"
                        );
                        // Mostly answer what was asked, so that later steps are reached.
                        answer = Frame::new(
                            sent[0].command | RESPONSE_BIT,
                            sent[0].sequence,
                            payload(&mut random),
                        )
                        .encode()
                        .unwrap();
                    }
                    Action::Done(_) => done += 1,
                    Action::Report(_) | Action::WakeAt(_) => {}
                }
            }
            now += Duration::from_millis(random.below(3000) as u64);
            actions = if answer.is_empty() || random.below(8) == 0 {
                session.on_time(now)
            } else {
                session.on_bytes(&answer, now)
            };
            if random.below(4) == 0 {
                let noise = stream(&mut random);
                actions.extend(session.on_bytes(&noise, now));
            }
        }
        assert!(done <= 1, "seed {seed}: finished {done} times");
        finished += done;
    }
    assert!(finished > 15_000, "only {finished} requests finished");
}
