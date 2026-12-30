//! What the user has done to one picture in one place: the colours removed from it, its filter and the
//! rest. `Treat` holds the numbers, `make` is the one function that applies them to pixels. The file itself
//! is never changed.
//!
//! Where a picture keeps its `Treat`: a free picture in `Layer::treat`; every other one among the numbers of
//! its `theme::FitOf` (`theme::treat_of` reads it, `theme::slot_of` names the place of each number).

use windows::core::Result;

use crate::theme::{copy_of, zeroed};

/// The numbers of a `Treat`. How much of colour 1 is removed (0 = nothing), and that colour (0xRRGGBB, or
/// -1 = the colour of the picture's top left corner); then the same for colour 2, where -1 is the most common
/// colour of the picture's edge that colour 1 does not take.
pub const CUT1: usize = 0;
pub const KEY1: usize = 1;
pub const CUT2: usize = 2;
pub const KEY2: usize = 3;
/// 0 = the colours go where they reach the picture's edge, 1 = everywhere.
pub const EVERYWHERE: usize = 4;
/// Which of `FILTERS`, how strong, and the colour of the last one.
pub const FILTER: usize = 5;
pub const STRENGTH: usize = 6;
pub const TINT: usize = 7;
pub const CONTRAST: usize = 8;
pub const SATURATION: usize = 9;
pub const BLUR: usize = 10;
/// The part of the picture that is shown: its left, top, right and bottom edge in the whole picture, whose
/// width and height are `WHOLE`.
pub const CROP: usize = 11;
pub const COUNT: usize = 15;
pub const WHOLE: i32 = 10_000;

pub const FILTERS: [&str; 7] = ["None", "Black & White", "Sepia", "Invert", "Warm", "Cool", "Tint"];
pub const TINTED: i32 = 6;
/// How much of a colour is removed when it is chosen while nothing of it is.
pub const CUT_NEW: i32 = 20;

/// The lowest, the highest and the usual value of each.
const RANGES: [(i32, i32, i32); COUNT] = [
    (0, 100, 0),
    (-1, 0xFF_FFFF, -1),
    (0, 100, 0),
    (-1, 0xFF_FFFF, -1),
    (0, 1, 0),
    (0, FILTERS.len() as i32 - 1, 0),
    (0, 100, 100),
    (0, 0xFF_FFFF, 0x41C8A0),
    (-100, 100, 0),
    (-100, 100, 0),
    (0, 100, 0),
    (0, WHOLE, 0),
    (0, WHOLE, 0),
    (0, WHOLE, WHOLE),
    (0, WHOLE, WHOLE),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Treat([i32; COUNT]);

impl Default for Treat {
    fn default() -> Treat {
        Treat(std::array::from_fn(usual))
    }
}

/// Number `k` kept in its limits, and its usual value.
pub const fn within(k: usize, value: i32) -> i32 {
    let (low, high, _) = RANGES[k];
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

pub const fn usual(k: usize) -> i32 {
    RANGES[k].2
}

impl Treat {
    pub fn get(&self, k: usize) -> i32 {
        self.0[k]
    }

    pub fn set(&mut self, k: usize, value: i32) {
        self.0[k] = within(k, value);
    }

    /// The same, set by the user: a colour is chosen to see it at work, so what it is for is switched on.
    pub fn choose(&mut self, k: usize, value: i32) {
        self.set(k, value);
        match k {
            KEY1 | KEY2 if self.0[k - 1] == 0 => self.0[k - 1] = CUT_NEW,
            TINT => self.0[FILTER] = TINTED,
            _ => {}
        }
    }

    /// No filter, and contrast, saturation and blur as usual. The tint's colour stays.
    pub fn plain_tone(&mut self) {
        for k in [FILTER, STRENGTH, CONTRAST, SATURATION, BLUR] {
            self.0[k] = usual(k);
        }
    }
}
