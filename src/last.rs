//! Notes in potatodeck_embed.log how the host ended: a crash (with its place), a normal end, or, when
//! neither line is there after a start line, a program ended from outside. No heap and no locks here.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

type Filter = unsafe extern "system" fn(*const Pointers) -> i32;
#[repr(C)]
struct Pointers {
    record: *const Record,
    context: *const c_void,
}
#[repr(C)]
struct Record {
    code: u32,
    flags: u32,
    next: *const Record,
    address: usize,
}
#[link(name = "kernel32")]
extern "system" {
    fn SetUnhandledExceptionFilter(filter: Option<Filter>) -> Option<Filter>;
    fn GetModuleHandleExA(flags: u32, address: *const u8, module: *mut usize) -> i32;
    fn GetModuleFileNameA(module: usize, name: *mut u8, size: u32) -> u32;
    fn GetCurrentThreadId() -> u32;
    fn WriteFile(file: isize, data: *const u8, len: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
}

static FILE: AtomicIsize = AtomicIsize::new(0);
static BEFORE: AtomicUsize = AtomicUsize::new(0);

/// A line put together on the stack.
struct Line([u8; 512], usize);
impl std::fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let n = text.len().min(self.0.len() - self.1);
        self.0[self.1..self.1 + n].copy_from_slice(&text.as_bytes()[..n]);
        self.1 += n;
        Ok(())
    }
}

fn put(text: std::fmt::Arguments) {
    let file = FILE.load(Ordering::Relaxed);
    if file != 0 {
        let mut line = Line([0; 512], 0);
        let _ = std::fmt::Write::write_fmt(&mut line, text);
        let mut written = 0;
        unsafe { WriteFile(file, line.0.as_ptr(), line.1 as u32, &mut written, std::ptr::null_mut()) };
    }
}

unsafe extern "system" fn crashed(info: *const Pointers) -> i32 {
    let record = &*(*info).record;
    let (mut module, mut name) = (0usize, [0u8; 260]);
    // 4 = by an address in it, 2 = its count stays
    let len = if GetModuleHandleExA(6, record.address as *const u8, &mut module) != 0 { GetModuleFileNameA(module, name.as_mut_ptr(), 260) } else { 0 };
    let name = std::str::from_utf8(&name[..(len as usize).min(260)]).unwrap_or("?");
    put(format_args!("CRASH {:#010x} at {name}+{:#x}, thread {}\n", record.code, record.address.wrapping_sub(module), GetCurrentThreadId()));
    // What the host had for this goes on as before.
    match BEFORE.load(Ordering::SeqCst) {
        0 => 0,
        before => std::mem::transmute::<usize, Filter>(before)(info),
    }
}

/// Called once, by the worker thread.
pub fn watch() {
    use std::os::windows::io::IntoRawHandle;
    let Some(path) = crate::embed::beside_dll("potatodeck_embed.log") else { return };
    let Ok(file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else { return };
    FILE.store(file.into_raw_handle() as isize, Ordering::SeqCst);
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    put(format_args!("[{secs}] started in process {}\n", std::process::id()));
    let before = unsafe { SetUnhandledExceptionFilter(Some(crashed)) };
    BEFORE.store(before.map_or(0, |f| f as usize), Ordering::SeqCst);
}

/// Called by DllMain when the process ends in the ordinary way.
pub fn ended() {
    put(format_args!("the process {} ended by itself (no crash)\n", std::process::id()));
}
