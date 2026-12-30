//! What the mouse points at while the settings window is open, and the small live picture of the deck in
//! that window. Both windows belong to one thread, so all of this is kept per thread.
//!
//! Pointing works in both directions: a point of the deck (or of its small picture) names the settings page
//! that changes it, and a setting names the areas of the deck it changes.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Graphics::Direct2D::{ID2D1GdiInteropRenderTarget, D2D1_DC_INITIALIZE_MODE_COPY};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject, SetBrushOrgEx, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HALFTONE, SRCCOPY,
};

use crate::draw::{Gfx, BOLD, CENTER};
use crate::layout::{BUS_METER_X, H, Kind, KnobStyle, Tog, W, Widget, CYAN, BLUE, SAND, HEADER_H, STRIP_X};
use crate::panelwin as page;
use crate::theme::SECTIONS;

pub type Area = (f32, f32, f32, f32);

/// Not one of the lit colours, so that no colour of the user's replaces it.
pub const MARK: u32 = 0x39FFA0;

#[derive(Clone, PartialEq, Default)]
pub struct Aim {
    pub name: String,
    pub areas: Vec<Area>,
    /// The settings page (place, section) and the colour on it that belongs to the point.
    pub page: (usize, usize),
    pub spot: Option<usize>,
    /// For a round knob: which of the pictures inside them it has (`layout::round_of`).
    pub round: Option<usize>,
    /// The mouse is on the deck itself.
    pub on_deck: bool,
}

/// The newest small picture: its number, size and pixels (B8G8R8X8).
#[derive(Default)]
pub struct Shot {
    pub number: u32,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The time between two small pictures.
const GAP: Duration = Duration::from_millis(120);

thread_local! {
    static AIM: RefCell<Option<Aim>> = const { RefCell::new(None) };
    static SHOT: RefCell<Shot> = const { RefCell::new(Shot { number: 0, width: 0, height: 0, pixels: Vec::new() }) };
    /// The size wanted (0 = the settings window is closed), and when the last one was made.
    static WANTED: Cell<u32> = const { Cell::new(0) };
    /// The controls that cannot be seen now: hidden, or under an open panel.
    static UNSEEN: RefCell<Vec<Area>> = const { RefCell::new(Vec::new()) };
    static MADE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// True when it changed.
pub fn set(aim: Option<Aim>) -> bool {
    AIM.with(|cell| {
        let changed = *cell.borrow() != aim;
        if changed {
            *cell.borrow_mut() = aim;
        }
        changed
    })
}

pub fn get() -> Option<Aim> {
    AIM.with(|cell| cell.borrow().clone())
}

/// These controls are not marked now. True when they are others than before.
pub fn unseen(areas: Vec<Area>) -> bool {
    UNSEEN.with(|cell| cell.replace(areas.clone()) != areas)
}

/// The mouse has left the deck: what it pointed at there is over.
pub fn left_deck() -> bool {
    AIM.with(|cell| cell.borrow().as_ref().is_some_and(|aim| aim.on_deck)) && set(None)
}

/// The settings window shows the deck `width` pixels wide (0: it is closed).
pub fn want(width: u32) {
    if WANTED.replace(width) != width {
        MADE.set(None);
    }
}

pub fn shot<R>(f: impl FnOnce(&Shot) -> R) -> R {
    SHOT.with(|cell| f(&cell.borrow()))
}

/// Takes the small picture from the deck's target, while it is being drawn. True when there is a new one.
pub unsafe fn shoot(g: &Gfx) -> bool {
    let width = WANTED.get();
    if width == 0 || MADE.get().is_some_and(|t| t.elapsed() < GAP) {
        return false;
    }
    let height = (width as f32 * H / W).round().max(1.0) as u32;
    let from = g.t.GetPixelSize();
    let from_height = ((from.width as f32 * H / W).round() as u32).min(from.height);
    let Ok(interop) = g.t.cast::<ID2D1GdiInteropRenderTarget>() else { return false };
    let Ok(source) = interop.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) else { return false };
    let mut made = false;
    let dc = CreateCompatibleDC(source);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: width as i32, biHeight: -(height as i32), biPlanes: 1, biBitCount: 32, ..Default::default() },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    if let Ok(bitmap) = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        let old = SelectObject(dc, bitmap);
        SetStretchBltMode(dc, HALFTONE);
        let _ = SetBrushOrgEx(dc, 0, 0, None);
        if StretchBlt(dc, 0, 0, width as i32, height as i32, source, 0, 0, from.width as i32, from_height as i32, SRCCOPY).as_bool() && !bits.is_null() {
            let _ = GdiFlush();
            let pixels = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
            SHOT.with(|cell| {
                let mut shot = cell.borrow_mut();
                // The same picture again (nothing moves on the deck): nothing to show anew.
                if (shot.width, shot.height) != (width, height) || shot.pixels != pixels {
                    let number = shot.number.wrapping_add(1);
                    *shot = Shot { number, width, height, pixels: pixels.to_vec() };
                    made = true;
                }
            });
        }
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap);
    }
    let _ = DeleteDC(dc);
    let _ = interop.ReleaseDC(None);
    MADE.set(Some(Instant::now()));
    made
}

/// Marks what is pointed at, on the deck.
pub fn draw(g: &Gfx) {
    let Some(aim) = get() else { return };
    if aim.areas.is_empty() && !aim.on_deck {
        return;
    }
    g.see_through(false);
    g.tints(None, None);
    g.thickness(1.0);
    outline(g, &aim.areas, 0.0, 0.0, 1.0);
    if let (true, Some((x, y, w, h))) = (aim.on_deck, aim.areas.first().copied()) {
        let text = format!("{}  -  middle click to change", aim.name);
        let wide = 40.0 + text.len() as f32 * 6.4;
        let left = (x + w / 2.0 - wide / 2.0).clamp(4.0, W - wide - 4.0);
        let top = if y > 28.0 { y - 26.0 } else { (y + h + 5.0).min(H - 24.0) };
        g.rr(left, top, wide, 20.0, 6.0, 0x101010, 0.94);
        g.rr_o(left, top, wide, 20.0, 6.0, 1.0, MARK, 1.0);
        g.text(&text, left, top, wide, 19.0, 12.0, BOLD, 0xFEFEFE, CENTER);
    }
}

/// The areas' outlines, moved by (dx, dy) and scaled by k.
pub fn outline(g: &Gfx, areas: &[Area], dx: f32, dy: f32, k: f32) {
    for (x, y, w, h) in UNSEEN.with(|cell| areas.iter().copied().filter(|area| !cell.borrow().contains(area)).collect::<Vec<_>>()) {
        g.rr_o(dx + (x - 2.0) * k, dy + (y - 2.0) * k, (w + 4.0) * k, (h + 4.0) * k, 5.0 * k.max(0.5), if k < 0.7 { 1.3 } else { 2.0 }, MARK, 1.0);
    }
}

const LOGO: [Area; 4] = [(12.0, 12.0, 49.0, 19.0), (12.0, 12.0, 49.0, 19.0), (64.0, 12.0, 52.0, 19.0), (128.0, 4.0, 80.0, 32.0)];
const BRAND: [Area; 6] = [(12.0, 12.0, 104.0, 19.0), LOGO[3], (378.0, 8.0, 160.0, 32.0), (540.0, 6.0, 55.0, 32.0), (600.0, 6.0, 190.0, 32.0), (228.0, 4.0, 104.0, 38.0)];
const CASSETTE: Area = (1156.0, 111.0, 236.0, 174.0);
const APPS: [Area; 3] = [(800.0, 105.0, 104.0, 240.0), (908.0, 345.0, 104.0, 100.0), (1021.0, 345.0, 104.0, 100.0)];

/// The areas of the controls `which` picks.
fn those(widgets: &[Widget], which: impl Fn(&Widget) -> bool) -> Vec<Area> {
    widgets.iter().filter(|w| which(w)).map(|w| (w.x, w.y, w.w, w.h)).collect()
}

fn pads(widgets: &[Widget]) -> Vec<Area> {
    those(widgets, |w| matches!(w.kind, Kind::Pad { .. } | Kind::Surround { .. }))
}

fn lit(widgets: &[Widget], colour: u32) -> Vec<Area> {
    those(widgets, |w| matches!(w.kind, Kind::Toggle { style, color, .. } if color == colour && !matches!(style, Tog::Bus | Tog::Box)))
}

fn named(widgets: &[Widget], name: &str) -> Vec<Area> {
    those(widgets, |w| matches!(w.kind, Kind::Toggle { label, .. } if label == name))
}

pub fn faders(widgets: &[Widget]) -> Vec<Area> {
    those(widgets, |w| matches!(w.kind, Kind::Fader { .. }))
}

pub fn meters() -> Vec<Area> {
    let strips = STRIP_X.map(|x| (x + 6.0, 497.0, 39.0, 249.0));
    let virt = [884.0, 994.0, 1104.0].map(|x| (x, 273.0, 17.0, 66.0));
    strips.into_iter().chain(virt).chain(BUS_METER_X.map(|x| (x, 604.0, 17.0, 143.0))).collect()
}

/// Where the panels of Comp., Gate and Denoiser open.
fn popups() -> Vec<Area> {
    (0..5).map(crate::detail::Details::area).collect()
}

fn separators() -> Vec<Area> {
    [158.0, 318.0, 477.0, 637.0, 797.0].map(|x| (x - 1.0, 100.0, 3.0, 645.0)).into_iter().chain([(1132.0, 2.0, 3.0, 764.0)]).collect()
}

/// One of the kinds of controls that have an outline, a text and a fill of their own.
fn group(widgets: &[Widget], n: usize) -> Vec<Area> {
    those(widgets, |w| group_of(&w.kind) == Some(n))
}

/// The kind a control belongs to: 0 = A1 to B3, 1 = the other buttons, 2 = HARDWARE OUT, 3 = round knobs,
/// 4 = External FX Return, 5 = Reverb and Delay, 6 = Menu and settings (see `knobs::Look::outlines`).
pub fn group_of(kind: &Kind) -> Option<usize> {
    Some(match kind {
        Kind::Toggle { style: Tog::Bus, .. } => 0,
        Kind::Toggle { style: Tog::Box, .. } => 5,
        Kind::Toggle { .. } | Kind::Mode { .. } => 1,
        Kind::DeviceOut { .. } => 2,
        Kind::Knob { style: KnobStyle::Tiny, .. } => 4,
        Kind::Knob { .. } => 3,
        Kind::Win(_) => 6,
        _ => return None,
    })
}

/// The place whose thickness the outlines of this kind of control have (see `Look::widths`).
pub fn place_of(kind: &Kind) -> Option<usize> {
    match kind {
        Kind::Fader { .. } => Some(crate::knobs::PLACE_FADERS),
        Kind::Pad { .. } => Some(crate::knobs::PLACE_PADS),
        Kind::Surround { .. } => Some(crate::knobs::PLACE_SURROUND),
        Kind::Action { .. } => Some(crate::knobs::PLACE_TAPE),
        _ => group_of(kind),
    }
}

/// What colour `n` of the settings window changes on the deck.
pub fn colour(widgets: &[Widget], n: usize) -> Vec<Area> {
    match n {
        2..=4 | 105 => faders(widgets),
        5..=9 => meters(),
        10 => pads(widgets),
        11 => separators(),
        12 | 118..=123 => vec![CASSETTE],
        13 | 112 => those(widgets, |w| matches!(w.kind, Kind::Action { .. })),
        14 | 100 | 108 => group(widgets, 0),
        15 => named(widgets, "Mute"),
        16 => named(widgets, "solo"),
        17 => lit(widgets, CYAN),
        18 => lit(widgets, BLUE),
        19 => lit(widgets, SAND),
        20..=22 => those(widgets, |w| matches!(w.kind, Kind::Mode { .. })),
        23 => those(widgets, |w| matches!(w.kind, Kind::Pad { .. })).into_iter().map(|(x, y, ..)| (x + 57.0, y - 9.0, 27.0, 8.0)).collect(),
        101 | 109 => group(widgets, 2),
        102 => group(widgets, 3).into_iter().chain(group(widgets, 4)).collect(),
        103 | 104 => APPS.to_vec(),
        106 => group(widgets, 3),
        107 => group(widgets, 4),
        110 => group(widgets, 1),
        111 => group(widgets, 5),
        113 => group(widgets, 6),
        114..=117 => vec![LOGO[n - 114]],
        124..=137 => group(widgets, (n - 124) % 7),
        138 => group(widgets, 3),
        139 => group(widgets, 5),
        140..=146 => popups(),
        147 | 148 | 150 => meters(),
        151 | 152 => those(widgets, |w| w.h < 20.0 && matches!(w.kind, Kind::Toggle { label: "EQ", .. })),
        153..=163 => vec![crate::recorder::Recorder::place(n)],
        149 => those(widgets, |w| matches!(w.kind, Kind::Pad { .. })),
        // All outlines, all text.
        _ => vec![(2.0, 2.0, W - 4.0, H - 4.0)],
    }
}

pub fn brand(n: usize) -> Vec<Area> {
    vec![BRAND[n.min(5)]]
}

/// What a page of the settings window is about.
pub fn of_page(widgets: &[Widget], place: usize, tab: usize) -> Vec<Area> {
    let join = |list: &[usize]| list.iter().flat_map(|n| group(widgets, *n)).collect::<Vec<_>>();
    if place == page::LOOK {
        return match tab {
            page::ROUTING => join(&[0]),
            page::BUTTONS => join(&[1]),
            page::OUTPUTS => join(&[2]),
            page::ROUNDS => join(&[3, 4]),
            page::FADERS => faders(widgets),
            page::METERS => meters(),
            page::PANELS => pads(widgets),
            page::EFFECTS => join(&[5, 6]),
            page::CASSETTE => vec![CASSETTE],
            page::CASSETTE_PARTS => vec![crate::recorder::Recorder::place(153), crate::recorder::Recorder::place(160)],
            page::APPS => APPS.to_vec(),
            page::DETAILS => popups(),
            page::SURROUND_TAB => those(widgets, |w| matches!(w.kind, Kind::Surround { .. })),
            page::HEADER => vec![(4.0, 2.0, 788.0, 42.0)],
            _ => Vec::new(),
        };
    }
    match place {
        0..=4 => those(widgets, |w| matches!(w.kind, Kind::Pad { strip, .. } if strip == place)),
        5..=12 => SECTIONS.get(place - 5).map(|(x, y, w, h)| (x + 3.0, y + 3.0, w - 6.0, h - 6.0)).into_iter().collect(),
        n if n == crate::theme::HANDLES => pads(widgets),
        n if n == crate::theme::KNOBS => faders(widgets),
        n if n == crate::theme::POPUPS => popups(),
        n if n >= crate::theme::EFFECT => those(widgets, |w| crate::layout::effect_of(w).is_some_and(|k| crate::theme::EFFECT + k == n)),
        n if n >= crate::theme::ROUND => those(widgets, |w| crate::layout::round_of(w).is_some_and(|k| crate::theme::ROUND + k == n)),
        _ => Vec::new(),
    }
}

/// The piece of the header at the point, and its colour if it has one of its own.
pub fn in_header(x: f32, y: f32) -> Option<(Area, Option<usize>)> {
    let on = |(ax, ay, w, h): &Area| x >= *ax && x < ax + w && y >= *ay && y < ay + h;
    if y >= HEADER_H {
        return None;
    }
    let logo = [(0, 115), (2, 116), (3, 117)].into_iter().find(|(k, _)| on(&LOGO[*k])).map(|(k, n)| (LOGO[k], Some(n)));
    logo.or_else(|| BRAND.iter().find(|a| on(a)).map(|a| (*a, None)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_and_every_part_has_its_place_on_the_deck() {
        let widgets = crate::layout::build(&mut crate::layout::Params::new());
        let inside = |areas: &[Area]| areas.iter().all(|(x, y, w, h)| *x >= 0.0 && *y >= 0.0 && x + w <= W && y + h <= H);
        for n in (0..24).chain(100..100 + crate::knobs::COLOURS.len()) {
            let areas = colour(&widgets, n);
            assert!(!areas.is_empty() && inside(&areas), "colour {n}");
        }
        for tab in (0..page::COMMON).chain([page::DETAILS, page::SURROUND_TAB, page::CASSETTE_PARTS]) {
            assert!(!of_page(&widgets, page::LOOK, tab).is_empty(), "section {tab}");
        }
        for place in 0..page::COUNT {
            assert!(!of_page(&widgets, place, 0).is_empty(), "place {place}");
        }
    }
}
