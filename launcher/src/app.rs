// PotatoDeck: the program that lies in Voicemeeter's own folder, with the DLL beside it. Opened like any
// other program, it starts Voicemeeter Potato with the PotatoDeck interface in it from its first moment, and
// ends. Voicemeeter's files stay as they are.
#![windows_subsystem = "windows"]

#[allow(dead_code)]
mod launch;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::core::{s, HSTRING, PCSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, MAX_PATH};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW, MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_STYLE};

const MIXER: &str = "voicemeeter8x64.exe";
const DLL: &str = "potatodeck_embed.dll";
/// Every edition of the mixer: only one of them runs at a time.
const EDITIONS: [&str; 6] = ["voicemeeter.exe", "voicemeeter_x64.exe", "voicemeeterpro.exe", "voicemeeterpro_x64.exe", "voicemeeter8.exe", MIXER];

fn say(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("PotatoDeck"), style | MB_SETFOREGROUND) == IDYES }
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(&wide[..wide.iter().position(|c| *c == 0).unwrap_or(wide.len())])
}

/// The folder a running program lies in.
fn folder_of(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut len) = ([0u16; MAX_PATH as usize * 4], MAX_PATH * 4);
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        read.ok()?;
        PathBuf::from(text(&buf)).parent().map(Path::to_path_buf)
    }
}

/// The mixer that runs from this folder, if one does.
fn running(folder: &Path) -> Option<u32> {
    unsafe {
        let list: HANDLE = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more && found.is_none() {
            let name = text(&entry.szExeFile).to_lowercase();
            // A mixer whose folder cannot be read counts: a second one could not start beside it anyway.
            if EDITIONS.contains(&name.as_str()) && folder_of(entry.th32ProcessID).map_or(true, |f| f.as_os_str().eq_ignore_ascii_case(folder)) {
                found = Some(entry.th32ProcessID);
            }
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
        found
    }
}

/// The interface is in that program already.
fn has_deck(pid: u32) -> bool {
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) else { return false };
        let mut entry = MODULEENTRY32W { dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32, ..Default::default() };
        let mut more = Module32FirstW(list, &mut entry).is_ok();
        let mut found = false;
        while more && !found {
            found = text(&entry.szModule).eq_ignore_ascii_case(DLL);
            more = Module32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
        found
    }
}

/// Asks the mixer to close by its own command, so that it saves its settings, and waits until it is gone.
fn shut_down(folder: &Path) -> bool {
    type Plain = unsafe extern "system" fn() -> i32;
    type Set = unsafe extern "system" fn(PCSTR, f32) -> i32;
    unsafe {
        let Ok(remote) = LoadLibraryW(&HSTRING::from(folder.join("VoicemeeterRemote64.dll").as_os_str())) else { return false };
        let (Some(login), Some(logout), Some(set)) =
            (GetProcAddress(remote, s!("VBVMR_Login")), GetProcAddress(remote, s!("VBVMR_Logout")), GetProcAddress(remote, s!("VBVMR_SetParameterFloat")))
        else {
            return false;
        };
        let (login, logout, set): (Plain, Plain, Set) = (std::mem::transmute(login), std::mem::transmute(logout), std::mem::transmute(set));
        if login() < 0 {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
        let asked = set(s!("Command.Shutdown"), 1.0) == 0;
        let start = Instant::now();
        while asked && running(folder).is_some() && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(200));
        }
        logout();
        running(folder).is_none()
    }
}

/// The folder of the settings and the logs: "PotatoDeck" in the user's documents.
fn data_folder() -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Documents, KF_FLAG_DEFAULT, None).ok()?;
        let folder = path.to_string().ok().map(|p| PathBuf::from(p).join("PotatoDeck"));
        windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as *const _));
        folder.filter(|f| std::fs::create_dir_all(f).is_ok())
    }
}

fn main() {
    if let Some(folder) = data_folder() {
        let _ = launch::LOG.set(folder.join("PotatoDeck.log"));
    }
    let Some(folder) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) else { return };
    let (target, dll) = (folder.join(MIXER), folder.join(DLL));
    if !target.exists() || !dll.exists() {
        say(&format!("{MIXER} and {DLL} have to be in the folder of this program:\n{}\n\nRun install.bat again.", folder.display()), MB_ICONWARNING);
        std::process::exit(2);
    }
    if let Some(pid) = running(&folder) {
        if has_deck(pid) {
            // A second start of the mixer only brings the running one to the front.
            let _ = std::process::Command::new(&target).current_dir(&folder).spawn();
            return;
        }
        let ask = "Voicemeeter is open with its original interface.\n\nClose it and open it with PotatoDeck? The sound stops for a few seconds.";
        if !say(ask, MB_YESNO | MB_ICONQUESTION) {
            return;
        }
        if !shut_down(&folder) {
            say("Voicemeeter did not close. Close it with Menu - Shut Down Voicemeeter, then open PotatoDeck again.", MB_ICONINFORMATION);
            std::process::exit(5);
        }
    }
    let target_args = std::env::args_os().skip(1).map(|a: std::ffi::OsString| AsRef::<OsStr>::as_ref(&a).to_string_lossy().into_owned()).collect();
    let code = launch::run(launch::Args { target, dll, cwd: Some(folder), wait: false, target_args });
    if code != 0 {
        say("Voicemeeter could not be started with PotatoDeck. The reason is in PotatoDeck.log, in the PotatoDeck folder of your documents.", MB_ICONWARNING);
    }
    std::process::exit(code);
}
