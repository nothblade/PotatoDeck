//! Free pictures: pictures of the user's that lie over each other on the background, under every control.
//! Each has a place, a size, an opacity and can be hidden. While "Move pictures" is on, the mouse moves
//! and resizes them on the deck itself, and the controls do not react.
//!
//! Also the store of decoded pictures that the free pictures, the main background and the panels share: a
//! file is read once, however many of them show it.

use std::cell::{Cell, Ref, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

use crate::crop::Crop;
use crate::draw::{Gfx, BOLD, CENTER, LEFT};
use crate::layout::{GREEN, H, W};
use crate::theme::{bitmap_of, copy_of, cut_background, fetch, now_ms, tell_news, zeroed, Decoding, Frames, Got, Trouble};

/// So many free pictures at most.
pub const LIMIT: usize = 10;
/// Size in percent: at 100 the whole picture just fits into the window.
pub const SIZE_MIN: i32 = 5;
pub const SIZE_MAX: i32 = 300;
pub const SIZE_NEW: i32 = 40;
/// A small part cut out of a small picture may be smaller than what the slider gives.
const SIZE_LEAST: f32 = 0.5;
/// How much "Remove background" cuts when a background colour is chosen while it is off.
pub const CUT_NEW: i32 = 20;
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

/// The file name of a path.
pub fn name_of(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// How a picture's background is removed: 0 (not) to 100, and its colour (0xRRGGBB, or -1 = the colour of the
/// picture's top left corner). See `theme::cut_background`.
pub type Cut = (i32, i32);

/// A picture file, decoded once, with its bitmaps for the current render target.
pub struct Shared {
    path: String,
    frames: RefCell<Option<Frames>>,
    pending: RefCell<Option<Decoding>>,
    /// Each made when first drawn: the frame, how many times its size was halved, and its background's cut.
    bitmaps: RefCell<HashMap<(usize, u8, Cut), ID2D1Bitmap>>,
    /// The file could not be read: do not try again on every frame.
    failed: Cell<bool>,
    trouble: Cell<Option<Trouble>>,
}

impl Shared {
    fn new(path: &str) -> Shared {
        Shared { path: path.to_string(), frames: RefCell::new(None), pending: RefCell::new(None), bitmaps: RefCell::new(HashMap::new()), failed: Cell::new(false), trouble: Cell::new(None) }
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
                    *self.frames.borrow_mut() = Some(frames);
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
    pub fn frames(&self) -> Option<Ref<'_, Frames>> {
        self.ready()?;
        Ref::filter_map(self.frames.borrow(), |frames| frames.as_ref()).ok()
    }

    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    /// The frame to show now, as a bitmap, and the number that tells its pixels from others (see
    /// `Gfx::picture`). `width`: the pixels it will take on the screen; a much larger picture is halved
    /// until it is near that, as drawing it so much smaller would leave pixels out. None = as it is.
    pub fn bitmap(&self, g: &Gfx, width: Option<f32>, cut: Cut) -> Option<(ID2D1Bitmap, [u64; 2])> {
        self.ready()?;
        let frames = self.frames.borrow();
        let frames = frames.as_ref()?;
        let shown = frames.at(now_ms());
        let source = frames.frames.get(shown)?;
        let halved = width.map_or(0, |width| halvings(frames.w, frames.h, width));
        // Without a cut the colour does not matter.
        let cut = if cut.0 > 0 { cut } else { (0, -1) };
        let id = [source.as_ptr() as u64, halved as u64 | (cut.0 as u64) << 8 | (cut.1 as u32 as u64) << 32];
        let mut bitmaps = self.bitmaps.borrow_mut();
        if let Some(bitmap) = bitmaps.get(&(shown, halved, cut)) {
            return Some((bitmap.clone(), id));
        }
        let made = (0..halved).try_fold((None::<Vec<u8>>, frames.w, frames.h), |(px, w, h), _| {
            let less = half(px.as_deref().unwrap_or(source), w as usize, h as usize)?;
            Some((Some(less), w / 2, h / 2))
        });
        // The background goes after the halving: there is much less to look through then.
        let made = made.and_then(|(px, w, h)| {
            if cut.0 <= 0 {
                return Some((px, w, h));
            }
            let mut px = match px {
                Some(px) => px,
                None => copy_of(source).ok()?,
            };
            cut_background(&mut px, w as usize, h as usize, cut.0, cut.1);
            Some((Some(px), w, h))
        });
        let bitmap = made.and_then(|(px, w, h)| unsafe { bitmap_of(g, w, h, px.as_deref().unwrap_or(source)) }.ok());
        match bitmap {
            Some(bitmap) => {
                bitmaps.insert((shown, halved, cut), bitmap.clone());
                Some((bitmap, id))
            }
            None => {
                self.failed.set(true);
                None
            }
        }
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

/// Premultiplied BGRA pixels at half the width and height: each the mean of four. None without memory.
fn half(px: &[u8], w: usize, h: usize) -> Option<Vec<u8>> {
    let (nw, nh) = (w / 2, h / 2);
    let mut out = zeroed(nw * nh * 4).ok()?;
    for (y, line) in out.chunks_exact_mut((nw * 4).max(1)).enumerate() {
        let above = &px[y * 2 * w * 4..][..w * 4];
        let below = &px[(y * 2 + 1) * w * 4..][..w * 4];
        for ((to, a), b) in line.chunks_exact_mut(4).zip(above.chunks_exact(8)).zip(below.chunks_exact(8)) {
            for c in 0..4 {
                to[c] = ((a[c] as u32 + a[c + 4] as u32 + b[c] as u32 + b[c + 4] as u32 + 2) / 4) as u8;
            }
        }
    }
    Some(out)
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
                p.bitmaps.borrow_mut().clear();
                *p.frames.borrow_mut() = None;
            }
        }
    }

    /// Lets go of the bitmaps of `path`: another cut is wanted.
    pub fn forget(&self, path: &str) {
        for p in self.0.borrow().iter().filter(|p| p.path == path) {
            p.bitmaps.borrow_mut().clear();
        }
    }

    /// Why the picture of `path` is not shown, or not whole. None as well when it was not needed yet.
    pub fn trouble(&self, path: &str) -> Option<Trouble> {
        self.0.borrow().iter().find(|p| p.path == path)?.trouble.get()
    }

    /// The bitmaps belong to a render target that is gone.
    pub fn new_target(&self) {
        for p in self.0.borrow().iter() {
            p.bitmaps.borrow_mut().clear();
            p.failed.set(false);
        }
    }
}

/// One free picture.
#[derive(Clone)]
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
    pub cut: Cut,
    /// The part of it that is shown. Place and size are those of this part.
    pub crop: Crop,
    /// The picture's own width and height, once known.
    shape: Cell<(f32, f32)>,
}

impl Layer {
    fn new(path: String) -> Layer {
        Layer { path, x: W / 2.0, y: H / 2.0, size: SIZE_NEW as f32, opacity: 100, bright: 100, shown: true, cut: (0, -1), crop: Crop::WHOLE, shape: Cell::new((1.0, 1.0)) }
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
        self.x = x + w / 2.0 + (nx - ox) * w / ow * k;
        self.y = y + h / 2.0 + (ny - oy) * h / oh * k;
    }

    /// Where it is drawn: never quite outside the window.
    fn rect(&self) -> Rc4 {
        let (_, _, w, h) = self.crop.of((0.0, 0.0, self.shape.get().0, self.shape.get().1));
        let k = self.fitting() * self.size / 100.0;
        let (w, h) = (w * k, h * k);
        let keep = |at: f32, size: f32, all: f32| {
            let most = size / 2.0 - REACH.min(size / 2.0);
            at.clamp(-most, all + most)
        };
        (keep(self.x, w, W) - w / 2.0, keep(self.y, h, H) - h / 2.0, w, h)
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
        let Some((bitmap, id)) = picture.bitmap(g, Some(w / self.crop.size().0 * g.scale()), self.cut) else { return false };
        let all = unsafe { bitmap.GetSize() };
        let source = self.crop.source(all.width, all.height).map(|[left, top, right, bottom]| D2D_RECT_F { left, top, right, bottom });
        g.picture_lit(&bitmap, id, &D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, self.opacity as f32 / 100.0, self.bright as i32, source.as_ref());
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
    /// A corner of the chosen picture; true: the top left or bottom right one.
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
    /// From the settings file: path*x*y*size*opacity*shown*cut*colour*brightness, separated by |.
    /// A cropped one also has *crop:left,top,right,bottom.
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
            layer.cut = (number(0.0, 0.0, 100.0) as i32, number(-1.0, -1.0, 0xFF_FFFF as f32) as i32);
            layer.bright = number(100.0, 10.0, 150.0) as u8;
            out.list.push(layer);
        }
        out.at = out.list.len().saturating_sub(1);
        out
    }

    pub fn text(&self) -> String {
        let all: Vec<String> = self.list.iter().map(|l| format!("{}*{:.1}*{:.1}*{:.2}*{}*{}*{}*{}*{}", l.path, l.x, l.y, l.size, l.opacity, l.shown as u8, l.cut.0, l.cut.1, l.bright)).collect();
        let cropped = self.list.iter().map(|l| if l.crop.whole() { String::new() } else { format!("*{CROP_TAG}{}", l.crop.text()) });
        all.iter().zip(cropped).map(|(text, crop)| format!("{text}{crop}")).collect::<Vec<_>>().join("|")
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

    /// The part of the chosen picture inside the window: its frame and corner handles are there.
    fn frame(&self) -> Option<Rc4> {
        let (x, y, w, h) = self.list.get(self.at).filter(|l| l.visible())?.rect();
        let m = CORNER + 2.0;
        let (l, t) = (x.max(m), y.max(m));
        Some((l, t, (x + w).min(W - m) - l, (y + h).min(H - m) - t))
    }

    fn corners(&self) -> Option<[(f32, f32); 4]> {
        self.frame().map(|(x, y, w, h)| [(x, y), (x + w, y), (x, y + h), (x + w, y + h)])
    }

    /// The nearest corner handle at the point.
    fn corner(&self, x: f32, y: f32) -> Option<usize> {
        let away = |c: &(f32, f32)| (c.0 - x).abs().max((c.1 - y).abs());
        let corners = self.corners()?;
        (0..4).filter(|n| away(&corners[*n]) <= CORNER_HOLD).min_by(|a, b| away(&corners[*a]).total_cmp(&away(&corners[*b])))
    }

    fn holds(&self, n: usize, x: f32, y: f32) -> bool {
        self.list.get(n).is_some_and(|l| l.visible() && inside(l.rect(), x, y))
    }

    /// The pictures at the point, the topmost first.
    fn stack(&self, x: f32, y: f32) -> Vec<usize> {
        (0..self.list.len()).rev().filter(|n| self.holds(*n, x, y)).collect()
    }

    pub fn under(&self, x: f32, y: f32) -> Under {
        if inside(DONE, x, y) {
            Under::Nothing
        } else if let Some(n) = self.corner(x, y) {
            Under::Corner(n == 0 || n == 3)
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
        let (sx, sy) = (if corner % 2 == 1 { 1.0 } else { -1.0 }, if corner > 1 { 1.0 } else { -1.0 });
        let (ax, ay) = (l + w * (1.0 - sx) / 2.0, t + h * (1.0 - sy) / 2.0);
        let k = 1.0 + (dx * sx * w + dy * sy * h) / (w * w + h * h).max(1.0);
        layer.size = (grab.size * k).clamp(grab.size.min(SIZE_MIN as f32), SIZE_MAX as f32);
        let k = layer.size / grab.size;
        (layer.x, layer.y) = (ax + sx * w * k / 2.0, ay + sy * h * k / 2.0);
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
        if let (Some((x, y, w, h)), Some(corners)) = (self.frame(), self.corners()) {
            // Light on dark, so that it stands out on every picture.
            g.rr_o(x - 2.0, y - 2.0, w + 4.0, h + 4.0, 0.0, 4.0, 0x101010, 0.85);
            g.rr_o(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 0.0, 2.0, 0x30FFA0, 1.0);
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

    /// Two pictures of 200x100, each 658 x 329 on the deck.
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
        (all.list[0].cut, all.list[1].cut) = ((35, 0xFF_FFFF), (100, -1));
        let text = all.text();
        let again = Layers::parse(&text);
        assert_eq!(again.text(), text);
        assert!(!again.on && again.list.len() == 2 && !again.list[1].shown && again.list[1].opacity == 7);
        assert_eq!((again.list[0].cut, again.list[1].cut), ((35, 0xFF_FFFF), (100, -1)));
        assert_eq!((again.list[0].bright, again.list[1].bright, again.list[1].offset().0), (100, 45, -25));
        // A file of an older version: nothing is cut.
        assert_eq!(Layers::parse(r"C:\a.png*800*400*40*100*1").list[0].cut, (0, -1));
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
            (x + w / 2.0 + (px - mx) * w / cw, y + h / 2.0 + (py - my) * h / ch)
        };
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
    fn large_pictures_are_halved_not_below_their_place() {
        assert_eq!(halvings(4000, 3000, 500.0), 3);
        assert_eq!(halvings(4000, 3000, 501.0), 2);
        assert_eq!(halvings(100, 100, 500.0), 0);
        assert_eq!(halvings(4000, 1, 5.0), 0);
        let px: Vec<u8> = (0..3 * 2 * 4).map(|n| n as u8 * 4).collect();
        assert_eq!(half(&px, 3, 2), Some(vec![32, 36, 40, 44]));
    }
}
