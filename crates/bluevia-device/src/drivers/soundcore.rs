//! Noise control for Soundcore headphones with the Life Q30 state layout.
//! The serial service is shared by unrelated devices. Never use it as an identity.
mod models;
mod presets;

use crate::Context;
use crate::classic::{self, Finished};
use crate::feature::{
    BANDS, EqualizerCurve, EqualizerStatus, EqualizerTarget, Feature, NoiseMode, NoiseStatus,
    Protocol, ReportedMode,
};
use crate::time::bounded;
use bluevia_core::classic::ClassicAdapter;
use bluevia_core::link::ByteLink;
use bluevia_core::{Error, ErrorKind, Result, Uuid};

pub(crate) const DRIVER: &str = "soundcore";
pub(crate) use bluevia_core::classic::SERIAL_PORT as SPP;
const REPLY: [u8; 5] = [9, 0xff, 0, 0, 1];
const STATE: [u8; 2] = [1, 1];
/// Sent by the headphones after a button press (from OpenSCQ30).
const MODE_UPDATE: [u8; 2] = [6, 1];

const SET_EQUALIZER: [u8; 2] = [2, 0x81];
/// The preset number of the user's own curve.
const CUSTOM: u16 = 0xfefe;
/// The byte for 0 dB; each step is a tenth of a dB.
const FLAT: i16 = 120;
/// The range the Soundcore app offers. The bytes could express about twice as much.
const LIMIT: i16 = 60;
/// How long the headphones take to apply a change before the state shows it.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(350);

/// What a listed model can do, by its Bluetooth name.
fn feature(name: Option<&str>) -> Option<Feature> {
    let name = name?;
    let (_, control) = models::MODELS
        .iter()
        .find(|(known, _)| name.eq_ignore_ascii_case(known))?;
    Some(if *control {
        Feature::Noise
    } else {
        Feature::NoiseStatus
    })
}

/// What this driver adds to a headset with these cached services.
pub(crate) fn control(cached: &[Uuid], name: Option<&str>) -> Option<Feature> {
    cached.contains(&SPP).then(|| feature(name)).flatten()
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

fn read_only() -> Error {
    Error::new(
        ErrorKind::Unsupported,
        "This Soundcore model supports reads only",
    )
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::Backend, message)
}

fn decode(command: &[u8], body: &[u8]) -> Result<Option<NoiseStatus>> {
    // The state starts with battery (2), EQ (10), demographics (2) and HearID (21).
    // Firmware and serial data follow the four mode bytes. Never export the full frame.
    let raw = match command {
        [1, 1] if body.len() >= 60 => body[35],
        [1, 1] => return Err(invalid("short Soundcore headphone state")),
        _ => return Ok(None),
    };
    let mode = match raw {
        0 => Some(NoiseMode::On),
        1 => Some(NoiseMode::Transparency),
        2 => Some(NoiseMode::Off),
        _ => None,
    };
    Ok(Some(NoiseStatus {
        protocol: Protocol::Soundcore,
        requested: None,
        previous: None,
        mode: ReportedMode::single_byte(raw, mode),
        changed: false,
    }))
}

/// An open serial channel with the bytes of a frame still arriving.
pub(crate) struct Channel {
    link: Box<dyn ByteLink>,
    buffer: Vec<u8>,
    /// Whether the model is known to take changes; others are only read.
    writable: bool,
}

impl Channel {
    fn new(link: Box<dyn ByteLink>, writable: bool) -> Self {
        Self {
            link,
            buffer: Vec::new(),
            writable,
        }
    }

    /// The next valid frame's command and body. Dropping the future loses no data.
    async fn frame(&mut self) -> Result<([u8; 2], Vec<u8>)> {
        loop {
            let buffer = &mut self.buffer;
            if buffer.len() >= 9 {
                let length = usize::from(u16::from_le_bytes([buffer[7], buffer[8]]));
                if !buffer.starts_with(&REPLY) || !(10..=4096).contains(&length) {
                    return Err(invalid("invalid Soundcore header or length"));
                }
                if buffer.len() >= length {
                    if checksum(&buffer[..length - 1]) != buffer[length - 1] {
                        return Err(invalid("invalid Soundcore checksum"));
                    }
                    let command = [buffer[5], buffer[6]];
                    let body = buffer[9..length - 1].to_vec();
                    buffer.drain(..length);
                    return Ok((command, body));
                }
            }
            let chunk =
                self.link.receive().await?.ok_or_else(|| {
                    Error::new(ErrorKind::Disconnected, "Soundcore channel closed")
                })?;
            if self.buffer.len() + chunk.len() > 4096 {
                return Err(invalid("oversized Soundcore response"));
            }
            self.buffer.extend_from_slice(&chunk);
        }
    }

    /// Waits until the headphones report a sound-mode change on their own. The report is
    /// only a hint to read the state again: its layout is not checked.
    pub(crate) async fn mode_changed(&mut self) -> Result<()> {
        while self.frame().await?.0 != MODE_UPDATE {}
        Ok(())
    }

    /// Reads the noise mode, or sets `requested` and confirms it.
    pub(crate) async fn noise(
        &mut self,
        requested: Option<NoiseMode>,
        cx: &Context<'_>,
    ) -> Result<NoiseStatus> {
        if requested.is_some() && !self.writable {
            return Err(read_only());
        }
        bounded(
            cx.timer,
            cx.limit,
            "Soundcore noise",
            transact(self, requested, cx.timer),
        )
        .await
    }

    /// Reads the equalizer, or sets `target` and confirms it.
    pub(crate) async fn equalizer(
        &mut self,
        target: Option<EqualizerTarget>,
        cx: &Context<'_>,
    ) -> Result<EqualizerStatus> {
        // The layout is verified for the models that take changes only.
        if !self.writable {
            return Err(read_only());
        }
        let target = target.map(Setting::for_target).transpose()?;
        bounded(
            cx.timer,
            cx.limit,
            "Soundcore equalizer",
            equalize(self, target, cx.timer),
        )
        .await
    }

    pub(crate) async fn close(mut self, cx: &Context<'_>) -> Result<()> {
        classic::close(self.link.as_mut(), cx).await
    }
}

/// An equalizer setting as the headphones hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Setting {
    number: u16,
    gains: [i16; BANDS],
}

impl Setting {
    fn for_target(target: EqualizerTarget) -> Result<Self> {
        let refuse = |what| Err(Error::new(ErrorKind::InvalidInput, what));
        match target {
            EqualizerTarget::Preset(index) => match presets::GAINS.get(usize::from(index)) {
                Some(gains) => Ok(Self {
                    number: index.into(),
                    gains: *gains,
                }),
                None => refuse("no such equalizer preset"),
            },
            EqualizerTarget::Curve(gains) => {
                if gains.iter().any(|gain| !(-LIMIT..=LIMIT).contains(gain)) {
                    return refuse("equalizer gains must be between -6 and +6 dB");
                }
                Ok(Self {
                    number: CUSTOM,
                    gains,
                })
            }
        }
    }

    fn decode(bytes: [u8; 2 + BANDS]) -> Result<Self> {
        let [low, high, bands @ ..] = bytes;
        // FF stands for a missing curve.
        if bands.contains(&0xff) {
            return Err(invalid("the headphones report no equalizer curve"));
        }
        Ok(Self {
            number: u16::from_le_bytes([low, high]),
            gains: bands.map(|band| i16::from(band) - FLAT),
        })
    }

    fn encode(self) -> [u8; 2 + BANDS] {
        let mut bytes = [0; 2 + BANDS];
        bytes[..2].copy_from_slice(&self.number.to_le_bytes());
        for (byte, gain) in bytes[2..].iter_mut().zip(self.gains) {
            *byte = u8::try_from(gain + FLAT).expect("gains are checked or were read as bytes");
        }
        bytes
    }

    fn status(self) -> EqualizerStatus {
        EqualizerStatus {
            current: u8::try_from(self.number)
                .ok()
                .filter(|number| usize::from(*number) < presets::NAMES.len()),
            presets: &presets::NAMES,
            curve: Some(EqualizerCurve {
                frequencies: presets::FREQUENCIES,
                gains: self.gains,
                limit: LIMIT,
            }),
        }
    }
}

/// The parts of a state reply that are used. Serial data and personal settings are left out.
struct State {
    noise: NoiseStatus,
    /// The mode byte and the scene and sub-mode settings after it.
    modes: [u8; 4],
    equalizer: [u8; 2 + BANDS],
}

fn command(command: [u8; 2], body: &[u8]) -> Vec<u8> {
    let length = u16::try_from(body.len() + 10).expect("commands are short");
    let mut frame = vec![8, 0xee, 0, 0, 0, command[0], command[1]];
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(body);
    frame.push(checksum(&frame));
    frame
}

async fn read(channel: &mut Channel) -> Result<State> {
    channel.link.send(&command(STATE, &[])).await?;
    // Bound unsolicited traffic even if a peer never yields a matching reply.
    for _ in 0..128 {
        let (command, body) = channel.frame().await?;
        if let Some(noise) = decode(&command, &body)? {
            return Ok(State {
                noise,
                modes: body[35..39].try_into().expect("validated state length"),
                equalizer: body[2..12].try_into().expect("validated state length"),
            });
        }
    }
    Err(invalid("missing Soundcore state"))
}

async fn transact(
    channel: &mut Channel,
    requested: Option<NoiseMode>,
    timer: &dyn crate::time::Timer,
) -> Result<NoiseStatus> {
    let State {
        noise: mut status,
        mut modes,
        ..
    } = read(channel).await?;
    let Some(target) = requested else {
        return Ok(status);
    };
    let previous = status.mode.clone();
    if previous.mode.is_none() {
        return Err(invalid("unrecognized Q30 mode, leaving settings unchanged"));
    }
    if previous.mode != Some(target) {
        // The Q30 writes the whole block. Retain the user's scene and sub-mode settings.
        modes[0] = match target {
            NoiseMode::On => 0,
            NoiseMode::Transparency => 1,
            NoiseMode::Off => 2,
        };
        channel.link.send(&command([6, 0x81], &modes)).await?;
        timer.sleep_until(timer.now() + SETTLE).await;
        status = read(channel).await?.noise;
        if status.mode.mode != Some(target) {
            return Err(invalid("Q30 did not confirm the requested noise mode"));
        }
        status.changed = true;
    }
    status.previous = Some(previous);
    status.requested = requested;
    Ok(status)
}

async fn equalize(
    channel: &mut Channel,
    target: Option<Setting>,
    timer: &dyn crate::time::Timer,
) -> Result<EqualizerStatus> {
    let mut current = Setting::decode(read(channel).await?.equalizer)?;
    if let Some(target) = target
        && target != current
    {
        let change = command(SET_EQUALIZER, &target.encode());
        channel.link.send(&change).await?;
        timer.sleep_until(timer.now() + SETTLE).await;
        current = Setting::decode(read(channel).await?.equalizer)?;
        if current != target {
            return Err(invalid(
                "the headphones did not confirm the equalizer setting",
            ));
        }
    }
    Ok(current.status())
}

/// Opens the serial channel, once macOS still holds the headphones.
pub(crate) async fn open(
    adapter: &dyn ClassicAdapter,
    address: &str,
    writes: bool,
    cx: &Context<'_>,
) -> Result<Channel> {
    if !cx.allow_writes {
        return Err(Error::new(
            ErrorKind::Unsupported,
            "Soundcore requires a live connection",
        ));
    }
    let device = classic::paired_device(adapter, address, cx).await?;
    let Some(feature) = device
        .filter(|device| device.connected)
        .and_then(|device| feature(device.name.as_deref()))
    else {
        return Err(Error::new(
            ErrorKind::Disconnected,
            "Soundcore headphones no longer connected",
        ));
    };
    let writable = feature == Feature::Noise;
    if writes && !writable {
        return Err(read_only());
    }
    bounded(
        cx.timer,
        cx.limit,
        "Soundcore RFCOMM open",
        adapter.open_rfcomm(address, SPP),
    )
    .await
    .map(|link| Channel::new(link, writable))
}

/// One request on a channel of its own.
pub(crate) async fn noise(
    adapter: &dyn ClassicAdapter,
    address: &str,
    requested: Option<NoiseMode>,
    cx: &Context<'_>,
) -> Finished<NoiseStatus> {
    let mut channel = match open(adapter, address, requested.is_some(), cx).await {
        Ok(channel) => channel,
        Err(error) => return classic::failed(error),
    };
    let result = channel.noise(requested, cx).await;
    let cleanup = channel.close(cx).await;
    Finished { result, cleanup }
}

#[cfg(test)]
#[path = "../../../../test-support/random.rs"]
mod random;

#[cfg(test)]
mod tests {
    use super::random::Random;
    use super::*;
    use bluevia_core::Operation;
    use std::collections::VecDeque;
    use std::future::Future;

    struct TestLink(VecDeque<Vec<u8>>);

    impl ByteLink for TestLink {
        fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()> {
            assert_eq!(bytes, [8, 238, 0, 0, 0, 1, 1, 10, 0, 2]);
            Box::pin(async { Ok(()) })
        }

        fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
            let chunk = self.0.pop_front();
            Box::pin(async move { Ok(chunk) })
        }
    }

    fn packet(command: [u8; 2], body: &[u8]) -> Vec<u8> {
        let mut bytes = REPLY.to_vec();
        bytes.extend_from_slice(&command);
        bytes.extend_from_slice(&u16::try_from(body.len() + 10).unwrap().to_le_bytes());
        bytes.extend_from_slice(body);
        bytes.push(checksum(&bytes));
        bytes
    }

    #[test]
    fn fragmented_status_ignores_other_packets_and_omits_private_fields() {
        for (byte, expected) in [
            (0, Some(NoiseMode::On)),
            (1, Some(NoiseMode::Transparency)),
            (2, Some(NoiseMode::Off)),
            (255, None),
        ] {
            let mut body = [0; 67];
            body[35] = byte;
            body[44..60].fill(0x44);
            let state = packet(STATE, &body);
            for split in 1..state.len() {
                let mut channel = Channel::new(
                    Box::new(TestLink(
                        [
                            [packet([1, 3], &[4]), state[..split].to_vec()].concat(),
                            state[split..].to_vec(),
                        ]
                        .into(),
                    )),
                    true,
                );
                let status = crate::testing::block_on(read(&mut channel)).unwrap().noise;
                assert_eq!(status.mode.mode, expected);
                assert_eq!(status.mode.raw, [byte]);
                assert!(!status.changed);
            }
        }
    }

    #[test]
    fn q30_control_preserves_submodes_and_requires_readback() {
        type Sent = std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>;
        struct ControlLink(VecDeque<Vec<u8>>, Sent);
        impl ByteLink for ControlLink {
            fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()> {
                self.1.lock().unwrap().push(bytes.to_vec());
                Box::pin(async { Ok(()) })
            }
            fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
                let chunk = self.0.pop_front();
                Box::pin(async move { Ok(chunk) })
            }
        }
        fn state(raw: u8) -> Vec<u8> {
            let mut body = [0; 60];
            body[35..39].copy_from_slice(&[raw, 2, 1, 5]);
            packet(STATE, &body)
        }
        assert_eq!(feature(Some("soundcore life q30")), Some(Feature::Noise));
        assert_eq!(
            feature(Some("Soundcore Life Q35")),
            Some(Feature::NoiseStatus)
        );
        let timer = crate::tests::InstantTimer::default();
        for (before, after, success, count) in [
            (2, 0, true, 3),
            (0, 0, true, 1),
            (1, 1, false, 3),
            (255, 0, false, 1),
        ] {
            let sent = Sent::default();
            let mut channel = Channel::new(
                Box::new(ControlLink(
                    [state(before), packet([6, 129], &[]), state(after)].into(),
                    sent.clone(),
                )),
                true,
            );
            let result =
                crate::testing::block_on(transact(&mut channel, Some(NoiseMode::On), &timer));
            assert_eq!(result.is_ok(), success);
            if let Ok(status) = result {
                assert_eq!(status.changed, before != after);
                assert_eq!(status.previous.unwrap().raw, [before]);
                assert_eq!(status.mode.mode, Some(NoiseMode::On));
            }
            let sends = sent.lock().unwrap();
            assert_eq!(sends.len(), count);
            if count == 3 {
                assert_eq!(&sends[1][5..13], &[6, 129, 14, 0, 0, 2, 1, 5]);
                assert_eq!(sends[1][13], checksum(&sends[1][..13]));
                assert_eq!(sends[0], sends[2]);
            }
        }
    }

    #[test]
    fn invalid_frames_do_not_yield_a_mode() {
        let mut bad = packet(STATE, &[0; 60]);
        bad[16] ^= 1;
        let mut oversized = bad.clone();
        oversized[8] = 99;
        for frame in [
            bad,
            oversized,
            packet(STATE, &[0; 59]),
            vec![0; 9],
            vec![9; 4097],
        ] {
            let mut channel = Channel::new(Box::new(TestLink([frame].into())), true);
            assert!(crate::testing::block_on(read(&mut channel)).is_err());
        }
    }

    #[test]
    fn random_replies_never_panic_or_yield_an_unlisted_mode() {
        let mut answered = 0;
        for seed in 0..20_000 {
            let mut random = Random::new(seed);
            let mut bytes = Vec::new();
            for _ in 0..1 + random.below(3) {
                let mut body = random.bytes(80);
                if random.below(2) == 0 {
                    body.resize(60, 0);
                }
                let command = [[1, 1], MODE_UPDATE, [1, 3]][random.below(3)];
                let frame = packet(command, &body);
                bytes.extend(if random.below(3) == 0 {
                    random.mutate(&frame)
                } else {
                    frame
                });
            }
            let chunks = random.chunks(&bytes).into();
            let mut channel = Channel::new(Box::new(TestLink(chunks)), true);
            if let Ok(State {
                noise: status,
                modes,
                equalizer,
            }) = crate::testing::block_on(read(&mut channel))
            {
                if let Ok(setting) = Setting::decode(equalizer) {
                    assert_eq!(setting.encode(), equalizer, "seed {seed}");
                }
                assert_eq!(status.mode.raw, modes[..1], "seed {seed}");
                assert_eq!(status.mode.mode.is_some(), modes[0] < 3, "seed {seed}");
                answered += 1;
            }
        }
        assert!(answered > 2_000, "only {answered} states were read");
    }

    #[test]
    fn serial_port_and_name_are_insufficient_without_audio() {
        use crate::classic::named_driver;
        let audio = super::super::headset::services()[0];
        let name = Some("soundcore LIFE Q30");
        assert_eq!(named_driver(&[SPP], name), None);
        assert_eq!(named_driver(&[audio], name), Some("headset"));
        assert_eq!(
            named_driver(&[audio, SPP], Some("Soundcore Q30 Pro")),
            Some("headset")
        );
        assert_eq!(named_driver(&[audio, SPP], None), Some("headset"));
        assert_eq!(named_driver(&[audio, SPP], name), Some(DRIVER));
        let sony = Uuid::from_u128(bluevia_sony::SERVICE_SET_2);
        assert_eq!(named_driver(&[audio, SPP, sony], name), Some("sony"));
    }

    /// Headphones that answer every state query on a channel the test can count and cut.
    #[derive(Default)]
    struct Headphones {
        name: &'static str,
        mode: u8,
        equalizer: [u8; 10],
        /// Takes equalizer changes without applying them.
        stubborn: bool,
        writes: usize,
        /// How many more opens fail, and how many were tried.
        refuse: usize,
        attempts: usize,
        opens: usize,
        closes: usize,
        outbox: VecDeque<Option<Vec<u8>>>,
        reader: Option<std::task::Waker>,
    }

    impl Headphones {
        fn push(&mut self, chunk: Option<Vec<u8>>) {
            self.outbox.push_back(chunk);
            if let Some(reader) = self.reader.take() {
                reader.wake();
            }
        }
    }

    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Headphones>>);

    impl ByteLink for Shared {
        fn send<'a>(&'a self, bytes: &'a [u8]) -> Operation<'a, ()> {
            let mut headphones = self.0.lock().unwrap();
            if bytes[5..7] == [6, 129] {
                headphones.writes += 1;
                headphones.mode = bytes[9];
                headphones.push(Some(packet([6, 129], &[])));
            } else if bytes[5..7] == SET_EQUALIZER {
                headphones.writes += 1;
                if !headphones.stubborn {
                    headphones.equalizer = bytes[9..19].try_into().unwrap();
                }
                headphones.push(Some(packet(SET_EQUALIZER, &[])));
            } else {
                let mut body = [0; 60];
                body[35] = headphones.mode;
                body[2..12].copy_from_slice(&headphones.equalizer);
                headphones.push(Some(packet(STATE, &body)));
            }
            Box::pin(async { Ok(()) })
        }
        fn receive(&mut self) -> Operation<'_, Option<Vec<u8>>> {
            Box::pin(std::future::poll_fn(|cx| {
                let mut headphones = self.0.lock().unwrap();
                match headphones.outbox.pop_front() {
                    Some(chunk) => std::task::Poll::Ready(Ok(chunk)),
                    None => {
                        headphones.reader = Some(cx.waker().clone());
                        std::task::Poll::Pending
                    }
                }
            }))
        }
        fn close(&mut self) -> Operation<'_, ()> {
            self.0.lock().unwrap().closes += 1;
            Box::pin(async { Ok(()) })
        }
    }

    impl ClassicAdapter for Shared {
        fn paired(&self) -> Operation<'_, Vec<bluevia_core::classic::ClassicDevice>> {
            let name = self.0.lock().unwrap().name;
            Box::pin(async move {
                Ok(vec![bluevia_core::classic::ClassicDevice {
                    address: "q30".into(),
                    name: Some(name.into()),
                    connected: true,
                }])
            })
        }
        fn headset_battery<'a>(&'a self, _: &'a str) -> Operation<'a, Option<u8>> {
            Box::pin(async { Ok(Some(50)) })
        }
        fn cached_services<'a>(&'a self, _: &'a str, _: &'a [Uuid]) -> Operation<'a, Vec<Uuid>> {
            Box::pin(async { Ok(vec![super::super::headset::services()[0], SPP]) })
        }
        fn rfcomm_channel<'a>(&'a self, _: &'a str, _: Uuid) -> Operation<'a, Option<u8>> {
            unreachable!("the serial service is cached")
        }
        fn open_rfcomm<'a>(
            &'a self,
            _: &'a str,
            service: Uuid,
        ) -> Operation<'a, Box<dyn ByteLink>> {
            assert_eq!(service, SPP);
            let mut headphones = self.0.lock().unwrap();
            headphones.attempts += 1;
            if headphones.refuse > 0 {
                headphones.refuse -= 1;
                return Box::pin(async { Err(Error::new(ErrorKind::Backend, "not ready")) });
            }
            headphones.opens += 1;
            headphones.outbox.clear();
            let link: Box<dyn ByteLink> = Box::new(self.clone());
            Box::pin(async move { Ok(link) })
        }
    }

    /// Time stands still, so neither refreshes nor limits interfere.
    struct Still;

    impl crate::time::Timer for Still {
        fn now(&self) -> std::time::Duration {
            std::time::Duration::ZERO
        }
        fn sleep_until(
            &self,
            at: std::time::Duration,
        ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            // Only the pause between a set and its confirmation passes.
            if at < std::time::Duration::from_secs(1) {
                Box::pin(async {})
            } else {
                Box::pin(std::future::pending())
            }
        }
    }

    #[test]
    fn one_channel_serves_all_requests_follows_the_button_and_is_reopened_after_a_loss() {
        let headphones = Shared::default();
        let state = headphones.0.clone();
        state.lock().unwrap().name = "Soundcore Life Q30";
        let (handle, driving) = crate::open_classic(
            std::sync::Arc::new(headphones),
            "q30".into(),
            std::sync::Arc::new(Still),
            std::time::Duration::from_secs(5),
        );
        let script = async {
            handle.battery().await.unwrap();
            assert_eq!(
                state.lock().unwrap().opens,
                0,
                "the battery needs no channel"
            );
            assert!(handle.noise(Some(NoiseMode::Off)).await.unwrap().changed);
            handle.noise(None).await.unwrap();
            assert_eq!(state.lock().unwrap().opens, 1);

            // The button on the headphones.
            let mut changes = handle.subscribe();
            {
                let mut headphones = state.lock().unwrap();
                headphones.mode = 1;
                headphones.push(Some(packet(MODE_UPDATE, &[1, 0, 0, 0])));
            }
            let noise = changes.changed().await.unwrap().noise.unwrap();
            assert_eq!(noise.value.mode, Some(NoiseMode::Transparency));
            assert_eq!(noise.origin, crate::Origin::Report);

            // The channel drops while idle: the device stays open, the next request
            // opens a new channel.
            state.lock().unwrap().push(None);
            handle.battery().await.unwrap();
            handle.noise(None).await.unwrap();
            assert_eq!(state.lock().unwrap().opens, 2);
            handle.close();
        };
        crate::testing::block_on(futures_util::future::join(driving, script));
        let state = state.lock().unwrap();
        assert_eq!(state.opens, state.closes, "every channel is closed");
    }

    /// The examples in the OpenSCQ30 tests: a custom curve and two presets.
    #[test]
    fn equalizer_changes_match_recorded_packets() {
        let sent = |target| {
            let setting = Setting::for_target(target).unwrap();
            command(SET_EQUALIZER, &setting.encode())
        };
        assert_eq!(
            sent(EqualizerTarget::Curve([-60, 60, 23, 40, 22, 60, -4, 16])),
            [
                0x08, 0xee, 0, 0, 0, 0x02, 0x81, 0x14, 0, 0xfe, 0xfe, 0x3c, 0xb4, 0x8f, 0xa0, 0x8e,
                0xb4, 0x74, 0x88, 0xe6
            ]
        );
        assert_eq!(
            sent(EqualizerTarget::Preset(0)),
            [
                0x08, 0xee, 0, 0, 0, 0x02, 0x81, 0x14, 0, 0, 0, 0x78, 0x78, 0x78, 0x78, 0x78, 0x78,
                0x78, 0x78, 0x4d
            ]
        );
        assert_eq!(presets::NAMES[21], "Treble Reducer");
        assert_eq!(
            sent(EqualizerTarget::Preset(21)),
            [
                0x08, 0xee, 0, 0, 0, 0x02, 0x81, 0x14, 0, 0x15, 0, 0x78, 0x78, 0x78, 0x64, 0x5a,
                0x50, 0x50, 0x3c, 0xa4
            ]
        );
    }

    #[test]
    fn the_equalizer_is_read_changed_and_confirmed_on_the_noise_channel() {
        let headphones = Shared::default();
        let state = headphones.0.clone();
        {
            let mut headphones = state.lock().unwrap();
            headphones.name = "Soundcore Life Q30";
            headphones.equalizer = [0xfe, 0xfe, 60, 180, 143, 160, 142, 180, 116, 136];
        }
        let (handle, driving) = crate::open_classic(
            std::sync::Arc::new(headphones),
            "q30".into(),
            std::sync::Arc::new(Still),
            std::time::Duration::from_secs(5),
        );
        let script = async {
            handle.noise(None).await.unwrap();
            let features = handle.state().capabilities.features;
            assert!(features.contains(&Feature::Equalizer));
            let own = [-60, 60, 23, 40, 22, 60, -4, 16];
            let read = handle.equalizer(None).await.unwrap();
            assert_eq!(read.current, None, "the user's own curve");
            assert_eq!(read.curve.unwrap().gains, own);

            let preset = EqualizerTarget::Preset(2);
            let set = handle.equalizer(Some(preset)).await.unwrap();
            assert_eq!(
                set.presets[usize::from(set.current.unwrap())],
                "Bass Booster"
            );
            assert_eq!(set.curve.unwrap().gains, [40, 30, 10, 0, 0, 0, 0, 0]);
            assert_eq!(state.lock().unwrap().writes, 1);
            handle.equalizer(Some(preset)).await.unwrap();
            assert_eq!(state.lock().unwrap().writes, 1, "already active");

            let curve = EqualizerTarget::Curve(own);
            assert_eq!(handle.equalizer(Some(curve)).await.unwrap(), read);

            // Refused before anything is sent, and the channel stays.
            let mut loud = own;
            loud[3] = 61;
            for target in [EqualizerTarget::Curve(loud), EqualizerTarget::Preset(22)] {
                let error = handle.equalizer(Some(target)).await.unwrap_err();
                assert_eq!(error.kind, ErrorKind::InvalidInput);
            }
            assert_eq!(state.lock().unwrap().writes, 2);
            assert_eq!(state.lock().unwrap().opens, 1);
            assert!(handle.state().noise.is_some());

            state.lock().unwrap().stubborn = true;
            let error = handle.equalizer(Some(preset)).await.unwrap_err();
            assert!(error.to_string().contains("did not confirm"), "{error}");
            handle.close();
        };
        crate::testing::block_on(futures_util::future::join(driving, script));
    }

    #[test]
    fn an_open_channel_to_a_read_only_model_never_takes_a_change() {
        let headphones = Shared::default();
        let state = headphones.0.clone();
        state.lock().unwrap().name = "Soundcore Life Q35";
        let (handle, driving) = crate::open_classic(
            std::sync::Arc::new(headphones),
            "q30".into(),
            std::sync::Arc::new(Still),
            std::time::Duration::from_secs(5),
        );
        let script = async {
            handle.noise(None).await.unwrap();
            let error = handle.noise(Some(NoiseMode::Off)).await.unwrap_err();
            assert_eq!(error.kind, ErrorKind::Unsupported);
            assert!(
                handle.state().noise.is_some(),
                "the refusal changes nothing"
            );
            let features = handle.state().capabilities.features;
            assert!(!features.contains(&Feature::Equalizer));
            for target in [None, Some(EqualizerTarget::Preset(2))] {
                let error = handle.equalizer(target).await.unwrap_err();
                assert_eq!(error.kind, ErrorKind::Unsupported);
            }
            assert_eq!(state.lock().unwrap().closes, 0);
            handle.close();
        };
        crate::testing::block_on(futures_util::future::join(driving, script));
        assert_eq!(state.lock().unwrap().writes, 0);
    }

    /// Time that passes only when the test says so.
    #[derive(Default)]
    struct Clock(std::sync::Mutex<(std::time::Duration, Vec<std::task::Waker>)>);

    impl Clock {
        fn advance(&self, seconds: u64) {
            let mut clock = self.0.lock().unwrap();
            clock.0 += std::time::Duration::from_secs(seconds);
            clock.1.drain(..).for_each(std::task::Waker::wake);
        }
    }

    impl crate::time::Timer for Clock {
        fn now(&self) -> std::time::Duration {
            self.0.lock().unwrap().0
        }
        fn sleep_until(
            &self,
            at: std::time::Duration,
        ) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(std::future::poll_fn(move |cx| {
                let mut clock = self.0.lock().unwrap();
                if clock.0 >= at {
                    return std::task::Poll::Ready(());
                }
                clock.1.push(cx.waker().clone());
                std::task::Poll::Pending
            }))
        }
    }

    #[test]
    fn a_refused_or_lost_channel_is_reopened_and_the_mode_is_unknown_meanwhile() {
        let headphones = Shared::default();
        let state = headphones.0.clone();
        {
            let mut headphones = state.lock().unwrap();
            headphones.name = "Soundcore Life Q30";
            headphones.refuse = 2;
        }
        let clock = std::sync::Arc::new(Clock::default());
        let (handle, driving) = crate::open_classic(
            std::sync::Arc::new(headphones),
            "q30".into(),
            clock.clone(),
            std::time::Duration::from_secs(100),
        );
        let attempts = || state.lock().unwrap().attempts;
        let mode = || handle.state().noise.map(|noise| noise.value.mode);
        let script = async {
            // The battery request lets the driver catch up after time passed.
            let pass = async |seconds| {
                clock.advance(seconds);
                handle.battery().await.unwrap();
                handle.battery().await.unwrap();
            };
            assert!(handle.noise(None).await.is_err());
            pass(2).await;
            assert_eq!(attempts(), 1);
            pass(1).await;
            assert_eq!((attempts(), mode()), (2, None), "refused once more");
            pass(5).await;
            assert_eq!(attempts(), 2, "the second pause is longer");
            pass(1).await;
            assert_eq!((attempts(), mode()), (3, Some(Some(NoiseMode::On))));

            // A channel that lasted drops. The button press in between goes unnoticed,
            // so no mode is shown until the channel is back.
            pass(60).await;
            {
                let mut headphones = state.lock().unwrap();
                headphones.mode = 1;
                headphones.push(None);
            }
            pass(0).await;
            assert_eq!((attempts(), mode()), (3, None));
            pass(3).await;
            assert_eq!(
                (attempts(), mode()),
                (4, Some(Some(NoiseMode::Transparency)))
            );
            handle.close();
        };
        crate::testing::block_on(futures_util::future::join(driving, script));
        let state = state.lock().unwrap();
        assert_eq!(state.opens, state.closes);
    }
}
