//! The part of a picture's page below its buttons: a row of tabs, and for each what it holds. "Place and
//! look" are the sliders of panelwin.rs, and here its buttons to turn and flip; here are also "Remove background" and "Filters", which are the same for
//! every picture, wherever it is (see treat.rs).

use super::*;
use crate::theme::treat_of;
use crate::treat::{self, Treat};
use crate::turn::quarter;

/// The tabs, from left to right (`State::pane`).
pub(super) const PANES: [&str; 3] = ["Place and look", "Remove background", "Filters"];
pub(super) const PLACE: usize = 0;
pub(super) const REMOVE: usize = 1;
pub(super) const FILTERS: usize = 2;

pub(super) const REMOVE_SLIDES: [Slide; 2] = [
    Slide { name: "Colour 1: strength", action: TREAT + treat::CUT1, low: 0, high: 100, default: 0, wheel: 2, style: 2 },
    Slide { name: "Colour 2: strength", action: TREAT + treat::CUT2, low: 0, high: 100, default: 0, wheel: 2, style: 2 },
];
pub(super) const FILTER_SLIDES: [Slide; 4] = [
    Slide { name: "Filter strength", action: TREAT + treat::STRENGTH, low: 0, high: 100, default: 100, wheel: 5, style: 0 },
    Slide { name: "Contrast", action: TREAT + treat::CONTRAST, low: -100, high: 100, default: 0, wheel: 5, style: 1 },
    Slide { name: "Saturation", action: TREAT + treat::SATURATION, low: -100, high: 100, default: 0, wheel: 5, style: 1 },
    Slide { name: "Blur", action: TREAT + treat::BLUR, low: 0, high: 100, default: 0, wheel: 2, style: 2 },
];

/// A button of these tabs. The numbers: tab; 0 = from the edges, 1 = everywhere; colour 0 or 1; filter.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pick {
    Pane(usize),
    Where(usize),
    Colour(usize),
    Dropper(usize),
    Auto(usize),
    Off(usize),
    Filter(usize),
    Tint,
    TintDropper,
    Plain,
    /// A quarter further.
    Quarter,
    /// Flipped or not: number `MIRROR` or `UPEND`.
    Flip(usize),
}

/// The numbers of colour `n` (0 or 1): how much of it goes, and the colour.
fn cut_of(n: usize) -> usize {
    treat::CUT1 + 2 * n
}

fn key_of(n: usize) -> usize {
    treat::KEY1 + 2 * n
}

/// The height of the tabs with the gap below, of the row of choices under them, and of a colour's row.
const HEAD: f32 = 34.0;
const CHOICE: f32 = 32.0;
const COLOUR: f32 = 28.0;

impl State {
    /// The top of the tabs on the page shown.
    fn panes_top(&self) -> f32 {
        if self.on_layers() {
            layerpage::PANES_Y
        } else if self.selected == BACKGROUND {
            228.0
        } else {
            326.0
        }
    }

    /// The top of what a tab holds.
    pub(super) fn pane_top(&self) -> f32 {
        self.panes_top() + HEAD
    }

    /// The top of slider `k` of the tab shown.
    pub(super) fn pane_slider(&self, k: usize) -> f32 {
        let (top, step, k) = (self.pane_top(), self.step(), k as f32);
        match self.pane {
            REMOVE => top + CHOICE + COLOUR + (COLOUR + step) * k,
            FILTERS => top + CHOICE + step * k,
            _ => top + step * k,
        }
    }

    /// What was done to the picture shown.
    pub(super) fn treat(&self) -> Treat {
        if self.on_layers() { self.layer_treat() } else { treat_of(&self.row().fit) }
    }

    /// The top of colour `n`'s row, and of the tint's.
    fn colour_top(&self, n: usize) -> f32 {
        self.pane_slider(n) - COLOUR
    }

    fn tint_top(&self) -> f32 {
        self.pane_slider(FILTER_SLIDES.len()) + 2.0
    }

    /// The buttons of the tab shown, with the tabs themselves.
    fn picks(&self) -> Vec<(Rc, Pick, &'static str)> {
        let y = self.panes_top();
        let mut out = Vec::new();
        // Buttons side by side over the whole width.
        let mut spread = |y: f32, h: f32, wide: &[f32], of: fn(usize) -> Pick, names: &[&'static str]| {
            let gap = 6.0;
            let all = (RW - gap * (wide.len() - 1) as f32) / wide.iter().sum::<f32>();
            let mut x = RX;
            for (n, (w, name)) in wide.iter().zip(names).enumerate() {
                out.push(((x, y, w * all, h), of(n), *name));
                x += w * all + gap;
            }
        };
        spread(y, 26.0, &[1.0; PANES.len()], Pick::Pane, &PANES);
        let y = self.pane_top();
        match self.pane {
            REMOVE => {
                spread(y, 26.0, &[1.0; 2], Pick::Where, &["From the edges (keeps the subject)", "Everywhere in the picture"]);
                for n in 0..2 {
                    let y = self.colour_top(n);
                    out.push(((RX + 118.0, y, 118.0, 26.0), Pick::Colour(n), "Choose colour..."));
                    out.push(((RX + 242.0, y, 30.0, 26.0), Pick::Dropper(n), ""));
                    out.push(((RX + 278.0, y, 118.0, 26.0), Pick::Auto(n), "Automatic"));
                    out.push(((RX + 402.0, y, 124.0, 26.0), Pick::Off(n), "Off"));
                }
            }
            FILTERS => {
                spread(y, 26.0, &[0.8, 1.55, 0.9, 0.9, 0.9, 0.9, 0.9], Pick::Filter, &treat::FILTERS);
                let y = self.tint_top();
                out.push(((RX + 118.0, y, 118.0, 26.0), Pick::Tint, "Choose colour..."));
                out.push(((RX + 242.0, y, 30.0, 26.0), Pick::TintDropper, ""));
                out.push(((RX + 402.0, y, 124.0, 26.0), Pick::Plain, "Reset all of these"));
            }
            _ => {
                // Beside "Reset position and size".
                let (_, y, _, h) = if self.on_layers() { layerpage::RESET } else { self.spot(RESET_BTN) };
                out.push(((RX + 170.0, y, 92.0, h), Pick::Quarter, "Turn 90°"));
                out.push(((RX + 268.0, y, 126.0, h), Pick::Flip(treat::MIRROR), "Flip horizontal"));
                out.push(((RX + 400.0, y, 126.0, h), Pick::Flip(treat::UPEND), "Flip vertical"));
            }
        }
        out
    }

    fn pick_usable(&self, pick: Pick) -> bool {
        match pick {
            Pick::Pane(_) => true,
            Pick::Off(n) if self.on_layers() => self.treat().get(cut_of(n)) > 0,
            // With "All" chosen: one of them has it removed.
            Pick::Off(n) => self.reached().any(|row| row.count > 0 && treat_of(&row.fit).get(cut_of(n)) > 0),
            _ => self.pictured(),
        }
    }

    pub(super) fn pick_hit(&self, x: f32, y: f32) -> Option<Hit> {
        // The crop frame has the page for itself.
        if self.on_layers() && self.crop.is_some() {
            return None;
        }
        self.picks().into_iter().find(|(rect, pick, _)| inside(*rect, x, y) && self.pick_usable(*pick)).map(|(_, pick, _)| Hit::Pick(pick))
    }

    /// The place and the action of number `k` of what is done to the picture shown.
    pub(super) fn treat_action(&self, k: usize) -> (usize, usize) {
        (self.selected, k + if self.on_layers() { LAYER_TREAT } else { TREAT })
    }

    /// A button was pressed.
    pub(super) fn pick_up(&mut self, pick: Pick) -> Act {
        let now = self.treat();
        let send = |k: usize, value: i32| {
            let (place, action) = self.treat_action(k);
            Act::Send(place, action, value as isize)
        };
        let dialog = |k: usize| {
            let ((place, action), colour) = (self.treat_action(k), now.get(k));
            Act::ColourDialog(place, action, if colour >= 0 { colour as u32 } else { 0xFFFFFF })
        };
        let dropper = |k: usize| {
            let (place, action) = self.treat_action(k);
            Act::Pick(place, action)
        };
        match pick {
            Pick::Pane(n) => {
                self.pane = n;
                Act::Nothing
            }
            Pick::Where(n) => send(treat::EVERYWHERE, n as i32),
            Pick::Colour(n) => dialog(key_of(n)),
            Pick::Dropper(n) => dropper(key_of(n)),
            Pick::Auto(n) => send(key_of(n), -1),
            Pick::Off(n) => send(cut_of(n), 0),
            Pick::Filter(n) => send(treat::FILTER, n as i32),
            Pick::Tint => dialog(treat::TINT),
            Pick::TintDropper => dropper(treat::TINT),
            Pick::Plain => send(treat::COUNT, 0),
            Pick::Quarter => send(treat::TURN, quarter(now.get(treat::TURN))),
            Pick::Flip(k) => send(k, 1 - now.get(k)),
        }
    }

    /// The picture shown and what was done to it, to put it back as it is now (see `PUT_BACK`).
    pub(super) fn treated(&self) -> Option<(String, Treat)> {
        let path = if self.on_layers() { self.layer_path() } else { self.row().path.clone() };
        Some((path?, self.treat()))
    }

    /// See `State::asked`: for colour number `k`. A colour that is tried also switches on what it is for: all of it
    /// is put back together.
    pub(super) fn treat_asked(&self, k: usize) -> (String, (usize, isize), Rc) {
        let back = (PUT_BACK, self.on_layers() as isize);
        let row = |y: f32| (RX, y, RW, 26.0);
        if k == treat::TINT {
            return ("Tint".to_string(), back, row(self.tint_top()));
        }
        let n = (k == treat::KEY2) as usize;
        (format!("Colour {} to remove", n + 1), back, row(self.colour_top(n)))
    }

    /// The tabs, and what the one shown holds.
    pub(super) fn draw_panes(&self, g: &Gfx) {
        let (now, usable) = (self.treat(), self.pictured());
        let filtered = treat::Treat::default() != {
            // Without the colours: something of "Filters" is at work.
            let mut tone = now;
            [treat::CUT1, treat::CUT2].into_iter().for_each(|k| tone.set(k, 0));
            tone.working()
        };
        let removed = |n: usize| usable && now.get(cut_of(n)) > 0;
        for ((x, y, w, h), pick, name) in self.picks() {
            let on = match pick {
                Pick::Pane(n) => self.pane == n,
                Pick::Where(n) => usable && now.get(treat::EVERYWHERE) == n as i32,
                Pick::Filter(n) => usable && now.get(treat::FILTER) == n as i32,
                Pick::Colour(n) => removed(n) && now.get(key_of(n)) >= 0,
                Pick::Auto(n) => removed(n) && now.get(key_of(n)) < 0,
                Pick::Flip(k) => usable && now.get(k) == 1,
                Pick::Tint => usable && now.get(treat::FILTER) == treat::TINTED,
                _ => false,
            };
            let hit = Hit::Pick(pick);
            match pick {
                Pick::Dropper(n) => self.dropper(g, (x, y, w, h), hit, usable, self.treat_action(key_of(n))),
                Pick::TintDropper => self.dropper(g, (x, y, w, h), hit, usable, self.treat_action(treat::TINT)),
                _ => self.button(g, (x, y, w, h), name, hit, self.pick_usable(pick)),
            }
            if on {
                g.rr(x, y, w, h, 7.0, GREEN, 0.16);
                g.rr_o(x, y, w, h, 7.0, 1.4, GREEN, 1.0);
            }
            // A dot: something of this tab is at work.
            let works = match pick {
                Pick::Pane(REMOVE) => removed(0) || removed(1),
                Pick::Pane(FILTERS) => usable && filtered,
                _ => false,
            };
            if works {
                g.circ(x + w - 11.0, y + h / 2.0, 3.0, GREEN, 1.0);
            }
        }
        let ink = if usable { TEXT } else { OFF_TEXT };
        // A colour's name and its swatch. `off`: it is not in use.
        let colour = |name: &str, y: f32, colour: i32, off: bool| {
            g.text(name, RX, y, 60.0, 26.0, 13.0, 0, ink, LEFT);
            let (x, y, w, h) = (RX + 66.0, y + 2.0, 44.0, 22.0);
            g.rr(x, y, w, h, 5.0, if off || colour < 0 { WELL } else { colour as u32 }, 1.0);
            if off {
                g.line(x + 8.0, y + h - 5.0, x + w - 8.0, y + 5.0, 1.4, OFF_TEXT, 1.0);
            } else if colour < 0 {
                g.text("auto", x, y, w, h, 11.0, 0, GREEN, CENTER);
            }
            g.rr_o(x, y, w, h, 5.0, 1.0, if off { DIM } else { TEXT }, 1.0);
        };
        match self.pane {
            REMOVE => (0..2).for_each(|n| colour(["Colour 1", "Colour 2"][n], self.colour_top(n), now.get(key_of(n)), !removed(n))),
            FILTERS => colour("Tint", self.tint_top(), now.get(treat::TINT), !usable || now.get(treat::FILTER) != treat::TINTED),
            _ => {}
        }
    }

    /// Two lines that say what the tab shown is for ("" = nothing).
    pub(super) fn pane_help(&self) -> [&'static str; 2] {
        match self.pane {
            REMOVE => ["Automatic: colour 1 is the picture's corner, colour 2 the next most common colour of its edge.", "The eyedropper takes a colour from the preview above, or from anywhere on the screen."],
            FILTERS => ["A filter changes only what the mixer shows here. The picture's file stays as it is.", "The result shows on the mixer and in the small picture on the left."],
            _ => ["Drag a slider, turn the mouse wheel over it, or double-click it to put it back.", "Size 100 % = the picture just fills the place."],
        }
    }
}
