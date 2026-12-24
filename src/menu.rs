//! The header: the main menu, the "?", settings and VBAN buttons, and the "48kHz | 512 / 11 ms" text.
//!
//! Inside the mixer the Menu button opens the mixer's own main menu, with its own ticks (host.rs). The
//! menu here is for the standalone program, for another version, and for when that menu did not open.
//!
//! It is a copy of the Voicemeeter Potato 3.1.3.0 main menu: same entries, same order, same captions.
//! Each entry works in one of three ways:
//!  * through the Voicemeeter Remote API (`Command.*`), when the API has a command for it;
//!  * by forwarding the menu command to the running Voicemeeter window, for entries that only open one of
//!    Voicemeeter's own dialogs (the dialog then opens in Voicemeeter itself). The command numbers were
//!    read from the 3.1.3.0 menu, so this is only done when exactly that version is running;
//!  * the on/off options (System Tray, Run on Windows Startup ...) are forwarded the same way. Whether they
//!    are on now cannot be read from outside, so they are marked "(on/off)" and carry no tick.

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, GetOpenFileNameW, GetSaveFileNameW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::*;
use crate::vm::Vm;

/// The version whose menu command numbers and button positions are used for forwarding.
const KNOWN_VERSION: u32 = 0x0301_0300;
const ORIGINAL_CLASS: PCWSTR = w!("VBCABLE0Voicemeeter0MainWindow0");

// Menu command numbers of Voicemeeter Potato 3.1.3.0 (read from its menu with GetMenuItemID).
const ID_CONTEXT_HELP: usize = 50;
const ID_SCENE_ON_START: usize = 51;
const ID_PRESET_SCENE: usize = 52;
const ID_WINDOWS_STARTUP: usize = 53;
const ID_MIDI_VBAN: usize = 54;
const ID_GRAPHIC_EQ: usize = 55;
const ID_GAIN_MATRIX: usize = 56;
const ID_MACRO_ON_START: usize = 57;
const ID_STREAMER_ON_START: usize = 58;
const ID_ALWAYS_VISIBLE: usize = 59;
const ID_SYSTEM_TRAY: usize = 60;
const ID_SHOW_ON_START: usize = 61;
/// The first of the seven keyboard hooks, 62 to 68.
const ID_HOOKS: usize = 62;
const ID_AUTO_RESTART_ALL: usize = 69;
const ID_SYSTEM_SETTINGS: usize = 77;
const ID_TAPE_OPTIONS: usize = 81;
const ID_MIDI_MAPPING: usize = 82;
pub const ID_EJECT: usize = 83;
const ID_VBAN_OPTIONS: usize = 84;
const ID_AUTO_RESTART_A1: usize = 85;
const ID_LIMIT_REMOTE: usize = 86;
/// "Lock Graphic User Interface": only its tick is read (host.rs).
pub const ID_LOCK: usize = 87;
const ID_LOAD_ON_START: usize = 88;
const ID_VBAN_CHAT: usize = 185;
const ID_AUDIO_MAP: usize = 186;
pub const ID_ABOUT: usize = 502;
const ID_ONLINE_HELP: usize = 503;
const ID_DRIVER_CHECK: usize = 505;
const ID_VAIO_LICENSE: usize = 508;
/// The entry that shows the settings file loaded at start-up; the original greys it too.
const STARTUP_FILE: &str = "VoiceMeeterPotatoDefault.xml";
const LOCK_CAPTION: &str = "Lock Graphic User Interface";

#[derive(Clone, Copy)]
// The deck's own settings moved to the settings window; their entries here are kept for the handlers.
#[allow(dead_code)]
enum Act {
    Sep,
    /// Only shows something: greyed, as in the original.
    Grey,
    /// Remote API: write 1 to this parameter.
    Command(&'static str),
    /// Remote API: Command.Lock, on/off. The API cannot read it back: the tick shows what is known (`host::locked`).
    Lock,
    /// Remote API: Command.Load / Command.Save with a file dialog.
    Load,
    Save,
    /// Remote API: Command.Reset, after a confirmation.
    Reset,
    /// Remote API: Command.Eject.
    Eject,
    /// Forwarded to the Voicemeeter window as a menu command.
    Forward(usize),
    /// The same for an on/off option, whose state is not known here.
    Switch(usize),
    /// A Windows settings page, opened directly (file, arguments).
    Shell(&'static str, &'static str),
    Sub(&'static [(&'static str, Act)]),
    /// PotatoDeck's own: background picture and window size.
    Image,
    NoImage,
    ResetSize,
    OutlineColor,
    TextColor,
    ResetColors,
    /// Thickness of outlines and lines, in percent.
    Lines(u8),
    /// Brightness of the background picture, in percent.
    Bright(u8),
    /// Opens the Panel Images window.
    Panels,
    CloseDeck,
}

const TOOLS: &[(&str, Act)] = &[
    ("Run 8x8 Gain Matrix A.P.A...", Act::Forward(ID_GAIN_MATRIX)),
    ("Run 15 Bands Graphic EQ A.P.A...", Act::Forward(ID_GRAPHIC_EQ)),
    ("Run MIDI-VBAN Converter...", Act::Forward(ID_MIDI_VBAN)),
];

const HOOKS: &[(&str, Act)] = &[
    ("Hook Volume Keys (For Level Output A1)", Act::Switch(ID_HOOKS)),
    ("Hook Volume Keys (For Level Output A2)", Act::Switch(ID_HOOKS + 1)),
    ("Hook Volume Keys (For Level Input #1)", Act::Switch(ID_HOOKS + 2)),
    ("Hook Ctrl+F10,F11,F12 (For Level Output A1)", Act::Switch(ID_HOOKS + 3)),
    ("Hook Ctrl+F10,F11,F12 (For Level Output A2)", Act::Switch(ID_HOOKS + 4)),
    ("Hook Ctrl+F10,F11,F12 (For Level Input #1)", Act::Switch(ID_HOOKS + 5)),
    ("Hook F5,F6 and F8 (For PLAY, STOP and REC)", Act::Switch(ID_HOOKS + 6)),
];

const WINDOWS_AUDIO: &[(&str, Act)] = &[
    ("Windows Sound Settings...", Act::Shell("ms-settings:sound", "")),
    ("Windows Apps Volume and Device Preferences...", Act::Shell("ms-settings:apps-volume", "")),
    ("Windows Privacy for Microphone...", Act::Shell("ms-settings:privacy-microphone", "")),
    ("", Act::Sep),
    ("Windows Sounds Playback Devices...", Act::Shell("control.exe", "mmsys.cpl,,0")),
    ("Windows Sounds Recording Devices...", Act::Shell("control.exe", "mmsys.cpl,,1")),
];

/// The entry that opens PotatoDeck's own settings window, then the main menu of Voicemeeter Potato 3.1.3.0 in its order, and
/// "Close PotatoDeck" at the end.
const MENU: &[(&str, Act)] = &[
    ("PotatoDeck settings...", Act::Panels),
    ("", Act::Sep),
    ("Restart Audio Engine\t[CTL+R]", Act::Command("Command.Restart")),
    ("Auto Restart Audio Engine (A1 Device)", Act::Switch(ID_AUTO_RESTART_A1)),
    ("Auto Restart Audio Engine (All Device)", Act::Switch(ID_AUTO_RESTART_ALL)),
    ("Eject Cassette (release audio file)", Act::Eject),
    ("", Act::Sep),
    ("Load Settings...", Act::Load),
    ("Load Settings on Startup:", Act::Forward(ID_LOAD_ON_START)),
    (STARTUP_FILE, Act::Grey),
    ("Save Settings...", Act::Save),
    ("", Act::Sep),
    ("Reset Settings (Re-Initialization)", Act::Reset),
    ("", Act::Sep),
    ("System Tray", Act::Switch(ID_SYSTEM_TRAY)),
    ("Run on Windows Startup", Act::Switch(ID_WINDOWS_STARTUP)),
    ("Show App On Startup", Act::Switch(ID_SHOW_ON_START)),
    ("Set as Always Visible", Act::Switch(ID_ALWAYS_VISIBLE)),
    (LOCK_CAPTION, Act::Lock),
    ("", Act::Sep),
    ("Run MacroButtons on Voicemeeter start", Act::Switch(ID_MACRO_ON_START)),
    ("Run Streamer View on Voicemeeter start", Act::Switch(ID_STREAMER_ON_START)),
    ("Run other Voicemeeter tools...", Act::Sub(TOOLS)),
    ("", Act::Sep),
    ("Shortcut Key (Hook)...", Act::Sub(HOOKS)),
    ("Limit Remote Gain to 0 dBfs", Act::Switch(ID_LIMIT_REMOTE)),
    ("", Act::Sep),
    ("Show Contextual Help In Caption", Act::Switch(ID_CONTEXT_HELP)),
    ("Show Preset Scene On Startup", Act::Switch(ID_SCENE_ON_START)),
    ("Preset Scene...\t[CTRL+4]", Act::Forward(ID_PRESET_SCENE)),
    ("System Settings...\t[CTRL+',']", Act::Forward(ID_SYSTEM_SETTINGS)),
    ("Tape Recorder Options...\t[CTRL+5]", Act::Forward(ID_TAPE_OPTIONS)),
    ("M.I.D.I. Mapping...\t[CTRL+3]", Act::Forward(ID_MIDI_MAPPING)),
    ("VBAN Options... (VB-Audio Network)\t[CTRL+1]", Act::Forward(ID_VBAN_OPTIONS)),
    ("VBAN Chat Room... (VB-Audio Network)\t[CTRL+2]", Act::Command("Command.DialogShow.VBANCHAT")),
    ("Windows Audio Map...\t[CTRL+6]", Act::Forward(ID_AUDIO_MAP)),
    ("Windows Audio Settings...", Act::Sub(WINDOWS_AUDIO)),
    ("", Act::Sep),
    ("Shut Down Voicemeeter", Act::Command("Command.Shutdown")),
    ("About Box / License...", Act::Forward(ID_ABOUT)),
    ("VAIO Extension License...", Act::Forward(ID_VAIO_LICENSE)),
    ("Online Help / Support...", Act::Forward(ID_ONLINE_HELP)),
    ("Check Driver Installation...", Act::Forward(ID_DRIVER_CHECK)),
    ("", Act::Sep),
    ("Close PotatoDeck", Act::CloseDeck),
];

/// What the caller has to do after the menu closed.
#[derive(PartialEq)]
pub enum Done {
    Nothing,
    CloseDeck,
    /// The cassette was ejected: forget the loaded file name.
    Ejected,
    PickImage,
    ClearImage,
    ResetSize,
    PickOutlines,
    PickText,
    ResetColors,
    Lines(u8),
    Bright(u8),
    Panels,
}

#[derive(Default, Clone, Copy)]
pub struct MenuState {
    /// The line thickness in use, for the tick in its submenu.
    pub lines: u8,
    /// The background picture's brightness in use, for the tick in its submenu.
    pub bright: u8,
    /// A background picture is set, so "Remove background picture" has something to remove.
    pub image: bool,
}

/// The running Voicemeeter main window, only when it is the version the command numbers were read from.
pub unsafe fn original(vm: Option<&Vm>) -> Option<HWND> {
    // Inside the host the original's window is the deck's own parent: nothing is searched for. Only
    // when that window is the mixer's (by its class); otherwise the callers use their own fallbacks.
    // The version is read from the program file itself, so nothing here waits for the Remote API.
    if crate::embed::on() {
        static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let known = *KNOWN.get_or_init(|| std::env::current_exe().is_ok_and(|exe| crate::apps::version_string(&exe.to_string_lossy(), "FileVersion").replace(' ', "") == "3,1,3,0"));
        let known = known || vm.and_then(|vm| vm.version()) == Some(KNOWN_VERSION);
        return (known && crate::embed::measured_host()).then(crate::embed::parent);
    }
    if vm?.version()? != KNOWN_VERSION {
        return None;
    }
    FindWindowW(ORIGINAL_CLASS, PCWSTR::null()).ok().filter(|h| !h.0.is_null())
}

/// Lets Voicemeeter bring the dialog it is about to open in front of this window.
unsafe fn let_forward(target: HWND) {
    let mut pid = 0;
    GetWindowThreadProcessId(target, Some(&mut pid));
    let _ = AllowSetForegroundWindow(pid);
}

pub unsafe fn forward(target: HWND, id: usize) {
    // Inside the host its window is in front already and opens its dialogs in front by itself.
    if crate::embed::on() {
        let _ = PostMessageW(target, WM_COMMAND, WPARAM(id), LPARAM(0));
        return;
    }
    let_forward(target);
    let _ = PostMessageW(target, WM_COMMAND, WPARAM(id), LPARAM(0));
    bring_dialog(target);
}

/// The visible top-level windows of a process.
unsafe fn windows_of(pid: u32) -> Vec<HWND> {
    let mut all = Vec::new();
    let mut found = HWND::default();
    loop {
        found = match FindWindowExW(None, found, PCWSTR::null(), PCWSTR::null()) {
            Ok(h) if !h.0.is_null() => h,
            _ => break,
        };
        let mut owner = 0;
        GetWindowThreadProcessId(found, Some(&mut owner));
        if owner == pid && IsWindowVisible(found).as_bool() {
            all.push(found);
        }
    }
    all
}

unsafe fn to_front(window: HWND) {
    if IsIconic(window).as_bool() {
        let _ = ShowWindow(window, SW_RESTORE);
    }
    let _ = SetWindowPos(window, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
    let _ = SetForegroundWindow(window);
}

/// Voicemeeter's own window of the Reverb or the Delay ("Reverb", "Delay"): what a right click on the
/// box opens in the original. The same right click is sent to the original's box (its place in the
/// 3.1.3.0 window), and the window that opens is brought in front of this one. False when the original
/// is not there in that version: the caller then shows its own menu.
pub unsafe fn fx_window(vm: Option<&Vm>, fx: &str) -> bool {
    let Some(target) = original(vm) else { return false };
    let mut pid = 0;
    GetWindowThreadProcessId(target, Some(&mut pid));
    let title = format!("({fx})");
    let named = |all: &[HWND]| {
        all.iter().copied().find(|h| {
            let mut text = [0u16; 128];
            let n = GetWindowTextW(*h, &mut text) as usize;
            String::from_utf16_lossy(&text[..n]).contains(&title)
        })
    };
    // Open already (behind something): only brought forward. A second right click would close it.
    if let Some(open) = named(&windows_of(pid)) {
        to_front(open);
        return true;
    }
    let_forward(target);
    let x = if fx == "Delay" { 1593 } else { 1503 };
    let at = LPARAM((128 << 16) | x);
    let _ = PostMessageW(target, WM_RBUTTONDOWN, WPARAM(2), at);
    let _ = PostMessageW(target, WM_RBUTTONUP, WPARAM(0), at);
    // Inside the host there is nothing to wait for: its window comes up in front by itself.
    if crate::embed::on() {
        return true;
    }
    for _ in 0..30 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if let Some(open) = named(&windows_of(pid)) {
            to_front(open);
            return true;
        }
    }
    true
}

/// Voicemeeter opens its dialogs behind this window while its own main window is minimized or in the
/// tray: the dialog it has just opened (or had open already) is brought to the front. Waits up to a
/// second for it to appear.
unsafe fn bring_dialog(target: HWND) {
    let mut pid = 0;
    GetWindowThreadProcessId(target, Some(&mut pid));
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut found = HWND::default();
        loop {
            found = match FindWindowExW(None, found, w!("#32770"), PCWSTR::null()) {
                Ok(h) if !h.0.is_null() => h,
                _ => break,
            };
            let mut owner = 0;
            GetWindowThreadProcessId(found, Some(&mut owner));
            if owner == pid && IsWindowVisible(found).as_bool() {
                let _ = SetWindowPos(found, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                let _ = SetForegroundWindow(found);
                return;
            }
        }
    }
}

unsafe fn build(items: &'static [(&'static str, Act)], acts: &mut Vec<Act>, can_forward: bool, live: bool, state: &MenuState) -> Option<HMENU> {
    let menu = CreatePopupMenu().ok()?;
    for (caption, act) in items {
        let text = if matches!(act, Act::Switch(_)) { HSTRING::from(format!("{caption}  (on/off)")) } else { HSTRING::from(*caption) };
        match act {
            Act::Sep => {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            Act::Sub(children) => {
                if let Some(sub) = build(children, acts, can_forward, live, state) {
                    let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, &text);
                }
            }
            _ => {
                let enabled = match act {
                    Act::Grey => false,
                    Act::Forward(_) | Act::Switch(_) => can_forward,
                    Act::NoImage => state.image,
                    Act::Shell(..) | Act::CloseDeck | Act::Image | Act::ResetSize | Act::OutlineColor | Act::TextColor | Act::ResetColors | Act::Lines(_) | Act::Bright(_) | Act::Panels => true,
                    _ => live,
                };
                let mut flags = if enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
                if matches!(act, Act::Lines(n) if *n == state.lines) || matches!(act, Act::Bright(n) if *n == state.bright) || (matches!(act, Act::Lock) && crate::host::locked()) {
                    flags |= MF_CHECKED;
                }
                acts.push(*act);
                let _ = AppendMenuW(menu, flags, acts.len(), &text);
            }
        }
    }
    Some(menu)
}

/// Opens the main menu under the Menu button (client coordinates) and carries out the chosen entry.
pub unsafe fn main_menu(hwnd: HWND, vm: Option<&Vm>, state: &MenuState, x: f32, y: f32) -> Done {
    let live = vm.is_some_and(|v| v.kind().is_some());
    let target = original(vm);
    let mut acts = Vec::new();
    let Some(menu) = build(MENU, &mut acts, target.is_some(), live, state) else { return Done::Nothing };
    let mut pt = POINT { x: x as i32, y: y as i32 };
    let _ = ClientToScreen(hwnd, &mut pt);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None).0;
    let _ = DestroyMenu(menu);
    if picked <= 0 {
        return Done::Nothing;
    }
    match (acts[picked as usize - 1], vm) {
        (Act::CloseDeck, _) => return Done::CloseDeck,
        (Act::Image, _) => return Done::PickImage,
        (Act::OutlineColor, _) => return Done::PickOutlines,
        (Act::TextColor, _) => return Done::PickText,
        (Act::ResetColors, _) => return Done::ResetColors,
        (Act::Lines(n), _) => return Done::Lines(n),
        (Act::Bright(n), _) => return Done::Bright(n),
        (Act::Panels, _) => return Done::Panels,
        (Act::NoImage, _) => return Done::ClearImage,
        (Act::ResetSize, _) => return Done::ResetSize,
        (Act::Shell(file, args), _) => shell(hwnd, file, args),
        (Act::Forward(id) | Act::Switch(id), _) => {
            if let Some(target) = target {
                forward(target, id);
            }
        }
        (Act::Command(name), Some(vm)) => {
            if name.contains("DialogShow") {
                if let Some(target) = target {
                    let_forward(target);
                }
            }
            vm.set_named(name, 1.0);
        }
        (Act::Eject, Some(vm)) => {
            vm.set_named("Command.Eject", 1.0);
            return Done::Ejected;
        }
        (Act::Lock, Some(vm)) => {
            let on = !crate::host::locked();
            crate::host::set_locked(on);
            vm.set_named("Command.Lock", if on { 1.0 } else { 0.0 });
        }
        (Act::Load, Some(vm)) => {
            if let Some(path) = file_dialog(hwnd, "Load Settings...", SETTINGS_FILTER, &settings_dir(), None) {
                vm.set_string("Command.Load", &path);
            }
        }
        (Act::Save, Some(vm)) => {
            if let Some(path) = file_dialog(hwnd, "Save Settings...", SETTINGS_FILTER, &settings_dir(), Some("xml")) {
                vm.set_string("Command.Save", &path);
            }
        }
        (Act::Reset, Some(vm)) => {
            let answer = MessageBoxW(
                crate::embed::top(hwnd),
                w!("Reset all Voicemeeter settings to their defaults?\n\nEvery strip, bus and device selection goes back to the factory state."),
                w!("Reset Settings (Re-Initialization)"),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            );
            if answer == IDYES {
                vm.set_named("Command.Reset", 1.0);
            }
        }
        _ => {}
    }
    Done::Nothing
}

/// The "?" button. The original opens the VB-Audio support page in the web browser.
pub unsafe fn help(vm: Option<&Vm>) {
    match original(vm) {
        // Same as pressing the original's own "?" button, at its place in the 3.1.3.0 window.
        Some(target) => {
            let at = LPARAM((24 << 16) | 1564);
            let _ = PostMessageW(target, WM_LBUTTONDOWN, WPARAM(1), at);
            let _ = PostMessageW(target, WM_LBUTTONUP, WPARAM(0), at);
        }
        None => show_original(vm),
    }
}

/// The sliders button next to VBAN. The original opens its "Windows Audio Map" dialog.
pub unsafe fn settings(vm: Option<&Vm>) {
    match original(vm) {
        Some(target) => forward(target, ID_AUDIO_MAP),
        None => show_original(vm),
    }
}

/// The VBAN button. The original opens its "VB-Audio Network Configuration" dialog (it does not switch VBAN on or off).
pub unsafe fn vban(vm: Option<&Vm>) {
    match original(vm) {
        Some(target) => forward(target, ID_VBAN_OPTIONS),
        None => show_original(vm),
    }
}

/// A right click on the VBAN button: the original opens its VBAN Chat window.
pub unsafe fn vban_chat(vm: Option<&Vm>) {
    match (original(vm), vm) {
        (Some(target), _) => forward(target, ID_VBAN_CHAT),
        (None, Some(vm)) => {
            vm.set_named("Command.DialogShow.VBANCHAT", 1.0);
        }
        _ => {}
    }
}

/// A right click on the cassette: the original opens its "Recorder Options".
pub unsafe fn tape_options(vm: Option<&Vm>) {
    match original(vm) {
        Some(target) => forward(target, ID_TAPE_OPTIONS),
        None => show_original(vm),
    }
}

/// The names of a virtual input's sixteen multichannel modes (`Strip[i].Mode` 0 to 15), as the original's
/// menu shows them.
const PAN_MODES: [&str; 16] = [
    "Normal", "MONO", "Repeat Mono", "Repeat Stereo", "Mix-Down A", "Mix-Down B", "UP-MIX TV", "UP-MIX 2.1", "UP-MIX 4.1", "UP-MIX 6.1", "LEFT Only", "RIGHT Only", "CENTER Only", "LFE Only", "REAR LEFT Only", "REAR RIGHT Only",
];

/// What was chosen in the menu of a virtual input's name.
pub enum Virtual {
    Nothing,
    Rename,
    Mode(usize),
    /// The original's own menu of the strip, and of its sample rate and latency.
    Strip,
    Latency,
}

/// The menu of a virtual input's name, at a screen position. `mode`: its multichannel mode now.
/// `original`: the original's own menus can be opened.
pub unsafe fn virtual_menu(hwnd: HWND, at: POINT, mode: Option<usize>, original: bool) -> Virtual {
    let (Ok(menu), Ok(modes)) = (CreatePopupMenu(), CreatePopupMenu()) else { return Virtual::Nothing };
    for (k, name) in PAN_MODES.iter().enumerate() {
        let _ = AppendMenuW(modes, if mode == Some(k) { MF_STRING | MF_CHECKED } else { MF_STRING }, 100 + k, &HSTRING::from(*name));
    }
    let theirs = if original { MF_STRING } else { MF_STRING | MF_GRAYED };
    let _ = AppendMenuW(menu, MF_STRING, 1, w!("Rename..."));
    let _ = AppendMenuW(menu, MF_POPUP, modes.0 as usize, w!("Multichannel mode"));
    let _ = AppendMenuW(menu, theirs, 2, w!("Sample rate and latency..."));
    let _ = AppendMenuW(menu, theirs, 3, w!("Strip menu (reset, copy, paste, save, load)..."));
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, 0, hwnd, None).0;
    // Its submenu goes with it.
    let _ = DestroyMenu(menu);
    match picked {
        1 => Virtual::Rename,
        2 => Virtual::Latency,
        3 => Virtual::Strip,
        100..=115 => Virtual::Mode(picked as usize - 100),
        _ => Virtual::Nothing,
    }
}

/// Shown where a menu of the original was asked for and did not open.
pub unsafe fn no_menu(hwnd: HWND, at: POINT) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 1, w!("Voicemeeter has no menu to show here now"));
    let _ = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
}

/// Fallback when the dialog cannot be opened directly: bring the Voicemeeter window forward.
fn show_original(vm: Option<&Vm>) {
    if let Some(vm) = vm {
        vm.set_named("Command.Show", 1.0);
    }
}

unsafe fn shell(hwnd: HWND, file: &str, args: &str) {
    ShellExecuteW(hwnd, w!("open"), &HSTRING::from(file), &HSTRING::from(args), PCWSTR::null(), SW_SHOWNORMAL);
}

pub const SETTINGS_FILTER: &str = "Voicemeeter settings (*.xml)\0*.xml\0All files (*.*)\0*.*\0";

pub fn settings_dir() -> String {
    std::env::var("USERPROFILE").map(|home| format!(r"{home}\Documents\Voicemeeter")).unwrap_or_default()
}

/// The Windows colour dialog, starting at `start` (0xRRGGBB). None when cancelled.
pub unsafe fn color_dialog(hwnd: HWND, start: u32) -> Option<u32> {
    // The dialog's 16 custom boxes, kept while the program runs.
    static mut CUSTOM: [COLORREF; 16] = [COLORREF(0x00FF_FFFF); 16];
    let swap = |c: u32| (c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16 & 0xFF);
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: crate::embed::top(hwnd),
        rgbResult: COLORREF(swap(start)),
        lpCustColors: std::ptr::addr_of_mut!(CUSTOM) as *mut COLORREF,
        Flags: CC_FULLOPEN | CC_RGBINIT | CC_ANYCOLOR,
        ..Default::default()
    };
    ChooseColorW(&mut cc).as_bool().then(|| swap(cc.rgbResult.0))
}

/// A file dialog. `filter` is pairs of caption and pattern, each ended by `\0`.
/// `save_ext`: `Some(default extension)` makes it a "save as" dialog.
pub unsafe fn file_dialog(hwnd: HWND, title: &str, filter: &str, dir: &str, save_ext: Option<&str>) -> Option<String> {
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (title, filter, dir) = (wide(title), wide(filter), wide(dir));
    let ext = wide(save_ext.unwrap_or(""));
    let mut file = [0u16; 2048];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: crate::embed::top(hwnd),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrInitialDir: PCWSTR(dir.as_ptr()),
        lpstrTitle: PCWSTR(title.as_ptr()),
        ..Default::default()
    };
    let ok = if save_ext.is_some() {
        ofn.lpstrDefExt = PCWSTR(ext.as_ptr());
        ofn.Flags = OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT;
        GetSaveFileNameW(&mut ofn).as_bool()
    } else {
        ofn.Flags = OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST;
        GetOpenFileNameW(&mut ofn).as_bool()
    };
    let end = file.iter().position(|&c| c == 0).unwrap_or(0);
    (ok && end > 0).then(|| String::from_utf16_lossy(&file[..end]))
}

/// The "48kHz | 512" and "11 ms" text beside HARDWARE OUT.
#[derive(Default)]
pub struct Header {
    rate: f32,
    buffer: f32,
    device: String,
    driver: &'static str,
}

impl Header {
    /// Call after each full parameter read with the A1 device name and its sample rate.
    pub fn refresh(&mut self, vm: &Vm, device: &str, rate: f32) {
        self.rate = if rate > 0.0 { rate } else { vm.get_named("Option.sr").unwrap_or(0.0) };
        if device != self.device || self.driver.is_empty() {
            self.device = device.to_string();
            // The API gives the device name but not the driver it was selected with. Several drivers can
            // list the same name; WDM is taken first, as Voicemeeter's own lists do.
            let listed: Vec<&str> = vm.devices(true).iter().filter(|d| d.name == device).map(|d| d.driver).collect();
            self.driver = ["wdm", "ks", "mme", "asio"].into_iter().find(|d| listed.contains(d)).unwrap_or(if device.is_empty() { "" } else { "wdm" });
        }
        self.buffer = if self.driver.is_empty() { 0.0 } else { vm.get_named(&format!("Option.buffer.{}", self.driver)).unwrap_or(0.0) };
    }

    pub fn draw(&self, g: &Gfx) {
        if self.rate <= 0.0 {
            return;
        }
        let khz = self.rate / 1000.0;
        let rate = if (khz - khz.round()).abs() < 0.01 { format!("{khz:.0}kHz") } else { format!("{khz:.1}kHz") };
        if self.buffer > 0.0 {
            g.text(&format!("{rate} | {:.0}", self.buffer), 1355.0, 4.0, 100.0, 18.0, 13.0, 0, g.own_text(0x5C8DBB), LEFT);
            // The API has no latency value. The original's figure is one buffer at the sample rate
            // (512 samples at 48 kHz = 10.7, shown as 11 ms), so the same sum is shown here.
            let ms = (self.buffer * 1000.0 / self.rate).round();
            g.text(&format!("{ms:.0} ms"), 1394.0, 20.0, 59.0, 14.0, 10.0, 0, 0x8A9AA8, RIGHT);
        } else {
            g.text(&rate, 1355.0, 4.0, 100.0, 18.0, 13.0, 0, g.own_text(0x5C8DBB), LEFT);
        }
    }
}

/// `--read <parameter>...` prints parameters; `--script "<text>"` runs a parameter script and prints the result.
/// Returns true when the arguments were one of these.
pub fn cli(args: &[String]) -> bool {
    let read = args.first().is_some_and(|a| a == "--read");
    let script = args.len() == 2 && args[0] == "--script";
    if !read && !script {
        return false;
    }
    let Some(vm) = Vm::connect() else {
        println!("no Voicemeeter Remote API");
        return true;
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    vm.dirty();
    if read {
        println!("version = {:x?}", vm.version());
        for name in &args[1..] {
            println!("{name} = {:?} / {:?}", vm.get_named(name), vm.get_string(name));
        }
    } else {
        println!("accepted = {}", vm.script(&args[1]));
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    vm.logout();
    true
}
