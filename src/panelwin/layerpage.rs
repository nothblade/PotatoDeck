//! The "Free pictures" part of the page "Background and themes": the list of the free pictures with small
//! previews, the topmost first, and the sliders of the chosen one (see layers.rs).

use super::*;
use crate::layers::{name_of, Cut, LIMIT, SIZE_MAX, SIZE_MIN, SIZE_NEW};

/// One free picture as this page shows it.
#[derive(Clone)]
pub struct LayerRow {
    path: String,
    pub(super) opacity: u8,
    pub(super) size: i32,
    pub(super) cut: Cut,
    shown: bool,
    /// Why it is not shown, or not whole ("" = all is well).
    note: &'static str,
}

/// All of them (the lowest first), which one is chosen, and whether "Move pictures" is on.
#[derive(Clone, Default)]
pub struct LayerRows {
    pub(super) rows: Vec<LayerRow>,
    pub(super) at: usize,
    pub(super) moving: bool,
}

impl LayerRows {
    pub fn of(theme: &Theme) -> LayerRows {
        let layers = &theme.layers;
        let rows = layers.list.iter().enumerate().map(|(n, l)| LayerRow { note: theme.layer_note(n), path: l.path.clone(), opacity: l.opacity, size: l.size.round() as i32, shown: l.shown, cut: l.cut }).collect();
        LayerRows { rows, at: layers.at, moving: layers.on }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    Add,
    Move,
    Reset,
    /// The colour of the background to remove: the colour window, the eyedropper, the picture's corner.
    Key,
    Dropper,
    Corner,
    /// With the picture's place in the list.
    Row(usize),
    Up(usize),
    Down(usize),
    Show(usize),
    Remove(usize),
}

pub(super) const LAYER_SLIDES: [Slide; 3] = [
    Slide { name: "Opacity", action: LAYER_OPACITY, low: 0, high: 100, default: 100, wheel: 2, style: 0 },
    Slide { name: "Size", action: LAYER_SIZE, low: SIZE_MIN, high: SIZE_MAX, default: SIZE_NEW, wheel: 2, style: 0 },
    Slide { name: "Remove background", action: LAYER_CUT, low: 0, high: 100, default: 0, wheel: 2, style: 2 },
];

const ADD: Rc = (RX, 50.0, 259.0, 30.0);
const MOVE: Rc = (RX + 267.0, 50.0, 259.0, 30.0);
const LIST_Y: f32 = 112.0;
const PITCH: f32 = 36.0;
const RESET: Rc = (RX, 592.0, 158.0, 30.0);
const KEY_BUTTON: Rc = (RX + 166.0, 592.0, 158.0, 30.0);
const KEY_DROPPER: Rc = (RX + 328.0, 592.0, 30.0, 30.0);
const KEY_CORNER: Rc = (RX + 366.0, 592.0, 160.0, 30.0);

/// The two parts of the page, beside the title.
pub(super) fn tab_rect(free: bool) -> Rc {
    (RX + if free { 224.0 } else { 100.0 }, 14.0, 118.0, 26.0)
}

pub(super) fn slider_top(k: usize) -> f32 {
    492.0 + SLIDER_STEP * k as f32
}

/// The row on line `line` of the list, and its buttons.
fn row_rect(line: usize) -> Rc {
    (RX, LIST_Y + PITCH * line as f32, RW, 32.0)
}

fn row_button(line: usize, part: Part) -> Rc {
    let (_, y, ..) = row_rect(line);
    let (dx, w) = match part {
        Part::Show(_) => (350.0, 58.0),
        Part::Up(_) => (414.0, 30.0),
        Part::Down(_) => (450.0, 30.0),
        _ => (486.0, 32.0),
    };
    (RX + dx, y + 4.0, w, 24.0)
}

fn row_parts(n: usize) -> [Part; 4] {
    [Part::Show(n), Part::Up(n), Part::Down(n), Part::Remove(n)]
}

/// Sets what the page shows.
pub unsafe fn set_layers(rows: LayerRows) {
    with(|state| state.layers = rows);
    redraw();
}

impl State {
    /// The page "Background and themes" shows the free pictures.
    pub(super) fn on_layers(&self) -> bool {
        self.selected == BACKGROUND && self.free
    }

    /// The topmost picture is on the first line.
    fn line_of(&self, n: usize) -> usize {
        self.layers.rows.len() - 1 - n
    }

    pub(super) fn layer_usable(&self, part: Part) -> bool {
        let count = self.layers.rows.len();
        match part {
            Part::Add => count < LIMIT,
            Part::Move | Part::Reset | Part::Key | Part::Dropper | Part::Corner => count > 0,
            Part::Up(n) => n + 1 < count,
            Part::Down(n) => n > 0,
            _ => true,
        }
    }

    pub(super) fn layer_hit(&self, x: f32, y: f32) -> Hit {
        for (rect, part) in [(ADD, Part::Add), (MOVE, Part::Move), (RESET, Part::Reset), (KEY_BUTTON, Part::Key), (KEY_DROPPER, Part::Dropper), (KEY_CORNER, Part::Corner)] {
            if self.layer_usable(part) && inside(rect, x, y) {
                return Hit::Layer(part);
            }
        }
        for n in 0..self.layers.rows.len() {
            let line = self.line_of(n);
            if let Some(part) = row_parts(n).into_iter().find(|part| inside(row_button(line, *part), x, y)) {
                return if self.layer_usable(part) { Hit::Layer(part) } else { Hit::Nothing };
            }
            if inside(row_rect(line), x, y) {
                return Hit::Layer(Part::Row(n));
            }
        }
        Hit::Nothing
    }

    /// How the chosen picture's background is removed.
    fn layer_cut(&self) -> Cut {
        self.layers.rows.get(self.layers.at).map_or((0, -1), |row| row.cut)
    }

    /// See `State::asked`. Where nothing was removed before, putting the colour back turns that off again.
    pub(super) fn layer_asked(&self) -> (String, (usize, isize), Rc) {
        let (cut, colour) = self.layer_cut();
        let back = if cut > 0 { (LAYER_KEY, colour as isize) } else { (LAYER_CUT, 0) };
        ("Background to remove".to_string(), back, (RX, KEY_BUTTON.1, RW, KEY_BUTTON.3))
    }

    /// A button of the page was pressed.
    pub(super) fn layer_up(&self, part: Part) -> Act {
        let send = |action: usize, value: usize| Act::Send(BACKGROUND, action, value as isize);
        match part {
            Part::Add => Act::LayerDialog,
            Part::Move => send(LAYER_MOVE, !self.layers.moving as usize),
            Part::Reset => send(LAYER_RESET, 0),
            Part::Key => {
                let colour = self.layer_cut().1;
                Act::ColourDialog(BACKGROUND, LAYER_KEY, if colour >= 0 { colour as u32 } else { 0xFFFFFF })
            }
            Part::Dropper => Act::Pick(BACKGROUND, LAYER_KEY),
            Part::Corner => Act::Send(BACKGROUND, LAYER_KEY, -1),
            Part::Row(n) => send(LAYER_PICK, n),
            Part::Up(n) => send(LAYER_UP, n),
            Part::Down(n) => send(LAYER_DOWN, n),
            Part::Show(n) => send(LAYER_SHOW, n),
            Part::Remove(n) => send(LAYER_REMOVE, n),
        }
    }

    /// Makes one small preview that is missing. True when more are.
    pub(super) unsafe fn make_thumb(&mut self) -> bool {
        if !self.on_layers() {
            return false;
        }
        let Some(g) = &self.gfx else { return false };
        let rows = &self.layers.rows;
        self.thumbs.retain(|path, _| rows.iter().any(|row| row.path == *path));
        let mut missing = rows.iter().rev().filter(|row| !self.thumbs.contains_key(&row.path)).map(|row| row.path.clone());
        let Some(path) = missing.next() else { return false };
        let more = missing.any(|other| other != path);
        let made = decode(g, &path, 128).ok();
        self.thumbs.insert(path, made);
        more
    }

    pub(super) fn draw_tabs(&self, g: &Gfx) {
        for (free, label) in [(false, "Background"), (true, "Free pictures")] {
            let (x, y, w, h) = tab_rect(free);
            let (on, over) = (self.free == free, self.hover == Hit::Page(free));
            g.rr(x, y, w, h, 7.0, if on { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
            g.rr_o(x, y, w, h, 7.0, if on { 1.4 } else { 1.0 }, if on { GREEN } else if over { HOVER_LINE } else { RING }, 1.0);
            let count = self.layers.rows.len();
            let label = if free && count > 0 { format!("{label} ({count})") } else { label.to_string() };
            g.text(&label, x, y, w, h, 12.5, if on { BOLD } else { 0 }, if on { 0xFFFFFF } else { TEXT }, CENTER);
        }
    }

    pub(super) unsafe fn draw_layers(&self, g: &Gfx) {
        let LayerRows { rows, at, moving } = &self.layers;
        self.button(g, ADD, "Add picture...", Hit::Layer(Part::Add), self.layer_usable(Part::Add));
        self.button(g, MOVE, if *moving { "Move pictures: on (click or Esc to finish)" } else { "Move pictures: off" }, Hit::Layer(Part::Move), !rows.is_empty());
        if *moving {
            let (x, y, w, h) = MOVE;
            g.rr_o(x, y, w, h, 7.0, 1.6, GREEN, 1.0);
        }
        g.text("Pictures over the background, under every control. The first is on top.", RX, 88.0, RW, 18.0, 11.0, 0, SOFT, LEFT);
        g.text(&format!("{} of {LIMIT}", rows.len()), RX, 88.0, RW, 18.0, 11.0, 0, SOFT, RIGHT);
        if rows.is_empty() {
            let (x, y, w, h) = (RX, LIST_Y, RW, PITCH * 3.0);
            g.rr(x, y, w, h, 9.0, WELL, 1.0);
            g.rr_o(x, y, w, h, 9.0, 1.0, RING, 1.0);
            g.text("No free pictures", x, y + 26.0, w, 26.0, 18.0, BOLD, DIM, CENTER);
            g.text("Press \"Add picture...\". A PNG keeps its see-through parts, a GIF moves.", x, y + 54.0, w, 20.0, 12.0, 0, FAINT, CENTER);
        }
        for (n, row) in rows.iter().enumerate() {
            let line = self.line_of(n);
            let (x, y, w, h) = row_rect(line);
            let (on, over) = (n == *at, self.hover == Hit::Layer(Part::Row(n)));
            g.rr(x, y, w, h, 7.0, if on { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
            g.rr_o(x, y, w, h, 7.0, if on { 1.4 } else { 1.0 }, if on { GREEN } else if over { HOVER_LINE } else { RING }, 1.0);
            // The small preview.
            let (px, py, pw, ph) = (x + 5.0, y + 3.0, 46.0, 26.0);
            g.rr(px, py, pw, ph, 4.0, WELL, 1.0);
            let thumb = self.thumbs.get(&row.path);
            let faint = if row.shown { 1.0 } else { 0.35 };
            if let Some(Some(bitmap)) = thumb {
                let size = bitmap.GetSize();
                if size.width >= 1.0 && size.height >= 1.0 {
                    let k = (pw / size.width).min(ph / size.height);
                    let (dw, dh) = (size.width * k, size.height * k);
                    let (cx, cy) = (px + pw / 2.0, py + ph / 2.0);
                    let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
                    g.t.DrawBitmap(bitmap, Some(&dest), faint, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
            }
            let (note, colour) = if matches!(thumb, Some(None)) {
                ("cannot be read".to_string(), WARN)
            } else if !row.shown {
                ("hidden".to_string(), WARN)
            } else if row.opacity == 0 {
                ("0 %".to_string(), WARN)
            } else if !row.note.is_empty() {
                (row.note.to_string(), WARN)
            } else {
                (format!("{} %", row.opacity), SOFT)
            };
            g.text(&shortened(&name_of(&row.path), 26), x + 60.0, y, 190.0, h, 12.5, if on { BOLD } else { 0 }, if row.shown { TEXT } else { FAINT }, LEFT);
            g.text(&note, x + 250.0, y, 92.0, h, 11.0, 0, colour, RIGHT);
            for part in row_parts(n) {
                let r = row_button(line, part);
                let usable = self.layer_usable(part);
                let label = match part {
                    Part::Show(_) if row.shown => "Hide",
                    Part::Show(_) => "Show",
                    _ => "",
                };
                self.button(g, r, label, Hit::Layer(part), usable);
                let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                let colour = if usable { TEXT } else { OFF_TEXT };
                match part {
                    Part::Up(_) => g.poly(&[(cx - 6.0, cy + 3.5), (cx + 6.0, cy + 3.5), (cx, cy - 4.5)], colour, 1.0),
                    Part::Down(_) => g.poly(&[(cx - 6.0, cy - 3.5), (cx + 6.0, cy - 3.5), (cx, cy + 4.5)], colour, 1.0),
                    Part::Remove(_) => {
                        g.line(cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5, 1.8, colour, 1.0);
                        g.line(cx - 4.5, cy + 4.5, cx + 4.5, cy - 4.5, 1.8, colour, 1.0);
                    }
                    _ => {}
                }
            }
        }
        g.fill(RX, 480.0, RW, 1.0, RING, 1.0);
        for k in 0..LAYER_SLIDES.len() {
            self.slider(g, k);
        }
        self.button(g, RESET, "Reset position and size", Hit::Layer(Part::Reset), !rows.is_empty());
        self.button(g, KEY_BUTTON, "Background colour...", Hit::Layer(Part::Key), !rows.is_empty());
        self.dropper(g, KEY_DROPPER, Hit::Layer(Part::Dropper), !rows.is_empty(), (BACKGROUND, LAYER_KEY));
        self.button(g, KEY_CORNER, "Colour from corner", Hit::Layer(Part::Corner), !rows.is_empty());
        // The background colour in use, while something is removed.
        let (cut, colour) = self.layer_cut();
        if cut > 0 {
            let (x, y, w, h) = if colour >= 0 { KEY_BUTTON } else { KEY_CORNER };
            g.rr_o(x, y, w, h, 7.0, 1.4, GREEN, 1.0);
            if colour >= 0 {
                g.rr(x + 6.0, y + 10.0, 10.0, 10.0, 2.5, colour as u32, 1.0);
                g.rr_o(x + 6.0, y + 10.0, 10.0, 10.0, 2.5, 1.0, TEXT, 1.0);
            }
        }
        g.text("Remove background: the plain colour around the chosen picture turns see-through. Higher = cuts more.", RX, 628.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        g.text("Move pictures: drag them on the deck, or a corner to resize. The deck's controls wait until it is off.", RX, 643.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        g.text("A click on a picture that is already chosen goes on to the one under it.", RX, 658.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
    }
}
