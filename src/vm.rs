//! Thin binding to VoicemeeterRemote64.dll (the official Voicemeeter Remote API).
//! The DLL is loaded at run time from the Voicemeeter install folder, so nothing is linked at build time.
//!
//! One thing the API does not document, measured on Voicemeeter Potato 3.1.3.0: when ANOTHER Remote API
//! client logs out, Voicemeeter silently stops taking this client's writes. They still return success,
//! and reads keep working. Logging out and in again repairs it (a second login alone does not; it
//! returns -2), and takes about 0.35 s. Nothing reports that state, so:
//!  * numbers written with `set` are read back by `check_link`; a write that left the value exactly where
//!    it was means the link is dead: log in again and repeat every write not yet seen to arrive;
//!  * writes that cannot be read back (commands, scripts, strings) log in again first, see `fresh`.

use std::ffi::{c_char, CStr, CString};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::core::{HSTRING, PCSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type FnVoid = unsafe extern "system" fn() -> i32;
type FnGetF = unsafe extern "system" fn(*const c_char, *mut f32) -> i32;
type FnGetW = unsafe extern "system" fn(*const c_char, *mut u16) -> i32;
type FnSetF = unsafe extern "system" fn(*const c_char, f32) -> i32;
type FnScript = unsafe extern "system" fn(*const c_char) -> i32;
type FnLevel = unsafe extern "system" fn(i32, i32, *mut f32) -> i32;
type FnType = unsafe extern "system" fn(*mut i32) -> i32;
type FnSetW = unsafe extern "system" fn(*const c_char, *const u16) -> i32;
type FnDevDesc = unsafe extern "system" fn(i32, *mut i32, *mut u16, *mut u16) -> i32;

const DLL_PATHS: [&str; 2] = [
    r"C:\Program Files (x86)\VB\Voicemeeter\VoicemeeterRemote64.dll",
    r"C:\Program Files\VB\Voicemeeter\VoicemeeterRemote64.dll",
];

// Copy, so the EQ editor window can share the one logged-in binding.
// Text goes through the wide-character (UTF-16) functions, so names outside the ANSI code page survive.
#[derive(Clone, Copy)]
pub struct Vm {
    login: FnVoid,
    logout: FnVoid,
    dirty: FnVoid,
    get_f: FnGetF,
    get_w: FnGetW,
    set_f: FnSetF,
    script: FnScript,
    level: FnLevel,
    vtype: FnType,
    version: FnType,
    set_w: FnSetW,
    in_count: FnVoid,
    in_desc: FnDevDesc,
    out_count: FnVoid,
    out_desc: FnDevDesc,
}

/// A number written with `Vm::set` that has not been seen to arrive yet.
struct Pending {
    name: CString,
    /// The newest value written.
    value: f32,
    /// What Voicemeeter reported just before the first write of this run.
    base: f32,
    /// First and newest write of this run.
    first: Instant,
    last: Instant,
    /// How often it was repeated after a new login.
    retries: u8,
}

struct Link {
    pending: Vec<Pending>,
    last_login: Option<Instant>,
    /// A parameter Voicemeeter refuses to change even over a fresh login (a locked or limited control),
    /// and when that was found: further writes to it do not cause another login for a while.
    refused: Option<(CString, Instant)>,
}

static LINK: Mutex<Link> = Mutex::new(Link { pending: Vec::new(), last_login: None, refused: None });

/// How long a write may take to show up in a read (measured: well under 100 ms on a live link).
const SETTLE: Duration = Duration::from_millis(250);
/// After this long without the written value showing up, something else changed the parameter: leave it.
const GIVE_UP: Duration = Duration::from_millis(700);
/// One-shot writes within this time of a login trust the link without logging in again.
const FRESH: Duration = Duration::from_millis(1500);
const REFUSED_FOR: Duration = Duration::from_secs(3);

fn same(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.0005 * (1.0 + a.abs().max(b.abs()))
}

pub struct Device {
    /// "wdm", "mme", "ks" or "asio": the suffix of the `device.*` parameter that selects it.
    pub driver: &'static str,
    pub name: String,
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

impl Vm {
    /// Loads the DLL and logs in. `None` when Voicemeeter is not installed.
    pub fn connect() -> Option<Vm> {
        unsafe {
            let module = DLL_PATHS.iter().find_map(|p| LoadLibraryW(&HSTRING::from(*p)).ok())?;
            macro_rules! sym {
                ($name:literal) => {
                    std::mem::transmute(GetProcAddress(module, PCSTR(concat!($name, "\0").as_ptr()))?)
                };
            }
            let login: FnVoid = sym!("VBVMR_Login");
            let vm = Vm {
                login,
                logout: sym!("VBVMR_Logout"),
                dirty: sym!("VBVMR_IsParametersDirty"),
                get_f: sym!("VBVMR_GetParameterFloat"),
                get_w: sym!("VBVMR_GetParameterStringW"),
                set_f: sym!("VBVMR_SetParameterFloat"),
                script: sym!("VBVMR_SetParameters"),
                level: sym!("VBVMR_GetLevel"),
                vtype: sym!("VBVMR_GetVoicemeeterType"),
                version: sym!("VBVMR_GetVoicemeeterVersion"),
                set_w: sym!("VBVMR_SetParameterStringW"),
                in_count: sym!("VBVMR_Input_GetDeviceNumber"),
                in_desc: sym!("VBVMR_Input_GetDeviceDescW"),
                out_count: sym!("VBVMR_Output_GetDeviceNumber"),
                out_desc: sym!("VBVMR_Output_GetDeviceDescW"),
            };
            // 0 = connected, 1 = connected but Voicemeeter is not running yet. Negative = no link.
            if login() < 0 {
                return None;
            }
            LINK.lock().unwrap().last_login = Some(Instant::now());
            Some(vm)
        }
    }

    pub fn logout(&self) {
        unsafe { (self.logout)() };
    }

    /// True when Voicemeeter changed a parameter since the last call. Must be polled for reads to stay fresh.
    pub fn dirty(&self) -> bool {
        unsafe { (self.dirty)() == 1 }
    }

    /// 1 = Voicemeeter, 2 = Banana, 3 = Potato. `None` while Voicemeeter is not running.
    pub fn kind(&self) -> Option<i32> {
        let mut t = 0;
        (unsafe { (self.vtype)(&mut t) } == 0).then_some(t)
    }

    /// Voicemeeter's version as 0xAABBCCDD for a.b.c.d (3.1.3.0 = 0x03010300). `None` while it is not running.
    pub fn version(&self) -> Option<u32> {
        let mut v = 0;
        (unsafe { (self.version)(&mut v) } == 0).then_some(v as u32)
    }

    /// Logs out and in again and repeats every number not yet seen to arrive. Blocks for about 0.35 s.
    fn relogin(&self, link: &mut Link) {
        unsafe {
            (self.logout)();
            (self.login)();
            for p in &mut link.pending {
                (self.set_f)(p.name.as_ptr(), p.value);
                p.first = Instant::now();
                p.last = p.first;
                p.retries += 1;
            }
        }
        link.last_login = Some(Instant::now());
    }

    /// Before a write whose arrival cannot be checked: makes sure this client's writes are being taken,
    /// by logging in again unless that was done a moment ago.
    fn fresh(&self) {
        let mut link = LINK.lock().unwrap();
        if link.last_login.map_or(true, |t| t.elapsed() > FRESH) {
            self.relogin(&mut link);
        }
    }

    /// Writes a string parameter (a device name, a file path). True when Voicemeeter accepted it.
    pub fn set_string(&self, name: &str, value: &str) -> bool {
        self.fresh();
        let name = CString::new(name).unwrap();
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { (self.set_w)(name.as_ptr(), wide.as_ptr()) == 0 }
    }

    /// Writes a command by parameter name (`Command.*`). True when Voicemeeter accepted it.
    pub fn set_named(&self, name: &str, value: f32) -> bool {
        self.fresh();
        let name = CString::new(name).unwrap();
        unsafe { (self.set_f)(name.as_ptr(), value) == 0 }
    }

    pub fn get_named(&self, name: &str) -> Option<f32> {
        self.get(&CString::new(name).unwrap())
    }

    pub fn get(&self, name: &CStr) -> Option<f32> {
        let mut v = 0.0;
        (unsafe { (self.get_f)(name.as_ptr(), &mut v) } == 0).then_some(v)
    }

    pub fn get_string(&self, name: &str) -> String {
        let name = CString::new(name).unwrap();
        // The API asks for room for 512 characters.
        let mut buf = [0u16; 1024];
        unsafe {
            if (self.get_w)(name.as_ptr(), buf.as_mut_ptr()) != 0 {
                return String::new();
            }
        }
        wide_to_string(&buf)
    }

    /// Writes a number that Voicemeeter keeps (a gain, a switch). `check_link` verifies it arrived.
    pub fn set(&self, name: &CStr, value: f32) {
        let mut link = LINK.lock().unwrap();
        let now = Instant::now();
        match link.pending.iter_mut().find(|p| p.name.as_c_str() == name) {
            Some(p) => {
                p.value = value;
                p.last = now;
            }
            None => {
                if let Some(base) = self.get(name) {
                    link.pending.push(Pending { name: name.to_owned(), value, base, first: now, last: now, retries: 0 });
                }
            }
        }
        unsafe { (self.set_f)(name.as_ptr(), value) };
    }

    /// Writes a one-shot command (transport buttons): its value does not read back.
    pub fn fire(&self, name: &CStr) {
        self.fresh();
        unsafe { (self.set_f)(name.as_ptr(), 1.0) };
    }

    /// Call on every tick, after `dirty`. Reads back what `set` wrote. A value that is still exactly what
    /// it was before the write, a moment after it, means Voicemeeter is not taking this client's writes
    /// (see the top of this file): log in again and repeat the writes. A value that is neither the old
    /// nor the written one was changed by someone else (or adjusted by Voicemeeter) and is left alone.
    pub fn check_link(&self) {
        let mut link = LINK.lock().unwrap();
        if link.pending.is_empty() {
            return;
        }
        if link.refused.as_ref().is_some_and(|r| r.1.elapsed() > REFUSED_FOR) {
            link.refused = None;
        }
        let known = link.refused.as_ref().map(|r| r.0.clone());
        let mut dead = false;
        let mut refused = None;
        link.pending.retain(|p| {
            let Some(v) = self.get(&p.name) else { return false };
            if same(v, p.value) {
                return false;
            }
            if !same(v, p.base) {
                return p.last.elapsed() < GIVE_UP;
            }
            if p.first.elapsed() < SETTLE {
                return true;
            }
            // A control Voicemeeter is known to refuse just now is no reason for a new login.
            if known.as_ref() == Some(&p.name) {
                return false;
            }
            // Repeated over two fresh logins and still not taken: Voicemeeter refuses this value.
            if p.retries >= 2 {
                refused = Some(p.name.clone());
                return false;
            }
            dead = true;
            true
        });
        if let Some(name) = refused {
            link.refused = Some((name, Instant::now()));
        }
        if dead {
            self.relogin(&mut link);
        }
    }

    /// Runs a parameter script, e.g. `Strip[5].AppGain=("Discord", 0.5);`. True when Voicemeeter accepted it.
    pub fn script(&self, text: &str) -> bool {
        self.fresh();
        let text = CString::new(text).unwrap();
        unsafe { (self.script)(text.as_ptr()) == 0 }
    }

    /// Like level, with the API's return code (0 = fine): a diagnostic for a dead link.
    /// Logs out and in again: a fresh link.
    pub fn renew(&self) {
        let mut link = LINK.lock().unwrap();
        self.relogin(&mut link);
    }

    pub fn level_code(&self, kind: i32, channel: i32) -> (i32, f32) {
        let mut v = 0.0;
        let code = unsafe { (self.level)(kind, channel, &mut v) };
        (code, v)
    }

    /// kind: 1 = input strips after the fader, 3 = buses. Linear amplitude.
    pub fn level(&self, kind: i32, channel: i32) -> f32 {
        let mut v = 0.0;
        unsafe { (self.level)(kind, channel, &mut v) };
        v
    }

    pub fn devices(&self, output: bool) -> Vec<Device> {
        let (count, desc) = if output { (self.out_count, self.out_desc) } else { (self.in_count, self.in_desc) };
        let mut list = Vec::new();
        unsafe {
            for i in 0..count() {
                let mut kind = 0;
                let mut name = [0u16; 512];
                let mut id = [0u16; 512];
                if desc(i, &mut kind, name.as_mut_ptr(), id.as_mut_ptr()) != 0 {
                    continue;
                }
                let driver = match kind {
                    1 => "mme",
                    3 => "wdm",
                    4 => "ks",
                    5 => "asio",
                    _ => continue,
                };
                list.push(Device { driver, name: wide_to_string(&name) });
            }
        }
        list
    }
}
