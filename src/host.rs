//! What only the original can do, done by the original (embedded edition only).
//!
//! Inside the mixer the deck covers the mixer's own window. For its context menus and its main menu the
//! deck passes the click on, at the same place in the original's 1645x770 units (the original never
//! scales its drawing or its click areas, whatever size the window has). The original then opens its own
//! menu, with its own ticks and all of its entries working.
//!
//! The original would put that menu at its own unscaled place. So its import of `TrackPopupMenu` is
//! pointed at `track` below: a menu that was asked for from here opens where the user clicked on the
//! deck, and the main menu gets PotatoDeck's own two entries. Every other menu of the original (its tray
//! icon's, for one) passes through untouched. No code of the original is changed, only that one entry of
//! the program's import table; it is put back when the deck leaves. The DLL is never unloaded, so a call
//! already under way always returns to code that exists.

use std::ffi::{c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::vm::Vm;

/// Posted to the deck after an entry of the original's main menu was chosen: wparam = its command number.
pub const WM_PICKED: u32 = WM_APP + 0x52;
/// The deck's timer that looks whether a menu asked for has opened.
pub const WAIT_TIMER: usize = 2;
/// How long the original has to open a menu, and how often it is looked at after that. The deck's own
/// menu comes when the original answered at once two times running: then it has handled the click.
const WAIT: Duration = Duration::from_millis(850);
const LOOK: Duration = Duration::from_millis(100);
const PROMPT: u32 = 15;

/// PotatoDeck's own entries in the original's main menu (its own numbers stay under 8000).
pub const PICK_SETTINGS: usize = 0xDEC1;
pub const PICK_CLOSE: usize = 0xDEC2;

type Track = unsafe extern "system" fn(HMENU, u32, i32, i32, i32, HWND, *const RECT) -> i32;

/// The import table entry that was changed (0: none), and what it held.
static SLOT: AtomicUsize = AtomicUsize::new(0);
static REAL: AtomicUsize = AtomicUsize::new(0);

/// Which menu of the original is asked for.
#[derive(Clone, Copy, PartialEq)]
pub enum Asked {
    /// The main menu, which gets PotatoDeck's own entries.
    Main,
    /// The menu of a strip or of its sample rate.
    Strip,
    Other,
}

/// A menu asked for from the deck: where on the screen it shall open. It stays until the original opens
/// a menu, or has shown that it does not.
struct Wish {
    at: POINT,
    what: Asked,
    /// How often in a row the original answered at once.
    answered: u32,
}
static WISH: Mutex<Option<Wish>> = Mutex::new(None);

/// The interface is locked ("Lock Graphic User Interface"), as far as it is known here: from the tick in
/// the original's main menu, and from what was sent by the deck's own.
static LOCKED: AtomicBool = AtomicBool::new(false);

pub fn locked() -> bool {
    LOCKED.load(Ordering::Relaxed)
}

pub fn set_locked(on: bool) {
    LOCKED.store(on, Ordering::Relaxed);
}

/// The original's window, when clicks can be passed to it and its menus can be placed.
pub unsafe fn ready(vm: Option<&Vm>) -> Option<HWND> {
    if !crate::embed::on() {
        return None;
    }
    let target = crate::menu::original(vm)?;
    install().then_some(target)
}

/// Presses and releases a mouse button in the original's window, at a place in its own units.
pub unsafe fn click(target: HWND, right: bool, x: i32, y: i32) {
    let at = LPARAM(((y << 16) | (x & 0xFFFF)) as isize);
    let (down, up, key) = if right { (WM_RBUTTONDOWN, WM_RBUTTONUP, 2) } else { (WM_LBUTTONDOWN, WM_LBUTTONUP, 1) };
    let _ = PostMessageW(target, WM_MOUSEMOVE, WPARAM(0), at);
    let _ = PostMessageW(target, down, WPARAM(key), at);
    let _ = PostMessageW(target, up, WPARAM(0), at);
}

/// Has the original open the menu it shows for a click at (x, y) of its window, at the screen position
/// `at`.
pub unsafe fn open_menu(deck: HWND, target: HWND, right: bool, x: i32, y: i32, at: POINT, what: Asked) {
    {
        let mut wish = WISH.lock().unwrap_or_else(|e| e.into_inner());
        // The original is busy and has the last click still before it: a second one would close that menu.
        if wish.is_some() {
            return;
        }
        *wish = Some(Wish { at, what, answered: 0 });
    }
    SetTimer(deck, WAIT_TIMER, WAIT.as_millis() as u32, None);
    click(target, right, x, y);
}

/// The time to wait for a menu is over. The menu that did not open, and where it was to be: the deck
/// then shows something of its own. A click cannot be taken back, so while the original is busy with
/// something else its menu may still come: then the deck looks again a little later.
pub unsafe fn missed(deck: HWND, target: HWND) -> Option<(Asked, POINT)> {
    let _ = KillTimer(deck, WAIT_TIMER);
    if WISH.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
        return None;
    }
    // Not under the lock: the original may be opening its menu just now.
    let prompt = SendMessageTimeoutW(target, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, PROMPT, None).0 != 0;
    let mut slot = WISH.lock().unwrap_or_else(|e| e.into_inner());
    let wish = slot.as_mut()?;
    wish.answered = if prompt { wish.answered + 1 } else { 0 };
    if wish.answered < 2 && IsWindow(target).as_bool() {
        SetTimer(deck, WAIT_TIMER, LOOK.as_millis() as u32, None);
        return None;
    }
    slot.take().map(|wish| (wish.what, wish.at))
}

/// Stands in for `TrackPopupMenu` in the original. Runs on the original's own thread.
unsafe extern "system" fn track(menu: HMENU, flags: u32, x: i32, y: i32, reserved: i32, owner: HWND, exclude: *const RECT) -> i32 {
    // A panic must not reach the original: it would end it.
    std::panic::catch_unwind(|| track_menu(menu, flags, x, y, reserved, owner, exclude)).unwrap_or(0)
}

unsafe fn track_menu(menu: HMENU, flags: u32, x: i32, y: i32, reserved: i32, owner: HWND, exclude: *const RECT) -> i32 {
    let real: Track = std::mem::transmute(REAL.load(Ordering::SeqCst));
    // The deck holds the lock only for a moment, never while it waits for this thread.
    let wish = WISH.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(wish) = wish else { return real(menu, flags, x, y, reserved, owner, exclude) };
    let align = TPM_CENTERALIGN.0 | TPM_RIGHTALIGN.0 | TPM_VCENTERALIGN.0 | TPM_BOTTOMALIGN.0;
    let flags = flags & !align;
    if wish.what != Asked::Main {
        return real(menu, flags, wish.at.x, wish.at.y, reserved, owner, std::ptr::null());
    }
    let tick = GetMenuState(menu, crate::menu::ID_LOCK as u32, MF_BYCOMMAND);
    if tick != u32::MAX {
        set_locked(tick & MF_CHECKED.0 != 0);
    }
    let ours = add_entries(menu);
    // The choice is asked for as the answer, so that PotatoDeck's entries never reach the original.
    let picked = real(menu, flags | TPM_RETURNCMD.0, wish.at.x, wish.at.y, reserved, owner, std::ptr::null());
    if ours {
        remove_entries(menu);
    }
    if picked == crate::menu::ID_LOCK as i32 {
        set_locked(!locked());
    }
    let deck = crate::embed::deck();
    if picked > 0 && !deck.0.is_null() {
        let _ = PostMessageW(deck, WM_PICKED, WPARAM(picked as usize), LPARAM(0));
    }
    let own = picked == PICK_SETTINGS as i32 || picked == PICK_CLOSE as i32;
    if flags & TPM_RETURNCMD.0 != 0 {
        return if own { 0 } else { picked };
    }
    // The original wanted the choice as a message: it gets the one Windows would have sent.
    if picked > 0 && !own && flags & TPM_NONOTIFY.0 == 0 {
        let _ = PostMessageW(owner, WM_COMMAND, WPARAM(picked as usize), LPARAM(0));
    }
    1
}

/// "PotatoDeck settings..." on top and "Close PotatoDeck" at the end, each with its separator.
unsafe fn add_entries(menu: HMENU) -> bool {
    if GetMenuItemCount(menu) <= 0 {
        return false;
    }
    let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_SEPARATOR, 0, PCWSTR::null());
    let _ = InsertMenuW(menu, 0, MF_BYPOSITION | MF_STRING, PICK_SETTINGS, w!("PotatoDeck settings..."));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, PICK_CLOSE, w!("Close PotatoDeck"));
    true
}

unsafe fn remove_entries(menu: HMENU) {
    // The original may have emptied or destroyed its menu meanwhile: only what is really ours goes.
    if GetMenuItemID(menu, 0) == PICK_SETTINGS as u32 {
        let _ = DeleteMenu(menu, 1, MF_BYPOSITION);
        let _ = DeleteMenu(menu, 0, MF_BYPOSITION);
    }
    let last = GetMenuItemCount(menu) - 1;
    if last > 0 && GetMenuItemID(menu, last) == PICK_CLOSE as u32 {
        let _ = DeleteMenu(menu, last as u32, MF_BYPOSITION);
        let _ = DeleteMenu(menu, last as u32 - 1, MF_BYPOSITION);
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn VirtualProtect(address: *const c_void, size: usize, protect: u32, old: *mut u32) -> BOOL;
}
const PAGE_READWRITE: u32 = 0x04;

/// Swaps the pointer in the import table entry at `slot`. The page is only data; other threads go on
/// reading it meanwhile, and the pointer itself changes in one step.
unsafe fn swap(slot: usize, from: usize, to: usize) -> bool {
    let mut old = 0;
    if !VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old).as_bool() {
        return false;
    }
    let done = (*(slot as *const AtomicUsize)).compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst).is_ok();
    let _ = VirtualProtect(slot as *const c_void, 8, old, &mut old);
    done
}

/// Points the program's import of `TrackPopupMenu` at `track`. True when that is done (now or before).
/// Only called on the deck's thread.
unsafe fn install() -> bool {
    if SLOT.load(Ordering::SeqCst) != 0 {
        return true;
    }
    let Some(slot) = GetModuleHandleW(None).ok().and_then(|program| import_slot(program.0 as usize)) else {
        crate::embed::note("the host does not import TrackPopupMenu: the deck uses its own menu");
        return false;
    };
    // What the entry holds now: Windows' function, or that of another program that came first and calls it.
    let real = (*(slot as *const AtomicUsize)).load(Ordering::SeqCst);
    if real == 0 {
        return false;
    }
    REAL.store(real, Ordering::SeqCst);
    if !swap(slot, real, track as *const () as usize) {
        return false;
    }
    SLOT.store(slot, Ordering::SeqCst);
    crate::embed::note("the host's menus can be placed");
    true
}

/// Puts the import back as it was found (the deck leaves).
pub unsafe fn remove() {
    let slot = SLOT.swap(0, Ordering::SeqCst);
    if slot != 0 {
        swap(slot, track as *const () as usize, REAL.load(Ordering::SeqCst));
    }
    *WISH.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Where the import table of the program loaded at `base` keeps the address of `TrackPopupMenu`.
unsafe fn import_slot(base: usize) -> Option<usize> {
    let read = |rva: usize| std::ptr::read_unaligned((base + rva) as *const u32) as usize;
    if std::ptr::read_unaligned(base as *const u16) != 0x5A4D {
        return None;
    }
    // The PE header, then the second entry of its data directories (64-bit layout): the imports.
    let pe = read(0x3C);
    if read(pe) != 0x4550 || std::ptr::read_unaligned((base + pe + 24) as *const u16) != 0x20B {
        return None;
    }
    let size = read(pe + 24 + 56);
    let mut entry = read(pe + 24 + 112 + 8);
    if entry == 0 {
        return None;
    }
    while entry + 20 <= size {
        let (names, library, slots) = (read(entry), read(entry + 12), read(entry + 16));
        if library == 0 || slots == 0 {
            break;
        }
        entry += 20;
        if names == 0 || library >= size || !CStr::from_ptr((base + library) as *const _).to_bytes().eq_ignore_ascii_case(b"user32.dll") {
            continue;
        }
        let mut k = 0;
        while names + 8 * k + 8 <= size {
            let name = std::ptr::read_unaligned((base + names + 8 * k) as *const u64);
            if name == 0 {
                break;
            }
            // The top bit marks an import by number; a name stands two bytes further on.
            if name >> 63 == 0 && (name as usize) + 2 < size && CStr::from_ptr((base + name as usize + 2) as *const _).to_bytes() == b"TrackPopupMenu" {
                return Some(base + slots + 8 * k);
            }
            k += 1;
        }
    }
    None
}
