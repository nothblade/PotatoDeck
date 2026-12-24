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
//!
//! The embedded edition (inside a host process) follows a stricter rule, because its thread owns a child
//! of the host's window and must never stand still, and because a logout disturbs every other Remote
//! API program:
//!  * it never logs out and in on its own thread: a short-lived helper thread does it, and until that is
//!    done every call here answers "nothing" at once (`busy`); one-shot writes made meanwhile are queued
//!    and sent by the helper after the new login;
//!  * all-zero levels (ordinary silence) are never a reason for a new login;
//!  * two new logins are at least `EMBED_GAP` apart (`EMBED_DEAD_GAP` when a write was proved lost);
//!  * it never logs out when the deck goes away.

use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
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
    /// Something else than `base` was read since: the link takes writes. `base` is no sign of anything
    /// any more then; a fader moved to and fro passes over it again and again.
    alive: bool,
    /// How often it was repeated after a new login.
    retries: u8,
}

/// What a read of a written parameter means (see `Vm::check_link`).
#[derive(Debug, PartialEq)]
enum Verdict {
    /// It arrived, or is none of our business: no longer followed.
    Done,
    Wait,
    /// The write never arrived.
    Lost,
}

impl Pending {
    fn judge(&mut self, read: f32, now: Instant) -> Verdict {
        if same(read, self.value) {
            return Verdict::Done;
        }
        if !same(read, self.base) {
            self.alive = true;
        }
        if self.alive {
            return if now.duration_since(self.last) < GIVE_UP { Verdict::Wait } else { Verdict::Done };
        }
        if now.duration_since(self.first) < SETTLE {
            Verdict::Wait
        } else {
            Verdict::Lost
        }
    }
}

/// A one-shot write waiting for the helper thread's new login (embedded edition).
enum Job {
    Float(CString, f32),
    Text(CString, Vec<u16>),
    Script(CString),
}

struct Link {
    pending: Vec<Pending>,
    queue: Vec<Job>,
    last_login: Option<Instant>,
    /// A parameter Voicemeeter refuses to change even over a fresh login (a locked or limited control),
    /// and when that was found: further writes to it do not cause another login for a while.
    refused: Option<(CString, Instant)>,
    /// When something last showed that Voicemeeter serves this client (see `alive`).
    alive: Option<Instant>,
}

static LINK: Mutex<Link> = Mutex::new(Link { pending: Vec::new(), queue: Vec::new(), last_login: None, refused: None, alive: None });
/// Voicemeeter's type and version as last read, for the moments when nothing can be asked (0: never read).
static KIND: AtomicU32 = AtomicU32::new(0);
static VERSION: AtomicU32 = AtomicU32::new(0);
/// A helper thread is logging out and in (embedded edition): nothing else may call the Remote DLL.
static RENEWING: AtomicBool = AtomicBool::new(false);
/// A failed login was written to the log already.
static LOGIN_NOTED: AtomicBool = AtomicBool::new(false);

/// Embedded edition: the least time between two new logins, and the shorter one after a proved lost write.
const EMBED_GAP: Duration = Duration::from_secs(5);
const EMBED_DEAD_GAP: Duration = Duration::from_secs(2);

/// How long a write may take to show up in a read (measured: well under 100 ms on a live link).
const SETTLE: Duration = Duration::from_millis(250);
/// After this long without the written value showing up, something else changed the parameter: leave it.
const GIVE_UP: Duration = Duration::from_millis(700);
/// One-shot writes within this time of a login trust the link without logging in again.
const FRESH: Duration = Duration::from_millis(1500);
const REFUSED_FOR: Duration = Duration::from_secs(3);
/// Embedded edition: a sign of life this recent lets a one-shot write go out at once, without a new login.
const ALIVE: Duration = Duration::from_millis(300);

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
    /// With the environment variable PD_NO_LINK set, nothing is loaded and nobody logs in: the deck
    /// then draws with default values (for testing without touching a running Voicemeeter).
    pub fn connect() -> Option<Vm> {
        if std::env::var_os("PD_NO_LINK").is_some() {
            return None;
        }
        unsafe {
            // For tests of the embedded edition only (PD_EMBED_TEST set): PD_REMOTE_DLL names a stand-in
            // for the Remote DLL. The real one is then never loaded, also when the stand-in is missing.
            let module = match std::env::var("PD_REMOTE_DLL") {
                Ok(path) if crate::embed::testing() => LoadLibraryW(&HSTRING::from(path.as_str())).ok()?,
                _ => DLL_PATHS.iter().find_map(|p| LoadLibraryW(&HSTRING::from(*p)).ok())?,
            };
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
            let code = login();
            if code < 0 {
                if crate::embed::loaded() && !LOGIN_NOTED.swap(true, Ordering::Relaxed) {
                    crate::embed::log(&format!("the Remote API login answered {code}: no link (tried again later, at longer and longer intervals)"));
                }
                return None;
            }
            LINK.lock().unwrap_or_else(|e| e.into_inner()).last_login = Some(Instant::now());
            Some(vm)
        }
    }

    pub fn logout(&self) {
        unsafe { (self.logout)() };
    }

    /// True when Voicemeeter changed a parameter since the last call. Must be polled for reads to stay fresh.
    pub fn dirty(&self) -> bool {
        if self.busy() {
            return false;
        }
        unsafe { (self.dirty)() == 1 }
    }

    /// 1 = Voicemeeter, 2 = Banana, 3 = Potato. `None` while Voicemeeter is not running.
    pub fn kind(&self) -> Option<i32> {
        if self.busy() {
            return Some(KIND.load(Ordering::Relaxed) as i32).filter(|t| *t != 0);
        }
        let mut t = 0;
        let found = (unsafe { (self.vtype)(&mut t) } == 0).then_some(t);
        KIND.store(found.unwrap_or(0) as u32, Ordering::Relaxed);
        found
    }

    /// Voicemeeter's version as 0xAABBCCDD for a.b.c.d (3.1.3.0 = 0x03010300). `None` while it is not running.
    pub fn version(&self) -> Option<u32> {
        if self.busy() {
            return Some(VERSION.load(Ordering::Relaxed)).filter(|v| *v != 0);
        }
        let mut v = 0;
        let found = (unsafe { (self.version)(&mut v) } == 0).then_some(v as u32);
        VERSION.store(found.unwrap_or(0), Ordering::Relaxed);
        found
    }

    /// Call when a level has changed since the last look: a client that Voicemeeter has stopped serving
    /// sees every level stand still (measured), so this one is served and its writes are taken.
    pub fn alive(&self) {
        LINK.lock().unwrap_or_else(|e| e.into_inner()).alive = Some(Instant::now());
    }

    /// True while the helper thread is logging out and in (embedded edition only): every call answers
    /// "nothing" then, and the tick is skipped.
    pub fn busy(&self) -> bool {
        RENEWING.load(Ordering::Relaxed)
    }

    /// Logs out and in again and repeats every number not yet seen to arrive. Blocks for about 0.35 s.
    /// Standalone program only.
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

    /// Embedded edition: the same on a helper thread, so that the deck's thread (which owns a child of
    /// the host's window) never waits for it. `RENEWING` keeps every other call away from the DLL
    /// meanwhile. One-shot writes queued in `link.queue` are sent after the new login.
    /// False when the last login is less than `gap` ago: nothing is done then.
    fn renew_apart(&self, link: &mut Link, gap: Duration) -> bool {
        if self.busy() {
            return true;
        }
        if link.last_login.is_some_and(|t| t.elapsed() < gap) {
            return false;
        }
        RENEWING.store(true, Ordering::SeqCst);
        // Counted from now, also when the helper fails.
        link.last_login = Some(Instant::now());
        let vm = *self;
        let started = std::thread::Builder::new().name("deck link".into()).spawn(move || {
            let done = std::panic::catch_unwind(move || unsafe {
                (vm.logout)();
                let code = (vm.login)();
                if code < 0 && !LOGIN_NOTED.swap(true, Ordering::Relaxed) {
                    crate::embed::log(&format!("the Remote API login after a logout answered {code}"));
                }
                loop {
                    let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
                    if link.queue.is_empty() {
                        for p in &mut link.pending {
                            (vm.set_f)(p.name.as_ptr(), p.value);
                            p.first = Instant::now();
                            p.last = p.first;
                            p.retries += 1;
                        }
                        link.last_login = Some(Instant::now());
                        RENEWING.store(false, Ordering::SeqCst);
                        break;
                    }
                    let jobs = std::mem::take(&mut link.queue);
                    drop(link);
                    for job in jobs {
                        match job {
                            Job::Float(name, value) => (vm.set_f)(name.as_ptr(), value),
                            Job::Text(name, text) => (vm.set_w)(name.as_ptr(), text.as_ptr()),
                            Job::Script(text) => (vm.script)(text.as_ptr()),
                        };
                    }
                }
            });
            if done.is_err() {
                RENEWING.store(false, Ordering::SeqCst);
            }
        });
        if started.is_err() {
            RENEWING.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Before a write whose arrival cannot be checked: makes sure this client's writes are being taken,
    /// by logging in again unless that was done a moment ago. Standalone program only.
    fn fresh(&self) {
        let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
        if link.last_login.map_or(true, |t| t.elapsed() > FRESH) {
            self.relogin(&mut link);
        }
    }

    /// A write whose arrival cannot be checked. The standalone program logs in again first when the
    /// last login is not fresh (see the top of this file) and reports whether Voicemeeter accepted the
    /// write. The embedded edition hands the write to the helper thread when a new login is due or
    /// running (and then reports true), and sends it at once otherwise: also when the link has just
    /// shown that it is served, however old its login is.
    fn one_shot(&self, job: Job) -> bool {
        if crate::embed::loaded() {
            let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
            if self.busy() {
                link.queue.push(job);
                return true;
            }
            let served = link.alive.is_some_and(|t| t.elapsed() < ALIVE);
            if !served && link.last_login.map_or(true, |t| t.elapsed() > EMBED_GAP) {
                link.queue.push(job);
                if self.renew_apart(&mut link, EMBED_GAP) {
                    return true;
                }
                // No helper thread could be started: sent over the link as it is.
                let Some(job) = link.queue.pop() else { return false };
                return self.send(&job);
            }
            drop(link);
            return self.send(&job);
        }
        self.fresh();
        self.send(&job)
    }

    fn send(&self, job: &Job) -> bool {
        unsafe {
            match job {
                Job::Float(name, value) => (self.set_f)(name.as_ptr(), *value) == 0,
                Job::Text(name, text) => (self.set_w)(name.as_ptr(), text.as_ptr()) == 0,
                Job::Script(text) => (self.script)(text.as_ptr()) == 0,
            }
        }
    }

    /// Writes a string parameter (a device name, a file path). True when Voicemeeter accepted it.
    pub fn set_string(&self, name: &str, value: &str) -> bool {
        let name = CString::new(name).unwrap_or_default();
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        self.one_shot(Job::Text(name, wide))
    }

    /// Writes a command by parameter name (`Command.*`). True when Voicemeeter accepted it.
    pub fn set_named(&self, name: &str, value: f32) -> bool {
        self.one_shot(Job::Float(CString::new(name).unwrap_or_default(), value))
    }

    pub fn get_named(&self, name: &str) -> Option<f32> {
        self.get(&CString::new(name).unwrap_or_default())
    }

    pub fn get(&self, name: &CStr) -> Option<f32> {
        if self.busy() {
            return None;
        }
        let mut v = 0.0;
        (unsafe { (self.get_f)(name.as_ptr(), &mut v) } == 0).then_some(v)
    }

    pub fn get_string(&self, name: &str) -> String {
        let name = CString::new(name).unwrap_or_default();
        // The API asks for room for 512 characters.
        let mut buf = [0u16; 1024];
        if self.busy() {
            return String::new();
        }
        unsafe {
            if (self.get_w)(name.as_ptr(), buf.as_mut_ptr()) != 0 {
                return String::new();
            }
        }
        wide_to_string(&buf)
    }

    /// Writes a number that Voicemeeter keeps (a gain, a switch). `check_link` verifies it arrived.
    pub fn set(&self, name: &CStr, value: f32) {
        let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
        // A new login is running: a value already being followed is sent by the helper after it; any
        // other is sent with the one-shot writes.
        if self.busy() {
            match link.pending.iter_mut().find(|p| p.name.as_c_str() == name) {
                Some(p) => p.value = value,
                None => link.queue.push(Job::Float(name.to_owned(), value)),
            }
            return;
        }
        let now = Instant::now();
        match link.pending.iter_mut().find(|p| p.name.as_c_str() == name) {
            Some(p) => {
                p.value = value;
                p.last = now;
            }
            None => {
                if let Some(base) = self.get(name) {
                    link.pending.push(Pending { name: name.to_owned(), value, base, first: now, last: now, alive: false, retries: 0 });
                }
            }
        }
        unsafe { (self.set_f)(name.as_ptr(), value) };
    }

    /// Writes a one-shot command (transport buttons): its value does not read back.
    pub fn fire(&self, name: &CStr) {
        self.one_shot(Job::Float(name.to_owned(), 1.0));
    }

    /// Call on every tick, after `dirty`. Reads back what `set` wrote. A value that is still exactly what
    /// it was before the write, a moment after it, means Voicemeeter is not taking this client's writes
    /// (see the top of this file): log in again and repeat the writes. A value that is neither the old
    /// nor the written one was changed by someone else (or adjusted by Voicemeeter) and is left alone.
    pub fn check_link(&self) {
        if self.busy() {
            return;
        }
        let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
        if link.pending.is_empty() {
            return;
        }
        if link.refused.as_ref().is_some_and(|r| r.1.elapsed() > REFUSED_FOR) {
            link.refused = None;
        }
        let known = link.refused.as_ref().map(|r| r.0.clone());
        let mut dead = false;
        let mut refused = None;
        let now = Instant::now();
        link.pending.retain_mut(|p| {
            let Some(v) = self.get(&p.name) else { return false };
            match p.judge(v, now) {
                Verdict::Done => return false,
                Verdict::Wait => return true,
                Verdict::Lost => {}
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
            if crate::embed::loaded() {
                self.renew_apart(&mut link, EMBED_DEAD_GAP);
            } else {
                self.relogin(&mut link);
            }
        }
    }

    /// Runs a parameter script, e.g. `Strip[5].AppGain=("Discord", 0.5);`. True when Voicemeeter accepted it.
    pub fn script(&self, text: &str) -> bool {
        self.one_shot(Job::Script(CString::new(text).unwrap_or_default()))
    }

    /// Like level, with the API's return code (0 = fine): a diagnostic for a dead link.
    /// Logs out and in again: a fresh link.
    pub fn renew(&self) {
        let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
        if crate::embed::loaded() {
            self.renew_apart(&mut link, EMBED_GAP);
        } else {
            self.relogin(&mut link);
        }
    }

    pub fn level_code(&self, kind: i32, channel: i32) -> (i32, f32) {
        let mut v = 0.0;
        if self.busy() {
            return (-1, 0.0);
        }
        let code = unsafe { (self.level)(kind, channel, &mut v) };
        (code, v)
    }

    /// kind: 1 = input strips after the fader, 3 = buses. Linear amplitude.
    pub fn level(&self, kind: i32, channel: i32) -> f32 {
        let mut v = 0.0;
        if self.busy() {
            return v;
        }
        unsafe { (self.level)(kind, channel, &mut v) };
        v
    }

    pub fn devices(&self, output: bool) -> Vec<Device> {
        let (count, desc) = if output { (self.out_count, self.out_desc) } else { (self.in_count, self.in_desc) };
        let mut list = Vec::new();
        if self.busy() {
            return list;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn written(value: f32, base: f32, at: Instant) -> Pending {
        Pending { name: CString::default(), value, base, first: at, last: at, alive: false, retries: 0 }
    }

    #[test]
    fn a_value_that_never_left_its_place_is_lost() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        assert_eq!(p.judge(0.0, t + SETTLE / 2), Verdict::Wait);
        assert_eq!(p.judge(0.0, t + SETTLE), Verdict::Lost);
        assert_eq!(p.judge(-10.0, t + SETTLE), Verdict::Done);
    }

    #[test]
    fn passing_over_the_first_value_again_is_no_dead_link() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        assert_eq!(p.judge(-4.0, t + SETTLE / 5), Verdict::Wait);
        // Still being dragged, a second later: back over the value it began at.
        p.value = 3.0;
        p.last = t + SETTLE * 4;
        assert_eq!(p.judge(0.0, t + SETTLE * 4), Verdict::Wait);
        assert_eq!(p.judge(3.0, t + SETTLE * 4), Verdict::Done);
    }

    #[test]
    fn a_value_changed_by_someone_else_is_left_alone_in_the_end() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        assert_eq!(p.judge(5.0, t + GIVE_UP / 2), Verdict::Wait);
        assert_eq!(p.judge(5.0, t + GIVE_UP), Verdict::Done);
    }
}
