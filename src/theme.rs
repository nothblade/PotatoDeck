//! The look the user chose for the window: a background picture and the window size.
//! Both are kept in `potatodeck.cfg` beside the exe. The picture is only a layer under the controls:
//! it never moves, hides or resizes a control.
//!
//! The embedded edition keeps its own file, `potatodeck_embed.cfg` beside its DLL, so that it and a
//! standalone program in the same folder never write over each other. Inside a host, pictures are read
//! on a helper thread and within a smaller memory budget, and no allocation for a picture may end the
//! process when memory is short.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, D2D1_BITMAP_PROPERTIES};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::bake::Bake;
use crate::draw::Gfx;
use crate::knobs;
use crate::crop::Crop;
use crate::layers::{name_of, Layers, Store};
use crate::layout::{H, W};
use crate::pictures::{self, Reason, Webp};
use crate::treat::{self, shrink, Recipe, Treat};
use crate::turn::Turn;

/// The larger picture places (x, y, w, h), which are `Theme::panels[5..]`: the right section from the dividing
/// line, the virtual inputs, the five stereo inputs together, then each stereo input's strip.
/// The settings file's names for the lit colours.
const LIT_KEYS: [&str; 9] = ["lit_on", "lit_mute", "lit_solo", "lit_mono", "lit_bus_eq", "lit_sel", "lit_mode", "lit_mode_composite", "lit_mode_single"];
/// The place of `Theme::panels` that holds the picture of the panels' handles.
pub const HANDLES: usize = 13;
/// The one that holds the picture inside the faders' knobs. The settings file calls it `KNOB_KEY`.
pub const KNOBS: usize = 14;
/// The one of the panels that a right click on Comp., Gate and Denoiser opens.
pub const POPUPS: usize = 15;
/// The first of the places inside the round knobs, in the order of `layout::round_of`, and how many they are.
pub const ROUND: usize = 16;
pub const ROUNDS: usize = 8;
/// The first of the places inside the Reverb and the Delay button, in the order of `layout::effect_of`.
pub const EFFECT: usize = ROUND + ROUNDS;
pub const EFFECTS: usize = 2;
pub const PLACES: usize = EFFECT + EFFECTS;
const KNOB_KEY: &str = "knob_picture";
pub const SECTIONS: [(f32, f32, f32, f32); 8] = [
    (1133.0, 0.0, 512.0, 770.0),
    (798.0, 0.0, 334.0, 770.0),
    (0.0, 0.0, 798.0, 770.0),
    (0.0, 0.0, 160.0, 770.0),
    (160.0, 0.0, 160.0, 770.0),
    (320.0, 0.0, 159.0, 770.0),
    (479.0, 0.0, 160.0, 770.0),
    (639.0, 0.0, 159.0, 770.0),
];
pub const MIN_WIDTH: i32 = 820;
pub const MAX_WIDTH: i32 = 3290;

/// Of a picture in its place: x, y, size, how much background is cut away (0 = none .. 100), and the
/// background's colour (0xRRGGBB, or -1 = the colour of the picture's top left corner).
/// Then its brightness (10 to 150 percent) and its opacity (0 = invisible, 100 = solid).
/// Then the rest of its `Treat`, whose first two numbers are the background's (see `slot_of`).
pub type FitOf = [i32; 5 + treat::COUNT];
pub const DEFAULT_FIT: FitOf = {
    let mut fit = [0; 5 + treat::COUNT];
    (fit[2], fit[5], fit[6]) = (100, 100, 100);
    let mut k = 0;
    while k < treat::COUNT {
        fit[slot_of(k)] = treat::usual(k);
        k += 1;
    }
    fit
};

/// Where a picture's fit holds number `k` of its `Treat`.
pub const fn slot_of(k: usize) -> usize {
    if k < 2 { 3 + k } else { 5 + k }
}

/// Which number of the `Treat` place `slot` of a fit holds.
fn number_at(slot: usize) -> Option<usize> {
    match slot {
        3 | 4 => Some(slot - 3),
        7.. => Some(slot - 5),
        _ => None,
    }
}

/// What was done to the picture's pixels.
pub fn treat_of(fit: &FitOf) -> Treat {
    let mut out = Treat::default();
    (0..treat::COUNT).for_each(|k| out.set(k, fit[slot_of(k)]));
    out
}

fn put_treat(fit: &mut FitOf, treat: &Treat) {
    (0..treat::COUNT).for_each(|k| fit[slot_of(k)] = treat.get(k));
}

/// What follows a picture's path in the settings file: numbers separated by *. Older files end after the
/// colour: those pictures get `bright` and `opacity`.
fn read_fit<'a>(parts: impl Iterator<Item = &'a str>, bright: i32, opacity: i32) -> FitOf {
    let mut fit = DEFAULT_FIT;
    (fit[5], fit[6]) = (bright, opacity);
    for (slot, part) in fit.iter_mut().zip(parts) {
        *slot = part.trim().parse().unwrap_or(*slot);
    }
    (0..fit.len()).for_each(|k| fit[k] = within(k, fit[k]));
    fit
}

/// Value `k` of a picture's fit, kept in its limits.
fn within(k: usize, value: i32) -> i32 {
    match k {
        0 | 1 => value.clamp(-100, 100),
        2 => value.clamp(10, 400),
        5 => value.clamp(10, 150),
        6 => value.clamp(0, 100),
        _ => number_at(k).map_or(value, |k| treat::within(k, value)),
    }
}

/// The numbers of a fit, without the last ones as long as they are the usual ones.
fn fit_text(fit: &FitOf) -> String {
    let own = (7..fit.len()).rev().find(|k| fit[*k] != DEFAULT_FIT[*k]).map_or(7, |k| k + 1);
    fit[..own].iter().map(|n| n.to_string()).collect::<Vec<_>>().join("*")
}

/// A decoded picture: its size and its frames as premultiplied BGRA pixels (one frame, or all the
/// frames of a moving GIF, each a whole picture), with how long each frame stays, in milliseconds.
pub struct Frames {
    pub w: u32,
    pub h: u32,
    pub frames: Vec<Vec<u8>>,
    delays: Vec<u32>,
    total: u32,
    /// Bytes of this picture counted in `USED` (embedded edition).
    counted: usize,
    /// The file's own width and height, and how many times smaller the frames are (the knobs' picture only).
    full: (u32, u32),
    less: u32,
    /// Why frames of it were left out.
    pub cut: Option<Trouble>,
}

/// Why a picture is not shown, or not whole.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Trouble {
    /// The file is missing, no picture, damaged ...
    Unreadable(Reason),
    /// It alone, or all pictures together, would take more memory than they may.
    TooLarge,
    NoRoom,
    /// The same for the last frames of a moving picture; the others are shown.
    CutLarge,
    CutRoom,
}

impl Trouble {
    /// What the settings window says about it. (See also `told`.)
    pub fn note(self) -> &'static str {
        match self {
            Trouble::Unreadable(why) => why.note(),
            Trouble::TooLarge => "too large to be shown",
            Trouble::NoRoom => "not shown: no room beside the other pictures",
            Trouble::CutLarge => "too long: its last frames are left out",
            Trouble::CutRoom => "no room for its last frames",
        }
    }

    /// The same in two words, for the list of the free pictures.
    pub fn short(self) -> &'static str {
        match self {
            Trouble::Unreadable(why) => why.short(),
            Trouble::TooLarge => "too large",
            Trouble::NoRoom => "no room",
            Trouble::CutLarge | Trouble::CutRoom => "cut short",
        }
    }

    /// The same in whole sentences, on lines of their own, in place of a preview.
    pub fn told(self) -> &'static str {
        match self {
            Trouble::Unreadable(why) => why.told(),
            Trouble::TooLarge => "This picture is too large to be shown.\nSave it with fewer pixels.",
            _ => "There is no room for this picture beside the others.",
        }
    }
}

/// What the settings window says about a picture may have changed: the deck tells it after its next frame.
static NEWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn tell_news() {
    NEWS.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// True once after each `tell_news`.
pub fn news() -> bool {
    NEWS.swap(false, std::sync::atomic::Ordering::Relaxed)
}

impl Drop for Frames {
    fn drop(&mut self) {
        USED.fetch_sub(self.counted, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Bytes of decoded pictures held by the embedded edition.
static USED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The settings file could not be read although it is there: it is never written over in this run.
static KEEP_FILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Several places are being changed at once: the file is written once, at the end.
static HOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// While it lives, nothing is written to the settings file.
pub struct Hold;

impl Hold {
    pub fn new() -> Hold {
        HOLD.store(true, std::sync::atomic::Ordering::Relaxed);
        Hold
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        HOLD.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// One picture is decoded at a time on the helper threads.
static DECODING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `read` on a helper thread, when no other picture is being read.
pub unsafe fn one_at_a_time<R>(read: impl FnOnce() -> R) -> R {
    let _one = DECODING.lock().unwrap_or_else(|e| e.into_inner());
    let com = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    let read = read();
    if com.is_ok() {
        windows::Win32::System::Com::CoUninitialize();
    }
    read
}

/// A picture being read on a helper thread (embedded edition): its result, when it is there.
pub type Decoding = std::sync::mpsc::Receiver<std::result::Result<Frames, Trouble>>;

pub enum Got {
    Ready(Frames),
    Wait,
    Failed(Trouble),
}

/// No memory for a picture (an error of the kind `decode_frames` tells apart from an unreadable file).
pub fn no_room() -> windows::core::Error {
    windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY)
}

pub fn too_large() -> windows::core::Error {
    windows::core::Error::from(windows::Win32::Foundation::E_BOUNDS)
}

/// What to say when reading `path` failed with `error`.
pub fn trouble(path: &str, error: windows::core::Error) -> Trouble {
    if error.code() == windows::Win32::Foundation::E_OUTOFMEMORY {
        Trouble::NoRoom
    } else if error.code() == windows::Win32::Foundation::E_BOUNDS {
        Trouble::TooLarge
    } else {
        Trouble::Unreadable(pictures::why(path, &error))
    }
}

/// The decoded picture of `path`. The standalone program reads it here and now. Inside a host a helper
/// thread reads it, so that the deck's thread (which owns a child of the host's window) does not stand
/// still for a large picture: `Wait` until it is done, and the deck is asked to paint again then.
/// `place`: see `decode_frames`.
pub unsafe fn fetch(path: &str, pending: &RefCell<Option<Decoding>>, place: Option<(f32, i32)>) -> Got {
    if !crate::embed::loaded() {
        return match decode_frames(path, place) {
            Ok(frames) => Got::Ready(frames),
            Err(error) => Got::Failed(trouble(path, error)),
        };
    }
    let mut slot = pending.borrow_mut();
    if let Some(waiting) = slot.as_ref() {
        return match waiting.try_recv() {
            Ok(Ok(frames)) => {
                *slot = None;
                Got::Ready(frames)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => Got::Wait,
            other => {
                *slot = None;
                Got::Failed(other.ok().and_then(|made| made.err()).unwrap_or(Trouble::Unreadable(Reason::Other)))
            }
        };
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let (path, deck) = (path.to_string(), crate::embed::deck().0 as isize);
    let started = std::thread::Builder::new().name("deck picture".into()).spawn(move || {
        let frames = std::panic::catch_unwind(|| unsafe { one_at_a_time(|| decode_frames(&path, place).map_err(|error| trouble(&path, error))) });
        let _ = tx.send(frames.unwrap_or(Err(Trouble::Unreadable(Reason::Damaged))));
        unsafe {
            let deck = windows::Win32::Foundation::HWND(deck as *mut core::ffi::c_void);
            if !deck.0.is_null() {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(deck, None, false);
            }
        }
    });
    if started.is_err() {
        return Got::Failed(Trouble::Unreadable(Reason::Other));
    }
    *slot = Some(rx);
    Got::Wait
}

/// `len` zero bytes, or an error when there is no memory for them (never the end of the process).
pub fn zeroed(len: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| no_room())?;
    bytes.resize(len, 0);
    Ok(bytes)
}

/// A copy of `source`, or an error when there is no memory for it.
pub fn copy_of(source: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(source.len()).map_err(|_| no_room())?;
    bytes.extend_from_slice(source);
    Ok(bytes)
}

impl Frames {
    #[cfg(test)]
    pub fn blank(w: u32, h: u32) -> Frames {
        Frames { w, h, frames: vec![vec![0; (w * h * 4) as usize]], delays: vec![0], total: 0, counted: 0, full: (w, h), less: 1, cut: None }
    }

    /// The frame to show now.
    pub fn at(&self, now: u32) -> usize {
        if self.frames.len() < 2 || self.total == 0 {
            return 0;
        }
        let mut t = now % self.total;
        for (i, d) in self.delays.iter().enumerate() {
            if t < *d {
                return i;
            }
            t -= *d;
        }
        0
    }
}

/// All frames of one moving picture together may take this many bytes; frames beyond that are left out.
const FRAMES_BUDGET: usize = 384 << 20;
/// Inside a host: the same for one picture, and for all pictures together.
const EMBED_BUDGET: usize = 64 << 20;
const EMBED_TOTAL: usize = 256 << 20;

pub fn budget() -> usize {
    if crate::embed::loaded() {
        EMBED_BUDGET
    } else {
        FRAMES_BUDGET
    }
}

/// Counts `size` more bytes of decoded picture for `frames`. False when the embedded edition's total
/// would be passed: the frame is then left out.
fn take_room(frames: &mut Frames, size: usize) -> bool {
    use std::sync::atomic::Ordering;
    if !crate::embed::loaded() {
        return true;
    }
    if USED.fetch_add(size, Ordering::Relaxed) + size > EMBED_TOTAL {
        USED.fetch_sub(size, Ordering::Relaxed);
        return false;
    }
    frames.counted += size;
    true
}

/// Milliseconds since the program started (wraps after 49 days, which only makes a GIF jump once).
pub fn now_ms() -> u32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u32
}

/// The pictures of one place.
pub struct PanelImage {
    /// The pictures added to this place; `current` is the one shown.
    pub paths: Vec<String>,
    /// For each picture: x and y offset (-100 to 100, percent of the place's width and height) and size
    /// in percent (100 = it just fills the place).
    pub fits: Vec<FitOf>,
    pub current: usize,
    /// The bitmaps of the shown picture.
    /// Shared by places that show the same (see `Theme::bake_of`).
    bake: RefCell<Rc<Bake>>,
    /// The knobs' picture only, which has frames of its own, no larger than a knob needs: the shown picture, while a
    /// helper thread reads it (embedded edition), and the size in which it could not be had. The other
    /// places take their pictures from `Theme::store`.
    pixels: RefCell<Option<Arc<Frames>>>,
    pending: RefCell<Option<Decoding>>,
    refused: Cell<u32>,
    failed: Cell<bool>,
    trouble: Cell<Option<Trouble>>,
    /// Width / height of the place as it was drawn last (0 = not drawn yet).
    pub shape: Cell<f32>,
}

pub struct Theme {
    /// The pictures of the places listed in panelwin::LABELS: 0..5 the INTELLIPAN panels, then the sections of SECTIONS.
    /// Then the panels' handles (HANDLES), the faders' knobs (KNOBS), the panels of detail.rs (POPUPS) and the
    /// round knobs (from ROUND), and the Reverb and the Delay button (from EFFECT).
    pub panels: [PanelImage; PLACES],
    /// The faders' knobs and the small arrows.
    pub knob: knobs::Look,
    /// The main background pictures; `image_at` is the one shown.
    images: Vec<String>,
    /// Where each lies, as in a place that is the whole window.
    image_fits: Vec<FitOf>,
    image_at: usize,
    /// The bitmaps of the one shown.
    back: RefCell<Rc<Bake>>,
    /// The user's colour for the deck itself, under every picture. None = Voicemeeter's two.
    pub base: Option<u32>,
    /// The free pictures, over the background and under the controls.
    pub layers: Layers,
    /// The decoded pictures of these two and of every place but the knobs.
    store: Store,
    /// The user's colour for outlines, and for text and numbers (0xRRGGBB). None = Voicemeeter's own.
    pub outlines: Option<u32>,
    pub text: Option<u32>,
    /// The user's colour for the faders (0xRRGGBB). None = not filled, outlined in green / red.
    pub fader: Option<u32>,
    /// The user's colour for the faders' outline, knob ring and "Fader Gain" caption. None = as the fill,
    /// or the deck's outline tone.
    pub fader_line: Option<u32>,
    /// The user's colours for the level meters: lit cells, and backing. None = Voicemeeter's own.
    pub meter: Option<u32>,
    pub meter_back: Option<u32>,
    /// The user's colour for the "Fader Gain" caption, and for a frame around the level meters.
    pub fader_text: Option<u32>,
    pub meter_frame: Option<u32>,
    /// The strips' meters as two plain bars in a dark frame (the user's style), not Voicemeeter's cells.
    pub meter_bars: bool,
    /// The user's colour for the handles of the panels (None = Voicemeeter's grey-blue).
    pub handle: Option<u32>,
    /// The user's colours for lit controls (see `layout::LIT`).
    pub lit: [Option<u32>; 9],
    /// The user's colours (None = Voicemeeter's own) for the separator lines, the cassette's outline and
    /// its transport buttons, and whether each of the three is shown.
    pub sep: Option<u32>,
    pub tape_edge: Option<u32>,
    pub tape_btn: Option<u32>,
    /// The fourth: the panels' handles.
    pub shown: [bool; 4],
    /// Size of the panels' handles, in percent of Voicemeeter's.
    pub handle_size: u16,
    /// The separator lines: thickness in percent (10..400) and opacity in percent.
    /// The surround panels (Front / L / R / Rear): corner squares, square frame, outer outline.
    pub surround: [bool; 3],
    /// The small arrows of the routing buttons (A1..B3).
    pub arrows: bool,
    /// The colour of the three small marks above each INTELLIPAN panel.
    pub marks: Option<u32>,
    pub sep_thick: u16,
    pub sep_opacity: u8,
    /// How fast the meters fall after a peak, in percent of the usual speed.
    pub meter_fall: u16,
    /// How many seconds after the user turned to another program the deck stops drawing (0 = at once).
    pub sleep_after: u16,
    /// The header's logo, "Potato", the two web addresses and the VB-Audio name and mark are shown.
    /// The header's pieces, each shown or hidden: the VOICEMEETER logo, "Potato", the two web
    /// addresses, the loudspeakers, and the VB-AUDIO Software name.
    pub brand: [bool; 6],
    /// For the bars: the colour between the two marks (None = green), the opacity of the frame and
    /// tracks in percent (0 = no background), and the brightness of the level's colours in percent.
    pub meter_mid: Option<u32>,
    /// For the bars: the colour above the 0 dB mark (None = red).
    pub meter_top: Option<u32>,
    pub meter_opacity: u8,
    pub meter_bright: u8,
    /// Thickness of outlines and lines, in percent of Voicemeeter's.
    pub lines: u8,
    /// Window width in pixels; the height follows from the 1645:770 shape.
    pub width: i32,
    /// A width was read from the settings file (otherwise `width` is only the default).
    pub width_saved: bool,
}

/// Beside the program. The embedded edition has its own file beside its DLL, never beside the host's program.
fn config_path() -> Option<std::path::PathBuf> {
    if let Some(path) = crate::embed::beside_dll("potatodeck_embed.cfg") {
        return Some(path);
    }
    Some(std::env::current_exe().ok()?.with_file_name("potatodeck.cfg"))
}

/// Writes the settings file in one step: a new file beside it, then moved over the old one. A program
/// that is ended in the middle leaves the old file whole, never an empty one.
fn write_config(path: &std::path::Path, text: &str) {
    let fresh = path.with_extension("cfg.tmp");
    if std::fs::write(&fresh, text).is_err() || std::fs::rename(&fresh, path).is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
}

/// The look as it was put there by the last Load, New theme or Open shared (see `Theme::just_replaced`).
static UNTOUCHED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// A settings text without the sizes of the windows, which are not part of a theme.
fn without_sizes(text: &str) -> String {
    text.lines().filter(|line| !line.starts_with("width=") && !line.starts_with("settings_size=")).map(|line| format!("{line}\n")).collect()
}

/// Only what is seen of a settings text: also without the list of the colours used last.
fn look_of(text: &str) -> String {
    without_sizes(text).lines().filter(|line| !line.starts_with("colours_used=")).map(|line| format!("{line}\n")).collect()
}

/// The text of the settings file; empty when there is none yet.
/// A file that is there but cannot be read is left alone for the rest of this run (`KEEP_FILE`).
/// The embedded edition's first start takes over the look saved by a standalone program beside the DLL
/// (`potatodeck.cfg`), but not its window width, and from then on keeps to its own file.
fn read_config() -> String {
    use std::io::ErrorKind;
    let Some(path) = config_path() else { return String::new() };
    match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let Some(other) = crate::embed::beside_dll("potatodeck.cfg") else { return String::new() };
            let Ok(text) = std::fs::read_to_string(other) else { return String::new() };
            let text: String = text.lines().filter(|line| !line.starts_with("width=")).map(|line| format!("{line}\n")).collect();
            write_config(&path, &text);
            text
        }
        Err(error) => {
            KEEP_FILE.store(true, std::sync::atomic::Ordering::Relaxed);
            if crate::embed::loaded() {
                crate::embed::log(&format!("the settings file could not be read ({error}): defaults are used and nothing is saved in this run"));
            }
            String::new()
        }
    }
}

impl Theme {
    pub fn load() -> Theme {
        let mut theme = Theme { panels: std::array::from_fn(|_| PanelImage { paths: Vec::new(), fits: Vec::new(), current: 0, bake: RefCell::default(), pixels: RefCell::new(None), pending: RefCell::new(None), refused: Cell::new(0), failed: Cell::new(false), trouble: Cell::new(None), shape: Cell::new(0.0) }), knob: knobs::Look::default(), lines: 100, fader: None, fader_line: None, meter: None, meter_back: None, fader_text: None, meter_frame: None, meter_bars: false, handle: None, lit: [None; 9], sep_thick: 100, sep_opacity: 100, surround: [true; 3], arrows: true, marks: None, meter_fall: 100, sleep_after: 10, sep: None, tape_edge: None, tape_btn: None, shown: [true; 4], handle_size: 100, brand: [true; 6], meter_mid: None, meter_top: None, meter_opacity: 100, meter_bright: 100, outlines: None, text: None, images: Vec::new(), image_fits: Vec::new(), back: RefCell::default(), base: None, image_at: 0, layers: Layers::default(), store: Store::default(), width: W as i32, width_saved: false };
        let mut image = "";
        // How the pictures lie: read when the older settings for all of them together are known.
        let (mut bright, mut opacity) = (100u8, 100u8);
        let mut image_fits = "";
        let mut places: [(&str, u8); PLACES] = [("", 100); PLACES];
        let text = read_config();
        crate::colours::set_used("");
        for line in text.lines() {
            match line.split_once('=') {
                Some(("image", path)) => image = path.trim(),
                Some(("images", list)) => theme.images = list.split('|').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect(),
                Some(("layers", list)) => theme.layers = Layers::parse(list),
                Some(("outlines", c)) => theme.outlines = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter", c)) => theme.meter = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("fader_text", c)) => theme.fader_text = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_top", c)) => theme.meter_top = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_mid", c)) => theme.meter_mid = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_opacity", c)) => theme.meter_opacity = c.trim().parse::<u8>().unwrap_or(100).min(100),
                Some(("meter_bright", c)) => theme.meter_bright = c.trim().parse::<u8>().unwrap_or(100).clamp(10, 150),
                Some(("lines_colour", c)) => theme.sep = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("tape_edge", c)) => theme.tape_edge = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("tape_buttons", c)) => theme.tape_btn = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("show_handles", c)) => theme.shown[3] = c.trim() != "no",
                Some(("lines_thick", c)) => theme.sep_thick = c.trim().parse::<u16>().unwrap_or(100).clamp(10, 400),
                Some(("sleep_after", c)) => theme.sleep_after = c.trim().parse::<u16>().unwrap_or(10).min(60),
                Some(("meter_fall", c)) => theme.meter_fall = c.trim().parse::<u16>().unwrap_or(100).clamp(10, 400),
                Some(("lines_opacity", c)) => theme.sep_opacity = c.trim().parse::<u8>().unwrap_or(100).min(100),
                Some(("handle_size", c)) => theme.handle_size = c.trim().parse::<u16>().unwrap_or(100).clamp(10, 400),
                Some(("show_lines", c)) => theme.shown[0] = c.trim() != "no",
                Some(("show_tape_edge", c)) => theme.shown[1] = c.trim() != "no",
                Some(("show_tape_buttons", c)) => theme.shown[2] = c.trim() != "no",
                Some((key, c)) if LIT_KEYS.contains(&key) => {
                    let n = LIT_KEYS.iter().position(|k| *k == key).unwrap_or(0);
                    theme.lit[n] = u32::from_str_radix(c.trim(), 16).ok();
                }
                Some(("handle", c)) => theme.handle = u32::from_str_radix(c.trim(), 16).ok(),
                // The older setting hid or showed all of them together.
                Some(("header_names", c)) => {
                    if c.trim() == "hidden" {
                        theme.brand = [false, false, false, false, false, true];
                    }
                }
                // The colour window's row of colours used last.
                Some(("colours_used", c)) => crate::colours::set_used(c),
                Some(("panel_marks", c)) => theme.marks = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("route_arrows", c)) => theme.arrows = c.trim() != "hidden",
                Some(("surround_parts", c)) => {
                    for (part, ch) in theme.surround.iter_mut().zip(c.trim().chars()) {
                        *part = ch != '0';
                    }
                }
                Some(("header_parts", c)) => {
                    for (part, ch) in theme.brand.iter_mut().zip(c.trim().chars()) {
                        *part = ch != '0';
                    }
                }
                Some(("meter_style", c)) => theme.meter_bars = c.trim() == "bars",
                Some(("meter_frame", c)) => theme.meter_frame = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_back", c)) => theme.meter_back = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("fader_line", c)) => theme.fader_line = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("fader", c)) => theme.fader = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("text", c)) => theme.text = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("lines", n)) => theme.lines = n.trim().parse().unwrap_or(100u8).clamp(10, 250),
                Some(("image_opacity", n)) => opacity = n.trim().parse().unwrap_or(100u8).min(100),
                Some(("bright", n)) => bright = n.trim().parse().unwrap_or(100u8).clamp(10, 150),
                Some(("image_fits", list)) => image_fits = list,
                Some(("back_colour", c)) => theme.base = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("width", w)) => {
                    theme.width_saved = w.trim().parse::<i32>().is_ok();
                    theme.width = w.trim().parse().unwrap_or(W as i32).clamp(MIN_WIDTH, MAX_WIDTH);
                }
                Some(("settings_size", n)) => crate::panelwin::set_percent(n.trim().parse().unwrap_or(100)),
                Some((key, value)) if theme.knob.read(key, value) => {}
                // panel1 ... panel5 = picture path, panel1_opacity ... = 0..100
                Some((key, value)) if key.starts_with("panel") || key.starts_with(KNOB_KEY) => {
                    let named = key.strip_prefix(KNOB_KEY).map(|rest| format!("{}{rest}", KNOBS + 1));
                    let rest = named.as_deref().unwrap_or_else(|| &key[5..]);
                    let (number, what) = if let Some(n) = rest.strip_suffix("_opacity") {
                        (n, 1)
                    } else if let Some(n) = rest.strip_suffix("_current") {
                        (n, 2)
                    } else {
                        (rest, 0)
                    };
                    if let Some(n) = number.parse::<usize>().ok().filter(|n| (1..=theme.panels.len()).contains(n)) {
                        match what {
                            1 => places[n - 1].1 = value.trim().parse().unwrap_or(100u8).min(100),
                            2 => theme.panels[n - 1].current = value.trim().parse().unwrap_or(0),
                            // Several pictures are separated by | (which no Windows path contains).
                            // After a picture's path may follow *x*y*size*cut*colour.
                            _ => places[n - 1].0 = value,
                        }
                    }
                }
                _ => {}
            }
        }
        // Older files had one opacity for the meters' background and the edge around it.
        if !text.lines().any(|line| line.starts_with("meter_edge_opacity=")) {
            theme.knob.edge_look[0] = theme.meter_opacity;
        }
        theme.image_at = place_in(&mut theme.images, image);
        theme.image_fits = image_fits.split('|').filter(|s| !s.trim().is_empty()).map(|s| read_fit(s.split('*'), bright as i32, opacity as i32)).collect();
        theme.image_fits.resize(theme.images.len(), read_fit(std::iter::empty(), bright as i32, opacity as i32));
        for (panel, (list, opacity)) in theme.panels.iter_mut().zip(places) {
            // Several pictures are separated by | (which no Windows path contains).
            for entry in list.split('|').map(str::trim).filter(|s| !s.is_empty()) {
                let mut parts = entry.split('*');
                panel.paths.push(parts.next().unwrap_or("").trim().to_string());
                panel.fits.push(read_fit(parts, 100, opacity as i32));
            }
            if panel.current >= panel.paths.len() {
                panel.current = 0;
            }
        }
        theme
    }

    /// The file of saved theme n (0..5), beside the settings file.
    fn preset_path(n: usize) -> Option<std::path::PathBuf> {
        Some(config_path()?.with_file_name(format!("potatodeck_theme{}.cfg", n + 1)))
    }

    pub fn preset_exists(n: usize) -> bool {
        Theme::preset_path(n).is_some_and(|p| p.exists())
    }

    /// Keeps everything the user set (colours, pictures, sliders) as theme n. The sizes of the windows are not part of a theme.
    pub fn save_preset(&self, n: usize) {
        self.save();
        let (Some(from), Some(to)) = (config_path(), Theme::preset_path(n)) else { return };
        if let Ok(text) = std::fs::read_to_string(from) {
            write_config(&to, &without_sizes(&text));
        }
    }

    /// The file of the look that Load, New theme or Open shared replaced, beside the settings file.
    fn before_path() -> Option<std::path::PathBuf> {
        Some(config_path()?.with_file_name("potatodeck_before.cfg"))
    }

    pub fn before_exists() -> bool {
        Theme::before_path().is_some_and(|p| p.exists())
    }

    /// To be called when a loaded, new or opened look is in use: until the user changes something in it,
    /// replacing it by another does not push out the look kept for `undo`.
    pub fn just_replaced(&self) {
        self.save();
        *UNTOUCHED.lock().unwrap_or_else(|e| e.into_inner()) = Theme::saved().map(|text| look_of(&text));
    }

    /// Brings back the look from before the last Load, New theme or Open shared. The one shown now takes
    /// its place, so that a second call undoes the first.
    pub fn undo(width: i32) -> Option<Theme> {
        if KEEP_FILE.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        let before = Theme::before_path()?;
        let (old, now) = (std::fs::read_to_string(&before).ok()?, Theme::saved()?);
        write_config(&config_path()?, &format!("width={width}\n{old}"));
        write_config(&before, &without_sizes(&now));
        *UNTOUCHED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Some(Theme::load())
    }

    /// Makes saved theme n the settings in use, or with `None` the look the deck starts with. The
    /// window keeps its size. Nothing changes when the theme's file cannot be read.
    pub fn load_preset(n: Option<usize>, width: i32) -> Option<Theme> {
        let text = match n {
            Some(n) => std::fs::read_to_string(Theme::preset_path(n)?).ok()?,
            None => String::new(),
        };
        Theme::take(&text, width)
    }

    /// The settings file as it is now, for a theme to share.
    pub fn saved() -> Option<String> {
        std::fs::read_to_string(config_path()?).ok()
    }

    /// Where the pictures of shared themes go.
    pub fn shared_folder() -> Option<std::path::PathBuf> {
        Some(config_path()?.with_file_name("theme pictures"))
    }

    /// Makes `text` the settings in use.
    pub fn take(text: &str, width: i32) -> Option<Theme> {
        if KEEP_FILE.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        if let (Some(before), Some(now)) = (Theme::before_path(), Theme::saved()) {
            let untouched = UNTOUCHED.lock().unwrap_or_else(|e| e.into_inner());
            if untouched.as_deref() != Some(look_of(&now).as_str()) {
                write_config(&before, &without_sizes(&now));
            }
        }
        write_config(&config_path()?, &format!("width={width}\n{text}"));
        Some(Theme::load())
    }

    pub fn save(&self) {
        // A colour that is only being tried in the colour window is not written.
        if crate::colours::trying() || HOLD.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if KEEP_FILE.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if let Some(path) = config_path() {
            let hex = |c: Option<u32>| c.map(|c| format!("{c:06X}")).unwrap_or_default();
            let mut text = format!("width={}\nimage={}\noutlines={}\ntext={}\nlines={}\nbright={}\nimage_opacity={}\nfader={}\nfader_line={}\nmeter={}\nmeter_back={}\nfader_text={}\nmeter_frame={}\nmeter_style={}\nmeter_mid={}\nmeter_opacity={}\nmeter_bright={}\nmeter_top={}\nheader_names={}\nhandle={}\nlines_colour={}\ntape_edge={}\ntape_buttons={}\nshow_lines={}\nshow_tape_edge={}\nshow_tape_buttons={}\nshow_handles={}\nhandle_size={}\n", self.width, self.image().map_or("", |s| s.as_str()), hex(self.outlines), hex(self.text), self.lines, self.image_fit()[5], self.image_fit()[6], hex(self.fader), hex(self.fader_line), hex(self.meter), hex(self.meter_back), hex(self.fader_text), hex(self.meter_frame), if self.meter_bars { "bars" } else { "cells" }, hex(self.meter_mid), self.meter_opacity, self.meter_bright, hex(self.meter_top), if self.brand.iter().any(|b| *b) { "shown" } else { "hidden" }, hex(self.handle), hex(self.sep), hex(self.tape_edge), hex(self.tape_btn), if self.shown[0] { "yes" } else { "no" }, if self.shown[1] { "yes" } else { "no" }, if self.shown[2] { "yes" } else { "no" }, if self.shown[3] { "yes" } else { "no" }, self.handle_size);
            text += &format!("header_parts={}\n", self.brand.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>());
            text += &format!("surround_parts={}\n", self.surround.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>());
            text += &format!("panel_marks={}\nsettings_size={}\n", hex(self.marks), crate::panelwin::percent());
            text += &format!("colours_used={}\n", crate::colours::used_text());
            text += &format!("route_arrows={}\n", if self.arrows { "shown" } else { "hidden" });
            text += &format!("meter_fall={}\n", self.meter_fall);
            text += &format!("sleep_after={}\n", self.sleep_after);
            text += &format!("lines_thick={}\nlines_opacity={}\n", self.sep_thick, self.sep_opacity);
            for (key, colour) in LIT_KEYS.iter().zip(self.lit) {
                text += &format!("{key}={}\n", hex(colour));
            }
            text += &self.knob.lines();
            // The one shown is `image`, which older editions know too.
            let fits: Vec<String> = self.image_fits.iter().map(fit_text).collect();
            text += &format!("images={}\nimage_fits={}\nlayers={}\nback_colour={}\n", self.images.join("|"), fits.join("|"), self.layers.text(), hex(self.base));
            for (i, panel) in self.panels.iter().enumerate() {
                let key = if i == KNOBS { KNOB_KEY.to_string() } else { format!("panel{}", i + 1) };
                let pictures: Vec<String> = panel.paths.iter().zip(&panel.fits).map(|(p, f)| format!("{p}*{}", fit_text(f))).collect();
                text += &format!("{key}={}\n{key}_opacity={}\n{key}_current={}\n", pictures.join("|"), self.fit(i)[6], panel.current);
            }
            write_config(&path, &text);
        }
    }

    pub fn height(&self) -> i32 {
        height_for(self.width)
    }

    /// A background picture is set (whether or not its file can be read).
    pub fn has_image(&self) -> bool {
        !self.images.is_empty()
    }

    /// The file of the background picture shown.
    pub fn image(&self) -> Option<&String> {
        self.images.get(self.image_at)
    }

    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    /// Which background picture is shown: "name.jpg", and with several "2 of 5   name.jpg".
    pub fn image_caption(&self) -> String {
        match self.image() {
            Some(path) if self.images.len() > 1 => format!("{} of {}   {}", self.image_at + 1, self.images.len(), name_of(path)),
            Some(path) => name_of(path),
            None => String::new(),
        }
    }

    /// Adds a background picture and shows it.
    pub fn add_image(&mut self, path: String) {
        self.image_at = place_in(&mut self.images, &path);
        self.image_fits.resize(self.images.len(), DEFAULT_FIT);
        self.pictures_changed();
    }

    /// Takes the background picture shown off the list; the one before it is shown then.
    pub fn remove_image(&mut self) {
        if self.image_at < self.images.len() {
            self.images.remove(self.image_at);
            self.image_fits.remove(self.image_at);
            self.image_at = self.image_at.saturating_sub(1);
        }
        self.back.replace(Rc::default());
        self.pictures_changed();
    }

    /// Shows the next (`forward`) or previous background picture, going round at the ends.
    pub fn step_image(&mut self, forward: bool) {
        let n = self.images.len();
        if n > 1 {
            self.image_at = (self.image_at + if forward { 1 } else { n - 1 }) % n;
            self.pictures_changed();
        }
    }

    /// How the background picture shown lies.
    pub fn image_fit(&self) -> FitOf {
        self.image_fits.get(self.image_at).copied().unwrap_or(DEFAULT_FIT)
    }

    /// The same as `set_fit` for the background picture shown.
    pub fn set_image_fit(&mut self, which: Option<usize>, value: i32) {
        let Some(fit) = self.image_fits.get_mut(self.image_at) else { return };
        set_in(fit, which, value);
        self.save();
    }

    /// Sets number `k` of what is done to the chosen free picture (see treat.rs); `None` = its filters are taken off.
    pub fn treat_layer(&mut self, k: Option<usize>, value: i32) {
        let Some(layer) = self.layers.chosen() else { return };
        match k {
            Some(k) => layer.treat.choose(k, value),
            None => layer.treat.plain_tone(),
        }
    }

    /// Puts back what was done to the picture `path`, if it is still shown in place `i` (`None` = the background).
    pub fn put_back(&mut self, i: Option<usize>, path: &str, treat: &Treat) {
        match i {
            Some(i) if self.shown(i).is_some_and(|shown| shown == path) => self.change_fit(i, |fit| put_treat(fit, treat)),
            None if self.image().is_some_and(|shown| shown == path) => {
                if let Some(fit) = self.image_fits.get_mut(self.image_at) {
                    put_treat(fit, treat);
                }
                self.save();
            }
            _ => {}
        }
    }

    /// The same for the chosen free picture.
    pub fn put_layer_back(&mut self, path: &str, treat: &Treat) {
        if let Some(layer) = self.layers.chosen().filter(|layer| layer.path == path) {
            layer.treat = *treat;
        }
    }

    /// Takes the filters off the picture shown in place `i` (`None` = the background picture).
    pub fn plain_tone(&mut self, i: Option<usize>) {
        let fit = match i {
            Some(i) => {
                let panel = &mut self.panels[i];
                panel.fits.get_mut(panel.current)
            }
            None => self.image_fits.get_mut(self.image_at),
        };
        if let Some(fit) = fit {
            let mut treat = treat_of(fit);
            treat.plain_tone();
            put_treat(fit, &treat);
        }
        self.save();
    }

    /// Which part of the chosen free picture is shown.
    pub fn crop_layer(&mut self, crop: Crop) {
        self.layers.crop(crop, &self.store);
    }

    /// Call when pictures came or went: the others' decoded files are let go of.
    pub fn pictures_changed(&mut self) {
        let places = self.panels.iter().enumerate().filter(|(i, _)| !in_knob(*i)).filter_map(|(_, p)| p.paths.get(p.current));
        let used: Vec<&str> = self.image().into_iter().chain(self.layers.list.iter().map(|l| &l.path)).chain(places).map(|s| s.as_str()).collect();
        self.store.keep(&used);
        // There may be room now for what had none.
        for bake in self.panels.iter().map(|p| &p.bake).chain(self.layers.list.iter().map(|l| &l.bake)).chain([&self.back]) {
            bake.borrow().try_again();
        }
        for panel in self.panels.iter().filter(|p| p.failed.get()) {
            panel.failed.set(false);
            panel.trouble.set(None);
        }
        tell_news();
        self.save();
    }

    /// The render target was recreated, or the picture changed: decode again on the next frame.
    pub fn new_target(&self) {
        self.store.new_target();
        for bake in self.layers.list.iter().map(|l| &l.bake).chain([&self.back]) {
            bake.replace(Rc::default());
        }
        for panel in &self.panels {
            panel.bake.replace(Rc::default());
            panel.failed.set(false);
        }
    }

    fn changed(&mut self, i: usize) {
        let panel = &mut self.panels[i];
        panel.bake.replace(Rc::default());
        *panel.pixels.borrow_mut() = None;
        *panel.pending.borrow_mut() = None;
        panel.refused.set(0);
        panel.failed.set(false);
        panel.trouble.set(None);
        self.pictures_changed();
    }

    /// Adds a picture to place `i` and shows it.
    pub fn add_picture(&mut self, i: usize, path: String) {
        let panel = &mut self.panels[i];
        match panel.paths.iter().position(|p| *p == path) {
            Some(at) => panel.current = at,
            None => {
                panel.paths.push(path);
                panel.fits.push(DEFAULT_FIT);
                panel.current = panel.paths.len() - 1;
            }
        }
        self.changed(i);
    }

    /// Takes the picture shown in place `i` off its list; the one before it is shown then.
    pub fn remove_picture(&mut self, i: usize) {
        let panel = &mut self.panels[i];
        if panel.current < panel.paths.len() {
            panel.paths.remove(panel.current);
            panel.fits.remove(panel.current);
            panel.current = panel.current.saturating_sub(1);
        }
        self.changed(i);
    }

    /// The file of the picture shown in place `i`.
    pub fn shown(&self, i: usize) -> Option<&String> {
        self.panels[i].paths.get(self.panels[i].current)
    }

    /// Shows the picture `path` in place `i`, if it is one of its pictures.
    pub fn show_path(&mut self, i: usize, path: &str) {
        if let Some(at) = self.panels[i].paths.iter().position(|p| p == path).filter(|at| *at != self.panels[i].current) {
            self.panels[i].current = at;
            self.changed(i);
        }
    }

    /// Takes the picture `path` off the list of place `i`; the one shown stays, if it is another.
    pub fn remove_path(&mut self, i: usize, path: &str) {
        let panel = &mut self.panels[i];
        let Some(at) = panel.paths.iter().position(|p| p == path) else { return };
        if at == panel.current {
            return self.remove_picture(i);
        }
        panel.paths.remove(at);
        panel.fits.remove(at);
        if at < panel.current {
            panel.current -= 1;
        }
        self.pictures_changed();
    }

    /// An INTELLIPAN panel (place 0..4) with two or more pictures shows one per view: picture 1 with the
    /// 3D panel (view 0), 2 with the colour panel, 3 with the FX panel; a view with no picture of its own
    /// shows the first. A single picture stays with every view. True when the picture shown changed.
    pub fn show_view(&mut self, i: usize, view: usize) -> bool {
        let panel = &mut self.panels[i];
        let n = panel.paths.len();
        let target = if view < n { view } else { 0 };
        if n < 2 || panel.current == target {
            return false;
        }
        panel.current = target;
        self.changed(i);
        true
    }

    /// The view that shows the picture now selected in panel place `i`, when its pictures go by view.
    pub fn view_of(&self, i: usize) -> Option<usize> {
        let panel = &self.panels[i];
        (i < 5 && panel.paths.len() >= 2 && panel.current < 3).then_some(panel.current)
    }

    /// Shows the next (`forward`) or previous picture of place `i`, going round at the ends.
    pub fn step_picture(&mut self, i: usize, forward: bool) {
        let panel = &mut self.panels[i];
        let n = panel.paths.len();
        if n > 1 {
            panel.current = if forward { (panel.current + 1) % n } else { (panel.current + n - 1) % n };
            self.changed(i);
        }
    }

    /// Position and size of the picture shown in place `i`.
    pub fn fit(&self, i: usize) -> FitOf {
        let panel = &self.panels[i];
        panel.fits.get(panel.current).copied().unwrap_or(DEFAULT_FIT)
    }

    /// Sets x (0), y (1), size (2), background cut (3), background colour (4), brightness (5), opacity (6)
    /// or one of the numbers of treat.rs (7..) of the picture shown in place `i`; `None` puts position and size back.
    pub fn set_fit(&mut self, i: usize, which: Option<usize>, value: i32) {
        self.change_fit(i, |fit| set_in(fit, which, value));
    }

    pub fn change_fit(&mut self, i: usize, change: impl FnOnce(&mut FitOf)) {
        let panel = &mut self.panels[i];
        let current = panel.current;
        if let Some(fit) = panel.fits.get_mut(current) {
            change(fit);
            // Made in another way there may be room for it.
            if panel.failed.get() && panel.trouble.get() == Some(Trouble::NoRoom) {
                panel.failed.set(false);
                panel.trouble.set(None);
                panel.bake.borrow().try_again();
            }
            self.save();
        }
    }

    /// What the settings window has to say about the picture shown in place `i`; empty when all is well.
    pub fn note(&self, i: usize) -> &'static str {
        let panel = &self.panels[i];
        let shared = || panel.paths.get(panel.current).filter(|_| !in_knob(i)).and_then(|path| self.store.trouble(path));
        panel.trouble.get().or_else(shared).map_or("", Trouble::note)
    }

    /// The same for the background picture.
    pub fn image_note(&self) -> &'static str {
        let unmade = || self.back.borrow().failed().then_some(Trouble::NoRoom);
        self.image().and_then(|path| self.store.trouble(path).or_else(unmade)).map_or("", Trouble::note)
    }

    /// The same for free picture `n`.
    pub fn layer_note(&self, n: usize) -> &'static str {
        self.layers.list.get(n).and_then(|l| self.store.trouble(&l.path).or_else(|| l.bake.borrow().failed().then_some(Trouble::NoRoom))).map_or("", Trouble::short)
    }

    /// What the Panel Images window shows for place `i`: "2/3  name.jpg".
    pub fn caption(&self, i: usize) -> String {
        let panel = &self.panels[i];
        match panel.paths.get(panel.current) {
            Some(path) => {
                let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
                match self.view_of(i) {
                    Some(view) => format!("{}/{}  {}:  {name}", panel.current + 1, panel.paths.len(), ["Position (3D Panel)", "Voice (Color Panel)", "Modulation (Fx Panel)"][view]),
                    None => format!("{}/{}  {name}", panel.current + 1, panel.paths.len()),
                }
            }
            None => "(no picture)".to_string(),
        }
    }

    /// Draws panel `i`'s picture into the rectangle (with corners rounded by `round`), cut off at its
    /// edges. False when it has none.
    /// The handles of the panels have a picture to show.
    pub fn handle_pictured(&self) -> bool {
        let panel = &self.panels[HANDLES];
        !panel.paths.is_empty() && !panel.failed.get()
    }

    /// The handles' picture at one handle: centre and half size of the handle as Voicemeeter draws it.
    /// Its "Size" makes the whole handle larger or smaller.
    pub fn draw_handle(&self, g: &Gfx, cx: f32, cy: f32, half: f32) {
        // Rounded like the square it stands for (a quarter of its side).
        self.draw_place(g, HANDLES, cx - half, cy - half, half * 2.0, half * 2.0, half * 0.5, true, None);
    }

    /// The knobs' picture inside the shape of one knob. False when there is none to show (yet).
    pub fn draw_knob(&self, g: &Gfx, o: &knobs::Outline) -> bool {
        self.draw_place(g, KNOBS, o.cx - o.hw, o.cy - o.hh, o.hw * 2.0, o.hh * 2.0, 0.0, false, Some(o))
    }

    /// The picture of round knobs `k` (see `layout::round_of`) inside one of them.
    pub fn draw_round(&self, g: &Gfx, k: usize, o: &knobs::Outline) -> bool {
        self.draw_place(g, ROUND + k, o.cx - o.hw, o.cy - o.hh, o.hw * 2.0, o.hh * 2.0, 0.0, false, Some(o))
    }

    /// Place `i` has a picture that can be seen.
    pub fn pictured(&self, i: usize) -> bool {
        !self.panels[i].paths.is_empty() && !self.panels[i].failed.get() && self.fit(i)[6] > 0
    }

    /// The knobs' picture is a moving GIF: the knobs are then drawn on every frame.
    pub fn knob_moves(&self) -> bool {
        self.moves(KNOBS)
    }

    pub fn round_moves(&self, k: usize) -> bool {
        self.moves(ROUND + k)
    }

    fn moves(&self, i: usize) -> bool {
        let panel = &self.panels[i];
        !panel.failed.get() && self.fit(i)[6] > 0 && panel.pixels.borrow().as_ref().is_some_and(|p| p.frames.len() > 1)
    }

    pub fn draw_panel(&self, g: &Gfx, i: usize, x: f32, y: f32, w: f32, h: f32, round: f32) -> bool {
        self.draw_place(g, i, x, y, w, h, round, false, None)
    }

    /// Sees to the frames of the knobs' picture: read, and in the size the knobs need now. Frames of another
    /// size stay in use until the new ones are there.
    unsafe fn knob_frames(&self, g: &Gfx, i: usize, path: &str, size: i32) {
        let panel = &self.panels[i];
        // As much as the largest shape needs, so that a change of the shape needs no reading.
        let px = largest(i) * 2.0 * g.scale();
        let (has, need) = panel.pixels.borrow().as_ref().map_or((0, 0), |f| (f.less, smaller(f.full.0, f.full.1, px, px, size)));
        // The standalone program reads on this very thread: only when the picture would look coarse.
        let fits = has == need || (has < need && !crate::embed::loaded());
        if has > 0 && (fits || panel.refused.get() == need) {
            return;
        }
        // The same picture is in other knobs: it is read once for all of them.
        let same = || self.panels.iter().enumerate().filter(|(k, other)| *k != i && in_knob(*k) && other.paths.get(other.current).is_some_and(|p| p == path));
        let there = same().find_map(|(_, other)| other.pixels.borrow().as_ref().filter(|f| f.less == smaller(f.full.0, f.full.1, px, px, size)).cloned());
        if let Some(there) = there {
            panel.trouble.set(there.cut);
            *panel.pending.borrow_mut() = None;
            *panel.pixels.borrow_mut() = Some(there);
            return tell_news();
        }
        let reading = same().find(|(k, other)| largest(*k) == largest(i) && self.fit(*k)[2] == size && other.pending.borrow().is_some());
        // One more frame, for those that waited for the same reading.
        let again = || {
            if same().next().is_some() && crate::embed::loaded() {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(crate::embed::deck(), None, false);
            }
        };
        let pending = if panel.pending.borrow().is_some() { &panel.pending } else { reading.map_or(&panel.pending, |(_, other)| &other.pending) };
        match fetch(path, pending, Some((px, size))) {
            // No room for all of its frames in the new size: the old ones are better.
            Got::Ready(new) if has > 0 && new.cut.is_some() => panel.refused.set(need),
            Got::Ready(new) => {
                panel.trouble.set(new.cut);
                *panel.pixels.borrow_mut() = Some(Arc::new(new));
                tell_news();
                again();
            }
            Got::Wait => {}
            Got::Failed(_) if has > 0 => panel.refused.set(need),
            Got::Failed(why) => {
                again();
                panel.failed.set(true);
                panel.trouble.set(Some(why));
                tell_news();
            }
        }
    }

    /// `grow`: the picture's size setting resizes the place itself about its centre (the handles).
    /// `cut`: the picture is cut to this outline, not to the place's rectangle (the knobs).
    #[allow(clippy::too_many_arguments)]
    fn draw_place(&self, g: &Gfx, i: usize, x: f32, y: f32, w: f32, h: f32, round: f32, grow: bool, cut: Option<&knobs::Outline>) -> bool {
        let panel = &self.panels[i];
        if w >= 1.0 && h >= 1.0 {
            panel.shape.set(w / h);
        }
        let Some(path) = panel.paths.get(panel.current) else { return false };
        let fit = panel.fits.get(panel.current).copied().unwrap_or(DEFAULT_FIT);
        let (bright, alpha) = (fit[5], fit[6] as f32 / 100.0);
        // An invisible picture in a knob is none: the knob then shows its value.
        if panel.failed.get() || (cut.is_some() && fit[6] == 0) {
            return false;
        }
        let (x, y, w, h, fit, round) = if grow {
            let s = fit[2] as f32 / 100.0;
            let mut whole = fit;
            whole[..3].copy_from_slice(&DEFAULT_FIT[..3]);
            (x + w / 2.0 - w * s / 2.0, y + h / 2.0 - h * s / 2.0, w * s, h * s, whole, round * s)
        } else {
            (x, y, w, h, fit, round)
        };
        unsafe {
            let frames = if cut.is_some() {
                self.knob_frames(g, i, path, fit[2]);
                panel.pixels.borrow().clone()
            } else {
                let shared = self.store.get(path);
                let frames = shared.frames();
                if shared.failed() {
                    panel.failed.set(true);
                }
                frames
            };
            let Some(frames) = frames else { return false };
            let recipe = self.recipe_of(g, i, &frames);
            let bake = self.bake_of(g, i, path, &frames, &recipe);
            let Some((bitmap, id)) = bake.get(g, path, &frames, frames.at(now_ms()), recipe) else {
                // The place is then as without a picture, and the settings window says why.
                if bake.failed() {
                    panel.failed.set(true);
                    panel.trouble.set(Some(Trouble::NoRoom));
                }
                return false;
            };
            let size = bitmap.GetSize();
            if size.width < 1.0 || size.height < 1.0 {
                return false;
            }
            // At 100% the picture just fills the place; it is moved and resized from there, and whatever
            // falls outside the place is cut off.
            let k = (w / size.width).max(h / size.height) * fit[2] as f32 / 100.0;
            let (dw, dh) = (size.width * k, size.height * k);
            let (cx, cy) = (x + w / 2.0 + w * fit[0] as f32 / 100.0, y + h / 2.0 + h * fit[1] as f32 / 100.0);
            let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
            let turn = Turn::of(&treat_of(&fit));
            if let Some(outline) = cut {
                g.picture_in(outline, &bitmap, id, &dest, alpha, &turn);
                return true;
            }
            let rounded = round > 0.0 && g.clip_round(x, y, w, h, round);
            if !rounded {
                g.clip(x, y, w, h);
            }
            g.picture_turned(&bitmap, id, &dest, alpha, bright, None, &turn);
            if rounded {
                g.unclip_round();
            } else {
                g.unclip();
            }
        }
        true
    }

    /// What place `i` makes of the pixels of its picture.
    fn recipe_of(&self, g: &Gfx, i: usize, frames: &Frames) -> Recipe {
        let fit = self.fit(i);
        let mut recipe = Recipe { treat: treat_of(&fit).working(), halved: 0, less: 1, bright: 100 };
        if in_knob(i) {
            // A knob is small: its bitmaps are made close to the size of the largest knob on the screen, so
            // that a large picture is drawn smoothly and a GIF stays cheap.
            let (hw, hh) = if i == KNOBS {
                let most = self.knob.outline(0.0, 0.0, knobs::STRIP_R, 0.0);
                (most.hw, most.hh)
            } else {
                (largest(i), largest(i))
            };
            recipe.less = smaller(frames.w, frames.h, hw * 2.0 * g.scale(), hh * 2.0 * g.scale(), fit[2]);
            recipe.bright = fit[5];
        }
        recipe
    }

    /// The bitmaps of the picture in place `i`. Places that show the same picture with the same settings share
    /// them, so that it is worked on once and kept once.
    fn bake_of(&self, g: &Gfx, i: usize, path: &str, frames: &Arc<Frames>, recipe: &Recipe) -> Rc<Bake> {
        let mine = self.panels[i].bake.borrow().clone();
        if mine.is_for(path, frames, recipe) {
            return mine;
        }
        let mut others = self.panels.iter().enumerate().filter(|(k, _)| *k != i);
        let found = others.clone().map(|(_, other)| other.bake.borrow().clone()).find(|bake| bake.is_for(path, frames, recipe));
        // Another place still shows what these are for: from here on each has its own.
        let mut needed = || {
            others.any(|(k, other)| {
                let Some(path) = other.paths.get(other.current).filter(|path| Rc::ptr_eq(&other.bake.borrow(), &mine) && mine.of(path)) else { return false };
                let frames = if in_knob(k) { other.pixels.borrow().clone() } else { self.store.get(path).frames() };
                frames.is_some_and(|frames| mine.is_for(path, &frames, &self.recipe_of(g, k, &frames)))
            })
        };
        let new = match found {
            Some(found) => found,
            None if needed() => Rc::new(mine.after()),
            None => return mine,
        };
        *self.panels[i].bake.borrow_mut() = new.clone();
        new
    }

    /// Draws the free pictures. False when none is seen.
    pub fn draw_layers(&self, g: &Gfx) -> bool {
        self.layers.draw(g, &self.store)
    }

    /// Draws the background picture. At 100 % it just fills the window; it is moved and resized from there.
    /// False when there is none.
    pub fn draw(&self, g: &Gfx) -> bool {
        let Some(path) = self.image() else { return false };
        let fit = self.image_fit();
        let picture = self.store.get(path);
        let Some((pw, ph)) = picture.ready() else { return false };
        if pw < 1.0 || ph < 1.0 {
            return false;
        }
        let k = (W / pw).max(H / ph) * fit[2] as f32 / 100.0;
        let (w, h) = (pw * k, ph * k);
        // A moving GIF shows the frame whose time it is.
        let treat = treat_of(&fit);
        let Some((bitmap, id)) = picture.bitmap(g, &self.back, (fit[2] < 100).then(|| w * g.scale()), &treat) else { return false };
        let (cx, cy) = (W / 2.0 + W * fit[0] as f32 / 100.0, H / 2.0 + H * fit[1] as f32 / 100.0);
        let dest = D2D_RECT_F { left: cx - w / 2.0, top: cy - h / 2.0, right: cx + w / 2.0, bottom: cy + h / 2.0 };
        g.clip(0.0, 0.0, W, H);
        g.picture_turned(&bitmap, id, &dest, fit[6] as f32 / 100.0, fit[5], None, &Turn::of(&treat));
        g.unclip();
        true
    }
}

/// Sets one value of a picture's fit; `None` puts position and size back.
fn set_in(fit: &mut FitOf, which: Option<usize>, value: i32) {
    match which {
        Some(slot) => match number_at(slot) {
            Some(k) => {
                let mut treat = treat_of(fit);
                treat.choose(k, value);
                put_treat(fit, &treat);
            }
            None => fit[slot] = within(slot, value),
        },
        None => fit[..3].copy_from_slice(&DEFAULT_FIT[..3]),
    }
}

/// Place `i` is inside knobs: its picture is read in a small size, for itself.
fn in_knob(i: usize) -> bool {
    i == KNOBS || (ROUND..EFFECT).contains(&i)
}

/// The radius of the largest knob of such a place.
fn largest(i: usize) -> f32 {
    match i {
        KNOBS => knobs::STRIP_R,
        _ if i == ROUND + 5 => 24.0,
        _ if i == ROUND + 7 => 10.0,
        _ => 20.0,
    }
}

/// How many times smaller (1, 2, 4 ...) a picture may be made that fills a place of `w` x `h` pixels at `size`
/// percent, without being stretched there.
fn smaller(pw: u32, ph: u32, w: f32, h: f32, size: i32) -> u32 {
    let k = (w / pw.max(1) as f32).max(h / ph.max(1) as f32) * size as f32 / 100.0;
    let mut less = 1;
    while less < 256 && k * (less * 2) as f32 <= 1.0 && pw / (less * 2) >= 1 && ph / (less * 2) >= 1 {
        less *= 2;
    }
    less
}

/// The place of `path` in the list of background pictures; it is added when it is not there. The first
/// one without a path.
fn place_in(images: &mut Vec<String>, path: &str) -> usize {
    if path.is_empty() {
        return 0;
    }
    images.iter().position(|p| p == path).unwrap_or_else(|| {
        images.push(path.to_string());
        images.len() - 1
    })
}

/// Premultiplied BGRA pixels as a bitmap for the target.
pub unsafe fn bitmap_of(g: &Gfx, w: u32, h: u32, pixels: &[u8]) -> Result<ID2D1Bitmap> {
    let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
    g.t.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(pixels.as_ptr() as *const core::ffi::c_void), w * 4, &props)
}

/// Frame `i` of the file as premultiplied BGRA pixels: width, height, pixels.
unsafe fn wic_frame(wic: &IWICImagingFactory, decoder: &windows::Win32::Graphics::Imaging::IWICBitmapDecoder, i: u32) -> Result<(u32, u32, Vec<u8>)> {
    let frame = decoder.GetFrame(i)?;
    let converter = wic.CreateFormatConverter()?;
    converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
    let (mut w, mut h) = (0u32, 0u32);
    converter.GetSize(&mut w, &mut h)?;
    if w == 0 || h == 0 {
        return Err(windows::core::Error::empty());
    }
    if w as u64 * h as u64 * 4 > budget() as u64 {
        return Err(too_large());
    }
    let mut pixels = zeroed(w as usize * h as usize * 4)?;
    converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
    Ok((w, h, pixels))
}

/// So many pixels at most a still picture may have to be read at all, and one of its sides when it is shown.
const STILL_MOST: u64 = 400_000_000;
const SIDE_MOST: u32 = 16384;
/// A still picture that is too large as it is takes so many bytes at most (2896 x 2172 pixels): as many as the deck
/// needs, and there is room for ten of them beside other pictures.
const STILL_FIT: usize = 24 << 20;

/// The width and height to read a still picture of `w` x `h` in: when it would take more than `most` bytes, so that it
/// takes `STILL_FIT` at most. None: as it is.
fn fitted(w: u32, h: u32, most: usize) -> Option<(u32, u32)> {
    let (area, side) = (w as f64 * h as f64 * 4.0, w.max(h));
    if area <= most as f64 && side <= SIDE_MOST {
        return None;
    }
    let to = if area > most as f64 { most.min(STILL_FIT) as f64 } else { area };
    let k = (to / area).sqrt().min(SIDE_MOST as f64 / side as f64).min(1.0);
    let part = |v: u32| ((v as f64 * k) as u32).max(1);
    let (w, h) = (part(w), part(h));
    // A line of one pixel cannot get thinner.
    let line = (most as u64 / 4).min(SIDE_MOST as u64) as u32;
    Some(if w == 1 || h == 1 { (w.min(line), h.min(line)) } else { (w, h) })
}

/// A still picture. One that would take more than `most` bytes is made smaller while it is read, a few
/// lines at a time where its format allows that.
unsafe fn still(wic: &IWICImagingFactory, path: &str, decoder: &windows::Win32::Graphics::Imaging::IWICBitmapDecoder, i: u32, most: usize) -> Result<(u32, u32, Vec<u8>)> {
    let frame = decoder.GetFrame(i)?;
    let (mut w, mut h) = (0u32, 0u32);
    frame.GetSize(&mut w, &mut h)?;
    let Some((nw, nh)) = fitted(w, h, most) else { return wic_frame(wic, decoder, i) };
    if w as u64 * h as u64 > STILL_MOST {
        return Err(too_large());
    }
    let mut pixels = zeroed(nw as usize * nh as usize * 4)?;
    let scaler = wic.CreateBitmapScaler()?;
    scaler.Initialize(&pictures::to_shrink(wic, path, frame)?, nw, nh, WICBitmapInterpolationModeFant)?;
    let converter = wic.CreateFormatConverter()?;
    converter.Initialize(&scaler, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
    converter.CopyPixels(std::ptr::null(), nw * 4, &mut pixels)?;
    Ok((nw, nh, pixels))
}

/// The same as `decode_frames` for a WebP file.
fn webp_frames(webp: &mut Webp, place: Option<(f32, i32)>) -> Result<Frames> {
    let (w, h) = (webp.w, webp.h);
    let less = place.map_or(1, |(px, size)| smaller(w, h, px, px, size));
    let mut out = Frames { w: w / less, h: h / less, frames: Vec::new(), delays: Vec::new(), total: 0, counted: 0, full: (w, h), less, cut: None };
    let size = out.w as usize * out.h as usize * 4;
    loop {
        let next = match webp.next() {
            Ok(Some(next)) => next,
            Ok(None) => break,
            // The frames before a damaged one are shown.
            Err(error) if out.frames.is_empty() => return Err(error),
            Err(error) => {
                out.cut = (error.code() == windows::Win32::Foundation::E_OUTOFMEMORY).then_some(Trouble::CutRoom);
                break;
            }
        };
        if (out.frames.len() + 1) * size > budget() {
            out.cut = Some(Trouble::CutLarge);
            break;
        }
        let pixels = if less > 1 { shrink(&next.0, w as usize, h as usize, less as usize).ok() } else { Some(next.0) };
        let Some(pixels) = pixels.filter(|_| take_room(&mut out, size)) else {
            out.cut = Some(Trouble::CutRoom);
            break;
        };
        out.frames.push(pixels);
        out.delays.push(next.1);
        out.total = out.total.saturating_add(next.1);
    }
    if out.frames.is_empty() {
        return Err(if out.cut.is_some() { no_room() } else { windows::Win32::Foundation::E_FAIL.into() });
    }
    Ok(out)
}

/// Reads the picture; of a moving GIF, all its frames, each put together to a whole picture.
/// `place`: how many pixels wide and high it is shown, and its size there in percent. The frames are then only kept
/// as large as that needs. Without it they stay as they are in the file.
unsafe fn decode_frames(path: &str, place: Option<(f32, i32)>) -> Result<Frames> {
    let mut large = None;
    if let Some(webp) = Webp::open(path, budget()) {
        match webp.and_then(|mut webp| webp_frames(&mut webp, place)) {
            // Windows, where it can read it, makes a still one smaller meanwhile.
            Err(error) if error.code() == too_large().code() && !pictures::moving_webp(path) => large = Some(error),
            // Windows may still know better.
            Err(error) if error.code() == windows::Win32::Foundation::E_FAIL => {}
            made => return made,
        }
    }
    let less_for = |w: u32, h: u32| place.map_or(1, |(px, size)| smaller(w, h, px, px, size));
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let (decoder, best) = pictures::open(&wic, path).map_err(|error| large.take().unwrap_or(error))?;
    let count = decoder.GetFrameCount().unwrap_or(1) as usize;
    let gif = if count > 1 { std::fs::read(path).ok().and_then(|bytes| gif_layout(&bytes)) } else { None };
    let Some((w, h, parts)) = gif.filter(|(w, h, parts)| *w > 0 && *h > 0 && parts.len() == count) else {
        let (w, h, pixels) = still(&wic, path, &decoder, best, budget()).map_err(|error| large.take().unwrap_or(error))?;
        let less = less_for(w, h);
        let pixels = if less > 1 { shrink(&pixels, w as usize, h as usize, less as usize)? } else { pixels };
        let mut out = Frames { w: w / less, h: h / less, frames: Vec::new(), delays: vec![0], total: 0, counted: 0, full: (w, h), less, cut: None };
        if !take_room(&mut out, pixels.len()) {
            return Err(no_room());
        }
        out.frames.push(pixels);
        return Ok(out);
    };
    let (cw, ch) = (w as usize, h as usize);
    let size = cw * ch * 4;
    if size > budget() {
        return Err(too_large());
    }
    let mut canvas = zeroed(size)?;
    let less = less_for(w as u32, h as u32);
    let mut out = Frames { w: w as u32 / less, h: h as u32 / less, frames: Vec::new(), delays: Vec::new(), total: 0, counted: 0, full: (w as u32, h as u32), less, cut: None };
    let size = out.w as usize * out.h as usize * 4;
    for (i, part) in parts.iter().enumerate() {
        // No bitmap can be made of such a one.
        if out.w.max(out.h) > SIDE_MOST {
            return Err(too_large());
        }
        if (out.frames.len() + 1) * size > budget() {
            out.cut = Some(Trouble::CutLarge);
            break;
        }
        let (fw, fh, pixels) = wic_frame(&wic, &decoder, i as u32)?;
        let before = if part.dispose == 3 { Some(copy_of(&canvas)?) } else { None };
        // The frame's own part of the picture, clipped to the picture.
        let (left, top) = (part.left as usize, part.top as usize);
        let (pw, ph) = ((fw as usize).min(cw.saturating_sub(left)), (fh as usize).min(ch.saturating_sub(top)));
        for y in 0..ph {
            for x in 0..pw {
                let s = (y * fw as usize + x) * 4;
                if pixels[s + 3] != 0 {
                    let d = ((top + y) * cw + left + x) * 4;
                    canvas[d..d + 4].copy_from_slice(&pixels[s..s + 4]);
                }
            }
        }
        // No memory, or the total passed: the picture keeps the frames it has.
        let whole = if less > 1 { shrink(&canvas, cw, ch, less as usize) } else { copy_of(&canvas) };
        let Some(whole) = whole.ok().filter(|_| take_room(&mut out, size)) else {
            out.cut = Some(Trouble::CutRoom);
            break;
        };
        out.frames.push(whole);
        out.delays.push(part.delay);
        out.total = out.total.saturating_add(part.delay);
        match part.dispose {
            // Back to the background: that part becomes see-through again.
            2 => {
                for y in 0..ph {
                    let d = ((top + y) * cw + left) * 4;
                    canvas[d..d + pw * 4].fill(0);
                }
            }
            3 => {
                if let Some(before) = before {
                    canvas = before;
                }
            }
            _ => {}
        }
    }
    if out.frames.is_empty() {
        return Err(if out.cut.is_some() { no_room() } else { windows::core::Error::empty() });
    }
    Ok(out)
}

/// Where a frame of a GIF sits in the whole picture, how long it stays (ms) and what happens to it after.
struct GifPart {
    left: u16,
    top: u16,
    delay: u32,
    dispose: u8,
}

/// Reads a GIF file's size and the layout of its frames (not the pixels). None when it is not a GIF.
fn gif_layout(b: &[u8]) -> Option<(u16, u16, Vec<GifPart>)> {
    if b.len() < 13 || (&b[..6] != b"GIF89a" && &b[..6] != b"GIF87a") {
        return None;
    }
    let u16_at = |i: usize| -> Option<u16> { Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])) };
    let table = |packed: u8| -> usize { if packed & 0x80 != 0 { 3 << ((packed & 7) + 1) } else { 0 } };
    // Skips data sub-blocks; gives the position after their end mark.
    let skip = |mut at: usize| -> Option<usize> {
        loop {
            let n = *b.get(at)? as usize;
            at += 1 + n;
            if n == 0 {
                return Some(at);
            }
        }
    };
    let (w, h) = (u16_at(6)?, u16_at(8)?);
    let mut at = 13 + table(b[10]);
    let mut parts = Vec::new();
    let (mut delay, mut dispose) = (0u32, 0u8);
    loop {
        match *b.get(at)? {
            0x21 => {
                if *b.get(at + 1)? == 0xF9 && *b.get(at + 2)? == 4 {
                    dispose = (*b.get(at + 3)? >> 2) & 7;
                    delay = u16_at(at + 4)? as u32 * 10;
                }
                at = skip(at + 2)?;
            }
            0x2C => {
                // Very short times are shown as a tenth of a second, as browsers do.
                parts.push(GifPart { left: u16_at(at + 1)?, top: u16_at(at + 3)?, delay: if delay < 20 { 100 } else { delay }, dispose });
                at = skip(at + 10 + table(*b.get(at + 9)?) + 1)?;
                delay = 0;
                dispose = 0;
            }
            0x3B => break,
            _ => return None,
        }
    }
    Some((w, h, parts))
}

pub fn height_for(width: i32) -> i32 {
    (width as f32 * H / W).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_knobs_bitmap_is_never_stretched() {
        assert_eq!(smaller(1000, 800, 48.0, 48.0, 100), 16);
        assert_eq!(smaller(1000, 800, 48.0, 48.0, 400), 4);
        assert_eq!(smaller(40, 40, 48.0, 48.0, 100), 1);
        assert_eq!(smaller(4000, 1, 48.0, 0.0, 10), 1);
        for (w, h, size) in [(640, 480, 100), (333, 1200, 250), (48, 48, 10)] {
            let less = smaller(w, h, 41.0, 41.0, size);
            let k = (41.0 / w as f32).max(41.0 / h as f32) * size as f32 / 100.0;
            assert!(less == 1 || k * less as f32 <= 1.0);
        }
    }

    #[test]
    fn a_large_photo_is_made_to_fit() {
        assert_eq!(fitted(4096, 4096, 64 << 20), None);
        for (w, h) in [(8064, 6048), (6048, 8064), (20000, 400), (30000, 1), (60000, 60000), (1, 70000)] {
            let (nw, nh) = fitted(w, h, 64 << 20).unwrap();
            assert!(nw >= 1 && nh >= 1 && nw.max(nh) <= SIDE_MOST && nw as u64 * nh as u64 * 4 <= 64 << 20, "{w} {h}: {nw} {nh}");
            // The shape stays, so that a crop and a place mean the same.
            assert!(w.min(h) == 1 || ((nw as f64 / nh as f64) / (w as f64 / h as f64) - 1.0).abs() < 0.004, "{w} {h}: {nw} {nh}");
        }
        // One that is too large leaves room for others, and still fills the deck. One that is only too long keeps its pixels.
        assert_eq!(fitted(8064, 6048, 64 << 20).unwrap(), (2896, 2172));
        assert_eq!(fitted(20000, 400, 64 << 20).unwrap().0, SIDE_MOST);
    }

    #[test]
    fn a_still_picture_is_read_smaller() {
        // 40 x 20: red on the left, blue on the right (a bitmap file, its lowest line first).
        let mut file = b"BM".to_vec();
        for n in [54 + 40 * 20 * 3, 0, 54, 40, 40, 20, 1 | 24 << 16, 0, 0, 0, 0, 0, 0u32] {
            file.extend(n.to_le_bytes());
        }
        (0..800).for_each(|i| file.extend(if i % 40 < 20 { [0, 0, 255] } else { [255, 0, 0] }));
        let path = std::env::temp_dir().join(format!("potatodeck-{}-still.png", std::process::id()));
        std::fs::write(&path, file).unwrap();
        let path = path.to_string_lossy().into_owned();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap();
            let (decoder, best) = pictures::open(&wic, &path).unwrap();
            for (most, want) in [(3200, (40, 20)), (800, (20, 10)), (4, (1, 1))] {
                let (w, h, px) = still(&wic, &path, &decoder, best, most).unwrap();
                assert_eq!((w, h, px.len()), (want.0, want.1, (want.0 * want.1 * 4) as usize));
                if w > 1 {
                    let end = px.len() - 4;
                    assert_eq!((&px[..4], &px[end..]), (&[0, 0, 255, 255][..], &[255, 0, 0, 255][..]));
                }
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_pictures_numbers_come_back() {
        let old = |seven: [i32; 7]| {
            let mut fit = DEFAULT_FIT;
            fit[..7].copy_from_slice(&seven);
            fit
        };
        let fit = old([-30, 12, 250, 40, 0xFFFFFF, 55, 80]);
        // Nothing new is set: the file is as it was.
        assert_eq!(fit_text(&fit), "-30*12*250*40*16777215*55*80");
        let mut more = fit;
        for (k, value) in [(treat::KEY2, 0x102030), (treat::FILTER, 2), (treat::BLUR, 400), (treat::TURN, -500), (treat::MIRROR, 1)] {
            set_in(&mut more, Some(slot_of(k)), value);
        }
        assert_eq!((more[slot_of(treat::CUT2)], more[slot_of(treat::BLUR)]), (treat::CUT_NEW, 100));
        assert!(fit_text(&more).ends_with("*100*-180*1"));
        assert_eq!(read_fit(fit_text(&more).split('*'), 100, 100), more);
        assert_eq!(read_fit(fit_text(&fit).split('*'), 100, 100), fit);
        // An older file ends after the colour: brightness and opacity were set for all together.
        assert_eq!(read_fit("5*6*100*0*-1".split('*'), 38, 70), old([5, 6, 100, 0, -1, 38, 70]));
        assert_eq!(read_fit(std::iter::empty(), 100, 100), DEFAULT_FIT);
        assert_eq!(read_fit("x*999*1*-4*-9*0*900".split('*'), 100, 100), old([0, 100, 10, 0, -1, 10, 100]));
        // Older versions read the first five and leave the rest alone: their order must stay.
        assert_eq!(&DEFAULT_FIT[..5], &[0, 0, 100, 0, -1]);
        let mut moved = fit;
        set_in(&mut moved, None, 0);
        assert_eq!(moved, old([0, 0, 100, 40, 0xFFFFFF, 55, 80]));
    }

    #[test]
    fn sizes_and_used_colours_are_no_part_of_the_look() {
        let text = "width=1645\r\nimage=a.png\nsettings_size=90\ncolours_used=FF0000\ntext=FFFFFF\n";
        assert_eq!(without_sizes(text), "image=a.png\ncolours_used=FF0000\ntext=FFFFFF\n");
        assert_eq!(look_of(text), "image=a.png\ntext=FFFFFF\n");
    }

    #[test]
    fn one_old_background_is_a_list_of_one() {
        let mut images = Vec::new();
        assert_eq!(place_in(&mut images, r"C:\a.jpg"), 0);
        assert_eq!(images, [r"C:\a.jpg"]);
        assert_eq!(place_in(&mut images, r"C:\b.jpg"), 1);
        assert_eq!((place_in(&mut images, r"C:\a.jpg"), place_in(&mut images, ""), images.len()), (0, 0, 2));
        assert!(place_in(&mut Vec::new(), "") == 0);
    }
}
