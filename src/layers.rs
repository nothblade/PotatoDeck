//! Free pictures: pictures of the user's that lie over each other on the background, under every control.
//! Each has a place, a size, an opacity and can be hidden. While "Move pictures" is on, the mouse moves
//! and resizes them on the deck itself, and the controls do not react.
//!
//! Also the store of decoded pictures that the free pictures, the main background and the panels share: a
//! file is read once, however many of them show it.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use crate::bake::Bake;
use crate::crop::Crop;
use crate::draw::{Gfx, BOLD, CENTER, LEFT};
use crate::layout::{GREEN, H, W};
use crate::theme::{fetch, now_ms, tell_news, Decoding, Frames, Got, Trouble};
use crate::treat::{self, Recipe, Treat};
use crate::turn::Turn;

/// So many free pictures at most.
pub const LIMIT: usize = 10;
/// Size in percent: at 100 the whole picture just fits into the window.
pub const SIZE_MIN: i32 = 5;
pub const SIZE_MAX: i32 = 300;
pub const SIZE_NEW: i32 = 40;
/// A small part cut out of a small picture may be smaller than what the slider gives.
const SIZE_LEAST: f32 = 0.5;
/// Marks the crop in a picture's entry of the settings file.
const CROP_TAG: &str = "crop:";
/// So much of a picture stays inside the window, so that it can always be taken hold of again.
const REACH: f32 = 40.0;
/// Half the side of a corner handle, and half of the area that takes hold of it.
const CORNER: f32 = 7.0;
const CORNER_HOLD: f32 = 14.0;
/// A press that moves less than this is a plain click.
const CLICK: f32 = 3.0;
/// The note shown while pictures are moved, and its "Done" button.
const NOTE: (f32, f32, f32, f32) = (462.0, 8.0, 720.0, 32.0);
const DONE: (f32, f32, f32, f32) = (1102.0, 12.0, 72.0, 24.0);

type Rc4 = (f32, f32, f32, f32);

fn inside(r: Rc4, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// On which side of the middle corner `n` is: -1 = left / top.
fn side_of(n: usize) -> (f32, f32) {
    (if n % 2 == 1 { 1.0 } else { -1.0 }, if n > 1 { 1.0 } else { -1.0 })
}

/// The file name of a path.
pub fn name_of(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}


/// A picture file, decoded once.
pub struct Shared {
    path: String,
    frames: RefCell<Option<Arc<Frames>>>,
    pending: RefCell<Option<Decoding>>,
    /// The file could not be read: do not try again on every frame.
    failed: Cell<bool>,
    trouble: Cell<Option<Trouble>>,
    /// The bitmaps that the free pictures and the background have of it.
    bakes: RefCell<Vec<Weak<Bake>>>,
}

impl Shared {
    fn new(path: &str) -> Shared {
        Shared { path: path.to_string(), frames: RefCell::new(None), pending: RefCell::new(None), failed: Cell::new(false), trouble: Cell::new(None), bakes: RefCell::default() }
    }

    /// Width and height of the picture, once it is decoded.
    pub fn ready(&self) -> Option<(f32, f32)> {
        if self.failed.get() {
            return None;
        }
        if self.frames.borrow().is_none() {
            match unsafe { fetch(&self.path, &self.pending, None) } {
                Got::Ready(frames) => {
                    self.trouble.set(frames.cut);
                    *self.frames.borrow_mut() = Some(Arc::new(frames));
                    tell_news();
                }
                Got::Wait => return None,
                Got::Failed(why) => {
                    self.failed.set(true);
                    self.trouble.set(Some(why));
                    tell_news();
                    return None;
                }
            }
        }
        self.frames.borrow().as_ref().map(|f| (f.w as f32, f.h as f32))
    }

    /// Its frames, once it is decoded.
    pub fn frames(&self) -> Option<Arc<Frames>> {
        self.ready()?;
        self.frames.borrow().clone()
    }

    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    /// The frame to show now, as a bitmap, and the number that tells its pixels from others (see
    /// `Gfx::picture`). `width`: the pixels it will take on the screen; a much larger picture is halved
    /// until it is near that, as drawing it so much smaller would leave pixels out. None = as it is.
    pub fn bitmap(&self, g: &Gfx, bake: &RefCell<Rc<Bake>>, width: Option<f32>, treat: &Treat) -> Option<crate::bake::Shown> {
        let frames = self.frames()?;
        let halved = width.map_or(0, |width| halvings(frames.w, frames.h, width));
        let recipe = Recipe { treat: treat.working(), halved, less: 1, bright: 100 };
        self.bake_of(bake, &frames, &recipe).get(g, &self.path, &frames, frames.at(now_ms()), recipe)
    }

    /// The bitmaps for the one that has `mine` now. Those that show the picture in the same way share them, so that
    /// it is worked on once and kept once.
    fn bake_of(&self, mine: &RefCell<Rc<Bake>>, frames: &Arc<Frames>, recipe: &Recipe) -> Rc<Bake> {
        let now = mine.borrow().clone();
        if now.is_for(&self.path, frames, recipe) {
            return now;
        }
        let mut all = self.bakes.borrow_mut();
        all.retain(|bake| bake.strong_count() > 0);
        let new = match all.iter().filter_map(Weak::upgrade).find(|bake| bake.is_for(&self.path, frames, recipe)) {
            Some(found) => found,
            // (One is `mine`, one is `now`.) Another one still shows them: from here on each has its own.
            None if Rc::strong_count(&now) > 2 => Rc::new(now.after()),
            None => now,
        };
        if !all.iter().any(|bake| std::ptr::eq(bake.as_ptr(), Rc::as_ptr(&new))) {
            all.push(Rc::downgrade(&new));
        }
        *mine.borrow_mut() = new.clone();
        new
    }
}

/// How often a picture is halved for the width it is shown at: never below that width.
fn halvings(w: u32, h: u32, width: f32) -> u8 {
    let mut n = 0;
    while n < 6 && (w >> (n + 1)) as f32 >= width.max(1.0) && h >> (n + 1) >= 1 {
        n += 1;
    }
    n
}

/// The decoded pictures of the background, the free pictures and the panels.
#[derive(Default)]
pub struct Store(RefCell<Vec<Rc<Shared>>>);

impl Store {
    pub fn get(&self, path: &str) -> Rc<Shared> {
        let mut all = self.0.borrow_mut();
        if let Some(found) = all.iter().find(|p| p.path == path) {
            return found.clone();
        }
        let new = Rc::new(Shared::new(path));
        all.push(new.clone());
        new
    }

    /// Lets go of every picture not in `used`. One that could not be shown is tried again: there may be
    /// room for it now. So is one that had no room for all its frames, when a picture went.
    pub fn keep(&self, used: &[&str]) {
        let mut all = self.0.borrow_mut();
        let before = all.len();
        all.retain(|p| used.contains(&p.path.as_str()));
        let gone = all.len() < before;
        for p in all.iter() {
            if p.failed.replace(false) {
                p.trouble.set(None);
            } else if gone && p.trouble.get() == Some(Trouble::CutRoom) {
                p.trouble.set(None);
                *p.frames.borrow_mut() = None;
            }
        }
    }

    /// Why the picture of `path` is not shown, or not whole. None as well when it was not needed yet.
    pub fn trouble(&self, path: &str) -> Option<Trouble> {
        self.0.borrow().iter().find(|p| p.path == path)?.trouble.get()
    }

    /// The render target is new: what failed is tried again.
    pub fn new_target(&self) {
        for p in self.0.borrow().iter() {
            p.failed.set(false);
        }
    }
}

/// One free picture.
pub struct Layer {
    pub path: String,
    /// The middle, in the deck's units.
    pub x: f32,
    pub y: f32,
    pub size: f32,
    /// 0 = invisible, 100 = solid.
    pub opacity: u8,
    /// In percent, 10 to 150.
    pub bright: u8,
    pub shown: bool,
    pub treat: Treat,
    /// The part of it that is shown. Place and size are those of this part.
    pub crop: Crop,
    /// Its bitmaps, always of the whole picture. Shared by those that show the same (see `Shared::bake_of`).
    pub bake: RefCell<Rc<Bake>>,
    /// The picture's own width and height, once known.
    shape: Cell<(f32, f32)>,
}

impl Layer {
    fn new(path: String) -> Layer {
        Layer { path, x: W / 2.0, y: H / 2.0, size: SIZE_NEW as f32, opacity: 100, bright: 100, shown: true, treat: Treat::default(), crop: Crop::WHOLE, bake: RefCell::default(), shape: Cell::new((1.0, 1.0)) }
    }

    fn turn(&self) -> Turn {
        Turn::of(&self.treat)
    }

    /// The scale at which the part shown just fits into the window.
    fn fitting(&self) -> f32 {
        let (_, _, w, h) = self.crop.of((0.0, 0.0, self.shape.get().0, self.shape.get().1));
        (W / w).min(H / h)
    }

    /// Shows another part of the picture. What is seen stays where it is on the deck, as large as it is.
    fn recrop(&mut self, new: Crop) {
        let (x, y, w, h) = self.rect();
        let old = std::mem::replace(&mut self.crop, new);
        let ((ow, oh), (ox, oy), (nx, ny)) = (old.size(), old.middle(), new.middle());
        // The scale stays, unless the size that takes is out of bounds.
        let same = w / (self.shape.get().0 * ow) / self.fitting() * 100.0;
        self.size = same.clamp(SIZE_LEAST, SIZE_MAX as f32);
        let k = self.size / same;
        let (dx, dy) = self.turn().carry((nx - ox) * w / ow * k, (ny - oy) * h / oh * k);
        (self.x, self.y) = (x + w / 2.0 + dx, y + h / 2.0 + dy);
    }

    /// Where it is drawn before it is turned about the middle of that: never quite outside the window.
    fn rect(&self) -> Rc4 {
        let (_, _, w, h) = self.crop.of((0.0, 0.0, self.shape.get().0, self.shape.get().1));
        let k = self.fitting() * self.size / 100.0;
        let (w, h) = (w * k, h * k);
        let keep = |at: f32, size: f32, all: f32| {
            let most = size / 2.0 - REACH.min(size / 2.0);
            at.clamp(-most, all + most)
        };
        let turn = self.turn();
        let (wide, high) = turn.reach(w, h);
        let (mut x, mut y) = (keep(self.x, wide, W), keep(self.y, high, H));
        if !turn.level() {
            // Near a corner of the window only the empty corner of its area may be left inside.
            let inner = REACH.min(w.min(h) / 2.0) * 2.0;
            let (dx, dy) = turn.apart((x - W / 2.0, y - H / 2.0), (w, h), (W - inner, H - inner));
            (x, y) = (x + dx, y + dy);
        }
        (x - w / 2.0, y - h / 2.0, w, h)
    }

    /// The point is on the picture, however it is turned.
    fn holds(&self, x: f32, y: f32) -> bool {
        let (l, t, w, h) = self.rect();
        let (x, y) = self.turn().unspin(x - l - w / 2.0, y - t - h / 2.0);
        inside((-w / 2.0, -h / 2.0, w, h), x, y)
    }

    /// Its corners as it is drawn: those that were top left, top right, bottom left and bottom right.
    fn corners(&self) -> [(f32, f32); 4] {
        let ((x, y, w, h), turn) = (self.rect(), self.turn());
        std::array::from_fn(|n| {
            let (sx, sy) = side_of(n);
            let (dx, dy) = turn.spin(sx * w / 2.0, sy * h / 2.0);
            (x + w / 2.0 + dx, y + h / 2.0 + dy)
        })
    }

    /// How far its middle is from the deck's, in percent of the deck's width and height.
    pub fn offset(&self) -> (i32, i32) {
        (((self.x / W - 0.5) * 100.0).round() as i32, ((self.y / H - 0.5) * 100.0).round() as i32)
    }

    pub fn set_offset(&mut self, x: Option<i32>, y: Option<i32>) {
        let at = |percent: i32, all: f32| all * (0.5 + percent.clamp(-100, 100) as f32 / 100.0);
        self.x = x.map_or(self.x, |x| at(x, W));
        self.y = y.map_or(self.y, |y| at(y, H));
    }

    fn visible(&self) -> bool {
        self.shown && self.opacity > 0
    }

    fn draw(&self, g: &Gfx, store: &Store) -> bool {
        if !self.visible() {
            return false;
        }
        let picture = store.get(&self.path);
        let Some(shape) = picture.ready() else { return false };
        self.shape.set(shape);
        let (x, y, w, h) = self.rect();
        let Some((bitmap, id)) = picture.bitmap(g, &self.bake, Some(w / self.crop.size().0 * g.scale()), &self.treat) else { return false };
        let all = unsafe { bitmap.GetSize() };
        let source = self.crop.source(all.width, all.height).map(|[left, top, right, bottom]| D2D_RECT_F { left, top, right, bottom });
        g.picture_turned(&bitmap, id, &D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, self.opacity as f32 / 100.0, self.bright as i32, source.as_ref(), &self.turn());
        true
    }
}

/// A free picture being moved, or resized by one of its corners (0..4: top left, top right, bottom left, bottom right).
struct Grab {
    corner: Option<usize>,
    /// The mouse, and the picture's size and rectangle, when it began.
    from: (f32, f32),
    size: f32,
    rect: Rc4,
    moved: bool,
    /// The picture was the chosen one already: a plain click then goes on to the one under it.
    again: bool,
}

/// What a press of the mouse did while pictures are moved.
#[derive(PartialEq, Debug)]
pub enum Press {
    Nothing,
    /// Follow the mouse.
    Grabbed,
    /// The "Done" button.
    Done,
}

/// What the mouse would take hold of there.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum Under {
    Nothing,
    Picture,
    /// A corner of the chosen picture; true: at its top left or bottom right.
    Corner(bool),
}

/// The free pictures, from the lowest to the topmost.
#[derive(Default)]
pub struct Layers {
    pub list: Vec<Layer>,
    /// The chosen one.
    pub at: usize,
    /// "Move pictures" is on. Not kept in the settings file.
    pub on: bool,
    grab: Option<Grab>,
}

impl Layers {
    /// From the settings file: path*x*y*size*opacity*shown*cut*colour*brightness, then the rest of the `Treat`,
    /// separated by |. A cropped one also has *crop:left,top,right,bottom.
    pub fn parse(text: &str) -> Layers {
        let mut out = Layers::default();
        for entry in text.split('|').map(str::trim).filter(|s| !s.is_empty()).take(LIMIT) {
            let crop = entry.split('*').skip(1).find_map(|s| s.trim().strip_prefix(CROP_TAG));
            let mut parts = entry.split('*').map(str::trim).filter(|s| !s.starts_with(CROP_TAG));
            let mut layer = Layer::new(parts.next().unwrap_or("").to_string());
            layer.crop = crop.map_or(Crop::WHOLE, Crop::parse);
            if layer.path.is_empty() {
                continue;
            }
            let mut number = |now: f32, low: f32, high: f32| parts.next().and_then(|s| s.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(now).clamp(low, high);
            layer.x = number(layer.x, -10_000.0, 10_000.0);
            layer.y = number(layer.y, -10_000.0, 10_000.0);
            layer.size = number(layer.size, if layer.crop.whole() { SIZE_MIN as f32 } else { SIZE_LEAST }, SIZE_MAX as f32);
            layer.opacity = number(100.0, 0.0, 100.0) as u8;
            layer.shown = number(1.0, 0.0, 1.0) > 0.5;
            for k in 0..2 {
                layer.treat.set(k, number(treat::usual(k) as f32, -1.0, 0xFF_FFFF as f32) as i32);
            }
            layer.bright = number(100.0, 10.0, 150.0) as u8;
            for k in 2..treat::COUNT {
                layer.treat.set(k, number(treat::usual(k) as f32, -180.0, 0xFF_FFFF as f32) as i32);
            }
            out.list.push(layer);
        }
        out.at = out.list.len().saturating_sub(1);
        out
    }

    pub fn text(&self) -> String {
        let one = |l: &Layer| {
            let start = format!("{}*{:.1}*{:.1}*{:.2}*{}*{}*{}*{}*{}", l.path, l.x, l.y, l.size, l.opacity, l.shown as u8, l.treat.get(treat::CUT1), l.treat.get(treat::KEY1), l.bright);
            // The rest as far as something is set.
            let own = (2..treat::COUNT).rev().find(|k| l.treat.get(*k) != treat::usual(*k)).map_or(2, |k| k + 1);
            let text = (2..own).fold(start, |text, k| format!("{text}*{}", l.treat.get(k)));
            if l.crop.whole() { text } else { format!("{text}*{CROP_TAG}{}", l.crop.text()) }
        };
        self.list.iter().map(one).collect::<Vec<_>>().join("|")
    }

    /// Adds a picture on top of the others, in the middle of the deck, and chooses it. False when there
    /// is no more room.
    pub fn add(&mut self, path: String) -> bool {
        if self.list.len() >= LIMIT || path.contains(['*', '|']) {
            return false;
        }
        let mut layer = Layer::new(path);
        // Not exactly over the last one.
        let n = (self.list.len() % 5) as f32;
        (layer.x, layer.y) = (layer.x + 40.0 * n, layer.y + 30.0 * n);
        self.list.push(layer);
        self.at = self.list.len() - 1;
        self.grab = None;
        true
    }

    pub fn remove(&mut self, n: usize) {
        if n < self.list.len() {
            self.list.remove(n);
            if self.at > n || self.at >= self.list.len() {
                self.at = self.at.saturating_sub(1);
            }
            self.grab = None;
            self.on &= !self.list.is_empty();
        }
    }

    /// Moves picture n one place up (towards the top) or down.
    pub fn step(&mut self, n: usize, up: bool) {
        let to = if up { n + 1 } else { n.wrapping_sub(1) };
        if n < self.list.len() && to < self.list.len() {
            self.list.swap(n, to);
            self.at = to;
            self.grab = None;
        }
    }

    pub fn choose(&mut self, n: usize) {
        if n < self.list.len() {
            self.at = n;
            self.grab = None;
        }
    }

    pub fn chosen(&mut self) -> Option<&mut Layer> {
        self.list.get_mut(self.at)
    }

    /// The chosen picture back to the middle, at the size of a new one, and seen.
    pub fn reset(&mut self) {
        if let Some(layer) = self.chosen() {
            (layer.x, layer.y, layer.size) = (W / 2.0, H / 2.0, SIZE_NEW as f32);
            layer.shown = true;
        }
    }

    /// Shows only this part of the chosen picture.
    pub fn crop(&mut self, crop: Crop, store: &Store) {
        self.grab = None;
        if let Some(layer) = self.chosen() {
            // A hidden one was perhaps never drawn.
            if let Some(shape) = store.get(&layer.path).ready() {
                layer.shape.set(shape);
            }
            layer.recrop(crop);
        }
    }

    pub fn arrange(&mut self, on: bool) {
        self.on = on && !self.list.is_empty();
        self.grab = None;
    }

    /// Draws them all. False when none is seen.
    pub fn draw(&self, g: &Gfx, store: &Store) -> bool {
        self.list.iter().fold(false, |any, layer| layer.draw(g, store) | any)
    }

    /// The chosen picture's corner handles: all of them inside the window.
    fn corners(&self) -> Option<[(f32, f32); 4]> {
        let layer = self.list.get(self.at).filter(|l| l.visible())?;
        let ((x, y, w, h), level) = (layer.rect(), layer.turn().level());
        let (cx, cy, m) = (x + w / 2.0, y + h / 2.0, CORNER + 2.0);
        let within = |v: f32, all: f32| (m..=all - m).contains(&v);
        Some(layer.corners().map(|(x, y)| {
            if level || !within(cx, W) || !within(cy, H) {
                return (x.clamp(m, W - m), y.clamp(m, H - m));
            }
            // On a slant: from the middle towards the corner, as far as the window goes.
            let part = |from: f32, to: f32, all: f32| if within(to, all) { 1.0 } else { (to.clamp(m, all - m) - from) / (to - from) };
            let k = part(cx, x, W).min(part(cy, y, H));
            (cx + (x - cx) * k, cy + (y - cy) * k)
        }))
    }

    /// The nearest corner handle at the point.
    fn corner(&self, x: f32, y: f32) -> Option<usize> {
        let away = |c: &(f32, f32)| (c.0 - x).abs().max((c.1 - y).abs());
        let corners = self.corners()?;
        (0..4).filter(|n| away(&corners[*n]) <= CORNER_HOLD).min_by(|a, b| away(&corners[*a]).total_cmp(&away(&corners[*b])))
    }

    fn holds(&self, n: usize, x: f32, y: f32) -> bool {
        self.list.get(n).is_some_and(|l| l.visible() && l.holds(x, y))
    }

    /// The pictures at the point, the topmost first.
    fn stack(&self, x: f32, y: f32) -> Vec<usize> {
        (0..self.list.len()).rev().filter(|n| self.holds(*n, x, y)).collect()
    }

    pub fn under(&self, x: f32, y: f32) -> Under {
        if inside(DONE, x, y) {
            Under::Nothing
        } else if let Some(n) = self.corner(x, y) {
            let (sx, sy) = side_of(n);
            let (dx, dy) = self.list.get(self.at).map_or((sx, sy), |l| l.turn().spin(sx * l.rect().2, sy * l.rect().3));
            Under::Corner(dx * dy > 0.0)
        } else if self.stack(x, y).is_empty() {
            Under::Nothing
        } else {
            Under::Picture
        }
    }

    pub fn down(&mut self, x: f32, y: f32) -> Press {
        if inside(DONE, x, y) {
            self.arrange(false);
            return Press::Done;
        }
        let corner = self.corner(x, y);
        let again = corner.is_some() || self.holds(self.at, x, y);
        if !again {
            let Some(top) = self.stack(x, y).first().copied() else { return Press::Nothing };
            self.at = top;
        }
        let Some(layer) = self.list.get(self.at) else { return Press::Nothing };
        self.grab = Some(Grab { corner, from: (x, y), size: layer.size, rect: layer.rect(), moved: false, again });
        Press::Grabbed
    }

    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        let Some(grab) = &mut self.grab else { return };
        let Some(layer) = self.list.get_mut(self.at) else { return };
        let (dx, dy) = (x - grab.from.0, y - grab.from.1);
        grab.moved |= dx.abs().max(dy.abs()) >= CLICK;
        if !grab.moved {
            return;
        }
        let (l, t, w, h) = grab.rect;
        let Some(corner) = grab.corner else {
            (layer.x, layer.y) = (l + w / 2.0 + dx, t + h / 2.0 + dy);
            // What the edge holds back is not kept, or the way back would begin with a dead stretch.
            let (l, t, w, h) = layer.rect();
            (layer.x, layer.y) = (l + w / 2.0, t + h / 2.0);
            return;
        };
        // The corner across stays where it is; the mouse counts along the diagonal, so the shape stays.
        // (All of it as if the picture were not turned.)
        let ((sx, sy), turn) = (side_of(corner), layer.turn());
        let (dx, dy) = turn.unspin(dx, dy);
        let k = 1.0 + (dx * sx * w + dy * sy * h) / (w * w + h * h).max(1.0);
        layer.size = (grab.size * k).clamp(grab.size.min(SIZE_MIN as f32), SIZE_MAX as f32);
        let k = layer.size / grab.size;
        let (dx, dy) = turn.spin(sx * w * (k - 1.0) / 2.0, sy * h * (k - 1.0) / 2.0);
        (layer.x, layer.y) = (l + w / 2.0 + dx, t + h / 2.0 + dy);
    }

    /// The mouse button is up. True when a drag or a click ended.
    pub fn up(&mut self) -> bool {
        let Some(grab) = self.grab.take() else { return false };
        // A plain click on the chosen picture chooses the next one under it.
        if !grab.moved && grab.again && grab.corner.is_none() {
            let stack = self.stack(grab.from.0, grab.from.1);
            if let Some(n) = stack.iter().position(|n| *n == self.at) {
                self.at = stack[(n + 1) % stack.len()];
            }
        }
        true
    }

    /// The frame of the chosen picture with its corner handles, and the note, over everything else.
    pub fn draw_frame(&self, g: &Gfx) {
        if !self.on {
            return;
        }
        if let (Some(layer), Some(corners)) = (self.list.get(self.at), self.corners()) {
            // Light on dark, so that it stands out on every picture.
            if layer.turn().level() {
                let ends = |of: fn(&(f32, f32)) -> f32| (corners.iter().map(of).fold(f32::MAX, f32::min), corners.iter().map(of).fold(f32::MIN, f32::max));
                let ((l, r), (t, b)) = (ends(|c| c.0), ends(|c| c.1));
                let (x, y, w, h) = (l, t, r - l, b - t);
                g.rr_o(x - 2.0, y - 2.0, w + 4.0, h + 4.0, 0.0, 4.0, 0x101010, 0.85);
                g.rr_o(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 0.0, 2.0, 0x30FFA0, 1.0);
            } else {
                let [a, b, d, c] = layer.corners();
                g.poly_o(&[a, b, c, d], 4.0, 0x101010, 0.85);
                g.poly_o(&[a, b, c, d], 2.0, 0x30FFA0, 1.0);
            }
            for (cx, cy) in corners {
                g.rr(cx - CORNER, cy - CORNER, CORNER * 2.0, CORNER * 2.0, 2.0, 0x101010, 1.0);
                g.rr(cx - CORNER + 2.0, cy - CORNER + 2.0, CORNER * 2.0 - 4.0, CORNER * 2.0 - 4.0, 1.0, 0xFFFFFF, 1.0);
            }
        }
        let (x, y, w, h) = NOTE;
        g.rr(x, y, w, h, 8.0, 0x111111, 0.95);
        g.rr_o(x, y, w, h, 8.0, 1.5, 0x30FFA0, 1.0);
        g.text("Moving pictures", x + 14.0, y, 124.0, h, 14.0, BOLD, 0xFFFFFF, LEFT);
        g.text("Drag a picture to move it, a corner to resize it. The controls wait. Esc or Done ends it.", x + 140.0, y, 494.0, h, 12.0, 0, 0xD8D8D8, LEFT);
        let (x, y, w, h) = DONE;
        g.rr(x, y, w, h, 6.0, 0x1F3A2E, 1.0);
        g.rr_o(x, y, w, h, 6.0, 1.2, GREEN, 1.0);
        g.text("Done", x, y, w, h, 13.0, BOLD, 0xFFFFFF, CENTER);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two pictures of 200x100, each 616 x 308 on the deck.
    fn two() -> Layers {
        let mut all = Layers::default();
        assert!(all.add(r"C:\a.png".into()) && all.add(r"C:\b.png".into()));
        for l in &mut all.list {
            l.shape.set((200.0, 100.0));
            (l.x, l.y) = (800.0, 400.0);
        }
        all.on = true;
        all
    }

    #[test]
    fn the_file_keeps_everything() {
        let mut all = two();
        all.list[0].x = -12.34;
        all.list[0].size = 33.333;
        all.list[1].opacity = 7;
        all.list[1].shown = false;
        all.list[1].bright = 45;
        all.list[1].set_offset(Some(-25), None);
        assert_eq!(all.list[1].offset().0, -25);
        for (n, k, value) in [(0, treat::CUT1, 35), (0, treat::KEY1, 0xFF_FFFF), (1, treat::CUT1, 100), (1, treat::KEY2, 0xFF_FFFE), (1, treat::CONTRAST, -40), (1, treat::BLUR, 77), (0, treat::TURN, -180), (0, treat::UPEND, 1), (1, treat::TURN, 33)] {
            all.list[n].treat.set(k, value);
        }
        all.list[1].crop = Crop::new(0.1, 0.2, 0.5, 0.75);
        let text = all.text();
        let again = Layers::parse(&text);
        assert_eq!(again.text(), text);
        assert!(!again.on && again.list.len() == 2 && !again.list[1].shown && again.list[1].opacity == 7);
        assert!(again.list.iter().zip(&all.list).all(|(a, b)| a.treat == b.treat && a.crop.text() == b.crop.text()));
        assert_eq!((again.list[0].bright, again.list[1].bright, again.list[1].offset().0), (100, 45, -25));
        // A file of an older version: nothing is cut.
        assert_eq!(Layers::parse(r"C:\a.png*800*400*40*100*1").list[0].treat, Treat::default());
    }

    #[test]
    fn bad_values_are_put_right() {
        let all = Layers::parse(r"C:\a.png*x*NaN*9999*900*7| |*1*2|C:\b.png");
        assert_eq!(all.list.len(), 2);
        let a = &all.list[0];
        assert!(a.x == W / 2.0 && a.y == H / 2.0 && a.size == SIZE_MAX as f32 && a.opacity == 100 && a.shown);
        assert_eq!(all.list[1].size, SIZE_NEW as f32);
        assert_eq!(Layers::parse(&[r"C:\a.png"; 30].join("|")).list.len(), LIMIT);
        assert!(Layers::parse("").list.is_empty());
    }

    #[test]
    fn cropping_does_not_move_what_is_seen() {
        let mut all = two();
        // Where a point of the picture is on the deck (as fractions of the whole picture).
        let at = |l: &Layer, px: f32, py: f32| {
            let ((x, y, w, h), (cw, ch), (mx, my)) = (l.rect(), l.crop.size(), l.crop.middle());
            let (dx, dy) = l.turn().carry((px - mx) * w / cw, (py - my) * h / ch);
            (x + w / 2.0 + dx, y + h / 2.0 + dy)
        };
        // Nor when it is turned and flipped.
        for (degrees, mirror) in [(90, 0), (0, 1), (-40, 1), (150, 0)] {
            let l = &mut two().list[0];
            l.treat.set(treat::TURN, degrees);
            l.treat.set(treat::MIRROR, mirror);
            let before = at(l, 0.4, 0.3);
            for part in [Crop::new(0.25, 0.1, 0.5, 0.9), Crop::new(0.39, 0.29, 0.42, 0.32), Crop::WHOLE] {
                l.recrop(part);
                let now = at(l, 0.4, 0.3);
                assert!((now.0 - before.0).abs() < 0.05 && (now.1 - before.1).abs() < 0.05, "{degrees} {part:?}: {before:?} {now:?}");
            }
        }
        let before = at(&all.list[1], 0.4, 0.3);
        let whole = (all.list[1].rect(), all.list[1].size);
        let store = Store::default();
        for part in [Crop::new(0.25, 0.1, 0.5, 0.9), Crop::new(0.39, 0.29, 0.42, 0.32), Crop::new(0.3, 0.0, 1.0, 0.5), Crop::WHOLE] {
            all.list[1].recrop(part);
            let now = at(&all.list[1], 0.4, 0.3);
            assert!((now.0 - before.0).abs() < 0.05 && (now.1 - before.1).abs() < 0.05, "{part:?}: {before:?} {now:?}");
        }
        let l = &all.list[1];
        assert!((l.rect().2 - whole.0.2).abs() < 0.05 && (l.size - whole.1).abs() < 0.01);
        // Too large then: as large as may be, and still about where the part was.
        all.list[1].recrop(Crop::new(0.45, 0.45, 0.55, 0.55));
        all.list[1].size = SIZE_MAX as f32;
        all.list[1].recrop(Crop::WHOLE);
        assert_eq!(all.list[1].size, SIZE_MAX as f32);
        assert!((all.list[1].x - 800.0).abs() < 0.5 && (all.list[1].y - 400.0).abs() < 0.5);
        // A file that is not there does no harm, nor does an empty list.
        all.crop(Crop::new(0.1, 0.1, 0.9, 0.9), &store);
        assert!(!all.list[1].crop.whole());
        Layers::default().crop(Crop::WHOLE, &store);
    }

    #[test]
    fn the_file_keeps_the_crop() {
        let mut all = two();
        assert!(!all.text().contains("crop"));
        all.list[0].recrop(Crop::new(0.25, 0.25, 0.3, 0.3));
        let text = all.text();
        let again = Layers::parse(&text);
        assert!(again.text() == text && again.list[1].crop.whole() && again.list[0].size < SIZE_MIN as f32);
        // Wherever it is in the entry, and whatever is in it.
        let odd = Layers::parse(r"C:\a.png*crop:0,0,0.5,0.5*800*400*40*70|C:\b.png*800*400*40*70*1*crop:x,1");
        assert!(odd.list[0].opacity == 70 && odd.list[0].crop == Crop::new(0.0, 0.0, 0.5, 0.5) && odd.list[1].crop.whole());
    }

    #[test]
    fn a_drag_moves_and_the_edge_holds() {
        let mut all = two();
        assert_eq!(all.down(800.0, 400.0), Press::Grabbed);
        all.moved(830.0, 420.0);
        assert_eq!((all.list[1].x, all.list[1].y), (830.0, 420.0));
        all.moved(9000.0, 9000.0);
        let (x, y, ..) = all.list[1].rect();
        assert!((x - (W - REACH)).abs() < 0.1 && (y - (H - REACH)).abs() < 0.1);
        assert!(all.up() && !all.dragging());
        // The corner that is still inside can be taken hold of.
        assert!(matches!(all.under(x + 1.0, y + 1.0), Under::Corner(true)));
    }

    #[test]
    fn a_corner_keeps_the_shape_and_the_corner_across() {
        for corner in 0..4 {
            let mut all = two();
            let before = all.list[1].rect();
            let (cx, cy) = all.corners().unwrap()[corner];
            let across = |r: Rc4| (if corner % 2 == 1 { r.0 } else { r.0 + r.2 }, if corner > 1 { r.1 } else { r.1 + r.3 });
            assert_eq!(all.down(cx, cy), Press::Grabbed);
            all.moved(cx + if corner % 2 == 1 { 100.0 } else { -100.0 }, cy);
            let after = all.list[1].rect();
            assert!((after.2 / after.3 - 2.0).abs() < 0.001 && after.2 > before.2 + 50.0, "{corner}: {after:?}");
            let (a, b) = (across(before), across(after));
            assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01, "{corner}: {a:?} {b:?}");
        }
    }

    #[test]
    fn a_turned_picture_is_held_where_it_is_seen() {
        let mut all = two();
        all.list[0].shown = false;
        all.list[1].treat.set(treat::TURN, 90);
        // Upright now: 308 wide and 616 high.
        assert!(all.under(800.0, 700.0) == Under::Picture && all.under(1000.0, 400.0) == Under::Nothing);
        // The corner that was top left is top right.
        assert_eq!((all.under(954.0, 92.0), all.under(646.0, 92.0)), (Under::Corner(false), Under::Corner(true)));
        all.list[1].treat.set(treat::TURN, 30);
        let (cx, cy) = all.list[1].corners()[1];
        assert!((cx - 1143.7).abs() < 1.0 && (cy - 420.6).abs() < 1.0, "{cx} {cy}");
        // Inside its level frame, but beside the picture.
        assert_eq!(all.under(1080.0, 330.0), Under::Nothing);
    }

    #[test]
    fn a_turned_corner_follows_the_mouse() {
        for degrees in [90, 30, -120] {
            for corner in 0..4 {
                let mut all = two();
                all.list[1].size = 20.0;
                all.list[1].treat.set(treat::TURN, degrees);
                let (before, mid) = (all.list[1].corners(), (800.0, 400.0));
                let (cx, cy) = before[corner];
                assert_eq!(all.down(cx, cy), Press::Grabbed);
                // Straight away from the middle: the corner stays under the mouse.
                let to = (cx + (cx - mid.0) * 0.5, cy + (cy - mid.1) * 0.5);
                all.moved(to.0, to.1);
                let now = all.list[1].corners();
                for (a, b) in [(now[corner], to), (now[3 - corner], before[3 - corner])] {
                    assert!((a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05, "{degrees} {corner}: {a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_turned_picture_stays_in_reach() {
        for degrees in (-180..=180).step_by(15) {
            let mut all = two();
            all.list[1].treat.set(treat::TURN, degrees);
            for (x, y) in [(9000.0, 9000.0), (-9000.0, 9000.0), (9000.0, -9000.0), (9000.0, 300.0)] {
                (all.list[1].x, all.list[1].y) = (x, y);
                let seen = (0..W as i32).step_by(4).any(|x| (0..H as i32).step_by(4).any(|y| all.list[1].holds(x as f32, y as f32)));
                assert!(seen, "{degrees} {x} {y}");
                assert!(all.corners().unwrap().iter().all(|c| (0.0..=W).contains(&c.0) && (0.0..=H).contains(&c.1)));
            }
        }
    }

    #[test]
    fn a_click_goes_on_to_the_picture_below() {
        let mut all = two();
        assert_eq!(all.at, 1);
        all.down(800.0, 400.0);
        all.up();
        assert_eq!(all.at, 0);
        // Hidden pictures are not found.
        all.list[1].shown = false;
        all.down(800.0, 400.0);
        all.up();
        assert_eq!(all.at, 0);
        assert_eq!(all.down(5.0, 700.0), Press::Nothing);
        assert_eq!(all.down(DONE.0 + 5.0, DONE.1 + 5.0), Press::Done);
        assert!(!all.on);
    }

    #[test]
    fn order_and_removing_keep_the_choice() {
        let mut all = two();
        all.step(1, false);
        assert!(all.at == 0 && all.list[0].path.ends_with("b.png"));
        all.step(0, false);
        assert_eq!(all.at, 0);
        all.remove(1);
        assert!(all.at == 0 && all.on);
        all.remove(0);
        assert!(all.list.is_empty() && !all.on);
        all.remove(0);
        all.arrange(true);
        assert!(!all.on);
    }

    #[test]
    fn pictures_shown_alike_share_their_bitmaps() {
        let (shared, all) = (Shared::new(r"C:\a.gif"), two());
        let frames = Arc::new(Frames::blank(200, 100));
        let recipe = |cut: i32| {
            let mut treat = Treat::default();
            treat.set(treat::CUT1, cut);
            Recipe { treat, halved: 0, less: 1, bright: 100 }
        };
        let (a, b) = (&all.list[0].bake, &all.list[1].bake);
        let of = |mine: &RefCell<Rc<Bake>>, cut: i32| {
            let bake = shared.bake_of(mine, &frames, &recipe(cut));
            bake.pretend(&shared.path, &frames, recipe(cut));
            bake
        };
        assert!(Rc::ptr_eq(&of(a, 0), &of(b, 0)));
        // One of them is changed: the other keeps its own.
        let (first, second) = (of(a, 20), of(b, 0));
        assert!(!Rc::ptr_eq(&first, &second) && second.is_for(&shared.path, &frames, &recipe(0)));
        drop((first, second));
        // Changed again it goes on with those it has, and the other one can follow.
        let before = Rc::as_ptr(&a.borrow());
        assert!(Rc::as_ptr(&of(a, 30)) == before && Rc::ptr_eq(&of(b, 30), &a.borrow()));
        assert_eq!(shared.bakes.borrow().iter().filter(|bake| bake.strong_count() > 0).count(), 1);
    }

    #[test]
    fn large_pictures_are_halved_not_below_their_place() {
        assert_eq!(halvings(4000, 3000, 500.0), 3);
        assert_eq!(halvings(4000, 3000, 501.0), 2);
        assert_eq!(halvings(100, 100, 500.0), 0);
        assert_eq!(halvings(4000, 1, 5.0), 0);
    }
}
