//! The small box the original opens when a fader is right-clicked: the value is shown selected,
//! Enter applies what was typed, Esc (or clicking elsewhere) cancels.
//!
//! Use: `valedit::open(owner, screen_x, screen_y, "-10.0", tag)`; the owner window then receives
//! `WM_VALEDIT` and calls `valedit::finish(wparam, lparam)`, which returns `Some((tag, text))` when the
//! box was confirmed; `valedit::number` reads the text as a number. The owner also answers `WM_CTLCOLOREDIT` with `valedit::colors`.

use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, ScreenToClient, SetBkColor, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, FF_DONTCARE, FW_NORMAL, HBRUSH, HDC, HFONT, HGDIOBJ,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Posted to the owner window: wparam 1 = confirmed, 0 = cancelled; lparam = the box it comes from.
pub const WM_VALEDIT: u32 = WM_APP + 0x51;
// Size, sunken frame, grey field and left-aligned text as measured on the original's box.
pub const WIDTH: i32 = 60;
pub const HEIGHT: i32 = 34;
/// The wider box for a strip's or a bus's name.
pub const LABEL_WIDTH: i32 = 164;
const FIELD: u32 = 0x00E8E8E8;
/// EM_SETSEL (lives in the Controls feature of the windows crate, which this project does not enable).
const EM_SETSEL: u32 = 0x00B1;

static EDIT: AtomicIsize = AtomicIsize::new(0);
static OWNER: AtomicIsize = AtomicIsize::new(0);
static OLD_PROC: AtomicIsize = AtomicIsize::new(0);
static TAG: AtomicUsize = AtomicUsize::new(0);
static FONT: AtomicIsize = AtomicIsize::new(0);
static BRUSH: AtomicIsize = AtomicIsize::new(0);

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}

/// Opens the box at a screen position. `tag` comes back from `finish` (what is being edited).
pub unsafe fn open(owner: HWND, x: i32, y: i32, width: i32, value: &str, tag: usize) {
    close();
    // Inside a host the box is a child of the deck: a popup would belong to the host's window, which
    // would then be asked for the box's colours and change its active state.
    let (ex, style, x, y) = if crate::embed::on() {
        let mut at = POINT { x, y };
        let _ = ScreenToClient(owner, &mut at);
        (WS_EX_CLIENTEDGE, WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32), at.x, at.y)
    } else {
        (WS_EX_TOOLWINDOW | WS_EX_CLIENTEDGE, WS_POPUP | WINDOW_STYLE(ES_AUTOHSCROLL as u32), x, y)
    };
    let Ok(edit) = CreateWindowExW(ex, w!("EDIT"), &HSTRING::from(value), style, x, y, width, HEIGHT, owner, None, None, None) else {
        return;
    };
    if FONT.load(Ordering::Relaxed) == 0 {
        let font = CreateFontW(22, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32, CLIP_DEFAULT_PRECIS.0 as u32, CLEARTYPE_QUALITY.0 as u32, FF_DONTCARE.0 as u32, w!("Arial"));
        FONT.store(font.0 as isize, Ordering::Relaxed);
    }
    SendMessageW(edit, WM_SETFONT, WPARAM(FONT.load(Ordering::Relaxed) as usize), LPARAM(1));
    TAG.store(tag, Ordering::Relaxed);
    OWNER.store(owner.0 as isize, Ordering::Relaxed);
    OLD_PROC.store(SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize), Ordering::Relaxed);
    EDIT.store(edit.0 as isize, Ordering::Relaxed);
    let _ = ShowWindow(edit, SW_SHOW);
    let _ = SetFocus(edit);
    // Select everything, so typing replaces the old value.
    SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
}

/// Answer to WM_CTLCOLOREDIT (wparam = the device context, lparam = the control): the grey field of the
/// original's box. `None` when the control is not this box.
pub unsafe fn colors(wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if lparam.0 == 0 || lparam.0 != EDIT.load(Ordering::Relaxed) {
        return None;
    }
    if BRUSH.load(Ordering::Relaxed) == 0 {
        BRUSH.store(CreateSolidBrush(COLORREF(FIELD)).0 as isize, Ordering::Relaxed);
    }
    let dc = HDC(wparam.0 as *mut core::ffi::c_void);
    SetBkColor(dc, COLORREF(FIELD));
    SetTextColor(dc, COLORREF(0));
    Some(LRESULT(BRUSH.load(Ordering::Relaxed)))
}

/// Closes the box without applying anything.
pub unsafe fn close() {
    let edit = EDIT.swap(0, Ordering::Relaxed);
    if edit != 0 {
        let _ = DestroyWindow(hwnd(edit));
    }
}

/// Handles `WM_VALEDIT`. `from` (its lparam) is the box that posted it: a message left over from a box
/// that is already gone is ignored, so it cannot close a box opened since.
/// Returns the tag and the typed text when `confirmed` is 1.
pub unsafe fn finish(confirmed: usize, from: isize) -> Option<(usize, String)> {
    if from == 0 || EDIT.compare_exchange(from, 0, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return None;
    }
    let edit = hwnd(from);
    let mut buf = [0u16; 64];
    let len = GetWindowTextW(edit, &mut buf).max(0) as usize;
    let text = String::from_utf16_lossy(&buf[..len]);
    let _ = DestroyWindow(edit);
    (confirmed == 1).then(|| (TAG.load(Ordering::Relaxed), text.trim().to_string()))
}

/// The typed text as a number: a comma is a decimal point, and "dB" may follow.
pub fn number(text: &str) -> Option<f32> {
    let cleaned = text.trim().replace(',', ".").to_lowercase().replace("db", "");
    cleaned.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

/// Frees the font and brush (at program end).
pub unsafe fn cleanup() {
    close();
    let font = FONT.swap(0, Ordering::Relaxed);
    if font != 0 {
        let _ = DeleteObject(HGDIOBJ::from(HFONT(font as *mut core::ffi::c_void)));
    }
    let brush = BRUSH.swap(0, Ordering::Relaxed);
    if brush != 0 {
        let _ = DeleteObject(HGDIOBJ::from(HBRUSH(brush as *mut core::ffi::c_void)));
    }
}

unsafe extern "system" fn edit_proc(edit: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::embed::guard("the value box", || DefWindowProcW(edit, msg, wparam, lparam), || box_proc(edit, msg, wparam, lparam))
}

unsafe fn box_proc(edit: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let owner = hwnd(OWNER.load(Ordering::Relaxed));
    let me = LPARAM(edit.0 as isize);
    match msg {
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => {
            let _ = PostMessageW(owner, WM_VALEDIT, WPARAM(1), me);
            return LRESULT(0);
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            let _ = PostMessageW(owner, WM_VALEDIT, WPARAM(0), me);
            return LRESULT(0);
        }
        // Enter and Esc would only beep in a single-line edit.
        WM_CHAR if wparam.0 == 13 || wparam.0 == 27 => return LRESULT(0),
        WM_KILLFOCUS => {
            let _ = PostMessageW(owner, WM_VALEDIT, WPARAM(0), me);
        }
        _ => {}
    }
    let old: WNDPROC = std::mem::transmute(OLD_PROC.load(Ordering::Relaxed));
    CallWindowProcW(old, edit, msg, wparam, lparam)
}
