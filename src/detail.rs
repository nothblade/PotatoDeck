//! The detailed parameters of a hardware input's Compressor, Gate and Denoiser / Pitch: what a right
//! click on their knobs opens. The panel lies over the knobs of its strip; a right click on it that is
//! not on a value, or a click on its cross, closes it again.
//!
//! Drag a line sideways to change its value (with Shift: ten times finer), double click for the value it
//! had when the panel was opened (0 for the gains and the pitch), wheel for small steps, right click to
//! type a number.

use std::ffi::CString;
use std::time::{Duration, Instant};

use crate::draw::*;
use crate::layout::STRIP_X;
use crate::pace::Outbox;
use crate::theme::{Theme, POPUPS};
use crate::vm::Vm;

#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    Comp,
    Gate,
    Denoiser,
}

#[derive(Clone, Copy, PartialEq)]
enum Scale {
    Even,
    /// Finer at the low end: times in milliseconds.
    Time,
    /// By octaves: frequencies.
    Hertz,
    /// On / off.
    Switch,
    /// Eight buttons that each recall a stored pitch preset (write only).
    Presets,
}

/// (caption, parameter, lowest, highest, decimals, unit, scale)
type Line = (&'static str, &'static str, f32, f32, usize, &'static str, Scale);

const COMP: &[Line] = &[
    ("Input gain", "Comp.GainIn", -24.0, 24.0, 1, "dB", Scale::Even),
    ("Ratio", "Comp.Ratio", 1.0, 8.0, 1, ": 1", Scale::Even),
    ("Threshold", "Comp.Threshold", -40.0, -3.0, 1, "dB", Scale::Even),
    ("Attack", "Comp.Attack", 0.0, 200.0, 1, "ms", Scale::Time),
    ("Release", "Comp.Release", 0.0, 5000.0, 0, "ms", Scale::Time),
    ("Knee", "Comp.Knee", 0.0, 1.0, 2, "", Scale::Even),
    ("Output gain", "Comp.GainOut", -24.0, 24.0, 1, "dB", Scale::Even),
    ("Auto make up", "Comp.MakeUp", 0.0, 1.0, 0, "", Scale::Switch),
];
const GATE: &[Line] = &[
    ("Threshold", "Gate.Threshold", -60.0, -10.0, 1, "dB", Scale::Even),
    ("Damping max", "Gate.Damping", -60.0, -10.0, 1, "dB", Scale::Even),
    ("BP sidechain", "Gate.BPSidechain", 100.0, 4000.0, 0, "Hz", Scale::Hertz),
    ("Attack", "Gate.Attack", 0.0, 1000.0, 1, "ms", Scale::Time),
    ("Hold", "Gate.Hold", 0.0, 5000.0, 0, "ms", Scale::Time),
    ("Release", "Gate.Release", 0.0, 5000.0, 0, "ms", Scale::Time),
];
const DENOISER: &[Line] = &[
    ("Denoiser", "Denoiser.Threshold", 0.0, 10.0, 1, "", Scale::Even),
    ("Bypass", "Denoiser.Bypass", 0.0, 1.0, 0, "", Scale::Switch),
    ("Learn", "Denoiser.Learn", 0.0, 1.0, 0, "", Scale::Switch),
    ("Pitch on", "Pitch.On", 0.0, 1.0, 0, "", Scale::Switch),
    ("Dry / wet", "Pitch.DryWet", -100.0, 100.0, 0, "%", Scale::Even),
    ("Pitch", "Pitch.PitchValue", -12.0, 12.0, 1, "", Scale::Even),
    ("Low formant", "Pitch.LoFormant", -12.0, 12.0, 1, "", Scale::Even),
    ("Mid formant", "Pitch.MedFormant", -12.0, 12.0, 1, "", Scale::Even),
    ("High formant", "Pitch.HiFormant", -12.0, 12.0, 1, "", Scale::Even),
    ("Preset", "Pitch.RecallPreset", 0.0, 7.0, 0, "", Scale::Presets),
];

impl Part {
    fn lines(self) -> &'static [Line] {
        match self {
            Part::Comp => COMP,
            Part::Gate => GATE,
            Part::Denoiser => DENOISER,
        }
    }

    /// How far apart its lines are.
    fn pitch(self) -> f32 {
        ((BOTTOM - FIRST - 1.0) / self.lines().len() as f32).min(25.0)
    }

    fn title(self) -> &'static str {
        match self {
            Part::Comp => "Compressor",
            Part::Gate => "Gate",
            Part::Denoiser => "Denoiser / Pitch",
        }
    }
}

// The panel, from the left edge of its strip, and its lines.
const X: f32 = 5.0;
const W: f32 = 148.0;
const TOP: f32 = 261.0;
const BOTTOM: f32 = 489.0;
const FIRST: f32 = 284.0;
const TRACK_X: f32 = 13.0;
const TRACK_W: f32 = 132.0;
/// The eight preset buttons, beside their caption.
const PRESET_X: f32 = TRACK_X + 42.0;
const PRESET_W: f32 = 90.0 / 8.0;
/// How long a value written here wins over what Voicemeeter reports back.
const HOLD: Duration = Duration::from_millis(350);

struct Value {
    name: CString,
    now: f32,
    /// What it was when the panel was opened.
    found: Option<f32>,
    touched: Option<Instant>,
}

struct Panel {
    part: Part,
    values: Vec<Value>,
}

struct Drag {
    strip: usize,
    line: usize,
    x: f32,
    /// Place on the track (0..1).
    at: f32,
}

#[derive(Default)]
pub struct Details {
    open: [Option<Panel>; 5],
    drag: Option<Drag>,
    /// Values that follow the mouse or the wheel, on their way to Voicemeeter (number as in `typed`).
    outbox: Outbox,
}

fn place(line: &Line, v: f32) -> f32 {
    let (low, high) = (line.2, line.3);
    let v = v.clamp(low, high);
    match line.6 {
        Scale::Time => ((v - low) / (high - low)).cbrt(),
        Scale::Hertz => (v / low).ln() / (high / low).ln(),
        _ => (v - low) / (high - low),
    }
}

fn value(line: &Line, at: f32) -> f32 {
    let (low, high) = (line.2, line.3);
    let at = at.clamp(0.0, 1.0);
    let v = match line.6 {
        Scale::Time => low + (high - low) * at.powi(3),
        Scale::Hertz => low * (high / low).powf(at),
        _ => low + (high - low) * at,
    };
    let step = 10f32.powi(line.4 as i32);
    ((v * step).round() / step).clamp(low, high)
}

impl Details {
    /// Opens a part's panel on a strip, or closes it when it is the one shown.
    pub fn toggle(&mut self, strip: usize, part: Part, vm: Option<&Vm>) {
        self.drag = None;
        if self.open[strip].as_ref().is_some_and(|p| p.part == part) {
            self.open[strip] = None;
            return;
        }
        let values = part.lines().iter().map(|line| Value { name: CString::new(format!("Strip[{strip}].{}", line.1)).unwrap_or_default(), now: line.2, found: None, touched: None }).collect();
        self.open[strip] = Some(Panel { part, values });
        self.read(vm);
    }

    /// Reads the values of the open panels.
    pub fn read(&mut self, vm: Option<&Vm>) {
        let Some(vm) = vm else { return };
        // The value being dragged is the user's until the button is up.
        let held = self.drag.as_ref().map(|d| (d.strip, d.line));
        for (strip, panel) in self.open.iter_mut().enumerate() {
            let Some(panel) = panel else { continue };
            for (k, (value, line)) in panel.values.iter_mut().zip(panel.part.lines()).enumerate() {
                if held == Some((strip, k)) || line.6 == Scale::Presets || value.touched.is_some_and(|t| t.elapsed() < HOLD) {
                    continue;
                }
                if let Some(v) = vm.get(&value.name) {
                    value.now = v;
                    value.found.get_or_insert(v);
                }
            }
        }
    }

    /// The strip whose open panel covers the point.
    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        (0..5).find(|&i| self.open[i].is_some() && x >= STRIP_X[i] + X && x < STRIP_X[i] + X + W && (TOP..BOTTOM).contains(&y))
    }

    /// Where the panel of a strip is.
    pub fn area(strip: usize) -> (f32, f32, f32, f32) {
        (STRIP_X[strip] + X, TOP, W, BOTTOM - TOP)
    }

    fn line_at(&self, strip: usize, y: f32) -> Option<usize> {
        let panel = self.open[strip].as_ref()?;
        let k = ((y - FIRST) / panel.part.pitch()).floor();
        (k >= 0.0 && (k as usize) < panel.values.len()).then_some(k as usize)
    }

    fn set(&mut self, strip: usize, line: usize, v: f32, vm: Option<&Vm>) {
        self.follow(strip, line, v);
        self.send(true, vm);
    }

    /// Like `set`, for a value that follows the mouse or the wheel: shown at once, written by `send`.
    fn follow(&mut self, strip: usize, line: usize, v: f32) {
        let Some(value) = self.open[strip].as_mut().and_then(|p| p.values.get_mut(line)) else { return };
        if value.now == v {
            return;
        }
        value.now = v;
        value.touched = Some(Instant::now());
        self.outbox.put(strip * 16 + line, v);
    }

    /// Writes what `follow` left to write, at the pace of the deck's other values. `last`: all of it now.
    /// To be called before a panel is opened or closed.
    pub fn send(&mut self, last: bool, vm: Option<&Vm>) {
        let now = Instant::now();
        for (which, v) in self.outbox.take(now, last) {
            let Some(value) = self.open[which / 16].as_mut().and_then(|p| p.values.get_mut(which % 16)) else { continue };
            value.touched = Some(now);
            if let Some(vm) = vm {
                vm.set(&value.name, v);
            }
        }
    }

    pub fn unsent(&self) -> bool {
        !self.outbox.is_empty()
    }

    /// A value follows the mouse.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Left button on an open panel (see `at`). True: a drag began.
    pub fn down(&mut self, x: f32, y: f32, double: bool, vm: Option<&Vm>) -> bool {
        let Some(strip) = self.at(x, y) else { return false };
        let lx = x - STRIP_X[strip];
        let Some(line) = self.line_at(strip, y) else {
            // The cross in the title.
            if lx >= X + W - 20.0 && y < TOP + 20.0 {
                self.open[strip] = None;
            }
            return false;
        };
        let Some(panel) = &self.open[strip] else { return false };
        let what = &panel.part.lines()[line];
        let (now, found) = (panel.values[line].now, panel.values[line].found);
        match what.6 {
            Scale::Switch => {
                self.set(strip, line, if now > 0.5 { 0.0 } else { 1.0 }, vm);
                false
            }
            Scale::Presets => {
                let k = ((lx - PRESET_X) / PRESET_W).floor();
                if (0.0..8.0).contains(&k) {
                    if let Some(vm) = vm {
                        vm.set_named(&format!("Strip[{strip}].{}", what.1), k);
                    }
                }
                false
            }
            _ if double => {
                let back = if what.2 == -what.3 { Some(0.0) } else { found };
                if let Some(v) = back {
                    self.set(strip, line, v, vm);
                }
                false
            }
            _ => {
                self.drag = Some(Drag { strip, line, x, at: place(what, now) });
                true
            }
        }
    }

    pub fn moved(&mut self, x: f32, fine: bool) {
        let Some(drag) = &mut self.drag else { return };
        // Step by step, so that Shift can be pressed and let go on the way.
        drag.at = (drag.at + (x - drag.x) / TRACK_W * if fine { 0.1 } else { 1.0 }).clamp(0.0, 1.0);
        drag.x = x;
        let (strip, line, at) = (drag.strip, drag.line, drag.at);
        let Some(part) = self.open[strip].as_ref().map(|p| p.part) else { return };
        self.follow(strip, line, value(&part.lines()[line], at));
    }

    pub fn up(&mut self) {
        self.drag = None;
    }

    pub fn wheel(&mut self, x: f32, y: f32, notches: f32) {
        let Some((strip, line)) = self.at(x, y).and_then(|strip| Some((strip, self.line_at(strip, y)?))) else { return };
        let Some(panel) = &self.open[strip] else { return };
        let (what, now) = (&panel.part.lines()[line], panel.values[line].now);
        if matches!(what.6, Scale::Switch | Scale::Presets) {
            return;
        }
        // One notch is a fiftieth of the track, and at least the smallest step.
        let mut v = value(what, place(what, now) + notches * 0.02);
        if v == now && notches.abs() >= 1.0 {
            v = (now + notches.signum() * 10f32.powi(-(what.4 as i32))).clamp(what.2, what.3);
        }
        self.follow(strip, line, v);
    }

    /// Right button on an open panel. A value: (line, its text, where its box goes) to type a number.
    /// Anywhere else: the panel closes.
    pub fn right(&mut self, x: f32, y: f32) -> Option<(usize, String, (f32, f32))> {
        let strip = self.at(x, y)?;
        let line = self.line_at(strip, y);
        let panel = self.open[strip].as_ref()?;
        match line.map(|k| (k, &panel.part.lines()[k])) {
            Some((k, what)) if !matches!(what.6, Scale::Switch | Scale::Presets) => {
                let text = format!("{:.*}", what.4, panel.values[k].now);
                Some((strip * 16 + k, text, (STRIP_X[strip] + X + 84.0, FIRST + panel.part.pitch() * k as f32 - 6.0)))
            }
            _ => {
                self.open[strip] = None;
                None
            }
        }
    }

    /// A number typed for the value `right` named.
    pub fn typed(&mut self, which: usize, v: f32, vm: Option<&Vm>) {
        let (strip, line) = (which / 16, which % 16);
        let Some(what) = self.open.get(strip).and_then(|p| p.as_ref()).and_then(|p| p.part.lines().get(line)) else { return };
        self.set(strip, line, v.clamp(what.2, what.3), vm);
    }

    /// `ground`: draws what lies under the deck's controls, for a panel whose background is not solid. The
    /// controls it covers never show through.
    pub fn draw(&self, g: &Gfx, theme: &Theme, ground: impl Fn()) {
        if self.open.iter().all(|p| p.is_none()) {
            return;
        }
        // Its own ground also over a background picture: it covers other controls.
        let was = g.see_through(false);
        let [back, text, outline, line, line_lit, mark, on_colour] = theme.knob.detail;
        let solid = theme.knob.detail_back as f32 / 100.0;
        let mut lit = theme.lit;
        lit[0] = on_colour.or(lit[0]);
        for (strip, panel) in self.open.iter().enumerate() {
            let Some(panel) = panel else { continue };
            let x0 = STRIP_X[strip];
            let (px, py, pw, ph) = Details::area(strip);
            if solid < 1.0 {
                g.texts();
                let round = g.clip_round(px, py, pw, ph, 6.0);
                if !round {
                    g.clip(px, py, pw, ph);
                }
                ground();
                if round {
                    g.unclip_round();
                } else {
                    g.unclip();
                }
                g.see_through(false);
            }
            if solid > 0.0 {
                g.own(|| g.rr(px, py, pw, ph, 6.0, back.unwrap_or(0x22303D), solid));
            }
            let pictured = theme.draw_panel(g, POPUPS, px, py, pw, ph, 6.0);
            // Without a colour of its own the text can be read on any background: as the deck's text where the
            // deck shows, else light, or dark on a light colour.
            let ink = text.or_else(|| match back {
                _ if pictured => None,
                _ if solid < 0.5 => theme.text,
                Some(c) if (c >> 16 & 0xFF) * 3 + (c >> 8 & 0xFF) * 6 + (c & 0xFF) > 1400 => Some(0x10181F),
                _ => None,
            });
            g.tints(outline.or(theme.outlines), ink);
            g.lit(lit);
            g.rr_o(x0 + X, TOP, W, BOTTOM - TOP, 6.0, 1.0, DIM, 1.0);
            g.text(panel.part.title(), x0 + TRACK_X, TOP + 4.0, 110.0, 15.0, 12.0, BOLD | CT, TITLE, LEFT);
            let (cx, cy) = (x0 + X + W - 11.0, TOP + 11.0);
            g.own(|| {
                let c = ink.unwrap_or(0xC8D2DA);
                g.line(cx - 3.5, cy - 3.5, cx + 3.5, cy + 3.5, 1.3, c, 1.0);
                g.line(cx - 3.5, cy + 3.5, cx + 3.5, cy - 3.5, 1.3, c, 1.0);
            });
            for (k, (value, what)) in panel.values.iter().zip(panel.part.lines()).enumerate() {
                let (x, y) = (x0 + TRACK_X, FIRST + panel.part.pitch() * k as f32);
                // The line under the text.
                let ly = y + panel.part.pitch() - 8.0;
                g.text(what.0, x, y, 80.0, 14.0, 11.0, CT, 0x8FA3B5, LEFT);
                match what.6 {
                    Scale::Switch => {
                        let on = value.now > 0.5;
                        g.rr_o(x + TRACK_W - 34.0, y, 34.0, 17.0, 6.0, 1.0, if on { crate::layout::GREEN } else { DIM }, 1.0);
                        g.text(if on { "ON" } else { "OFF" }, x + TRACK_W - 34.0, y, 34.0, 17.0, 11.0, BOLD | CT, if on { crate::layout::GREEN } else { 0x8FA3B5 }, CENTER);
                    }
                    Scale::Presets => {
                        for n in 0..8 {
                            let cx = x0 + PRESET_X + PRESET_W * n as f32;
                            g.rr_o(cx, y + 1.0, PRESET_W - 1.5, 14.0, 2.5, 1.0, DIM, 1.0);
                            g.text(&(n + 1).to_string(), cx, y + 1.0, PRESET_W - 1.5, 14.0, 10.0, CT, 0xC8D2DA, CENTER);
                        }
                    }
                    _ => {
                        let text = format!("{:.*} {}", what.4, value.now, what.5);
                        g.text(text.trim_end(), x + 60.0, y, TRACK_W - 60.0, 14.0, 11.0, CT, 0xE6ECF0, RIGHT);
                        // The line, lit from its start (from the middle for a value around zero), and its mark.
                        let (from, at) = (if what.2 == -what.3 { 0.5 } else { 0.0 }, place(what, value.now));
                        g.in_own(line, 0x0E161D, |c| g.fill(x, ly, TRACK_W, 2.0, c, 1.0));
                        g.in_own(line_lit.or(theme.lit[0]), crate::layout::GREEN, |c| g.fill(x + TRACK_W * at.min(from), ly, TRACK_W * (at - from).abs(), 2.0, c, 1.0));
                        g.own(|| g.rr(x + TRACK_W * at - 2.0, ly - 3.0, 4.0, 8.0, 1.5, mark.unwrap_or(0xC8D2DA), 1.0));
                    }
                }
            }
        }
        g.tints(theme.outlines, theme.text);
        g.lit(theme.lit);
        g.see_through(was);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_go_both_ways() {
        for line in COMP.iter().chain(GATE).chain(DENOISER) {
            for v in [line.2, line.3, (line.2 + line.3) / 2.0] {
                let back = value(line, place(line, v));
                assert!((back - v).abs() <= 0.51 * 10f32.powi(-(line.4 as i32)) + 0.001 * v.abs(), "{} {v} {back}", line.1);
            }
        }
    }
}
