//! Earbuds that answer the OPO protocol like Nord Buds 4 and misbehave on request.

use crate::{MockCharacteristic, MockDevice, MockService, held};
use bluevia_core::*;
use bluevia_opo::{Frame, command};
use futures_channel::mpsc;
use futures_util::StreamExt;
use std::sync::{Arc, Mutex, MutexGuard};

/// Shared handle to one simulated pair: [`SimulatedEarbuds::device`] is what an adapter
/// lists, the other methods act on the earbuds themselves. No timers: a slow device is one
/// that is paused and resumed.
#[derive(Clone)]
pub struct SimulatedEarbuds(Arc<Mutex<State>>);

struct State {
    /// Mode byte as Nord Buds 4 report it: `01` off, `02` on, `04` transparency.
    noise: u8,
    preset: u8,
    /// Left and right level, and whether each bud is charging.
    buds: [(u8, bool); 2],
    paused: bool,
    /// Frames held back while paused.
    held: Vec<Vec<u8>>,
    link: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

impl State {
    fn send(&mut self, frame: Frame) {
        let bytes = frame.encode().expect("simulated payloads are short");
        if self.paused {
            self.held.push(bytes);
        } else if let Some(link) = &self.link {
            let _ = link.unbounded_send(bytes);
        }
    }

    fn battery(&self) -> Vec<u8> {
        let level = |(percent, charging): (u8, bool)| percent | if charging { 0x80 } else { 0 };
        // The case level is 0, unknown, while no bud is in it.
        let case = if self.buds.iter().any(|b| b.1) { 90 } else { 0 };
        let [left, right] = self.buds.map(level);
        vec![3, 1, left, 2, right, 3, case]
    }

    fn answer(&mut self, request: &Frame) {
        let mut pushed = None;
        let payload = match request.command {
            // Bits 3 (gestures) and 8 (noise control).
            command::CAPABILITIES => vec![0, 0x08, 0x01],
            // OnePlus Nord Buds 4.
            command::PRODUCT => vec![0, 0x14, 0x70, 0x06],
            command::BATTERY => [vec![0], self.battery()].concat(),
            command::TYPED_NOISE => vec![0, 1, 1, self.noise],
            command::SET_NOISE => {
                if let [1, 1, mode] = request.payload[..] {
                    self.noise = mode;
                    pushed = Some(mode);
                }
                vec![0]
            }
            command::EQ_PRESET => vec![0, self.preset],
            command::SET_EQ_PRESET => {
                self.preset = request.payload.first().copied().unwrap_or_default();
                vec![0]
            }
            // Both sides: double tap for the next song, hold for noise control.
            command::KEYS => vec![0, 4, 1, 1, 2, 6, 1, 1, 4, 8, 2, 1, 2, 6, 2, 1, 4, 8],
            _ => return,
        };
        // The real earbuds report a new mode just before they acknowledge it.
        if let Some(mode) = pushed {
            self.send(Frame::new(command::NOTIFY, 0, vec![3, 1, 1, mode]));
        }
        self.send(Frame::new(
            request.command | bluevia_opo::RESPONSE_BIT,
            request.sequence,
            payload,
        ));
    }
}

impl Default for SimulatedEarbuds {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(State {
            noise: 0x01,
            preset: 0,
            buds: [(62, false), (71, false)],
            paused: false,
            held: Vec::new(),
            link: None,
        })))
    }
}

impl SimulatedEarbuds {
    pub const ID: &'static str = "mock:earbuds";

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The earbuds as a device the OS holds.
    pub fn device(&self) -> MockDevice {
        let service = Uuid::from_u128(bluevia_opo::SERVICE);
        let mut commands = MockCharacteristic::unread(
            Uuid::from_u128(bluevia_opo::COMMAND),
            Properties {
                write_without_response: true,
                ..Properties::default()
            },
        );
        let earbuds = self.clone();
        commands.write_handler = Some(Arc::new(move |bytes| {
            let frame = Frame::decode(bytes)
                .map_err(|e| Error::new(ErrorKind::InvalidInput, format!("not a frame: {e}")))?;
            earbuds.lock().answer(&frame);
            Ok(())
        }));
        let mut replies = MockCharacteristic::unread(
            Uuid::from_u128(bluevia_opo::RESPONSE),
            Properties {
                notify: true,
                ..Properties::default()
            },
        );
        let earbuds = self.clone();
        replies.notification_source = Some(Arc::new(move || {
            let (link, received) = mpsc::unbounded();
            earbuds.lock().link = Some(link);
            received.map(Ok).boxed()
        }));
        MockDevice {
            advertisement: held(Self::ID, "Bluevia demo earbuds", service),
            services: vec![MockService {
                uuid: service,
                characteristics: vec![commands, replies],
            }],
        }
    }

    /// The link ends, as when the earbuds go out of range.
    pub fn drop_link(&self) {
        let mut state = self.lock();
        state.link = None;
        state.held.clear();
    }

    /// Stops answering; requests are still received.
    pub fn pause(&self) {
        self.lock().paused = true;
    }

    /// Answers again, first everything held back.
    pub fn resume(&self) {
        let mut state = self.lock();
        state.paused = false;
        for bytes in std::mem::take(&mut state.held) {
            if let Some(link) = &state.link {
                let _ = link.unbounded_send(bytes);
            }
        }
    }

    /// A long press: switches the noise mode and reports it.
    pub fn press(&self) {
        let mut state = self.lock();
        state.noise = match state.noise {
            0x01 => 0x02,
            0x02 => 0x04,
            _ => 0x01,
        };
        let mode = state.noise;
        state.send(Frame::new(command::NOTIFY, 0, vec![3, 1, 1, mode]));
    }

    /// New levels, reported on their own.
    pub fn set_battery(&self, left: u8, right: u8, charging: bool) {
        let mut state = self.lock();
        state.buds = [(left.min(100), charging), (right.min(100), charging)];
        let payload = [vec![1], state.battery()].concat();
        state.send(Frame::new(command::NOTIFY, 0, payload));
    }
}
