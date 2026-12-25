//! The eyedropper: takes the colour of one pixel anywhere on the screens.
//!
//! `start(target)` runs it on a thread of its own, so neither the deck's frames nor the host wait for it,
//! and the magnifier follows the mouse however busy the deck is. It works without any hook:
//!  * a picture of every screen is taken first, in real pixels;
//!  * each screen is covered by a window that shows that very picture, so the pixel under the mouse is the
//!    pixel that is taken, the magnifier is never in the way, and no click reaches the program below;
//!  * a small round window follows the mouse and shows the pixels around it enlarged.
//! A left click takes the colour. Esc or a right click cancels. When the covers lose the front (Alt+Tab, the
//! lock screen), the screens change, `target` goes away or nothing happens for two minutes, it ends by itself.
//!
//! The pictures of the screens are only in memory, and only while the eyedropper runs.
//! At the end `target` receives `WM_PICKED`: wparam = the number `start` gave, lparam = 0xRRGGBB or one
//! of the two values below.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, TRUE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, SetCapture, VK_ESCAPE, VK_F4};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_PICKED: u32 = WM_APP + 0x91;
/// Cancelled by the user.
pub const CANCELLED: isize = -1;
/// Something else came between: `target` was not brought back to the front.
pub const INTERRUPTED: isize = -2;

/// The tests' windows are invisible, let every click through and never come to the front.
const QUIET: bool = cfg!(test);
/// Pixels across the magnifier (odd: one is in the middle), and the size of each at 100% scaling.
const CELLS: i32 = 15;
const CELL: f32 = 10.0;
/// The least time between two pictures of the magnifier.
const FRAME: Duration = Duration::from_micros(4000);
/// Without any input for this long the screens are given back.
const FORGOTTEN: Duration = Duration::from_secs(120);

/// The number of the eyedropper that runs now, 0 = none.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static LAST: AtomicUsize = AtomicUsize::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

/// Starts the eyedropper for a window. None when one runs already (or cannot be started).
pub fn start(target: HWND) -> Option<usize> {
    begin(target, screens)
}

/// Ends the eyedropper, if one runs, without a colour. It is gone within a tenth of a second.
pub fn cancel() {
    if ACTIVE.load(Ordering::SeqCst) != 0 {
        STOP.store(true, Ordering::SeqCst);
    }
}

fn begin(target: HWND, pictures: impl FnOnce() -> Option<Vec<Shot>> + Send + 'static) -> Option<usize> {
    let token = LAST.fetch_add(1, Ordering::SeqCst) + 1;
    ACTIVE.compare_exchange(0, token, Ordering::SeqCst, Ordering::SeqCst).ok()?;
    STOP.store(false, Ordering::SeqCst);
    let target = target.0 as isize;
    let started = std::thread::Builder::new().name("deck eyedropper".into()).spawn(move || unsafe {
        let target = HWND(target as *mut core::ffi::c_void);
        // Real pixels on every screen, whatever scaling the host asked for. Only for this thread.
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pictures().map_or(CANCELLED, |shots| run(shots, target)))).unwrap_or(INTERRUPTED);
        // Also after a failure in the middle: no window stays behind.
        clear();
        ACTIVE.store(0, Ordering::SeqCst);
        let _ = PostMessageW(target, WM_PICKED, WPARAM(token), LPARAM(end));
    });
    if started.is_err() {
        ACTIVE.store(0, Ordering::SeqCst);
        return None;
    }
    Some(token)
}

/// A picture in memory whose pixels (0x00RRGGBB or premultiplied 0xAARRGGBB) can be read and drawn with GDI.
struct Canvas {
    w: i32,
    h: i32,
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    bits: *mut u32,
}

impl Canvas {
    unsafe fn new(w: i32, h: i32) -> Option<Canvas> {
        if w <= 0 || h <= 0 {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        // Negative height: the first row is the top one.
        let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        match CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !bits.is_null() => Some(Canvas { w, h, dc, bitmap, before: SelectObject(dc, bitmap), bits: bits as *mut u32 }),
            _ => {
                let _ = DeleteDC(dc);
                None
            }
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        // GDI may still hold drawing calls back.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    fn get(&self, x: i32, y: i32) -> Option<u32> {
        ((0..self.w).contains(&x) && (0..self.h).contains(&y)).then(|| unsafe { *self.bits.add((y * self.w + x) as usize) } & 0xFF_FFFF)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap);
            let _ = DeleteDC(self.dc);
        }
    }
}

/// One screen: where it is, and what it showed.
struct Shot {
    x: i32,
    y: i32,
    canvas: Canvas,
}

// Made on the eyedropper's thread (or handed to it once, by a test).
unsafe impl Send for Shot {}

/// The pictures of all screens. None when one of them cannot be had.
fn screens() -> Option<Vec<Shot>> {
    unsafe extern "system" fn each(_: HMONITOR, _: HDC, at: *mut RECT, list: LPARAM) -> BOOL {
        (*(list.0 as *mut Vec<RECT>)).push(*at);
        TRUE
    }
    unsafe {
        let mut places: Vec<RECT> = Vec::new();
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut places as *mut Vec<RECT> as isize));
        let screen = GetDC(None);
        let shots: Vec<Shot> = places
            .iter()
            .map_while(|at| {
                let canvas = Canvas::new(at.right - at.left, at.bottom - at.top)?;
                BitBlt(canvas.dc, 0, 0, canvas.w, canvas.h, screen, at.left, at.top, SRCCOPY | CAPTUREBLT).ok()?;
                Some(Shot { x: at.left, y: at.top, canvas })
            })
            .collect();
        ReleaseDC(None, screen);
        let _ = GdiFlush();
        (!shots.is_empty() && shots.len() == places.len()).then_some(shots)
    }
}

/// The colour of a pixel, in the coordinates of all screens together. None between and beside the screens.
fn pixel(shots: &[Shot], x: i32, y: i32) -> Option<u32> {
    shots.iter().find_map(|s| s.canvas.get(x - s.x, y - s.y))
}

/// What the mouse buttons and keys lead to.
#[derive(Default)]
struct Hand {
    left: bool,
    right: bool,
    /// Set when it is decided, and carried out when no button is held any more: were the covers gone before
    /// the button comes up, the program below would get that half of the click.
    chosen: Option<isize>,
    end: Option<isize>,
}

impl Hand {
    fn button(&mut self, right: bool, down: bool, colour: Option<u32>) {
        *(if right { &mut self.right } else { &mut self.left }) = down;
        if down && right {
            self.chosen = Some(CANCELLED);
        } else if down && self.chosen != Some(CANCELLED) {
            // A new press takes the place of one whose release never came.
            self.chosen = colour.map(|c| c as isize);
        } else if !down && !self.left && !self.right && self.end.is_none() {
            self.end = self.chosen;
        }
    }

    /// At once, whatever is held.
    fn stop(&mut self, how: isize) {
        if self.end.is_none() {
            self.end = Some(how);
        }
    }
}

struct Pick {
    shots: Vec<Shot>,
    covers: Vec<HWND>,
    glass: Option<Glass>,
    hand: Hand,
    at: (i32, i32),
    /// The magnifier has to be drawn anew.
    moved: bool,
    /// The last input.
    input: Instant,
}

thread_local! {
    static PICK: RefCell<Option<Pick>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Pick) -> R) -> Option<R> {
    PICK.with(|cell| cell.try_borrow_mut().ok().and_then(|mut pick| pick.as_mut().map(f)))
}

/// Takes the windows and the pictures away.
unsafe fn clear() {
    let Some(pick) = PICK.with(|cell| cell.try_borrow_mut().ok().and_then(|mut pick| pick.take())) else { return };
    if let Some(glass) = &pick.glass {
        let _ = DestroyWindow(glass.window);
    }
    for cover in &pick.covers {
        let _ = DestroyWindow(*cover);
    }
}

unsafe fn class() -> PCWSTR {
    static ONCE: std::sync::Once = std::sync::Once::new();
    let name = w!("PotatoDeckEyedropper");
    ONCE.call_once(|| {
        RegisterClassW(&WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(wndproc), hInstance: crate::embed::module().into(), lpszClassName: name, ..Default::default() });
    });
    name
}

unsafe fn window(at: RECT, owner: HWND, extra: WINDOW_EX_STYLE) -> Option<HWND> {
    let quiet = if QUIET { WS_EX_TRANSPARENT | WS_EX_NOACTIVATE } else { WS_EX_TOPMOST };
    CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | quiet | extra, class(), w!("PotatoDeck eyedropper"), WS_POPUP, at.left, at.top, at.right - at.left, at.bottom - at.top, owner, None, crate::embed::module(), None).ok()
}

/// Gives a window its picture (and its place), without any painting of its own.
unsafe fn put(window: HWND, canvas: &Canvas, at: POINT, solid: bool) -> bool {
    let size = SIZE { cx: canvas.w, cy: canvas.h };
    let from = POINT::default();
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: if QUIET { 0 } else { 255 }, AlphaFormat: if solid { 0 } else { AC_SRC_ALPHA as u8 }, ..Default::default() };
    UpdateLayeredWindow(window, None, Some(&at), Some(&size), canvas.dc, Some(&from), COLORREF(0), Some(&blend), if solid && !QUIET { ULW_OPAQUE } else { ULW_ALPHA }).is_ok()
}

unsafe fn show(window: HWND) {
    if QUIET {
        let _ = SetWindowPos(window, HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    } else {
        let _ = ShowWindow(window, SW_SHOWNA);
    }
}

/// The whole life of one eyedropper, on its own thread. What `WM_PICKED` carries.
unsafe fn run(shots: Vec<Shot>, target: HWND) -> isize {
    let mut covers: Vec<HWND> = Vec::new();
    for shot in &shots {
        let at = RECT { left: shot.x, top: shot.y, right: shot.x + shot.canvas.w, bottom: shot.y + shot.canvas.h };
        // The first one takes the keyboard for all of them.
        let extra = if covers.is_empty() { WINDOW_EX_STYLE(0) } else { WS_EX_NOACTIVATE };
        let made = window(at, HWND::default(), extra).inspect(|cover| covers.push(*cover));
        // Their pictures are there before they are shown: no flash.
        if !made.is_some_and(|cover| put(cover, &shot.canvas, POINT { x: shot.x, y: shot.y }, true)) {
            for cover in covers {
                let _ = DestroyWindow(cover);
            }
            return CANCELLED;
        }
    }
    let keeper = covers[0];
    let mut mouse = POINT::default();
    let _ = GetCursorPos(&mut mouse);
    let glass = window(RECT { left: mouse.x, top: mouse.y, right: mouse.x + 1, bottom: mouse.y + 1 }, keeper, WS_EX_TRANSPARENT | WS_EX_NOACTIVATE).map(Glass::new);
    PICK.with(|cell| *cell.borrow_mut() = Some(Pick { shots, covers: covers.clone(), glass, hand: Hand::default(), at: (mouse.x, mouse.y), moved: true, input: Instant::now() }));
    with(Pick::draw);
    for cover in &covers {
        show(*cover);
    }
    if !QUIET {
        let _ = SetForegroundWindow(keeper);
    }
    if let Some(glass) = with(|pick| pick.glass.as_ref().map(|g| g.window)).flatten() {
        show(glass);
    }
    let opened = Instant::now();
    let mut front: Option<HWND> = None;
    let mut escape = GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0;
    let mut drawn = Instant::now();
    let mut msg = MSG::default();
    let end = loop {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                with(|pick| pick.hand.stop(INTERRUPTED));
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if STOP.load(Ordering::SeqCst) || !IsWindow(target).as_bool() {
            with(|pick| pick.hand.stop(INTERRUPTED));
        }
        if !QUIET {
            // Another window (or, on the lock screen, none) came to the front.
            let now = GetForegroundWindow();
            match front {
                Some(front) if front != now => {
                    with(|pick| pick.hand.stop(INTERRUPTED));
                }
                None if now == keeper || opened.elapsed() > Duration::from_millis(400) => front = Some(now),
                _ => {}
            }
            // Should the front have been refused, Esc arrives elsewhere: it works all the same.
            let down = GetAsyncKeyState(VK_ESCAPE.0 as i32) < 0;
            if down && !escape && now != keeper {
                with(|pick| pick.hand.stop(CANCELLED));
            }
            escape = down;
        }
        // No answer: the state is gone, there is nothing left to wait for.
        let Some((end, moved, idle)) = with(|pick| (pick.hand.end, pick.moved, pick.input.elapsed())) else { break INTERRUPTED };
        if let Some(end) = end {
            break end;
        }
        if idle > FORGOTTEN {
            break INTERRUPTED;
        }
        let rest = FRAME.saturating_sub(drawn.elapsed());
        if moved && rest.is_zero() {
            drawn = Instant::now();
            with(Pick::draw);
            continue;
        }
        let wait = if moved { rest.as_millis() as u32 + 1 } else { 100 };
        MsgWaitForMultipleObjectsEx(None, wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    };
    // The front goes back while it is still ours to give. After an interruption it belongs to someone else.
    if !QUIET && end != INTERRUPTED {
        let _ = SetForegroundWindow(target);
    }
    end
}

impl Pick {
    fn draw(&mut self) {
        self.moved = false;
        let (x, y) = self.at;
        // The screen the mouse is on: its scaling, and whether there is room for the caption below.
        let on = self.shots.iter().position(|s| s.canvas.get(x - s.x, y - s.y).is_some()).unwrap_or(0);
        let scale = unsafe { GetDpiForWindow(self.covers[on]) }.max(96) as f32 / 96.0;
        let bottom = self.shots[on].y + self.shots[on].canvas.h;
        if let Some(glass) = &mut self.glass {
            let shots = &self.shots;
            unsafe { glass.draw(|dx, dy| pixel(shots, x + dx, y + dy), (x, y), scale, bottom) };
        }
    }
}

/// The magnifier.
struct Glass {
    window: HWND,
    /// Its picture, and the caption's letters (white on black), for the scaling they were made for.
    made: Option<(f32, Canvas, Canvas, HFONT)>,
}

/// Sizes of the magnifier for a scaling, in pixels.
struct Sizes {
    cell: i32,
    ring: i32,
    /// The caption: width, height and distance from the circle.
    text: (i32, i32, i32),
}

impl Sizes {
    fn of(scale: f32) -> Sizes {
        let px = |v: f32| (v * scale).round() as i32;
        Sizes { cell: px(CELL).max(4), ring: px(7.0), text: (px(82.0), px(24.0), px(6.0)) }
    }

    /// The radius of the enlarged picture, and of the whole circle with its ring.
    fn radius(&self) -> (f32, f32) {
        let r = (self.cell * CELLS) as f32 / 2.0;
        (r, r + self.ring as f32)
    }

    /// The whole window: the circle, with room for the caption above and below it.
    fn size(&self) -> (i32, i32) {
        let d = self.cell * CELLS + 2 * self.ring + 2;
        (d.max(self.text.0), d + 2 * (self.text.1 + self.text.2))
    }
}

/// `over` with the part `a` (0..1) of it laid on the premultiplied `under`.
fn lay(under: u32, over: u32, a: f32) -> u32 {
    let a = (a.clamp(0.0, 1.0) * 256.0) as u32;
    let mix = |shift: u32, top: u32| ((under >> shift & 255) * (256 - a) + top * a) >> 8;
    mix(24, 255) << 24 | mix(16, over >> 16 & 255) << 16 | mix(8, over >> 8 & 255) << 8 | mix(0, over & 255)
}

/// Draws the circle of the magnifier into `out` (`w` wide): the pixels around the mouse as squares, the one
/// in the middle framed, and a ring in its colour. `sample` gives the pixel at a distance from the mouse.
fn magnify(out: &mut [u32], w: i32, s: &Sizes, sample: impl Fn(i32, i32) -> Option<u32>) {
    let (inner, outer) = s.radius();
    let h = out.len() as i32 / w;
    let half = CELLS / 2;
    let around: Vec<u32> = (0..CELLS * CELLS).map(|n| sample(n % CELLS - half, n / CELLS - half).unwrap_or(0x20_2020)).collect();
    let middle = around[(half * CELLS + half) as usize];
    // The square in the middle: a black frame around a white one, both outside of the pixel itself.
    let edge = (s.cell / 8).max(1);
    let (left, top) = (w / 2 - (s.cell * CELLS) / 2, h / 2 - (s.cell * CELLS) / 2);
    let (cx, cy) = (left as f32 + inner, top as f32 + inner);
    for y in 0..h {
        for x in 0..w {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let slot = &mut out[(y * w + x) as usize];
            *slot = 0;
            if d >= outer + 0.5 {
                continue;
            }
            // From outside to inside: a dark edge, the ring, a dark edge, the pixels.
            let mut colour = lay(0, 0x101010, outer + 0.5 - d);
            colour = lay(colour, 0xFFFFFF, outer - 1.0 - d);
            colour = lay(colour, middle, outer - 2.5 - d);
            colour = lay(colour, 0x101010, inner + 1.5 - d);
            if d < inner + 0.5 {
                let (px, py) = (x - left, y - top);
                let (i, j) = (px.div_euclid(s.cell).clamp(0, CELLS - 1), py.div_euclid(s.cell).clamp(0, CELLS - 1));
                let mut pixel = around[(j * CELLS + i) as usize];
                // Outside distance from the square in the middle (0 = in it).
                let far = |p: i32| (half * s.cell - p).max(p - (half + 1) * s.cell + 1).max(0);
                match far(px).max(far(py)) {
                    0 => {}
                    n if n <= edge => pixel = 0xFFFFFF,
                    n if n <= 2 * edge => pixel = 0x000000,
                    // Thin lines between the pixels.
                    _ if px.rem_euclid(s.cell) == 0 || py.rem_euclid(s.cell) == 0 => pixel = lay(pixel, 0x808080, 0.35),
                    _ => {}
                }
                colour = lay(colour, pixel & 0xFF_FFFF, inner + 0.5 - d);
            }
            *slot = colour;
        }
    }
}

impl Glass {
    fn new(window: HWND) -> Glass {
        Glass { window, made: None }
    }

    /// Draws it around the mouse at `at`. `bottom`: where the screen ends.
    unsafe fn draw(&mut self, sample: impl Fn(i32, i32) -> Option<u32>, at: (i32, i32), scale: f32, bottom: i32) {
        let s = Sizes::of(scale);
        let (w, h) = s.size();
        if self.made.as_ref().map(|m| m.0) != Some(scale) {
            self.forget();
            let (Some(canvas), Some(letters)) = (Canvas::new(w, h), Canvas::new(s.text.0, s.text.1)) else { return };
            let font = CreateFontW(-(14.0 * scale).round() as i32, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32, CLIP_DEFAULT_PRECIS.0 as u32, ANTIALIASED_QUALITY.0 as u32, FF_DONTCARE.0 as u32, w!("Segoe UI"));
            SelectObject(letters.dc, font);
            SetTextColor(letters.dc, COLORREF(0xFF_FFFF));
            SetBkMode(letters.dc, TRANSPARENT);
            self.made = Some((scale, canvas, letters, font));
        }
        let Some((_, canvas, letters, _)) = &mut self.made else { return };
        magnify(canvas.pixels(), w, &s, &sample);
        // The caption: the colour's code on a dark plate.
        let text = sample(0, 0).map_or("-".to_string(), |c| format!("#{c:06X}"));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        letters.pixels().fill(0);
        let (tw, th, _) = s.text;
        let mut place = RECT { left: 0, top: 0, right: tw, bottom: th };
        DrawTextW(letters.dc, &mut wide, &mut place, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
        let below = at.1 + h / 2 <= bottom;
        let (left, top) = ((w - tw) / 2, if below { h - th } else { 0 });
        let shape = letters.pixels();
        let out = canvas.pixels();
        let r = th as f32 / 2.0;
        for y in 0..th {
            for x in 0..tw {
                // Round ends.
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = ((fx - fx.clamp(r, tw as f32 - r)).powi(2) + (fy - r).powi(2)).sqrt();
                let slot = &mut out[((top + y) * w + left + x) as usize];
                *slot = lay(*slot, 0x6A6A6A, r + 0.5 - d);
                *slot = lay(*slot, 0x181818, r - 0.5 - d);
                let ink = (shape[(y * tw + x) as usize] >> 8 & 255) as f32 / 255.0;
                *slot = lay(*slot, 0xFFFFFF, ink);
            }
        }
        // The square in the middle of the picture is over the mouse.
        put(self.window, canvas, POINT { x: at.0 - w / 2, y: at.1 - h / 2 }, false);
    }

    fn forget(&mut self) {
        if let Some((_, canvas, letters, font)) = self.made.take() {
            // The pictures first: a font that is in use cannot be deleted.
            drop((canvas, letters));
            unsafe {
                let _ = DeleteObject(font);
            }
        }
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        self.forget();
    }
}

unsafe extern "system" fn wndproc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // A failure ends the eyedropper, never the host.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cover_proc(window, msg, wparam, lparam))) {
        Ok(result) => result,
        Err(_) => {
            STOP.store(true, Ordering::SeqCst);
            DefWindowProcW(window, msg, wparam, lparam)
        }
    }
}

unsafe fn cover_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP => {
            with(|pick| {
                // Places in a cover are counted from its screen's corner.
                let Some(shot) = pick.covers.iter().position(|c| *c == window).map(|n| &pick.shots[n]) else { return };
                let at = (shot.x + (lparam.0 & 0xFFFF) as i16 as i32, shot.y + (lparam.0 >> 16 & 0xFFFF) as i16 as i32);
                pick.moved |= at != pick.at;
                pick.at = at;
                pick.input = Instant::now();
                if msg != WM_MOUSEMOVE {
                    let right = matches!(msg, WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP);
                    let down = !matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP);
                    let colour = pixel(&pick.shots, at.0, at.1);
                    pick.hand.button(right, down, colour);
                }
            });
            // A held button belongs to the cover: its release arrives also over a window that came on top.
            if !QUIET && msg != WM_MOUSEMOVE {
                if with(|pick| pick.hand.left || pick.hand.right) == Some(true) {
                    SetCapture(window);
                } else {
                    let _ = ReleaseCapture();
                }
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // Esc, or Alt+F4. (Bit 30: the key was down already.)
            if lparam.0 >> 30 & 1 == 0 && (wparam.0 == VK_ESCAPE.0 as usize || (msg == WM_SYSKEYDOWN && wparam.0 == VK_F4.0 as usize)) {
                with(|pick| pick.hand.stop(CANCELLED));
            }
        }
        WM_ACTIVATE if wparam.0 & 0xFFFF == 0 => {
            with(|pick| {
                if !pick.covers.iter().any(|c| c.0 as isize == lparam.0) {
                    pick.hand.stop(INTERRUPTED);
                }
            });
        }
        // The pictures no longer fit the screens, the session ends, or someone takes a cover away.
        WM_DISPLAYCHANGE | WM_CLOSE | WM_ENDSESSION | WM_DESTROY => {
            with(|pick| pick.hand.stop(INTERRUPTED));
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // The magnifier stands for the cursor.
        WM_SETCURSOR => {
            if !QUIET {
                SetCursor(None);
            }
            return LRESULT(1);
        }
        // Everything else the mouse and the keyboard do ends here. The windows keep their size whatever the scaling.
        WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK | WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK | WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_CONTEXTMENU | WM_KEYUP | WM_SYSKEYUP | WM_SYSCOMMAND | WM_DPICHANGED => {}
        _ => return DefWindowProcW(window, msg, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two screens beside each other, the left one with negative places. Every pixel has a colour of its own.
    fn colour_at(x: i32, y: i32) -> u32 {
        ((x + 300) as u32 & 0xFFF) << 12 | (y as u32 & 0xFFF)
    }

    fn fake() -> Option<Vec<Shot>> {
        [(-300, 20, 300, 200), (0, 0, 400, 260)]
            .iter()
            .map(|(x, y, w, h)| {
                let mut canvas = unsafe { Canvas::new(*w, *h) }?;
                for (n, p) in canvas.pixels().iter_mut().enumerate() {
                    // What a screen leaves in the fourth byte does not matter.
                    *p = 0xAB00_0000 | colour_at(x + n as i32 % w, y + n as i32 / w);
                }
                Some(Shot { x: *x, y: *y, canvas })
            })
            .collect()
    }

    #[test]
    fn a_pixel_is_read_exactly_on_every_screen() {
        let shots = fake().unwrap();
        for (x, y) in [(-300, 20), (-1, 219), (0, 0), (399, 259), (-1, 20), (123, 45)] {
            assert_eq!(pixel(&shots, x, y), Some(colour_at(x, y)), "{x},{y}");
        }
        for (x, y) in [(-301, 20), (-1, 19), (-1, 220), (400, 0), (0, 260)] {
            assert_eq!(pixel(&shots, x, y), None, "{x},{y}");
        }
    }

    #[test]
    fn the_magnifier_shows_each_pixel_and_the_middle_one_unchanged() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let s = Sizes::of(scale);
            let (w, h) = s.size();
            let mut out = vec![0u32; (w * h) as usize];
            magnify(&mut out, w, &s, |x, y| Some(((x + 8) * 16) as u32 * 0x10000 + ((y + 8) * 16) as u32));
            let left = w / 2 - s.cell * CELLS / 2;
            let top = h / 2 - s.cell * CELLS / 2;
            for (i, j) in [(7, 7), (4, 7), (7, 10), (3, 4), (11, 9)] {
                let at = (top + j * s.cell + s.cell / 2) * w + left + i * s.cell + s.cell / 2;
                assert_eq!(out[at as usize], 0xFF00_0000 | (((i + 1) * 16) as u32 * 0x10000 + ((j + 1) * 16) as u32), "{scale} {i} {j}");
            }
            // The mouse is on the pixel in the middle, also when the sizes do not divide evenly.
            assert!((left + 7 * s.cell..left + 8 * s.cell).contains(&(w / 2)) && (top + 7 * s.cell..top + 8 * s.cell).contains(&(h / 2)), "{scale}");
            assert_eq!(out[0], 0);
        }
    }

    #[test]
    fn a_click_counts_when_the_button_is_up_again() {
        let mut hand = Hand::default();
        hand.button(false, true, Some(0x112233));
        assert_eq!(hand.end, None);
        hand.button(false, false, Some(0x999999));
        assert_eq!(hand.end, Some(0x112233));
        // The right button cancels, also in the middle of a left click, and waits for both.
        let mut hand = Hand::default();
        hand.button(false, true, Some(1));
        hand.button(true, true, Some(1));
        hand.button(false, false, Some(1));
        assert_eq!(hand.end, None);
        hand.button(true, false, Some(1));
        assert_eq!(hand.end, Some(CANCELLED));
        // A release that never came: the next click counts, not the lost one. A lost right one still cancels.
        let mut hand = Hand::default();
        hand.button(false, true, Some(1));
        hand.button(false, true, Some(2));
        hand.button(false, false, Some(3));
        assert_eq!(hand.end, Some(2));
        let mut hand = Hand::default();
        hand.button(true, true, Some(1));
        hand.button(false, true, Some(2));
        hand.button(true, false, Some(2));
        hand.button(false, false, Some(2));
        assert_eq!(hand.end, Some(CANCELLED));
        // A button that was down before the covers came: its release is not a click.
        let mut hand = Hand::default();
        hand.button(false, false, Some(5));
        assert_eq!(hand.end, None);
    }

    fn at(x: i32, y: i32) -> LPARAM {
        LPARAM(((y as isize & 0xFFFF) << 16) | (x as isize & 0xFFFF))
    }

    /// The windows of the eyedropper that are there now, the covers in their order.
    unsafe fn covers() -> Vec<HWND> {
        let mut all = Vec::new();
        let mut last = HWND::default();
        while let Ok(next) = FindWindowExW(None, last, w!("PotatoDeckEyedropper"), None) {
            let mut owner = 0;
            GetWindowThreadProcessId(next, Some(&mut owner));
            if owner == std::process::id() {
                all.push(next);
            }
            last = next;
        }
        all
    }

    unsafe fn cover_at(x: i32) -> HWND {
        let since = Instant::now();
        loop {
            for window in covers() {
                let mut rc = RECT::default();
                let _ = GetWindowRect(window, &mut rc);
                if rc.left == x && rc.right - rc.left >= 300 && IsWindowVisible(window).as_bool() {
                    return window;
                }
            }
            assert!(since.elapsed() < Duration::from_secs(5), "no cover at {x}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for the answer: the colour, once no window is left.
    unsafe fn answer(target: HWND, token: usize) -> isize {
        let since = Instant::now();
        let mut msg = MSG::default();
        loop {
            if PeekMessageW(&mut msg, target, WM_PICKED, WM_PICKED, PM_REMOVE).as_bool() {
                assert_eq!(msg.wParam.0, token);
                assert!(covers().is_empty(), "a window stayed behind");
                assert_eq!(ACTIVE.load(Ordering::SeqCst), 0);
                return msg.lParam.0;
            }
            assert!(since.elapsed() < Duration::from_secs(5), "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The whole of it with pictures of no screen and windows nobody sees or can click.
    #[test]
    fn from_start_to_end() {
        unsafe {
            let target = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("target"), WS_POPUP, 0, 0, 1, 1, None, None, None, None).unwrap();
            let post = |window: HWND, msg: u32, w: usize, l: LPARAM| PostMessageW(window, msg, WPARAM(w), l).unwrap();
            // A left click on the second screen, then one on the first, whose places are negative.
            for (screen, x, y) in [(0, 77, 33), (-300, 250, 11)] {
                let token = begin(target, fake).unwrap();
                assert_eq!(begin(target, fake), None, "only one at a time");
                let cover = cover_at(screen);
                post(cover, WM_MOUSEMOVE, 0, at(5, 5));
                post(cover, WM_MOUSEMOVE, 0, at(x, y));
                post(cover, WM_LBUTTONDOWN, 1, at(x, y));
                std::thread::sleep(Duration::from_millis(60));
                assert!(IsWindow(cover).as_bool(), "gone before the button was up");
                post(cover, WM_LBUTTONUP, 0, at(x + 3, y));
                let top = if screen == 0 { 0 } else { 20 };
                assert_eq!(answer(target, token), colour_at(screen + x, top + y) as isize);
            }
            // All the ways to end it without a colour.
            type Way = fn(HWND);
            let ways: [(&str, isize, Way); 7] = [
                ("esc", CANCELLED, |c| PostMessageW(c, WM_KEYDOWN, WPARAM(27), LPARAM(1)).unwrap()),
                ("right click", CANCELLED, |c| {
                    PostMessageW(c, WM_RBUTTONDOWN, WPARAM(2), LPARAM(0)).unwrap();
                    PostMessageW(c, WM_RBUTTONUP, WPARAM(0), LPARAM(0)).unwrap()
                }),
                ("another window in front", INTERRUPTED, |c| PostMessageW(c, WM_ACTIVATE, WPARAM(0), LPARAM(0)).unwrap()),
                ("screens changed", INTERRUPTED, |c| PostMessageW(c, WM_DISPLAYCHANGE, WPARAM(32), LPARAM(0)).unwrap()),
                ("closed", INTERRUPTED, |c| PostMessageW(c, WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap()),
                ("cancelled", INTERRUPTED, |_| cancel()),
                ("another window in front while the button is held", INTERRUPTED, |c| {
                    PostMessageW(c, WM_LBUTTONDOWN, WPARAM(1), LPARAM(0)).unwrap();
                    PostMessageW(c, WM_ACTIVATE, WPARAM(0), LPARAM(0)).unwrap()
                }),
            ];
            for (name, end, way) in ways {
                let token = begin(target, fake).unwrap();
                way(cover_at(0));
                // Which of the two is the first cover does not matter for these messages.
                assert_eq!(answer(target, token), end, "{name}");
            }
            // No pictures, no windows.
            let token = begin(target, || None).unwrap();
            assert_eq!(answer(target, token), CANCELLED);
            let token = begin(target, || panic!("asked for by the test")).unwrap();
            assert_eq!(answer(target, token), INTERRUPTED);
            // The window that asked goes away: so do the covers, without a word.
            begin(target, fake).unwrap();
            cover_at(0);
            DestroyWindow(target).unwrap();
            let since = Instant::now();
            while !covers().is_empty() || ACTIVE.load(Ordering::SeqCst) != 0 {
                assert!(since.elapsed() < Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Run by hand with PICKER_OUT=<file>: the magnifier over a made-up picture, and the time one takes.
    #[test]
    #[ignore]
    fn a_picture_of_the_magnifier() {
        let Ok(path) = std::env::var("PICKER_OUT") else { return };
        unsafe {
            let window = window(RECT { left: 0, top: 0, right: 1, bottom: 1 }, HWND::default(), WINDOW_EX_STYLE(0)).unwrap();
            for scale in [1.0f32, 1.5, 2.0] {
                let mut glass = Glass::new(window);
                let sample = |x: i32, y: i32| if y < -5 { None } else { Some(if (x - y).rem_euclid(9) < 3 { 0x3FA7D6 } else if x > 2 { 0xF2F2F2 } else { 0x2B2D31 }) };
                glass.draw(sample, (0, 0), scale, 10_000);
                let since = Instant::now();
                for n in 0..200 {
                    glass.draw(sample, (n, 0), scale, 10_000);
                }
                println!("{scale}: {:.2} ms", since.elapsed().as_secs_f64() * 1000.0 / 200.0);
                let (_, canvas, _, _) = glass.made.as_mut().unwrap();
                let (w, h) = (canvas.w, canvas.h);
                let mut file = b"BM".to_vec();
                file.extend(((54 + w * h * 4) as u32).to_le_bytes());
                file.extend([0; 4]);
                file.extend(54u32.to_le_bytes());
                for v in [40, w, -h, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
                    file.extend(v.to_le_bytes());
                }
                // On a grey ground, so the edges can be judged.
                for p in canvas.pixels().iter() {
                    let a = 255 - (p >> 24);
                    let over = |s: u32| ((p >> s & 255) + 0x70 * a / 255).min(255);
                    file.extend((over(16) << 16 | over(8) << 8 | over(0)).to_le_bytes());
                }
                std::fs::write(format!("{path}_{scale}.bmp"), file).unwrap();
            }
            DestroyWindow(window).unwrap();
        }
    }
}
