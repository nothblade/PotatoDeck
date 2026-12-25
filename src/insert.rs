//! The "i" button at the top left of an input strip, for the virtual insert.
//!
//! A program that uses the "Voicemeeter Insert Virtual ASIO" driver gets every input channel before the
//! fader, and may send something back. For each channel the mixer has a switch, `Patch.insert[k]`, that
//! takes what comes back in place of the input. The button switches all channels of its strip at once.

use std::ffi::CString;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::core::{s, PCSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingA, UnmapViewOfFile, FILE_MAP_READ};

use crate::vm::Vm;

const STRIPS: usize = 8;
/// How long a click here wins over what Voicemeeter reports back.
const HOLD: Duration = Duration::from_millis(350);

/// The memory the mixer shares with the insert driver. It begins with `ALIVE` while the mixer runs, and
/// the number at `CLIENT` is not zero while a program has the driver open. Found by reading the driver
/// and Voicemeeter Potato 3.1.3.0; it is only looked at here, never created or written.
const SHARED: PCSTR = s!("VBVASIOClientV2{D19E8F58-299D-4cf4-AFE8-19B4EA375BEE}");
const ALIVE: u32 = 0xFE25_D632;
const CLIENT: usize = 0x64;

/// Whether a program has the insert driver open. For tests of the embedded edition only (PD_EMBED_TEST
/// set): PD_INSERT_MAP names a stand-in, and without it nothing is read.
fn driver_used() -> Option<bool> {
    if crate::embed::testing() {
        let name = CString::new(std::env::var("PD_INSERT_MAP").ok()?).ok()?;
        return in_use(PCSTR(name.as_ptr().cast()));
    }
    in_use(SHARED)
}

/// The insert channels of a strip: two for each hardware input, then eight for each virtual one.
pub fn channels(strip: usize) -> Range<usize> {
    if strip < 5 {
        strip * 2..strip * 2 + 2
    } else {
        strip * 8 - 30..strip * 8 - 22
    }
}

/// A program has the insert driver open. None when that cannot be told.
fn in_use(name: PCSTR) -> Option<bool> {
    unsafe {
        let section = OpenFileMappingA(FILE_MAP_READ.0, false, name).ok()?;
        let view = MapViewOfFile(section, FILE_MAP_READ, 0, 0, CLIENT + 4);
        let used = (!view.Value.is_null()).then(|| {
            let at = |offset: usize| (view.Value as *const u8).add(offset).cast::<u32>().read_volatile();
            at(0) == ALIVE && at(CLIENT) != 0
        });
        if used.is_some() {
            let _ = UnmapViewOfFile(view);
        }
        let _ = CloseHandle(section);
        used
    }
}

#[derive(Default)]
pub struct Inserts {
    names: Vec<CString>,
    /// One or more channels of the strip are on.
    on: [bool; STRIPS],
    /// The switches of the strip were read: before that there is nothing to show or to click.
    known: [bool; STRIPS],
    /// The strip was on since the start.
    seen: [bool; STRIPS],
    touched: [Option<Instant>; STRIPS],
    used: Option<bool>,
}

impl Inserts {
    pub fn on(&self, strip: usize) -> bool {
        self.on[strip]
    }

    /// Like the original: while a program uses the driver, and whatever happens as long as the insert is
    /// on. Where the driver's state cannot be read, a strip that was on once keeps its button.
    pub fn shown(&self, strip: usize) -> bool {
        self.known[strip] && (self.on[strip] || self.used.unwrap_or(self.seen[strip]))
    }

    /// Reads the switches. True when a button changed.
    pub fn read(&mut self, vm: &Vm) -> bool {
        if self.names.is_empty() {
            self.names = (0..channels(STRIPS - 1).end).map(|k| CString::new(format!("Patch.insert[{k}]")).unwrap_or_default()).collect();
        }
        let before = (self.on, self.known);
        for strip in 0..STRIPS {
            if self.held(strip) {
                continue;
            }
            let values: Option<Vec<f32>> = channels(strip).map(|k| vm.get(&self.names[k])).collect();
            if let Some(values) = values {
                self.put(strip, values.iter().any(|v| *v > 0.5));
            }
        }
        (self.on, self.known) != before
    }

    fn held(&self, strip: usize) -> bool {
        self.touched[strip].is_some_and(|t| t.elapsed() < HOLD)
    }

    /// A strip was clicked just now and left out of the reading: it has to be read once more.
    pub fn unread(&self) -> bool {
        (0..STRIPS).any(|strip| self.held(strip))
    }

    /// Looks whether a program uses the driver. True when that changed.
    pub fn look(&mut self) -> bool {
        let used = driver_used();
        std::mem::replace(&mut self.used, used) != used
    }

    /// A click: all channels off when one of them is on, else all on, as the original does it.
    pub fn switch(&mut self, strip: usize, vm: Option<&Vm>) {
        let on = !self.on[strip];
        self.put(strip, on);
        self.touched[strip] = Some(Instant::now());
        if let Some(vm) = vm {
            for name in channels(strip).filter_map(|k| self.names.get(k)) {
                vm.set(name, if on { 1.0 } else { 0.0 });
            }
        }
    }

    fn put(&mut self, strip: usize, on: bool) {
        self.on[strip] = on;
        self.known[strip] = true;
        self.seen[strip] |= on;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows::Win32::System::Memory::{CreateFileMappingA, FILE_MAP_WRITE, PAGE_READWRITE};

    #[test]
    fn every_channel_belongs_to_one_strip() {
        let all: Vec<usize> = (0..STRIPS).flat_map(channels).collect();
        assert_eq!(all, (0..34).collect::<Vec<_>>());
        assert_eq!((channels(1), channels(5), channels(7)), (2..4, 10..18, 26..34));
    }

    #[test]
    fn when_the_button_shows() {
        let mut i = Inserts::default();
        assert!(!i.shown(1));
        // Nothing read yet: no button, even with a program at work.
        i.used = Some(true);
        assert!(!i.shown(1));
        i.used = None;
        (0..STRIPS).for_each(|s| i.put(s, false));
        assert!(!i.shown(1));
        // The driver's state unknown: the button stays after switching off.
        i.switch(1, None);
        assert!(i.shown(1) && i.on(1) && !i.shown(0));
        i.switch(1, None);
        assert!(i.shown(1) && !i.on(1));
        // Known: it goes with the program, but never while the insert is on.
        i.used = Some(false);
        assert!(!i.shown(1));
        i.switch(1, None);
        assert!(i.shown(1) && !i.shown(0));
        i.used = Some(true);
        assert!((0..STRIPS).all(|s| i.shown(s)));
    }

    #[test]
    fn reads_the_shared_memory() {
        let name = s!("PotatoDeckInsertUnitTest");
        assert_eq!(in_use(name), None);
        unsafe {
            let section = CreateFileMappingA(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, 0x280, name).unwrap();
            let view = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, 0);
            let put = |offset: usize, v: u32| (view.Value as *mut u8).add(offset).cast::<u32>().write_volatile(v);
            assert_eq!(in_use(name), Some(false));
            put(CLIENT, 1);
            assert_eq!(in_use(name), Some(false));
            put(0, ALIVE);
            assert_eq!(in_use(name), Some(true));
            put(CLIENT, 0);
            assert_eq!(in_use(name), Some(false));
            let _ = UnmapViewOfFile(view);
            let _ = CloseHandle(section);
        }
        assert_eq!(in_use(name), None);
    }
}
