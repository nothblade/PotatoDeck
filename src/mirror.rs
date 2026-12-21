#![allow(dead_code)] // No longer called: reading the original's menus flashed them on screen. Kept for reference.
//! Things the Remote API cannot do, done by the running Voicemeeter window itself.
//!
//! Voicemeeter has context menus (the strip menu on a strip's caption, the pan-mode menu on a virtual
//! input's panner) and a device-selection dialog that the Remote API has no parameter for. For these,
//! PotatoDeck passes the same click, at the same place, to the Voicemeeter window:
//!  * a context menu: Voicemeeter opens its menu (which also tells it which strip is meant), the entries
//!    are read from it, the menu is closed again, the same menu is shown here under the mouse, and the
//!    chosen entry is sent to Voicemeeter as the menu command it stands for;
//!  * the device dialog: Voicemeeter opens its own dialog, which is then moved beside this window.
//! Both work while the Voicemeeter window is minimized. Checked on Voicemeeter Potato 3.1.3.0 and only
//! done when exactly that version is running, because the click positions are those of its window.

use std::time::{Duration, Instant};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::*;

/// MN_GETHMENU: asks a popup-menu window for its menu handle.
const MN_GETHMENU: u32 = 0x01E1;

unsafe fn post_click(target: HWND, x: i32, y: i32, right: bool) {
    let at = LPARAM(((y << 16) | (x & 0xFFFF)) as isize);
    let _ = PostMessageW(target, WM_MOUSEMOVE, WPARAM(0), at);
    let (down, up, key) = if right { (WM_RBUTTONDOWN, WM_RBUTTONUP, 2) } else { (WM_LBUTTONDOWN, WM_LBUTTONUP, 1) };
    let _ = PostMessageW(target, down, WPARAM(key), at);
    let _ = PostMessageW(target, up, WPARAM(0), at);
}

/// A visible top-level window of `class` that belongs to the thread of `target`.
unsafe fn thread_window(target: HWND, class: PCWSTR) -> Option<HWND> {
    let thread = GetWindowThreadProcessId(target, None);
    let mut after = HWND::default();
    loop {
        let found = FindWindowExW(None, after, class, PCWSTR::null()).ok().filter(|h| !h.0.is_null())?;
        if GetWindowThreadProcessId(found, None) == thread && IsWindowVisible(found).as_bool() {
            return Some(found);
        }
        after = found;
    }
}

/// Polls `look` every 10 ms until it gives something or `limit` has passed.
unsafe fn wait_for<T>(limit: Duration, mut look: impl FnMut() -> Option<T>) -> Option<T> {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return Some(found);
        }
        if start.elapsed() > limit {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

unsafe fn allow_foreground(target: HWND) {
    let mut pid = 0;
    GetWindowThreadProcessId(target, Some(&mut pid));
    let _ = AllowSetForegroundWindow(pid);
}

/// One entry of a menu read from Voicemeeter.
pub struct Item {
    /// The menu command number (0 or u32::MAX for separators and submenus).
    pub id: u32,
    /// MF_* flags: MF_CHECKED, MF_GRAYED, MF_DISABLED, MF_SEPARATOR, MF_POPUP.
    pub state: u32,
    pub text: String,
}

impl Item {
    pub fn checked(&self) -> bool {
        self.state & MF_CHECKED.0 != 0
    }

    /// An entry that can be chosen and passed on as a command.
    pub fn usable(&self) -> bool {
        self.state & (MF_GRAYED.0 | MF_DISABLED.0 | MF_POPUP.0 | MF_SEPARATOR.0) == 0 && self.id != 0 && self.id != u32::MAX
    }
}

unsafe fn read_items(menu: HMENU, deep: bool, out: &mut Vec<Item>) {
    for pos in 0..GetMenuItemCount(menu).max(0) {
        let mut buf = [0u16; 256];
        let len = GetMenuStringW(menu, pos as u32, Some(&mut buf), MF_BYPOSITION).max(0) as usize;
        let mut state = GetMenuState(menu, pos as u32, MF_BYPOSITION);
        let sub = GetSubMenu(menu, pos);
        if !sub.0.is_null() {
            // For a submenu the upper byte holds its length, not flags.
            state = (state & 0xFF) | MF_POPUP.0;
        }
        out.push(Item { id: GetMenuItemID(menu, pos), state, text: String::from_utf16_lossy(&buf[..len]) });
        if deep && !sub.0.is_null() {
            read_items(sub, deep, out);
        }
    }
}

/// Has Voicemeeter open the menu it shows for a click at (x, y) of its window, reads the entries and
/// closes it again at once. `deep`: the entries of submenus follow their parent in the list.
/// Also returns where Voicemeeter put the menu relative to the click (0, 0 while it is minimized).
/// `None` when no menu opened.
pub unsafe fn peek_menu(target: HWND, x: i32, y: i32, right: bool, deep: bool) -> Option<(Vec<Item>, (i32, i32))> {
    let popup_class = w!("#32768");
    // A menu still open in Voicemeeter (from its own window) would be read by mistake: leave it alone.
    if thread_window(target, popup_class).is_some() {
        return None;
    }
    post_click(target, x, y, right);
    let popup = wait_for(Duration::from_millis(600), || thread_window(target, popup_class))?;
    let mut handle = 0usize;
    SendMessageTimeoutW(popup, MN_GETHMENU, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 300, Some(&mut handle));
    let mut items = Vec::new();
    if handle != 0 {
        read_items(HMENU(handle as *mut core::ffi::c_void), deep, &mut items);
    }
    let mut offset = (0, 0);
    let mut rect = RECT::default();
    if !IsIconic(target).as_bool() && GetWindowRect(popup, &mut rect).is_ok() {
        let mut at = POINT { x, y };
        let _ = ClientToScreen(target, &mut at);
        offset = (rect.left - at.x, rect.top - at.y);
    }
    // Close Voicemeeter's own menu; it keeps the strip a right-click was on.
    let _ = PostMessageW(target, WM_CANCELMODE, WPARAM(0), LPARAM(0));
    wait_for(Duration::from_millis(500), || thread_window(target, popup_class).is_none().then_some(()));
    (!items.is_empty()).then_some((items, offset))
}

/// Shows here the context menu Voicemeeter opens for a right-click at (x, y) of its window, and passes
/// the choice on. `owner` is this program's window; (x, y) is the same point in both windows.
/// Returns false when Voicemeeter opened no menu there.
pub unsafe fn context_menu(owner: HWND, target: HWND, x: i32, y: i32) -> bool {
    let Some((items, offset)) = peek_menu(target, x, y, true, false) else { return false };
    let Ok(copy) = CreatePopupMenu() else { return true };
    for item in &items {
        if item.state & MF_SEPARATOR.0 != 0 && item.text.is_empty() {
            let _ = AppendMenuW(copy, MF_SEPARATOR, 0, PCWSTR::null());
            continue;
        }
        let mut flags = MF_STRING;
        // A submenu or an entry without a command number cannot be passed on.
        if !item.usable() {
            flags |= MF_GRAYED;
        }
        if item.checked() {
            flags |= MF_CHECKED;
        }
        let _ = AppendMenuW(copy, flags, item.id as usize, &HSTRING::from(item.text.as_str()));
    }
    let mut at = POINT { x, y };
    let _ = ClientToScreen(owner, &mut at);
    let picked = TrackPopupMenu(copy, TPM_RETURNCMD | TPM_NONOTIFY, at.x + offset.0, at.y + offset.1, 0, owner, None).0;
    let _ = DestroyMenu(copy);
    if picked > 0 {
        // Some entries open a file dialog of Voicemeeter: let it come to the front.
        allow_foreground(target);
        let _ = PostMessageW(target, WM_COMMAND, WPARAM(picked as usize), LPARAM(0));
    }
    true
}

/// Opens Voicemeeter's own device-selection dialog by clicking its device button at (x, y), and moves
/// the dialog to (at_x, at_y) of this window, where the original shows it over its own window.
/// Returns false when no dialog appeared.
pub unsafe fn device_dialog(owner: HWND, target: HWND, x: i32, y: i32, at_x: i32, at_y: i32) -> bool {
    let dialog_class = w!("#32770");
    if thread_window(target, dialog_class).is_some() {
        // One of Voicemeeter's dialogs is open already: a click on its main window would do nothing.
        return false;
    }
    allow_foreground(target);
    post_click(target, x, y, false);
    let Some(dialog) = wait_for(Duration::from_millis(1000), || thread_window(target, dialog_class)) else { return false };
    let mut at = POINT { x: at_x, y: at_y };
    let _ = ClientToScreen(owner, &mut at);
    let _ = SetWindowPos(dialog, None, at.x.max(0), at.y.max(0), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    let _ = SetForegroundWindow(dialog);
    true
}
