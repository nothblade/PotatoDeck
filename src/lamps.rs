//! The eight R boxes and the A box of the header: which of them are lit.
//!
//! The original lights an R for every connected Remote API program and the A for programs connected to
//! its audio callback. No Remote API parameter tells either, but the original takes both from named
//! shared memory that its clients open too, and the deck looks at the same words there. The memory is
//! opened for reading only, and closed again after each look: nothing of the original is asked, waited
//! for or made to paint, and it does not matter how or whether it draws. Memory that is missing or not
//! laid out as expected leaves the boxes dark.

use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS};

use crate::embed;

/// The time between two looks (the original compares its lamps as often).
const EVERY: Duration = Duration::from_millis(250);
/// After a longer pause than this, requests handled in between say nothing about now.
const STALE: Duration = Duration::from_millis(600);

/// The memory shared with the Remote API's clients, and how much of it is looked at.
const REMOTE: &str = "VBVMRClient{E027B281-4BF3-4a90-8AA8-62EA7A9FFC1A}";
const REMOTE_BYTES: usize = 0x1000;
/// The word at 8: the size of a client's area, which tells whether this is the known layout.
const REMOTE_MARK: u32 = 0x378DC;
/// The first client's words, and from one client to the next.
const SLOT: usize = 0x10;
const SLOT_SIZE: usize = 0x1AC;
/// In a client's words: not 0 while it is logged in, and how far its requests are handled.
const LOGGED_IN: usize = 0x04;
const HANDLED: usize = 0x58;

/// The memory shared with the audio callback's clients: input insert, output insert, main.
const AUDIO: [&str; 3] = [
    "VBVMCClientV2{2BFD24C4-C655-4332-A0E7-B396EB1B9BDD}",
    "VBVMCClientV2{D0E6B71F-8B6F-4cbc-8528-BCA32B887869}",
    "VBVMCClientV2{7AA1489A-9DF2-47c3-928F-8E8A907F0575}",
];
const AUDIO_BYTES: usize = 0x280;
const AUDIO_MARK: u32 = 0xFE25_D632;
/// Not 0 while a client is connected.
const AUDIO_CLIENT: usize = 0x64;

/// The original's colours for a lit box: outline and letter, and the face behind the letter.
const LIT: u32 = 0x68E6FA;
const FACE: u32 = 0x36495A;

/// The numbers-only check (see `Check`): its switches, and how long it goes on.
const CHECK_VAR: &str = "PD_LAMPS_LOG";
const CHECK_FILE: &str = "potatodeck_lamps.on";
const CHECK_FOR: Duration = Duration::from_secs(180);

/// Which boxes are lit. Bit k stands for the R of client k.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct State {
    connected: u8,
    /// Connected, and a request was handled since the last look: the box is filled.
    working: u8,
    audio: bool,
}

/// How a lit box is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lit {
    pub line: u32,
    pub fill: u32,
    pub letter: u32,
}

impl State {
    /// R box `k`. None: dark.
    fn remote(&self, k: usize) -> Option<Lit> {
        let has = |mask: u8| mask >> k & 1 != 0;
        match (has(self.connected), has(self.working)) {
            (false, _) => None,
            (true, false) => Some(Lit { line: LIT, fill: FACE, letter: LIT }),
            (true, true) => Some(Lit { line: LIT, fill: LIT, letter: 0x000000 }),
        }
    }

    fn audio(&self) -> Option<Lit> {
        self.audio.then_some(Lit { line: LIT, fill: FACE, letter: LIT })
    }
}

/// The clients logged in, and how far each one's requests are handled. None: not the known layout, or
/// the original is closing.
fn clients(word: impl Fn(usize) -> u32) -> Option<(u8, [u32; 8])> {
    if word(0) == 0 || word(8) != REMOTE_MARK {
        return None;
    }
    let at = |k: usize, what: usize| word(SLOT + k * SLOT_SIZE + what);
    let connected = (0..8).filter(|k| at(*k, LOGGED_IN) != 0).fold(0, |mask, k| mask | 1 << k);
    Some((connected, std::array::from_fn(|k| at(k, HANDLED))))
}

/// The clients whose requests moved on between two looks. One that was not there before does not count.
fn working(before: Option<(u8, [u32; 8])>, now: (u8, [u32; 8])) -> u8 {
    let Some(before) = before else { return 0 };
    (0..8).filter(|k| before.1[*k] != now.1[*k]).fold(0, |mask, k| mask | 1 << k) & before.0 & now.0
}

/// Shared memory of another program, for reading.
struct View(HANDLE, *const u8, usize);

impl View {
    fn open(name: &str, bytes: usize) -> windows::core::Result<View> {
        unsafe {
            let map = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name))?;
            let view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, bytes);
            if view.Value.is_null() {
                let error = windows::core::Error::from_win32();
                let _ = CloseHandle(map);
                return Err(error);
            }
            Ok(View(map, view.Value as *const u8, bytes))
        }
    }

    fn word(&self, at: usize) -> u32 {
        assert!(at + 4 <= self.2 && at % 4 == 0);
        unsafe { std::ptr::read_volatile(self.1.add(at) as *const u32) }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.1 as *mut _ });
            let _ = CloseHandle(self.0);
        }
    }
}

/// Whether an audio callback program is connected to the memory of this name.
fn audio_client(name: &str) -> bool {
    View::open(name, AUDIO_BYTES).is_ok_and(|v| v.word(0) == AUDIO_MARK && v.word(AUDIO_CLIENT) != 0)
}

/// Whether a program is connected to the mixer's input insert now. It looks at that moment, in some
/// microseconds: for a few calls a second, not for every frame. False too when it cannot be known.
#[allow(dead_code)] // for the insert button
pub fn insert_connected() -> bool {
    prefix().is_some_and(|p| audio_client(&format!("{p}{}", AUDIO[0])))
}

/// What stands before the names. None: nothing is looked at.
/// A test (PD_EMBED_TEST) reads its own memory, named with PD_LAMP_MAPS before, never a running mixer's;
/// and so does nobody inside a host that is not the mixer.
fn prefix() -> Option<String> {
    if embed::testing() || cfg!(test) {
        return std::env::var("PD_LAMP_MAPS").ok().filter(|p| !p.is_empty());
    }
    let mixer = !embed::loaded() || unsafe { embed::measured_host() };
    (mixer && std::env::var_os("PD_NO_LINK").is_none()).then(String::new)
}

pub struct Lamps {
    state: State,
    /// What the last look found, and when it was.
    before: Option<(u8, [u32; 8])>,
    looked: Option<Instant>,
    /// The names of the memory. None: not made yet; empty: nothing is looked at.
    names: Option<Vec<String>>,
    check: Option<Check>,
}

impl Lamps {
    pub fn new() -> Lamps {
        Lamps { state: State::default(), before: None, looked: None, names: None, check: None }
    }

    /// R box `k` (0..8). None: dark.
    pub fn remote(&self, k: usize) -> Option<Lit> {
        self.state.remote(k)
    }

    pub fn audio(&self) -> Option<Lit> {
        self.state.audio()
    }

    /// Called on every beat. `seen`: the boxes are on the screen and the deck draws; without that there
    /// is no look. True when the deck stops drawing with a filled box: that one goes back to a ring, and
    /// one more frame is needed for it, or it would stay filled until the deck wakes.
    pub fn beat(&mut self, seen: bool) -> bool {
        if self.names.is_none() {
            self.names = Some(prefix().map_or(Vec::new(), |p| std::iter::once(&REMOTE).chain(&AUDIO).map(|n| format!("{p}{n}")).collect()));
            self.check = Check::wanted().then(Check::new);
        }
        if (!seen && self.check.is_none()) || self.looked.is_some_and(|t| t.elapsed() < EVERY) {
            return !seen && std::mem::take(&mut self.state.working) != 0;
        }
        if self.looked.is_some_and(|t| t.elapsed() > STALE) {
            self.before = None;
        }
        self.looked = Some(Instant::now());
        self.look();
        !seen && std::mem::take(&mut self.state.working) != 0
    }

    fn look(&mut self) {
        let Some([remote, audio @ ..]) = self.names.as_deref() else { return };
        let found = View::open(remote, REMOTE_BYTES).ok().and_then(|v| clients(|at| v.word(at)));
        self.state = State {
            connected: found.map_or(0, |f| f.0),
            working: found.map_or(0, |f| working(self.before, f)),
            audio: audio.iter().any(|name| audio_client(name)),
        };
        self.before = found;
        if let Some(check) = &mut self.check {
            if !check.line(remote, audio, &self.state) {
                self.check = None;
            }
        }
    }
}

/// The numbers-only check, for a mixer this was not tried on: with the environment variable PD_LAMPS_LOG
/// or a file potatodeck_lamps.on beside the DLL, the words looked at are written to the log for three
/// minutes from the start, one line whenever something changed.
struct Check {
    since: Instant,
    told: String,
}

impl Check {
    fn wanted() -> bool {
        embed::loaded() && (std::env::var_os(CHECK_VAR).is_some() || embed::beside_dll(CHECK_FILE).is_some_and(|p| p.exists()))
    }

    fn new() -> Check {
        embed::log("lamps: the check begins");
        Check { since: Instant::now(), told: String::new() }
    }

    /// False when the time is up.
    fn line(&mut self, remote: &str, audio: &[String], state: &State) -> bool {
        if self.since.elapsed() > CHECK_FOR {
            embed::log("lamps: the check ends");
            return false;
        }
        let mut handled = String::new();
        let mut text = match View::open(remote, REMOTE_BYTES) {
            Ok(v) => {
                handled = format!(" handled {:?}", std::array::from_fn::<u32, 8, _>(|k| v.word(SLOT + k * SLOT_SIZE + HANDLED)));
                format!("R words {:#x} {:#x} {:#x}", v.word(0), v.word(4), v.word(8))
            }
            Err(error) => format!("R not opened ({:#x})", error.code().0),
        };
        text += &format!(", connected {:08b} working {:08b}, A {}", state.connected, state.working, state.audio);
        for name in audio {
            text += &match View::open(name, AUDIO_BYTES) {
                Ok(v) => format!(" [{:#x} {}]", v.word(0), v.word(AUDIO_CLIENT)),
                Err(error) => format!(" [not opened ({:#x})]", error.code().0),
            };
        }
        if let Some((connected, lit)) = unsafe { original() } {
            // The original looks at another moment: a difference that goes away in the next line is none.
            let same = connected == state.connected as u32 && (lit != 0) == state.audio;
            text += &format!(", the original: {connected:08b} A {lit}, {}", if same { "same" } else { "different" });
        }
        if text != self.told {
            embed::log(&format!("lamps: {text}{handled}"));
            self.told = text;
        }
        true
    }
}

/// What the original itself holds for its R and A boxes, from its own variables. Only in the one
/// program file whose places are known (3.1.3.0, by its header's date and size); None in any other.
unsafe fn original() -> Option<(u32, u32)> {
    let base = GetModuleHandleW(None).ok()?.0 as *const u8;
    let word = |at: usize| std::ptr::read_volatile(base.add(at) as *const u32);
    let header = word(0x3C) as usize;
    (word(header + 8) == 0x6AA2_493F && word(header + 80) == 0x00F6_9000).then(|| (word(0x3C_390C), word(0x42_3BB4)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RING: Lit = Lit { line: 0x68E6FA, fill: 0x36495A, letter: 0x68E6FA };
    const FULL: Lit = Lit { line: 0x68E6FA, fill: 0x68E6FA, letter: 0x000000 };

    /// The first words of the remote clients' memory.
    fn memory(connected: u8, handled: [u32; 8]) -> Vec<u32> {
        let mut m = vec![0; REMOTE_BYTES / 4];
        (m[0], m[1], m[2]) = (3, 1, 0x378DC);
        for k in 0..8 {
            m[(0x14 + k * 0x1AC) / 4] = (connected >> k & 1) as u32;
            m[(0x68 + k * 0x1AC) / 4] = handled[k];
        }
        m
    }

    #[test]
    fn colours() {
        let state = State { connected: 0b0000_0011, working: 0b0000_0110, audio: false };
        assert_eq!(state.remote(0), Some(RING));
        assert_eq!(state.remote(1), Some(FULL));
        // Work without a client is none.
        assert_eq!(state.remote(2), None);
        assert_eq!(state.remote(7), None);
        assert_eq!(state.audio(), None);
        assert_eq!(State { audio: true, ..state }.audio(), Some(RING));
        assert!((0..8).all(|k| State::default().remote(k).is_none()));
    }

    #[test]
    fn every_pattern_of_clients() {
        for connected in 0..=255u8 {
            let m = memory(connected, [7; 8]);
            assert_eq!(clients(|at| m[at / 4]), Some((connected, [7; 8])));
        }
    }

    #[test]
    fn unknown_memory_is_dark() {
        let good = memory(0xFF, [1; 8]);
        for (at, value) in [(0, 0), (2, 0x378DD), (2, 0)] {
            let mut m = good.clone();
            m[at] = value;
            assert_eq!(clients(|at| m[at / 4]), None);
        }
    }

    #[test]
    fn work_is_a_change_between_two_looks() {
        let look = |connected, first| (connected, [first, 5, 5, 5, 5, 5, 5, 5]);
        assert_eq!(working(None, look(1, 3)), 0);
        assert_eq!(working(Some(look(1, 3)), look(1, 3)), 0);
        assert_eq!(working(Some(look(1, 3)), look(1, 4)), 1);
        // Just connected, or just gone.
        assert_eq!(working(Some(look(0, 3)), look(1, 4)), 0);
        assert_eq!(working(Some(look(1, 3)), look(0, 4)), 0);
    }

    #[test]
    fn missing_memory_is_not_opened() {
        assert!(View::open("PotatoDeck test: no such memory", 0x1000).is_err());
        assert!(!audio_client("PotatoDeck test: no such memory"));
        // A test never looks at the mixer's own memory.
        assert!(prefix().is_none() && !insert_connected());
    }
}
