//! The "Panel Images" window: for each picture place of the deck (the five INTELLIPAN panels, the right
//! section, the virtual inputs, the stereo inputs together and each one alone), add pictures, switch
//! between them, remove one, set how see-through the place is, and move and resize the picture shown.
//! Opened from the main menu.
//!
//! The window is drawn with Direct2D in the deck's own look: the list of places on the left, and on the
//! right everything for the selected place (preview, buttons, sliders).
//!
//! Every change is sent to the owner window at once as `WM_PANEL`: wparam = place (0..COUNT) | action << 8,
//! lparam = the value. The owner answers with `set_caption`, `set_fit` and `set_picture`.

mod layerpage;
mod treatpage;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use windows::core::{s, w, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::{Gfx, BOLD, CENTER, LEFT, RIGHT};
use crate::{aim, bundle, knobs};
use crate::layout::{GREEN, LIT};
use crate::theme::{slot_of, FitOf, Theme, Trouble, DEFAULT_FIT};
use crate::treat;
use crate::turn::Turn;
pub use layerpage::{set_layers, LayerRows};

pub const WM_PANEL: u32 = WM_APP + 0x61;
/// Asks the owner window to open this window (what the menu entry does; also used for testing).
pub const WM_PANEL_OPEN: u32 = WM_APP + 0x62;
/// Asks the owner what is at a point of the deck (lparam = x | y << 16): the answer is in `aim::get`.
pub const WM_PANEL_AT: u32 = WM_APP + 0x63;
// Actions. 0 = opacity (lparam 0..100).
/// A picture was chosen to be added (fetch it with `take_picked`).
pub const CHOSEN: usize = 1;
/// Remove the picture shown.
pub const REMOVE: usize = 2;
pub const PREVIOUS: usize = 3;
pub const NEXT: usize = 4;
/// Move the picture shown: lparam = -100..100, percent of the place's width / height.
pub const MOVE_X: usize = 5;
pub const MOVE_Y: usize = 6;
/// Size of the picture shown: lparam = percent, 100 = it just fills the place.
pub const SIZE: usize = 7;
/// Back to the middle and 100%.
pub const RESET: usize = 8;
/// This place was selected: the owner answers with what it holds.
pub const SELECT: usize = 9;
/// What is done to the shown picture's pixels: number k of treat.rs is action TREAT + k, lparam = its value.
/// One more: no filters.
pub const TREAT: usize = 300;
pub const PLAIN_TONE: usize = TREAT + treat::COUNT;
/// How much of its background is cut away, and the background's colour.
pub const CUT: usize = TREAT + treat::CUT1;
pub const KEY: usize = TREAT + treat::KEY1;
/// Brightness of the picture shown: lparam = 10..150.
pub const BRIGHT: usize = 12;

/// Which value of a picture's fit an action sets.
pub fn fit_of(action: usize) -> Option<usize> {
    match action {
        MOVE_X => Some(0),
        MOVE_Y => Some(1),
        SIZE => Some(2),
        BRIGHT => Some(5),
        0 => Some(6),
        TREAT..PLAIN_TONE => Some(slot_of(action - TREAT)),
        _ => None,
    }
}
/// Place LOOK: thickness of the lines in percent; colour of the outlines / of the text (lparam = 0xRRGGBB);
/// both colours back to Voicemeeter's; the deck window back to its own size.
pub const LINES: usize = 13;
pub const OUTLINES: usize = 14;
pub const TEXT_COLOUR: usize = 15;
pub const RESET_COLOURS: usize = 16;
pub const RESET_SIZE: usize = 17;
/// Place LOOK: the faders' colour, lparam = 0xRRGGBB.
pub const FADER: usize = 18;
/// Place LOOK: the colour of the faders' outline, ring and caption, lparam = 0xRRGGBB.
pub const FADER_LINE: usize = 19;
/// Place LOOK: one colour back to its own: lparam = 0 outlines, 1 text, 2 fader fill, 3 fader line.
pub const RESET_ONE: usize = 20;
/// Place LOOK: the meters' lit cells and their backing, lparam = 0xRRGGBB.
pub const METER: usize = 21;
pub const METER_BACK: usize = 22;
/// Place LOOK: the "Fader Gain" caption, and the frame of the meters, lparam = 0xRRGGBB.
pub const FADER_TEXT: usize = 23;
pub const METER_FRAME: usize = 24;
/// Place LOOK: switch the strips' meters between Voicemeeter's cells and the plain bars.
pub const METER_STYLE: usize = 25;
/// Place LOOK, for the bars: the colour between the marks (lparam = 0xRRGGBB), the opacity of their
/// background and the brightness of their colours (lparam = percent).
pub const METER_MID: usize = 26;
pub const METER_OPACITY: usize = 27;
pub const METER_BRIGHT: usize = 28;
/// Place LOOK, for the bars: the colour above the 0 dB mark, lparam = 0xRRGGBB.
pub const METER_TOP: usize = 29;
/// Place LOOK: show / hide the header's logo and names.
pub const BRAND: usize = 30;
/// Place LOOK: the colour of the panels' handles, lparam = 0xRRGGBB.
pub const HANDLE: usize = 31;
/// Place LOOK: the colours of the separator lines, the cassette's outline and its buttons
/// (lparam = 0xRRGGBB), and show / hide one of the three (lparam = 0, 1, 2).
pub const SEP: usize = 32;
pub const TAPE_EDGE: usize = 33;
pub const TAPE_BTN: usize = 34;
pub const TOGGLE: usize = 35;
/// Place LOOK: size of the panels' handles, lparam = 10..400 percent.
pub const HANDLE_SIZE: usize = 36;
/// Place LOOK: lit colour n (0..6) is action LIT_FIRST + n, lparam = 0xRRGGBB.
pub const LIT_FIRST: usize = 37;
/// Place LOOK: the separator lines' thickness (percent) and opacity (percent).
pub const SEP_THICK: usize = 43;
pub const SEP_OPACITY: usize = 44;
/// Place LOOK: shows or hides a piece of the surround panels, lparam = which (0 corner squares, 1 square frame, 2 outer outline).
pub const SURROUND: usize = 45;
/// Place LOOK: the three colours of the buses' mode buttons are actions LIT_MORE..LIT_MORE + 3, lparam = 0xRRGGBB.
pub const LIT_MORE: usize = 46;
/// Place LOOK: the colour of the three small marks above each INTELLIPAN panel, lparam = 0xRRGGBB.
pub const MARKS: usize = 49;
/// Place LOOK: how fast the meters fall after a peak, lparam = percent (10..400).
pub const METER_FALL: usize = 50;
/// Place LOOK: seconds until the deck stops drawing after the user turned to another program, lparam = 0..60.
pub const SLEEP_AFTER: usize = 51;
/// Place LOOK: the saved themes, lparam = 0..5 save theme n, 5..10 load theme n - 5, 10 a new theme.
pub const PRESET: usize = 52;
/// Place BACKGROUND: the free pictures (layers.rs). Add one (fetch it with `take_picked`); choose, move
/// up, move down, show / hide or remove one (lparam = its place in the list).
pub const LAYER_ADD: usize = 140;
pub const LAYER_PICK: usize = 141;
pub const LAYER_UP: usize = 142;
pub const LAYER_DOWN: usize = 143;
pub const LAYER_SHOW: usize = 144;
pub const LAYER_REMOVE: usize = 145;
/// The chosen one: its opacity and size (lparam = percent), back to the middle; and "Move pictures" on or
/// off (lparam = 1 or 0).
pub const LAYER_OPACITY: usize = 146;
pub const LAYER_SIZE: usize = 147;
pub const LAYER_RESET: usize = 148;
pub const LAYER_MOVE: usize = 149;
/// What is done to the chosen one's pixels, as with `TREAT` and `PLAIN_TONE`.
pub const LAYER_TREAT: usize = 330;
pub const LAYER_PLAIN_TONE: usize = LAYER_TREAT + treat::COUNT;
/// Place LOOK: this window has another size now (see `percent`): to be saved.
pub const SETTINGS_SIZE: usize = 152;
/// Place BACKGROUND: the colour of the deck itself (lparam = 0xRRGGBB), and Voicemeeter's own again.
pub const BASE: usize = 153;
pub const BASE_RESET: usize = 154;
/// Place BACKGROUND: brightness, and place (-100..100, percent of the deck) of the chosen free picture.
pub const LAYER_BRIGHT: usize = 155;
pub const LAYER_X: usize = 156;
pub const LAYER_Y: usize = 157;
/// The part of it that is shown: `Crop::pack`.
pub const LAYER_CROP: usize = 360;
/// Place BACKGROUND: write the settings to their file now, and use the settings of a shared theme (`take_picked`).
pub const SAVE_NOW: usize = 158;
pub const OPEN_THEME: usize = 159;

/// Added to a place in `WM_PANEL`: the action is for all the places that belong together with it (`members`).
pub const ALL: usize = 0x80;
/// The picture as it was before a colour was tried in the colour window (`take_before`), or with `ALL` the pictures.
/// lparam 1: the chosen free picture.
pub const PUT_BACK: usize = 900;

pub const SIZE_MIN: isize = 10;
pub const SIZE_MAX: isize = 400;

/// The picture places, in the order of `Theme::panels`.
pub const LABELS: [&str; crate::theme::PLACES] = [
    "INTELLIPAN panel 1",
    "INTELLIPAN panel 2",
    "INTELLIPAN panel 3",
    "INTELLIPAN panel 4",
    "INTELLIPAN panel 5",
    "Right section (Hardware Out)",
    "Virtual Inputs section",
    "Stereo Inputs 1-5 (one picture)",
    "Stereo Input 1 strip",
    "Stereo Input 2 strip",
    "Stereo Input 3 strip",
    "Stereo Input 4 strip",
    "Stereo Input 5 strip",
    "Panel handles (the small squares)",
    "Fader knobs (inside their shape)",
    "Comp., Gate, Denoiser panels",
    "Round knobs of Stereo Input 1",
    "Round knobs of Stereo Input 2",
    "Round knobs of Stereo Input 3",
    "Round knobs of Stereo Input 4",
    "Round knobs of Stereo Input 5",
    "Round knobs of the Virtual Inputs",
    "FX RET. knobs",
    "External FX Return knobs",
    "Reverb button",
    "Delay button",
];
/// The first and the last place inside the round knobs.
const ROUND: usize = crate::theme::ROUND;
const ROUND_LAST: usize = EFFECT - 1;
/// The first and the last place inside the Reverb and Delay buttons.
const EFFECT: usize = crate::theme::EFFECT;
const EFFECT_LAST: usize = EFFECT + crate::theme::EFFECTS - 1;
/// Which of these the "Round knobs" section shows: the one last pointed at.
static ROUND_AT: AtomicUsize = AtomicUsize::new(0);
/// The handles' place: listed with the INTELLIPAN panels.
const HANDLES: usize = crate::theme::HANDLES;
/// The place inside the faders' knobs, listed below it.
const KNOBS: usize = crate::theme::KNOBS;
/// The panels a right click on Comp., Gate and Denoiser opens.
const POPUPS: usize = crate::theme::POPUPS;
pub const COUNT: usize = LABELS.len();
/// Two more entries of the list, which are not picture places: the main background picture, and the
/// colours and line thickness of the whole deck.
pub const BACKGROUND: usize = COUNT;
pub const LOOK: usize = COUNT + 1;
pub const TOTAL: usize = COUNT + 2;
/// The entries from top to bottom.
/// The five panels are one entry of the list, and so are the five strips: which of the five is picked
/// with the numbers beside the title.
/// The list on the left, from top to bottom: the place an entry opens, and for "Colours and lines" its section.
const LIST: [(usize, usize); 26] = [
    (BACKGROUND, 0), (BACKGROUND, 1), (LOOK, COMMON),
    (0, 0), (5, 0), (6, 0), (7, 0), (8, 0), (HANDLES, 0), (KNOBS, 0), (ROUND, 0), (EFFECT, 0), (POPUPS, 0),
    (LOOK, ROUTING), (LOOK, BUTTONS), (LOOK, OUTPUTS), (LOOK, ROUNDS), (LOOK, DETAILS), (LOOK, FADERS), (LOOK, METERS), (LOOK, PANELS), (LOOK, SURROUND_TAB), (LOOK, EFFECTS), (LOOK, CASSETTE), (LOOK, APPS), (LOOK, HEADER),
];

fn list_rect(n: usize) -> Rc {
    let (x, y, k, step) = match n {
        0..=2 => (GROUPS[0].1, GROUPS[0].2, n, 21.5),
        3..=12 => (GROUPS[1].1, GROUPS[1].2, n - 3, 21.5),
        _ => (GROUPS[2].1, GROUPS[2].2, n - 13, 25.0),
    };
    (x, y + step * k as f32, LW / 2.0 - 14.0, step - 2.0)
}

/// On the General page: the themes (0..5 save, 5..10 load, 10 a new theme, 11 share, 12 open a shared one).
const PRESETS: usize = 14;
/// The one of them that brings back the look from before the last Load, New theme or Open shared.
pub const UNDO: isize = 13;
fn preset_rect(n: usize) -> Rc {
    let w = (RW - 24.0) / 5.0;
    match n {
        0..=4 => (RX + (w + 6.0) * n as f32, 489.0, w, 27.0),
        5..=9 => (RX + (w + 6.0) * (n - 5) as f32, 519.0, w, 27.0),
        13 => (RX + 372.0, 468.0, 154.0, 19.0),
        _ => (RX + 133.0 * (n - 10) as f32, 549.0, 127.0, 28.0),
    }
}
/// The window size button.
const SIZE_BTN: Rc = (RX + 399.0, 549.0, 127.0, 28.0);
/// The top of the "Sleep after" slider on the General page.
const SLEEP_Y: f32 = 580.0;
/// There too: the row of the deck's own colour.
const BASE_Y: f32 = 429.0;
/// The General page has a lower preview: how much higher what follows it stands, and the buttons under the sliders.
const LOWER: (f32, f32) = (96.0, 108.0);

/// The list entry a place belongs to.
fn entry_of(i: usize) -> usize {
    match i {
        0..=4 => 0,
        8..=12 => 8,
        ROUND..=ROUND_LAST => ROUND,
        EFFECT..=EFFECT_LAST => EFFECT,
        _ => i,
    }
}

/// The first place of an entry that stands for several, and how many they are; else none.
fn several(i: usize) -> Option<(usize, usize)> {
    match i {
        0..=4 => Some((0, 5)),
        8..=12 => Some((8, 5)),
        ROUND..=ROUND_LAST => Some((ROUND, crate::theme::ROUNDS)),
        EFFECT..=EFFECT_LAST => Some((EFFECT, crate::theme::EFFECTS)),
        _ => None,
    }
}

/// The places that belong together with place `i`.
pub fn members(i: usize) -> std::ops::Range<usize> {
    several(i).map_or(i..i + 1, |(first, n)| first..first + n)
}

/// The button "All" beside those that pick one of the places from `first` on, if they have one.
fn all_chip(first: usize) -> Option<Rc> {
    match first {
        ROUND => Some(round_all(14.0, 26.0)),
        EFFECT => None,
        _ => Some((RX + 339.0, 14.0, 36.0, 26.0)),
    }
}

/// The buttons beside the title that pick one of several: the numbers 1..5, and the other round knobs by name.
fn chip_rect(first: usize, k: usize) -> Rc {
    match first {
        ROUND => round_chip(k, 14.0, 26.0),
        EFFECT => (RX + 148.0 + 74.0 * k as f32, 14.0, 70.0, 26.0),
        _ => (RX + 184.0 + 31.0 * k as f32, 14.0, 27.0, 26.0),
    }
}

fn round_chip(k: usize, y: f32, h: f32) -> Rc {
    match k {
        0..=4 => (RX + 134.0 + 29.0 * k as f32, y, 25.0, h),
        _ => (RX + 319.0 + 69.0 * (k - 5) as f32, y, 65.0, h),
    }
}

fn round_all(y: f32, h: f32) -> Rc {
    (RX + 279.0, y, 34.0, h)
}

fn chip_name(first: usize, k: usize) -> String {
    match k {
        _ if first == EFFECT => ["Reverb", "Delay"][k.min(1)].to_string(),
        5.. if first == ROUND => ["Virtual", "FX RET.", "Ext. FX"][(k - 5).min(2)].to_string(),
        _ => (k + 1).to_string(),
    }
}

/// The place whose picture the "Round knobs" section shows.
fn round_place() -> usize {
    (ROUND + ROUND_AT.load(Ordering::Relaxed)).min(ROUND_LAST)
}

/// A round knob was pointed at: its picture is the one that section shows.
pub fn pick_round(k: Option<usize>) {
    if let Some(k) = k {
        ROUND_AT.store(k, Ordering::Relaxed);
    }
}

fn title(i: usize) -> &'static str {
    match i {
        BACKGROUND => "Background and themes",
        LOOK => "Colours and lines",
        0..=4 => "INTELLIPAN panel",
        8..=12 => "Stereo Input strip",
        ROUND..=ROUND_LAST => "Round knobs",
        EFFECT..=EFFECT_LAST => "Reverb, Delay",
        _ => LABELS[i],
    }
}

fn short(i: usize) -> &'static str {
    match i {
        BACKGROUND => "Background and themes",
        LOOK => "Colours and lines",
        0 => "INTELLIPAN panels (1-5)",
        8 => "Stereo Input strips (1-5)",
        ROUND => "Round knobs",
        EFFECT => "Reverb, Delay buttons",
        _ => SHORT[i],
    }
}

fn list_name(n: usize) -> &'static str {
    match LIST[n] {
        (LOOK, tab) => TABS[tab].0,
        (BACKGROUND, 1) => "Free pictures",
        (place, _) => short(place),
    }
}

/// The short names in the list on the left.
const SHORT: [&str; COUNT] = [
    "Panel 1",
    "Panel 2",
    "Panel 3",
    "Panel 4",
    "Panel 5",
    "Right section",
    "Virtual Inputs",
    "Stereo Inputs 1-5 together",
    "Stereo Input 1",
    "Stereo Input 2",
    "Stereo Input 3",
    "Stereo Input 4",
    "Stereo Input 5",
    "Handles (squares)",
    "Fader knobs",
    "Comp., Gate, Denoiser",
    "Round knobs 1",
    "Round knobs 2",
    "Round knobs 3",
    "Round knobs 4",
    "Round knobs 5",
    "Round knobs, Virtual",
    "FX RET.",
    "External FX",
    "Reverb",
    "Delay",
];
/// The groups of the list: heading, X and Y of its first entry.
const GROUPS: [(&str, f32, f32); 3] = [("Whole mixer", LX + 8.0, 334.0), ("Pictures", LX + 8.0, 428.0), ("Parts of the mixer", LX + LW / 2.0 + 6.0, 334.0)];

// The layout, in units of one pixel at 100% DPI.
const CW: f32 = 1132.0;
const CH: f32 = 680.0;
/// The list on the left: X and width.
const LX: f32 = 12.0;
const LW: f32 = 562.0;
/// The small live picture of the deck over the list, and the line under it.
const VIEW: Rc = (LX + 10.0, 22.0, LW - 20.0, (LW - 20.0) * crate::layout::H / crate::layout::W);
const VIEW_TEXT: Rc = (LX + 10.0, 278.0, LW - 20.0, 22.0);
/// The selected place's part on the right: X and width.
const RX: f32 = 590.0;
const RW: f32 = 526.0;
const PREVIEW: Rc = (RX, 50.0, RW, 190.0);
const PREV: Rc = (RX, 248.0, 34.0, 28.0);
const NEXT_BTN: Rc = (RX + RW - 34.0, 248.0, 34.0, 28.0);
const ADD: Rc = (RX, 286.0, 259.0, 30.0);
const REMOVE_BTN: Rc = (RX + 267.0, 286.0, 259.0, 30.0);
const SLIDER_STEP: f32 = 32.0;
/// The sliders' track: X and width.
const TRACK_X: f32 = RX + 160.0;
const TRACK_W: f32 = 290.0;
const RESET_BTN: Rc = (RX, 502.0, 158.0, 28.0);
/// On the "Colours and lines" page: the four colours (name, what it is without a colour of the user's),
/// each in a row of its own with its swatch, "Change..." and "Reset"; and the window size button.
const LOOK_COLOURS: [(&str, &str); 24] = [
    ("Buttons and outlines", "Voicemeeter's own"),
    ("Text and numbers", "Voicemeeter's own"),
    ("Fader fill", "not filled"),
    ("Fader line and ring", "as the outlines"),
    ("\"Fader Gain\" text", "as the fader line"),
    ("Level: low part (below the lines)", "sky blue"),
    ("Level: middle (between the lines)", "bars: green, cells: like the low part"),
    ("Level: top part (above the top line)", "red"),
    ("Meter background", "dark"),
    ("Meter frame", "none"),
    ("Handles (square, dot, corners)", "Voicemeeter's own"),
    ("Separator lines", "Voicemeeter's own"),
    ("Cassette outline", "Voicemeeter's own"),
    ("Cassette buttons", "Voicemeeter's own"),
    ("A1-B3 when on", "green"),
    ("Mute", "red"),
    ("Solo", "yellow"),
    ("Mono, M.C, K, EQ, Post, VBAN", "light blue"),
    ("EQ of the buses", "blue"),
    ("SEL", "sand"),
    ("Bus mode: Normal and the mixes", "light blue"),
    ("Bus mode: Composite", "orange"),
    ("Bus mode: single channels", "yellow"),
    ("Three small marks above the panels", "as the outlines (red stays red)"),
];
/// One control of a section of the "Colours and lines" page: colour n, slider k, or a button.
#[derive(Clone, Copy)]
enum Item {
    /// (The colours from `knobs::COLOUR_FIRST` on are those of knobs.rs.)
    Colour(usize),
    /// The choice of the knobs' shape.
    Shapes,
    Tracks,
    Slide(usize),
    Btn(Hit),
}
/// The sections of that page: the tab's name, what it holds from top to bottom, and a note below.
const TABS: [(&str, &[Item], &str); 15] = [
    ("A1-B3 buttons", &[Item::Colour(108), Item::Colour(124), Item::Colour(131), Item::Colour(14), Item::Colour(100), Item::Slide(12)], "The A1 to B3 buttons of every strip, and beside the cassette."),
    ("mono, solo, Mute, EQ, modes", &[Item::Colour(110), Item::Colour(125), Item::Colour(132), Item::Colour(151), Item::Colour(152), Item::Colour(17), Item::Colour(16), Item::Colour(15), Item::Colour(18), Item::Colour(19), Item::Colour(20), Item::Colour(21), Item::Colour(22), Item::Slide(13)], ""),
    ("HARDWARE OUT buttons", &[Item::Colour(109), Item::Colour(126), Item::Colour(133), Item::Colour(101), Item::Slide(14)], "The A1 to A5 buttons at the top right."),
    ("Round knobs", &[Item::Colour(106), Item::Colour(127), Item::Colour(134), Item::Colour(138), Item::Colour(102), Item::Colour(107), Item::Colour(128), Item::Slide(15), Item::Slide(16)], ""),
    ("Faders", &[Item::Colour(105), Item::Colour(2), Item::Colour(3), Item::Colour(4), Item::Shapes, Item::Tracks, Item::Slide(19), Item::Slide(8), Item::Btn(Hit::KnobValue)], ""),
    ("Level meters", &[Item::Colour(5), Item::Colour(6), Item::Colour(7), Item::Colour(8), Item::Colour(150), Item::Slide(26), Item::Slide(27), Item::Colour(9), Item::Slide(1), Item::Slide(2), Item::Slide(6), Item::Btn(Hit::Style), Item::Colour(147), Item::Colour(148), Item::Slide(10)], "Meter background 0 % = no background. Fall speed: how fast a meter drops when the sound stops."),
    ("INTELLIPAN lines, handles", &[Item::Colour(10), Item::Colour(23), Item::Slide(3), Item::Btn(Hit::Toggle(3)), Item::Slide(20), Item::Colour(149), Item::Slide(11), Item::Slide(25)], "Hidden handles still work when dragged."),
    ("Reverb, Delay, Menu", &[Item::Colour(111), Item::Colour(129), Item::Colour(136), Item::Colour(139), Item::Colour(113), Item::Colour(130), Item::Colour(137), Item::Slide(17), Item::Slide(18)], "Menu, settings and the window buttons at the top right."),
    ("Cassette", &[Item::Colour(118), Item::Colour(119), Item::Colour(120), Item::Colour(121), Item::Colour(122), Item::Colour(123), Item::Colour(12), Item::Btn(Hit::Toggle(1)), Item::Colour(112), Item::Colour(13), Item::Btn(Hit::Toggle(2)), Item::Slide(21)], "Hidden cassette buttons still work when clicked."),
    ("App list", &[Item::Colour(103), Item::Colour(104), Item::Slide(22)], "The programs under the virtual inputs, with their volume."),
    ("Header", &[Item::Colour(114), Item::Colour(115), Item::Colour(116), Item::Colour(117), Item::Btn(Hit::Brand(0)), Item::Btn(Hit::Brand(1)), Item::Btn(Hit::Brand(2)), Item::Btn(Hit::Brand(3)), Item::Btn(Hit::Brand(4)), Item::Btn(Hit::Brand(5))], "The pieces of the strip at the top of the deck."),
    ("All text, outlines, separators", &[Item::Colour(1), Item::Colour(0), Item::Slide(0), Item::Colour(11), Item::Btn(Hit::Toggle(0)), Item::Slide(4), Item::Slide(5)], "For everything that has no colour or line thickness of its own on its page."),
    ("Comp., Gate, Denoiser panels", &[Item::Colour(140), Item::Colour(141), Item::Colour(142), Item::Colour(143), Item::Colour(144), Item::Colour(145), Item::Colour(146), Item::Slide(23), Item::Slide(9)], ""),
    ("Front / Rear panels", &[Item::Btn(Hit::Surround(0)), Item::Btn(Hit::Surround(1)), Item::Btn(Hit::Surround(2)), Item::Slide(24)], "The panels of AUX and VAIO3. Colour and size of their handles: \"INTELLIPAN lines, handles\"."),
    ("Cassette", &[Item::Colour(153), Item::Colour(154), Item::Colour(155), Item::Colour(156), Item::Colour(157), Item::Colour(158), Item::Colour(159), Item::Colour(160), Item::Colour(161), Item::Colour(162), Item::Colour(163)], "Input: the small red display at the right. Level: the small cells at the left."),
];
/// Their numbers.
pub const ROUTING: usize = 0;
pub const BUTTONS: usize = 1;
pub const OUTPUTS: usize = 2;
pub const ROUNDS: usize = 3;
pub const FADERS: usize = 4;
pub const METERS: usize = 5;
pub const PANELS: usize = 6;
pub const EFFECTS: usize = 7;
pub const CASSETTE: usize = 8;
pub const APPS: usize = 9;
pub const HEADER: usize = 10;
pub const COMMON: usize = 11;
pub const DETAILS: usize = 12;
pub const SURROUND_TAB: usize = 13;
/// The second part of the Cassette page: its state box and its level display.
pub const CASSETTE_PARTS: usize = 14;

/// The section whose entry of the list stands for section `tab`.
fn listed(tab: usize) -> usize {
    if tab == CASSETTE_PARTS { CASSETTE } else { tab }
}

/// The two parts of the Cassette page: buttons beside its title.
const PARTS: [(usize, &str); 2] = [(CASSETTE, "Cassette, buttons"), (CASSETTE_PARTS, "Input, level")];
fn part_rect(k: usize) -> Rc {
    (RX + 246.0 + 142.0 * k as f32, 14.0, 138.0, 26.0)
}
const ITEMS_Y: f32 = 56.0;

/// The items of a section with the Y of each, and the Y below the last.
fn tab_layout(tab: usize) -> (Vec<(Item, f32)>, f32) {
    let mut y = ITEMS_Y;
    let mut out = Vec::new();
    for item in TABS[tab.min(TABS.len() - 1)].1 {
        out.push((*item, y));
        y += match item {
            // These pages hold much: their items stand closer.
            Item::Colour(_) if tab == FADERS || tab == METERS || tab == BUTTONS => 40.0,
            Item::Slide(_) if tab == FADERS || tab == METERS || tab == BUTTONS => 32.0,
            Item::Shapes if tab == FADERS => 92.0,
            Item::Tracks if tab == FADERS => 42.0,
            Item::Btn(_) if tab == FADERS || tab == METERS => 34.0,
            Item::Colour(_) => 44.0,
            Item::Slide(_) => 38.0,
            Item::Btn(_) => 40.0,
            Item::Shapes => 94.0,
            Item::Tracks => 46.0,
        };
    }
    (out, y)
}

/// The picture box of the handles' section of "Colours and lines": preview and buttons.
const BOX_Y: f32 = 464.0;
const BOX_PREVIEW: Rc = (RX, BOX_Y + 24.0, 170.0, 128.0);
const BOX_ADD: Rc = (RX + 186.0, BOX_Y + 52.0, 166.0, 30.0);
const BOX_REMOVE: Rc = (RX + 360.0, BOX_Y + 52.0, 166.0, 30.0);
const BOX_PREV: Rc = (RX + 186.0, BOX_Y + 90.0, 34.0, 28.0);
const BOX_NEXT: Rc = (RX + 226.0, BOX_Y + 90.0, 34.0, 28.0);
const BOX_MORE: Rc = (RX + 268.0, BOX_Y + 90.0, 258.0, 28.0);
/// The section that holds it, and the one with the same box for the picture in the knobs.
const HANDLES_TAB: usize = PANELS;
const FADERS_TAB: usize = FADERS;

/// The place whose picture the box of a section is for.
fn boxed(tab: usize) -> Option<usize> {
    match tab {
        HANDLES_TAB => Some(HANDLES),
        FADERS_TAB => Some(KNOBS),
        DETAILS => Some(POPUPS),
        ROUNDS => Some(round_place()),
        _ => None,
    }
}

/// The shapes of the faders' track and of their knobs, side by side; `top`: of their item.
fn track_rect(k: usize, top: f32) -> Rc {
    (RX + 88.7 * k as f32, top, 82.7, 36.0)
}

fn shape_rect(k: usize, top: f32) -> Rc {
    (RX + 76.0 * k as f32, top + 26.0, 70.0, 62.0)
}

/// On the picture pages of the handles and the knobs: the button to their section of "Colours and lines".
const JUMP_BTN: Rc = (RX, 590.0, 360.0, 30.0);
/// The same on the pages of the INTELLIPAN panels, under their notes.
const PANEL_JUMP: Rc = (RX, 641.0, 360.0, 28.0);
fn jump_rect(place: usize) -> Rc {
    if place < 5 { PANEL_JUMP } else { JUMP_BTN }
}

fn button_rect(y: f32) -> Rc {
    (RX, y + 2.0, 320.0, 30.0)
}
/// The action that sets each of them, and the colour its dialog starts with when none is set.
const LOOK_SET: [(usize, u32); 24] = [(OUTLINES, crate::draw::DIM), (TEXT_COLOUR, 0xFFFFFF), (FADER, GREEN), (FADER_LINE, 0xFFFFFF), (FADER_TEXT, 0xFFFFFF), (METER, 0x84AFB8), (METER_MID, GREEN), (METER_TOP, 0xE03C31), (METER_BACK, 0x000000), (METER_FRAME, 0xFFFFFF), (HANDLE, 0x6F8CA0), (SEP, 0x5A6D7E), (TAPE_EDGE, 0x8A96A2), (TAPE_BTN, 0x7E94A5), (LIT_FIRST, LIT[0]), (LIT_FIRST + 1, LIT[1]), (LIT_FIRST + 2, LIT[2]), (LIT_FIRST + 3, LIT[3]), (LIT_FIRST + 4, LIT[4]), (LIT_FIRST + 5, LIT[5]), (LIT_MORE, LIT[6]), (LIT_MORE + 1, LIT[7]), (LIT_MORE + 2, LIT[8]), (MARKS, 0x6F8CA0)];

/// Colour `n` of the "Colours and lines" row (-1 = none of the user's).
fn look_colour(row: &Row, n: usize) -> i32 {
    match n {
        knobs::COLOUR_FIRST.. => row.knob.colour(n - knobs::COLOUR_FIRST).map_or(-1, |c| c as i32),
        0..=3 => row.fit[n + 1],
        4 => row.extra[0],
        5 => row.extra[1],
        6 => row.extra[5],
        7 => row.extra[8],
        8 => row.extra[2],
        9 => row.extra[3],
        14..=19 => row.extra[n + 5],
        20..=22 => row.extra[n + 8],
        23 => row.extra[31],
        _ => row.extra[n.clamp(10, 13)],
    }
}
/// Its name, and what it is without a colour of the user's.
fn look_name(n: usize) -> (&'static str, &'static str) {
    if n >= knobs::COLOUR_FIRST { knobs::COLOURS[n - knobs::COLOUR_FIRST] } else { LOOK_COLOURS[n] }
}

/// The action that sets it, and the colour its dialog starts with when none is set.
fn look_set(n: usize) -> (usize, u32) {
    match n.checked_sub(knobs::COLOUR_FIRST) {
        Some(k) => (knobs::set_action(k), knobs::COLOUR_START[k]),
        None => LOOK_SET[n],
    }
}

/// The action and value that take the user's colour away again.
fn look_reset(n: usize) -> (usize, isize) {
    match n.checked_sub(knobs::COLOUR_FIRST) {
        Some(k) => (knobs::ARROW_RESET, k as isize),
        None => (RESET_ONE, n as isize),
    }
}

/// The colours with a show / hide button of their own in the row: the arrows of the routing buttons, and of
/// the HARDWARE OUT buttons.
fn row_switch(n: usize) -> Option<Hit> {
    match n.checked_sub(knobs::COLOUR_FIRST)? {
        0 => Some(Hit::Surround(3)),
        1 => Some(Hit::OutArrows),
        49 => Some(Hit::PadLines),
        50 => Some(Hit::MeterEdge),
        56 => Some(Hit::StateBack),
        _ => None,
    }
}

/// What the show / hide buttons hide: separator lines, cassette outline, cassette buttons, handles.
const LOOK_TOGGLES: [&str; 4] = ["Separator lines", "Cassette outline", "Cassette buttons", "Panel handles"];

fn colour_row(y: f32) -> Rc {
    (RX, y, RW, 38.0)
}

fn swatch_rect(y: f32) -> Rc {
    (RX + 10.0, y + 6.0, 46.0, 26.0)
}

/// The three buttons of a colour's row: the eyedropper, "Change..." and "Reset".
fn colour_pick(y: f32) -> Rc {
    (RX + RW - 212.0, y + 6.0, 32.0, 26.0)
}

fn colour_change(y: f32) -> Rc {
    (RX + RW - 174.0, y + 6.0, 90.0, 26.0)
}

fn colour_switch(y: f32) -> Rc {
    (RX + RW - 290.0, y + 6.0, 72.0, 26.0)
}

fn colour_reset(y: f32) -> Rc {
    (RX + RW - 78.0, y + 6.0, 70.0, 26.0)
}

/// A slider: its name, the action sent to the owner, range, default, what one notch of the mouse wheel
/// changes, and how its value is written (0 = percent, 1 = signed around a middle 0, 2 = "off" at 0,
/// 5 = as 1, in degrees).
struct Slide {
    name: &'static str,
    action: usize,
    low: i32,
    high: i32,
    default: i32,
    wheel: i32,
    style: u8,
}
const PLACE_SLIDES: [Slide; 6] = [
    Slide { name: "Opacity", action: 0, low: 0, high: 100, default: 100, wheel: 2, style: 0 },
    Slide { name: "Brightness", action: BRIGHT, low: 10, high: 150, default: 100, wheel: 5, style: 0 },
    Slide { name: "Left / right", action: MOVE_X, low: -100, high: 100, default: 0, wheel: 1, style: 1 },
    Slide { name: "Up / down", action: MOVE_Y, low: -100, high: 100, default: 0, wheel: 1, style: 1 },
    Slide { name: "Size", action: SIZE, low: SIZE_MIN as i32, high: SIZE_MAX as i32, default: 100, wheel: 5, style: 0 },
    TURN_SLIDE,
];
/// The same for every picture, the free ones too.
const TURN_SLIDE: Slide = Slide { name: "Rotation", action: TREAT + treat::TURN, low: -180, high: 180, default: 0, wheel: 1, style: 5 };
/// Which value of the picture's fit each of them sets (`treat_slot` knows the last one's).
const FIT_SLIDES: [usize; 5] = [6, 5, 0, 1, 2];
/// The one more of the General page, and the number it goes by.
const SLEEP_SLIDE: Slide = Slide { name: "Sleep after", action: SLEEP_AFTER, low: 0, high: 60, default: 10, wheel: 1, style: 3 };
const SLEEP: usize = 99;
/// The first of that page's sliders for the thickness of one place's lines.
const LINE_SLIDES: usize = 12;
/// After them: the two for the edge around the bars of the level meters.
const EDGE_SLIDES: usize = LINE_SLIDES + knobs::PLACES;
const fn line_slide(name: &'static str, place: usize) -> Slide {
    Slide { name, action: knobs::LINE_FIRST + place, low: 0, high: knobs::LINE_MOST, default: 0, wheel: 1, style: 4 }
}
const LOOK_SLIDES: [Slide; EDGE_SLIDES + 2] = [
    Slide { name: "Line thickness", action: LINES, low: 25, high: 200, default: 100, wheel: 5, style: 0 },
    Slide { name: "Meter background", action: METER_OPACITY, low: 0, high: 100, default: 100, wheel: 5, style: 0 },
    Slide { name: "Meter brightness", action: METER_BRIGHT, low: 10, high: 150, default: 100, wheel: 5, style: 0 },
    Slide { name: "Panel handle size", action: HANDLE_SIZE, low: 10, high: 400, default: 100, wheel: 10, style: 0 },
    Slide { name: "Separator thickness", action: SEP_THICK, low: 10, high: 400, default: 100, wheel: 10, style: 0 },
    Slide { name: "Separator opacity", action: SEP_OPACITY, low: 0, high: 100, default: 100, wheel: 5, style: 0 },
    Slide { name: "Meter fall speed", action: METER_FALL, low: 10, high: 400, default: 100, wheel: 10, style: 0 },
    Slide { name: "Sleep after", action: SLEEP_AFTER, low: 0, high: 60, default: 10, wheel: 1, style: 3 },
    Slide { name: "Knob size", action: knobs::SIZE, low: knobs::SIZES.0, high: knobs::SIZES.1, default: 100, wheel: 5, style: 0 },
    Slide { name: "Background", action: knobs::DETAIL_BACK, low: 0, high: 100, default: 100, wheel: 5, style: 2 },
    Slide { name: "Limiter area", action: knobs::LIMIT_BACK, low: 0, high: 100, default: knobs::LIMIT_USUAL as i32, wheel: 5, style: 2 },
    Slide { name: "Opacity of the lines", action: knobs::PAD_SOLID, low: 0, high: 100, default: 100, wheel: 5, style: 2 },
    line_slide("Line thickness", 0),
    line_slide("Line thickness", 1),
    line_slide("Line thickness", 2),
    line_slide("Thickness: knobs", 3),
    line_slide("Thickness: FX Return", 4),
    line_slide("Thickness: Reverb, Delay", 5),
    line_slide("Thickness: Menu", 6),
    line_slide("Line thickness", knobs::PLACE_FADERS),
    line_slide("Thickness: panel frame", knobs::PLACE_PADS),
    line_slide("Line thickness", knobs::PLACE_TAPE),
    line_slide("Line thickness", knobs::PLACE_APPS),
    line_slide("Line thickness", knobs::PLACE_DETAILS),
    line_slide("Line thickness", knobs::PLACE_SURROUND),
    line_slide("Thickness of the lines", knobs::PLACE_PAD_LINES),
    Slide { name: "Edge opacity", action: knobs::EDGE_SOLID, low: 0, high: 100, default: 100, wheel: 5, style: 0 },
    Slide { name: "Edge brightness", action: knobs::EDGE_BRIGHT, low: 10, high: 150, default: 100, wheel: 5, style: 0 },
];
/// Where the value of that page's slider k (1..) is in `Row::extra`.
fn look_slot(k: usize) -> usize {
    match k {
        4 => 25,
        5 => 26,
        6 => 32,
        7 => 33,
        8 => 34,
        9 => 35,
        10 => 36,
        11 => 37,
        3 => 17,
        _ => 5 + k,
    }
}

// Colours, beside the deck's own.
// Dark mode: neutral tones of this window's own (not the deck's blue-grey ones).
const BG: u32 = 0x111111;
const RING: u32 = 0x3A3A3A;
const DIM: u32 = 0x5C5C5C;
const TITLE: u32 = 0x8C8C8C;
const HOVER: u32 = 0x2E2E2E;
const HOVER_LINE: u32 = 0x8A8A8A;
const FAINT: u32 = 0x8E8E8E;
const TEXT: u32 = 0xE8E8E8;
const SOFT: u32 = 0xA8A8A8;
const CARD: u32 = 0x1C1C1C;
const WELL: u32 = 0x0A0A0A;
const OFF_LINE: u32 = 0x2C2C2C;
const OFF_TEXT: u32 = 0x555555;
const WARN: u32 = 0xFA9C00;

const WM_MOUSELEAVE: u32 = 0x02A3;

type Rc = (f32, f32, f32, f32);

fn inside(r: Rc, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// What the mouse is over.
#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Nothing,
    Entry(usize),
    /// All of the places those buttons pick from.
    All,
    Previous,
    Next,
    Add,
    Remove,
    Slider(usize),
    Reset,
    /// The meter style button and the header names button of the "Colours and lines" page.
    Style,
    /// A piece of the header (0..5), shown or hidden.
    Brand(usize),
    /// A piece of the surround panels (0..3), shown or hidden.
    Surround(usize),
    /// The knobs' shape k, and the value over their picture; the arrows of the HARDWARE OUT buttons.
    Shape(usize),
    KnobValue,
    OutArrows,
    PadLines,
    MeterEdge,
    /// The box behind the cassette's state; part k of the Cassette page.
    StateBack,
    Part(usize),
    Track(usize),
    /// From the handles' (or the faders') section to its picture page, and back.
    Jump,
    /// The picture box of the handles' section: add, remove, previous, next.
    BoxAdd,
    BoxRemove,
    BoxPrevious,
    BoxNext,
    /// A show / hide button of that page.
    Toggle(usize),
    /// The "Change..." and the "Reset" button of colour n on the "Colours and lines" page.
    Change(usize),
    ResetOne(usize),
    /// The eyedropper of colour n on that page.
    Dropper(usize),
    /// The colour of the deck itself.
    BaseChange,
    BaseDropper,
    BaseReset,
    /// The saved themes: 0..5 save, 5..10 load, 10 a new theme.
    Preset(usize),
    /// An entry of the list on the left.
    List(usize),
    /// The small picture of the deck, and the row of colour n beside its buttons.
    View,
    Row(usize),
    /// The window size button of the General page.
    Size,
    /// A control of the free pictures.
    Layer(layerpage::Part),
    /// A tab of a picture's page, or a button of one.
    Pick(treatpage::Pick),
}

/// What a click leads to, done after the window's state is let go of (the owner calls back into it).
enum Act {
    Nothing,
    Send(usize, usize, isize),
    AddDialog(usize),
    /// The same for a free picture.
    LayerDialog,
    /// The theme in use to a file with its pictures, and such a file as the theme in use.
    ShareTheme,
    OpenTheme,
    /// Place, action, the colour the dialog starts with.
    ColourDialog(usize, usize, u32),
    /// Place and action of the colour the eyedropper is for.
    Pick(usize, usize),
}

/// What the owner holds for one place.
#[derive(Clone)]
pub struct Row {
    /// "2/3  name.jpg"
    pub caption: String,
    /// Why the picture is not shown, or not whole ("" = all is well).
    pub note: &'static str,
    pub opacity: u8,
    /// The picture shown.
    pub path: Option<String>,
    /// How many pictures the place has.
    pub count: usize,
    pub fit: FitOf,
    /// Width / height of the place on the deck (0 = not known).
    pub shape: f32,
    /// Colours and lines only: "Fader Gain" text, the meters' lit cells, backing and frame (-1 = not set).
    /// The last one: 1 = the strips' meters are plain bars.
    /// Then: the colour between the marks, the meters' background opacity and brightness.
    /// Last: the colour above the 0 dB mark.
    /// And: 1 = the header's logo and names are shown.
    /// Last: the colour of the panels' handles.
    /// Then three more colours (separator lines, cassette outline, cassette buttons) and whether each is shown.
    /// Then the handles' size and whether they are shown.
    /// Then the six lit colours.
    /// Then the separator lines' thickness and opacity.
    /// Then the surround panels' pieces, one bit each.
    /// Then the three colours of the mode buttons.
    /// Then the colour of the panels' three marks.
    /// Then the meters' fall speed.
    pub extra: [i32; 38],
    /// Colours and lines only.
    pub knob: knobs::Look,
}

impl Row {
    pub fn of(theme: &Theme, i: usize) -> Row {
        let panel = &theme.panels[i];
        let fit = theme.fit(i);
        Row { caption: theme.caption(i), note: theme.note(i), opacity: fit[6] as u8, path: panel.paths.get(panel.current).cloned(), count: panel.paths.len(), fit, shape: panel.shape.get(), extra: [-1; 38], knob: theme.knob }
    }

    /// The main background picture. `extra`: "Sleep after", and the deck's own colour.
    pub fn background(theme: &Theme) -> Row {
        let path = theme.image().cloned();
        let fit = theme.image_fit();
        let mut extra = [-1; 38];
        (extra[0], extra[1]) = (theme.sleep_after as i32, theme.base.map_or(-1, |c| c as i32));
        Row { caption: theme.image_caption(), note: theme.image_note(), opacity: fit[6] as u8, count: theme.image_count(), path, fit, shape: crate::layout::W / crate::layout::H, extra, knob: theme.knob }
    }

    /// Colours and lines: `fit` = line thickness, outline colour, text colour, fader colour (-1 = none of the user's).
    pub fn look(theme: &Theme) -> Row {
        let colour = |c: Option<u32>| c.map(|c| c as i32).unwrap_or(-1);
        let mut fit = DEFAULT_FIT;
        fit[..5].copy_from_slice(&[theme.lines as i32, colour(theme.outlines), colour(theme.text), colour(theme.fader), colour(theme.fader_line)]);
        Row { caption: String::new(), note: "", opacity: 100, path: None, count: 0, fit, shape: 0.0, extra: [colour(theme.fader_text), colour(theme.meter), colour(theme.meter_back), colour(theme.meter_frame), theme.meter_bars as i32, colour(theme.meter_mid), theme.meter_opacity as i32, theme.meter_bright as i32, colour(theme.meter_top), theme.brand.iter().enumerate().map(|(n, b)| (*b as i32) << n).sum::<i32>(), colour(theme.handle), colour(theme.sep), colour(theme.tape_edge), colour(theme.tape_btn), theme.shown[0] as i32, theme.shown[1] as i32, theme.shown[2] as i32, theme.handle_size as i32, theme.shown[3] as i32, colour(theme.lit[0]), colour(theme.lit[1]), colour(theme.lit[2]), colour(theme.lit[3]), colour(theme.lit[4]), colour(theme.lit[5]), theme.sep_thick as i32, theme.sep_opacity as i32, theme.surround.iter().enumerate().map(|(n, b)| (*b as i32) << n).sum::<i32>() + ((theme.arrows as i32) << 3), colour(theme.lit[6]), colour(theme.lit[7]), colour(theme.lit[8]), colour(theme.marks), theme.meter_fall as i32, theme.sleep_after as i32, theme.knob.size as i32, theme.knob.detail_back as i32, theme.knob.limit_back as i32, theme.knob.pad_solid as i32], knob: theme.knob }
    }

    /// Every entry of the window's list.
    pub fn all(theme: &Theme) -> Vec<Row> {
        let mut rows: Vec<Row> = (0..COUNT).map(|i| Row::of(theme, i)).collect();
        rows.push(Row::background(theme));
        rows.push(Row::look(theme));
        rows
    }
}

struct State {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    gfx: Option<Gfx>,
    /// Window pixels per layout unit.
    scale: f32,
    rows: Vec<Row>,
    selected: usize,
    /// "All" is chosen instead of one of several places: `selected` (for the round knobs: `round_place`) is the one
    /// whose values are shown, and every change goes to all of them.
    all: bool,
    /// The section shown of the "Colours and lines" page.
    tab: usize,
    hover: Hit,
    /// The button the mouse went down on.
    pressed: Hit,
    /// The slider being dragged.
    drag: Option<usize>,
    /// The grip in the bottom right corner is held: window width and height minus the mouse, at the grab.
    sizing: Option<(i32, i32)>,
    /// The mouse is over the window and its leaving is asked for.
    tracking: bool,
    /// The eyedropper that runs for a colour here: its number, and the colour's place and action.
    picking: Option<(usize, usize, usize)>,
    /// The preview: the path it was made for (None = not made yet) and the bitmap (None = no picture, or it cannot be read).
    preview_of: Option<Option<String>>,
    preview: Option<ID2D1Bitmap>,
    /// Why there is none of a picture.
    preview_why: Option<Trouble>,
    /// It is still being read.
    preview_coming: Option<Reading>,
    /// The General page shows the free pictures.
    free: bool,
    /// Which tab of a picture's page is shown (`treatpage::PANES`).
    pane: usize,
    /// The controls of the deck, for where each setting works.
    widgets: Vec<crate::layout::Widget>,
    /// The small picture of the deck, and its number in `aim::shot`.
    view: Option<(u32, ID2D1Bitmap)>,
    /// The colour that was pointed at to come here.
    found: Option<usize>,
    layers: LayerRows,
    /// The free picture being cropped: its page shows only that.
    crop: Option<layerpage::Cropping>,
    /// Their small previews by file (an error = it cannot be read).
    thumbs: HashMap<String, std::result::Result<ID2D1Bitmap, Trouble>>,
    /// The next of them, while it is being read.
    thumb_coming: Option<Reading>,
}

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static OWNER: AtomicIsize = AtomicIsize::new(0);
static REGISTERED: AtomicBool = AtomicBool::new(false);
/// The size of this window in percent of its normal one. The user's, kept in the settings file.
static PERCENT: AtomicIsize = AtomicIsize::new(100);
const PERCENTS: (f32, f32) = (60.0, 250.0);
/// Side of the area in the bottom right corner that resizes the window.
const GRIP: f32 = 18.0;

pub fn percent() -> isize {
    PERCENT.load(Ordering::Relaxed)
}

pub fn set_percent(n: isize) {
    PERCENT.store(n.clamp(PERCENTS.0 as isize, PERCENTS.1 as isize), Ordering::Relaxed);
}

static PICKED: Mutex<Option<String>> = Mutex::new(None);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}

/// Works on the window's state. None when the window is not open (or the state is in use).
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|cell| cell.try_borrow_mut().ok().and_then(|mut state| state.as_mut().map(f)))
}

pub fn is_open() -> bool {
    WINDOW.load(Ordering::Relaxed) != 0
}

pub unsafe fn redraw() {
    let window = WINDOW.load(Ordering::Relaxed);
    if window != 0 {
        let _ = InvalidateRect(hwnd(window), None, false);
    }
}

thread_local! {
    /// The picture whose colour the colour window was opened for, and what was done to it then.
    static BEFORE: RefCell<Option<(String, treat::Treat)>> = const { RefCell::new(None) };
}

pub fn take_before() -> Option<(String, treat::Treat)> {
    BEFORE.with(|before| before.take())
}

pub fn put_picked(path: String) {
    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

/// The path chosen last in this window.
pub fn take_picked() -> Option<String> {
    PICKED.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Sets the text under a place's preview: which picture of how many, and its file name.
pub unsafe fn set_caption(place: usize, text: &str) {
    with(|state| {
        if let Some(row) = state.rows.get_mut(place) {
            row.caption = text.to_string();
        }
    });
    redraw();
}

/// Sets the position (x, y: -100..100), size (percent), background cut and colour of the picture shown in `place`.
pub unsafe fn set_fit(place: usize, fit: FitOf) {
    with(|state| {
        if let Some(row) = state.rows.get_mut(place) {
            row.fit = fit;
        }
    });
    redraw();
}

/// Sets the picture shown in `place`, how many pictures it has, and its opacity (0..100).
pub unsafe fn set_picture(place: usize, path: Option<String>, count: usize, opacity: u8) {
    with(|state| {
        if let Some(row) = state.rows.get_mut(place) {
            row.path = path;
            row.count = count;
            row.opacity = opacity;
        }
    });
    redraw();
}

/// Sets what there is to say about the pictures of the places and the background, in the order of the list.
pub unsafe fn set_notes(notes: impl Iterator<Item = &'static str>) {
    with(|state| state.rows.iter_mut().zip(notes).for_each(|(row, note)| row.note = note));
    redraw();
}

/// Sets everything of one entry of the list.
pub unsafe fn set_row(place: usize, new: Row) {
    with(|state| {
        if let Some(row) = state.rows.get_mut(place) {
            *row = new;
        }
    });
    redraw();
}

/// The part of the window's screen that programs may use.
unsafe fn work_area(window: HWND) -> RECT {
    let mut screen = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool() {
        return screen.rcWork;
    }
    RECT { left: 0, top: 0, right: 1920, bottom: 1040 }
}

/// The largest scale at which the window with its frame fits into `work`.
unsafe fn largest(style: WINDOW_STYLE, work: &RECT) -> f32 {
    let mut frame = RECT::default();
    let _ = AdjustWindowRectEx(&mut frame, style, false, WINDOW_EX_STYLE(0));
    let (w, h) = (work.right - work.left - (frame.right - frame.left), work.bottom - work.top - (frame.bottom - frame.top));
    (w as f32 / CW).min(h as f32 / CH).max(0.5)
}

/// Gives the window's inside the scale `scale`; its top left corner stays.
unsafe fn resize(window: HWND, scale: f32) {
    let normal = GetDpiForWindow(window).max(96) as f32 / 96.0;
    let style = WINDOW_STYLE(GetWindowLongPtrW(window, GWL_STYLE) as u32);
    let scale = scale.clamp(normal * PERCENTS.0 / 100.0, normal * PERCENTS.1 / 100.0).min(largest(style, &work_area(window)));
    let mut frame = RECT { left: 0, top: 0, right: (CW * scale).round() as i32, bottom: (CH * scale).round() as i32 };
    let _ = AdjustWindowRectEx(&mut frame, style, false, WINDOW_EX_STYLE(0));
    set_percent((scale / normal * 100.0).round() as isize);
    let _ = SetWindowPos(window, None, 0, 0, frame.right - frame.left, frame.bottom - frame.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
}

fn in_grip(x: f32, y: f32) -> bool {
    x >= CW - GRIP && y >= CH - GRIP
}

/// Asks Windows for a dark title bar (Windows 10 2004 and later; nothing happens on older ones).
unsafe fn dark_title(window: HWND) {
    type SetAttribute = unsafe extern "system" fn(HWND, u32, *const core::ffi::c_void, u32) -> i32;
    let Ok(library) = LoadLibraryW(w!("dwmapi.dll")) else { return };
    if let Some(function) = GetProcAddress(library, s!("DwmSetWindowAttribute")) {
        let set: SetAttribute = std::mem::transmute(function);
        let on: i32 = 1;
        // 20 = DWMWA_USE_IMMERSIVE_DARK_MODE
        let _ = set(window, 20, &on as *const i32 as *const core::ffi::c_void, 4);
    }
}

/// Opens the window (or brings it forward) with one entry of the list shown, and for "Colours and
/// lines" one of its sections.
/// `spot`: the colour there that was asked for.
pub unsafe fn open_at(owner: HWND, rows: &[Row], (place, tab): (usize, usize), spot: Option<usize>) {
    crate::colours::keep();
    open(owner, rows);
    let window = WINDOW.load(Ordering::Relaxed);
    if window == 0 {
        return;
    }
    let act = with(|state| {
        state.turn_to(place, tab, spot)
    })
    .unwrap_or(Act::Nothing);
    run(hwnd(window), act);
    let _ = InvalidateRect(hwnd(window), None, false);
}

/// Opens the window (or brings it forward). `rows`: what each place holds.
pub unsafe fn open(owner: HWND, rows: &[Row]) {
    let open_one = WINDOW.load(Ordering::Relaxed);
    if open_one != 0 {
        let _ = SetForegroundWindow(hwnd(open_one));
        return;
    }
    if rows.len() < TOTAL {
        return;
    }
    let module = crate::embed::module();
    let Ok(d2d) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) else { return };
    let Ok(dwrite) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else { return };
    let class = w!("PotatoDeckPanels");
    if !REGISTERED.swap(true, Ordering::Relaxed) {
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        });
    }
    // Sized for the screen the owner is on.
    let normal = GetDpiForWindow(owner).max(96) as f32 / 96.0;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let work = work_area(owner);
    let scale = (normal * percent() as f32 / 100.0).min(largest(style, &work));
    // Beside the owner's top left corner.
    let mut at = RECT::default();
    let _ = GetWindowRect(owner, &mut at);
    let mut frame = RECT { left: 0, top: 0, right: (CW * scale).round() as i32, bottom: (CH * scale).round() as i32 };
    let _ = AdjustWindowRectEx(&mut frame, style, false, WINDOW_EX_STYLE(0));
    // All of it on the screen, whatever its size.
    let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
    let left = (at.left + (60.0 * normal) as i32).min(work.right - width).max(work.left);
    let top = (at.top + (20.0 * normal) as i32).min(work.bottom - height).max(work.top);
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            d2d,
            dwrite,
            gfx: None,
            scale,
            rows: rows[..TOTAL].to_vec(),
            selected: BACKGROUND,
            all: false,
            hover: Hit::Nothing,
            pressed: Hit::Nothing,
            drag: None,
            sizing: None,
            tab: 0,
            tracking: false,
            picking: None,
            preview_of: None,
            preview: None,
            preview_why: None,
            preview_coming: None,
            free: false,
            pane: 0,
            widgets: crate::layout::build(&mut crate::layout::Params::new()),
            view: None,
            found: None,
            layers: LayerRows::default(),
            crop: None,
            thumbs: HashMap::new(),
            thumb_coming: None,
        })
    });
    let Ok(window) = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!("PotatoDeck - Settings"),
        style,
        left,
        top,
        width,
        height,
        owner,
        None,
        module,
        None,
    ) else {
        STATE.with(|cell| *cell.borrow_mut() = None);
        return;
    };
    OWNER.store(owner.0 as isize, Ordering::Relaxed);
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
    dark_title(window);
    let _ = ShowWindow(window, SW_SHOW);
    // The owner answers with what the first entry holds.
    SendMessageW(owner, WM_PANEL, WPARAM(BACKGROUND | SELECT << 8), LPARAM(0));
}

/// Closes the window (at program end).
/// Before this window goes: the deck comes to the front (and back from minimized). Without this,
/// Windows gives the front to whatever program is under the two, and the deck drops behind it.
unsafe fn back_to_owner() {
    let owner = hwnd(OWNER.load(Ordering::Relaxed));
    if owner.0.is_null() {
        return;
    }
    // Inside a host the window on screen is the host's (another thread's: asked, not waited for).
    let owner = crate::embed::top(owner);
    if IsIconic(owner).as_bool() {
        let _ = ShowWindowAsync(owner, SW_RESTORE);
    }
    let _ = SetForegroundWindow(owner);
}

pub unsafe fn close() {
    crate::picker::cancel();
    let window = WINDOW.swap(0, Ordering::Relaxed);
    if window != 0 {
        let _ = DestroyWindow(hwnd(window));
    }
}

fn slider_text(style: u8, value: i32) -> String {
    match style {
        0 => format!("{value} %"),
        4 if value == 0 => "as all".to_string(),
        4 => format!("{:.1} px", value as f32 / 10.0),
        3 if value == 0 => "at once".to_string(),
        3 => format!("{value} s"),
        1 if value == 0 => "0".to_string(),
        1 => format!("{value:+}"),
        5 if value == 0 => "0°".to_string(),
        5 => format!("{value:+}°"),
        _ if value == 0 => "off".to_string(),
        _ => format!("{value}"),
    }
}

/// A long file name with its middle left out.
fn shortened(text: &str, most: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= most {
        return text.to_string();
    }
    let tail = most / 3;
    let head = most - tail - 3;
    format!("{}...{}", chars[..head].iter().collect::<String>(), chars[chars.len() - tail..].iter().collect::<String>())
}

/// The width, height and pixels of a small picture.
type Small = (u32, u32, Vec<u8>);

/// A picture that a helper thread reads for a preview: the deck and this window go on meanwhile.
struct Reading {
    path: String,
    done: Receiver<std::result::Result<Small, Trouble>>,
    /// The thread has the other half: without this one nobody waits for the picture any more.
    _wanted: Arc<()>,
}

impl Reading {
    /// Reads `path`, made smaller when it is larger than `most`. `window` is painted again when that is done.
    fn start(window: HWND, path: &str, most: u32) -> Option<Reading> {
        let (tx, done) = channel();
        let wanted = Arc::new(());
        let (file, window, waiting) = (path.to_string(), window.0 as isize, Arc::downgrade(&wanted));
        std::thread::Builder::new()
            .name("deck preview".into())
            .spawn(move || unsafe {
                let made = std::panic::catch_unwind(|| {
                    crate::theme::one_at_a_time(|| (waiting.strong_count() > 0).then(|| read_small(&file, most).map_err(|error| crate::theme::trouble(&file, error))))
                });
                // Nobody waits for it: nothing was read.
                if let Ok(None) = made {
                    return;
                }
                let _ = tx.send(made.ok().flatten().unwrap_or(Err(Trouble::Unreadable(crate::pictures::Reason::Damaged))));
                let _ = InvalidateRect(hwnd(window), None, false);
            })
            .ok()?;
        Some(Reading { path: path.to_string(), done, _wanted: wanted })
    }

    /// The bitmap, or why there is none. None: it is still being read.
    unsafe fn get(&self, g: &Gfx) -> Option<std::result::Result<ID2D1Bitmap, Trouble>> {
        match self.done.try_recv() {
            Ok(made) => Some(made.and_then(|(w, h, px)| crate::theme::bitmap_of(g, w, h, &px).map_err(|_| Trouble::NoRoom))),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(Trouble::NoRoom)),
        }
    }
}

unsafe fn read_small(path: &str, most: u32) -> Result<Small> {
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let frame = crate::pictures::first(&wic, path, crate::theme::budget())?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h)?;
    let converter = wic.CreateFormatConverter()?;
    if w.max(h) > most {
        let k = most as f32 / w.max(h) as f32;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, ((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1), WICBitmapInterpolationModeFant)?;
        converter.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
    } else {
        converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
    }
    converter.GetSize(&mut w, &mut h)?;
    let mut pixels = crate::theme::zeroed(w as usize * h as usize * 4)?;
    converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
    Ok((w, h, pixels))
}

impl State {
    /// The place whose picture is worked on: the page's, or the one of its picture box.
    fn worked(&self) -> usize {
        if self.selected == LOOK { boxed(self.tab).unwrap_or(LOOK) } else { self.selected }
    }

    /// The first place, and how many, of those that a change goes to together now.
    fn together(&self) -> Option<(usize, usize)> {
        several(self.worked()).filter(|(first, _)| self.all && all_chip(*first).is_some())
    }

    /// `place` as it goes to the owner: with `ALL`, when a change of it is for all.
    fn spread(&self, place: usize) -> usize {
        match self.together() {
            Some((first, n)) if (first..first + n).contains(&place) => place | ALL,
            _ => place,
        }
    }

    /// The pictures that a change on this page goes to.
    fn reached(&self) -> impl Iterator<Item = &Row> {
        let all = self.together().filter(|_| self.selected != LOOK);
        let (first, n) = all.unwrap_or((self.selected, 1));
        self.rows[first..first + n].iter().filter(move |row| all.is_none() || row.count > 0)
    }

    /// With "All" chosen: value `slot` is the same in all of them, so there is nothing to set when it is set to that.
    fn alike(&self, slot: usize) -> bool {
        self.reached().all(|row| row.fit[slot] == self.row().fit[slot])
    }

    /// With "All" chosen: the first place that has a picture is the one shown.
    fn lead(&mut self) {
        let Some((first, n)) = self.together() else { return };
        let lead = (first..first + n).find(|i| self.rows[*i].count > 0).unwrap_or(first);
        pick_round(lead.checked_sub(ROUND).filter(|_| first == ROUND));
        if self.selected != LOOK {
            self.selected = lead;
        }
    }

    /// What to say while "All" is chosen: what the change reaches, and whose values are shown when they differ.
    fn all_note(&self) -> Option<(&'static str, Option<String>)> {
        let (first, n) = self.together()?;
        let what = match first {
            0 => "All: every change here goes to all five INTELLIPAN panels.",
            ROUND => "All: every round knob - Stereo Inputs 1-5, Virtual Inputs, FX RET. and Ext. FX (Hardware Out).",
            _ => "All: every change here goes to all five Stereo Inputs.",
        };
        let shown = |i: usize| (self.rows[i].count > 0).then(|| (&self.rows[i].path, self.rows[i].fit));
        let lead = self.worked();
        let differ = (first..first + n).any(|i| shown(i) != shown(lead));
        Some((what, differ.then(|| format!("They differ now. Shown here: {}.", chip_name(first, lead - first)))))
    }

    fn row(&self) -> &Row {
        &self.rows[self.selected]
    }

    fn has_picture(&self) -> bool {
        self.row().count > 0
    }

    /// The page shows a picture that can be changed.
    fn pictured(&self) -> bool {
        if self.on_layers() { !self.layers.rows.is_empty() } else { self.has_picture() }
    }

    fn slides(&self) -> &'static [Slide] {
        if self.selected == LOOK {
            return &LOOK_SLIDES;
        }
        if self.on_layers() && self.crop.is_some() {
            return &[];
        }
        match self.pane {
            treatpage::REMOVE => &treatpage::REMOVE_SLIDES,
            treatpage::FILTERS => &treatpage::FILTER_SLIDES,
            _ if self.on_layers() => &layerpage::LAYER_SLIDES,
            _ => &PLACE_SLIDES,
        }
    }

    fn slide(&self, k: usize) -> Option<&'static Slide> {
        if self.sleep(k) { Some(&SLEEP_SLIDE) } else { self.slides().get(k) }
    }

    /// The numbers of the sliders on the page.
    fn slider_numbers(&self) -> impl Iterator<Item = usize> {
        (0..self.slides().len()).chain(self.sleep(SLEEP).then_some(SLEEP))
    }

    /// Slider `k` sets this number of what is done to the picture (see treat.rs).
    fn treat_slot(&self, k: usize) -> Option<usize> {
        if self.selected == LOOK { None } else { self.slides().get(k)?.action.checked_sub(TREAT) }
    }

    /// Which value of the row's fit a slider sets.
    fn slot(&self, k: usize) -> usize {
        match self.treat_slot(k) {
            Some(number) => slot_of(number),
            None if self.selected == LOOK => 0,
            None => FIT_SLIDES[k.min(FIT_SLIDES.len() - 1)],
        }
    }

    /// The slider "Sleep after" of the General page.
    fn sleep(&self, k: usize) -> bool {
        self.selected == BACKGROUND && !self.free && k == SLEEP
    }

    /// The height of a slider's row.
    fn step(&self) -> f32 {
        // "Place and look" has one more of them than the other tabs have room for in the same step.
        let (place, other) = if self.on_layers() {
            layerpage::STEPS
        } else if self.selected == BACKGROUND {
            (21.5, 25.0)
        } else if self.selected == LOOK {
            (SLIDER_STEP, SLIDER_STEP)
        } else {
            (23.4, 28.0)
        };
        if self.pane == treatpage::PLACE { place } else { other }
    }

    /// Where a part of the pictures' pages stands on the page shown.
    fn spot(&self, (x, y, w, h): Rc) -> Rc {
        if self.selected != BACKGROUND {
            (x, y, w, h)
        } else if y < PREV.1 {
            (x, y, w, h - LOWER.0)
        } else if y < RESET_BTN.1 {
            (x, y - LOWER.0, w, h)
        } else {
            (x, y - LOWER.1, w, h)
        }
    }

    fn slider_value(&self, k: usize) -> i32 {
        let row = self.row();
        if self.on_layers() {
            return self.layers.rows.get(self.layers.at).map_or(0, |row| self.treat_slot(k).map_or_else(|| row.value(k), |k| row.treat.get(k)));
        }
        if self.selected == LOOK && k >= EDGE_SLIDES {
            return row.knob.edge_look[k - EDGE_SLIDES] as i32;
        }
        if self.selected == LOOK && k >= LINE_SLIDES {
            return row.knob.widths[k - LINE_SLIDES] as i32;
        }
        if self.selected == LOOK && k > 0 {
            return row.extra[look_slot(k)];
        }
        if self.sleep(k) { row.extra[0] } else { row.fit[self.slot(k)] }
    }

    /// The sliders of a picture need one.
    fn slider_enabled(&self, k: usize) -> bool {
        match self.selected {
            LOOK => true,
            BACKGROUND if self.free => !self.layers.rows.is_empty(),
            _ => self.sleep(k) || self.has_picture(),
        }
    }

    /// Whether a button can be used now, for the entry selected.
    fn usable(&self, hit: Hit) -> bool {
        let (picture, several) = (self.has_picture(), self.row().count > 1);
        let look = self.selected == LOOK;
        match hit {
            Hit::Add => true,
            Hit::Previous | Hit::Next => !look && several,
            Hit::Remove => picture || look,
            Hit::Reset => !look && picture && self.pane == treatpage::PLACE,
            Hit::BaseReset => self.row().extra[1] >= 0,
            // Only a colour the user set can be put back.
            Hit::ResetOne(n) => look && look_colour(self.row(), n) >= 0,
            Hit::Change(_) | Hit::Dropper(_) | Hit::Style | Hit::Brand(_) | Hit::Surround(_) | Hit::Toggle(_) => look,
            Hit::Preset(13) => Theme::before_exists(),
            Hit::Preset(n) => n < 5 || n >= 10 || Theme::preset_exists(n - 5),
            Hit::BoxRemove => boxed(self.tab).is_some_and(|place| self.rows[place].count > 0),
            Hit::BoxPrevious | Hit::BoxNext => boxed(self.tab).is_some_and(|place| self.rows[place].count > 1),
            _ => true,
        }
    }

    /// The picture shown is moved (or made small and moved) so far that nothing of it is left in its place.
    unsafe fn outside(&self) -> bool {
        let row = self.row();
        let Some(bitmap) = &self.preview else { return false };
        let size = bitmap.GetSize();
        if row.count == 0 || row.shape <= 0.0 || size.width < 1.0 || size.height < 1.0 {
            return false;
        }
        // As Theme::draw_panel places it, for a place `shape` wide and 1 high.
        let (w, h) = (row.shape, 1.0f32);
        let k = (w / size.width).max(h / size.height) * row.fit[2] as f32 / 100.0;
        let (dw, dh) = (size.width * k, size.height * k);
        let turn = Turn::of(&crate::theme::treat_of(&row.fit));
        let (wide, high) = turn.reach(dw, dh);
        let (x, y) = (w * row.fit[0] as f32 / 100.0, h * row.fit[1] as f32 / 100.0);
        x.abs() >= (w + wide) / 2.0 || y.abs() >= (h + high) / 2.0 || turn.apart((x, y), (dw, dh), (w, h)) != (0.0, 0.0)
    }

    /// Top of slider k's row on the page shown, if it is there.
    fn slider_top(&self, k: usize) -> Option<f32> {
        if self.sleep(k) {
            return Some(SLEEP_Y);
        }
        if k >= self.slides().len() {
            return None;
        }
        if self.selected != LOOK {
            return Some(self.pane_slider(k));
        }
        tab_layout(self.tab).0.into_iter().find_map(|(item, y)| matches!(item, Item::Slide(n) if n == k).then_some(y + 3.0))
    }

    /// The slider whose row holds the point (anywhere in the row: what the wheel works on).
    fn slider_row(&self, x: f32, y: f32) -> Option<usize> {
        if x < RX || x >= RX + RW {
            return None;
        }
        self.slider_numbers().find(|k| self.slider_enabled(*k) && self.slider_top(*k).is_some_and(|top| y >= top && y < top + self.step()))
    }

    /// What is at the point. Controls that cannot be used now are not found.
    fn hit(&self, x: f32, y: f32) -> Hit {
        if inside(VIEW, x, y) {
            return Hit::View;
        }
        for n in 0..LIST.len() {
            if inside(list_rect(n), x, y) {
                return Hit::List(n);
            }
        }
        if let Some((first, n)) = several(self.selected) {
            for k in 0..n {
                if inside(chip_rect(first, k), x, y) {
                    return Hit::Entry(first + k);
                }
            }
            if all_chip(first).is_some_and(|rect| inside(rect, x, y)) {
                return Hit::All;
            }
        }
        if let Some(k) = self.slider_row(x, y) {
            if x >= TRACK_X - 12.0 && x < TRACK_X + TRACK_W + 12.0 {
                return Hit::Slider(k);
            }
        }
        // The "Colours and lines" page has its own buttons.
        if self.selected == LOOK {
            if self.tab == ROUNDS {
                if let Some(k) = (0..crate::theme::ROUNDS).find(|k| inside(round_chip(*k, BOX_Y - 3.0, 24.0), x, y)) {
                    return Hit::Entry(ROUND + k);
                }
                if inside(round_all(BOX_Y - 3.0, 24.0), x, y) {
                    return Hit::All;
                }
            }
            if listed(self.tab) == CASSETTE {
                if let Some(k) = (0..PARTS.len()).find(|k| inside(part_rect(*k), x, y)) {
                    return Hit::Part(k);
                }
            }
            if boxed(self.tab).is_some() {
                for (rect, hit) in [(BOX_ADD, Hit::BoxAdd), (BOX_REMOVE, Hit::BoxRemove), (BOX_PREV, Hit::BoxPrevious), (BOX_NEXT, Hit::BoxNext), (BOX_MORE, Hit::Jump)] {
                    if self.usable(hit) && inside(rect, x, y) {
                        return hit;
                    }
                }
            }
            for (item, top) in tab_layout(self.tab).0 {
                match item {
                    Item::Colour(n) => {
                        if inside(colour_change(top), x, y) {
                            return Hit::Change(n);
                        }
                        if inside(colour_pick(top), x, y) {
                            return Hit::Dropper(n);
                        }
                        if self.usable(Hit::ResetOne(n)) && inside(colour_reset(top), x, y) {
                            return Hit::ResetOne(n);
                        }
                        if let Some(hit) = row_switch(n).filter(|_| inside(colour_switch(top), x, y)) {
                            return hit;
                        }
                        if inside(colour_row(top), x, y) {
                            return Hit::Row(n);
                        }
                    }
                    Item::Tracks => {
                        if let Some(k) = (0..knobs::Track::ALL.len()).find(|k| inside(track_rect(*k, top), x, y)) {
                            return Hit::Track(k);
                        }
                    }
                    Item::Shapes => {
                        if let Some(k) = (0..knobs::Shape::ALL.len()).find(|k| inside(shape_rect(*k, top), x, y)) {
                            return Hit::Shape(k);
                        }
                    }
                    Item::Btn(hit) => {
                        if inside(button_rect(top), x, y) {
                            return hit;
                        }
                    }
                    Item::Slide(_) => {}
                }
            }
            return Hit::Nothing;
        }
        if let Some(hit) = self.pick_hit(x, y) {
            return hit;
        }
        if matches!(self.selected, HANDLES | KNOBS | POPUPS | 0..=4 | ROUND..=EFFECT_LAST) && inside(jump_rect(self.selected), x, y) {
            return Hit::Jump;
        }
        if self.selected == BACKGROUND {
            if self.free {
                return self.layer_hit(x, y);
            }
            for n in 0..PRESETS {
                if self.usable(Hit::Preset(n)) && inside(preset_rect(n), x, y) {
                    return Hit::Preset(n);
                }
            }
            if inside(SIZE_BTN, x, y) {
                return Hit::Size;
            }
            for (rect, hit) in [(colour_change(BASE_Y), Hit::BaseChange), (colour_pick(BASE_Y), Hit::BaseDropper), (colour_reset(BASE_Y), Hit::BaseReset)] {
                if self.usable(hit) && inside(rect, x, y) {
                    return hit;
                }
            }
        }
        if inside(self.spot(ADD), x, y) {
            return Hit::Add;
        }
        for (rect, hit) in [(PREV, Hit::Previous), (NEXT_BTN, Hit::Next), (REMOVE_BTN, Hit::Remove), (RESET_BTN, Hit::Reset)] {
            if self.usable(hit) && inside(self.spot(rect), x, y) {
                return hit;
            }
        }
        Hit::Nothing
    }

    /// Sets a slider's value. The message for the owner, when the value changed.
    fn set_slider(&mut self, k: usize, value: i32) -> Act {
        let Some(slide) = self.slide(k) else { return Act::Nothing };
        let value = value.clamp(slide.low, slide.high);
        if value == self.slider_value(k) && self.alike(self.slot(k)) {
            return Act::Nothing;
        }
        if self.on_layers() {
            let (at, number) = (self.layers.at, self.treat_slot(k));
            if let Some(row) = self.layers.rows.get_mut(at) {
                match number {
                    Some(number) => row.treat.set(number, value),
                    None => row.put(k, value),
                }
            }
            return Act::Send(BACKGROUND, number.map_or(slide.action, |number| LAYER_TREAT + number), value as isize);
        }
        let selected = self.selected;
        let (slot, sleep) = (self.slot(k), self.sleep(k));
        let row = &mut self.rows[selected];
        if selected == LOOK && k >= EDGE_SLIDES {
            row.knob.edge_look[k - EDGE_SLIDES] = value as u8;
            return Act::Send(selected, slide.action, value as isize);
        }
        if selected == LOOK && k >= LINE_SLIDES {
            row.knob.widths[k - LINE_SLIDES] = knobs::width(value);
            return Act::Send(selected, slide.action, value as isize);
        }
        if selected == LOOK && k > 0 {
            row.extra[look_slot(k)] = value;
            return Act::Send(selected, slide.action, value as isize);
        }
        if sleep {
            row.extra[0] = value;
        } else {
            row.fit[slot] = value;
            if slot == 6 && selected != LOOK {
                row.opacity = value as u8;
            }
        }
        Act::Send(selected, slide.action, value as isize)
    }

    /// The slider's value for a mouse position on its track.
    fn slider_at(&self, k: usize, x: f32) -> i32 {
        let Some(slide) = self.slide(k) else { return 0 };
        let (low, high) = (slide.low, slide.high);
        let t = ((x - TRACK_X) / TRACK_W).clamp(0.0, 1.0);
        low + (t * (high - low) as f32).round() as i32
    }

    /// The entry of the list that is open.
    fn at(&self) -> usize {
        let place = entry_of(self.selected);
        LIST.iter().position(|(p, t)| *p == place && (place != LOOK || *t == listed(self.tab)) && (place != BACKGROUND || (*t == 1) == self.free)).unwrap_or(0)
    }

    /// Opens entry n of the list. The entry of the five keeps the one of them that is open.
    fn go(&mut self, n: usize) -> Act {
        let (place, tab) = LIST[n.min(LIST.len() - 1)];
        if entry_of(self.selected) == place && !matches!(place, LOOK | BACKGROUND) {
            return Act::Nothing;
        }
        self.turn_to(place, tab, None)
    }

    /// Shows a page. `spot`: the colour on it that was pointed at.
    fn turn_to(&mut self, place: usize, tab: usize, spot: Option<usize>) -> Act {
        if place == LOOK {
            self.tab = tab.min(TABS.len() - 1);
        }
        self.all = false;
        self.free = place == BACKGROUND && tab == 1;
        self.crop = None;
        self.found = spot;
        self.select(place)
    }

    /// The setting under the mouse, and what it changes on the deck.
    fn aimed(&self) -> Option<aim::Aim> {
        let w = &self.widgets;
        let page = (self.selected, if self.selected == LOOK { self.tab } else { self.free as usize });
        let entry = |name: &str, page: (usize, usize)| Some(aim::Aim { name: name.to_string(), areas: aim::of_page(w, page.0, page.1), page, ..Default::default() });
        let here = |name: &str, areas: Vec<aim::Area>| Some(aim::Aim { name: name.to_string(), areas, page, ..Default::default() });
        // Several places together: the areas of all of them.
        let every = |name: &str, (first, n): (usize, usize)| here(name, (first..first + n).flat_map(|p| aim::of_page(w, p, 0)).collect());
        let whole = || match self.together() {
            Some(all) if self.selected != LOOK => every(self.heading(), all),
            _ => entry(self.heading(), page),
        };
        match self.hover {
            Hit::List(n) => {
                let (place, tab) = LIST[n];
                // The entry of the five: all of them.
                let name = list_name(n);
                match several(place) {
                    Some((first, n)) => Some(aim::Aim { name: name.to_string(), areas: (first..first + n).flat_map(|p| aim::of_page(w, p, 0)).collect(), page: (place, tab), ..Default::default() }),
                    None => entry(list_name(n), (place, tab)),
                }
            }
            Hit::Entry(i) => entry(LABELS[i.min(COUNT - 1)], (i, 0)),
            Hit::All => several(self.worked()).and_then(|all| every(short(all.0), all)),
            Hit::Row(n) | Hit::Change(n) | Hit::Dropper(n) | Hit::ResetOne(n) => Some(aim::Aim { name: look_name(n).0.to_string(), areas: aim::colour(w, n), page, spot: Some(n), ..Default::default() }),
            Hit::PadLines => here("Lines inside INTELLIPAN", aim::colour(w, 149)),
            Hit::MeterEdge => here("Edge around the bars", aim::colour(w, 150)),
            Hit::StateBack => here("Input: box behind it", aim::colour(w, 156)),
            Hit::Part(k) => entry("Cassette", (LOOK, PARTS[k].0)),
            Hit::OutArrows => here("Arrows, HARDWARE OUT", aim::colour(w, 101)),
            Hit::Surround(3) => here("Arrows on A1-B3", aim::colour(w, 100)),
            Hit::Toggle(0) => here("Separator lines", aim::colour(w, 11)),
            Hit::Toggle(1) => here("Cassette outline", aim::colour(w, 12)),
            Hit::Toggle(2) => here("Cassette buttons", aim::colour(w, 13)),
            Hit::Brand(n) => here("Header", aim::brand(n)),
            Hit::Slider(26 | 27) if self.selected == LOOK => here("Edge around the bars", aim::colour(w, 150)),
            Hit::Slider(4 | 5) if self.selected == LOOK => here("Separator lines", aim::colour(w, 11)),
            Hit::Nothing | Hit::View => None,
            _ => whole(),
        }
    }

    fn heading(&self) -> &'static str {
        if self.selected == LOOK { TABS[self.tab.min(TABS.len() - 1)].0 } else if self.on_layers() { "Free pictures" } else { title(self.selected) }
    }

    fn select(&mut self, place: usize) -> Act {
        if place >= TOTAL || place == self.selected {
            return Act::Nothing;
        }
        self.selected = place;
        Act::Send(place, SELECT, 0)
    }

    /// The mouse button went down at the point.
    fn down(&mut self, x: f32, y: f32, double: bool) -> Act {
        let hit = self.hit(x, y);
        self.hover = hit;
        match hit {
            // In the section "Round knobs": another one's picture is shown.
            Hit::Entry(i) if self.selected == LOOK => {
                self.all = false;
                pick_round(i.checked_sub(ROUND));
                Act::Nothing
            }
            Hit::Part(k) => self.turn_to(LOOK, PARTS[k].0, None),
            Hit::Entry(i) => {
                self.all = false;
                self.select(i)
            }
            // Only from now on: choosing it changes nothing.
            Hit::All => {
                self.all = true;
                self.lead();
                Act::Nothing
            }
            Hit::List(n) => self.go(n),
            // On the small picture: the page of what is there.
            Hit::View => match aim::get() {
                Some(aim) => {
                    pick_round(aim.round);
                    self.turn_to(aim.page.0, aim.page.1, aim.spot)
                }
                None => Act::Nothing,
            },
            // A double click puts the slider back to its default.
            Hit::Slider(k) if double => self.set_slider(k, self.slide(k).map(|s| s.default).unwrap_or(0)),
            Hit::Slider(k) => {
                self.drag = Some(k);
                self.set_slider(k, self.slider_at(k, x))
            }
            _ => {
                self.pressed = hit;
                self.crop_down(x, y);
                Act::Nothing
            }
        }
    }

    /// The mouse button went up at the point: a button pressed and let go of on itself does its work.
    fn up(&mut self, x: f32, y: f32) -> Act {
        let dragged = self.drag.take().is_some() | self.crop_up();
        let pressed = std::mem::replace(&mut self.pressed, Hit::Nothing);
        let hit = self.hit(x, y);
        self.hover = hit;
        if dragged || pressed != hit {
            return Act::Nothing;
        }
        let place = self.selected;
        if place == LOOK {
            let boxed = boxed(self.tab).unwrap_or(HANDLES);
            return match hit {
                Hit::Toggle(k) => Act::Send(place, TOGGLE, k as isize),
                Hit::Change(n) => {
                    let (now, (action, start)) = (look_colour(self.row(), n), look_set(n));
                    Act::ColourDialog(place, action, if now >= 0 { now as u32 } else { start })
                }
                Hit::Track(k) => Act::Send(place, knobs::TRACK, k as isize),
                Hit::Shape(k) => Act::Send(place, knobs::SHAPE, k as isize),
                Hit::KnobValue => Act::Send(place, knobs::VALUE, 0),
                Hit::OutArrows => Act::Send(place, knobs::OUT_ARROWS, 0),
                Hit::PadLines => Act::Send(place, knobs::PAD_LINES, 0),
                Hit::MeterEdge => Act::Send(place, knobs::METER_EDGE, 0),
                Hit::StateBack => Act::Send(place, knobs::STATE_BACK, 0),
                Hit::Dropper(n) => Act::Pick(place, look_set(n).0),
                Hit::ResetOne(n) => {
                    let (action, value) = look_reset(n);
                    Act::Send(place, action, value)
                }
                Hit::Preset(n) => Act::Send(place, PRESET, n as isize),
                Hit::Style => Act::Send(place, METER_STYLE, 0),
                Hit::Brand(n) => Act::Send(place, BRAND, n as isize),
                Hit::Surround(n) => Act::Send(place, SURROUND, n as isize),
                Hit::Jump => self.select(boxed),
                Hit::BoxAdd => Act::AddDialog(boxed),
                Hit::BoxRemove => Act::Send(boxed, REMOVE, 0),
                Hit::BoxPrevious => Act::Send(boxed, PREVIOUS, 0),
                Hit::BoxNext => Act::Send(boxed, NEXT, 0),
                _ => Act::Nothing,
            };
        }
        match hit {
            Hit::Previous => Act::Send(place, PREVIOUS, 0),
            Hit::Next => Act::Send(place, NEXT, 0),
            Hit::Add => Act::AddDialog(place),
            Hit::Remove => Act::Send(place, REMOVE, 0),
            Hit::Reset => Act::Send(place, RESET, 0),
            Hit::BaseChange => {
                let base = self.row().extra[1];
                Act::ColourDialog(place, BASE, if base >= 0 { base as u32 } else { crate::draw::BG })
            }
            Hit::BaseDropper => Act::Pick(place, BASE),
            Hit::BaseReset => Act::Send(place, BASE_RESET, 0),
            Hit::Preset(11) => Act::ShareTheme,
            Hit::Preset(12) => Act::OpenTheme,
            Hit::Preset(n) => Act::Send(place, PRESET, n as isize),
            Hit::Size => Act::Send(place, RESET_SIZE, 0),
            Hit::Layer(part) => self.layer_up(part),
            Hit::Pick(pick) => self.pick_up(pick),
            Hit::Jump => {
                self.tab = match place {
                    KNOBS => FADERS_TAB,
                    POPUPS => DETAILS,
                    EFFECT..=EFFECT_LAST => EFFECTS,
                    ROUND..=ROUND_LAST => {
                        pick_round(Some(place - ROUND));
                        ROUNDS
                    }
                    _ => HANDLES_TAB,
                };
                self.select(LOOK)
            }
            _ => Act::Nothing,
        }
    }

    fn button(&self, g: &Gfx, r: Rc, label: &str, hit: Hit, usable: bool) {
        let (x, y, w, h) = r;
        if !usable {
            g.rr_o(x, y, w, h, 7.0, 1.0, OFF_LINE, 1.0);
            g.text(label, x, y, w, h, 13.0, 0, OFF_TEXT, CENTER);
            return;
        }
        let (over, held) = (self.hover == hit, self.pressed == hit);
        if held && over {
            g.rr(x, y, w, h, 7.0, GREEN, 0.25);
        } else {
            g.rr(x, y, w, h, 7.0, if over { HOVER } else { CARD }, 1.0);
        }
        g.rr_o(x, y, w, h, 7.0, 1.0, if held && over { GREEN } else if over { HOVER_LINE } else { DIM }, 1.0);
        g.text(label, x, y, w, h, 13.0, 0, if over { 0xFFFFFF } else { TEXT }, CENTER);
    }

    /// The button of an eyedropper. It is lit while the eyedropper works for this colour (place, action).
    fn dropper(&self, g: &Gfx, r: Rc, hit: Hit, usable: bool, colour: (usize, usize)) {
        self.button(g, r, "", hit, usable);
        let busy = self.picking.is_some_and(|(_, place, action)| (place, action) == colour);
        crate::colours::dropper_icon(g, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, if !usable { OFF_TEXT } else if busy { GREEN } else if self.hover == hit { 0xFFFFFF } else { TEXT });
    }

    /// What the colour window needs to know of a colour (its place and action): its name, how it is put
    /// back as it is now, and the row or button it was opened from (in layout units).
    fn asked(&self, place: usize, action: usize) -> (String, (usize, isize), Rc) {
        let mut colours = (0..LOOK_SET.len()).chain((0..knobs::COLOURS.len()).map(|k| knobs::COLOUR_FIRST + k));
        match colours.find(|n| look_set(*n).0 == action) {
            Some(n) if place == LOOK => {
                let now = look_colour(self.row(), n);
                let top = tab_layout(self.tab).0.into_iter().find_map(|(item, y)| matches!(item, Item::Colour(c) if c == n).then_some(y)).unwrap_or(ITEMS_Y);
                (look_name(n).0.to_string(), if now >= 0 { (action, now as isize) } else { look_reset(n) }, colour_row(top))
            }
            None if action == BASE => {
                let base = self.rows[BACKGROUND].extra[1];
                ("Main background".to_string(), if base >= 0 { (BASE, base as isize) } else { (BASE_RESET, 0) }, colour_row(BASE_Y))
            }
            _ => self.treat_asked(action.wrapping_sub(self.treat_action(0).1).min(treat::COUNT - 1)),
        }
    }

    /// A "<" or ">" button: the arrow is drawn, so it looks the same with every font.
    fn arrow(&self, g: &Gfx, r: Rc, hit: Hit, usable: bool, forward: bool) {
        self.button(g, r, "", hit, usable);
        let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
        let d = if forward { 1.0 } else { -1.0 };
        let colour = if !usable { OFF_TEXT } else if self.hover == hit { 0xFFFFFF } else { TEXT };
        g.poly(&[(cx - 3.5 * d, cy - 6.0), (cx - 3.5 * d, cy + 6.0), (cx + 4.5 * d, cy)], colour, 1.0);
    }

    fn slider(&self, g: &Gfx, k: usize) {
        let step = self.step();
        let Some(y) = self.slider_top(k) else { return };
        let cy = y + step / 2.0;
        let Some(slide) = self.slide(k) else { return };
        let usable = self.slider_enabled(k);
        let value = self.slider_value(k);
        let active = usable && (self.drag == Some(k) || (self.drag.is_none() && self.hover == Hit::Slider(k)));
        g.text(slide.name, RX, y, 156.0, step, 13.0, 0, if usable { TEXT } else { OFF_TEXT }, LEFT);
        // The track.
        g.rr(TRACK_X, cy - 3.0, TRACK_W, 6.0, 3.0, WELL, 1.0);
        g.rr_o(TRACK_X, cy - 3.0, TRACK_W, 6.0, 3.0, 1.0, if usable { RING } else { OFF_LINE }, 1.0);
        if !usable {
            g.text("-", RX + RW - 70.0, y, 70.0, step, 13.0, 0, OFF_TEXT, RIGHT);
            return;
        }
        let (low, high) = (slide.low, slide.high);
        let centred = matches!(slide.style, 1 | 5);
        let knob = TRACK_X + TRACK_W * (value - low) as f32 / (high - low) as f32;
        // Filled from the left end; the two position sliders from the middle, where 0 is.
        let from = if centred { TRACK_X + TRACK_W / 2.0 } else { TRACK_X };
        let (left, right) = (from.min(knob), from.max(knob));
        if right - left >= 1.0 {
            g.rr(left, cy - 3.0, right - left, 6.0, 3.0, GREEN, 1.0);
        }
        if centred {
            g.fill(from - 0.5, cy - 6.0, 1.0, 12.0, DIM, 1.0);
        }
        let r = if active { 8.5 } else { 7.5 };
        g.circ(knob, cy, r, if active { 0xFFFFFF } else { TEXT }, 1.0);
        g.ellipse_o(knob, cy, r - 1.0, r - 1.0, 2.0, GREEN, 1.0);
        let changed = value != slide.default;
        g.text(&slider_text(slide.style, value), RX + RW - 70.0, y, 70.0, step, 13.0, BOLD, if changed { GREEN } else { SOFT }, RIGHT);
    }

    /// What stands in place of a preview that is not there: `told` is what to say of a picture that has none.
    fn no_preview(&self, told: &'static str) -> (&'static str, u32) {
        if self.preview_coming.is_some() { ("Loading...", DIM) } else { (told, WARN) }
    }

    /// True when the render target was lost while drawing: the window has to be painted once more.
    unsafe fn paint(&mut self, window: HWND) -> Result<bool> {
        if self.gfx.is_none() {
            let mut rc = RECT::default();
            GetClientRect(window, &mut rc)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd: window, pixelSize: D2D_SIZE_U { width: rc.right.max(1) as u32, height: rc.bottom.max(1) as u32 }, ..Default::default() };
            let target = self.d2d.CreateHwndRenderTarget(&props, &hwnd_props)?;
            self.gfx = Some(Gfx::new(&target, self.dwrite.clone())?);
            // Bitmaps belong to their render target.
            self.preview_of = None;
            self.preview = None;
            self.thumbs.clear();
            self.view = None;
        }
        // The preview follows the picture shown in the selected place.
        // (In the handles' and the faders' section of "Colours and lines": the picture of its box.)
        let shown = match boxed(self.tab) {
            _ if self.crop.is_some() => self.crop.as_ref().map(|c| c.path.clone()),
            Some(place) if self.selected == LOOK => self.rows[place].path.clone(),
            _ => self.row().path.clone(),
        };
        if self.preview_of.as_ref() != Some(&shown) {
            (self.preview, self.preview_why) = (None, None);
            self.preview_coming = shown.as_ref().and_then(|path| Reading::start(window, path, 1200));
            if shown.is_some() && self.preview_coming.is_none() {
                self.preview_why = Some(Trouble::NoRoom);
            }
            self.preview_of = Some(shown);
        }
        if let Some(made) = self.preview_coming.as_ref().zip(self.gfx.as_ref()).and_then(|(coming, g)| coming.get(g)) {
            self.preview_coming = None;
            (self.preview, self.preview_why) = made.map_or_else(|why| (None, Some(why)), |made| (Some(made), None));
        }
        self.make_view();
        self.make_thumb(window);
        let Some(g) = self.gfx.as_ref() else { return Ok(false) };
        g.t.BeginDraw();
        g.zoom(self.scale);
        g.t.Clear(Some(&D2D1_COLOR_F { r: (BG >> 16 & 255) as f32 / 255.0, g: (BG >> 8 & 255) as f32 / 255.0, b: (BG & 255) as f32 / 255.0, a: 1.0 }));
        self.draw_list(g);
        self.draw_place(g);
        // The resize grip: three strokes in the bottom right corner, as on the deck.
        for k in 0..3 {
            let d = 4.0 + 4.0 * k as f32;
            g.line(CW - 2.0, CH - d, CW - d, CH - 2.0, 1.3, 0xAEBBC6, 0.8);
        }
        // A failed EndDraw (device lost) means a new target next time.
        if g.t.EndDraw(None, None).is_err() {
            self.gfx = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// The list of places on the left.
    fn draw_list(&self, g: &Gfx) {
        g.rr(LX, 12.0, LW, CH - 24.0, 9.0, CARD, 1.0);
        g.rr_o(LX, 12.0, LW, CH - 24.0, 9.0, 1.0, RING, 1.0);
        let aimed = aim::get();
        self.draw_view(g, aimed.as_ref());
        for (heading, x, y) in GROUPS {
            g.text(heading, x + 8.0, y - 22.0, LW / 2.0 - 30.0, 20.0, 12.0, BOLD, TITLE, LEFT);
        }
        for (n, (i, tab)) in LIST.into_iter().enumerate() {
            let (x, y, w, h) = list_rect(n);
            let selected = n == self.at();
            // What the mouse is on, on the deck or in the small picture, is set on this page.
            let meant = self.hover != Hit::List(n) && aimed.as_ref().is_some_and(|aim| (entry_of(aim.page.0), if aim.page.0 == LOOK { listed(aim.page.1) } else { aim.page.1 }) == (i, tab));
            if selected {
                g.rr(x, y, w, h, 7.0, GREEN, 0.20);
                g.rr_o(x, y, w, h, 7.0, 1.2, GREEN, 1.0);
            } else if self.hover == Hit::List(n) {
                g.rr(x, y, w, h, 7.0, 0xFFFFFF, 0.07);
            }
            if meant && !selected {
                g.rr_o(x, y, w, h, 7.0, 1.4, aim::MARK, 1.0);
            }
            let ink = if selected || meant { 0xFFFFFF } else { TEXT };
            g.text(list_name(n), x + 12.0, y, w - 18.0, h, 13.0, if selected { BOLD } else { 0 }, ink, LEFT);
            // How many pictures the place has (an entry of five: all its five together).
            let rows = match (i, tab) {
                (LOOK, _) => &[][..],
                (BACKGROUND, 1) => {
                    if !self.layers.rows.is_empty() {
                        g.text(&self.layers.rows.len().to_string(), x, y, w - 10.0, h, 12.0, BOLD, GREEN, RIGHT);
                    }
                    &[][..]
                }
                _ => &self.rows[i..i + several(i).map_or(1, |(_, n)| n)],
            };
            let count: usize = rows.iter().map(|r| r.count).sum();
            if count > 0 && rows.iter().all(|r| r.count == 0 || r.opacity == 0) {
                g.text("hidden", x, y, w - 10.0, h, 11.0, 0, WARN, RIGHT);
            } else if count > 0 {
                g.text(&count.to_string(), x, y, w - 10.0, h, 12.0, BOLD, GREEN, RIGHT);
            }
        }
        g.text("Green number: how many pictures are there.", LX + 16.0, 645.0, LW / 2.0 - 20.0, 18.0, 11.0, 0, SOFT, LEFT);
    }

    /// The small live picture of the deck, with what is pointed at marked on it.
    fn draw_view(&self, g: &Gfx, aimed: Option<&aim::Aim>) {
        let (x, y, w, h) = VIEW;
        g.rr(x, y, w, h, 5.0, WELL, 1.0);
        if let Some((_, bitmap)) = &self.view {
            let dest = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
            unsafe { g.t.DrawBitmap(bitmap, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
        }
        if let Some(aim) = aimed {
            aim::outline(g, &aim.areas, x, y, w / crate::layout::W);
        }
        g.rr_o(x - 1.0, y - 1.0, w + 2.0, h + 2.0, 5.0, 1.0, RING, 1.0);
        let (tx, ty, tw, th) = VIEW_TEXT;
        match aimed {
            Some(aim) if self.hover == Hit::View => g.text(&format!("{}  -  click to change it", aim.name), tx, ty, tw, th, 13.0, BOLD, 0xFFFFFF, CENTER),
            Some(aim) => g.text(&aim.name, tx, ty, tw, th, 13.0, BOLD, 0xFFFFFF, CENTER),
            None => g.text("Point at anything here to see what it is, and click to change it", tx, ty, tw, th, 12.0, 0, SOFT, CENTER),
        }
    }

    /// Brings the small picture up to date, and says how large it is needed.
    unsafe fn make_view(&mut self) {
        aim::want((VIEW.2 * self.scale).round().max(1.0) as u32);
        let Some(g) = &self.gfx else { return };
        let have = self.view.as_ref().map(|(number, _)| *number);
        let made = aim::shot(|shot| {
            if shot.width == 0 || have == Some(shot.number) {
                return None;
            }
            let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE }, dpiX: 96.0, dpiY: 96.0 };
            let size = D2D_SIZE_U { width: shot.width, height: shot.height };
            g.t.CreateBitmap(size, Some(shot.pixels.as_ptr() as *const _), shot.width * 4, &props).ok().map(|bitmap| (shot.number, bitmap))
        });
        if made.is_some() {
            self.view = made;
        }
    }

    /// The row of the deck's own colour on the General page.
    fn draw_base(&self, g: &Gfx) {
        let base = self.row().extra[1];
        let (x, y, w, h) = colour_row(BASE_Y);
        g.rr(x, y, w, h, 8.0, CARD, 1.0);
        g.rr_o(x, y, w, h, 8.0, 1.0, RING, 1.0);
        let (sx, sy, sw, sh) = swatch_rect(BASE_Y);
        g.rr(sx, sy, sw, sh, 6.0, if base >= 0 { base as u32 } else { crate::draw::BG }, 1.0);
        g.rr_o(sx, sy, sw, sh, 6.0, 1.0, TEXT, 1.0);
        g.text("Main background", x + 68.0, y + 3.0, 240.0, 17.0, 13.0, BOLD, TEXT, LEFT);
        g.text(if base >= 0 { "your colour, under every picture" } else { "Voicemeeter's own, under every picture" }, x + 68.0, y + 19.0, 240.0, 14.0, 11.0, 0, if base >= 0 { GREEN } else { SOFT }, LEFT);
        self.dropper(g, colour_pick(BASE_Y), Hit::BaseDropper, true, (BACKGROUND, BASE));
        self.button(g, colour_change(BASE_Y), "Change...", Hit::BaseChange, true);
        self.button(g, colour_reset(BASE_Y), "Reset", Hit::BaseReset, base >= 0);
    }

    /// The button "All" beside them.
    fn chip_all(&self, g: &Gfx, rect: Rc) {
        self.chip_box(g, rect, "All", self.all, self.hover == Hit::All);
    }

    fn chip_box(&self, g: &Gfx, (x, y, w, h): Rc, name: &str, on: bool, over: bool) {
        g.rr(x, y, w, h, 7.0, if on { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
        g.rr_o(x, y, w, h, 7.0, if on { 1.4 } else { 1.0 }, if on { GREEN } else if over { HOVER_LINE } else { RING }, 1.0);
        g.text(name, x, y - 1.0, w, h, if name.len() > 1 { 12.0 } else { 14.0 }, BOLD, if on { 0xFFFFFF } else { TEXT }, CENTER);
    }

    /// One of the buttons that pick one of several places. A dot under its name: it has pictures.
    fn chip(&self, g: &Gfx, rect: Rc, name: &str, place: usize, now: usize) {
        self.chip_box(g, rect, name, now == place && self.together().is_none(), self.hover == Hit::Entry(place));
        let (x, y, w, h) = rect;
        if self.rows[place].count > 0 {
            g.circ(x + w / 2.0, y + h - 4.0, 1.8, if self.rows[place].opacity == 0 { WARN } else { GREEN }, 1.0);
        }
    }

    /// Everything for the selected place, on the right.
    unsafe fn draw_place(&self, g: &Gfx) {
        let row = self.row();
        let picture = row.count > 0;
        g.text(if self.crop.is_some() { "Crop picture" } else { self.heading() }, RX, 12.0, RW, 30.0, 20.0, BOLD, TEXT, LEFT);
        if let Some((first, n)) = several(self.selected) {
            for k in 0..n {
                self.chip(g, chip_rect(first, k), &chip_name(first, k), first + k, self.selected);
            }
            if let Some(rect) = all_chip(first) {
                self.chip_all(g, rect);
            }
        }
        if self.selected == LOOK {
            self.draw_look(g);
            return;
        }
        let background = self.selected == BACKGROUND;
        if background {
            if self.free {
                self.draw_layers(g);
                return;
            }
        }
        // Beside the title, or under the notes where the title's line is full.
        let round = self.selected >= ROUND && self.selected <= ROUND_LAST;
        let state_y = if round { 624.0 } else { 14.0 };
        if picture && row.opacity == 0 {
            g.text("Hidden: opacity is 0 %", RX, state_y, RW, 28.0, 12.0, 0, WARN, RIGHT);
        } else if self.outside() {
            g.text("Not visible: moved away", RX, state_y, RW, 28.0, 12.0, 0, WARN, RIGHT);
        } else if picture && !background && !round {
            g.text(&format!("{} picture{}", row.count, if row.count == 1 { "" } else { "s" }), RX, 14.0, RW, 28.0, 12.0, 0, DIM, RIGHT);
        }
        // The preview.
        let (px, py, pw, ph) = self.spot(PREVIEW);
        g.rr(px, py, pw, ph, 9.0, WELL, 1.0);
        match &self.preview {
            Some(bitmap) => {
                let size = bitmap.GetSize();
                if size.width >= 1.0 && size.height >= 1.0 {
                    let k = ((pw - 16.0) / size.width).min((ph - 16.0) / size.height);
                    let (dw, dh) = (size.width * k, size.height * k);
                    let (cx, cy) = (px + pw / 2.0, py + ph / 2.0);
                    let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
                    g.t.DrawBitmap(bitmap, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
            }
            None if picture => {
                let (told, ink) = self.no_preview(self.preview_why.map_or("This picture cannot be shown.", Trouble::told));
                g.text(told, px, py, pw, ph, 13.0, 0, ink, CENTER);
            }
            None => {
                g.text("No picture", px, py + ph / 2.0 - 24.0, pw, 26.0, 18.0, BOLD, DIM, CENTER);
                let how = if background { "Press \"Add picture...\" to put one behind the whole deck" } else { "Press \"Add picture...\" to put one in this place" };
                g.text(how, px, py + ph / 2.0 + 2.0, pw, 20.0, 12.0, 0, DIM, CENTER);
            }
        }
        g.rr_o(px, py, pw, ph, 9.0, 1.0, RING, 1.0);
        // Which picture, with the buttons to switch.
        let prev = self.spot(PREV);
        self.arrow(g, prev, Hit::Previous, self.usable(Hit::Previous), false);
        self.arrow(g, self.spot(NEXT_BTN), Hit::Next, self.usable(Hit::Next), true);
        // What is the matter with a picture without a preview stands in the preview's place.
        let noted = picture && !row.note.is_empty() && self.preview.is_some();
        let caption = if noted { format!("{}  -  {}", shortened(&row.caption, 26), row.note) } else if picture { shortened(&row.caption, 58) } else { "-".to_string() };
        g.text(&caption, RX + 42.0, prev.1, RW - 84.0, prev.3, 13.0, 0, if noted { WARN } else if picture { SOFT } else { OFF_TEXT }, CENTER);
        self.button(g, self.spot(ADD), "Add picture...", Hit::Add, true);
        self.button(g, self.spot(REMOVE_BTN), "Remove this picture", Hit::Remove, picture);
        self.slider_numbers().for_each(|k| self.slider(g, k));
        self.draw_panes(g);
        if self.pane == treatpage::PLACE {
            self.button(g, self.spot(RESET_BTN), "Reset position and size", Hit::Reset, picture);
        }
        let help = self.pane_help();
        if background {
            self.draw_base(g);
            g.text("Themes", RX, 469.0, 120.0, 20.0, 12.0, BOLD, TITLE, LEFT);
            g.text("everything you set, kept under a number", RX + 60.0, 469.0, RW - 60.0, 20.0, 11.0, 0, SOFT, LEFT);
            for n in 0..5 {
                let kept = Theme::preset_exists(n);
                self.button(g, preset_rect(n), &format!("Save {}", n + 1), Hit::Preset(n), true);
                self.button(g, preset_rect(n + 5), &if kept { format!("Load {}", n + 1) } else { "empty".to_string() }, Hit::Preset(n + 5), kept);
            }
            self.button(g, preset_rect(10), "New theme", Hit::Preset(10), true);
            self.button(g, preset_rect(11), "Share theme...", Hit::Preset(11), true);
            self.button(g, preset_rect(12), "Open shared...", Hit::Preset(12), true);
            self.button(g, preset_rect(13), "Undo theme change", Hit::Preset(13), self.usable(Hit::Preset(13)));
            self.button(g, SIZE_BTN, "Reset window size", Hit::Size, true);
            g.text("Load, Open and New (the original look) replace what is shown now; Undo brings it back.", RX, 610.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            g.text("Sleep after: seconds in another program until the deck stops drawing.", RX, 626.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            g.text(if self.pane == treatpage::PLACE { "Drag a slider, turn the mouse wheel over it, or double-click it to put it back." } else { help[0] }, RX, 642.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            return;
        }
        g.text(help[0], RX, 539.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        g.text(help[1], RX, 555.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        if self.selected == HANDLES {
            g.text("The picture takes the place of the small square of every panel.", RX, 572.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            self.button(g, JUMP_BTN, "Colour, size, show / hide of the handles...", Hit::Jump, true);
        }
        if self.selected == KNOBS {
            g.text("The picture is always cut to the shape of the knob, at any size and place.", RX, 572.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            self.button(g, JUMP_BTN, "Shape, colours and value of the knobs...", Hit::Jump, true);
        }
        if self.selected == POPUPS {
            g.text("Shown in the panel that a right click on Comp., Gate or Denoiser opens.", RX, 572.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            self.button(g, JUMP_BTN, "Colours and background of these panels...", Hit::Jump, true);
        }
        let all = self.all_note();
        if let Some((what, differ)) = &all {
            g.text(what, RX, if round { 572.0 } else { 570.0 }, RW, 16.0, 11.0, 0, TEXT, LEFT);
            if let Some(differ) = differ {
                g.text(differ, RX, if round { 640.0 } else { 570.0 }, RW, 16.0, 11.0, 0, WARN, if round { LEFT } else { RIGHT });
            }
        }
        if round && all.is_none() {
            g.text(&format!("{}: the same picture inside each, always cut to the circle.", LABELS[self.selected]), RX, 572.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        }
        if round {
            self.button(g, JUMP_BTN, "Colours and lines of the round knobs...", Hit::Jump, true);
        }
        if self.selected >= EFFECT && self.selected <= EFFECT_LAST {
            g.text("The picture is cut to the shape of the button, under its name and ON / OFF.", RX, 572.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            self.button(g, JUMP_BTN, "Colours and lines of these buttons...", Hit::Jump, true);
        }
        if self.selected < 5 {
            self.button(g, PANEL_JUMP, "Lines inside the panels, handles...", Hit::Jump, true);
            g.text("One picture per view of the panel", RX, 587.0, RW, 18.0, 12.0, BOLD, TITLE, LEFT);
            g.text("Add up to three: 1 = Position (3D Panel), 2 = Voice (Color Panel), 3 = Modulation (Fx Panel).", RX, 604.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
            g.text("A right click on the panel changes its view, and the picture with it. A single picture stays on all three.", RX, 620.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        }
    }
}

impl State {
    /// The right side for "Colours and lines": a row of section tabs, and the controls of the section shown,
    /// one below the other.
    fn draw_look(&self, g: &Gfx) {
        g.fill(RX, 46.0, RW, 1.0, RING, 1.0);
        if listed(self.tab) == CASSETTE {
            for (k, (tab, name)) in PARTS.into_iter().enumerate() {
                let ((x, y, w, h), on, over) = (part_rect(k), self.tab == tab, self.hover == Hit::Part(k));
                g.rr(x, y, w, h, 7.0, if on { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
                g.rr_o(x, y, w, h, 7.0, if on { 1.4 } else { 1.0 }, if on { GREEN } else if over { HOVER_LINE } else { RING }, 1.0);
                g.text(name, x, y - 1.0, w, h, 12.0, BOLD, if on { 0xFFFFFF } else { TEXT }, CENTER);
            }
        }
        let extra = self.row().extra;
        let pointed = aim::get().filter(|aim| aim.page == (LOOK, self.tab) && aim.spot.is_some());
        let (items, end) = tab_layout(self.tab);
        for (item, top) in items {
            match item {
                Item::Colour(n) => {
                    let (name, none) = look_name(n);
                    let colour = look_colour(self.row(), n);
                    let (x, y, w, h) = colour_row(top);
                    g.rr(x, y, w, h, 8.0, CARD, 1.0);
                    // The colour that was pointed at.
                    let meant = pointed.as_ref().map_or(self.found, |aim| aim.spot) == Some(n);
                    g.rr_o(x, y, w, h, 8.0, if meant { 1.6 } else { 1.0 }, if meant { aim::MARK } else { RING }, 1.0);
                    let (sx, sy, sw, sh) = swatch_rect(top);
                    if colour >= 0 {
                        g.rr(sx, sy, sw, sh, 6.0, colour as u32, 1.0);
                    } else {
                        // No colour of the user's: an empty swatch with a stroke through it.
                        g.rr(sx, sy, sw, sh, 6.0, WELL, 1.0);
                        g.line(sx + 8.0, sy + sh - 6.0, sx + sw - 8.0, sy + 6.0, 1.4, OFF_TEXT, 1.0);
                    }
                    g.rr_o(sx, sy, sw, sh, 6.0, 1.0, TEXT, 1.0);
                    g.text(name, x + 68.0, y + 3.0, 240.0, 17.0, 13.0, BOLD, TEXT, LEFT);
                    g.text(if colour >= 0 { "your colour" } else { none }, x + 68.0, y + 19.0, 240.0, 14.0, 11.0, 0, if colour >= 0 { GREEN } else { SOFT }, LEFT);
                    self.dropper(g, colour_pick(top), Hit::Dropper(n), true, (LOOK, look_set(n).0));
                    self.button(g, colour_change(top), "Change...", Hit::Change(n), true);
                    self.button(g, colour_reset(top), "Reset", Hit::ResetOne(n), colour >= 0);
                    if let Some(hit) = row_switch(n) {
                        let on = match hit {
                            Hit::OutArrows => self.row().knob.out_arrows,
                            Hit::PadLines => self.row().knob.pad_lines,
                            Hit::MeterEdge => self.row().knob.meter_edged,
                            Hit::StateBack => self.row().knob.state_back,
                            _ => extra[27] >> 3 & 1 == 1,
                        };
                        self.button(g, colour_switch(top), if on { "Shown" } else { "Hidden" }, hit, true);
                    }
                }
                Item::Tracks => {
                    for (k, track) in knobs::Track::ALL.into_iter().enumerate() {
                        let (x, y, w, h) = track_rect(k, top);
                        let (on, over) = (self.row().knob.track == track, self.hover == Hit::Track(k));
                        g.rr(x, y, w, h, 7.0, if on { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
                        g.rr_o(x, y, w, h, 7.0, if on { 1.4 } else { 1.0 }, if on { GREEN } else if over { HOVER_LINE } else { RING }, 1.0);
                        let ink = if on || over { 0xFFFFFF } else { TEXT };
                        track.draw(g, x + 8.0, y + 5.0, 11.0, h - 10.0, Some(1.3), ink);
                        g.text(track.name(), x + 23.0, y, w - 24.0, h, 11.0, 0, ink, LEFT);
                    }
                }
                Item::Shapes => {
                    g.text("Shape of the knob, and of the fader under it", RX, top + 2.0, RW, 20.0, 12.0, BOLD, TITLE, LEFT);
                    for (k, shape) in knobs::Shape::ALL.into_iter().enumerate() {
                        let (x, y, w, h) = shape_rect(k, top);
                        let (on, over) = (self.row().knob.shape == shape, self.hover == Hit::Shape(k));
                        g.rr(x, y, w, h, 7.0, if on { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
                        g.rr_o(x, y, w, h, 7.0, if on { 1.4 } else { 1.0 }, if on { GREEN } else if over { HOVER_LINE } else { RING }, 1.0);
                        let ink = if on || over { 0xFFFFFF } else { TEXT };
                        g.shape_o(&shape.outline(0.0, 0.0, knobs::STRIP_R, 1.0).at(x + w / 2.0, y + 24.0, 0.75), 2.0, ink, 1.0);
                        g.text(shape.name(), x, y + h - 19.0, w, 16.0, 11.0, 0, ink, CENTER);
                    }
                }
                Item::Slide(k) => self.slider(g, k),
                Item::Btn(hit) => {
                    let label = match hit {
                        Hit::KnobValue => format!("Value on a knob with a picture: {}", if self.row().knob.value { "shown" } else { "hidden" }),
                        Hit::Surround(n) => format!("Front / Rear panels, {}: {}", ["corner squares", "square frame", "outer outline"][n.min(2)], if extra[27] >> n & 1 == 1 { "shown" } else { "hidden" }),
                        Hit::Brand(n) => format!("Header, {}: {}", ["VOICEMEETER logo", "Potato", "web addresses", "loudspeakers logo", "VB-AUDIO Software", "R and A marks"][n.min(5)], if extra[9] >> n & 1 == 1 { "shown" } else { "hidden" }),
                        Hit::Style => (if extra[4] == 1 { "Meter style: plain bars (click for cells)" } else { "Meter style: cells (click for bars)" }).to_string(),
                        Hit::Toggle(k) => format!("{}: {}", LOOK_TOGGLES[k.min(3)], if extra[if k == 3 { 18 } else { 14 + k }] == 1 { "shown" } else { "hidden" }),
                        Hit::Jump => "Put a picture on the handles...".to_string(),
                        _ => "Reset window size".to_string(),
                    };
                    self.button(g, button_rect(top), &label, hit, true);
                }
            }
        }
        for (n, line) in TABS[self.tab.min(TABS.len() - 1)].2.split('\n').enumerate() {
            g.text(line, RX, end + 8.0 + 16.0 * n as f32, RW, 16.0, 11.0, 0, SOFT, LEFT);
        }
        if let Some(place) = boxed(self.tab) {
            self.draw_box(g, place);
        }
        g.text("Click a part in the small picture, or middle click it on the mixer: all its settings open here.", RX, 624.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
        g.text("Drag a slider, turn the mouse wheel over it, or double-click it to put it back.", RX, 640.0, RW, 16.0, 11.0, 0, SOFT, LEFT);
    }
}

impl State {
    /// In the handles' section: the picture that takes the place of the small squares, with its buttons.
    /// In the faders' section: the picture inside the knobs, shown as one knob has it.
    fn draw_box(&self, g: &Gfx, place: usize) {
        let row = &self.rows[place];
        let (round, popups) = (place >= ROUND, place == POPUPS);
        let knobs = place == KNOBS || round;
        g.fill(RX, BOX_Y - 10.0, RW, 1.0, RING, 1.0);
        if round {
            for k in 0..crate::theme::ROUNDS {
                self.chip(g, round_chip(k, BOX_Y - 3.0, 24.0), &chip_name(ROUND, k), ROUND + k, place);
            }
            self.chip_all(g, round_all(BOX_Y - 3.0, 24.0));
        }
        g.text(if round { "Picture inside, of" } else if knobs { "Picture inside the knob" } else if popups { "Picture in these panels" } else { "Picture in place of the square" }, RX, BOX_Y, RW, 18.0, 12.0, BOLD, TITLE, LEFT);
        let (px, py, pw, ph) = BOX_PREVIEW;
        g.rr(px, py, pw, ph, 9.0, WELL, 1.0);
        match &self.preview {
            Some(bitmap) if row.count > 0 && knobs => unsafe {
                let shape = if round { knobs::Outline { shape: knobs::Shape::Circle, cx: 0.0, cy: 0.0, hw: 20.0, hh: 20.0, round: 0.0 } } else { self.row().knob.shape.outline(0.0, 0.0, knobs::STRIP_R, 1.5) };
                let o = shape.at(px + pw / 2.0, py + ph / 2.0, ((pw - 24.0) / shape.hw).min((ph - 24.0) / shape.hh) / 2.0);
                let size = bitmap.GetSize();
                if size.width >= 1.0 && size.height >= 1.0 {
                    // As Theme::draw_place puts it into a knob.
                    let k = (o.hw * 2.0 / size.width).max(o.hh * 2.0 / size.height) * row.fit[2] as f32 / 100.0;
                    let (dw, dh) = (size.width * k, size.height * k);
                    let (cx, cy) = (o.cx + o.hw * 2.0 * row.fit[0] as f32 / 100.0, o.cy + o.hh * 2.0 * row.fit[1] as f32 / 100.0);
                    let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
                    g.picture_in(&o, bitmap, [0; 2], &dest, row.opacity as f32 / 100.0, &Turn::of(&crate::theme::treat_of(&row.fit)));
                }
                g.shape_o(&o, 2.0, TEXT, 1.0);
            },
            Some(bitmap) if row.count > 0 => unsafe {
                let size = bitmap.GetSize();
                if size.width >= 1.0 && size.height >= 1.0 {
                    let k = ((pw - 12.0) / size.width).min((ph - 12.0) / size.height);
                    let (dw, dh) = (size.width * k, size.height * k);
                    let (cx, cy) = (px + pw / 2.0, py + ph / 2.0);
                    let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
                    g.t.DrawBitmap(bitmap, Some(&dest), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                }
            },
            _ if row.count > 0 => {
                let (told, ink) = self.no_preview("Cannot be shown");
                g.text(told, px, py, pw, ph, 12.0, 0, ink, CENTER);
            }
            _ => g.text("No picture", px, py, pw, ph, 15.0, BOLD, DIM, CENTER),
        }
        g.rr_o(px, py, pw, ph, 9.0, 1.0, RING, 1.0);
        let caption = if row.count > 0 { shortened(&row.caption, 44) } else { (if knobs { "The plain knob is drawn." } else if popups { "No picture: the background colour alone." } else { "The plain square is drawn." }).to_string() };
        g.text(&caption, RX + 186.0, BOX_Y + 24.0, 340.0, 22.0, 12.5, 0, if row.count > 0 { TEXT } else { SOFT }, LEFT);
        self.button(g, BOX_ADD, "Add picture...", Hit::BoxAdd, true);
        self.button(g, BOX_REMOVE, "Remove picture", Hit::BoxRemove, self.usable(Hit::BoxRemove));
        self.arrow(g, BOX_PREV, Hit::BoxPrevious, self.usable(Hit::BoxPrevious), false);
        self.arrow(g, BOX_NEXT, Hit::BoxNext, self.usable(Hit::BoxNext), true);
        self.button(g, BOX_MORE, if knobs || popups { "Size, place, opacity, background..." } else { "More: opacity, remove background..." }, Hit::Jump, true);
        let note = self.preview_why.map_or(row.note, Trouble::note);
        let noted = row.count > 0 && !note.is_empty();
        let all = self.all_note();
        if let Some(differ) = all.as_ref().and_then(|(_, differ)| differ.as_ref()) {
            g.text(differ, RX + 186.0, BOX_Y + 141.0, 340.0, 16.0, 11.0, 0, WARN, LEFT);
        }
        let hint = if noted { note } else if all.is_some() { "Every round knob: inputs 1-5, Virtual Inputs, Hardware Out" } else if round { LABELS[place] } else if knobs { "Always cut to the shape: nothing of it shows outside." } else if popups { "Background \"off\" = none, as the mixer around it." } else { "The picture's size follows \"Panel handle size\" above." };
        g.text(hint, RX + 186.0, BOX_Y + 126.0, 340.0, 16.0, 11.0, 0, if noted { WARN } else { SOFT }, LEFT);
    }
}

/// The mouse is at the point of the settings window: marks on the deck what is meant.
unsafe fn point_at(x: f32, y: f32) {
    let Some((view, aimed)) = with(|state| (state.hover == Hit::View, if state.drag.is_some() { None } else { state.aimed() })) else { return };
    if view {
        let (dx, dy) = ((x - VIEW.0) * crate::layout::W / VIEW.2, (y - VIEW.1) * crate::layout::H / VIEW.3);
        let owner = hwnd(OWNER.load(Ordering::Relaxed));
        SendMessageW(owner, WM_PANEL_AT, WPARAM(0), LPARAM(dx.max(0.0) as isize | (dy.max(0.0) as isize) << 16));
    } else {
        tell(aimed);
    }
}

unsafe fn tell(aimed: Option<aim::Aim>) {
    if aim::set(aimed) {
        let _ = InvalidateRect(hwnd(OWNER.load(Ordering::Relaxed)), None, false);
    }
}

const THEME_FILTER: &str = "PotatoDeck themes (*.potatotheme)\0*.potatotheme\0All files (*.*)\0*.*\0";

fn documents() -> String {
    std::env::var("USERPROFILE").map(|home| format!(r"{home}\Documents")).unwrap_or_default()
}

unsafe fn say(window: HWND, text: &str) {
    MessageBoxW(window, &windows::core::HSTRING::from(text), w!("PotatoDeck"), MB_OK | MB_ICONINFORMATION);
}

/// Does what a click led to. The window's state is not held here: the owner calls back into it.
unsafe fn run(window: HWND, act: Act) {
    let owner = hwnd(OWNER.load(Ordering::Relaxed));
    // With "All" chosen, what is changed is changed everywhere.
    let spread = |place: usize| with(|state| state.spread(place)).unwrap_or(place);
    match act {
        Act::Nothing => {}
        Act::Send(place, action, value) => {
            let place = if action == SELECT { place } else { spread(place) };
            SendMessageW(owner, WM_PANEL, WPARAM(place | action << 8), LPARAM(value));
        }
        Act::AddDialog(_) | Act::LayerDialog => {
            let (place, action, what) = match act {
                Act::AddDialog(place) => (place, CHOSEN, title(place)),
                _ => (BACKGROUND, LAYER_ADD, "Free pictures"),
            };
            let pictures = std::env::var("USERPROFILE").map(|home| format!(r"{home}\Pictures")).unwrap_or_default();
            if let Some(path) = crate::menu::file_dialog(window, &format!("Picture for: {what}"), crate::pictures::FILTER, &pictures, None) {
                *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
                SendMessageW(owner, WM_PANEL, WPARAM(spread(place) | action << 8), LPARAM(0));
            }
        }
        Act::ShareTheme => {
            let Some(path) = crate::menu::file_dialog(window, "Share this theme: one file with its pictures", THEME_FILTER, &documents(), Some(bundle::EXTENSION)) else { return };
            SendMessageW(owner, WM_PANEL, WPARAM(BACKGROUND | SAVE_NOW << 8), LPARAM(0));
            let done = Theme::saved().ok_or_else(|| std::io::Error::other("The settings could not be read.")).and_then(|text| bundle::write(std::path::Path::new(&path), &text));
            match done {
                Ok(0) => {}
                Ok(n) => say(window, &format!("The theme was saved, but {n} of its pictures could not be found and are not in it.")),
                Err(error) => say(window, &format!("The theme could not be saved.\n{error}")),
            }
        }
        Act::OpenTheme => {
            let Some(path) = crate::menu::file_dialog(window, "Open a shared theme", THEME_FILTER, &documents(), None) else { return };
            let Some(folder) = Theme::shared_folder() else { return };
            match bundle::read(std::path::Path::new(&path), &folder) {
                Ok(text) => {
                    *PICKED.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
                    SendMessageW(owner, WM_PANEL, WPARAM(BACKGROUND | OPEN_THEME << 8), LPARAM(0));
                }
                Err(error) => say(window, &format!("The theme could not be opened.\n{error}")),
            }
        }
        Act::ColourDialog(place, action, start) => {
            let Some((scale, (name, back, (x, y, w, h)))) = with(|state| (state.scale, state.asked(place, action))) else { return };
            let mut at = POINT::default();
            let _ = ClientToScreen(window, &mut at);
            let px = |v: f32| (v * scale).round() as i32;
            let place = spread(place);
            with(|state| BEFORE.with(|before| before.replace(state.treated())));
            let row = RECT { left: at.x + px(x), top: at.y + px(y), right: at.x + px(x + w), bottom: at.y + px(y + h) };
            crate::colours::open(window, scale, crate::colours::Ask { deck: owner, place, action, name, start, back, row });
        }
        // The answer comes as WM_PICKED.
        Act::Pick(place, action) => {
            if let Some(token) = crate::picker::start(window) {
                with(|state| state.picking = Some((token, place, action)));
            }
        }
    }
    with(|state| state.lead());
    redraw();
}

unsafe extern "system" fn wndproc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::embed::guard("the settings window", || DefWindowProcW(window, msg, wparam, lparam), || window_proc(window, msg, wparam, lparam))
}

unsafe fn window_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // The mouse position in layout units.
    let scale = with(|state| state.scale).unwrap_or(1.0);
    let point = |x: i32, y: i32| (x as f32 / scale, y as f32 / scale);
    let mouse = || point((lparam.0 & 0xFFFF) as i16 as i32, (lparam.0 >> 16 & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(window, &mut ps);
            let lost = with(|state| state.paint(window).unwrap_or(false)).unwrap_or(false);
            let _ = EndPaint(window, &ps);
            // Only after a lost target, not when a target cannot be made: that would paint without end.
            if lost {
                let _ = InvalidateRect(window, None, false);
            }
        }
        // Everything is painted in WM_PAINT.
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            let (width, height) = ((lparam.0 & 0xFFFF) as u32, (lparam.0 >> 16 & 0xFFFF) as u32);
            with(|state| {
                if width > 0 {
                    state.scale = width as f32 / CW;
                }
                if let Some(g) = &state.gfx {
                    if width > 0 && height > 0 && g.resize(width, height).is_err() {
                        state.gfx = None;
                    }
                }
            });
            redraw();
        }
        // Moved to a screen with another scaling: lparam is the window rectangle Windows suggests.
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as f32;
            with(|state| state.scale = (dpi / 96.0).max(0.5));
            let to = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(window, None, to.left, to.top, to.right - to.left, to.bottom - to.top, SWP_NOZORDER | SWP_NOACTIVATE);
            redraw();
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse();
            if let Some((dx, dy)) = with(|state| state.sizing).flatten() {
                // Along the diagonal: both directions count.
                let (w, h) = ((lparam.0 & 0xFFFF) as i16 as i32 + dx, (lparam.0 >> 16 & 0xFFFF) as i16 as i32 + dy);
                resize(window, (w as f32 / CW + h as f32 / CH) / 2.0);
                return LRESULT(0);
            }
            let (act, track) = with(|state| {
                let track = !std::mem::replace(&mut state.tracking, true);
                if let Some(k) = state.drag {
                    return (state.set_slider(k, state.slider_at(k, x)), track);
                }
                if !state.crop_moved(x, y) {
                    state.hover = state.hit(x, y);
                }
                (Act::Nothing, track)
            })
            .unwrap_or((Act::Nothing, false));
            point_at(x, y);
            if track {
                let mut leave = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut leave);
            }
            run(window, act);
        }
        WM_MOUSELEAVE => {
            with(|state| {
                state.tracking = false;
                state.hover = Hit::Nothing;
            });
            tell(None);
            redraw();
        }
        // Over the grip the cursor becomes the diagonal arrow, as on the deck.
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(window, &mut pt);
            let (x, y) = point(pt.x, pt.y);
            let cursor = if in_grip(x, y) { Some(IDC_SIZENWSE) } else { with(|state| state.crop_cursor(x, y)).flatten() };
            let Some(cursor) = cursor else { return DefWindowProcW(window, msg, wparam, lparam) };
            SetCursor(LoadCursorW(None, cursor).unwrap_or_default());
            return LRESULT(1);
        }
        // A double click on the grip: the normal size.
        WM_LBUTTONDBLCLK if in_grip(mouse().0, mouse().1) => {
            resize(window, GetDpiForWindow(window).max(96) as f32 / 96.0);
            run(window, Act::Send(LOOK, SETTINGS_SIZE, percent()));
        }
        WM_LBUTTONDOWN if in_grip(mouse().0, mouse().1) => {
            let mut rc = RECT::default();
            let _ = GetClientRect(window, &mut rc);
            let (px, py) = ((lparam.0 & 0xFFFF) as i16 as i32, (lparam.0 >> 16 & 0xFFFF) as i16 as i32);
            with(|state| state.sizing = Some((rc.right - px, rc.bottom - py)));
            SetCapture(window);
        }
        WM_LBUTTONUP if with(|state| state.sizing.take()).flatten().is_some() => {
            let _ = ReleaseCapture();
            run(window, Act::Send(LOOK, SETTINGS_SIZE, percent()));
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = mouse();
            with(|state| state.hover = state.hit(x, y));
            point_at(x, y);
            let act = with(|state| state.down(x, y, msg == WM_LBUTTONDBLCLK)).unwrap_or(Act::Nothing);
            SetCapture(window);
            run(window, act);
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse();
            let act = with(|state| state.up(x, y)).unwrap_or(Act::Nothing);
            let _ = ReleaseCapture();
            run(window, act);
        }
        // The mouse capture went elsewhere: any drag or press is over.
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if msg == WM_CANCELMODE || lparam.0 != window.0 as isize {
                with(|state| {
                    state.drag = None;
                    state.crop_up();
                    state.sizing = None;
                    state.pressed = Hit::Nothing;
                });
                redraw();
            }
            return DefWindowProcW(window, msg, wparam, lparam);
        }
        WM_MOUSEWHEEL => {
            // Wheel coordinates are screen coordinates.
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = ScreenToClient(window, &mut pt);
            let (x, y) = point(pt.x, pt.y);
            let turned = (wparam.0 >> 16 & 0xFFFF) as i16 as i32;
            let notches = if turned.abs() >= 120 { turned / 120 } else { turned.signum() };
            let act = with(|state| match state.slider_row(x, y) {
                Some(k) if state.drag.is_none() => state.set_slider(k, state.slider_value(k) + notches * state.slide(k).map(|s| s.wheel).unwrap_or(1)),
                _ => Act::Nothing,
            })
            .unwrap_or(Act::Nothing);
            run(window, act);
        }
        // The eyedropper's answer: only the colour it was started for changes.
        crate::picker::WM_PICKED => {
            let found = with(|state| state.picking.take_if(|(token, ..)| *token == wparam.0)).flatten();
            if let (Some((_, place, action)), true) = (found, lparam.0 >= 0) {
                crate::colours::use_colour(lparam.0 as u32 & 0xFF_FFFF);
                run(window, Act::Send(place, action, lparam.0 & 0xFF_FFFF));
            }
            redraw();
        }
        WM_KEYDOWN => {
            // Escape closes; up and down walk through the list.
            let act = match wparam.0 {
                // Bit 30: held down since before, when it closed the colour window or the eyedropper.
                0x1B if lparam.0 >> 30 & 1 == 1 => Act::Nothing,
                // First it ends the cropping, then the moving of pictures. Enter keeps the crop.
                0x1B if with(|state| state.crop.take()).flatten().is_some() => Act::Nothing,
                0x0D => with(|state| state.crop_done()).unwrap_or(Act::Nothing),
                0x1B if with(|state| state.layers.moving).unwrap_or(false) => Act::Send(BACKGROUND, LAYER_MOVE, 0),
                0x1B => {
                    back_to_owner();
                    let _ = DestroyWindow(window);
                    Act::Nothing
                }
                // Not while a slider is dragged or a button is held: the mouse would then work on another place.
                0x26 | 0x28 => with(|state| {
                    if state.drag.is_some() || state.pressed != Hit::Nothing || state.crop.is_some() {
                        return Act::Nothing;
                    }
                    let at = state.at();
                    state.go(if wparam.0 == 0x26 { at.saturating_sub(1) } else { (at + 1).min(LIST.len() - 1) })
                })
                .unwrap_or(Act::Nothing),
                _ => Act::Nothing,
            };
            run(window, act);
        }
        WM_CLOSE => {
            back_to_owner();
            let _ = DestroyWindow(window);
        }
        WM_DESTROY => {
            if with(|state| state.picking.is_some()).unwrap_or(false) {
                crate::picker::cancel();
            }
            WINDOW.store(0, Ordering::Relaxed);
            aim::want(0);
            tell(None);
            // try: the window may be destroyed from inside one of its own messages.
            STATE.with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    *state = None;
                }
            });
        }
        _ => return DefWindowProcW(window, msg, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_of_several_places_stand_side_by_side() {
        for first in [0, 8, ROUND, EFFECT] {
            let (at, n) = several(first).unwrap();
            assert_eq!(at, first);
            assert_eq!(members(first + n - 1), first..first + n);
            let mut chips: Vec<Rc> = (0..n).map(|k| chip_rect(first, k)).chain(all_chip(first)).collect();
            chips.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(chips.windows(2).all(|c| c[0].0 + c[0].2 < c[1].0), "{first}");
            assert!(chips.last().is_some_and(|c| c.0 + c.2 <= RX + RW), "{first}");
        }
        // "All" comes after the 5.
        assert!([0, 8, ROUND].iter().all(|first| all_chip(*first).is_some_and(|all| all.0 > chip_rect(*first, 4).0)));
        assert_eq!(members(KNOBS), KNOBS..KNOBS + 1);
    }

    #[test]
    fn a_place_and_all_of_them_go_into_one_number() {
        const { assert!(TOTAL <= ALL && ALL < 0x100) };
        for place in 0..COUNT {
            assert!(LIST.iter().any(|(p, _)| *p == entry_of(place)), "{place}");
        }
    }
}
