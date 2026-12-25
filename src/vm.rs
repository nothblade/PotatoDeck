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
    /// When the newest value was asked for; repeating it does not make it any younger.
    asked: Instant,
    /// Something else than `base` was read since: the link takes writes. `base` is no sign of anything
    /// any more then; a fader moved to and fro passes over it again and again.
    alive: bool,
    /// How often it was repeated after a new login.
    retries: u8,
    /// How long it may stay unseen before it counts as lost.
    settle: Duration,
    /// One of the insert's switches (see `INSERT`).
    insert: bool,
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
    /// `served`: when Voicemeeter last showed that it serves this client (`Link::alive`).
    fn judge(&mut self, read: f32, now: Instant, served: Option<Instant>) -> Verdict {
        if same(read, self.value) {
            return Verdict::Done;
        }
        if !same(read, self.base) {
            self.alive = true;
        }
        if self.alive {
            // The link took the first writes of this run but may have died since: as long as nothing showed
            // that it lived on after the newest write, that one is kept, for a new login to repeat.
            let quiet = now.duration_since(self.last);
            let sure = served.is_some_and(|t| t >= self.last + SETTLE);
            return if quiet < GIVE_UP || (!sure && quiet < UNSURE) { Verdict::Wait } else { Verdict::Done };
        }
        if now.duration_since(self.first) < self.settle {
            Verdict::Wait
        } else if self.insert && served.is_some_and(|t| t >= self.last + LIVED) {
            // The link lived on after the write, so it was taken: someone else has put the switch back since.
            Verdict::Done
        } else {
            Verdict::Lost
        }
    }
}

/// The names of the switches of the virtual insert begin like this. A program's sound (perhaps the user's
/// voice) goes through them, so a click on one is not carried out late, nor over a newer change.
const INSERT: &[u8] = b"Patch.insert";

/// How old a write may be when it is sent (again) after a new login.
fn limit(name: &CStr) -> Duration {
    if name.to_bytes().starts_with(INSERT) {
        STALE_INSERT
    } else {
        STALE
    }
}

/// A one-shot write waiting for the helper thread's new login (embedded edition).
enum Job {
    Float(CString, f32),
    Text(CString, Vec<u16>),
    Script(CString),
}

impl Job {
    /// The parameter it writes.
    fn name(&self) -> Option<&CStr> {
        match self {
            Job::Float(name, _) | Job::Text(name, _) => Some(name),
            Job::Script(_) => None,
        }
    }
}

struct Link {
    pending: Vec<Pending>,
    /// Each with the time it was asked for.
    queue: Vec<(Instant, Job)>,
    /// What Voicemeeter answered to texts that were sent from the queue (see `Vm::answer`).
    answers: Vec<(CString, bool)>,
    last_login: Option<Instant>,
    /// A parameter Voicemeeter refuses to change even over a fresh login (a locked or limited control),
    /// and when that was found: further writes to it do not cause another login for a while.
    refused: Option<(CString, Instant)>,
    /// When something last showed that Voicemeeter serves this client (see `alive`).
    alive: Option<Instant>,
}

impl Link {
    fn put_off(&mut self, job: Job) {
        // Only the newest text for a parameter counts, and of a number that follows the mouse the last step.
        match &job {
            Job::Text(name, _) => self.queue.retain(|(_, old)| !matches!(old, Job::Text(n, _) if n == name)),
            Job::Float(name, _) if self.queue.last().is_some_and(|(_, old)| matches!(old, Job::Float(n, _) if n == name)) => {
                self.queue.pop();
            }
            _ => {}
        }
        self.queue.push((Instant::now(), job));
    }
}

static LINK: Mutex<Link> = Mutex::new(Link { pending: Vec::new(), queue: Vec::new(), answers: Vec::new(), last_login: None, refused: None, alive: None });
/// Voicemeeter's type and version as last read, for the moments when nothing can be asked (0: never read).
static KIND: AtomicU32 = AtomicU32::new(0);
static VERSION: AtomicU32 = AtomicU32::new(0);
/// A helper thread is logging out and in (embedded edition): nothing else may call the Remote DLL.
static RENEWING: AtomicBool = AtomicBool::new(false);
/// The helper's login failed: this client is logged out. It is tried again from `check_link`; one-shot
/// writes stay in the queue until then.
static LOST: AtomicBool = AtomicBool::new(false);
/// A failed login was written to the log already.
static LOGIN_NOTED: AtomicBool = AtomicBool::new(false);

/// Embedded edition: the least time between two new logins, and the shorter one after a proved lost write.
const EMBED_GAP: Duration = Duration::from_secs(5);
const EMBED_DEAD_GAP: Duration = Duration::from_secs(2);

/// How long a write may take to show up in a read (measured: well under 100 ms on a live link).
const SETTLE: Duration = Duration::from_millis(250);
/// After this long without the written value showing up, something else changed the parameter: leave it.
const GIVE_UP: Duration = Duration::from_millis(700);
/// The same while nothing shows whether the link still lives. Longer than the deck's look for stuck
/// meters takes, which then makes a new login.
const UNSURE: Duration = Duration::from_millis(2000);
/// How long a transport button may take to show up.
const PRESS_SETTLE: Duration = Duration::from_millis(600);
/// A write that could not be sent, or was not seen to arrive, for this long is given up.
const STALE: Duration = Duration::from_secs(30);
/// The same for a switch of the insert. The usual new login is done in less time.
const STALE_INSERT: Duration = Duration::from_secs(4);
/// Levels that moved so long after a write show that the link took it.
const LIVED: Duration = Duration::from_millis(100);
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
            link.pending.retain_mut(|p| self.again(p));
        }
        link.last_login = Some(Instant::now());
    }

    /// After a new login: writes a number once more that was not seen to arrive. False when it is too old
    /// for that, or has been changed by someone else since: it is given up then.
    unsafe fn again(&self, p: &mut Pending) -> bool {
        let age = p.asked.elapsed();
        if age > limit(&p.name) {
            if crate::embed::loaded() {
                crate::embed::log(&format!("not sent again after {} s: {}", age.as_secs(), p.name.to_string_lossy()));
            }
            return false;
        }
        // A transport button that did arrive, only late, is not pressed twice.
        if p.settle == PRESS_SETTLE {
            (self.dirty)();
            let mut v = 0.0;
            if (self.get_f)(p.name.as_ptr(), &mut v) == 0 && same(v, p.value) {
                return true;
            }
        } else if !p.alive && age > GIVE_UP {
            // Not a step of a drag that was taken: those were read while it went on.
            (self.dirty)();
            let mut v = 0.0;
            if (self.get_f)(p.name.as_ptr(), &mut v) == 0 && !same(v, p.value) && !same(v, p.base) {
                return false;
            }
        }
        (self.set_f)(p.name.as_ptr(), p.value);
        p.first = Instant::now();
        p.last = p.first;
        p.retries += 1;
        true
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
                let mut code = (vm.login)();
                for _ in 0..2 {
                    if code >= 0 {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(300));
                    code = (vm.login)();
                }
                LOST.store(code < 0, Ordering::SeqCst);
                if code < 0 {
                    if !LOGIN_NOTED.swap(true, Ordering::Relaxed) {
                        crate::embed::log(&format!("the Remote API login after a logout answered {code}: tried again later"));
                    }
                    // What waits goes on waiting.
                    LINK.lock().unwrap_or_else(|e| e.into_inner()).last_login = Some(Instant::now());
                    RENEWING.store(false, Ordering::SeqCst);
                    return;
                }
                loop {
                    let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
                    if link.queue.is_empty() {
                        link.pending.retain_mut(|p| vm.again(p));
                        link.last_login = Some(Instant::now());
                        RENEWING.store(false, Ordering::SeqCst);
                        break;
                    }
                    let jobs = std::mem::take(&mut link.queue);
                    drop(link);
                    let mut answers = Vec::new();
                    for (asked, job) in jobs {
                        let taken = asked.elapsed() < job.name().map_or(STALE, limit) && vm.send(&job);
                        if !taken {
                            crate::embed::log(&format!("not taken by the mixer: {}", job.name().map_or("a script".into(), |n| n.to_string_lossy())));
                        }
                        if let Job::Text(name, _) = job {
                            answers.push((name, taken));
                        }
                    }
                    LINK.lock().unwrap_or_else(|e| e.into_inner()).answers.extend(answers);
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
    /// running (and then reports nothing: `None`), and sends it at once otherwise: also when the link has
    /// just shown that it is served, however old its login is.
    fn one_shot(&self, job: Job) -> Option<bool> {
        if crate::embed::loaded() {
            let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
            if self.busy() || self.lost() {
                link.put_off(job);
                return None;
            }
            let served = link.alive.is_some_and(|t| t.elapsed() < ALIVE);
            if !served && link.last_login.map_or(true, |t| t.elapsed() > EMBED_GAP) {
                link.put_off(job);
                if self.renew_apart(&mut link, EMBED_GAP) {
                    return None;
                }
                // No helper thread could be started: sent over the link as it is.
                let (_, job) = link.queue.pop()?;
                return Some(self.send(&job));
            }
            drop(link);
            return Some(self.send(&job));
        }
        self.fresh();
        Some(self.send(&job))
    }

    /// The last new login failed (embedded edition only).
    fn lost(&self) -> bool {
        LOST.load(Ordering::Relaxed)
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

    /// Writes a string parameter (a device name, a file path). Whether Voicemeeter accepted it, or `None`
    /// when it is sent a moment later: `answer` tells then.
    pub fn set_string(&self, name: &str, value: &str) -> Option<bool> {
        let name = CString::new(name).unwrap_or_default();
        LINK.lock().unwrap_or_else(|e| e.into_inner()).answers.retain(|(n, _)| *n != name);
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        self.one_shot(Job::Text(name, wide))
    }

    /// Whether Voicemeeter accepted a text that `set_string` could not send at once. Given out once.
    pub fn answer(&self, name: &str) -> Option<bool> {
        let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
        let k = link.answers.iter().position(|(n, _)| n.to_bytes() == name.as_bytes())?;
        Some(link.answers.remove(k).1)
    }

    /// Writes a command by parameter name (`Command.*`).
    pub fn set_named(&self, name: &str, value: f32) {
        self.one_shot(Job::Float(CString::new(name).unwrap_or_default(), value));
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
        // other is sent with the one-shot writes. The same while the last login failed.
        if self.busy() || self.lost() {
            match link.pending.iter_mut().find(|p| p.name.as_c_str() == name) {
                Some(p) => (p.value, p.asked) = (value, Instant::now()),
                None => link.put_off(Job::Float(name.to_owned(), value)),
            }
            return;
        }
        let now = Instant::now();
        match link.pending.iter_mut().find(|p| p.name.as_c_str() == name) {
            Some(p) => {
                p.value = value;
                p.last = now;
                p.asked = now;
            }
            None => {
                if let Some(base) = self.get(name) {
                    link.pending.push(Pending { name: name.to_owned(), value, base, first: now, last: now, asked: now, alive: false, retries: 0, settle: SETTLE, insert: name.to_bytes().starts_with(INSERT) });
                }
            }
        }
        unsafe { (self.set_f)(name.as_ptr(), value) };
    }

    /// Writes a one-shot command (rewind, forward): its value does not read back.
    pub fn fire(&self, name: &CStr) {
        self.one_shot(Job::Float(name.to_owned(), 1.0));
    }

    /// Play, stop and record: their state can be read, so the command goes out at once, and only when it
    /// does not show up is there a new login, after which it is sent once more.
    pub fn press(&self, name: &CStr) {
        let base = self.get(name);
        let mut link = LINK.lock().unwrap_or_else(|e| e.into_inner());
        let job = Job::Float(name.to_owned(), 1.0);
        if self.busy() || self.lost() {
            return link.put_off(job);
        }
        if link.alive.is_some_and(|t| t.elapsed() < ALIVE) || link.last_login.is_some_and(|t| t.elapsed() < FRESH) {
            self.send(&job);
            return;
        }
        match base {
            Some(base) if !same(base, 1.0) => {
                let now = Instant::now();
                link.pending.retain(|p| p.name.as_c_str() != name);
                // Counted as repeated once already: a second login would not help.
                link.pending.push(Pending { name: name.to_owned(), value: 1.0, base, first: now, last: now, asked: now, alive: false, retries: 1, settle: PRESS_SETTLE, insert: false });
                self.send(&job);
            }
            _ => {
                drop(link);
                self.one_shot(job);
            }
        }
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
        if self.lost() {
            self.renew_apart(&mut link, EMBED_GAP);
            return;
        }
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
        let served = link.alive;
        // A write seen to arrive is a sign of life too: the only one there is while nothing sounds.
        let mut arrived = false;
        link.pending.retain_mut(|p| {
            let Some(v) = self.get(&p.name) else { return false };
            let before = p.alive;
            let verdict = p.judge(v, now, served);
            arrived |= !same(v, p.base) && (same(v, p.value) || !before);
            match verdict {
                Verdict::Done => return false,
                Verdict::Wait => return true,
                Verdict::Lost => {}
            }
            // Too old to be sent again: no reason for a new login either.
            if p.asked.elapsed() > limit(&p.name) {
                return false;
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
        if arrived {
            link.alive = Some(now);
        }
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

    /// Runs a parameter script, e.g. `Strip[5].AppGain=("Discord", 0.5);`. True when Voicemeeter accepted
    /// it, or when it is sent a moment later.
    pub fn script(&self, text: &str) -> bool {
        self.one_shot(Job::Script(CString::new(text).unwrap_or_default())).unwrap_or(true)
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
        Pending { name: CString::default(), value, base, first: at, last: at, asked: at, alive: false, retries: 0, settle: SETTLE, insert: false }
    }

    #[test]
    fn a_value_that_never_left_its_place_is_lost() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        assert_eq!(p.judge(0.0, t + SETTLE / 2, Some(t + GIVE_UP * 9)), Verdict::Wait);
        assert_eq!(p.judge(0.0, t + SETTLE, Some(t + GIVE_UP * 9)), Verdict::Lost);
        assert_eq!(p.judge(-10.0, t + SETTLE, Some(t + GIVE_UP * 9)), Verdict::Done);
    }

    #[test]
    fn an_insert_put_back_by_someone_else_is_no_dead_link() {
        let t = Instant::now();
        let mut p = Pending { insert: true, ..written(0.0, 1.0, t) };
        assert_eq!(p.judge(1.0, t + SETTLE / 2, Some(t + LIVED)), Verdict::Wait);
        assert_eq!(p.judge(1.0, t + SETTLE, Some(t + LIVED)), Verdict::Done);
        // Nothing moved since the write: it may well be lost.
        assert_eq!(p.judge(1.0, t + SETTLE, Some(t + LIVED / 2)), Verdict::Lost);
        assert_eq!(p.judge(1.0, t + SETTLE, None), Verdict::Lost);
        assert!(limit(c"Patch.insert[33]") < limit(c"Strip[0].Mute"));
    }

    #[test]
    fn passing_over_the_first_value_again_is_no_dead_link() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        assert_eq!(p.judge(-4.0, t + SETTLE / 5, Some(t + GIVE_UP * 9)), Verdict::Wait);
        // Still being dragged, a second later: back over the value it began at.
        p.value = 3.0;
        p.last = t + SETTLE * 4;
        assert_eq!(p.judge(0.0, t + SETTLE * 4, Some(t + GIVE_UP * 9)), Verdict::Wait);
        assert_eq!(p.judge(3.0, t + SETTLE * 4, Some(t + GIVE_UP * 9)), Verdict::Done);
    }

    #[test]
    fn a_value_changed_by_someone_else_is_left_alone_in_the_end() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        assert_eq!(p.judge(5.0, t + GIVE_UP / 2, Some(t + GIVE_UP * 9)), Verdict::Wait);
        assert_eq!(p.judge(5.0, t + GIVE_UP, Some(t + GIVE_UP * 9)), Verdict::Done);
    }

    #[test]
    fn the_last_write_is_kept_while_nothing_shows_that_the_link_lives() {
        let t = Instant::now();
        let mut p = written(-10.0, 0.0, t);
        // The link took an earlier step of the drag, then died: levels and value stand still.
        assert_eq!(p.judge(-4.0, t + SETTLE / 5, Some(t)), Verdict::Wait);
        assert_eq!(p.judge(-4.0, t + GIVE_UP * 2, Some(t)), Verdict::Wait);
        assert_eq!(p.judge(-4.0, t + UNSURE, Some(t)), Verdict::Done);
        // The levels went on moving after the write: something else set the value.
        assert_eq!(p.judge(-4.0, t + GIVE_UP, Some(t + SETTLE)), Verdict::Done);
    }

    #[test]
    fn only_the_newest_text_waits() {
        let mut link = Link { pending: Vec::new(), queue: Vec::new(), answers: Vec::new(), last_login: None, refused: None, alive: None };
        let name = || CString::new("Recorder.load").unwrap();
        link.put_off(Job::Text(name(), vec![1, 0]));
        link.put_off(Job::Float(CString::new("a").unwrap(), 1.0));
        link.put_off(Job::Float(CString::new("a").unwrap(), 2.0));
        link.put_off(Job::Text(name(), vec![2, 0]));
        assert_eq!(link.queue.len(), 2);
        assert!(matches!(&link.queue[0].1, Job::Float(_, v) if *v == 2.0));
        assert!(matches!(&link.queue[1].1, Job::Text(_, t) if t[0] == 2));
    }
}
