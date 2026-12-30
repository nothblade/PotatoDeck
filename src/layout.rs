//! Where every control sits. All coordinates are pixels in a 1645x770 window, measured from the
//! Voicemeeter Potato main window. To add your own controls later, push more `Widget`s in `build`.

use std::ffi::CString;
use std::time::Instant;

pub const W: f32 = 1645.0;
pub const H: f32 = 770.0;
pub const HEADER_H: f32 = 95.0;

/// X of the centre of each master (bus) column: A1..A5, B1..B3.
pub const BUS_X: [f32; 8] = [1169.0, 1231.0, 1293.0, 1357.0, 1417.0, 1482.0, 1546.0, 1606.0];
pub const BUS_NAMES: [&str; 8] = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];
/// X of the fader centre and of the bus buttons of the three virtual inputs.
pub const VIRT_FADER_X: [f32; 3] = [829.0, 939.0, 1049.0];
pub const VIRT_BTN_X: [f32; 3] = [860.0, 970.0, 1080.0];
/// X of the first equalizer knob of each virtual input.
pub const VIRT_EQ_X: [f32; 3] = [832.0, 942.0, 1053.0];
// The original cycles through 14 modes (LeftOnly / RightOnly are not in the API manual
// but Voicemeeter accepts them); order, captions and colours as the original shows them.
pub const MODE_COUNT: usize = 14;
pub const MODES: [(&str, &str); MODE_COUNT] = [
    ("normal", "Normal\nmode"),
    ("Amix", "MIX\ndown A"),
    ("Bmix", "MIX\ndown B"),
    ("Repeat", "stereo\nRepeat"),
    ("Composite", "Comp\nosite"),
    ("TVMix", "Up Mix\nTV"),
    ("UpMix21", "Up Mix\n2.1"),
    ("UpMix41", "Up Mix\n4.1"),
    ("UpMix61", "Up Mix\n6.1"),
    ("LeftOnly", "LEFT\nonly"),
    ("RightOnly", "RIGHT\nonly"),
    ("CenterOnly", "Center\nonly"),
    ("LFEOnly", "LFE\nonly"),
    ("RearOnly", "Rear\nonly"),
];

// Measured from the original: the five hardware strips are not exactly 160 px apart,
// and a few controls sit a pixel off their column.
/// Left edge of each hardware input strip.
pub const STRIP_X: [f32; 5] = [0.0, 160.0, 320.0, 479.0, 639.0];
/// Per-strip X nudge of the three top knobs (Comp / Gate / Denoiser).
pub const STRIP_KNOB_DX: [f32; 5] = [1.0, 0.0, 0.0, 2.0, 1.0];
/// Per-strip X nudge of the fader.
pub const STRIP_FADER_DX: [f32; 5] = [0.0, 0.0, 0.0, 0.0, -1.0];
/// Left edge of each bus level meter; the bus fader centre is 38 px right of it.
pub const BUS_METER_X: [f32; 8] = [1142.0, 1204.0, 1266.0, 1328.0, 1390.0, 1455.0, 1517.0, 1579.0];
/// The colours of lit controls, which the user can replace: on (routing buttons, knobs, Reverb and
/// Delay), mute, solo, the light blue ones (mono, M.C, EQ, Post, VBAN), the buses' EQ, and SEL.
/// Then the three colours of the buses' mode buttons: normal and the mixes, composite, single channel.
pub const LIT: [u32; 9] = [GREEN, RED, YELLOW, CYAN, BLUE, SAND, MODE_BLUE, MODE_ORANGE, MODE_YELLOW];
/// One shade off the light blue of mono / EQ / Post, so that the two can be changed apart.
pub const MODE_BLUE: u32 = CYAN ^ 1;
pub const MODE_ORANGE: u32 = 0xFA9C00;
pub const MODE_YELLOW: u32 = 0xE7FF11;
pub const SAND: u32 = 0xD9B278;
pub const BLUE: u32 = 0x3A8DF0;

/// Fader law, measured on the original by stepping the gain from +12 to -60 dB and locating the
/// knob in window captures: the knob moves linearly, 186 px over 72 dB on the input strips and
/// 109 px over 72 dB on the buses.
pub const STRIP_PX_DB: f32 = 186.0 / 72.0;
pub const BUS_PX_DB: f32 = 109.0 / 72.0;
pub const GAIN_MIN: f32 = -60.0;
pub const GAIN_MAX: f32 = 12.0;

/// Y of the fader knob centre for a gain in dB.
pub fn fader_y(zero_y: f32, px_db: f32, db: f32) -> f32 {
    zero_y - db.clamp(GAIN_MIN, GAIN_MAX) * px_db
}

/// Gain in dB for a knob centre at `y` (the inverse of `fader_y`), in 0.1 dB steps.
pub fn fader_db(zero_y: f32, px_db: f32, y: f32) -> f32 {
    (((zero_y - y) / px_db).clamp(GAIN_MIN, GAIN_MAX) * 10.0).round() / 10.0
}

/// The limiters go from +12 dB (off) down to -40 dB on the inputs and -20 dB on the buses.
pub const LIMIT_OFF: f32 = 12.0;
pub const STRIP_LIMIT_MIN: f32 = -40.0;
pub const BUS_LIMIT_MIN: f32 = -20.0;

/// Y of a level in a meter (see `Kind::Limit`).
pub fn meter_y(strip: bool, top: f32, h: f32, db: f32) -> f32 {
    if !strip {
        return top + (12.0 - db) / 72.0 * h;
    }
    // The strips' cells: 6 px for 2 dB above zero, and for 60/33 dB below it.
    505.0 + 6.0 * if db >= 0.0 { 5.0 - db / 2.0 } else { 5.0 - db * 33.0 / 60.0 }
}

/// The level at a place in a meter (the inverse of `meter_y`), in 0.1 dB steps.
pub fn meter_db(strip: bool, top: f32, h: f32, y: f32) -> f32 {
    let db = if !strip {
        12.0 - (y - top) / h * 72.0
    } else {
        let cells = (y - 505.0) / 6.0;
        if cells <= 5.0 { (5.0 - cells) * 2.0 } else { (5.0 - cells) * 60.0 / 33.0 }
    };
    (db * 10.0).round() / 10.0
}

pub const GREEN: u32 = 0x70C399;
pub const RED: u32 = 0xFC634C;
pub const YELLOW: u32 = 0xEFC24A;
pub const CYAN: u32 = 0x68E6F8;

/// Every Voicemeeter parameter the window shows, with its last known value.
pub struct Params {
    pub names: Vec<CString>,
    pub vals: Vec<f32>,
    /// When this program last wrote the parameter: reads are ignored for a moment after, so a
    /// control being dragged is not pulled back by a stale value.
    pub touched: Vec<Option<Instant>>,
}

impl Params {
    pub fn new() -> Self {
        Params { names: Vec::new(), vals: Vec::new(), touched: Vec::new() }
    }

    pub fn id(&mut self, name: &str) -> usize {
        if let Some(i) = self.names.iter().position(|n| n.to_bytes() == name.as_bytes()) {
            return i;
        }
        self.names.push(CString::new(name).unwrap_or_default());
        self.vals.push(0.0);
        self.touched.push(None);
        self.names.len() - 1
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum KnobStyle {
    /// Value written inside the ring.
    Small,
    /// Large ring, value written beside it at (dx, dy) from the centre.
    Eq(f32, f32),
    /// The little FX return knobs.
    Tiny,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tog {
    /// "â–¶A1" routing button.
    Bus,
    /// mono / solo / Mute / SEL / EQ ...
    Pill,
    Post,
    /// Reverb / Delay box with ON/OFF under the name.
    Box,
    Vban,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Rewind,
    Forward,
    Play,
    Stop,
    Record,
}

#[derive(Clone, Copy, PartialEq)]
pub enum WinBtn {
    Menu,
    Help,
    Minimize,
    Close,
    Settings,
}

#[derive(Clone)]
pub enum Kind {
    Knob { min: f32, max: f32, def: f32, style: KnobStyle },
    /// `zero_y`: Y of the knob at 0 dB. `px_db`: pixels per dB. `r`: knob radius. `half`: half track width.
    Fader { zero_y: f32, px_db: f32, r: f32, half: f32 },
    /// `states`: 2 for on/off, more for buttons that cycle (bus mono, karaoke).
    Toggle { label: &'static str, style: Tog, states: i32, color: u32 },
    /// The INTELLIPAN panel of a hardware input: three panels, each with an X and a Y parameter.
    Pad { strip: usize, px: [usize; 3], py: [usize; 3] },
    /// The surround panner of a virtual input.
    Surround { py: usize },
    /// Bus mode button: cycles through MODES.
    Mode { ids: [usize; MODE_COUNT] },
    /// Recorder transport: writes 1 to the parameter.
    Action { icon: Icon },
    /// The limit line in a level meter. `strip`: the large meter of a hardware input, with its own scale;
    /// otherwise the meter's cells begin at `top` and are `h` high for +12 to -60 dB.
    Limit { strip: bool, top: f32, h: f32 },
    DeviceOut { bus: usize },
    DeviceIn { strip: usize },
    /// The "i" button of the virtual insert, there only at times (see insert.rs).
    Insert { strip: usize },
    Win(WinBtn),
}

/// Which of the round knobs' picture places the control belongs to: 0..5 the stereo inputs, 5 the virtual
/// inputs, 6 FX RET. of the buses, 7 External FX Return.
pub fn round_of(wd: &Widget) -> Option<usize> {
    match wd.kind {
        Kind::Knob { style: KnobStyle::Tiny, .. } => Some(7),
        Kind::Knob { style: KnobStyle::Eq(..), .. } => Some(5),
        Kind::Knob { .. } if wd.x > 1133.0 => Some(6),
        Kind::Knob { .. } => Some(((wd.x + wd.w / 2.0) / 160.0).clamp(0.0, 4.0) as usize),
        _ => None,
    }
}

/// Which of the pictures of the effect buttons the control has: 0 Reverb, 1 Delay.
pub fn effect_of(wd: &Widget) -> Option<usize> {
    match wd.kind {
        Kind::Toggle { style: Tog::Box, label, .. } => Some((label == "Delay") as usize),
        _ => None,
    }
}

#[derive(Clone)]
pub struct Widget {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Index into `Params`, or `usize::MAX` for controls with no single parameter.
    pub param: usize,
    pub kind: Kind,
}

pub const NONE: usize = usize::MAX;

struct Builder<'a> {
    p: &'a mut Params,
    out: Vec<Widget>,
}

impl Builder<'_> {
    fn add(&mut self, x: f32, y: f32, w: f32, h: f32, param: &str, kind: Kind) {
        let param = if param.is_empty() { NONE } else { self.p.id(param) };
        self.out.push(Widget { x, y, w, h, param, kind });
    }

    fn knob(&mut self, cx: f32, cy: f32, r: f32, param: &str, min: f32, max: f32, style: KnobStyle) {
        let def = if min < 0.0 { 0.0 } else { min };
        self.add(cx - r, cy - r, r * 2.0, r * 2.0, param, Kind::Knob { min, max, def, style });
    }

    fn toggle(&mut self, x: f32, y: f32, w: f32, h: f32, param: &str, label: &'static str, style: Tog, color: u32) {
        self.add(x, y, w, h, param, Kind::Toggle { label, style, states: 2, color });
    }

    /// A level meter as the place to set its limiter. Until the first read the limiter counts as off.
    fn limit(&mut self, x: f32, y: f32, w: f32, h: f32, param: &str, strip: bool) {
        // The cells of the thin meters are 3 px apart, 3 px in from both ends (draw::thin_meter).
        let cells = ((h - 6.0) / 3.0).floor() * 3.0;
        self.add(x, y, w, h, param, Kind::Limit { strip, top: y + 3.0, h: cells });
        if let Some(id) = self.out.last().map(|wd| wd.param) {
            self.p.vals[id] = LIMIT_OFF;
        }
    }

    /// The A1..B3 column plus the three buttons under it, shared by hardware and virtual inputs.
    fn routing(&mut self, x: f32, strip: usize) {
        let s = format!("Strip[{strip}]");
        for (k, name) in BUS_NAMES.iter().enumerate() {
            let y = if k < 5 { 495.0 + 21.0 * k as f32 } else { 603.0 + 21.0 * (k - 5) as f32 };
            self.toggle(x, y, 41.0, 19.0, &format!("{s}.{name}"), name, Tog::Bus, GREEN);
        }
        match strip {
            0..=4 => self.toggle(x, 669.0, 41.0, 24.0, &format!("{s}.Mono"), "mono", Tog::Pill, CYAN),
            6 => self.add(x, 669.0, 41.0, 24.0, &format!("{s}.Karaoke"), Kind::Toggle { label: "K", style: Tog::Pill, states: 5, color: CYAN }),
            _ => self.toggle(x, 669.0, 41.0, 24.0, &format!("{s}.MC"), "M.C", Tog::Pill, CYAN),
        }
        self.toggle(x, 696.0, 41.0, 25.0, &format!("{s}.Solo"), "solo", Tog::Pill, YELLOW);
        self.toggle(x, 724.0, 41.0, 24.0, &format!("{s}.Mute"), "Mute", Tog::Pill, RED);
    }
}

pub fn build(p: &mut Params) -> Vec<Widget> {
    let mut b = Builder { p, out: Vec::new() };

    // ---- Five hardware inputs, 160 px apart.
    for i in 0..5 {
        let x0 = STRIP_X[i];
        let s = format!("Strip[{i}]");
        // The title and the device name under it.
        b.add(x0 + 4.0, 46.0, 150.0, 40.0, "", Kind::DeviceIn { strip: i });
        b.toggle(x0 + 123.0, 106.0, 27.0, 17.0, &format!("{s}.EQ.on"), "EQ", Tog::Pill, CYAN);

        let px = [b.p.id(&format!("{s}.Pan_x")), b.p.id(&format!("{s}.Color_x")), b.p.id(&format!("{s}.fx_x"))];
        let py = [b.p.id(&format!("{s}.Pan_y")), b.p.id(&format!("{s}.Color_y")), b.p.id(&format!("{s}.fx_y"))];
        b.add(x0 + 7.0, 130.0, 143.0, 127.0, "", Kind::Pad { strip: i, px, py });

        for (k, name) in ["Comp", "Gate", "Denoiser"].iter().enumerate() {
            b.knob(x0 + [27.0, 77.0, 128.0][k] + STRIP_KNOB_DX[i], 310.0, 20.0, &format!("{s}.{name}"), 0.0, 10.0, KnobStyle::Small);
        }
        // Internal FX sends (y 383), then external FX sends (y 458), each with its two Post buttons.
        for (row, names) in [["Reverb", "Delay"], ["Fx1", "Fx2"]].iter().enumerate() {
            let cy = 383.0 + 75.0 * row as f32;
            b.knob(x0 + 54.0, cy, 20.0, &format!("{s}.{}", names[0]), 0.0, 10.0, KnobStyle::Small);
            b.knob(x0 + 105.0, cy, 20.0, &format!("{s}.{}", names[1]), 0.0, 10.0, KnobStyle::Small);
            b.toggle(x0 + 10.0, cy + 6.0, 22.0, 17.0, &format!("{s}.Post{}", names[0]), "Post", Tog::Post, CYAN);
            b.toggle(x0 + 127.0, cy + 6.0, 22.0, 17.0, &format!("{s}.Post{}", names[1]), "Post", Tog::Post, CYAN);
        }

        let fx = x0 + 75.0 + STRIP_FADER_DX[i];
        b.add(fx - 24.0, 496.0, 48.0, 250.0, &format!("{s}.Gain"), Kind::Fader { zero_y: 559.0, px_db: STRIP_PX_DB, r: 24.0, half: 10.0 });
        b.routing(x0 + 105.0, i);
        b.limit(x0 + 6.0, 497.0, 39.0, 249.0, &format!("{s}.Limit"), true);
    }

    // ---- Three virtual inputs (strips 5, 6, 7).
    for k in 0..3 {
        let strip = 5 + k;
        let s = format!("Strip[{strip}]");
        b.add(VIRT_FADER_X[k] - 24.0, 496.0, 48.0, 250.0, &format!("{s}.Gain"), Kind::Fader { zero_y: 559.0, px_db: STRIP_PX_DB, r: 24.0, half: 10.0 });
        b.routing(VIRT_BTN_X[k], strip);
        // The first virtual input shows these only in its second view; in the first one the application
        // list (apps.rs) takes their place, and main.rs hides them.
        let bx = VIRT_EQ_X[k];
        b.knob(bx, 152.0, 24.0, &format!("{s}.EQGain3"), -12.0, 12.0, KnobStyle::Eq(50.0, 0.0));
        b.knob(bx + 43.0, 194.0, 24.0, &format!("{s}.EQGain2"), -12.0, 12.0, KnobStyle::Eq(-51.0, 0.0));
        b.knob(bx, 236.0, 24.0, &format!("{s}.EQGain1"), -12.0, 12.0, KnobStyle::Eq(50.0, 0.0));
        let py = b.p.id(&format!("{s}.Pan_y"));
        b.add(bx - 28.0, 273.0, 75.0, 67.0, &format!("{s}.Pan_x"), Kind::Surround { py });
        b.limit([884.0, 994.0, 1104.0][k], 273.0, 17.0, 66.0, &format!("{s}.Limit"), false);
    }

    // ---- The insert buttons, at the original's own places. Only the first virtual input's is 3 px higher:
    // there it would touch the first icon of the application list.
    for (strip, x) in [6.0, 166.0, 326.0, 486.0, 646.0, 801.0, 915.0, 1029.0].iter().enumerate() {
        b.add(*x, if strip == 5 { 103.0 } else { 106.0 }, 18.0, 16.0, "", Kind::Insert { strip });
    }

    // ---- Top bar.
    b.toggle(1030.0, 13.0, 65.0, 22.0, "vban.Enable", "VBAN", Tog::Vban, CYAN);
    b.add(1100.0, 12.0, 26.0, 24.0, "", Kind::Win(WinBtn::Settings));
    for (bus, (x, y)) in [(1146.0, 6.0), (1179.0, 6.0), (1212.0, 6.0), (1179.0, 51.0), (1212.0, 51.0)].iter().enumerate() {
        b.add(*x, *y, 29.0, 35.0, "", Kind::DeviceOut { bus });
    }
    b.add(1462.0, 12.0, 83.0, 24.0, "", Kind::Win(WinBtn::Menu));
    b.add(1552.0, 13.0, 26.0, 23.0, "", Kind::Win(WinBtn::Help));
    b.add(1582.0, 13.0, 26.0, 23.0, "", Kind::Win(WinBtn::Minimize));
    b.add(1612.0, 13.0, 26.0, 23.0, "", Kind::Win(WinBtn::Close));

    // ---- Recorder.
    for (k, name) in BUS_NAMES.iter().enumerate() {
        let y = if k < 5 { 108.0 + 20.0 * k as f32 } else { 216.0 + 20.0 * (k - 5) as f32 };
        b.toggle(1404.0, y, 35.0, 18.0, &format!("Recorder.{name}"), name, Tog::Bus, GREEN);
    }
    b.add(1159.0, 253.0, 38.0, 28.0, "Recorder.rew", Kind::Action { icon: Icon::Rewind });
    b.add(1200.0, 253.0, 38.0, 28.0, "Recorder.ff", Kind::Action { icon: Icon::Forward });
    b.add(1241.0, 253.0, 46.0, 28.0, "Recorder.play", Kind::Action { icon: Icon::Play });
    b.add(1290.0, 253.0, 56.0, 28.0, "Recorder.stop", Kind::Action { icon: Icon::Stop });
    b.add(1349.0, 253.0, 38.0, 28.0, "Recorder.record", Kind::Action { icon: Icon::Record });

    // ---- Special FX.
    b.toggle(1461.0, 107.0, 85.0, 42.0, "Fx.Reverb.On", "Reverb", Tog::Box, GREEN);
    b.toggle(1551.0, 107.0, 85.0, 42.0, "Fx.Delay.On", "Delay", Tog::Box, GREEN);
    for bus in 0..8 {
        let x = 1468.0 + 23.0 * bus as f32;
        b.knob(x, 206.0, 10.0, &format!("Bus[{bus}].ReturnFx1"), 0.0, 10.0, KnobStyle::Tiny);
        b.knob(x, 247.0, 10.0, &format!("Bus[{bus}].ReturnFx2"), 0.0, 10.0, KnobStyle::Tiny);
    }

    // ---- Master section: eight buses.
    for bus in 0..8 {
        let c = BUS_X[bus];
        let s = format!("Bus[{bus}]");
        b.toggle(c - 20.0, 310.0, 41.0, 24.0, &format!("{s}.Sel"), "SEL", Tog::Pill, SAND);
        let mut ids = [0; MODE_COUNT];
        for (m, (name, _)) in MODES.iter().enumerate() {
            ids[m] = b.p.id(&format!("{s}.mode.{name}"));
        }
        b.add(c - 20.0, 342.0, 41.0, 36.0, "", Kind::Mode { ids });
        b.knob(c, 417.0, 20.0, &format!("{s}.ReturnReverb"), 0.0, 10.0, KnobStyle::Small);
        b.knob(c, 462.0, 20.0, &format!("{s}.ReturnDelay"), 0.0, 10.0, KnobStyle::Small);
        b.add(c - 20.0, 493.0, 41.0, 24.0, &format!("{s}.Mono"), Kind::Toggle { label: "mono", style: Tog::Pill, states: 3, color: CYAN });
        b.toggle(c - 20.0, 522.0, 41.0, 24.0, &format!("{s}.EQ.on"), "EQ", Tog::Pill, BLUE);
        b.toggle(c - 20.0, 551.0, 41.0, 24.0, &format!("{s}.Mute"), "Mute", Tog::Pill, RED);
        let fx = BUS_METER_X[bus] + 38.0;
        b.add(fx - 20.0, 582.0, 40.0, 165.0, &format!("{s}.Gain"), Kind::Fader { zero_y: 630.5, px_db: BUS_PX_DB, r: 20.0, half: 7.5 });
        b.limit(BUS_METER_X[bus], 606.0, 17.0, 141.0, &format!("{s}.Limit"), false);
    }

    b.out
}
