//! The "i" button at the top left of an input strip, for the virtual insert.
//!
//! A program that uses the "Voicemeeter Insert Virtual ASIO" driver gets every input channel before the
//! fader, and may send something back. For each channel the mixer has a switch, `Patch.insert[k]`, that
//! takes what comes back in place of the input. The button switches all channels of its strip at once.

use std::ffi::CString;
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::shared;
use crate::vm::Vm;

const STRIPS: usize = 8;
/// How long a click here wins over what Voicemeeter reports back.
const HOLD: Duration = Duration::from_millis(350);

/// The memory the mixer shares with the insert driver. Found by reading the driver and Voicemeeter
/// Potato 3.1.3.0. The Remote API's audio callback has an "input insert" too: that is another one.
const DRIVER: &str = "VBVASIOClientV2{D19E8F58-299D-4cf4-AFE8-19B4EA375BEE}";

/// Whether a program has the insert driver open. None when that cannot be told. In a test
/// PD_INSERT_MAP names a stand-in, and without it nothing is read.
fn driver_used() -> Option<bool> {
    if shared::testing() {
        return shared::client(&std::env::var("PD_INSERT_MAP").ok()?);
    }
    shared::live().then(|| shared::client(DRIVER))?
}

/// The insert channels of a strip: two for each hardware input, then eight for each virtual one.
pub fn channels(strip: usize) -> Range<usize> {
    if strip < 5 {
        strip * 2..strip * 2 + 2
    } else {
        strip * 8 - 30..strip * 8 - 22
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
}
