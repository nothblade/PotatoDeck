//! The cassette recorder at the top of the master side: the picture, the file label and the clock.
//! The transport buttons and the A1..B3 buttons beside it are ordinary widgets in `layout.rs`.
//!
//! What the Remote API gives: Recorder.play / .record / .pause / .stop can be read, and a file is loaded
//! with Recorder.load. It does not give the loaded file's name, the tape position or the recorder's
//! level, so the name shown is the one loaded from here and the clock is counted here while Voicemeeter
//! reports play or record.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;

use crate::draw::*;
use crate::menu;

const AUDIO_FILTER: &str = "Audio files (*.wav;*.mp3;*.aiff;*.aif;*.bwf;*.m4a;*.mp4;*.m4v;*.mov;*.avi;*.wma)\0*.wav;*.mp3;*.aiff;*.aif;*.bwf;*.m4a;*.mp4;*.m4v;*.mov;*.avi;*.wma\0All files (*.*)\0*.*\0";

// The cream label on the cassette: the place to click to choose a file.
const LABEL: (f32, f32, f32, f32) = (1167.0, 123.0, 213.0, 34.0);
// The whole shell of the cassette, and the strip of tape in it.
const SHELL: (f32, f32, f32, f32) = (1163.0, 119.0, 221.0, 120.0);
const TAPE: (f32, f32, f32, f32) = (1170.0, 189.0, 207.0, 16.0);

// The state box ("input"), and the level display with a little room around it.
const STATE: (f32, f32, f32, f32) = (1339.0, 163.0, 38.0, 24.0);
const LEVEL: (f32, f32, f32, f32) = (1168.0, 162.0, 43.0, 26.0);

fn inside(area: (f32, f32, f32, f32), x: f32, y: f32) -> bool {
    x >= area.0 && x < area.0 + area.2 && y >= area.1 && y < area.1 + area.3
}

#[derive(Default)]
pub struct Recorder {
    /// Full path of the file loaded from here; empty when none (or after an eject from here).
    pub file: String,
    /// Time counted before the current run, and when the current run began.
    counted: Duration,
    since: Option<Instant>,
    /// Voicemeeter reports a pause.
    paused: bool,
    /// The sample rate and the channels it records with (0: not known).
    pub rate: f32,
    pub channels: f32,
}

/// A colour made darker or lighter, in percent.
fn shade(c: u32, percent: u32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |out, shift| out | ((c >> shift & 255) * percent / 100).min(255) << shift)
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder::default()
    }

    /// True when (x, y) is on the cassette label.
    pub fn hit(x: f32, y: f32) -> bool {
        inside(LABEL, x, y)
    }

    /// True when (x, y) is anywhere on the cassette.
    pub fn shell(x: f32, y: f32) -> bool {
        inside(SHELL, x, y)
    }

    /// True when (x, y) is on the strip of tape: a click there sets the play position.
    pub fn tape(x: f32, y: f32) -> bool {
        inside(TAPE, x, y)
    }

    /// The state box or the level display at (x, y): its name, its area and its colour in the settings window.
    pub fn part(x: f32, y: f32) -> Option<(&'static str, (f32, f32, f32, f32), usize)> {
        if inside(STATE, x, y) {
            let edge = !inside((STATE.0 + 2.0, STATE.1 + 2.0, STATE.2 - 4.0, STATE.3 - 4.0), x, y);
            return Some(("Input display", STATE, if edge { 154 } else if y >= 177.0 { 155 } else { 153 }));
        }
        inside(LEVEL, x, y).then(|| ("Cassette level", LEVEL, if x < 1189.0 { 160 } else if x < 1206.0 { 161 } else { 162 }))
    }

    /// Where colour `n` of the settings window (153 to 163) is on the deck.
    pub fn place(n: usize) -> (f32, f32, f32, f32) {
        if n < 160 { STATE } else { LEVEL }
    }

    /// The folder the file dialog starts in: that of the file loaded last.
    pub fn dir(&self) -> String {
        std::path::Path::new(&self.file).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The label was clicked: the file dialog. Runs its own message loop, so it is called while nothing
    /// of the window state is borrowed; the caller then loads the file (Recorder.load) and calls `loaded`.
    pub unsafe fn pick(hwnd: HWND, dir: &str) -> Option<String> {
        menu::file_dialog(hwnd, "Select Audio file for Playback", AUDIO_FILTER, dir, None)
    }

    /// Voicemeeter accepted `path` for its recorder.
    pub fn loaded(&mut self, path: String) {
        self.file = path;
        self.counted = Duration::ZERO;
        self.since = None;
    }

    /// The cassette was ejected (Command.Eject).
    pub fn eject(&mut self) {
        *self = Recorder { rate: self.rate, channels: self.channels, ..Recorder::default() };
    }

    /// Call on every tick with what Voicemeeter reports.
    pub fn tick(&mut self, playing: bool, recording: bool, paused: bool) {
        self.paused = paused;
        let running = (playing || recording) && !paused;
        match (running, self.since) {
            (true, None) => self.since = Some(Instant::now()),
            (false, Some(start)) => {
                self.counted += start.elapsed();
                self.since = None;
            }
            _ => {}
        }
        if !playing && !recording {
            self.counted = Duration::ZERO;
        }
    }

    fn seconds(&self) -> f32 {
        (self.counted + self.since.map_or(Duration::ZERO, |s| s.elapsed())).as_secs_f32()
    }

    /// The reels, which `draw` leaves out: they turn while the tape runs, and so are drawn on every frame.
    pub fn draw_reels(&self, g: &Gfx) {
        let turn = if self.since.is_some() { self.seconds() * 2.5 } else { 0.0 };
        let wheels = g.knob_look().tape[5];
        for cx in [1226.5, 1319.5] {
            let cy = 175.0;
            g.in_own(wheels, 0xCAE0F6, |c| g.circ(cx, cy, 10.5, c, 1.0));
            g.circ(cx, cy, 6.9, 0x24272A, 1.0);
            for k in 0..6 {
                let a = turn + k as f32 * std::f32::consts::PI / 3.0;
                g.circ(cx + a.cos() * 7.2, cy + a.sin() * 7.2, 1.6, 0x24272A, 1.0);
            }
            g.circ(cx, cy, 2.4, 0x6A7580, 1.0);
            g.circ(cx, cy, 1.2, 0x33383D, 1.0);
        }
    }

    /// `housing`: paint the grey-blue housing around the bay (left out over a background picture).
    /// `edge`: the user's colour for the shell's outline over a picture, or None to leave it out.
    pub fn draw(&self, g: &Gfx, playing: bool, recording: bool, housing: bool, edge: Option<u32>) {
        let [label, writing, body, lower, strip, _] = g.knob_look().tape;
        let [input, input_edge, input_marks, state_back, rec, play, pause, blue, green, red, level_back] = g.knob_look().tape_state;
        // Housing, the black bay and the cassette shell.
        if housing {
            g.rr(1145.0, 100.0, 306.0, 181.0, 16.0, 0x212E36, 1.0);
            g.rr(1156.0, 111.0, 236.0, 170.0, 5.0, 0x000000, 1.0);
            g.in_own(body, 0x57616C, |c| g.rr(1163.0, 119.0, 221.0, 120.0, 4.0, c, 1.0));
        } else {
            // A body in the user's colour is there over a picture, too.
            if let Some(c) = body {
                g.own(|| g.rr(1163.0, 119.0, 221.0, 120.0, 4.0, c, 1.0));
            }
            // Over a picture only the outline of the shell is left.
            if let Some(c) = edge {
                g.rr_o(1163.0, 119.0, 221.0, 120.0, 4.0, 1.0, c, 1.0);
            }
        }

        // Label.
        g.in_own(label, 0xDCDCC8, |c| g.rr(LABEL.0, LABEL.1, LABEL.2, LABEL.3, 4.0, c, 1.0));
        let line = |text: &str, y: f32, usual: u32| g.in_own(writing, usual, |c| g.text(text, 1171.0, y, 206.0, 14.0, 11.0, 0, c, LEFT));
        if self.file.is_empty() {
            line("Click to Select Audio file for Playback", 125.0, 0x111111);
            line("Or click on Record Button below", 140.0, 0x6A6A62);
        } else {
            let path = std::path::Path::new(&self.file);
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let folder = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            line(&name, 125.0, 0x111111);
            line(&folder, 140.0, 0x6A6A62);
        }

        // The darker window across the middle of the shell.
        if housing || body.is_some() {
            g.in_own(body.map(|c| shade(c, 72)), 0x3F464E, |c| g.fill(1168.0, 161.0, 211.0, 1.0, c, 1.0));
            g.in_own(body.map(|c| shade(c, 78)), 0x454A52, |c| g.fill(1168.0, 162.0, 211.0, 73.0, c, 1.0));
        }

        // Level grid: 13 columns by 8 rows of 2x2 cells. The recorder's level is not in the API, so no cell is lit.
        g.in_own(level_back, if housing { 0x4A525B } else { 0x101010 }, |c| g.fill(1169.0, 162.0, 40.0, 26.0, c, 1.0));
        for col in 0..13 {
            let (own, usual) = match col {
                0..=5 => (blue, 0x002733),
                6..=11 => (green, 0x003200),
                _ => (red, 0x2E0000),
            };
            g.in_own(own, usual, |c| {
                for row in 0..8 {
                    g.fill(1171.0 + 3.0 * col as f32, 164.0 + 3.0 * row as f32, 2.0, 2.0, c, 1.0);
                }
            });
        }

        // Clock.
        g.in_own(strip.map(|c| shade(c, 80)), 0x2F3237, |c| g.fill(1244.0, 164.0, 59.0, 22.0, c, 1.0));
        g.in_own(strip, 0x373433, |c| g.fill(1246.0, 166.0, 55.0, 18.0, c, 1.0));
        let s = self.seconds() as u32;
        let clock = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) };
        g.text(&clock, 1244.0, 164.0, 59.0, 22.0, 11.0, 0, 0xC8C8C8, CENTER);

        // State box. "input" (red) is what the original shows while no file plays.
        let (word, color, [letters, outline, marks]) = if self.paused && (recording || playing) {
            ("pause", 0xEFC24A, [pause; 3])
        } else if recording {
            ("REC", 0xF8634D, [rec; 3])
        } else if playing {
            ("play", 0x70C399, [play; 3])
        } else {
            ("input", 0xF8634D, [input, input_edge, input_marks])
        };
        if g.knob_look().state_back {
            g.in_own(state_back, 0x404147, |c| g.rr(STATE.0, STATE.1, STATE.2, STATE.3, 4.0, c, 1.0));
        }
        g.in_own(outline, color, |c| g.rr_o(STATE.0, STATE.1, STATE.2, STATE.3, 4.0, 1.0, c, 1.0));
        g.in_own(letters, color, |c| g.text(word, STATE.0, STATE.1, STATE.2, 14.0, 11.0, 0, c, CENTER));
        g.in_own(marks, color, |c| {
            for k in 0..8 {
                g.rr(1343.0 + 3.9 * k as f32, 178.0, 2.6, 5.0, 1.2, c, 1.0);
            }
        });

        // The strip of tape.
        g.in_own(strip.map(|c| shade(c, 130)), 0x6E6E6E, |c| g.fill(1170.0, 189.0, 207.0, 16.0, c, 1.0));
        g.in_own(strip, 0x545454, |c| g.fill(1171.0, 190.0, 205.0, 14.0, c, 1.0));

        // The trapezoid at the bottom: one pixel row at a time, with its light left and top edge and dark right edge.
        for row in 0..30 {
            let y = 209.0 + row as f32;
            let left = 1208.5 - row as f32 * 0.27;
            let right = 1339.0 + row as f32 * 0.23;
            let part = |usual: u32, percent: u32, x: f32, w: f32| g.in_own(lower.map(|c| shade(c, percent)), usual, |c| g.fill(x, y, w, 1.0, c, 1.0));
            if row == 0 {
                part(0x7D8C9C, 140, left, right - left);
            } else {
                part(0x57616C, 100, left, right - left);
            }
            part(0x7D8C9C, 140, left, 1.0);
            part(0x343135, 55, right, 1.0);
        }
        let (rate, channels) = (if self.rate > 0.0 { self.rate } else { 48000.0 }, if self.channels > 0.0 { self.channels } else { 2.0 });
        g.text(&format!("{rate:.0} Hz"), 1212.0, 211.0, 70.0, 16.0, 11.0, 0, 0xD8D8D8, LEFT);
        g.text(&format!("{channels:.0} Ch"), 1288.0, 211.0, 46.0, 16.0, 11.0, 0, 0xD8D8D8, RIGHT);
        for (hx, hy) in [(1274.0, 222.0), (1218.0, 233.5), (1235.0, 231.0), (1311.5, 231.5), (1328.5, 233.5)] {
            g.circ(hx, hy, 2.4, 0x1D1C1E, 1.0);
        }
    }
}
