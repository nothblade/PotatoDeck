//! The embedded edition: the deck as a child window inside another program's main window.
//!
//! `potatodeck_embed.dll` is loaded into the host process. `DllMain` only starts a worker thread; the
//! worker waits for the host's main window, creates the deck over its client area and runs the deck's
//! message loop. Nothing of the host is destroyed or changed in code: the deck only covers it. The few
//! things it does change on the host's windows (two clip styles, the window size) are remembered and put
//! back by `leave` when the deck is taken away while the host lives on.
//!
//! The standalone program never sets `PARENT`, so every `embed::on()` test is false there and it behaves
//! as before.

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, HMODULE, HWND, LRESULT, RECT, TRUE};
use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW, GetModuleHandleW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN};
use windows::Win32::System::Threading::{CreateThread, GetCurrentProcessId, THREAD_CREATION_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::*;

/// The DLL's own module handle. 0 in the standalone program.
static MODULE: AtomicIsize = AtomicIsize::new(0);
/// The host's main window the deck lives in. 0 in the standalone program, and until it was found.
static PARENT: AtomicIsize = AtomicIsize::new(0);
/// The deck's child window.
static DECK: AtomicIsize = AtomicIsize::new(0);
/// The worker was started (a second load must not start another).
static STARTED: AtomicBool = AtomicBool::new(false);
/// Something of ours panicked: the deck was taken away and nothing of it runs any more.
static FAILED: AtomicBool = AtomicBool::new(false);
/// Height / width of the host's client area as it was found (f32 bits).
static SHAPE: AtomicU32 = AtomicU32::new(0);
/// The host window's outer size as found, to put back when the deck leaves.
static FOUND_W: AtomicI32 = AtomicI32::new(0);
static FOUND_H: AtomicI32 = AtomicI32::new(0);
/// The deck gave the host WS_CLIPCHILDREN (it did not have it).
static ADDED_CLIP: AtomicBool = AtomicBool::new(false);
/// The host's own child windows the deck gave WS_CLIPSIBLINGS.
static SIBLINGS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// The host's window has the class of the mixer the forwarded clicks and commands were measured on.
static MIXER: AtomicBool = AtomicBool::new(false);
/// The user closed the deck from its own menu: it does not come back in this run of the host.
static DISMISSED: AtomicBool = AtomicBool::new(false);
/// The window of the known class, and when it was first seen while still hidden.
static SEEN: Mutex<Option<(isize, Instant)>> = Mutex::new(None);

const DLL_PROCESS_ATTACH: u32 = 1;
/// CreateThread: the stack size given is what to reserve, not what to commit at once.
const STACK_SIZE_PARAM_IS_A_RESERVATION: u32 = 0x0001_0000;
/// The class of the mixer's main window.
const MAIN_CLASS: &str = "VBCABLE0Voicemeeter0MainWindow0";
const LOG_NAME: &str = "potatodeck_embed.log";

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

/// True inside a host: the deck is a child window.
pub fn on() -> bool {
    PARENT.load(Ordering::Relaxed) != 0
}

/// The host's main window. Null in the standalone program.
pub fn parent() -> HWND {
    hwnd(PARENT.load(Ordering::Relaxed))
}

/// True in the embedded edition (the DLL), whether or not a host window was found yet.
pub fn loaded() -> bool {
    MODULE.load(Ordering::Relaxed) != 0
}

/// The deck's child window. Null when there is none.
pub fn deck() -> HWND {
    hwnd(DECK.load(Ordering::Relaxed))
}

/// The test switches (PD_EMBED_TEST) are on. Never set in normal use.
pub fn testing() -> bool {
    loaded() && std::env::var_os("PD_EMBED_TEST").is_some()
}

/// Clicks and menu commands measured on the original mixer may be posted to the host's window: it has
/// the mixer's window class.
pub unsafe fn measured_host() -> bool {
    // The mixer does not scale its interface with its window: it draws at the measured size whatever
    // size the deck gave the window, so the measured positions hold at every size.
    MIXER.load(Ordering::Relaxed) || testing()
}

/// The user closed the deck from its own menu.
pub fn dismiss() {
    DISMISSED.store(true, Ordering::Relaxed);
}

pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

pub fn set_deck(deck: HWND) {
    DECK.store(deck.0 as isize, Ordering::Relaxed);
}

/// The top-level window that stands for `window` on screen: the host's main window for the deck's child,
/// the window itself otherwise. Owner of dialogs, target of "to the front" and "is it minimized".
pub fn top(window: HWND) -> HWND {
    if on() && window.0 as isize == DECK.load(Ordering::Relaxed) {
        parent()
    } else {
        window
    }
}

/// The module our window classes belong to: the DLL inside a host, the program itself otherwise.
pub unsafe fn module() -> HMODULE {
    let own = MODULE.load(Ordering::Relaxed);
    if own != 0 {
        HMODULE(own as *mut c_void)
    } else {
        GetModuleHandleW(None).unwrap_or_default()
    }
}

/// Where a file of ours is kept: beside the DLL, or in "PotatoDeck" in the user's documents when the DLL lies
/// in the host's own folder (a program folder, which cannot be written to). `None` in the standalone program.
pub fn beside_dll(name: &str) -> Option<PathBuf> {
    static DOCUMENTS: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    let dll = dll_path()?;
    let documents = DOCUMENTS.get_or_init(|| {
        let host = std::env::current_exe().ok()?;
        let same = host.parent()?.as_os_str().eq_ignore_ascii_case(dll.parent()?);
        if same { documents_folder() } else { None }
    });
    Some(match documents {
        Some(folder) => folder.join(name),
        None => dll.with_file_name(name),
    })
}

fn documents_folder() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let folder = path.to_string().ok().map(|p| PathBuf::from(p).join("PotatoDeck"));
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const c_void));
        folder.filter(|f| std::fs::create_dir_all(f).is_ok())
    }
}

fn dll_path() -> Option<PathBuf> {
    let own = MODULE.load(Ordering::Relaxed);
    if own == 0 {
        return None;
    }
    let mut buf = vec![0u16; 32768];
    let len = unsafe { GetModuleFileNameW(HMODULE(own as *mut c_void), &mut buf) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// Appends a line to the log beside the DLL. Never fails loudly.
pub fn log(text: &str) {
    use std::io::Write;
    let Some(path) = beside_dll(LOG_NAME) else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(file, "[{secs}] {text}");
    }
}

/// Progress notes, only written when the environment variable PD_EMBED_LOG is set (for testing).
pub fn note(text: &str) {
    if std::env::var_os("PD_EMBED_LOG").is_some() {
        log(text);
    }
}

/// Height / width of the host's client area as found, so resizing keeps the host's shape.
pub fn shape() -> f32 {
    let shape = f32::from_bits(SHAPE.load(Ordering::Relaxed));
    if shape > 0.1 && shape < 10.0 {
        shape
    } else {
        crate::layout::H / crate::layout::W
    }
}

/// Sizes the host's window so that its client area is `width` pixels wide, in the shape it was found.
pub unsafe fn size_parent(width: i32) {
    let host = parent();
    let (mut outer, mut inner) = (RECT::default(), RECT::default());
    if GetWindowRect(host, &mut outer).is_err() || GetClientRect(host, &mut inner).is_err() || inner.right <= 0 || inner.bottom <= 0 {
        return;
    }
    let height = (width as f32 * shape()).round() as i32;
    let frame = ((outer.right - outer.left) - inner.right, (outer.bottom - outer.top) - inner.bottom);
    let _ = SetWindowPos(host, None, 0, 0, width + frame.0, height + frame.1, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
}

/// Keeps the host from drawing over the deck: the deck stays the first of the host's children, the host
/// clips its children out of its own painting, and each of the host's other children clips its siblings
/// (a child without WS_CLIPSIBLINGS paints straight over a sibling above it). What is changed is
/// remembered for `leave`. Called at attach and about once a second.
pub unsafe fn cover(deck: HWND) {
    let host = parent();
    if GetWindow(host, GW_CHILD).map_or(true, |first| first != deck) {
        let _ = SetWindowPos(deck, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
    let style = GetWindowLongPtrW(host, GWL_STYLE);
    if style & WS_CLIPCHILDREN.0 as isize == 0 {
        SetWindowLongPtrW(host, GWL_STYLE, style | WS_CLIPCHILDREN.0 as isize);
        ADDED_CLIP.store(true, Ordering::Relaxed);
    }
    let mut child = GetWindow(host, GW_CHILD).unwrap_or_default();
    for _ in 0..512 {
        if child.0.is_null() {
            break;
        }
        if child != deck {
            let style = GetWindowLongPtrW(child, GWL_STYLE);
            if style & WS_CLIPSIBLINGS.0 as isize == 0 {
                SetWindowLongPtrW(child, GWL_STYLE, style | WS_CLIPSIBLINGS.0 as isize);
                // Makes Windows work out the child's visible area anew; asked, not waited for (another thread's window).
                let _ = SetWindowPos(child, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS);
                if let Ok(mut list) = SIBLINGS.lock() {
                    if !list.contains(&(child.0 as isize)) {
                        list.push(child.0 as isize);
                    }
                }
            }
        }
        child = GetWindow(child, GW_HWNDNEXT).unwrap_or_default();
    }
}

/// The deck is taken away while the host lives on: the host's windows get back what `cover` and the
/// resizing changed (clip styles, window size), and the host is asked to paint itself again.
/// Only called on the deck's own thread, after the deck's window is gone.
pub unsafe fn leave() {
    crate::host::remove();
    let host = parent();
    if host.0.is_null() || !IsWindow(host).as_bool() {
        return;
    }
    let children = SIBLINGS.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default();
    for child in children {
        let child = hwnd(child);
        if IsWindow(child).as_bool() && GetParent(child).map_or(false, |p| p == host) {
            let style = GetWindowLongPtrW(child, GWL_STYLE);
            SetWindowLongPtrW(child, GWL_STYLE, style & !(WS_CLIPSIBLINGS.0 as isize));
            let _ = SetWindowPos(child, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS);
        }
    }
    if ADDED_CLIP.swap(false, Ordering::Relaxed) {
        let style = GetWindowLongPtrW(host, GWL_STYLE);
        SetWindowLongPtrW(host, GWL_STYLE, style & !(WS_CLIPCHILDREN.0 as isize));
    }
    // A minimized window has no size to compare: it keeps what it has.
    let (w, h) = (FOUND_W.load(Ordering::Relaxed), FOUND_H.load(Ordering::Relaxed));
    let mut outer = RECT::default();
    if w > 0 && h > 0 && !IsIconic(host).as_bool() && GetWindowRect(host, &mut outer).is_ok() && (outer.right - outer.left != w || outer.bottom - outer.top != h) {
        let _ = SetWindowPos(host, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
    }
    let _ = RedrawWindow(host, None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
    note("the host got back its size and styles");
}

/// Runs the body of one of our window procedures. Inside a host a panic must never reach the host's
/// code: it is caught here, noted in the log, the deck is taken away (the host's own interface shows
/// again) and `fallback` answers the message. In the standalone program the body runs as it always did.
pub unsafe fn guard(what: &str, fallback: impl FnOnce() -> LRESULT, body: impl FnOnce() -> LRESULT) -> LRESULT {
    if MODULE.load(Ordering::Relaxed) == 0 {
        return body();
    }
    if failed() {
        return fallback();
    }
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(result) => result,
        Err(_) => {
            fail(what);
            fallback()
        }
    }
}

/// After a caught panic: stop everything of ours. Only called on the deck's own thread.
unsafe fn fail(what: &str) {
    if FAILED.swap(true, Ordering::Relaxed) {
        return;
    }
    log(&format!("stopped after a failure in {what}: the deck was removed, the host's own interface shows again"));
    let _ = catch_unwind(|| {
        let deck = DECK.swap(0, Ordering::Relaxed);
        if deck != 0 {
            let _ = KillTimer(hwnd(deck), 1);
            let _ = DestroyWindow(hwnd(deck));
        }
        crate::valedit::cleanup();
        crate::panelwin::close();
        crate::eq::close_all();
        // The deck's state is left as it is, so its helper thread is told to end by a flag.
        crate::apps::stop_all();
        leave();
        // Ends the deck's own message loop (this thread's, not the host's).
        PostQuitMessage(0);
    });
}

unsafe fn class_of(window: HWND) -> String {
    let mut name = [0u16; 128];
    let len = GetClassNameW(window, &mut name).clamp(0, 128) as usize;
    String::from_utf16_lossy(&name[..len])
}

/// True when this process is the mixer program itself (its file name begins with "voicemeeter").
fn in_mixer_program() -> bool {
    std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).is_some_and(|n| n.starts_with("voicemeeter"))
}

/// The host's main window, once it can take the deck.
///
/// First choice: the window of the mixer's known class in this process. It is taken as soon as it is
/// shown, or, when it stays hidden (started into the tray), once it has been there for five seconds, so
/// that the deck is already in place when the user opens it. While it is minimized (no client area) the
/// search goes on. In the mixer's own program no other window is ever taken. In any other host (the test
/// host) the fallback is a visible top-level window without an owner and a client area of 1000x500 or more.
unsafe fn host_window() -> Option<(HWND, bool)> {
    let me = GetCurrentProcessId();
    let mut fallback = None;
    let mut found = HWND::default();
    loop {
        found = match FindWindowExW(None, found, PCWSTR::null(), PCWSTR::null()) {
            Ok(h) if !h.0.is_null() => h,
            _ => break,
        };
        let mut pid = 0;
        GetWindowThreadProcessId(found, Some(&mut pid));
        if pid != me {
            continue;
        }
        let mut rc = RECT::default();
        if GetClientRect(found, &mut rc).is_err() {
            continue;
        }
        let visible = IsWindowVisible(found).as_bool();
        if class_of(found) == MAIN_CLASS {
            if rc.right < 200 || rc.bottom < 100 {
                continue;
            }
            if visible {
                return Some((found, true));
            }
            let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            match *seen {
                Some((window, since)) if window == found.0 as isize => {
                    if since.elapsed() > Duration::from_secs(5) {
                        return Some((found, true));
                    }
                }
                _ => *seen = Some((found.0 as isize, Instant::now())),
            }
            continue;
        }
        let owned = GetWindow(found, GW_OWNER).is_ok_and(|owner| !owner.0.is_null());
        if fallback.is_none() && visible && !owned && rc.right >= 1000 && rc.bottom >= 500 {
            fallback = Some(found);
        }
    }
    if in_mixer_program() {
        return None;
    }
    fallback.map(|window| (window, false))
}

fn work() {
    std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));
    crate::last::watch();
    unsafe {
        // Each round: wait for a main window of the host, run the deck in it until that window goes.
        // A host that destroys its main window and makes a new one later gets the deck again.
        loop {
            let start = Instant::now();
            let mut told = false;
            let (host, mixer) = loop {
                if let Some(found) = host_window() {
                    break found;
                }
                // The search never ends: a host started into the tray may show its window hours later.
                // Five times a second for the first two minutes, then once a second.
                let late = start.elapsed() > Duration::from_secs(120);
                if late && !told {
                    told = true;
                    note("no main window of the host yet after 120 s: still looking, once a second");
                }
                std::thread::sleep(Duration::from_millis(if late { 1000 } else { 200 }));
            };
            let (mut rc, mut outer) = (RECT::default(), RECT::default());
            let _ = GetClientRect(host, &mut rc);
            let _ = GetWindowRect(host, &mut outer);
            SHAPE.store((rc.bottom as f32 / rc.right.max(1) as f32).to_bits(), Ordering::Relaxed);
            FOUND_W.store(outer.right - outer.left, Ordering::Relaxed);
            FOUND_H.store(outer.bottom - outer.top, Ordering::Relaxed);
            ADDED_CLIP.store(false, Ordering::Relaxed);
            if let Ok(mut list) = SIBLINGS.lock() {
                list.clear();
            }
            MIXER.store(mixer, Ordering::Relaxed);
            PARENT.store(host.0 as isize, Ordering::Relaxed);
            note(&format!("host window {:?} found, client {}x{}, mixer class: {mixer}", host.0, rc.right, rc.bottom));
            if let Err(error) = crate::deck::run() {
                log(&format!("the deck could not start: {error}"));
                PARENT.store(0, Ordering::Relaxed);
                return;
            }
            note("the deck's message loop ended");
            PARENT.store(0, Ordering::Relaxed);
            if failed() || DISMISSED.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

unsafe extern "system" fn worker(_: *mut c_void) -> u32 {
    if catch_unwind(work).is_err() {
        FAILED.store(true, Ordering::Relaxed);
        log("the worker stopped after a failure");
    }
    0
}

/// Only pins the DLL and starts the worker: no windows, files or waiting while the loader holds its lock.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> BOOL {
    // 0 = DLL_PROCESS_DETACH: pinned, so only when the process ends.
    if reason == 0 {
        crate::last::ended();
    }
    if reason == DLL_PROCESS_ATTACH && !STARTED.swap(true, Ordering::SeqCst) {
        MODULE.store(module.0 as isize, Ordering::SeqCst);
        // The DLL stays loaded for the life of the process: the worker, window classes and procedures
        // point into it. Pinned here, before the thread exists, so that a FreeLibrary by whoever loaded
        // it cannot unmap the code under the worker. Without the pin nothing is started.
        let mut pinned = HMODULE::default();
        let inside = DllMain as *const c_void as *const u16;
        if GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, PCWSTR(inside), &mut pinned).is_err() {
            return TRUE;
        }
        // Its own 4 MB of stack, whatever the host's program file asks for its threads.
        if let Ok(thread) = CreateThread(None, 4 << 20, Some(worker), None, THREAD_CREATION_FLAGS(STACK_SIZE_PARAM_IS_A_RESERVATION), None) {
            let _ = windows::Win32::Foundation::CloseHandle(thread);
        }
    }
    TRUE
}
