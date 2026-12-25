//! The colour window: opened by "Change..." of a colour in the settings window, beside its row.
//!
//! A square for how strong and how bright the colour is, a strip for its hue, the "#" box with its code
//! (type, paste, copy), an eyedropper (picker.rs) and the colours used last. The deck shows every
//! change at once. Enter, OK or a click anywhere else keeps the colour; Esc or Cancel puts the old one back.
//!
//! It is an ordinary window on the deck's thread and runs no message loop of its own, so the deck goes on
//! as always. Like the settings window it talks to the deck with `WM_PANEL`. While a colour is being chosen
//! nothing is written to the settings file (`trying`): only the colour kept in the end is.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{s, w, Result, HSTRING};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromRect, RedrawWindow, SetBkColor, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, FF_DONTCARE, FW_NORMAL, HBRUSH, HDC, HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, OUT_DEFAULT_PRECIS, PAINTSTRUCT, RDW_UPDATENOW,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::{Gfx, BOLD, CENTER, LEFT};
use crate::layout::GREEN;
use crate::panelwin::{KEY, WM_PANEL};
use crate::picker;

type Rc = (f32, f32, f32, f32);

// The layout, in units of one pixel at 100% DPI.
const CW: f32 = 272.0;
const CH: f32 = 372.0;
const X: f32 = 16.0;
const WIDE: f32 = 240.0;
const SQUARE: Rc = (X, 36.0, WIDE, 160.0);
const STRIP: Rc = (X, 210.0, WIDE, 12.0);
/// Left half: the colour before, right half: the colour now.
const BOTH: Rc = (X, 238.0, 64.0, 32.0);
const CODE: Rc = (X + 74.0, 238.0, 124.0, 32.0);
const DROPPER: Rc = (X + 206.0, 238.0, 34.0, 32.0);
const USED_Y: f32 = 284.0;
const CANCEL: Rc = (X, 326.0, 116.0, 30.0);
const OK: Rc = (X + 124.0, 326.0, 116.0, 30.0);
/// How many colours are remembered.
const MOST: usize = 10;

const BG: u32 = 0x181818;
const CARD: u32 = 0x242424;
const WELL: u32 = 0x0A0A0A;
const RING: u32 = 0x3A3A3A;
const LINE: u32 = 0x5C5C5C;
const HOVER: u32 = 0x343434;
const TEXT: u32 = 0xE8E8E8;
const FAINT: u32 = 0x8E8E8E;

const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETSEL: u32 = 0x00B1;
const EM_LIMITTEXT: u32 = 0x00C5;
const EN_CHANGE: usize = 0x0300;
/// The window is to close: wparam 1 = keep the colour, 0 = put the old one back.
const WM_DONE: u32 = WM_APP + 0x92;
/// A colour the deck needs longer than `SLOW` to show waits until the mouse has rested for `REST`; the timer for that.
const SLOW: Duration = Duration::from_millis(16);
const REST: Duration = Duration::from_millis(90);
const RESTED: usize = 1;

fn used_rect(n: usize) -> Rc {
    (X + 24.4 * n as f32, USED_Y, 20.4, 20.4)
}

fn inside(r: Rc, x: f32, y: f32) -> bool {
    x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3
}

/// What the window is opened for.
pub struct Ask {
    /// The deck's window, which gets `WM_PANEL`: place and action of the colour.
    pub deck: HWND,
    pub place: usize,
    pub action: usize,
    pub name: String,
    /// The colour shown first (0xRRGGBB).
    pub start: u32,
    /// The action and value that put things back as they are now.
    pub back: (usize, isize),
    /// The row that was clicked, on the screen.
    pub row: RECT,
}

/// Hue 0..360, saturation and brightness 0..1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

fn rgb(c: Hsv) -> u32 {
    let part = |n: f32| {
        let k = (n + c.h / 60.0).rem_euclid(6.0);
        let f = c.v - c.v * c.s * k.min(4.0 - k).clamp(0.0, 1.0);
        (f * 255.0).round().clamp(0.0, 255.0) as u32
    };
    part(5.0) << 16 | part(3.0) << 8 | part(1.0)
}

/// Black has no saturation and grey has no hue: those stay as they were in `before`.
fn hsv(colour: u32, before: Hsv) -> Hsv {
    let (r, g, b) = ((colour >> 16 & 255) as f32 / 255.0, (colour >> 8 & 255) as f32 / 255.0, (colour & 255) as f32 / 255.0);
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let d = high - low;
    if high <= 0.0 {
        return Hsv { v: 0.0, ..before };
    }
    if d <= 0.0 {
        return Hsv { h: before.h, s: 0.0, v: high };
    }
    let h = if high == r {
        (g - b) / d
    } else if high == g {
        2.0 + (b - r) / d
    } else {
        4.0 + (r - g) / d
    };
    Hsv { h: (h * 60.0).rem_euclid(360.0), s: d / high, v: high }
}

/// Reads a colour's code: "#12AB34", "12ab34", "0x12AB34", "#1B4" and the like, also with other text before a "#".
fn code(text: &str) -> Option<u32> {
    let text = text.trim();
    let digits: String = match text.split_once('#') {
        Some((_, rest)) => rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect(),
        None => text.trim_start_matches("0x").trim_start_matches("0X").to_string(),
    };
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(&digits, 16).ok()?;
    match digits.len() {
        6 => Some(n),
        // Each digit stands for two.
        3 => Some((n >> 8 & 15) * 0x11_0000 | (n >> 4 & 15) * 0x1100 | (n & 15) * 0x11),
        _ => None,
    }
}

/// The colours used last, the newest first. They are kept in the settings file (`colours_used`).
static USED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn used() -> Vec<u32> {
    USED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The colours used last as the settings file has them.
pub fn used_text() -> String {
    used().iter().map(|c| format!("{c:06X}")).collect::<Vec<_>>().join(",")
}

pub fn set_used(text: &str) {
    let colours = text.split(',').filter_map(|c| u32::from_str_radix(c.trim(), 16).ok()).filter(|c| *c <= 0xFF_FFFF).take(MOST).collect();
    *USED.lock().unwrap_or_else(|e| e.into_inner()) = colours;
}

/// A colour was chosen: it comes first.
pub fn use_colour(colour: u32) {
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    used.retain(|c| *c != colour);
    used.insert(0, colour);
    used.truncate(MOST);
}

static TRYING: AtomicBool = AtomicBool::new(false);

/// The colour on its way to the deck is only being tried: nothing is saved.
pub fn trying() -> bool {
    TRYING.load(Ordering::Relaxed)
}

/// The button of the eyedropper: its picture, around a middle point.
pub fn dropper_icon(g: &Gfx, cx: f32, cy: f32, hex: u32) {
    // The glass tube with its tip, the collar, and the bulb.
    g.line(cx - 6.5, cy + 6.5, cx - 4.5, cy + 4.5, 1.4, hex, 1.0);
    g.poly(&[(cx - 5.9, cy + 3.5), (cx + 0.3, cy - 2.7), (cx + 2.7, cy - 0.3), (cx - 3.5, cy + 5.9)], hex, 1.0);
    g.line(cx - 1.4, cy - 4.4, cx + 4.4, cy + 1.4, 1.8, hex, 1.0);
    g.line(cx + 1.6, cy - 1.6, cx + 4.2, cy - 4.2, 4.4, hex, 1.0);
    g.circ(cx + 4.5, cy - 4.5, 2.5, hex, 1.0);
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Nothing,
    Square,
    Strip,
    Dropper,
    Used(usize),
    Cancel,
    Ok,
}

struct State {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    gfx: Option<Gfx>,
    scale: f32,
    ask: Ask,
    at: Hsv,
    colour: u32,
    /// The user chose something in this window.
    changed: bool,
    /// The deck has not been shown the newest colour yet.
    due: bool,
    /// When the colour changed last, and how long the deck took to show the one before (see `try_out`).
    changed_at: Instant,
    took: Duration,
    /// The number of the eyedropper started here.
    picking: Option<usize>,
    /// How it ended is decided (the window is closing).
    done: bool,
    hover: Part,
    pressed: Part,
    tracking: bool,
    edit: HWND,
    font: HFONT,
    brush: HBRUSH,
}

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static OLD_PROC: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// The code in the box is being written by this window, not by the user.
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|cell| cell.try_borrow_mut().ok().and_then(|mut state| state.as_mut().map(f)))
}

fn current() -> Option<HWND> {
    match WINDOW.load(Ordering::Relaxed) {
        0 => None,
        window => Some(HWND(window as *mut core::ffi::c_void)),
    }
}

/// Closes the window, if it is open, and keeps its colour.
pub unsafe fn keep() {
    if let Some(window) = current() {
        finish(window, true, false);
    }
}

/// Where the window goes: beside the settings window at the height of the clicked row; without room there,
/// below or above the row. Always whole on the screen.
fn place(row: &RECT, settings: &RECT, work: &RECT, (w, h): (i32, i32), gap: i32) -> (i32, i32) {
    let (x, y) = if settings.right + gap + w <= work.right {
        (settings.right + gap, row.top - gap)
    } else if settings.left - gap - w >= work.left {
        (settings.left - gap - w, row.top - gap)
    } else if row.bottom + gap + h <= work.bottom {
        (row.right - w, row.bottom + gap)
    } else {
        (row.right - w, row.top - gap - h)
    };
    // The top left corner wins on a screen that is too small.
    (x.min(work.right - w).max(work.left), y.min(work.bottom - h).max(work.top))
}

/// Opens the window for a colour. `settings`: the window it belongs to.
pub unsafe fn open(settings: HWND, scale: f32, ask: Ask) {
    keep();
    let Ok(d2d) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) else { return };
    let Ok(dwrite) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else { return };
    let module = crate::embed::module();
    let class = w!("PotatoDeckColour");
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS | CS_DROPSHADOW, lpfnWndProc: Some(wndproc), hInstance: module.into(), hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), lpszClassName: class, ..Default::default() });
    });
    let size = ((CW * scale).round() as i32, (CH * scale).round() as i32);
    let mut around = RECT::default();
    let _ = GetWindowRect(settings, &mut around);
    let mut screen = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(MonitorFromRect(&ask.row, MONITOR_DEFAULTTONEAREST), &mut screen).as_bool() {
        screen.rcWork = around;
    }
    let (x, y) = place(&ask.row, &around, &screen.rcWork, size, (8.0 * scale) as i32);
    let colour = ask.start & 0xFF_FFFF;
    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            d2d,
            dwrite,
            gfx: None,
            scale,
            at: hsv(colour, Hsv { h: 0.0, s: 1.0, v: 1.0 }),
            colour,
            changed: false,
            due: false,
            changed_at: Instant::now(),
            took: Duration::ZERO,
            picking: None,
            done: false,
            hover: Part::Nothing,
            pressed: Part::Nothing,
            tracking: false,
            edit: HWND::default(),
            font: HFONT::default(),
            brush: CreateSolidBrush(COLORREF(WELL)),
            ask,
        })
    });
    let made = CreateWindowExW(WS_EX_TOOLWINDOW, class, w!("PotatoDeck - Colour"), WS_POPUP | WS_CLIPCHILDREN, x, y, size.0, size.1, settings, None, module, None);
    let Ok(window) = made else {
        free();
        return;
    };
    WINDOW.store(window.0 as isize, Ordering::Relaxed);
    round_corners(window);
    if let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), &HSTRING::from(format!("{colour:06X}")), WS_CHILD | WS_VISIBLE | WINDOW_STYLE((ES_AUTOHSCROLL | ES_UPPERCASE) as u32), 0, 0, 10, 10, window, None, module, None) {
        SendMessageW(edit, EM_LIMITTEXT, WPARAM(64), LPARAM(0));
        OLD_PROC.store(SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize), Ordering::Relaxed);
        with(|state| state.edit = edit);
        fit_edit();
    }
    crate::pace::tune(window);
    let _ = ShowWindow(window, SW_SHOW);
}

/// Windows 11 rounds the corners of a window without a frame when asked. Nothing happens before that.
unsafe fn round_corners(window: HWND) {
    type SetAttribute = unsafe extern "system" fn(HWND, u32, *const core::ffi::c_void, u32) -> i32;
    let Ok(library) = LoadLibraryW(w!("dwmapi.dll")) else { return };
    if let Some(function) = GetProcAddress(library, s!("DwmSetWindowAttribute")) {
        let set: SetAttribute = std::mem::transmute(function);
        // 33 = DWMWA_WINDOW_CORNER_PREFERENCE, 2 = round
        let round: i32 = 2;
        let _ = set(window, 33, &round as *const i32 as *const core::ffi::c_void, 4);
    }
}

/// Puts the box for the code into its frame, with letters for the window's scaling.
unsafe fn fit_edit() {
    let Some((edit, scale, old)) = with(|state| (state.edit, state.scale, state.font)) else { return };
    let px = |v: f32| (v * scale).round() as i32;
    let font = CreateFontW(-px(15.0), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32, CLIP_DEFAULT_PRECIS.0 as u32, CLEARTYPE_QUALITY.0 as u32, FF_DONTCARE.0 as u32, w!("Consolas"));
    SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
    with(|state| state.font = font);
    if !old.is_invalid() {
        let _ = DeleteObject(old);
    }
    let _ = SetWindowPos(edit, None, px(CODE.0 + 26.0), px(CODE.1 + 7.0), px(CODE.2 - 34.0), px(19.0), SWP_NOZORDER | SWP_NOACTIVATE);
}

/// Gives back what the state holds of Windows.
unsafe fn free() {
    let state = STATE.with(|cell| cell.try_borrow_mut().ok().and_then(|mut state| state.take()));
    if let Some(state) = state {
        let _ = DeleteObject(state.brush);
        if !state.font.is_invalid() {
            let _ = DeleteObject(state.font);
        }
    }
}

/// Shows the deck the newest colour, once per frame at most. The background colour of a large picture
/// takes longer than a frame, as the whole picture is cut anew: such a colour waits until the mouse rests.
unsafe fn try_out(window: HWND) {
    let wait = with(|state| {
        let rest = REST.saturating_sub(state.changed_at.elapsed());
        (state.due && state.ask.action == KEY && state.took > SLOW && !rest.is_zero()).then_some(rest)
    });
    if let Some(rest) = wait.flatten() {
        SetTimer(window, RESTED, rest.as_millis() as u32 + 1, None);
        // The meters go on meanwhile.
        if let Some(deck) = with(|state| state.ask.deck) {
            let _ = RedrawWindow(deck, None, None, RDW_UPDATENOW);
        }
        return;
    }
    let started = Instant::now();
    let Some((deck, to, colour)) = with(|state| std::mem::take(&mut state.due).then(|| (state.ask.deck, state.ask.place | state.ask.action << 8, state.colour))).flatten() else { return };
    TRYING.store(true, Ordering::Relaxed);
    SendMessageW(deck, WM_PANEL, WPARAM(to), LPARAM(colour as isize));
    TRYING.store(false, Ordering::Relaxed);
    // A fast mouse would hold the deck's own painting back.
    let _ = RedrawWindow(deck, None, None, RDW_UPDATENOW);
    with(|state| state.took = started.elapsed());
}

/// Ends the window. `keep`: with the new colour, else with the old one. `asked`: by its own keys or buttons.
unsafe fn finish(window: HWND, keep: bool, asked: bool) {
    let found = with(|state| {
        if std::mem::replace(&mut state.done, true) {
            return None;
        }
        Some((state.ask.deck, state.ask.place, state.ask.action, state.ask.back, state.colour, state.changed, state.picking.take()))
    });
    let Some((deck, place, action, back, colour, changed, picking)) = found.flatten() else { return };
    if picking.is_some() {
        picker::cancel();
    }
    let send = |action: usize, value: isize| SendMessageW(deck, WM_PANEL, WPARAM(place | action << 8), LPARAM(value));
    if keep && (changed || asked) {
        use_colour(colour);
        send(action, colour as isize);
    } else if !keep && changed {
        send(back.0, back.1);
    }
    if asked {
        if let Ok(settings) = GetWindow(window, GW_OWNER) {
            let _ = SetForegroundWindow(settings);
        }
    }
    // Not when it is being destroyed already.
    if WINDOW.load(Ordering::Relaxed) != 0 {
        let _ = DestroyWindow(window);
    }
}

/// Takes a colour chosen in any other way than by typing its code, and writes the code into the box.
unsafe fn choose(window: HWND, colour: u32, at: Option<Hsv>) {
    let edit = with(|state| {
        state.set(colour, at);
        state.edit
    });
    if let Some(edit) = edit {
        WRITING.with(|w| w.set(true));
        let _ = SetWindowTextW(edit, &HSTRING::from(format!("{colour:06X}")));
        SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
        WRITING.with(|w| w.set(false));
    }
    crate::pace::want(window);
}

impl State {
    fn set(&mut self, colour: u32, at: Option<Hsv>) {
        self.at = at.unwrap_or_else(|| hsv(colour, self.at));
        if colour != self.colour || !self.changed {
            self.colour = colour;
            self.changed = true;
            self.due = true;
            self.changed_at = Instant::now();
        }
    }

    fn hit(&self, x: f32, y: f32) -> Part {
        // The square and the strip can also be caught a little beside them.
        let near = |r: Rc, by: f32| inside((r.0 - by, r.1 - by, r.2 + 2.0 * by, r.3 + 2.0 * by), x, y);
        if near(SQUARE, 6.0) {
            return Part::Square;
        }
        if near(STRIP, 7.0) {
            return Part::Strip;
        }
        for (rect, part) in [(DROPPER, Part::Dropper), (CANCEL, Part::Cancel), (OK, Part::Ok)] {
            if inside(rect, x, y) {
                return part;
            }
        }
        (0..used().len()).find(|n| inside(used_rect(*n), x, y)).map_or(Part::Nothing, Part::Used)
    }

    /// The colour under a place in the square or on the strip.
    fn aimed(&self, part: Part, x: f32, y: f32) -> Hsv {
        let along = |at: f32, from: f32, size: f32| ((at - from) / size).clamp(0.0, 1.0);
        match part {
            Part::Square => Hsv { h: self.at.h, s: along(x, SQUARE.0, SQUARE.2), v: 1.0 - along(y, SQUARE.1, SQUARE.3) },
            // The right end is red like the left one: it stops just before.
            _ => Hsv { h: (along(x, STRIP.0, STRIP.2) * 360.0).min(359.9), ..self.at },
        }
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
        }
        let Some(g) = self.gfx.as_ref() else { return Ok(false) };
        g.t.BeginDraw();
        g.zoom(self.scale);
        self.draw(g);
        // A failed EndDraw (device lost) means a new target next time.
        if g.t.EndDraw(None, None).is_err() {
            self.gfx = None;
            return Ok(true);
        }
        Ok(false)
    }

    unsafe fn draw(&self, g: &Gfx) {
        g.fill(0.0, 0.0, CW, CH, BG, 1.0);
        g.text(&self.ask.name, X, 8.0, WIDE, 22.0, 13.0, BOLD, TEXT, LEFT);
        // Across: from white to the pure hue. Down: to black.
        let (x, y, w, h) = SQUARE;
        let pure = rgb(Hsv { s: 1.0, v: 1.0, ..self.at });
        g.rr(x, y, w, h, 5.0, pure, 1.0);
        let _ = shade(&g.t, SQUARE, 5.0, (x, y), (x + w, y), &[(0.0, 0xFFFFFF, 1.0), (1.0, pure, 1.0)]);
        let _ = shade(&g.t, SQUARE, 5.0, (x, y), (x, y + h), &[(0.0, 0, 0.0), (1.0, 0, 1.0)]);
        let (cx, cy) = (x + w * self.at.s, y + h * (1.0 - self.at.v));
        g.circ(cx, cy, 6.0, self.colour, 1.0);
        g.ellipse_o(cx, cy, 8.0, 8.0, 1.0, 0x000000, 0.6);
        g.ellipse_o(cx, cy, 6.8, 6.8, 2.0, 0xFFFFFF, 1.0);
        // The hues.
        let (x, y, w, h) = STRIP;
        let hues: Vec<(f32, u32, f32)> = (0..=6).map(|n| (n as f32 / 6.0, rgb(Hsv { h: 60.0 * n as f32, s: 1.0, v: 1.0 }), 1.0)).collect();
        let _ = shade(&g.t, STRIP, h / 2.0, (x, y), (x + w, y), &hues);
        let (cx, cy) = (x + w * self.at.h / 360.0, y + h / 2.0);
        g.circ(cx, cy, 7.0, pure, 1.0);
        g.ellipse_o(cx, cy, 9.0, 9.0, 1.0, 0x000000, 0.6);
        g.ellipse_o(cx, cy, 7.8, 7.8, 2.0, 0xFFFFFF, 1.0);
        // The colour before and the colour now.
        let (x, y, w, h) = BOTH;
        g.rr(x, y, w, h, 7.0, self.colour, 1.0);
        g.clip(x, y, w / 2.0, h);
        g.rr(x, y, w, h, 7.0, self.ask.start, 1.0);
        g.unclip();
        g.rr_o(x, y, w, h, 7.0, 1.0, LINE, 1.0);
        // The code: the digits are in the box over this frame.
        let (x, y, w, h) = CODE;
        g.rr(x, y, w, h, 7.0, WELL, 1.0);
        g.rr_o(x, y, w, h, 7.0, 1.0, LINE, 1.0);
        g.text("#", x + 8.0, y, 18.0, h, 15.0, 0, FAINT, CENTER);
        self.button(g, DROPPER, "", Part::Dropper);
        dropper_icon(g, DROPPER.0 + DROPPER.2 / 2.0, DROPPER.1 + DROPPER.3 / 2.0, if self.picking.is_some() { GREEN } else { TEXT });
        // The colours used last, and empty places for more.
        let used = used();
        for n in 0..MOST {
            let (x, y, w, h) = used_rect(n);
            match used.get(n) {
                Some(colour) => {
                    g.rr(x, y, w, h, 5.0, *colour, 1.0);
                    let over = self.hover == Part::Used(n);
                    g.rr_o(x, y, w, h, 5.0, if over { 2.0 } else { 1.0 }, if over { 0xFFFFFF } else { LINE }, 1.0);
                }
                None => g.rr_o(x, y, w, h, 5.0, 1.0, RING, 1.0),
            }
        }
        self.button(g, CANCEL, "Cancel", Part::Cancel);
        self.button(g, OK, "OK", Part::Ok);
        g.rr_o(0.0, 0.0, CW, CH, 8.0, 1.0, RING, 1.0);
    }

    fn button(&self, g: &Gfx, (x, y, w, h): Rc, label: &str, part: Part) {
        let over = self.hover == part;
        let held = over && self.pressed == part;
        g.rr(x, y, w, h, 7.0, if held { 0x1F3A2E } else if over { HOVER } else { CARD }, 1.0);
        g.rr_o(x, y, w, h, 7.0, 1.0, if held || part == Part::Ok { GREEN } else { LINE }, 1.0);
        g.text(label, x, y, w, h, 13.0, 0, if over { 0xFFFFFF } else { TEXT }, CENTER);
    }
}

/// Fills a rounded box with a run of colours (place 0..1, 0xRRGGBB, opacity) from one point to another.
unsafe fn shade(t: &ID2D1RenderTarget, (x, y, w, h): Rc, r: f32, from: (f32, f32), to: (f32, f32), stops: &[(f32, u32, f32)]) -> Result<()> {
    let part = |c: u32, shift: u32| (c >> shift & 255) as f32 / 255.0;
    let stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|(at, c, a)| D2D1_GRADIENT_STOP { position: *at, color: D2D1_COLOR_F { r: part(*c, 16), g: part(*c, 8), b: part(*c, 0), a: *a } }).collect();
    let run = t.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
    let ends = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: D2D_POINT_2F { x: from.0, y: from.1 }, endPoint: D2D_POINT_2F { x: to.0, y: to.1 } };
    let brush = t.CreateLinearGradientBrush(&ends, None, &run)?;
    t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }, &brush);
    Ok(())
}

unsafe extern "system" fn wndproc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::embed::guard("the colour window", || DefWindowProcW(window, msg, wparam, lparam), || window_proc(window, msg, wparam, lparam))
}

unsafe fn window_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let scale = with(|state| state.scale).unwrap_or(1.0);
    let mouse = || ((lparam.0 & 0xFFFF) as i16 as f32 / scale, (lparam.0 >> 16 & 0xFFFF) as i16 as f32 / scale);
    let redraw = || {
        let _ = InvalidateRect(window, None, false);
    };
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(window, &mut ps);
            let lost = with(|state| state.paint(window).unwrap_or(false)).unwrap_or(false);
            let _ = EndPaint(window, &ps);
            if lost {
                redraw();
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            let (width, height) = ((lparam.0 & 0xFFFF) as u32, (lparam.0 >> 16 & 0xFFFF) as u32);
            with(|state| {
                if state.gfx.as_ref().is_some_and(|g| width > 0 && height > 0 && g.resize(width, height).is_err()) {
                    state.gfx = None;
                }
            });
            redraw();
        }
        WM_DPICHANGED => {
            with(|state| state.scale = ((wparam.0 & 0xFFFF) as f32 / 96.0).max(0.5));
            let to = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(window, None, to.left, to.top, to.right - to.left, to.bottom - to.top, SWP_NOZORDER | SWP_NOACTIVATE);
            fit_edit();
            redraw();
        }
        // A frame is due after a change: this window and the deck together.
        crate::pace::WM_FRAME => {
            redraw();
            let _ = RedrawWindow(window, None, None, RDW_UPDATENOW);
            try_out(window);
        }
        WM_TIMER if wparam.0 == RESTED => {
            let _ = KillTimer(window, RESTED);
            try_out(window);
        }
        // The empty parts move the window, when it is in the way of something.
        WM_NCHITTEST => {
            let mut rc = RECT::default();
            let _ = GetWindowRect(window, &mut rc);
            let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32 - rc.left, (lparam.0 >> 16 & 0xFFFF) as i16 as i32 - rc.top);
            let part = with(|state| state.hit(x as f32 / scale, y as f32 / scale)).unwrap_or(Part::Nothing);
            return LRESULT(if part == Part::Nothing { HTCAPTION } else { HTCLIENT } as isize);
        }
        // No size, no menu: a double click on that "caption" would otherwise make it as large as the screen.
        WM_NCLBUTTONDBLCLK | WM_NCRBUTTONDOWN | WM_NCRBUTTONUP | WM_CONTEXTMENU => {}
        WM_MOUSEMOVE => {
            let (x, y) = mouse();
            let (track, drag) = with(|state| {
                let track = !std::mem::replace(&mut state.tracking, true);
                if matches!(state.pressed, Part::Square | Part::Strip) {
                    return (track, Some(state.aimed(state.pressed, x, y)));
                }
                state.hover = state.hit(x, y);
                (track, None)
            })
            .unwrap_or((false, None));
            if track {
                let mut leave = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: window, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut leave);
            }
            match drag {
                Some(at) => choose(window, rgb(at), Some(at)),
                None => redraw(),
            }
        }
        WM_MOUSELEAVE => {
            with(|state| {
                state.tracking = false;
                state.hover = Part::Nothing;
            });
            redraw();
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = mouse();
            let aimed = with(|state| {
                state.pressed = state.hit(x, y);
                state.hover = state.pressed;
                matches!(state.pressed, Part::Square | Part::Strip).then(|| state.aimed(state.pressed, x, y))
            })
            .flatten();
            SetCapture(window);
            match aimed {
                Some(at) => choose(window, rgb(at), Some(at)),
                None => redraw(),
            }
        }
        WM_LBUTTONUP => {
            let (x, y) = mouse();
            let part = with(|state| {
                let pressed = std::mem::replace(&mut state.pressed, Part::Nothing);
                state.hover = state.hit(x, y);
                if pressed == state.hover { pressed } else { Part::Nothing }
            })
            .unwrap_or(Part::Nothing);
            let _ = ReleaseCapture();
            redraw();
            match part {
                Part::Cancel => finish(window, false, true),
                Part::Ok => finish(window, true, true),
                Part::Used(n) => {
                    if let Some(colour) = used().get(n) {
                        choose(window, *colour, None);
                    }
                }
                Part::Dropper => {
                    if with(|state| state.picking.is_none()).unwrap_or(false) {
                        let token = picker::start(window);
                        with(|state| state.picking = token);
                    }
                }
                _ => {}
            }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            with(|state| state.pressed = Part::Nothing);
            redraw();
            return DefWindowProcW(window, msg, wparam, lparam);
        }
        // The eyedropper's answer.
        picker::WM_PICKED => {
            let ours = with(|state| {
                let ours = state.picking == Some(wparam.0);
                if ours {
                    state.picking = None;
                }
                ours
            });
            if ours == Some(true) {
                redraw();
                match lparam.0 {
                    // The user went on to something else, as with a click outside.
                    picker::INTERRUPTED => finish(window, true, false),
                    colour if colour >= 0 => choose(window, colour as u32 & 0xFF_FFFF, None),
                    _ => {}
                }
            }
        }
        // The user typed or pasted a code.
        WM_COMMAND if wparam.0 >> 16 == EN_CHANGE && !WRITING.with(|w| w.get()) => {
            let mut text = [0u16; 80];
            let len = GetWindowTextW(HWND(lparam.0 as *mut core::ffi::c_void), &mut text).max(0) as usize;
            if let Some(colour) = code(&String::from_utf16_lossy(&text[..len])) {
                // The box also reports the code it was made with.
                with(|state| {
                    if colour != state.colour {
                        state.set(colour, None);
                    }
                });
                crate::pace::want(window);
            }
        }
        WM_CTLCOLOREDIT => {
            let dc = HDC(wparam.0 as *mut core::ffi::c_void);
            SetBkColor(dc, COLORREF(WELL));
            SetTextColor(dc, COLORREF(TEXT));
            return LRESULT(with(|state| state.brush.0 as isize).unwrap_or(0));
        }
        // The keyboard belongs to the code.
        WM_SETFOCUS => {
            if let Some(edit) = with(|state| state.edit) {
                let _ = SetFocus(edit);
                SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
            }
        }
        // A click anywhere else keeps the colour. (The eyedropper's covers are no such place.) Posted: Windows
        // is in the middle of changing the front window.
        WM_ACTIVATE => {
            if wparam.0 & 0xFFFF == 0 && with(|state| state.picking.is_none() && !state.done).unwrap_or(false) {
                let _ = PostMessageW(window, WM_DONE, WPARAM(2), LPARAM(0));
            }
            return DefWindowProcW(window, msg, wparam, lparam);
        }
        // 0 = put back, 1 = keep, 2 = left by a click elsewhere.
        WM_DONE => finish(window, wparam.0 != 0, wparam.0 < 2),
        WM_CLOSE => finish(window, false, true),
        WM_DESTROY => {
            WINDOW.store(0, Ordering::Relaxed);
            // Taken away with its owner: like a click elsewhere.
            finish(window, true, false);
            free();
        }
        _ => return DefWindowProcW(window, msg, wparam, lparam),
    }
    LRESULT(0)
}

unsafe extern "system" fn edit_proc(edit: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::embed::guard("the colour code", || DefWindowProcW(edit, msg, wparam, lparam), || code_proc(edit, msg, wparam, lparam))
}

unsafe fn code_proc(edit: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize || wparam.0 == VK_ESCAPE.0 as usize => {
            // Bit 30: held down since before.
            if lparam.0 >> 30 & 1 == 0 {
                if let Some(window) = current() {
                    let _ = PostMessageW(window, WM_DONE, WPARAM((wparam.0 == VK_RETURN.0 as usize) as usize), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == b'A' as usize && GetKeyState(VK_CONTROL.0 as i32) < 0 => {
            SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
            return LRESULT(0);
        }
        // These would only beep: Enter, Esc, Ctrl+Enter, Ctrl+A.
        WM_CHAR if matches!(wparam.0, 1 | 10 | 13 | 27) => return LRESULT(0),
        // What is pasted takes the place of the whole code.
        WM_PASTE => {
            SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
        }
        _ => {}
    }
    let old: WNDPROC = std::mem::transmute(OLD_PROC.load(Ordering::Relaxed));
    CallWindowProcW(old, edit, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_survives_the_way_through_the_square() {
        let start = Hsv { h: 0.0, s: 1.0, v: 1.0 };
        for n in (0..0x100_0000).step_by(97) {
            assert_eq!(rgb(hsv(n, start)), n, "{n:06X}");
        }
        assert_eq!(rgb(Hsv { h: 359.9, s: 1.0, v: 1.0 }) >> 16, 0xFF);
        // Black and grey keep the hue that was chosen.
        let blue = hsv(0x2040C0, start);
        assert_eq!(hsv(0x000000, blue), Hsv { v: 0.0, ..blue });
        assert_eq!(hsv(0x808080, blue).h, blue.h);
    }

    #[test]
    fn a_code_is_read_as_people_write_it() {
        for text in ["#12AB34", "12ab34", " 12AB34 ", "0x12AB34", "color: #12ab34;", "0X12AB34"] {
            assert_eq!(code(text), Some(0x12AB34), "{text}");
        }
        assert_eq!(code("#1B4"), Some(0x11BB44));
        for text in ["", "#", "12", "12AB3", "12AB345", "hello!", "-2AB34", "+2AB34", "12 AB34"] {
            assert_eq!(code(text), None, "{text}");
        }
    }

    #[test]
    fn the_colours_used_last_are_kept_in_order() {
        set_used("112233, zz,1000000,445566");
        assert_eq!(used_text(), "112233,445566");
        use_colour(0x445566);
        use_colour(0x00000A);
        assert_eq!(used_text(), "00000A,445566,112233");
        for n in 0..20 {
            use_colour(n);
        }
        assert_eq!(used().len(), MOST);
        assert_eq!(used()[0], 19);
        set_used("");
        assert_eq!(used_text(), "");
    }

    #[test]
    fn the_window_stays_on_the_screen_and_off_the_row() {
        let size = (272, 372);
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        for (left, top) in [(60, 20), (1000, 20), (560, 20), (1090, 330), (550, 330), (550, 0)] {
            let settings = RECT { left, top, right: left + 830, bottom: top + 710 };
            for row_top in [settings.top + 90, settings.top + 400, settings.top + 640] {
                let row = RECT { left: left + 280, top: row_top, right: left + 806, bottom: row_top + 38 };
                let (x, y) = place(&row, &settings, &work, size, 8);
                assert!(x >= 0 && y >= 0 && x + size.0 <= 1920 && y + size.1 <= 1040, "{left} {row_top}: {x},{y}");
                assert!(x >= row.right || x + size.0 <= row.left || y >= row.bottom || y + size.1 <= row.top, "{left} {row_top}: over the row");
            }
        }
        // A screen to the left of the first one.
        let work = RECT { left: -1920, top: -200, right: 0, bottom: 880 };
        let settings = RECT { left: -1900, top: 0, right: -1070, bottom: 710 };
        let (x, _) = place(&RECT { left: -1620, top: 500, right: -1094, bottom: 538 }, &settings, &work, size, 8);
        assert_eq!(x, -1062);
    }
}
