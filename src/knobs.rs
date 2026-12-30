//! The look of the faders' knobs: their shape and the picture inside them; and the small arrows of the
//! routing buttons and of the HARDWARE OUT buttons. The settings of all of these are in `Look`.
//!
//! A shape is an `Outline`: the same one fills the knob, cuts its picture and draws its ring, so nothing of
//! a picture can show outside the ring.

use crate::draw::{Gfx, BOLD, CENTER, CT};

/// What the user chose. The default is Voicemeeter's look.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub shape: Shape,
    /// Its size in percent of the usual one.
    pub size: u8,
    /// With a picture in the knob: the value is written over it.
    pub value: bool,
    /// The arrows' colours (None = Voicemeeter's own): on the routing buttons, on the HARDWARE OUT buttons.
    pub arrows: [Option<u32>; 2],
    /// The colour of the small dots inside the round knobs (None = Voicemeeter's own).
    pub dots: Option<u32>,
    /// The list of applications: the line of each volume slider, and the sound level over it.
    pub apps: [Option<u32>; 2],
    /// What fills the inside of each kind of control (None = Voicemeeter's own look), see `Inside`.
    pub fills: [Option<u32>; 9],
    /// The header: the box of VOICE, the word VOICE, the word MEETER, the word Potato.
    pub logo: [Option<u32>; 4],
    /// The cassette: its label, the writing on it, the body, the lower part, the tape with the clock, the wheels.
    pub tape: [Option<u32>; 6],
    /// The outline and the text of each kind of control (None = as all outlines, as all text). The kinds in
    /// the order of `aim::group_of`.
    pub outlines: [Option<u32>; 7],
    pub texts: [Option<u32>; 7],
    /// What is on: the round knobs, Reverb and Delay (None = as the A1 to B3 buttons).
    pub on: [Option<u32>; 2],
    /// The panels of Comp., Gate and Denoiser (detail.rs): background, text, outline, the lines, their lit
    /// part, their marks, a button that is on. None = see `detail::Details::draw`.
    pub detail: [Option<u32>; 7],
    /// How solid their background is, in percent (0 = none: the deck's own pictures show).
    pub detail_back: u8,
    /// What a set limiter keeps out in the level meters: the area with its line, and the number in it.
    pub limit: [Option<u32>; 2],
    /// How solid the area is, in percent.
    pub limit_back: u8,
    /// How thick the outlines of each place are, in tenths of a pixel (0 = as Voicemeeter's, with the
    /// thickness for all lines): the kinds of `outlines`, then the `PLACE_` ones.
    pub widths: [u8; PLACES],
    /// The shape of the faders' track.
    pub track: Track,
    /// The lines inside the INTELLIPAN panels: colour, how solid in percent, drawn at all.
    pub pad_line: Option<u32>,
    pub pad_solid: u8,
    pub pad_lines: bool,
    /// The edge around the bars of the level meters: its colour (None = as their background), drawn at all.
    pub meter_edge: Option<u32>,
    pub meter_edged: bool,
    /// How solid it is (0 to 100 percent) and its brightness (10 to 150).
    pub edge_look: [u8; 2],
    /// The small EQ button over an INTELLIPAN panel while it is on: its letters, its outline (None = as mono).
    pub eq: [Option<u32>; 2],
    /// The arrows of the HARDWARE OUT buttons are drawn. (Those of the routing buttons: `Theme::arrows`.)
    pub out_arrows: bool,
    /// The cassette's state box: the letters, the outline and the marks of "input", the box behind them; the
    /// words REC, play and pause. Then its level display: the blue, green and red cells, what is behind them.
    pub tape_state: [Option<u32>; 11],
    /// The box behind the state's word is drawn.
    pub state_back: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look { shape: Shape::Circle, size: 100, value: true, arrows: [None; 2], dots: None, apps: [None; 2], fills: [None; 9], logo: [None; 4], tape: [None; 6], outlines: [None; 7], texts: [None; 7], on: [None; 2], detail: [None; 7], detail_back: 100, limit: [None; 2], limit_back: LIMIT_USUAL, widths: [0; PLACES], track: Track::Cylinder, pad_line: None, pad_solid: 100, pad_lines: true, meter_edge: None, meter_edged: true, edge_look: [100; 2], eq: [None; 2], out_arrows: true, tape_state: [None; 11], state_back: true }
    }
}

/// The kinds of controls with a fill of their own.
#[derive(Clone, Copy)]
pub enum Inside {
    FaderKnob,
    RoundKnob,
    FxReturn,
    /// A1 to B3, on the strips and beside the cassette.
    Routing,
    /// A1 to A5 of HARDWARE OUT.
    DeviceOut,
    Button,
    /// Reverb and Delay.
    Effect,
    Cassette,
    /// Menu and settings.
    Top,
}

const FILL_KEYS: [&str; 9] = ["fill_fader_knob", "fill_round_knob", "fill_fx_return", "fill_routing", "fill_hardware_out", "fill_button", "fill_effect", "fill_cassette", "fill_top"];
const LOGO_KEYS: [&str; 4] = ["logo_box_colour", "logo_voice_colour", "logo_meeter_colour", "potato_colour"];
const TAPE_KEYS: [&str; 6] = ["tape_label", "tape_writing", "tape_body", "tape_lower", "tape_strip", "tape_wheels"];

const STATE_KEYS: [&str; 11] = ["tape_input_text", "tape_input_outline", "tape_input_marks", "tape_input_back", "tape_rec", "tape_play", "tape_pause", "tape_level_blue", "tape_level_green", "tape_level_red", "tape_level_back"];

const KIND_KEYS: [&str; 16] = [
    "outline_routing", "outline_button", "outline_hardware_out", "outline_round_knob", "outline_fx_return", "outline_effect", "outline_top",
    "text_routing", "text_button", "text_hardware_out", "text_round_knob", "text_fx_return", "text_effect", "text_top",
    "on_round_knob", "on_effect",
];

const DETAIL_KEYS: [&str; 7] = ["detail_back", "detail_text", "detail_outline", "detail_line", "detail_line_lit", "detail_mark", "detail_on"];
const LIMIT_KEYS: [&str; 2] = ["limit_colour", "limit_text"];

// Actions of the settings window (see panelwin.rs), for the place "Colours and lines".
/// The knobs' shape: lparam = its place in `Shape::ALL`.
pub const SHAPE: usize = 120;
/// Their size: lparam = percent.
pub const SIZE: usize = 159;
pub const SIZES: (i32, i32) = (60, 125);
/// Shows or hides the value over the picture / the arrows of the HARDWARE OUT buttons.
pub const VALUE: usize = 121;
pub const OUT_ARROWS: usize = 122;
/// The colours: ARROW_FIRST + 0 (arrows of the routing buttons), + 1 (of HARDWARE OUT), + 2 (dots of the
/// round knobs), + 3 and + 4 (lines and sound levels of the application list), + 5 to + 13 (the fills, in
/// the order of `Inside`), + 14 to + 17 (the header, see `Look::logo`),
/// + 18 to + 23 (the cassette, see `Look::tape`), + 24 to + 30 and + 31 to + 37 (outlines and texts of each
/// kind of control), + 38 and + 39 (what is on, see `Look::on`), + 40 to + 46 (see `Look::detail`),
/// + 47 and + 48 (see `Look::limit`), + 49 (see `Look::pad_line`), + 50 (see `Look::meter_edge`),
/// + 51 and + 52 (see `Look::eq`), lparam = 0xRRGGBB.
pub const ARROW_FIRST: usize = 160;
/// One of these colours back to Voicemeeter's: lparam = its place in `COLOURS`.
pub const ARROW_RESET: usize = 220;
/// How solid the background of the Comp., Gate and Denoiser panels is: lparam = 0..100.
pub const DETAIL_BACK: usize = 221;
/// How solid the limiters' area in the level meters is: lparam = 0..100, and what it is at first.
pub const LIMIT_BACK: usize = 222;
pub const LIMIT_USUAL: u8 = 35;
/// How solid the lines inside the INTELLIPAN panels are: lparam = 0..100, and to show or hide them.
pub const PAD_SOLID: usize = 223;
pub const PAD_LINES: usize = 224;
/// The shape of the faders' track: lparam = its place in `Track::ALL`.
pub const TRACK: usize = 225;
/// Shows or hides the edge around the bars of the level meters.
pub const METER_EDGE: usize = 226;
/// How solid that edge is (lparam = 0..100), and its brightness (10..150).
pub const EDGE_SOLID: usize = 227;
pub const EDGE_BRIGHT: usize = 228;

/// How thick the outlines of place n are: LINE_FIRST + n, lparam = tenths of a pixel, 0 = as all lines.
pub const LINE_FIRST: usize = 230;
pub const LINE_MOST: i32 = 60;
pub const PLACE_FADERS: usize = 7;
pub const PLACE_PADS: usize = 8;
pub const PLACE_TAPE: usize = 9;
pub const PLACE_APPS: usize = 10;
pub const PLACE_DETAILS: usize = 11;
pub const PLACE_SURROUND: usize = 12;
pub const PLACE_PAD_LINES: usize = 13;
pub const PLACES: usize = 14;

/// A thickness as it is kept: thinner than 0.3 there would be nothing to see.
pub fn width(tenths: i32) -> u8 {
    if tenths <= 0 { 0 } else { tenths.clamp(3, LINE_MOST) as u8 }
}

/// The colours after `ARROW_FIRST` + 52: STATE_FIRST + 0 to + 10 (see `Look::tape_state`), lparam = 0xRRGGBB.
pub const STATE_FIRST: usize = 270;
/// Shows or hides the box behind the cassette's state.
pub const STATE_BACK: usize = 281;
/// The first of them in `COLOURS`.
const STATE_AT: usize = 53;

/// The action that sets colour `k` of `COLOURS`.
pub fn set_action(k: usize) -> usize {
    if k < STATE_AT { ARROW_FIRST + k } else { STATE_FIRST + k - STATE_AT }
}

/// These colours count as numbers 100 to 163 among the colours of the settings window.
pub const COLOUR_FIRST: usize = 100;
/// Their names there, and what they are without a colour of the user's.
pub const COLOURS: [(&str, &str); 64] = [("Arrows on A1-B3", "as the button"), ("Arrows, HARDWARE OUT", "Voicemeeter's own"), ("Dots inside the round knobs", "Voicemeeter's own"), ("App list: lines under the names", "Voicemeeter's own"), ("App list: sound level", "green"), ("Inside the fader knobs", "Voicemeeter's own"), ("Inside the round knobs", "Voicemeeter's own"), ("Inside the External FX Return knobs", "Voicemeeter's own"), ("Inside the A1-B3 buttons", "Voicemeeter's own"), ("Inside A1-A5, HARDWARE OUT", "Voicemeeter's own"), ("Inside the other buttons", "Voicemeeter's own"), ("Inside Reverb and Delay", "Voicemeeter's own"), ("Inside the cassette buttons", "Voicemeeter's own"), ("Inside Menu and settings", "Voicemeeter's own"), ("Logo: the box of VOICE", "Voicemeeter's own"), ("Logo: the word VOICE", "Voicemeeter's own"), ("Logo: the word MEETER", "Voicemeeter's own"), ("The word Potato", "Voicemeeter's own"), ("Cassette: the label", "Voicemeeter's own"), ("Cassette: writing on the label", "Voicemeeter's own"), ("Cassette: the body", "Voicemeeter's own"), ("Cassette: the lower part", "Voicemeeter's own"), ("Cassette: tape and clock", "Voicemeeter's own"), ("Cassette: the wheels", "Voicemeeter's own"),
    ("A1-B3: outline", "as all outlines"), ("These buttons: outline", "as all outlines"), ("HARDWARE OUT: outline", "as all outlines"), ("Round knobs: outline", "as all outlines"), ("External FX Return: outline", "as all outlines"), ("Reverb, Delay: outline", "as all outlines"), ("Menu, settings: outline", "as all outlines"),
    ("A1-B3: text", "as all text"), ("These buttons: text", "as all text"), ("HARDWARE OUT: text", "as all text"), ("Round knobs: number", "as all text"), ("External FX Return: text", "as all text"), ("Reverb, Delay: text", "as all text"), ("Menu, settings: text", "as all text"),
    ("Round knobs: when turned up", "as A1-B3 when on"), ("Reverb, Delay: when on", "as A1-B3 when on"),
    ("Panels: background", "dark blue"), ("Panels: text and numbers", "fits the background"), ("Panels: outlines", "as all outlines"), ("Panels: lines", "dark"), ("Panels: lines, lit part", "as A1-B3 when on"), ("Panels: slider marks", "light grey"), ("Panels: buttons when on", "as A1-B3 when on"),
    ("Limiter: area and line", "yellow"), ("Limiter: number", "as all text"),
    ("Lines inside INTELLIPAN", "as all outlines"), ("Edge around the bars", "as the meters' background"),
    ("Small EQ: letters when on", "as mono, Post, VBAN"), ("Small EQ: outline when on", "as mono, Post, VBAN"),
    ("Input: letters", "red"), ("Input: outline", "red"), ("Input: small marks", "red"), ("Input: box behind it", "grey"), ("REC, while it records", "red"), ("play, while it plays", "green"), ("pause", "yellow"),
    ("Level: blue cells", "dark blue"), ("Level: green cells", "dark green"), ("Level: red cells", "dark red"), ("Level: behind the cells", "grey, black over a picture")];
const D: u32 = crate::draw::DIM;
const T: u32 = 0xFFFFFF;
const ON: u32 = crate::layout::GREEN;
/// The colour their dialog starts with when none is set.
pub const COLOUR_START: [u32; 64] = [crate::draw::DIM, 0xB8C4CE, 0xD0D6DC, 0x6F8CA0, 0x24A731, 0x6F7D89, 0x2C3D4D, 0x2C3D4D, 0x2C3D4D, 0x3C5267, 0x2C3D4D, 0x22303C, 0x11222C, 0x2C3D4D, 0xFF4628, 0xF4F0F0, 0xCCCDD1, 0xD9B278, 0xDCDCC8, 0x111111, 0x57616C, 0x57616C, 0x545454, 0xCAE0F6, D, D, D, D, D, D, D, T, T, T, T, T, T, T, ON, ON, 0x22303D, 0xE6ECF0, D, 0x0E161D, ON, 0xC8D2DA, ON, crate::layout::YELLOW, 0xF2E28A, 0x38454E, 0x101010, 0x68E6F8, 0x68E6F8, 0xF8634D, 0xF8634D, 0xF8634D, 0x404147, 0xF8634D, 0x70C399, 0xEFC24A, 0x002733, 0x003200, 0x2E0000, 0x4A525B];

impl Look {
    /// One line of the settings file. False when it is not about any of this.
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        let value = value.trim();
        match key {
            "knob_shape" => self.shape = Shape::ALL.into_iter().find(|s| s.key() == value).unwrap_or_default(),
            "knob_size" => self.size = value.parse().unwrap_or(100).clamp(SIZES.0 as u8, SIZES.1 as u8),
            "knob_value" => self.value = value != "hidden",
            "detail_opacity" => self.detail_back = value.parse().unwrap_or(100).min(100),
            "limit_opacity" => self.limit_back = value.parse().unwrap_or(LIMIT_USUAL).min(100),
            "pad_line_opacity" => self.pad_solid = value.parse().unwrap_or(100).min(100),
            "pad_lines" => self.pad_lines = value != "hidden",
            "pad_line_colour" => self.pad_line = colour(value),
            "meter_edge" => self.meter_edged = value != "hidden",
            "meter_edge_opacity" => self.edge_look[0] = value.parse().unwrap_or(100).min(100),
            "meter_edge_bright" => self.edge_look[1] = value.parse().unwrap_or(100).clamp(10, 150),
            "small_eq_text" => self.eq[0] = colour(value),
            "small_eq_outline" => self.eq[1] = colour(value),
            "meter_edge_colour" => self.meter_edge = colour(value),
            "line_widths" => {
                for (own, text) in self.widths.iter_mut().zip(value.split(',')) {
                    *own = width(text.trim().parse().unwrap_or(0));
                }
            }
            "fader_track" => self.track = Track::ALL.into_iter().find(|s| s.key() == value).unwrap_or_default(),
            "out_arrows" => self.out_arrows = value != "hidden",
            "tape_input_box" => self.state_back = value != "hidden",
            "route_arrow_colour" => self.arrows[0] = colour(value),
            "out_arrow_colour" => self.arrows[1] = colour(value),
            "knob_dot_colour" => self.dots = colour(value),
            "app_line_colour" => self.apps[0] = colour(value),
            "app_level_colour" => self.apps[1] = colour(value),
            _ => match FILL_KEYS.iter().chain(&LOGO_KEYS).chain(&TAPE_KEYS).chain(&KIND_KEYS).chain(&DETAIL_KEYS).chain(&LIMIT_KEYS).position(|k| *k == key) {
                Some(n) => *self.colour_mut(5 + n) = colour(value),
                None => match STATE_KEYS.iter().position(|k| *k == key) {
                    Some(n) => self.tape_state[n] = colour(value),
                    None => return false,
                },
            },
        }
        true
    }

    pub fn lines(&self) -> String {
        let hex = |c: Option<u32>| c.map(|c| format!("{c:06X}")).unwrap_or_default();
        let shown = |on: bool| if on { "shown" } else { "hidden" };
        let mut out = format!("knob_shape={}\nknob_value={}\nout_arrows={}\nroute_arrow_colour={}\nout_arrow_colour={}\nknob_dot_colour={}\napp_line_colour={}\napp_level_colour={}\n", self.shape.key(), shown(self.value), shown(self.out_arrows), hex(self.arrows[0]), hex(self.arrows[1]), hex(self.dots), hex(self.apps[0]), hex(self.apps[1]));
        out += &format!("knob_size={}\ndetail_opacity={}\nlimit_opacity={}\npad_lines={}\npad_line_opacity={}\npad_line_colour={}\nfader_track={}\nline_widths={}\n", self.size, self.detail_back, self.limit_back, shown(self.pad_lines), self.pad_solid, hex(self.pad_line), self.track.key(), self.widths.map(|w| w.to_string()).join(","));
        out += &format!("meter_edge={}\nmeter_edge_colour={}\nmeter_edge_opacity={}\nmeter_edge_bright={}\nsmall_eq_text={}\nsmall_eq_outline={}\n", shown(self.meter_edged), hex(self.meter_edge), self.edge_look[0], self.edge_look[1], hex(self.eq[0]), hex(self.eq[1]));
        for (key, own) in FILL_KEYS.iter().chain(&LOGO_KEYS).chain(&TAPE_KEYS).chain(&KIND_KEYS).chain(&DETAIL_KEYS).chain(&LIMIT_KEYS).zip(self.fills.into_iter().chain(self.logo).chain(self.tape).chain(self.outlines).chain(self.texts).chain(self.on).chain(self.detail).chain(self.limit)) {
            out += &format!("{key}={}\n", hex(own));
        }
        out += &format!("tape_input_box={}\n", shown(self.state_back));
        for (key, own) in STATE_KEYS.iter().zip(self.tape_state) {
            out += &format!("{key}={}\n", hex(own));
        }
        out
    }

    /// The size as a factor, for a fader whose round knob has the radius `r`. Beside the buses' faders there
    /// is hardly any room for more.
    fn factor(&self, r: f32) -> f32 {
        (self.size as f32 / 100.0).min(if r > 22.0 { 1.25 } else { 1.05 })
    }

    /// See `Shape`, in the size chosen.
    pub fn outline(&self, cx: f32, cy: f32, r: f32, inset: f32) -> Outline {
        self.shape.sized(cx, cy, r, inset, self.factor(r))
    }

    pub fn reach(&self, r: f32, track: f32) -> f32 {
        self.shape.reach(r, track, self.factor(r))
    }

    pub fn tag(&self, ky: f32, r: f32) -> Option<(f32, f32)> {
        self.shape.tag(ky, r, self.factor(r))
    }

    /// Colour `n` of `COLOURS`.
    pub fn colour(&self, n: usize) -> Option<u32> {
        let mut look = *self;
        *look.colour_mut(n)
    }

    fn colour_mut(&mut self, n: usize) -> &mut Option<u32> {
        match n {
            0 | 1 => &mut self.arrows[n],
            2 => &mut self.dots,
            3 | 4 => &mut self.apps[n - 3],
            5..=13 => &mut self.fills[n - 5],
            14..=17 => &mut self.logo[n - 14],
            18..=23 => &mut self.tape[n - 18],
            24..=30 => &mut self.outlines[n - 24],
            31..=37 => &mut self.texts[n - 31],
            38 | 39 => &mut self.on[n - 38],
            40..=46 => &mut self.detail[n - 40],
            47 | 48 => &mut self.limit[n - 47],
            49 => &mut self.pad_line,
            50 => &mut self.meter_edge,
            51 | 52 => &mut self.eq[n - 51],
            _ => &mut self.tape_state[(n - STATE_AT).min(10)],
        }
    }

    /// An action of the settings window.
    pub fn change(&mut self, action: usize, value: isize) {
        let n = value.max(0) as usize;
        match action {
            SHAPE => self.shape = Shape::ALL.get(n).copied().unwrap_or_default(),
            SIZE => self.size = (value as i32).clamp(SIZES.0, SIZES.1) as u8,
            DETAIL_BACK => self.detail_back = value.clamp(0, 100) as u8,
            LIMIT_BACK => self.limit_back = value.clamp(0, 100) as u8,
            PAD_SOLID => self.pad_solid = value.clamp(0, 100) as u8,
            PAD_LINES => self.pad_lines = !self.pad_lines,
            EDGE_SOLID => self.edge_look[0] = value.clamp(0, 100) as u8,
            EDGE_BRIGHT => self.edge_look[1] = value.clamp(10, 150) as u8,
            METER_EDGE => self.meter_edged = !self.meter_edged,
            a if (LINE_FIRST..LINE_FIRST + PLACES).contains(&a) => self.widths[a - LINE_FIRST] = width(value as i32),
            TRACK => self.track = Track::ALL.get(n).copied().unwrap_or_default(),
            STATE_BACK => self.state_back = !self.state_back,
            a if (STATE_FIRST..STATE_BACK).contains(&a) => self.tape_state[a - STATE_FIRST] = Some(value as u32 & 0xFF_FFFF),
            VALUE => self.value = !self.value,
            OUT_ARROWS => self.out_arrows = !self.out_arrows,
            ARROW_RESET => *self.colour_mut(n) = None,
            a if (ARROW_FIRST..ARROW_RESET).contains(&a) => *self.colour_mut(a - ARROW_FIRST) = Some(value as u32 & 0xFF_FFFF),
            _ => {}
        }
    }
}

fn colour(hex: &str) -> Option<u32> {
    u32::from_str_radix(hex, 16).ok().filter(|c| *c <= 0xFF_FFFF)
}

/// The track of a fader, which its knob runs along.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Track {
    #[default]
    Cylinder,
    Rectangle,
    /// Slightly rounded corners.
    Rounded,
    /// Cut corners.
    Cut,
    /// Round at the top, straight at the bottom.
    Dome,
    /// One line in the middle, down to the caption.
    Line,
}

impl Track {
    pub const ALL: [Track; 6] = [Track::Cylinder, Track::Rectangle, Track::Rounded, Track::Cut, Track::Dome, Track::Line];

    fn key(self) -> &'static str {
        ["cylinder", "rectangle", "rounded", "cut", "dome", "line"][self as usize]
    }

    pub fn name(self) -> &'static str {
        ["Cylinder", "Rectangle", "Rounded", "Cut", "Dome", "Line"][self as usize]
    }

    /// Draws it, filled, or as an outline `line` wide.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(self, g: &Gfx, x: f32, y: f32, w: f32, h: f32, line: Option<f32>, hex: u32) {
        let half = w / 2.0;
        let round = |r: f32| match line {
            Some(sw) => g.rr_o(x, y, w, h, r, sw, hex, 1.0),
            None => g.rr(x, y, w, h, r, hex, 1.0),
        };
        match self {
            Track::Cylinder => round(half),
            Track::Rectangle => round(0.0),
            Track::Rounded => round(half * 0.4),
            Track::Cut => {
                let c = half * 0.6;
                let corners = [(x + c, y), (x + w - c, y), (x + w, y + c), (x + w, y + h - c), (x + w - c, y + h), (x + c, y + h), (x, y + h - c), (x, y + c)];
                match line {
                    Some(sw) => g.poly_o(&corners, sw, hex, 1.0),
                    None => g.poly(&corners, hex, 1.0),
                }
            }
            Track::Dome => {
                g.clip(x - 4.0, y - 4.0, w + 8.0, half + 4.0);
                round(half);
                g.unclip();
                g.clip(x - 4.0, y + half, w + 8.0, h - half + 4.0);
                round(0.0);
                g.unclip();
            }
            Track::Line if line.is_some() => g.line_o(x + half, y, x + half, y + h, 2.0, hex, 1.0),
            Track::Line => g.line(x + half, y, x + half, y + h, 4.0, hex, 1.0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Shape {
    #[default]
    Circle,
    Rectangle,
    Square,
    Capsule,
    Diamond,
    Hexagon,
    Line,
}

/// The knob radius of the strips' faders; those of the buses are smaller.
pub const STRIP_R: f32 = 24.0;

impl Shape {
    pub const ALL: [Shape; 7] = [Shape::Circle, Shape::Rectangle, Shape::Square, Shape::Capsule, Shape::Diamond, Shape::Hexagon, Shape::Line];

    fn key(self) -> &'static str {
        ["circle", "rectangle", "square", "capsule", "diamond", "hexagon", "line"][self as usize]
    }

    pub fn name(self) -> &'static str {
        ["Circle", "Rectangle", "Square", "Capsule", "Diamond", "Hexagon", "Line"][self as usize]
    }

    /// Half the width and half the height, for a fader whose round knob has the radius `r`.
    fn half(self, r: f32) -> (f32, f32) {
        let big = r > 22.0;
        let pick = |strip: (f32, f32), bus: (f32, f32)| if big { strip } else { bus };
        match self {
            Shape::Circle => (r, r),
            Shape::Rectangle => pick((19.0, 10.0), (17.0, 9.0)),
            Shape::Square => pick((20.0, 20.0), (17.0, 17.0)),
            Shape::Capsule => pick((23.0, 11.0), (20.0, 10.0)),
            Shape::Diamond => pick((21.0, 21.0), (18.0, 18.0)),
            Shape::Hexagon => (r, r * 0.866),
            Shape::Line => pick((22.0, 4.0), (19.0, 3.5)),
        }
    }

    /// The outline `inset` units inside the knob's edge.
    pub fn outline(self, cx: f32, cy: f32, r: f32, inset: f32) -> Outline {
        self.sized(cx, cy, r, inset, 1.0)
    }

    /// The same, `s` times as large.
    fn sized(self, cx: f32, cy: f32, r: f32, inset: f32, s: f32) -> Outline {
        let (hw, hh) = self.half(r);
        let (hw, hh) = (hw * s, hh * s);
        // How far a slanted side moves the corners for one unit.
        let k = match self {
            Shape::Diamond => std::f32::consts::SQRT_2,
            Shape::Hexagon => 1.0 / 0.866,
            _ => 1.0,
        };
        let round = match self {
            Shape::Rectangle => 5.0 * hh / 10.0,
            Shape::Square => 8.0 * hh / 20.0,
            Shape::Capsule => hh,
            Shape::Line => 2.0,
            _ => 0.0,
        };
        let hh_in = if self == Shape::Hexagon { inset } else { inset * k };
        Outline { shape: self, cx, cy, hw: (hw - inset * k).max(0.1), hh: (hh - hh_in).max(0.1), round: (round - inset).max(0.0) }
    }

    /// How far to each side of the track the mouse finds the fader. (`track`: half the track's width.)
    fn reach(self, r: f32, track: f32, s: f32) -> f32 {
        (self.half(r).0 * s).max(track + 3.0)
    }

    /// The value has no room in the shape: it is written over the knob, in its own gap of the track.
    /// Gives the gap's top and height for a knob at `ky`.
    fn tag(self, ky: f32, r: f32, s: f32) -> Option<(f32, f32)> {
        let h = if r > 22.0 { 13.0 } else { 12.0 };
        (self == Shape::Line).then(|| (ky - self.half(r).1 * s - 0.5 - h, h))
    }
}

/// A shape at its place: centre, half width and half height, and the corners' radius.
#[derive(Clone, Copy, Debug)]
pub struct Outline {
    pub shape: Shape,
    pub cx: f32,
    pub cy: f32,
    pub hw: f32,
    pub hh: f32,
    pub round: f32,
}

impl Outline {
    /// The corners of the shapes made of straight lines.
    pub fn corners(&self) -> Option<Vec<(f32, f32)>> {
        let (cx, cy, w, h) = (self.cx, self.cy, self.hw, self.hh);
        match self.shape {
            Shape::Diamond => Some(vec![(cx - w, cy), (cx, cy - h), (cx + w, cy), (cx, cy + h)]),
            Shape::Hexagon => Some(vec![(cx - w, cy), (cx - w / 2.0, cy - h), (cx + w / 2.0, cy - h), (cx + w, cy), (cx + w / 2.0, cy + h), (cx - w / 2.0, cy + h)]),
            _ => None,
        }
    }

    /// The same shape around another centre, `s` times as large.
    pub fn at(&self, cx: f32, cy: f32, s: f32) -> Outline {
        Outline { cx, cy, hw: self.hw * s, hh: self.hh * s, round: self.round * s, ..*self }
    }
}

/// The user's colours are drawn as they are, over a background picture too.
/// The veil behind a number of the colour `ink` at (cx, cy), over a picture.
pub fn behind(g: &Gfx, cx: f32, cy: f32, w: f32, h: f32, ink: u32) {
    let (hex, a) = veil(ink);
    plate(g, cx - w / 2.0, cy - h / 2.0, w, h, hex, a);
}

fn plate(g: &Gfx, x: f32, y: f32, w: f32, h: f32, hex: u32, a: f32) {
    g.own(|| g.rr(x, y, w, h, 4.0, hex, a));
}

/// How bright a colour looks (0..1), and how far a text stands out from what is behind it (1..21), as the
/// rules for readable pages count it.
fn light(rgb: [f32; 3]) -> f32 {
    let line = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    0.2126 * line(rgb[0]) + 0.7152 * line(rgb[1]) + 0.0722 * line(rgb[2])
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The veil behind a number of the colour `ink` over a picture: black or white, whichever the number stands
/// out from, and as strong as it takes whatever the picture shows there. White and black need the least.
fn veil(ink: u32) -> (u32, f32) {
    let ink = light([16, 8, 0].map(|shift| (ink >> shift & 255) as f32 / 255.0));
    let black = contrast(ink, 0.0) > contrast(ink, 1.0);
    // The worst picture for a black veil is a white one, and the other way round.
    let left = |a: f32| if black { 1.0 - a } else { a };
    let a = (10..18).map(|n| n as f32 * 0.05).find(|a| contrast(ink, light([left(*a); 3])) >= 3.9).unwrap_or(0.9);
    (if black { 0x000000 } else { 0xFFFFFF }, a)
}

/// The largest size of the value whose corners stay inside a diamond of half width `hw`.
fn in_diamond(label: &str, hw: f32) -> f32 {
    let wide: f32 = label.chars().map(|c| if matches!(c, '.' | '-') { 0.31 } else if c == 'B' { 0.72 } else { 0.58 }).sum();
    (hw / (wide / 2.0 + 0.36)).max(5.0)
}

/// A fader's knob at (cx, ky): `r` = radius of the round one, `ring` = the colour of its ring. `picture`
/// draws the user's picture into an outline, and is false when there is none.
pub fn knob(g: &Gfx, cx: f32, ky: f32, r: f32, v: f32, picture: impl Fn(&Outline) -> bool) {
    let look = g.knob_look();
    let shape = look.shape;
    let big = r > 22.0;
    let sw = crate::draw::LINE;
    // The value grows and shrinks with the knob, as far as it can still be read.
    let grown = look.factor(r).clamp(0.75, 1.25);
    // Over a background picture the disc is left out: only the ring and the value remain.
    let filled = g.inside(Inside::FaderKnob, |hex| g.shape(&look.outline(cx, ky, r, sw / 3.0), hex, 1.0));
    if !filled && !g.pictured() {
        g.shape(&look.outline(cx, ky, r, sw / 3.0), 0x6F7D89, 0.90);
        // The lighter diagonal band, as high as the shape has room for it.
        let whole = look.outline(cx, ky, r, 0.0);
        let (hw, hh) = (whole.hw, whole.hh);
        let m = hw.min(hh);
        let bh = match shape {
            Shape::Circle => hh - 4.0,
            Shape::Diamond => hh * 0.3,
            Shape::Hexagon => hh * 0.65,
            _ => hh - 3.0,
        };
        let (bw, lean) = (m * 0.26, m * 0.36);
        if shape != Shape::Line {
            g.poly(&[(cx + lean - bw * 0.2, ky - bh), (cx + lean + bw, ky - bh), (cx - lean + bw * 0.2, ky + bh), (cx - lean - bw, ky + bh)], 0xFFFFFF, 0.10);
        }
    }
    // The picture ends under the middle of the ring; a little before it when the user's thin lines would let
    // its soft edge show on the other side.
    let pictured = picture(&look.outline(cx, ky, r, sw / 2.0 + 0.3 * (1.0 - g.line_factor()).max(0.0)));
    let label = if v.abs() < 0.05 { "0dB".to_string() } else { format!("{v:.1}") };
    let size = if big { 12.0 } else { 11.0 } * if look.tag(ky, r).is_some() { 1.0 } else { grown };
    let tag = look.tag(ky, r);
    let size = if shape == Shape::Diamond { size.min(in_diamond(&label, look.outline(cx, ky, r, sw).hw)) } else { size };
    if pictured && look.value && tag.is_none() {
        // A veil behind the number. It ends under the ring.
        let (hex, a) = veil(g.own_text(0xFFFFFF));
        let inner = look.outline(cx, ky, r, sw / 2.0);
        let (w, h) = ((6.0 + size * 0.5 * label.len() as f32).min(inner.hw * 2.0), size.min(inner.hh * 2.0));
        plate(g, cx - w / 2.0, ky - h / 2.0, w, h, hex, a);
    }
    g.in_fader(|ring| g.shape_o(&look.outline(cx, ky, r, sw / 2.0), sw, ring, 1.0));
    if pictured && !look.value {
        return;
    }
    if let Some((top, h)) = tag {
        let w = if big { 38.0 } else { 32.0 };
        g.rr(cx - w / 2.0, top, w, h, 4.0, 0x586876, 1.0);
        return g.text(&label, cx - 24.0, top - 1.5, 49.0, h + 3.0, size, BOLD | CT, 0xFFFFFF, CENTER);
    }
    if !pictured && !filled && grown >= 0.9 && (shape == Shape::Circle || shape == Shape::Square || shape == Shape::Hexagon) {
        let (x, y, w, h, round) = if big { (18.5, 8.5, 38.0, 17.0, 6.0) } else { (14.5, 6.5, 30.0, 13.0, 5.0) };
        let w = if shape == Shape::Square { w - 4.0 } else { w };
        let x = if shape == Shape::Square { x - 2.0 } else { x };
        g.rr(cx - x, ky - y, w, h, round, 0x586876, 1.0);
    }
    if big {
        g.text(&label, cx - 22.0, ky - 9.0, 45.0, 17.0, size, BOLD | CT, 0xFFFFFF, CENTER);
    } else {
        g.text(&label, cx - 20.0, ky - 8.5, 41.0, 16.0, size, BOLD | CT, 0xFFFFFF, CENTER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back_as_they_were_written() {
        for shape in Shape::ALL {
            let look = Look { shape, size: 80, value: false, arrows: [Some(0x12AB00), None], dots: Some(0x00FF7F), apps: [None, Some(0xC0FFEE)], fills: [Some(1), None, Some(0xFFFFFF), None, Some(0), Some(0x102030), None, Some(2), None], logo: [None, Some(3), Some(4), Some(5)], tape: [Some(6), None, Some(7), None, None, Some(8)], outlines: [Some(3), None, None, Some(4), None, None, Some(5)], texts: [None, Some(6), None, None, None, Some(7), None], on: [None, Some(8)], detail: [Some(9), None, None, Some(10), None, None, Some(11)], detail_back: 35, limit: [None, Some(12)], limit_back: 70, widths: [0, 3, 0, 0, 25, 0, 0, 60, 0, 0, 0, 0, 0, 9], track: Track::Dome, meter_edge: Some(14), meter_edged: false, edge_look: [30, 140], eq: [Some(15), None], pad_line: Some(13), pad_solid: 45, pad_lines: false, out_arrows: false, tape_state: [Some(16), None, Some(17), Some(18), None, Some(19), None, Some(20), None, Some(21), Some(22)], state_back: false };
            let mut back = Look::default();
            for line in look.lines().lines() {
                let (key, value) = line.split_once('=').unwrap();
                assert!(back.read(key, value), "{key}");
            }
            assert_eq!(back, look);
        }
        let mut look = Look::default();
        for (key, value) in [("knob_shape", "star"), ("knob_value", ""), ("out_arrows", "x"), ("route_arrow_colour", "FFFFFFFF"), ("out_arrow_colour", "zz"), ("knob_dot_colour", ""), ("app_line_colour", "-1"), ("app_level_colour", "")] {
            assert!(look.read(key, value));
        }
        assert_eq!(look, Look::default());
        assert!(!look.read("panel1", "x"));
    }

    #[test]
    fn each_colour_is_set_and_reset_alone() {
        for k in 0..COLOURS.len() {
            let mut look = Look::default();
            look.change(set_action(k), 0x123456);
            for other in 0..COLOURS.len() {
                assert_eq!(look.colour(other), (other == k).then_some(0x123456));
            }
            look.change(ARROW_RESET, k as isize);
            assert_eq!(look, Look::default());
        }
    }

    #[test]
    fn settings_without_the_state_box_keep_its_look() {
        // As version 2.1 wrote them, and with values that mean nothing.
        let mut look = Look::default();
        for line in Look::default().lines().lines().filter(|l| !STATE_KEYS.iter().any(|k| l.starts_with(k)) && !l.starts_with("tape_input_box")) {
            let (key, value) = line.split_once('=').unwrap();
            assert!(look.read(key, value));
        }
        assert!(look.read("tape_input_text", "red") && look.read("tape_input_box", ""));
        assert_eq!(look, Look::default());
        look.change(STATE_BACK, 0);
        assert!(!look.state_back && look.lines().contains("tape_input_box=hidden\n"));
    }

    #[test]
    fn a_shared_theme_brings_the_state_box() {
        let look = Look { tape_state: std::array::from_fn(|n| Some(n as u32 * 7)), state_back: false, ..Look::default() };
        let at = std::env::temp_dir().join(format!("potatodeck-state-{}", std::process::id()));
        std::fs::create_dir_all(&at).unwrap();
        let file = at.join("state.potatotheme");
        crate::bundle::write(&file, &look.lines()).unwrap();
        let mut back = Look::default();
        for (key, value) in crate::bundle::read(&file, &at.join("out")).unwrap().lines().filter_map(|l| l.split_once('=')) {
            back.read(key, value);
        }
        std::fs::remove_dir_all(&at).unwrap();
        assert_eq!(back, look);
    }

    #[test]
    fn shapes_and_their_values_stay_in_the_lane() {
        // The faders of layout.rs: knob radius, half of the lane, its top and bottom, 0 dB, px per dB.
        for (r, lane, top, bottom, zero, px) in [(24.0f32, 24.0f32, 496.0f32, 746.0f32, 559.0f32, crate::layout::STRIP_PX_DB), (20.0, 20.0, 582.0, 747.0, 630.5, crate::layout::BUS_PX_DB)] {
            for look in Shape::ALL.into_iter().flat_map(|shape| [60, 100, 125].map(|size| Look { shape, size, ..Look::default() })) {
                let whole = look.outline(0.0, 0.0, r, 0.0);
                let (shape, hh) = (look.shape, whole.hh);
                // A knob made larger may reach a little over its lane, never to what is beside it.
                let over = if look.size > 100 { lane * 0.25 } else { 0.0 };
                assert!(whole.hw <= lane + over && look.reach(r, 10.0) <= (lane + over).max(13.0), "{shape:?}");
                for db in [crate::layout::GAIN_MIN, crate::layout::GAIN_MAX] {
                    let y = crate::layout::fader_y(zero, px, db);
                    assert!(y - hh >= top - over && y + hh <= bottom + over, "{shape:?} at {db}");
                    if let Some((tag, h)) = look.tag(y, r) {
                        assert!(tag >= top - 0.5 - over && tag + h <= y - hh, "{shape:?} at {db}: {tag}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_colour_can_be_read_over_every_picture() {
        assert_eq!(veil(0xFFFFFF).0, 0x000000);
        assert_eq!(veil(0x000000), (0xFFFFFF, 0.5));
        assert!(veil(0xFFFFFF).1 < 0.6);
        for ink in [0x808080, 0x7A8FA0, 0xC08040, 0xFF0000, 0x0000FF, 0x00FF00, 0x767676, 0x8000FF] {
            let part = |c: u32, shift: u32| (c >> shift & 255) as f32 / 255.0;
            let own = light([16, 8, 0].map(|s| part(ink, s)));
            let (hex, a) = veil(ink);
            for picture in [0x000000, 0xFFFFFF, 0x808080, ink] {
                let behind = light([16, 8, 0].map(|s| part(hex, s) * a + part(picture, s) * (1.0 - a)));
                assert!(contrast(own, behind) > 3.4, "{ink:06X} over {picture:06X}: {}", contrast(own, behind));
            }
        }
    }

    #[test]
    fn an_inset_outline_lies_inside_the_outer_one() {
        for shape in Shape::ALL {
            let (outer, inner) = (shape.outline(0.0, 0.0, 24.0, 0.0), shape.outline(0.0, 0.0, 24.0, 1.5));
            assert!(inner.hw < outer.hw && inner.hh < outer.hh && inner.round <= outer.round, "{shape:?}");
        }
    }
}
