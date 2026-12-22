// pd-launch: start a target program with one of our DLLs mapped into it
// from the very beginning, without altering the target's exe file on disk.
//
// It creates the target process suspended, writes the DLL path into the
// target's address space, runs LoadLibraryW there via a remote thread,
// confirms the module really loaded, and only then resumes the target.

use std::ffi::{c_void, OsStr};
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::exit;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, HMODULE, WAIT_OBJECT_0};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleFileNameExW, LIST_MODULES_ALL,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateProcessW, CreateRemoteThread, GetExitCodeProcess, GetExitCodeThread, ResumeThread,
    TerminateProcess, WaitForSingleObject, CREATE_SUSPENDED, LPTHREAD_START_ROUTINE,
    PROCESS_INFORMATION, STARTUPINFOW,
};

// Machine value for a 64-bit (AMD64) PE image.
const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;

/// Build a NUL-terminated wide (UTF-16) string for Win32 calls.
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Return the path of our own log file, sitting next to pd-launch.exe.
fn log_path() -> PathBuf {
    match std::env::current_exe() {
        Ok(exe) => {
            let mut p = exe.clone();
            p.set_file_name("pd-launch.log");
            p
        }
        // Fall back to the current directory if we cannot find our exe.
        Err(_) => PathBuf::from("pd-launch.log"),
    }
}

/// Append one timestamped line to the log file and echo it to stderr.
fn log(msg: &str) {
    let t = unsafe { GetLocalTime() };
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    let line = format!("{} {}\n", stamp, msg);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path()) {
        let _ = f.write_all(line.as_bytes());
    }
    eprint!("{}", line);
}

/// Read the PE header and confirm the file is a 64-bit image.
/// Returns Ok(true) for AMD64, Ok(false) for any other valid PE, and
/// Err for an unreadable or malformed file.
fn is_64bit_pe(path: &Path) -> Result<bool, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("cannot open: {}", e))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)
        .map_err(|e| format!("cannot read: {}", e))?;

    // DOS header: "MZ" magic, and e_lfanew (offset to the PE header) at 0x3C.
    if buf.len() < 0x40 || buf[0] != b'M' || buf[1] != b'Z' {
        return Err("not an MZ/PE file".into());
    }
    let e_lfanew = u32::from_le_bytes([buf[0x3C], buf[0x3D], buf[0x3E], buf[0x3F]]) as usize;

    // PE signature "PE\0\0" followed by the COFF header (Machine is its first field).
    if e_lfanew + 6 > buf.len() {
        return Err("PE header offset out of range".into());
    }
    if &buf[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return Err("missing PE signature".into());
    }
    let machine = u16::from_le_bytes([buf[e_lfanew + 4], buf[e_lfanew + 5]]);
    Ok(machine == IMAGE_FILE_MACHINE_AMD64)
}

struct Args {
    target: PathBuf,
    dll: PathBuf,
    cwd: Option<PathBuf>,
    wait: bool,
    target_args: Vec<String>,
}

fn parse_args() -> Result<Args, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.len() < 2 {
        return Err(
            "usage: pd-launch.exe <target.exe> <dll path> [--cwd <dir>] [--wait] [-- args...]"
                .into(),
        );
    }
    let target = PathBuf::from(&raw[0]);
    let dll = PathBuf::from(&raw[1]);
    let mut cwd = None;
    let mut wait = false;
    let mut target_args = Vec::new();

    let mut i = 2;
    while i < raw.len() {
        match raw[i].as_str() {
            "--cwd" => {
                i += 1;
                if i >= raw.len() {
                    return Err("--cwd needs a directory".into());
                }
                cwd = Some(PathBuf::from(&raw[i]));
            }
            "--wait" => wait = true,
            "--" => {
                target_args = raw[i + 1..].to_vec();
                break;
            }
            other => return Err(format!("unknown option: {}", other)),
        }
        i += 1;
    }

    Ok(Args {
        target,
        dll,
        cwd,
        wait,
        target_args,
    })
}

/// Enumerate the target's loaded modules and return true if `dll` is among
/// them. Comparison is on the canonical path first, then the file name, both
/// case-insensitively (Windows paths are not case sensitive).
fn module_is_loaded(proc: HANDLE, dll: &Path) -> bool {
    let want_full = dll
        .to_string_lossy()
        .to_lowercase()
        .replace('/', "\\");
    let want_name = dll
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    let mut mods: Vec<HMODULE> = vec![HMODULE::default(); 1024];
    let mut needed: u32 = 0;
    let ok = unsafe {
        EnumProcessModulesEx(
            proc,
            mods.as_mut_ptr(),
            (mods.len() * std::mem::size_of::<HMODULE>()) as u32,
            &mut needed,
            LIST_MODULES_ALL,
        )
    };
    if ok.is_err() {
        return false;
    }
    let count = (needed as usize / std::mem::size_of::<HMODULE>()).min(mods.len());

    for &m in &mods[..count] {
        let mut name = [0u16; 1024];
        let len = unsafe { GetModuleFileNameExW(proc, m, &mut name) };
        if len == 0 {
            continue;
        }
        let s = String::from_utf16_lossy(&name[..len as usize])
            .to_lowercase()
            .replace('/', "\\");
        if s == want_full || (!want_name.is_empty() && s.ends_with(&want_name)) {
            return true;
        }
    }
    false
}

fn main() {
    let code = run();
    exit(code);
}

fn run() -> i32 {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            log(&format!("ERROR {}", e));
            return 2;
        }
    };

    // 1. Resolve both paths to absolute; missing file -> exit 2.
    let target = match std::fs::canonicalize(&args.target) {
        Ok(p) => strip_unc(p),
        Err(_) => {
            log(&format!(
                "ERROR target not found: {}",
                args.target.display()
            ));
            return 2;
        }
    };
    let dll = match std::fs::canonicalize(&args.dll) {
        Ok(p) => strip_unc(p),
        Err(_) => {
            log(&format!("ERROR dll not found: {}", args.dll.display()));
            return 2;
        }
    };
    log(&format!(
        "start: target={} dll={}",
        target.display(),
        dll.display()
    ));

    // Determine the working directory (default: the target's own folder).
    let cwd = match &args.cwd {
        Some(c) => match std::fs::canonicalize(c) {
            Ok(p) => strip_unc(p),
            Err(_) => {
                log(&format!("ERROR --cwd not found: {}", c.display()));
                return 2;
            }
        },
        None => target
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".")),
    };

    // 2. Both files must be 64-bit PE images; otherwise exit 3.
    for (label, p) in [("target", &target), ("dll", &dll)] {
        match is_64bit_pe(p) {
            Ok(true) => log(&format!("{} is a 64-bit PE", label)),
            Ok(false) => {
                log(&format!("ERROR {} is not 64-bit: {}", label, p.display()));
                return 3;
            }
            Err(e) => {
                log(&format!("ERROR {} PE check failed: {} ({})", label, e, p.display()));
                return 3;
            }
        }
    }

    // 3. Create the target process suspended.
    let mut cmdline = wide(OsStr::new(&build_cmdline(&target, &args.target_args)));
    let cwd_w = wide(cwd.as_os_str());
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();

    let created = unsafe {
        CreateProcessW(
            PCWSTR::null(),
            PWSTR(cmdline.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_SUSPENDED,
            None,
            PCWSTR(cwd_w.as_ptr()),
            &si,
            &mut pi,
        )
    };
    if created.is_err() {
        log(&format!(
            "ERROR CreateProcessW failed: {:?}",
            unsafe { GetLastError() }
        ));
        return 4;
    }
    let pid = pi.dwProcessId;
    log(&format!("created suspended pid {}", pid));

    // From here on, on any failure we terminate the suspended process (nothing
    // has executed inside it yet) and close handles. inject() does the work.
    let injected = inject(pi.hProcess, &dll, pid);

    let result = match injected {
        Ok(()) => {
            // 4b. Loading worked: resume the main thread.
            let r = unsafe { ResumeThread(pi.hThread) };
            if r == u32::MAX {
                log(&format!(
                    "ERROR ResumeThread failed: {:?}",
                    unsafe { GetLastError() }
                ));
                unsafe {
                    let _ = TerminateProcess(pi.hProcess, 4);
                }
                4
            } else {
                let dll_name = dll
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let msg = format!("started pid {} with {} loaded", pid, dll_name);
                log(&msg);
                println!("{}", msg);

                if args.wait {
                    // Wait for the target to exit and return its exit code.
                    unsafe { WaitForSingleObject(pi.hProcess, u32::MAX) };
                    let mut ec: u32 = 0;
                    let _ = unsafe { GetExitCodeProcess(pi.hProcess, &mut ec) };
                    log(&format!("target pid {} exited with code {}", pid, ec));
                    ec as i32
                } else {
                    0
                }
            }
        }
        Err(why) => {
            // 4a. Loading failed: terminate the still-suspended target.
            log(&format!("ERROR injection failed: {}", why));
            unsafe {
                let _ = TerminateProcess(pi.hProcess, 4);
            }
            log(&format!("terminated suspended pid {}", pid));
            4
        }
    };

    unsafe {
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);
    }
    result
}

/// Perform the remote LoadLibraryW injection into the suspended process and
/// verify the module is loaded. Buffer is always freed before returning.
fn inject(proc: HANDLE, dll: &Path, pid: u32) -> Result<(), String> {
    let dll_w = wide(dll.as_os_str());
    let bytes = dll_w.len() * std::mem::size_of::<u16>();

    // VirtualAllocEx a buffer in the target for the wide DLL path.
    let remote = unsafe {
        VirtualAllocEx(
            proc,
            None,
            bytes,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if remote.is_null() {
        return Err(format!("VirtualAllocEx failed: {:?}", unsafe {
            GetLastError()
        }));
    }
    log(&format!("allocated {} bytes in pid {}", bytes, pid));

    // Everything from here must free `remote` on the way out.
    let r = inject_inner(proc, remote, &dll_w, bytes, dll, pid);

    unsafe {
        let _ = VirtualFreeEx(proc, remote, 0, MEM_RELEASE);
    }
    log("freed remote buffer");
    r
}

fn inject_inner(
    proc: HANDLE,
    remote: *mut c_void,
    dll_w: &[u16],
    bytes: usize,
    dll: &Path,
    pid: u32,
) -> Result<(), String> {
    // WriteProcessMemory the wide DLL path into the remote buffer.
    let mut written: usize = 0;
    let wr = unsafe {
        WriteProcessMemory(
            proc,
            remote,
            dll_w.as_ptr() as *const c_void,
            bytes,
            Some(&mut written),
        )
    };
    if wr.is_err() || written != bytes {
        return Err(format!(
            "WriteProcessMemory failed: {:?} (wrote {}/{})",
            unsafe { GetLastError() },
            written,
            bytes
        ));
    }
    log("wrote DLL path into target");

    // Resolve LoadLibraryW in our own kernel32; the same base is shared by
    // every process of the same bitness, so the address is valid remotely.
    let k32 = unsafe { GetModuleHandleW(PCWSTR(wide(OsStr::new("kernel32.dll")).as_ptr())) }
        .map_err(|e| format!("GetModuleHandleW(kernel32) failed: {:?}", e))?;
    let load_lib = unsafe { GetProcAddress(k32, windows::core::s!("LoadLibraryW")) };
    let load_lib = match load_lib {
        Some(p) => p,
        None => return Err("GetProcAddress(LoadLibraryW) returned null".into()),
    };
    // Reinterpret the function pointer as a thread start routine.
    let start: LPTHREAD_START_ROUTINE =
        Some(unsafe { std::mem::transmute::<_, unsafe extern "system" fn(*mut c_void) -> u32>(load_lib) });

    // CreateRemoteThread to run LoadLibraryW(remote path).
    let thread = unsafe {
        CreateRemoteThread(proc, None, 0, start, Some(remote), 0, None)
    }
    .map_err(|e| format!("CreateRemoteThread failed: {:?}", e))?;
    log("created remote thread on LoadLibraryW");

    // Wait up to 15 seconds for the loader thread to finish.
    let waited = unsafe { WaitForSingleObject(thread, 15_000) };
    if waited != WAIT_OBJECT_0 {
        unsafe {
            let _ = CloseHandle(thread);
        }
        return Err(format!(
            "remote thread did not finish (WaitForSingleObject returned {:?})",
            waited
        ));
    }

    // The thread exit code holds the low 32 bits of the returned HMODULE.
    // Zero means LoadLibraryW failed inside the target.
    let mut exit_code: u32 = 0;
    let _ = unsafe { GetExitCodeThread(thread, &mut exit_code) };
    unsafe {
        let _ = CloseHandle(thread);
    }
    log(&format!("remote LoadLibraryW thread exit code 0x{:08X}", exit_code));
    if exit_code == 0 {
        return Err("LoadLibraryW returned NULL inside the target".into());
    }

    // Verify the module is genuinely present in the target's module list.
    if module_is_loaded(proc, dll) {
        log(&format!("verified {} is loaded in pid {}", dll.display(), pid));
        Ok(())
    } else {
        Err("module not found in target after load".into())
    }
}

/// Build the target command line: a quoted exe path plus any passthrough args.
fn build_cmdline(target: &Path, args: &[String]) -> String {
    let mut s = String::new();
    s.push('"');
    s.push_str(&target.to_string_lossy());
    s.push('"');
    for a in args {
        s.push(' ');
        // Quote arguments that contain spaces so the target parses them as one.
        if a.contains(' ') && !a.starts_with('"') {
            s.push('"');
            s.push_str(a);
            s.push('"');
        } else {
            s.push_str(a);
        }
    }
    s
}

/// std::fs::canonicalize returns a `\\?\` extended-length prefix on Windows;
/// strip it so the paths we log and hand to Win32 look ordinary.
fn strip_unc(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}
