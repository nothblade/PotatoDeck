//! The "Free pictures" part of the page "Background and themes": the list of the free pictures with small
//! previews, the topmost first, and the sliders of the chosen one (see layers.rs).

use super::*;
use crate::crop::{Crop, Frame, Hold};
use crate::layers::{name_of, Cut, LIMIT, SIZE_MAX, SIZE_MIN, SIZE_NEW};

/// One free picture as this page shows it.
#[derive(Clone)]
pub struct LayerRow {
    path: String,
    /// The sliders' values, but the last one's: opacity, brightness, left / right, up / down, size.
    pub(super) values: [i32; 5],
    pub(super) cut: Cut,
    crop: Crop,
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

impl LayerRow {
    pub(super) fn value(&self, k: usize) -> i32 {
        self.values.get(k).copied().unwrap_or(self.cut.0)
    }

    pub(super) fn put(&mut self, k: usize, value: i32) {
        *self.values.get_mut(k).unwrap_or(&mut self.cut.0) = value;
    }
}

impl LayerRows {
    pub fn of(theme: &Theme) -> LayerRows {
        let layers = &theme.layers;
        let rows = layers.list.iter().enumerate().map(|(n, l)| LayerRow { note: theme.layer_note(n), path: l.path.clone(), values: [l.opacity as i32, l.bright as i32, l.offset().0, l.offset().1, l.size.round() as i32], shown: l.shown, cut: l.cut, crop: l.crop }).collect();
        LayerRows { rows, at: layers.at, moving: layers.on }
    }
}

/// A picture being cropped: its place in the list, its file, and the frame.
pub(super) struct Cropping {
    at: usize,
    pub(super) path: String,
    frame: Frame,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    Add,
    /// Opens the crop frame; then its buttons and the frame itself.
    Crop,
    CropApply,
    CropCancel,
    CropReset,
    CropFrame,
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

pub(super) const LAYER_SLIDES: [Slide; 6] = [
    Slide { name: "Opacity", action: LAYER_OPACITY, low: 0, high: 100, default: 100, wheel: 2, style: 0 },
    Slide { name: "Brightness", action: LAYER_BRIGHT, low: 10, high: 150, default: 100, wheel: 5, style: 0 },
    Slide { name: "Left / right", action: LAYER_X, low: -100, high: 100, default: 0, wheel: 1, style: 1 },
    Slide { name: "Up / down", action: LAYER_Y, low: -100, high: 100, default: 0, wheel: 1, style: 1 },
    Slide { name: "Size", action: LAYER_SIZE, low: SIZE_MIN, high: SIZE_MAX, default: SIZE_NEW, wheel: 2, style: 0 },
    Slide { name: "Remove background", action: LAYER_CUT, low: 0, high: 100, default: 0, wheel: 2, style: 2 },
];

/// The height of a slider's row here.
pub(super) const STEP: f32 = 24.0;

const ADD: Rc = (RX, 50.0, 145.0, 30.0);
const CROP: Rc = (RX + 153.0, 50.0, 106.0, 30.0);
/// While a picture is cropped: the room for it, and the buttons.
const CROP_ROOM: Rc = (RX + 1.0, 78.0, RW - 2.0, 510.0);
const CROP_APPLY: Rc = (RX, 602.0, 170.0, 30.0);
const CROP_CANCEL: Rc = (RX + 178.0, 602.0, 170.0, 30.0);
const CROP_RESET: Rc = (RX + 356.0, 602.0, 170.0, 30.0);
const MOVE: Rc = (RX + 267.0, 50.0, 259.0, 30.0);
const LIST_Y: f32 = 112.0;
const PITCH: f32 = 36.0;
const RESET: Rc = (RX, 625.0, 158.0, 28.0);
const KEY_BUTTON: Rc = (RX + 166.0, 625.0, 158.0, 28.0);
const KEY_DROPPER: Rc = (RX + 328.0, 625.0, 28.0, 30.0);
const KEY_CORNER: Rc = (RX + 366.0, 625.0, 160.0, 28.0);

pub(super) fn slider_top(k: usize) -> f32 {
    480.0 + STEP * k as f32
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
    with(|state| {
        state.layers = rows;
        // Another picture is chosen now, or this one is gone.
        let LayerRows { rows, at, .. } = &state.layers;
        state.crop.take_if(|crop| crop.at != *at || rows.get(crop.at).is_none_or(|row| row.path != crop.path));
    });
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
            Part::Crop | Part::Move | Part::Reset | Part::Key | Part::Dropper | Part::Corner => count > 0,
            Part::Up(n) => n + 1 < count,
            Part::Down(n) => n > 0,
            _ => true,
        }
    }

    pub(super) fn layer_hit(&self, x: f32, y: f32) -> Hit {
        if self.crop.is_some() {
            let on = [(CROP_APPLY, Part::CropApply), (CROP_CANCEL, Part::CropCancel), (CROP_RESET, Part::CropReset)].into_iter().find(|(rect, part)| self.crop_usable(*part) && inside(*rect, x, y));
            return match on {
                Some((_, part)) => Hit::Layer(part),
                None if self.crop_hold(x, y).is_some() => Hit::Layer(Part::CropFrame),
                None => Hit::Nothing,
            };
        }
        for (rect, part) in [(ADD, Part::Add), (CROP, Part::Crop), (MOVE, Part::Move), (RESET, Part::Reset), (KEY_BUTTON, Part::Key), (KEY_DROPPER, Part::Dropper), (KEY_CORNER, Part::Corner)] {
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
    pub(super) fn layer_up(&mut self, part: Part) -> Act {
        let send = |action: usize, value: usize| Act::Send(BACKGROUND, action, value as isize);
        match part {
            Part::Add => Act::LayerDialog,
            Part::Crop => {
                let at = self.layers.at;
                self.crop = self.layers.rows.get(at).map(|row| Cropping { at, path: row.path.clone(), frame: Frame::new(row.crop) });
                Act::Nothing
            }
            Part::CropApply => self.crop_done(),
            Part::CropCancel => {
                self.crop = None;
                Act::Nothing
            }
            Part::CropReset => {
                if let Some(crop) = &mut self.crop {
                    crop.frame = Frame::new(Crop::WHOLE);
                }
                Act::Nothing
            }
            Part::CropFrame => Act::Nothing,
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

    /// Where the whole picture is drawn while it is cropped. None: it cannot be shown, or not yet.
    fn crop_view(&self) -> Option<Rc> {
        let crop = self.crop.as_ref()?;
        let size = unsafe { self.preview.as_ref().filter(|_| self.on_layers() && self.preview_of.as_ref() == Some(&Some(crop.path.clone())))?.GetSize() };
        let (x, y, w, h) = CROP_ROOM;
        let k = (w / size.width.max(1.0)).min(h / size.height.max(1.0));
        let (pw, ph) = (size.width.max(1.0) * k, size.height.max(1.0) * k);
        Some((x + (w - pw) / 2.0, y + (h - ph) / 2.0, pw, ph))
    }

    fn crop_hold(&self, x: f32, y: f32) -> Option<Hold> {
        self.crop.as_ref()?.frame.hold(self.crop_view()?, x, y)
    }

    fn crop_usable(&self, part: Part) -> bool {
        match part {
            Part::CropApply => self.crop_view().is_some(),
            Part::CropReset => self.crop.as_ref().is_some_and(|crop| !crop.frame.crop.whole()),
            _ => true,
        }
    }

    pub(super) fn crop_down(&mut self, x: f32, y: f32) {
        self.crop_up();
        let view = self.crop_view();
        if let (Some(crop), Some(view), Hit::Layer(Part::CropFrame)) = (&mut self.crop, view, self.pressed) {
            crop.frame.down(view, x, y);
        }
    }

    /// True while the frame is dragged.
    pub(super) fn crop_moved(&mut self, x: f32, y: f32) -> bool {
        let view = self.crop_view();
        let Some(crop) = self.crop.as_mut().filter(|crop| crop.frame.dragging()) else { return false };
        if let Some(view) = view {
            crop.frame.moved(view, x, y);
        }
        true
    }

    pub(super) fn crop_up(&mut self) -> bool {
        self.crop.as_mut().is_some_and(|crop| crop.frame.up())
    }

    /// The frame is as it should be: the deck shows that part, and the page its list again.
    pub(super) fn crop_done(&mut self) -> Act {
        if !self.crop_usable(Part::CropApply) {
            return Act::Nothing;
        }
        self.crop.take().map_or(Act::Nothing, |crop| Act::Send(BACKGROUND, LAYER_CROP, crop.frame.crop.pack() as isize))
    }

    /// The mouse pointer over the crop frame.
    pub(super) fn crop_cursor(&self, x: f32, y: f32) -> Option<windows::core::PCWSTR> {
        let hold = self.crop_hold(x, y)?;
        Some(match (hold.x, hold.y) {
            (0, 0) => IDC_SIZEALL,
            (_, 0) => IDC_SIZEWE,
            (0, _) => IDC_SIZENS,
            (a, b) if a == b => IDC_SIZENWSE,
            _ => IDC_SIZENESW,
        })
    }

    unsafe fn draw_crop(&self, g: &Gfx, crop: &Cropping) {
        g.text(&shortened(&name_of(&crop.path), 40), RX, 46.0, 320.0, 22.0, 12.5, 0, TEXT, LEFT);
        let part = crop.frame.crop;
        let (w, h) = part.size();
        let kept = if part.whole() { "The whole picture".to_string() } else { format!("Kept: {:.0} % of the width, {:.0} % of the height", w * 100.0, h * 100.0) };
        g.text(&kept, RX, 46.0, RW, 22.0, 11.0, 0, if part.whole() { SOFT } else { GREEN }, RIGHT);
        let (x, y, w, h) = CROP_ROOM;
        g.rr(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 5.0, WELL, 1.0);
        match (&self.preview, self.crop_view()) {
            (Some(bitmap), Some(view)) => {
                let (x, y, w, h) = view;
                // Behind see-through parts: neither black nor white, so that both can be seen on it.
                g.fill(x, y, w, h, 0x5C5C5C, 1.0);
                g.t.DrawBitmap(bitmap, Some(&D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                // What goes is dark.
                let (fx, fy, fw, fh) = part.of(view);
                for (x, y, w, h) in [(x, y, w, fy - y), (x, fy + fh, w, y + h - fy - fh), (x, fy, fx - x, fh), (fx + fw, fy, x + w - fx - fw, fh)] {
                    if w > 0.0 && h > 0.0 {
                        g.fill(x, y, w, h, 0x000000, 0.68);
                    }
                }
                let on = self.hover == Hit::Layer(Part::CropFrame);
                for k in [1.0, 2.0] {
                    g.line(fx + fw * k / 3.0, fy, fx + fw * k / 3.0, fy + fh, 1.0, 0xFFFFFF, 0.28);
                    g.line(fx, fy + fh * k / 3.0, fx + fw, fy + fh * k / 3.0, 1.0, 0xFFFFFF, 0.28);
                }
                g.rr_o(fx - 1.5, fy - 1.5, fw + 3.0, fh + 3.0, 0.0, 3.0, 0x101010, 0.85);
                g.rr_o(fx - 1.0, fy - 1.0, fw + 2.0, fh + 2.0, 0.0, 1.6, if on { 0xFFFFFF } else { GREEN }, 1.0);
                for (cx, cy) in [(0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (0.0, 0.5), (1.0, 0.5), (0.0, 1.0), (0.5, 1.0), (1.0, 1.0)] {
                    let (cx, cy) = (fx + fw * cx, fy + fh * cy);
                    g.rr(cx - 5.0, cy - 5.0, 10.0, 10.0, 2.0, 0x101010, 1.0);
                    g.rr(cx - 3.5, cy - 3.5, 7.0, 7.0, 1.0, 0xFFFFFF, 1.0);
                }
            }
            _ => g.text("This picture cannot be shown", x, y, w, h, 15.0, BOLD, WARN, CENTER),
        }
        self.button(g, CROP_APPLY, "Apply", Hit::Layer(Part::CropApply), self.crop_usable(Part::CropApply));
        self.button(g, CROP_CANCEL, "Cancel", Hit::Layer(Part::CropCancel), true);
        self.button(g, CROP_RESET, "Reset: whole picture", Hit::Layer(Part::CropReset), self.crop_usable(Part::CropReset));
        g.text("Drag the edges and corners, or the frame itself. Enter applies, Esc cancels.", RX, 640.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        g.text("The file is not changed: the crop can be set again at any time.", RX, 656.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
    }

    pub(super) unsafe fn draw_layers(&self, g: &Gfx) {
        if let Some(crop) = &self.crop {
            return self.draw_crop(g, crop);
        }
        let LayerRows { rows, at, moving } = &self.layers;
        self.button(g, ADD, "Add picture...", Hit::Layer(Part::Add), self.layer_usable(Part::Add));
        self.button(g, MOVE, if *moving { "Move pictures: on (click or Esc to finish)" } else { "Move pictures: off" }, Hit::Layer(Part::Move), !rows.is_empty());
        self.button(g, CROP, "Crop...", Hit::Layer(Part::Crop), self.layer_usable(Part::Crop));
        if rows.get(*at).is_some_and(|row| !row.crop.whole()) {
            let (x, y, w, h) = CROP;
            g.rr_o(x, y, w, h, 7.0, 1.4, GREEN, 1.0);
        }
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
                    let source = row.crop.source(size.width, size.height).map(|[left, top, right, bottom]| D2D_RECT_F { left, top, right, bottom });
                    let (_, _, w, h) = row.crop.of((0.0, 0.0, size.width, size.height));
                    let k = (pw / w).min(ph / h);
                    let (dw, dh) = (w * k, h * k);
                    let (cx, cy) = (px + pw / 2.0, py + ph / 2.0);
                    let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
                    g.t.DrawBitmap(bitmap, Some(&dest), faint, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, source.as_ref().map(|r| r as *const _));
                }
            }
            let (note, colour) = if matches!(thumb, Some(None)) {
                ("cannot be read".to_string(), WARN)
            } else if !row.shown {
                ("hidden".to_string(), WARN)
            } else if row.values[0] == 0 {
                ("0 %".to_string(), WARN)
            } else if !row.note.is_empty() {
                (row.note.to_string(), WARN)
            } else {
                (format!("{} %", row.values[0]), SOFT)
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
        g.fill(RX, 476.0, RW, 1.0, RING, 1.0);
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
        g.text("Move pictures: drag them on the deck, or a corner to resize. The deck's controls wait until it is off.", RX, 656.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
    }
}
