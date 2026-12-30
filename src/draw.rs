//! Direct2D drawing: small primitives, then one function per kind of control.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows::core::{w, Interface, Result};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1BitmapRenderTarget, ID2D1Brush, ID2D1Factory, ID2D1PathGeometry, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BRUSH_PROPERTIES, D2D1_COMBINE_MODE_INTERSECT, D2D1_EXTEND_MODE_CLAMP, ID2D1Geometry, ID2D1HwndRenderTarget, ID2D1Layer, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_ALIASED, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MATRIX, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_PIXEL_GEOMETRY_RGB,
    DWRITE_RENDERING_MODE_ALIASED, DWRITE_RENDERING_MODE_GDI_CLASSIC, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::knobs::{self, Inside};
use crate::layout::*;
use crate::turn::{self, Turn};

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
/// Segoe UI Symbol, for the triangle / square / circle glyphs.
pub const SYMBOL: u8 = 4;
pub const SERIF: u8 = 8;
/// Drawn without antialiasing, like the small bitmap captions of the original (Post, bus mode).
pub const PIXEL: u8 = 16;
/// Segoe Script, for the product name in the logo block.
pub const SCRIPT: u8 = 32;
/// ClearType, hinted to the pixel grid like GDI text: what the original uses for the strings it
/// draws at run time (strip names, values, a few labels). Its fixed captions are smooth grayscale,
/// which is the default here.
pub const CT: u8 = 64;

pub const LEFT: u8 = 0;
pub const CENTER: u8 = 1;
pub const RIGHT: u8 = 2;

// Colours sampled from the original window.
pub const BG: u32 = 0x2C3D4D;
pub const HEADER: u32 = 0x36495A;
pub const RING: u32 = 0x495F71;
pub const DIM: u32 = 0x5F7889;
pub const TITLE: u32 = 0x6E8FAF;
pub const METER_ON: u32 = 0x84AFB8;

/// A text laid out and ready, with everything needed to draw it.
struct Line {
    /// See `text_mode`.
    mode: u8,
    m: Matrix3x2,
    x: f32,
    y: f32,
    hex: u32,
    layout: IDWriteTextLayout,
}

/// What a text's layout depends on: the text, font flags, alignment, size, box, and scaling.
type LayoutKey = (String, u8, u8, u32, [u32; 4]);

/// Layouts kept at most; then the store is emptied (values that change leave old ones behind).
const LAYOUTS: usize = 2000;

pub struct Gfx {
    pub t: ID2D1RenderTarget,
    b: ID2D1SolidColorBrush,
    dw: IDWriteFactory,
    fonts: RefCell<HashMap<(u8, u32), IDWriteTextFormat>>,
    factory: Option<ID2D1Factory>,
    /// Text rendering set-ups: ClearType hinted like GDI (the default here), and plain aliased.
    classic: Option<IDWriteRenderingParams>,
    aliased: Option<IDWriteRenderingParams>,
    /// The window's zoom: every drawing is in 1645x770 units and this scales it to the real window size.
    base: Cell<f32>,
    /// A background picture is shown: filled areas in Voicemeeter's dark blue-grey are left out, so the
    /// picture shows through panels and buttons. Outlines, text and lit colours stay.
    see_through: Cell<bool>,
    /// The user's own colours for outlines (buttons, knobs, panels) and for text and numbers.
    /// They replace Voicemeeter's grey-blue tones only: lit colours (green, red, orange) stay.
    tints: Cell<(Option<u32>, Option<u32>)>,
    /// The user's thickness for outlines and lines: 1.0 = as in Voicemeeter.
    thick: Cell<f32>,
    /// The thickness in pixels of the outlines drawn now, where the user gave their place one of its own.
    own_line: Cell<Option<f32>>,
    /// The user's colours for the faders: the fill (None = not filled), and the outline with the knob's
    /// ring and the "Fader Gain" caption (None = as the fill, or the deck's outline tone).
    fader_colour: Cell<(Option<u32>, Option<u32>)>,
    /// The user's colours for the level meters: the lit cells, and the backing (with it the unlit cells
    /// are not drawn). None = Voicemeeter's own.
    meter_colour: Cell<(Option<u32>, Option<u32>)>,
    /// The user's colour for the "Fader Gain" caption (None = as the fader's line), and for a frame
    /// around the level meters (None = Voicemeeter's own: none on the strips, a dim one on the thin ones).
    fader_text: Cell<Option<u32>>,
    meter_frame: Cell<Option<u32>>,
    /// The user's meter style for the input strips: two plain bars in a dark frame, not Voicemeeter's cells.
    meter_bars: Cell<bool>,
    /// For the bars: the colour between the two marks (None = green), the opacity of the frame and
    /// tracks (0 = none drawn), and the brightness of the level's colours in percent.
    meter_look: Cell<(Option<u32>, f32, u32)>,
    /// For the bars: the colour above the 0 dB mark (None = red).
    meter_top: Cell<Option<u32>>,
    /// The user's colour for the handles of the panels: the square of the INTELLIPAN panels at rest, and
    /// the dot and the corner squares of the surround panels (None = Voicemeeter's grey-blue).
    handle: Cell<Option<u32>>,
    /// The handles have a picture of the user's: they are not drawn here, their places (centre x, y and
    /// half size) are noted for the owner to draw the picture at.
    handle_pic: Cell<bool>,
    /// (With each: the panel it must stay inside.)
    handle_spots: RefCell<Vec<(f32, f32, f32, (f32, f32, f32, f32))>>,
    /// The separator lines between the strips and beside the section captions, and the cassette's
    /// transport buttons: the user's colour (None = Voicemeeter's own), and whether they are drawn.
    sep: Cell<(Option<u32>, bool)>,
    /// The separator lines' thickness (1 = as drawn) and opacity (0..1).
    sep_look: Cell<(f32, f32)>,
    /// The surround panels' pieces, shown or not: corner squares, square frame, outer outline.
    surround_look: Cell<[bool; 3]>,
    /// The small arrows of the routing buttons (A1..B3) are drawn.
    arrows: Cell<bool>,
    /// The shape of the faders' knobs, and the look of the small arrows.
    knob_look: Cell<knobs::Look>,
    /// The user's colour for the three small marks above each INTELLIPAN panel (the red ones stay red).
    marks: Cell<Option<u32>>,
    tape_btn: Cell<(Option<u32>, bool)>,
    /// The panels' handles: their size (1.0 = Voicemeeter's) and whether they are drawn.
    handle_look: Cell<(f32, bool)>,
    /// Where the handles were in the last frame (centre and half size), for finding one under the mouse.
    handle_seen: RefCell<Vec<(f32, f32, f32)>>,
    /// The user's colours for what is lit, in place of Voicemeeter's `LIT` colours.
    lit: Cell<[Option<u32>; 9]>,
    /// The transform set now, and how many clips are open.
    now: Cell<Matrix3x2>,
    clips: Cell<u32>,
    layouts: RefCell<HashMap<LayoutKey, IDWriteTextLayout>>,
    /// Text is kept back in `lines` until `texts`: shapes and the kinds of text drawn in turn cost many
    /// times as much as all of one kind together.
    hold: Cell<bool>,
    lines: RefCell<Vec<Line>>,
    /// A see-through target: ClearType and aliased text cannot be drawn on it and stays in `lines`.
    see_through_target: bool,
    /// Nothing is drawn: every drawing call only goes into the number `noted` (see `note`).
    noting: Cell<bool>,
    noted: Cell<u64>,
}

/// A bitmap to draw on, of the window's size, that keeps what was drawn while its `key` stays the same.
pub struct Sheet {
    pub g: Gfx,
    pub key: Cell<Option<(u64, u64)>>,
    target: ID2D1BitmapRenderTarget,
}

impl Sheet {
    /// `solid`: with a background of its own (ClearType needs that), else see-through.
    pub fn new(window: &Gfx, solid: bool) -> Result<Sheet> {
        let alpha: D2D1_ALPHA_MODE = if solid { D2D1_ALPHA_MODE_IGNORE } else { D2D1_ALPHA_MODE_PREMULTIPLIED };
        let format = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: alpha };
        let target = unsafe { window.t.CreateCompatibleRenderTarget(None, None, Some(&format), D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE)? };
        let mut g = Gfx::new(&target, window.dw.clone())?;
        g.see_through_target = !solid;
        g.hold.set(true);
        Ok(Sheet { g, key: Cell::new(None), target })
    }

    /// Draws the sheet anew with `body`.
    pub unsafe fn draw(&self, key: (u64, u64), body: impl FnOnce(&Gfx)) -> Result<()> {
        self.key.set(None);
        self.g.lines.borrow_mut().clear();
        self.g.t.BeginDraw();
        self.g.t.Clear(self.g.see_through_target.then_some(&D2D1_COLOR_F::default() as *const _).or(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 })));
        body(&self.g);
        self.g.texts();
        self.g.t.EndDraw(None, None)?;
        self.key.set(Some(key));
        Ok(())
    }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

impl Gfx {
    pub fn new(t: &impl Interface, dw: IDWriteFactory) -> Result<Gfx> {
        let t: ID2D1RenderTarget = t.cast()?;
        let b = unsafe { t.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, None)? };
        // Three text set-ups, picked per call by the PIXEL and CT flags (see `text_mode`).
        let factory = unsafe { t.GetFactory().ok() };
        let classic = unsafe { dw.CreateCustomRenderingParams(1.8, 0.5, 1.0, DWRITE_PIXEL_GEOMETRY_RGB, DWRITE_RENDERING_MODE_GDI_CLASSIC).ok() };
        let aliased = unsafe { dw.CreateCustomRenderingParams(1.8, 0.0, 0.0, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_RENDERING_MODE_ALIASED).ok() };
        let g = Gfx { t, b, dw, fonts: RefCell::new(HashMap::new()), factory, classic, aliased, base: Cell::new(1.0), see_through: Cell::new(false), tints: Cell::new((None, None)), thick: Cell::new(1.0), own_line: Cell::new(None), fader_colour: Cell::new((None, None)), meter_colour: Cell::new((None, None)), fader_text: Cell::new(None), meter_frame: Cell::new(None), meter_bars: Cell::new(false), meter_look: Cell::new((None, 1.0, 100)), meter_top: Cell::new(None), handle: Cell::new(None), handle_pic: Cell::new(false), handle_spots: RefCell::new(Vec::new()), sep: Cell::new((None, true)), tape_btn: Cell::new((None, true)), handle_look: Cell::new((1.0, true)), handle_seen: RefCell::new(Vec::new()), lit: Cell::new([None; 9]), sep_look: Cell::new((1.0, 1.0)), surround_look: Cell::new([true; 3]), arrows: Cell::new(true), knob_look: Cell::new(knobs::Look::default()), marks: Cell::new(None), now: Cell::new(Matrix3x2::identity()), clips: Cell::new(0), layouts: RefCell::new(HashMap::new()), hold: Cell::new(false), lines: RefCell::new(Vec::new()), see_through_target: false, noting: Cell::new(false), noted: Cell::new(0) };
        g.text_mode(2);
        Ok(g)
    }

    /// The window has a new size (the target is a window's).
    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        unsafe { self.t.cast::<ID2D1HwndRenderTarget>()?.Resize(&D2D_SIZE_U { width, height }) }
    }

    /// Runs `body` without drawing anything, and gives a number made from every drawing call in it. The
    /// same number as last time means the same picture. It costs a small part of the drawing itself.
    pub fn note(&self, body: impl FnOnce()) -> u64 {
        self.noted.set(0);
        self.noting.set(true);
        body();
        self.noting.set(false);
        self.noted.get()
    }

    fn mix(&self, n: u64) {
        self.noted.set((self.noted.get().rotate_left(23) ^ n).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    }

    /// While noting: takes the call in, and true (the caller then draws nothing).
    fn noted(&self, call: u8, numbers: &[f32]) -> bool {
        if self.noting.get() {
            self.mix(call as u64);
            for n in numbers {
                self.mix(n.to_bits() as u64);
            }
        }
        self.noting.get()
    }

    /// Sets a transform on top of the window's zoom.
    fn xf(&self, m: Matrix3x2) {
        let s = self.base.get();
        self.put(Matrix3x2 { M11: m.M11 * s, M12: m.M12 * s, M21: m.M21 * s, M22: m.M22 * s, M31: m.M31 * s, M32: m.M32 * s });
    }

    fn put(&self, m: Matrix3x2) {
        self.now.set(m);
        if !self.noted(1, &[m.M11, m.M12, m.M21, m.M22, m.M31, m.M32]) {
            unsafe { self.t.SetTransform(&m) };
        }
    }

    /// Call after BeginDraw: s = window width / 1645.
    pub fn zoom(&self, s: f32) {
        self.base.set(s);
        self.xf(Matrix3x2::identity());
    }

    /// Pixels of the target to one unit.
    pub fn scale(&self) -> f32 {
        self.base.get()
    }

    /// 0 = ClearType hinted like GDI, 1 = aliased, 2 = grayscale (the default).
    /// The antialias mode and the rendering mode must agree, or Direct2D fails the whole frame.
    fn text_mode(&self, mode: u8) {
        unsafe {
            match mode {
                1 => {
                    self.t.SetTextRenderingParams(self.aliased.as_ref());
                    self.t.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_ALIASED);
                }
                2 => {
                    self.t.SetTextRenderingParams(None);
                    self.t.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                }
                _ => {
                    self.t.SetTextRenderingParams(self.classic.as_ref());
                    self.t.SetTextAntialiasMode(if self.classic.is_some() { D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE } else { D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE });
                }
            }
        }
    }

    pub fn lit(&self, colours: [Option<u32>; 9]) {
        self.lit.set(colours);
    }

    fn col(&self, hex: u32, a: f32) {
        // A lit colour the user replaced.
        let hex = match LIT.iter().position(|c| *c == hex) {
            Some(n) => self.lit.get()[n].unwrap_or(hex),
            None => hex,
        };
        if self.noting.get() {
            self.mix((hex as u64) << 32 | a.to_bits() as u64);
            return;
        }
        let c = D2D1_COLOR_F { r: (hex >> 16 & 255) as f32 / 255.0, g: (hex >> 8 & 255) as f32 / 255.0, b: (hex & 255) as f32 / 255.0, a };
        unsafe { self.b.SetColor(&c) };
    }

    pub fn thickness(&self, factor: f32) {
        self.thick.set(factor);
        self.own_line.set(None);
    }

    /// The outlines drawn next are those of place `n` (see `Look::widths`), or of none with a thickness of its own.
    pub fn place(&self, n: Option<usize>) {
        self.own_line.set(n.and_then(|n| self.place_line(n)));
    }

    /// The user's thickness for the outlines of place `n`, in pixels.
    pub fn place_line(&self, n: usize) -> Option<f32> {
        Some(self.knob_look.get().widths[n]).filter(|w| *w > 0).map(|w| w as f32 / 10.0)
    }

    /// How thick an outline is that Voicemeeter draws `sw` thick.
    fn wide(&self, sw: f32) -> f32 {
        self.own_line.get().unwrap_or(sw * self.thick.get())
    }

    pub fn meter_bars(&self, on: bool) {
        self.meter_bars.set(on);
    }

    /// A handle is at the point (with a little room around it).
    pub fn handle_near(&self, x: f32, y: f32) -> bool {
        self.handle_seen.borrow().iter().any(|(cx, cy, half)| (x - cx).abs() <= half + 3.0 && (y - cy).abs() <= half + 3.0)
    }

    pub fn handle_look(&self, size: f32, shown: bool) {
        self.handle_look.set((size, shown));
    }

    pub fn sep(&self, colour: Option<u32>, shown: bool) {
        self.sep.set((colour, shown));
    }

    pub fn marks(&self, colour: Option<u32>) {
        self.marks.set(colour);
    }

    pub fn arrows(&self, shown: bool) {
        self.arrows.set(shown);
    }

    pub fn set_knob_look(&self, look: knobs::Look) {
        self.knob_look.set(look);
    }

    pub fn knob_look(&self) -> knobs::Look {
        self.knob_look.get()
    }

    /// The user's thickness for lines, 1.0 = Voicemeeter's.
    pub fn line_factor(&self) -> f32 {
        self.wide(1.0)
    }

    /// What `body` draws keeps its own colours: none of the user's tints and lit colours takes their place,
    /// and no filled area is left out over a picture.
    pub fn own(&self, body: impl FnOnce()) {
        let (tints, lit, was) = (self.tints.replace((None, None)), self.lit.replace([None; 9]), self.see_through.replace(false));
        body();
        self.see_through.set(was);
        self.lit.set(lit);
        self.tints.set(tints);
    }

    /// Draws in the user's colour as it is, or else in Voicemeeter's.
    pub fn in_own(&self, own: Option<u32>, usual: u32, draw: impl FnOnce(u32)) {
        match own {
            Some(c) => self.own(|| draw(c)),
            None => draw(usual),
        }
    }

    /// Draws a line of the faders: in the user's colour for them as it is, or else in the outlines' tone.
    pub fn in_fader(&self, draw: impl FnOnce(u32)) {
        let (fill, line) = self.fader_colour.get();
        self.in_own(line.or(fill), DIM, draw);
    }

    /// Fills the inside of a control with the user's colour. False when they chose none.
    pub fn inside(&self, kind: knobs::Inside, fill: impl FnOnce(u32)) -> bool {
        let own = self.knob_look.get().fills[kind as usize];
        if let Some(hex) = own {
            self.own(|| fill(hex));
        }
        own.is_some()
    }

    pub fn surround_look(&self, parts: [bool; 3]) {
        self.surround_look.set(parts);
    }

    pub fn sep_look(&self, thick: f32, alpha: f32) {
        self.sep_look.set((thick, alpha));
    }

    pub fn tape_btn(&self, colour: Option<u32>, shown: bool) {
        self.tape_btn.set((colour, shown));
    }

    /// A separator line: left out when the user hid them, in their colour when they chose one.
    pub fn sep_line(&self, x: f32, y: f32, w: f32, h: f32, hex: u32) {
        let (own, shown) = self.sep.get();
        let (thick, alpha) = self.sep_look.get();
        if !shown || alpha <= 0.0 {
            return;
        }
        // Thicker or thinner around its middle, along its short side.
        let (x, y, w, h) = if w < h { (x + w / 2.0 - w * thick / 2.0, y, w * thick, h) } else { (x, y + h / 2.0 - h * thick / 2.0, w, h * thick) };
        match own {
            Some(c) => {
                let (tints, was) = (self.tints.get(), self.see_through.get());
                self.tints.set((None, None));
                self.see_through.set(false);
                self.fill(x, y, w, h, c, alpha);
                self.see_through.set(was);
                self.tints.set(tints);
            }
            None => self.fill(x, y, w, h, hex, alpha),
        }
    }

    /// Starts a frame: whether the handles are a picture. Forgets the places noted in the last frame.
    pub fn handle_pic(&self, on: bool) {
        self.handle_pic.set(on);
        self.handle_spots.borrow_mut().clear();
        self.handle_seen.borrow_mut().clear();
    }

    /// The handles' places noted in this frame.
    pub fn handle_spots(&self) -> Vec<(f32, f32, f32, (f32, f32, f32, f32))> {
        std::mem::take(&mut *self.handle_spots.borrow_mut())
    }

    pub fn handle(&self, colour: Option<u32>) {
        self.handle.set(colour);
    }

    pub fn meter_top(&self, top: Option<u32>) {
        self.meter_top.set(top);
    }

    pub fn meter_look(&self, mid: Option<u32>, opacity: u8, bright: u8) {
        self.meter_look.set((mid, opacity.min(100) as f32 / 100.0, bright as u32));
    }

    /// A colour of a meter's level in the brightness the user set.
    fn meter_shade(&self, c: u32) -> u32 {
        shade(c, self.meter_look.get().2)
    }

    /// The lit cells of Voicemeeter's own meters: above 0 dB, from there to the lower mark, below it. The
    /// middle ones look like the low ones until the user gives them a colour. `plain`: without any colour.
    fn cell_colours(&self, plain: u32) -> [u32; 3] {
        let low = self.meter_colour.get().0.unwrap_or(plain);
        [self.meter_top.get().unwrap_or(RED ^ 1), self.meter_look.get().0.unwrap_or(low), low].map(|c| self.meter_shade(c))
    }

    /// The level of one bar: the user's lit colour up to the lower mark, the middle colour (green) from
    /// there to the 0 dB mark, red above. `y` = top of the level; all in the brightness the user set.
    fn bar_level(&self, x: f32, w: f32, y: f32, zero: f32, mid: f32, bottom: f32) {
        if y >= bottom {
            return;
        }
        let own_mid = self.meter_look.get().0;
        let shade = |c: u32| self.meter_shade(c);
        let low = y.max(mid);
        self.fill(x, low, w, bottom - low, shade(self.meter_colour.get().0.unwrap_or(METER_ON)), 1.0);
        if y < mid {
            let from = y.max(zero);
            self.fill(x, from, w, mid - from, shade(own_mid.unwrap_or(GREEN ^ 1)), 1.0);
        }
        if y < zero {
            self.fill(x, y, w, zero - y, shade(self.meter_top.get().unwrap_or(RED ^ 1)), 1.0);
        }
    }

    pub fn more_colours(&self, fader_text: Option<u32>, meter_frame: Option<u32>) {
        self.fader_text.set(fader_text);
        self.meter_frame.set(meter_frame);
    }

    /// An outline in a colour of the user's: not changed by the outline tint or the line thickness.
    fn rr_o_own(&self, x: f32, y: f32, w: f32, h: f32, r: f32, hex: u32) {
        let (tints, thick, own) = (self.tints.get(), self.thick.get(), self.own_line.take());
        self.tints.set((None, None));
        self.thick.set(1.0);
        self.rr_o(x, y, w, h, r, 1.0, hex, 1.0);
        self.tints.set(tints);
        self.thick.set(thick);
        self.own_line.set(own);
    }

    pub fn meter_colour(&self, lit: Option<u32>, back: Option<u32>) {
        self.meter_colour.set((lit, back));
    }

    /// A filled rounded rectangle in a colour of the user's: drawn also over a picture.
    fn rr_own(&self, x: f32, y: f32, w: f32, h: f32, r: f32, hex: u32, a: f32) {
        let was = self.see_through.get();
        self.see_through.set(false);
        self.rr(x, y, w, h, r, hex, a);
        self.see_through.set(was);
    }

    pub fn fader_colour(&self, fill: Option<u32>, line: Option<u32>) {
        self.fader_colour.set((fill, line));
    }

    /// The user's text colour if they set one, for a text that is not in one of the neutral tones.
    pub fn own_text(&self, hex: u32) -> u32 {
        self.tints.get().1.unwrap_or(hex)
    }

    pub fn tints(&self, outlines: Option<u32>, text: Option<u32>) {
        self.tints.set((outlines, text));
    }

    /// One of Voicemeeter's grey, grey-blue or white tones (not a lit colour, not black).
    fn neutral(hex: u32) -> bool {
        let (r, g, b) = ((hex >> 16 & 255) as i32, (hex >> 8 & 255) as i32, (hex & 255) as i32);
        let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
        hi >= 0x40 && hi - lo < 0x50 && b + 8 >= r
    }

    fn stroke(&self, hex: u32) -> u32 {
        match self.tints.get().0 {
            Some(own) if Self::neutral(hex) => own,
            _ => hex,
        }
    }

    fn ink(&self, hex: u32) -> u32 {
        match self.tints.get().1 {
            Some(own) if Self::neutral(hex) => own,
            _ => hex,
        }
    }

    /// The colour a text of the colour `hex` really gets.
    pub fn shown(&self, hex: u32) -> u32 {
        let own = LIT.iter().position(|c| *c == hex).and_then(|n| self.lit.get()[n]);
        own.unwrap_or_else(|| self.ink(hex))
    }

    /// A background picture is shown.
    pub fn pictured(&self) -> bool {
        self.see_through.get()
    }

    /// Returns what it was before.
    pub fn see_through(&self, on: bool) -> bool {
        self.see_through.replace(on)
    }

    /// Sets the colour for a filled area. False when the area is to be left out.
    fn area(&self, hex: u32, a: f32) -> bool {
        if self.see_through.get() {
            let (r, g, b) = ((hex >> 16 & 255) as i32, (hex >> 8 & 255) as i32, (hex & 255) as i32);
            // Voicemeeter's panel colours: dark, and bluer than they are red.
            // Also the near-black backing of the meters and their unlit cells, and the fader knob's disc.
            let hi = r.max(g).max(b);
            if (hi < 0x80 && b - r >= 8) || hi < 0x30 {
                return false;
            }
        }
        self.col(hex, a);
        true
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, hex: u32, a: f32) {
        if !self.area(hex, a) {
            return;
        }
        if self.noted(2, &[x, y, w, h]) {
            return;
        }
        unsafe { self.t.FillRectangle(&rect(x, y, w, h), &self.b) };
    }

    pub fn rr(&self, x: f32, y: f32, w: f32, h: f32, r: f32, hex: u32, a: f32) {
        if !self.area(hex, a) {
            return;
        }
        if self.noted(3, &[x, y, w, h, r]) {
            return;
        }
        unsafe { self.t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: r, radiusY: r }, &self.b) };
    }

    /// Outline of a rounded rectangle, kept on pixel centres so thin strokes stay sharp.
    pub fn rr_o(&self, x: f32, y: f32, w: f32, h: f32, r: f32, sw: f32, hex: u32, a: f32) {
        self.col(self.stroke(hex), a);
        if self.noted(4, &[x, y, w, h, r, self.wide(sw)]) {
            return;
        }
        let rc = rect(x + 0.5, y + 0.5, w - 1.0, h - 1.0);
        unsafe { self.t.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rc, radiusX: r, radiusY: r }, &self.b, self.wide(sw), None) };
    }

    pub fn circ(&self, cx: f32, cy: f32, r: f32, hex: u32, a: f32) {
        if !self.area(hex, a) {
            return;
        }
        if self.noted(5, &[cx, cy, r]) {
            return;
        }
        unsafe { self.t.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: r, radiusY: r }, &self.b) };
    }

    pub fn ellipse_o(&self, cx: f32, cy: f32, rx: f32, ry: f32, sw: f32, hex: u32, a: f32) {
        self.col(self.stroke(hex), a);
        if self.noted(6, &[cx, cy, rx, ry, self.wide(sw)]) {
            return;
        }
        unsafe { self.t.DrawEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rx, radiusY: ry }, &self.b, self.wide(sw), None) };
    }

    /// A line of a sign or mark. It follows only the thickness for all lines.
    pub fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, sw: f32, hex: u32, a: f32) {
        self.stroked(x1, y1, x2, y2, sw * self.thick.get(), hex, a);
    }

    /// A line as thick as the outlines of its place.
    pub fn line_o(&self, x1: f32, y1: f32, x2: f32, y2: f32, sw: f32, hex: u32, a: f32) {
        self.stroked(x1, y1, x2, y2, self.wide(sw), hex, a);
    }

    #[allow(clippy::too_many_arguments)]
    fn stroked(&self, x1: f32, y1: f32, x2: f32, y2: f32, sw: f32, hex: u32, a: f32) {
        self.col(self.stroke(hex), a);
        if self.noted(7, &[x1, y1, x2, y2, sw]) {
            return;
        }
        unsafe { self.t.DrawLine(D2D_POINT_2F { x: x1, y: y1 }, D2D_POINT_2F { x: x2, y: y2 }, &self.b, sw, None) };
    }

    pub fn clip(&self, x: f32, y: f32, w: f32, h: f32) {
        if self.noted(8, &[x, y, w, h]) {
            return;
        }
        self.clips.set(self.clips.get() + 1);
        unsafe { self.t.PushAxisAlignedClip(&rect(x, y, w, h), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }

    pub fn unclip(&self) {
        if self.noted(9, &[]) {
            return;
        }
        self.clips.set(self.clips.get() - 1);
        unsafe { self.t.PopAxisAlignedClip() };
    }

    /// Clips to a rounded rectangle. True when it did: then end it with `unclip_round`.
    pub fn clip_round(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> bool {
        let Some(factory) = &self.factory else { return false };
        if self.noted(10, &[x, y, w, h, r]) {
            return true;
        }
        unsafe {
            let shape = D2D1_ROUNDED_RECT { rect: rect(x, y, w, h), radiusX: r, radiusY: r };
            let Ok(geo) = factory.CreateRoundedRectangleGeometry(&shape) else { return false };
            let Ok(mask) = geo.cast::<ID2D1Geometry>() else { return false };
            let mut params = D2D1_LAYER_PARAMETERS {
                contentBounds: rect(x, y, w, h),
                geometricMask: std::mem::ManuallyDrop::new(Some(mask)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.t.PushLayer(&params, None::<&ID2D1Layer>);
            std::mem::ManuallyDrop::drop(&mut params.geometricMask);
        }
        true
    }

    pub fn unclip_round(&self) {
        if self.noted(11, &[]) {
            return;
        }
        unsafe { self.t.PopLayer() };
    }

    /// A picture, or its part `source`, drawn into `dest`. `id`: tells its pixels from those of another
    /// picture that got the same place in memory.
    pub fn picture(&self, bitmap: &ID2D1Bitmap, id: [u64; 2], dest: &D2D_RECT_F, alpha: f32, source: Option<&D2D_RECT_F>) {
        let from = source.copied().unwrap_or_default();
        if self.noted(12, &[dest.left, dest.top, dest.right, dest.bottom, alpha, from.left, from.top, from.right, from.bottom]) {
            for n in [bitmap.as_raw() as u64, id[0], id[1]] {
                self.mix(n);
            }
            return;
        }
        unsafe { self.t.DrawBitmap(bitmap, Some(dest), alpha, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, source.map(|r| r as *const _)) };
    }

    /// The same in the picture's own brightness (percent): a black or a white veil over it, only where the
    /// picture is, and as strong as the picture is solid.
    #[allow(clippy::too_many_arguments)]
    pub fn picture_lit(&self, bitmap: &ID2D1Bitmap, id: [u64; 2], dest: &D2D_RECT_F, alpha: f32, bright: i32, source: Option<&D2D_RECT_F>) {
        self.picture(bitmap, id, dest, alpha, source);
        if bright == 100 {
            return;
        }
        let (hex, veil) = if bright < 100 { (0x000000, 100 - bright) } else { (0xFFFFFF, bright - 100) };
        let veil = veil as f32 / 100.0 * alpha;
        self.col(hex, veil);
        let from = source.copied().unwrap_or_default();
        if self.noted(22, &[dest.left, dest.top, dest.right, dest.bottom, veil, from.left, from.top, from.right, from.bottom]) {
            for n in [bitmap.as_raw() as u64, id[0], id[1]] {
                self.mix(n);
            }
            return;
        }
        unsafe {
            // Windows only takes a picture as a mask with this switched off.
            let was = self.t.GetAntialiasMode();
            self.t.SetAntialiasMode(windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
            self.t.FillOpacityMask(bitmap, &self.b, windows::Win32::Graphics::Direct2D::D2D1_OPACITY_MASK_CONTENT_GRAPHICS, Some(dest), source.map(|r| r as *const _));
            self.t.SetAntialiasMode(was);
        }
    }

    /// The same for a picture that is turned or flipped about the middle of `dest`.
    #[allow(clippy::too_many_arguments)]
    pub fn picture_turned(&self, bitmap: &ID2D1Bitmap, id: [u64; 2], dest: &D2D_RECT_F, alpha: f32, bright: i32, source: Option<&D2D_RECT_F>, turn: &Turn) {
        if turn.none() {
            return self.picture_lit(bitmap, id, dest, alpha, bright, source);
        }
        let was = self.now.get();
        self.put(turn::after(&turn.about((dest.left + dest.right) / 2.0, (dest.top + dest.bottom) / 2.0), &was));
        // The veil has hard edges, which would be jagged on a slant: a pixel more all round, and then both are cut.
        let cut = bright != 100 && !turn.level() && self.clip_round(dest.left, dest.top, dest.right - dest.left, dest.bottom - dest.top, 0.0);
        let more = if cut { 1.0 / self.scale().max(0.01) } else { 0.0 };
        self.picture_lit(bitmap, id, &D2D_RECT_F { left: dest.left - more, top: dest.top - more, right: dest.right + more, bottom: dest.bottom + more }, alpha, bright, source);
        if cut {
            self.unclip_round();
        }
        self.put(was);
    }

    /// The edge around the bars of the level meters: its colour (`plain` = when the user set none) in its
    /// own brightness, and how solid it is (0 = hidden).
    fn meter_edge(&self, plain: u32) -> (u32, f32) {
        let look = self.knob_look();
        let [solid, bright] = look.edge_look;
        (shade(look.meter_edge.unwrap_or(plain), bright as u32), if look.meter_edged { solid as f32 / 100.0 } else { 0.0 })
    }

    /// The user changed that edge: it is no longer one with the meter's background.
    fn meter_edge_own(&self) -> bool {
        let look = self.knob_look();
        look.meter_edge.is_some() || !look.meter_edged || look.edge_look[1] != 100 || (look.edge_look[0] as f32 / 100.0 - self.meter_look.get().1).abs() > 0.001
    }

    /// A shape of the faders' knobs, filled.
    pub fn shape(&self, o: &knobs::Outline, hex: u32, a: f32) {
        match (o.shape, o.corners()) {
            (_, Some(corners)) => self.poly(&corners, hex, a),
            (knobs::Shape::Circle, _) => self.circ(o.cx, o.cy, o.hw, hex, a),
            _ => self.rr(o.cx - o.hw, o.cy - o.hh, o.hw * 2.0, o.hh * 2.0, o.round, hex, a),
        }
    }

    /// The outline of a shape made of straight lines.
    pub fn poly_o(&self, corners: &[(f32, f32)], sw: f32, hex: u32, a: f32) {
        self.col(self.stroke(hex), a);
        let sw = self.wide(sw);
        if self.noting.get() {
            self.noted(20, &[sw]);
            for p in corners {
                self.noted(20, &[p.0, p.1]);
            }
            return;
        }
        if let Some(path) = self.path(corners) {
            unsafe { self.t.DrawGeometry(&path, &self.b, sw, None) };
        }
    }

    /// The same as a line around it, `sw` wide, half of it to each side.
    pub fn shape_o(&self, o: &knobs::Outline, sw: f32, hex: u32, a: f32) {
        match (o.shape, o.corners()) {
            (_, Some(corners)) => self.poly_o(&corners, sw, hex, a),
            (knobs::Shape::Circle, _) => self.ellipse_o(o.cx, o.cy, o.hw, o.hh, sw, hex, a),
            // `rr_o` draws half a unit inside the place it is given.
            _ => self.rr_o(o.cx - o.hw - 0.5, o.cy - o.hh - 0.5, o.hw * 2.0 + 1.0, o.hh * 2.0 + 1.0, o.round, sw, hex, a),
        }
    }

    /// A picture placed at `dest`, but only what of it lies inside the shape. The shape is painted with the
    /// picture as its brush: that costs no layer, however many knobs show it.
    pub fn picture_in(&self, o: &knobs::Outline, bitmap: &ID2D1Bitmap, id: [u64; 2], dest: &D2D_RECT_F, alpha: f32, turn: &Turn) {
        let (mx, my) = ((dest.left + dest.right) / 2.0, (dest.top + dest.bottom) / 2.0);
        let about = turn.about(mx, my);
        if self.noting.get() && !turn.none() {
            self.noted(23, &[about.M11, about.M12, about.M21, about.M22]);
        }
        if self.noted(21, &[o.shape as usize as f32, o.cx, o.cy, o.hw, o.hh, o.round, dest.left, dest.top, dest.right, dest.bottom, alpha]) {
            for n in [bitmap.as_raw() as u64, id[0], id[1]] {
                self.mix(n);
            }
            return;
        }
        unsafe {
            let size = bitmap.GetSize();
            let place = Matrix3x2 { M11: (dest.right - dest.left) / size.width, M12: 0.0, M21: 0.0, M22: (dest.bottom - dest.top) / size.height, M31: dest.left, M32: dest.top };
            let place = if turn.none() { place } else { turn::after(&place, &about) };
            let how = D2D1_BITMAP_BRUSH_PROPERTIES { extendModeX: D2D1_EXTEND_MODE_CLAMP, extendModeY: D2D1_EXTEND_MODE_CLAMP, interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
            let Ok(brush) = self.t.CreateBitmapBrush(bitmap, Some(&how), Some(&D2D1_BRUSH_PROPERTIES { opacity: alpha, transform: place })) else { return };
            let Ok(brush) = brush.cast::<ID2D1Brush>() else { return };
            // Beyond the picture's own edges the brush would repeat them.
            if !turn.none() {
                let covers = [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].into_iter().all(|(sx, sy)| {
                    let (x, y) = turn.unspin(o.cx + sx * o.hw - mx, o.cy + sy * o.hh - my);
                    x.abs() <= mx - dest.left && y.abs() <= my - dest.top
                });
                if !covers {
                    if let Some(part) = self.part_of(o, dest, &about) {
                        self.t.FillGeometry(&part, &brush, None);
                    }
                    return;
                }
            }
            let whole = !turn.none() || dest.left <= o.cx - o.hw && dest.right >= o.cx + o.hw && dest.top <= o.cy - o.hh && dest.bottom >= o.cy + o.hh;
            if !whole {
                self.clip(dest.left, dest.top, dest.right - dest.left, dest.bottom - dest.top);
            }
            match (o.shape, o.corners()) {
                (_, Some(corners)) => {
                    if let Some(path) = self.path(&corners) {
                        self.t.FillGeometry(&path, &brush, None);
                    }
                }
                (knobs::Shape::Circle, _) => self.t.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: o.cx, y: o.cy }, radiusX: o.hw, radiusY: o.hh }, &brush),
                _ => self.t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(o.cx - o.hw, o.cy - o.hh, o.hw * 2.0, o.hh * 2.0), radiusX: o.round, radiusY: o.round }, &brush),
            }
            if !whole {
                self.unclip();
            }
        }
    }

    /// What of the shape lies inside `dest` as `m` places it.
    unsafe fn part_of(&self, o: &knobs::Outline, dest: &D2D_RECT_F, m: &Matrix3x2) -> Option<ID2D1PathGeometry> {
        let factory = self.factory.as_ref()?;
        let shape: ID2D1Geometry = match (o.shape, o.corners()) {
            (_, Some(corners)) => self.path(&corners)?.cast().ok()?,
            (knobs::Shape::Circle, _) => factory.CreateEllipseGeometry(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: o.cx, y: o.cy }, radiusX: o.hw, radiusY: o.hh }).ok()?.cast().ok()?,
            _ => factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT { rect: rect(o.cx - o.hw, o.cy - o.hh, o.hw * 2.0, o.hh * 2.0), radiusX: o.round, radiusY: o.round }).ok()?.cast().ok()?,
        };
        let picture = factory.CreateRectangleGeometry(dest).ok()?;
        let part = factory.CreatePathGeometry().ok()?;
        let sink = part.Open().ok()?;
        shape.CombineWithGeometry(&picture, D2D1_COMBINE_MODE_INTERSECT, Some(m), 0.05, &sink).ok()?;
        sink.Close().ok()?;
        Some(part)
    }

    /// Copies a sheet over the whole target, pixel for pixel.
    pub fn sheet(&self, sheet: &Sheet) -> Result<()> {
        unsafe {
            let bitmap = sheet.target.GetBitmap()?;
            self.t.SetTransform(&Matrix3x2::identity());
            self.t.DrawBitmap(&bitmap, None, 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            self.t.SetTransform(&self.now.get());
        }
        Ok(())
    }

    fn font(&self, size: f32, flags: u8) -> Option<IDWriteTextFormat> {
        let key = (flags & !(PIXEL | CT), (size * 4.0) as u32);
        if let Some(f) = self.fonts.borrow().get(&key) {
            return Some(f.clone());
        }
        let family = if flags & SYMBOL != 0 {
            w!("Segoe UI Symbol")
        } else if flags & SCRIPT != 0 {
            w!("Segoe Script")
        } else if flags & SERIF != 0 {
            w!("Georgia")
        } else {
            w!("Arial")
        };
        let weight = if flags & BOLD != 0 { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let style = if flags & ITALIC != 0 { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
        let f = unsafe {
            let f = self.dw.CreateTextFormat(family, None, weight, style, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us")).ok()?;
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            f
        };
        self.fonts.borrow_mut().insert(key, f.clone());
        Some(f)
    }

    /// Text in a box, vertically centred and clipped to the box.
    pub fn text(&self, s: &str, x: f32, y: f32, w: f32, h: f32, size: f32, flags: u8, hex: u32, align: u8) {
        let hex = self.ink(hex);
        if self.noted(13, &[x, y, w, h, size]) {
            self.col(hex, 1.0);
            self.mix((flags as u64) << 8 | align as u64);
            self.mix(s.len() as u64);
            for part in s.as_bytes().chunks(8) {
                self.mix(part.iter().fold(0, |n, b| n << 8 | *b as u64));
            }
            return;
        }
        let mode = if flags & PIXEL != 0 {
            1
        } else if flags & CT != 0 && self.classic.is_some() {
            0
        } else {
            2
        };
        let Some(layout) = self.layout(s, w, h, size, flags, align, mode) else { return };
        let line = Line { mode, m: self.now.get(), x, y, hex, layout };
        // Under a clip the text belongs between the shapes around it (the caption under a fader's knob).
        if (self.see_through_target && mode != 2) || (self.hold.get() && self.clips.get() == 0) {
            self.lines.borrow_mut().push(line);
            return;
        }
        if mode != 2 {
            self.text_mode(mode);
        }
        self.draw_line(&line);
        if mode != 2 {
            self.text_mode(2);
        }
    }

    /// The text is not wider than `w`.
    pub fn fits(&self, s: &str, w: f32, h: f32, size: f32, flags: u8) -> bool {
        let mut size_of = DWRITE_TEXT_METRICS::default();
        self.layout(s, w, h, size, flags, LEFT, 2).is_some_and(|layout| unsafe { layout.GetMetrics(&mut size_of) }.is_ok()) && size_of.width <= w
    }

    /// The text laid out, from the store when it was there before.
    #[allow(clippy::too_many_arguments)]
    fn layout(&self, s: &str, w: f32, h: f32, size: f32, flags: u8, align: u8, mode: u8) -> Option<IDWriteTextLayout> {
        let m = self.now.get();
        let key = (s.to_string(), flags, align, (size * 4.0) as u32, [w.to_bits(), h.to_bits(), m.M11.to_bits(), m.M12.to_bits()]);
        let mut all = self.layouts.borrow_mut();
        if let Some(layout) = all.get(&key) {
            return Some(layout.clone());
        }
        let f = self.font(size, flags)?;
        let wide: Vec<u16> = s.encode_utf16().collect();
        let layout = unsafe {
            let _ = f.SetTextAlignment(match align {
                CENTER => DWRITE_TEXT_ALIGNMENT_CENTER,
                RIGHT => DWRITE_TEXT_ALIGNMENT_TRAILING,
                _ => DWRITE_TEXT_ALIGNMENT_LEADING,
            });
            if mode == 2 {
                self.dw.CreateTextLayout(&wide, &f, w, h).ok()?
            } else {
                // GDI-classic rendering only accepts GDI-classic measuring (anything else fails the whole
                // frame), and that depends on the size the text has on the screen.
                let scaled = DWRITE_MATRIX { m11: m.M11, m12: m.M12, m21: m.M21, m22: m.M22, dx: 0.0, dy: 0.0 };
                self.dw.CreateGdiCompatibleTextLayout(&wide, &f, w, h, 1.0, Some(&scaled), false).ok()?
            }
        };
        if all.len() >= LAYOUTS {
            all.clear();
        }
        all.insert(key, layout.clone());
        Some(layout)
    }

    fn draw_line(&self, line: &Line) {
        self.col(line.hex, 1.0);
        unsafe { self.t.DrawTextLayout(D2D_POINT_2F { x: line.x, y: line.y }, &line.layout, &self.b, D2D1_DRAW_TEXT_OPTIONS_CLIP) };
    }

    /// Keeps text back until `texts` is called (at the latest before EndDraw).
    pub fn hold_texts(&self) {
        self.hold.set(true);
    }

    /// Draws the text kept back, one kind after the other. On a see-through target the kinds that need a
    /// background stay, for `texts_of`.
    pub fn texts(&self) {
        let mut lines = std::mem::take(&mut *self.lines.borrow_mut());
        self.draw_lines(&lines, if self.see_through_target { &[2] } else { &[2, 0, 1] });
        if self.see_through_target {
            lines.retain(|line| line.mode != 2);
            *self.lines.borrow_mut() = lines;
        }
    }

    /// Draws the text a see-through sheet could not take.
    pub fn texts_of(&self, sheet: &Sheet) {
        self.draw_lines(&sheet.g.lines.borrow(), &[0, 1]);
    }

    fn draw_lines(&self, lines: &[Line], modes: &[u8]) {
        for mode in modes {
            let mut set = false;
            for line in lines.iter().filter(|line| line.mode == *mode) {
                if !set && *mode != 2 {
                    self.text_mode(*mode);
                }
                set = true;
                unsafe { self.t.SetTransform(&line.m) };
                self.draw_line(line);
            }
            if set && *mode != 2 {
                self.text_mode(2);
            }
        }
        unsafe { self.t.SetTransform(&self.now.get()) };
    }

    /// Like `text`, with the glyphs squeezed horizontally by `sx` (the original's condensed captions).
    /// The box keeps its place: the squeeze is anchored on the aligned edge (or the centre).
    pub fn text_sx(&self, s: &str, x: f32, y: f32, w: f32, h: f32, size: f32, flags: u8, hex: u32, align: u8, sx: f32) {
        let anchor = match align {
            CENTER => x + w / 2.0,
            RIGHT => x + w,
            _ => x,
        };
        let wide = w / sx;
        let bx = match align {
            CENTER => anchor - wide / 2.0,
            RIGHT => anchor - wide,
            _ => anchor,
        };
        let m = Matrix3x2 { M11: sx, M12: 0.0, M21: 0.0, M22: 1.0, M31: anchor * (1.0 - sx), M32: 0.0 };
        self.xf(m);
        self.text(s, bx, y, wide, h, size, flags, hex, align);
        self.xf(Matrix3x2::identity());
    }

    /// Filled polygon.
    pub fn poly(&self, pts: &[(f32, f32)], hex: u32, a: f32) {
        if self.factory.is_none() || pts.len() < 3 || !self.area(hex, a) {
            return;
        }
        if self.noting.get() {
            for p in pts {
                self.noted(14, &[p.0, p.1]);
            }
            return;
        }
        if let Some(path) = self.path(pts) {
            unsafe { self.t.FillGeometry(&path, &self.b, None) };
        }
    }

    /// The closed figure with these corners.
    fn path(&self, pts: &[(f32, f32)]) -> Option<ID2D1PathGeometry> {
        unsafe {
            let geo = self.factory.as_ref()?.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            sink.BeginFigure(D2D_POINT_2F { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<D2D_POINT_2F> = pts[1..].iter().map(|p| D2D_POINT_2F { x: p.0, y: p.1 }).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            Some(geo)
        }
    }

    /// Text centred on (cx, cy), reading bottom to top.
    pub fn vtext(&self, s: &str, cx: f32, cy: f32, len: f32, size: f32, flags: u8, hex: u32) {
        let m = Matrix3x2 { M11: 0.0, M12: -1.0, M21: 1.0, M22: 0.0, M31: cx - cy, M32: cy + cx };
        self.xf(m);
        self.text(s, cx - len / 2.0, cy - size, len, size * 2.0, size, flags, hex, CENTER);
        self.xf(Matrix3x2::identity());
    }
}

fn num(v: f32) -> String {
    if v.abs() < 0.05 {
        "0".into()
    } else {
        format!("{v:.1}")
    }
}

/// `picture` draws the user's picture into the knob, and is false when there is none.
#[allow(clippy::too_many_arguments)]
pub fn knob(g: &Gfx, wd: &Widget, v: f32, min: f32, max: f32, def: f32, style: KnobStyle, picture: impl Fn(&knobs::Outline) -> bool) {
    let r = wd.w / 2.0;
    let (cx, cy) = (wd.x + r, wd.y + r);
    let moved = (v - def).abs() > 0.004 * (max - min);
    let t = ((v - min) / (max - min)).clamp(0.0, 1.0);
    // The dot runs clockwise from lower left, over the top, to lower right.
    let ang = (135.0 + 270.0 * t).to_radians();
    let dot = g.knob_look().dots;
    // Up to the middle of the ring.
    let disc = |r: f32| knobs::Outline { shape: knobs::Shape::Circle, cx, cy, hw: r, hh: r, round: 0.0 };
    match style {
        KnobStyle::Small => {
            // 40 px across, 2.5 px ring, value centred inside.
            g.inside(Inside::RoundKnob, |hex| g.circ(cx, cy, r - 1.25, hex, 1.0));
            let pictured = picture(&disc(r - 1.25));
            g.ellipse_o(cx, cy, r - 1.25, r - 1.25, 2.5, if moved { GREEN } else { RING }, 1.0);
            let label = num(v);
            // Over a picture the value is white, or the user's colour, on a veil.
            let ink = if moved { GREEN } else if pictured { 0xFFFFFF } else { 0x5B7A96 };
            if pictured {
                knobs::behind(g, cx, cy, 6.0 + 6.0 * label.len() as f32, 13.0, g.shown(ink));
            }
            g.text(&label, cx - r + 0.5, cy - 8.0, r * 2.0, 16.0, 12.0, CT, ink, CENTER);
            g.circ(cx + ang.cos() * (r - 8.0), cy + ang.sin() * (r - 8.0), 2.7, dot.unwrap_or(0xD0D6DC), 1.0);
        }
        KnobStyle::Eq(dx, dy) => {
            g.inside(Inside::RoundKnob, |hex| g.circ(cx, cy, r - 1.5, hex, 1.0));
            picture(&disc(r - 1.5));
            g.ellipse_o(cx, cy, r - 1.5, r - 1.5, 3.0, if moved { GREEN } else { RING }, 1.0);
            g.circ(cx + ang.cos() * (r - 8.0), cy + ang.sin() * (r - 8.0), 3.0, dot.unwrap_or(0xD8DEE4), 1.0);
            // The original writes a boosted band in red and a cut one in green.
            let color = if v > 0.05 { RED } else if v < -0.05 { GREEN } else { DIM };
            g.text_sx(&format!("{v:.1}"), cx + dx - 25.0, cy + dy - 13.0, 50.0, 26.0, 22.0, 0, color, CENTER, 0.70);
        }
        KnobStyle::Tiny => {
            g.inside(Inside::FxReturn, |hex| g.circ(cx, cy, r - 0.6, hex, 1.0));
            picture(&disc(r - 0.6));
            g.ellipse_o(cx, cy, r - 0.6, r - 0.6, 1.2, if moved { GREEN } else { 0x3F5365 }, 1.0);
            g.circ(cx + ang.cos() * (r - 4.5), cy + ang.sin() * (r - 4.5), 1.4, dot.unwrap_or(0xD0D6DC), 1.0);
        }
    }
}

/// What of a control is drawn. Only the faders are ever drawn in two parts.
#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    Nothing,
    All,
    /// A fader without its knob, and the knob alone.
    Track,
    Knob,
}

/// How wide the outlines of the faders and their knobs are: as those of the buttons.
pub const LINE: f32 = 1.0;

/// `half`: distance from the centre line to the middle of the track outline. `name`: the channel's, written
/// along the fader in place of "Fader Gain". `picture`: see `knobs::knob`.
#[allow(clippy::too_many_arguments)]
pub fn fader(g: &Gfx, wd: &Widget, v: f32, zero_y: f32, px_db: f32, r: f32, half: f32, name: &str, part: Part, picture: impl Fn(&knobs::Outline) -> bool) {
    let cx = wd.x + wd.w / 2.0;
    let (top, h) = (wd.y, wd.h);
    let bottom = top + h;
    let big = r > 22.0;
    let (own, own_line) = g.fader_colour.get();
    // Without a colour of the user's own the fader has no colour at all: outline, ring and caption in
    // the deck's neutral outline tone (which follows the user's outline colour), also above 0 dB.
    let line = own_line.or(own).unwrap_or(DIM);
    let ky = fader_y(zero_y, px_db, v);
    if part == Part::Knob {
        return knobs::knob(g, cx, ky, r, v, picture);
    }
    let shape = g.knob_look().track;
    // A single line ends over the caption.
    let long = if shape == knobs::Track::Line { h - if big { 104.0 } else { 88.0 } } else { h };
    let track = || g.in_fader(|c| shape.draw(g, cx - half - 0.5, top, half * 2.0 + 1.0, long, Some(LINE), c));
    match g.knob_look().tag(ky, r) {
        // The value stands over the knob: the track leaves a gap for it.
        Some((gap, high)) => {
            g.clip(cx - half - 4.0, top - 4.0, half * 2.0 + 8.0, gap - top + 4.0);
            track();
            g.unclip();
            g.clip(cx - half - 4.0, gap + high, half * 2.0 + 8.0, bottom - gap - high + 4.0);
            track();
            g.unclip();
        }
        None => track(),
    }
    // Filled from the knob down, with the caption written along it.
    let fw = half;
    g.clip(cx - half - 2.0, ky, half * 2.0 + 4.0, bottom - ky + 1.0);
    // The user's choice: without a colour of their own the fader is not filled (the original fills it
    // green, or red above 0 dB); the outline, the knob's ring and the caption carry the colour. With a
    // colour of their own it is filled with that, whatever the level.
    let caption = match own {
        Some(c) => {
            g.own(|| shape.draw(g, cx - fw, top, fw * 2.0, long, None, c));
            // The caption in the user's line colour, or else in a darker tone of the fill.
            own_line.unwrap_or(if shape == knobs::Track::Line { c } else { (c >> 16 & 255) * 2 / 5 << 16 | (c >> 8 & 255) * 2 / 5 << 8 | (c & 255) * 2 / 5 })
        }
        None => line,
    };
    let chosen = g.fader_text.get().or((own.is_some() || own_line.is_some()).then_some(caption));
    let name = if name.trim().is_empty() { "Fader Gain" } else { name.trim() };
    let (up, len, sizes, flags) = if big { (55.5, 110.0, [18.0, 16.0, 14.0], 0) } else { (45.5, 90.0, [14.0, 12.5, 11.0], BOLD) };
    // A long name is written smaller, and what still has no room is cut at its end.
    let fits = |s: &str, size: f32| g.fits(s, len, size * 2.0, size, flags);
    match sizes.into_iter().find(|size| fits(name, *size)) {
        Some(size) => g.in_own(chosen, caption, |c| g.vtext(name, cx, bottom - up, len, size, flags, c)),
        None => {
            let mut short: Vec<char> = name.chars().take(40).collect();
            let cut = |short: &[char]| short.iter().collect::<String>().trim_end().to_string() + "\u{2026}";
            while short.len() > 1 && !fits(&cut(&short), sizes[2]) {
                short.pop();
            }
            g.in_own(chosen, caption, |c| g.vtext(&cut(&short), cx, bottom - up, len, sizes[2], flags, c));
        }
    }
    g.unclip();
    if part != Part::Track {
        knobs::knob(g, cx, ky, r, v, picture);
    }
}

/// The "stereo reverse" picture a bus mono button shows in its third state.
fn crossover(g: &Gfx, x: f32, y: f32, w: f32, h: f32, c: u32) {
    let cy = (y + h / 2.0).floor() + 0.5;
    let (l, r) = (x + 8.0, x + w - 8.0);
    for s in [-1.0f32, 1.0] {
        g.line(l, cy - 5.0 * s, l + 6.0, cy - 5.0 * s, 1.2, c, 1.0);
        g.line(l + 6.0, cy - 5.0 * s, r - 6.0, cy + 5.0 * s, 1.2, c, 1.0);
        g.line(r - 6.0, cy + 5.0 * s, r, cy + 5.0 * s, 1.2, c, 1.0);
        g.fill(l - 2.0, cy - 5.0 * s - 1.5, 3.0, 3.0, c, 1.0);
        g.fill(r - 1.0, cy - 5.0 * s - 1.5, 3.0, 3.0, c, 1.0);
    }
}

pub fn toggle(g: &Gfx, wd: &Widget, v: f32, label: &str, style: Tog, color: u32) {
    let on = v > 0.5;
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    match style {
        Tog::Bus => {
            // 1 px outline, small arrow, bus name in regular weight.
            let c = if on { color } else { DIM };
            let small = w < 38.0;
            let round = if small { 8.0 } else { 7.0 };
            g.inside(Inside::Routing, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, round, hex, 1.0));
            g.rr_o(x, y, w, h, if small { 8.0 } else { 7.0 }, if on { 1.3 } else { 1.0 }, c, 1.0);
            let cy = y + h / 2.0;
            let (ax, ah) = if small { (x + 5.0, 5.0) } else { (x + 7.0, 5.5) };
            if g.arrows.get() {
                let arrow = [(ax, cy - ah), (ax, cy + ah), (ax + ah * 1.25, cy)];
                match g.knob_look.get().arrows[0] {
                    Some(own) => g.own(|| g.poly(&arrow, own, 1.0)),
                    None => g.poly(&arrow, c, 1.0),
                }
                let tx = if small { 13.0 } else { 17.0 };
                g.text(label, x + tx, y, w - tx, h, if small { 14.0 } else { 15.0 }, 0, c, LEFT);
            } else {
                // Without the arrow the name sits in the middle of the button.
                g.text(label, x, y, w, h, if small { 14.0 } else { 15.0 }, 0, c, CENTER);
            }
        }
        Tog::Pill => {
            let state = v.round() as i32;
            let tiny = h < 20.0;
            let c = if on { color } else { DIM };
            let round = if tiny { 4.0 } else { 7.0 };
            g.inside(Inside::Button, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, round, hex, 1.0));
            // The small EQ button has two colours of its own while it is on.
            let [letters, line] = if on && tiny && label == "EQ" { g.knob_look().eq } else { [None; 2] };
            if on && tiny {
                g.in_own(line, color, |c| g.rr(x, y, w, h, 4.0, c, 0.14));
            }
            g.in_own(line, c, |c| g.rr_o(x, y, w, h, if tiny { 4.0 } else { 7.0 }, if on { 1.5 } else { 1.0 }, c, 1.0));
            if label == "mono" && state == 2 {
                crossover(g, x, y, w, h, c);
                return;
            }
            // Buttons that cycle show which step they are on.
            let text = match (label, state) {
                ("K", 1) => "K-m",
                ("K", 2) => "K-1",
                ("K", 3) => "K-2",
                ("K", 4) => "K-v",
                _ => label,
            };
            let size = match label {
                "SEL" => 17.0,
                "EQ" if tiny => 14.0,
                "EQ" => 14.0,
                _ => 13.0,
            };
            let bold = label == "K" || tiny;
            g.in_own(letters, c, |c| g.text(text, x, y, w, h, size, if bold { BOLD } else { 0 }, c, CENTER));
        }
        Tog::Post => {
            let c = if on { color } else { DIM };
            g.inside(Inside::Button, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 4.0, hex, 1.0));
            if on {
                g.rr(x, y, w, h, 4.0, color, 0.14);
            }
            g.rr_o(x, y, w, h, 4.0, if on { 1.5 } else { 1.0 }, c, 1.0);
            g.text_sx(label, x, y, w, h, 9.0, PIXEL, c, CENTER, 0.95);
        }
        Tog::Box => {
            if !g.inside(Inside::Effect, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 9.0, hex, 1.0)) {
                g.rr(x, y, w, h, 9.0, 0x22303C, 1.0);
            }
            g.rr_o(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 9.0, 2.0, if on { color } else { 0x4B6980 }, 1.0);
            let c = if on { color } else { 0x6F8CA0 };
            g.text_sx(label, x + 6.0, y + 4.0, w - 9.0, 17.0, 13.0, BOLD | CT, c, LEFT, 0.95);
            g.text(if on { "ON" } else { "OFF" }, x + 6.0, y + 22.0, w - 9.0, 17.0, 14.0, CT, c, LEFT);
        }
        Tog::Vban => {
            g.fill(x, y, w, h, if on { color } else { 0x5F707C }, 1.0);
            g.fill(x + 8.0, y + 1.0, w - 16.0, h - 2.0, HEADER, 1.0);
            g.text_sx(label, x, y, w, h, 15.0, BOLD | CT, if on { color } else { 0x8496A3 }, CENTER, 0.9);
        }
    }
}

/// The "i" and the arrow of the virtual insert, light blue while the insert is on.
pub fn insert_button(g: &Gfx, wd: &Widget, on: bool) {
    let c = if on { CYAN } else { g.ink(DIM) };
    let (x, y) = (wd.x + 1.0, wd.y + 4.0);
    // It is no panel: a dark colour of the user's is drawn over a picture, too.
    let was = g.see_through(false);
    g.fill(x + 2.0, y, 3.0, 2.0, c, 1.0);
    g.fill(x + 1.0, y + 3.0, 4.0, 1.0, c, 1.0);
    g.fill(x + 2.0, y + 4.0, 3.0, 4.0, c, 1.0);
    g.fill(x + 1.0, y + 8.0, 5.0, 1.0, c, 1.0);
    g.poly(&[(x + 9.0, y - 0.5), (x + 9.0, y + 9.5), (x + 15.0, y + 4.5)], c, 1.0);
    g.see_through(was);
}

const PAD_DARK: u32 = 0x122029;
const PAD_BAND: u32 = 0x202D35;
/// How far the lighter band of a panel leans left per pixel of height.
const BAND_SLOPE: f32 = 0.2544;

/// A dark rounded panel with the lighter diagonal band of the original on its left part.
/// `edge`: X (from the panel's left) where the band ends at the top.
fn banded_panel(g: &Gfx, x: f32, y: f32, w: f32, h: f32, r: f32, edge: f32) {
    g.rr(x, y, w, h, r, PAD_DARK, 1.0);
    g.poly(&[(x, y), (x + edge, y), (x + edge - BAND_SLOPE * h, y + h), (x, y + h)], PAD_BAND, 1.0);
    // The band's square corners stick out of the rounded ones: cover them with the background.
    g.rr_o(x - 2.0, y - 2.0, w + 4.0, h + 4.0, r + 1.5, 3.0, BG, 1.0);
}

/// Where the INTELLIPAN handle sits for a parameter pair, and back. Measured on the original:
/// 115 px for one unit of X around the centre line, 88 px for one unit of Y above the rest line.
pub const PAD_PX_X: f32 = 115.0;
pub const PAD_PX_Y: f32 = 88.0;
pub fn pad_centre(wd: &Widget) -> (f32, f32) {
    (wd.x + 71.0, wd.y + 112.0)
}

/// INTELLIPAN panel of a hardware input. `kind`: 0 = 3D panel, 1 = colour panel, 2 = FX panel.
/// `changed`: whether the colour, FX and 3D panels (in that order, as the three little squares
/// above the panel show them) are away from their rest position.
pub fn pad(g: &Gfx, wd: &Widget, kind: usize, vx: f32, vy: f32, changed: [bool; 3]) {
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    let (cx, home) = pad_centre(wd);
    for (k, lit) in changed.iter().enumerate() {
        // Red: that panel is away from its rest position. The others: the user's colour, if they chose one.
        match (*lit, g.marks.get()) {
            (false, Some(own)) => {
                let tints = g.tints.get();
                g.tints.set((None, None));
                g.fill(x + 59.0 + 8.0 * k as f32, y - 7.0, 5.0, 5.0, own, 1.0);
                g.tints.set(tints);
            }
            _ => g.fill(x + 59.0 + 8.0 * k as f32, y - 7.0, 5.0, 5.0, if *lit { 0xF8634D } else { 0x6F8CA0 }, 1.0),
        }
    }
    banded_panel(g, x, y, w, h, 8.0, 67.5);
    g.text_sx(["POSITION", "VOICE", "MODULATION"][kind], x + 6.0, y + 2.0, 100.0, 15.0, 12.0, 0, 0x6A7B8C, LEFT, 0.92);
    g.text_sx(["3D Panel", "Color Panel", "Fx Panel"][kind], x, y + 3.0, w - 7.0, 15.0, 11.0, 0, 0x8495A6, RIGHT, 0.88);
    let grid = 0x38454E;
    let dim = 0x3F5163;
    let vline = cx + 0.5;
    // Lines and not fills: over a background picture the dark fills are left out, and these would go with them.
    g.place(Some(knobs::PLACE_PAD_LINES));
    let look = g.knob_look();
    let solid = look.pad_solid as f32 / 100.0;
    let show = look.pad_lines && solid > 0.0;
    let line = |x1: f32, y1: f32, x2: f32, y2: f32| {
        if show {
            g.in_own(look.pad_line, grid, |c| g.line_o(x1, y1, x2, y2, 1.0, c, solid));
        }
    };
    let ring = |cy: f32, rx: f32, ry: f32| {
        if show {
            g.in_own(look.pad_line, grid, |c| g.ellipse_o(vline, cy, rx, ry, 1.0, c, solid));
        }
    };
    let across = |at: f32| line(x + 9.0, y + at + 0.5, x + 133.0, y + at + 0.5);
    match kind {
        0 => {
            line(vline, y + 19.0, vline, home - 8.0);
            // Two arcs above the listener.
            g.clip(x, y, w, home + 4.0 - y);
            ring(home + 11.8, 68.0, 64.3);
            ring(home + 3.0, 22.0, 19.0);
            g.unclip();
            g.text("L", x + 10.0, home - 8.0, 14.0, 16.0, 13.0, BOLD, 0x3D5164, LEFT);
            g.text("R", x + w - 24.0, home - 8.0, 14.0, 16.0, 13.0, BOLD, 0x3D5164, RIGHT);
        }
        1 => {
            line(vline, y + 18.0, vline, home - 8.0);
            line(vline - 3.0, y + 21.5, vline, y + 17.5);
            line(vline + 3.0, y + 21.5, vline, y + 17.5);
            across(59.0);
            g.text("fx echo", cx - 40.0, y + 28.0, 80.0, 14.0, 11.0, 0, 0x8A99A8, CENTER);
            g.text("brightness", cx - 40.0, y + 41.0, 80.0, 14.0, 11.0, 0, 0x3C4D61, CENTER);
            g.text("Lo", x + 7.0, home - 9.0, 30.0, 16.0, 12.0, 0, dim, LEFT);
            g.text("Hi", x + w - 37.0, home - 9.0, 30.0, 16.0, 12.0, 0, dim, RIGHT);
        }
        _ => {
            for gx in [37.0, 70.0, 103.0] {
                line(x + gx + 0.5, y + 18.0, x + gx + 0.5, y + 118.0);
            }
            for gy in [27.0, 59.0, 91.0] {
                across(gy);
            }
        }
    }
    g.place(Some(knobs::PLACE_PADS));
    let hx = cx + vx.clamp(-0.5, 0.5) * PAD_PX_X;
    let hy = home - vy.clamp(0.0, 1.0) * PAD_PX_Y;
    // The handle turns red once it has left its rest position.
    let away = vx.abs() > 0.001 || vy.abs() > 0.001;
    let (k, shown) = g.handle_look.get();
    g.handle_seen.borrow_mut().push((hx, hy, 8.0 * k));
    if !shown {
    } else if g.handle_pic.get() {
        g.handle_spots.borrow_mut().push((hx, hy, 8.0 * k, (x, y, w, h)));
    } else {
        // A handle made larger stays inside its panel.
        g.clip(x + 1.0, y + 1.0, w - 2.0, h - 2.0);
        g.rr(hx - 8.0 * k, hy - 8.0 * k, 16.0 * k, 16.0 * k, 4.0 * k, if away { 0xF8634D } else { g.handle.get().unwrap_or(0x6F8CA0) }, 1.0);
        g.unclip();
    }
}

pub fn surround(g: &Gfx, wd: &Widget, vx: f32, vy: f32) {
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    let [squares, square_frame, outline] = g.surround_look.get();
    if outline {
        banded_panel(g, x, y, w, h, 5.0, 35.0);
    }
    let (ix, iy, iw, ih) = (x + 7.0, y + 7.0, w - 15.0, h - 14.0);
    let frame = 0x5A6878;
    if square_frame {
        g.rr_o(ix, iy, iw + 1.0, ih + 1.0, 0.0, 1.0, frame, 1.0);
    }
    if squares {
        for (sx, sy) in [(ix, iy), (ix + iw / 2.0, iy), (ix + iw, iy), (ix, iy + ih), (ix + iw, iy + ih)] {
            g.fill(sx - 2.5, sy - 2.5, 6.0, 6.0, g.handle.get().unwrap_or(0x6F8092), 1.0);
        }
    }
    let (cx, cy) = (ix + iw / 2.0 + 0.5, iy + ih / 2.0 + 0.5);
    g.text("Front", cx - 25.0, iy + 4.0, 50.0, 13.0, 10.0, 0, 0x7C8B99, CENTER);
    g.text("Rear", cx - 25.0, iy + ih - 15.0, 50.0, 13.0, 10.0, 0, 0x7C8B99, CENTER);
    g.text("L", ix + 5.0, cy - 7.0, 10.0, 13.0, 10.0, 0, 0x7C8B99, LEFT);
    g.text("R", ix + iw - 14.0, cy - 7.0, 10.0, 13.0, 10.0, 0, 0x7C8B99, RIGHT);
    let (dx, dy) = (cx + vx.clamp(-0.5, 0.5) * iw, cy - vy.clamp(-0.5, 0.5) * ih);
    let (k, shown) = g.handle_look.get();
    g.handle_seen.borrow_mut().push((dx, dy, 6.0 * k));
    if !shown {
    } else if g.handle_pic.get() {
        g.handle_spots.borrow_mut().push((dx, dy, 6.0 * k, (x, y, w, h)));
    } else {
        g.clip(x + 1.0, y + 1.0, w - 2.0, h - 2.0);
        g.circ(dx, dy, 5.0 * k, g.handle.get().unwrap_or(0x6F8CA0), 1.0);
        g.unclip();
    }
}

/// Bus mode button: caption in two lines over two rows of seven dots, one dot per mode.
pub fn mode(g: &Gfx, wd: &Widget, active: usize) {
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    // Normal mode is grey with a cyan caption; the others are filled, in cyan, orange (composite) or yellow (single channel).
    let (main, dot, slot) = match active {
        0 => (MODE_BLUE, DIM, 6),
        4 => (MODE_ORANGE, 0x593800, 7),
        9..=13 => (MODE_YELLOW, 0x4A5300, 8),
        _ => (MODE_BLUE, 0x056674, 6),
    };
    // With a colour of the user's, the unlit dots are a dark shade of it.
    let dot = match g.lit.get()[slot] {
        Some(c) if active != 0 => ((c >> 16 & 255) * 3 / 10) << 16 | ((c >> 8 & 255) * 3 / 10) << 8 | (c & 255) * 3 / 10,
        _ => dot,
    };
    let filled = g.inside(Inside::Button, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 7.0, hex, 1.0));
    if active == 0 {
        g.rr_o(x, y, w, h, 7.0, 1.0, DIM, 1.0);
    } else {
        if !filled {
            g.rr(x, y, w, h, 7.0, 0x212F3A, 1.0);
        }
        g.rr_o(x, y, w, h, 7.0, 1.3, main, 1.0);
    }
    let mut lines = MODES[active.min(MODE_COUNT - 1)].1.split('\n');
    g.text(lines.next().unwrap_or(""), x - 4.0, y + 3.0, w + 8.0, 12.0, 10.0, PIXEL, main, CENTER);
    g.text(lines.next().unwrap_or(""), x - 4.0, y + 11.0, w + 8.0, 12.0, 10.0, PIXEL, main, CENTER);
    for k in 0..MODE_COUNT {
        let (col, row) = ((k % 7) as f32, (k / 7) as f32);
        g.fill(x + 4.0 + 5.0 * col, y + 23.0 + 5.0 * row, 3.0, 3.0, if k == active { main } else { dot }, 1.0);
    }
}

pub fn action(g: &Gfx, wd: &Widget, icon: Icon, lit: bool) {
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    let (own, shown) = g.tape_btn.get();
    if !shown {
        return;
    }
    // Over a picture, or in a colour of the user's, the lit button is as empty as the others: only its
    // icon is white.
    let plain = own.is_some() || g.pictured();
    if !g.inside(Inside::Cassette, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 3.0, hex, 1.0)) {
        g.rr(x, y, w, h, 3.0, if lit && !plain { 0x71899B } else { 0x11222C }, 1.0);
    }
    match own {
        Some(c) => g.rr_o_own(x, y, w, h, 3.0, c),
        None => g.rr_o(x, y, w, h, 3.0, 1.0, 0x3E566B, 1.0),
    }
    let c = if lit { 0xFFFFFF } else { own.unwrap_or(0x7E94A5) };
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    let tri = |tx: f32, dir: f32| g.poly(&[(tx, cy - 5.5), (tx, cy + 5.5), (tx + 6.0 * dir, cy)], c, 1.0);
    match icon {
        Icon::Rewind => {
            tri(cx, -1.0);
            tri(cx + 6.0, -1.0);
        }
        Icon::Forward => {
            tri(cx - 6.0, 1.0);
            tri(cx, 1.0);
        }
        Icon::Play => g.poly(&[(cx - 3.0, cy - 6.5), (cx - 3.0, cy + 6.5), (cx + 4.0, cy)], c, 1.0),
        Icon::Stop => g.fill(cx - 4.5, cy - 4.5, 9.0, 9.0, c, 1.0),
        Icon::Record => g.circ(cx, cy, 5.0, c, 1.0),
    }
}

/// Hardware output selector in the top bar: flat box, bus name, arrow.
pub fn device_out(g: &Gfx, wd: &Widget, bus: usize) {
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    if !g.inside(Inside::DeviceOut, |hex| g.fill(x, y, w, h, hex, 1.0)) {
        g.fill(x, y, w, h, 0x3C5267, 1.0);
    }
    g.rr_o(x, y, w, h, 0.0, 1.0, 0x5B6C76, 1.0);
    let look = g.knob_look.get();
    if !look.out_arrows {
        // Without the arrow the name sits in the middle of the box.
        return g.text_sx(BUS_NAMES[bus], x, y, w, h, 17.0, BOLD, 0xDCE3E9, CENTER, 0.74);
    }
    g.text_sx(BUS_NAMES[bus], x, y + 3.0, w, 19.0, 17.0, BOLD, 0xDCE3E9, CENTER, 0.74);
    let (cx, ty) = (x + w / 2.0, y + 23.0);
    let arrow = [(cx - 6.5, ty), (cx + 6.5, ty), (cx, ty + 5.5)];
    match look.arrows[1] {
        Some(own) => g.own(|| g.poly(&arrow, own, 1.0)),
        None => g.poly(&arrow, 0xB8C4CE, 1.0),
    }
}

/// Menu, settings and the three window buttons of the top bar.
pub fn win_button(g: &Gfx, wd: &Widget, button: WinBtn) {
    let (x, y, w, h) = (wd.x, wd.y, wd.w, wd.h);
    match button {
        WinBtn::Menu => {
            g.inside(Inside::Top, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 4.0, hex, 1.0));
            g.rr_o(x, y, w, h, 4.0, 1.0, 0x5F717D, 1.0);
            // The dark inner line on the right and bottom that gives the original its bevel.
            g.fill(x + w, y + 3.0, 1.0, h - 5.0, 0x293845, 1.0);
            g.fill(x + 3.0, y + h, w - 5.0, 1.0, 0x293845, 1.0);
            g.text(
                "Menu", x, y, w, h, 13.0, BOLD, 0xAEBBC6, CENTER,
            );
        }
        WinBtn::Settings => {
            g.inside(Inside::Top, |hex| g.rr(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 4.0, hex, 1.0));
            g.rr_o(x, y, w, h, 4.0, 1.0, 0x5F717D, 1.0);
            for (k, knob_x) in [14.0, 8.0, 14.0].iter().enumerate() {
                let ly = y + 6.0 + 6.0 * k as f32;
                g.fill(x + 4.0, ly, w - 8.0, 1.0, 0x9AAAAF, 1.0);
                g.fill(x + knob_x, ly - 2.0, 4.0, 5.0, HEADER, 1.0);
                g.rr_o(x + knob_x, ly - 2.0, 4.0, 5.0, 0.0, 1.0, 0x9AAAAF, 1.0);
            }
        }
        _ => {
            g.fill(x, y, w, h, 0x5F717D, 1.0);
            let glyph = match button {
                WinBtn::Help => "?",
                WinBtn::Minimize => "_",
                _ => "X",
            };
            g.text(glyph, x, y, w, h, 18.0, 0, 0xFFFFFF, CENTER);
        }
    }
}

fn db(level: f32) -> f32 {
    20.0 * level.max(0.000_001).log10()
}

/// A colour in another brightness, in percent: under 100 darker, over 100 lighter.
fn shade(c: u32, bright: u32) -> u32 {
    let ch = |v: u32| if bright <= 100 { v * bright / 100 } else { v + (255 - v) * (bright - 100).min(100) / 100 };
    ch(c >> 16 & 255) << 16 | ch(c >> 8 & 255) << 8 | ch(c & 255)
}

/// Segmented stereo meter of an input strip: 39 cells, 6 px apart. The top six (drawn reddish even
/// when dark) are the range above 0 dB, the other 33 run from 0 down to -60 dB.
pub fn strip_meter(g: &Gfx, x: f32, left: f32, right: f32) {
    if g.meter_bars.get() {
        return strip_bars(g, x, left, right);
    }
    let own_back = g.meter_colour.get().1;
    let back = g.meter_look.get().1;
    let lit = g.cell_colours(METER_ON);
    match own_back {
        // The edge has a colour of its own, or is hidden: then only what lies behind the cells is left.
        _ if g.meter_edge_own() => {
            let (edge, solid) = g.meter_edge(own_back.unwrap_or(0x2E3B43));
            g.rr_own(x, 497.0, 39.0, 249.0, 4.0, edge, solid);
            g.own(|| g.fill(x + 4.0, 502.0, 30.0, 239.0, own_back.unwrap_or(0x000000), back));
        }
        Some(c) => g.rr_own(x, 497.0, 39.0, 249.0, 4.0, c, back),
        None => {
            g.rr(x, 497.0, 39.0, 249.0, 4.0, 0x2E3B43, back);
            g.fill(x + 0.5, 498.0, 1.0, 247.0, 0x26353C, back);
            g.fill(x + 37.5, 498.0, 1.0, 247.0, 0x3C4D57, back);
            g.fill(x + 4.0, 502.0, 30.0, 239.0, 0x000000, back);
        }
    }
    if let Some(c) = g.meter_frame.get() {
        g.rr_o_own(x, 497.0, 39.0, 249.0, 4.0, c);
    }
    for (col, level) in [left, right].iter().enumerate() {
        let d = db(*level);
        for cell in 0..39 {
            let hot = cell < 6;
            let floor = if hot { 10.0 - 2.0 * cell as f32 } else { -60.0 * (cell - 5) as f32 / 33.0 };
            let (cx, cy) = (x + 7.0 + 14.0 * col as f32, 505.0 + 6.0 * cell as f32);
            if d > floor {
                // The lower mark is at -24 dB, as on the plain bars.
                let color = lit[if hot { 0 } else if cell < 18 { 1 } else { 2 }];
                g.own(|| g.fill(cx, cy, 11.0, 5.0, color, 1.0));
            } else if own_back.is_none() && back > 0.0 {
                g.fill(cx, cy, 11.0, 5.0, if hot { 0x1F1715 } else { 0x191B1B }, back);
            }
        }
    }
}

/// The user's own style for the strips' meter, in the same place: a dark rounded frame with two plain
/// tracks, each filled from the bottom up to the level (red above 0 dB), with marks at 0 and -24 dB.
/// Its dark colours are drawn also over a picture.
fn strip_bars(g: &Gfx, x: f32, left: f32, right: f32) {
    let (_, own_back) = g.meter_colour.get();
    let back = g.meter_look.get().1;
    let was = g.see_through.get();
    g.see_through.set(false);
    let frame = own_back.unwrap_or(0x101010);
    // The tracks: a little lighter than the frame.
    let lift = |c: u32| ((c >> 16 & 255) + 26).min(255) << 16 | ((c >> 8 & 255) + 26).min(255) << 8 | ((c & 255) + 26).min(255);
    let track = lift(frame);
    let (edge, solid) = g.meter_edge(frame);
    if solid > 0.0 {
        g.rr(x, 497.0, 39.0, 249.0, 5.0, edge, solid);
    }
    let (top, bottom): (f32, f32) = (505.0, 739.0);
    let zero = top + 30.0;
    let mid: f32 = (top + 6.0 * (5.0 + 24.0 * 33.0 / 60.0_f32)).round();
    for (col, level) in [left, right].iter().enumerate() {
        let cx = x + 7.0 + 14.0 * col as f32;
        if back > 0.0 {
            g.fill(cx, top, 11.0, bottom - top, track, back);
        }
        let d = db(*level);
        // The same scale as the cells: 6 px per 2 dB above 0 dB, 33 cells of 6 px down to -60 dB.
        let p = if d >= 0.0 { (5.0 - d / 2.0).max(0.0) } else { 5.0 + (-d) * 33.0 / 60.0 };
        let y = (top + 6.0 * p).min(bottom);
        g.bar_level(cx, 11.0, y, zero, mid, bottom);
        for mark in [zero, mid] {
            g.fill(cx, mark, 11.0, 1.0, frame, 0.55 * back);
        }
    }
    g.see_through.set(was);
    if let Some(c) = g.meter_frame.get() {
        g.rr_o_own(x, 497.0, 39.0, 249.0, 5.0, c);
    }
}

/// The user's own style for the thin meters, in the same place: the same dark frame with two plain
/// tracks as on the strips. Left track = the loudest of the left-side channels (1st, 3rd, ...), right
/// track = the loudest of the others. Scale: +12 dB at the top, -60 dB at the bottom.
fn thin_bars(g: &Gfx, x: f32, y: f32, h: f32, inset: f32, levels: &[f32]) {
    let (_, own_back) = g.meter_colour.get();
    let back = g.meter_look.get().1;
    let was = g.see_through.get();
    g.see_through.set(false);
    let frame = own_back.unwrap_or(0x101010);
    let lift = |c: u32| ((c >> 16 & 255) + 26).min(255) << 16 | ((c >> 8 & 255) + 26).min(255) << 8 | ((c & 255) + 26).min(255);
    let (edge, solid) = g.meter_edge(frame);
    if solid > 0.0 {
        g.rr(x, y + inset, 17.0, h - inset, 3.0, edge, solid);
    }
    let (top, bottom) = (y + inset + 4.0, y + h - 4.0);
    let zero = (top + (bottom - top) / 6.0).round();
    let mid = (top + (bottom - top) / 2.0).round();
    for col in 0..2 {
        let cx = x + 3.0 + 6.0 * col as f32;
        if back > 0.0 {
            g.fill(cx, top, 5.0, bottom - top, lift(frame), back);
        }
        let level = levels.iter().take(8).enumerate().filter(|(k, _)| k % 2 == col).map(|(_, v)| *v).fold(0.0f32, f32::max);
        let d = db(level);
        let yv = (top + (bottom - top) * ((12.0 - d) / 72.0).max(0.0)).min(bottom);
        g.bar_level(cx, 5.0, yv, zero, mid, bottom);
        for mark in [zero, mid] {
            g.fill(cx, mark, 5.0, 1.0, frame, 0.55 * back);
        }
    }
    g.see_through.set(was);
    if let Some(c) = g.meter_frame.get() {
        g.rr_o_own(x, y + inset, 17.0, h - inset, 3.0, c);
    }
}

/// Thin multi-channel meter (buses and the virtual inputs): a dot matrix, one 1 px column per
/// channel, cells 2 px high and 3 px apart. `h` is the height of the cell area; the rounded box behind it
/// starts `inset` px lower (the bus meters).
pub fn thin_meter(g: &Gfx, x: f32, y: f32, h: f32, inset: f32, levels: &[f32]) {
    if g.meter_bars.get() {
        return thin_bars(g, x, y, h, inset, levels);
    }
    let own_back = g.meter_colour.get().1;
    let back = g.meter_look.get().1;
    let lit = g.cell_colours(0x85ADB9);
    match own_back {
        _ if g.meter_edge_own() => {
            let (edge, solid) = g.meter_edge(own_back.unwrap_or(0x0C1013));
            g.rr_own(x, y + inset, 17.0, h - inset, 3.0, edge, solid);
            let top = inset.max(3.0);
            g.own(|| g.fill(x + 1.0, y + top, 15.0, h - top - 3.0, own_back.unwrap_or(0x0C1013), back));
        }
        Some(c) => g.rr_own(x, y + inset, 17.0, h - inset, 3.0, c, back),
        None => g.rr(x, y + inset, 17.0, h - inset, 3.0, 0x0C1013, back),
    }
    match g.meter_frame.get() {
        Some(c) => g.rr_o_own(x, y + inset, 17.0, h - inset, 3.0, c),
        None if g.meter_edge_own() => {}
        None => g.rr_o(x, y + inset, 17.0, h - inset, 3.0, 1.0, 0x33434E, 1.0),
    }
    let cells = ((h - 6.0) / 3.0) as i32;
    let hot_cells = cells / 6;
    for (k, level) in levels.iter().take(8).enumerate() {
        let d = db(*level);
        for cell in 0..cells {
            let floor = 12.0 - 72.0 * (cell + 1) as f32 / cells as f32;
            let hot = cell < hot_cells;
            let (cx, cy) = (x + 1.0 + 2.0 * k as f32, y + 4.0 + 3.0 * cell as f32);
            if d > floor {
                let color = lit[if hot { 0 } else if cell < cells / 2 { 1 } else { 2 }];
                g.own(|| g.fill(cx, cy, 1.0, 2.0, color, 1.0));
            } else if own_back.is_none() && back > 0.0 {
                g.fill(cx, cy, 1.0, 2.0, if hot { 0x1F1715 } else { 0x191B1B }, back);
            }
        }
    }
}

/// A routing button in the value view (right-click a routing button): the gain the strip has on that
/// bus in place of the bus name, no arrow. Lit like the plain button when the strip is sent to the bus.
pub fn route_value(g: &Gfx, wd: &Widget, v: f32, gain: f32, color: u32) {
    let on = v > 0.5;
    g.inside(Inside::Routing, |hex| g.rr(wd.x + 0.5, wd.y + 0.5, wd.w - 1.0, wd.h - 1.0, 7.0, hex, 1.0));
    g.rr_o(wd.x, wd.y, wd.w, wd.h, 7.0, if on { 1.3 } else { 1.0 }, if on { color } else { DIM }, 1.0);
    g.text(&format!("{gain:.1}"), wd.x, wd.y, wd.w + 1.0, wd.h, 13.0, BOLD | CT, if on { color } else { 0x5B7A96 }, CENTER);
}
