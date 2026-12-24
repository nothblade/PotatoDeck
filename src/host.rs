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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::vm::Vm;

/// Posted to the deck after an entry of the original's main menu was chosen: wparam = its command number.
pub const WM_PICKED: u32 = WM_APP + 0x52;
/// The deck's timer that looks whether a menu asked for has opened.
pub const WAIT_TIMER: usize = 2;
const WAIT: Duration = Duration::from_millis(1000);

/// PotatoDeck's own entries in the original's main menu (its own numbers stay under 8000).
pub const PICK_SETTINGS: usize = 0xDEC1;
pub const PICK_CLOSE: usize = 0xDEC2;

type Track = unsafe extern "system" fn(HMENU, u32, i32, i32, i32, HWND, *const RECT) -> i32;

/// The import table entry that was changed (0: none), and what it held.
static SLOT: AtomicUsize = AtomicUsize::new(0);
static REAL: AtomicUsize = AtomicUsize::new(0);

/// A menu asked for from the deck: where on the screen it shall open.
struct Wish {
    at: POINT,
    main: bool,
    until: Instant,
}
static WISH: Mutex<Option<Wish>> = Mutex::new(None);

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
/// `at`. `main`: it is the main menu, which gets PotatoDeck's own entries.
pub unsafe fn open_menu(deck: HWND, target: HWND, right: bool, x: i32, y: i32, at: POINT, main: bool) {
    *WISH.lock().unwrap_or_else(|e| e.into_inner()) = Some(Wish { at, main, until: Instant::now() + WAIT });
    SetTimer(deck, WAIT_TIMER, WAIT.as_millis() as u32, None);
    click(target, right, x, y);
}

/// The time to wait for a menu is over. True when it was the main menu and it did not open: the deck
/// then shows its own.
pub fn missed() -> bool {
    WISH.lock().unwrap_or_else(|e| e.into_inner()).take().is_some_and(|wish| wish.main)
}

/// Stands in for `TrackPopupMenu` in the original. Runs on the original's own thread.
unsafe extern "system" fn track(menu: HMENU, flags: u32, x: i32, y: i32, reserved: i32, owner: HWND, exclude: *const RECT) -> i32 {
    let real: Track = std::mem::transmute(REAL.load(Ordering::SeqCst));
    // Never waits for the deck, and an old wish is not for this menu.
    let wish = WISH.try_lock().ok().and_then(|mut wish| wish.take()).filter(|wish| wish.until >= Instant::now());
    let Some(wish) = wish else { return real(menu, flags, x, y, reserved, owner, exclude) };
    let align = TPM_CENTERALIGN.0 | TPM_RIGHTALIGN.0 | TPM_VCENTERALIGN.0 | TPM_BOTTOMALIGN.0;
    let flags = flags & !align;
    if !wish.main {
        return real(menu, flags, wish.at.x, wish.at.y, reserved, owner, std::ptr::null());
    }
    let ours = add_entries(menu);
    // The choice is asked for as the answer, so that PotatoDeck's entries never reach the original.
    let picked = real(menu, flags | TPM_RETURNCMD.0, wish.at.x, wish.at.y, reserved, owner, std::ptr::null());
    if ours {
        remove_entries(menu);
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
    let _ = missed();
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
