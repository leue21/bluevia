//! Equalizer presets of the 8-band Soundcore headphones. The headphones do not fill in a
//! preset's gains themselves: a change sends the number together with its curve.

use crate::feature::BANDS;

pub(super) const FREQUENCIES: [u16; BANDS] = [100, 200, 400, 800, 1600, 3200, 6400, 12800];

/// In the order of their numbers, which start at 0.
pub(super) const NAMES: [&str; 22] = [
    "Soundcore Signature",
    "Acoustic",
    "Bass Booster",
    "Bass Reducer",
    "Classical",
    "Podcast",
    "Dance",
    "Deep",
    "Electronic",
    "Flat",
    "Hip Hop",
    "Jazz",
    "Latin",
    "Lounge",
    "Piano",
    "Pop",
    "RnB",
    "Rock",
    "Small Speakers",
    "Spoken Word",
    "Treble Booster",
    "Treble Reducer",
];

/// Tenths of a dB, for each of [`NAMES`].
pub(super) const GAINS: [[i16; BANDS]; NAMES.len()] = [
    [0, 0, 0, 0, 0, 0, 0, 0],
    [40, 10, 20, 20, 40, 40, 40, 20],
    [40, 30, 10, 0, 0, 0, 0, 0],
    [-40, -30, -10, 0, 0, 0, 0, 0],
    [30, 30, -20, -20, 0, 20, 30, 40],
    [-30, 20, 40, 40, 30, 20, 0, -20],
    [20, -30, -10, 10, 20, 20, 10, -30],
    [20, 10, 30, 30, 20, -20, -40, -50],
    [30, 20, -20, 20, 10, 20, 30, 30],
    [-20, -20, -10, 0, 0, 0, -20, -20],
    [20, 30, -10, -10, 20, -10, 20, 30],
    [20, 20, -20, -20, 0, 20, 30, 40],
    [0, 0, -20, -20, -20, 0, 30, 50],
    [-10, 20, 40, 30, 0, -20, 20, 10],
    [0, 30, 30, 20, 40, 50, 30, 40],
    [-10, 10, 30, 30, 10, -10, -20, -30],
    [60, 20, -20, -20, 20, 30, 30, 40],
    [30, 20, -10, -10, 10, 30, 30, 30],
    [40, 30, 10, 0, -20, -30, -40, -40],
    [-30, -20, 10, 20, 20, 10, 0, -30],
    [-20, -20, -20, -10, 10, 20, 20, 40],
    [0, 0, 0, -20, -30, -40, -40, -60],
];
