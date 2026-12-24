//! When things happen on the deck's thread: its message loop, the pace of frames while something is moved
//! with the mouse, and the pace of writes to the mixer.
//!
//! `SetTimer` cannot time a frame: it fires on multiples of 15.6 ms, and Windows only hands out its
//! message (like WM_PAINT) when nothing else is waiting, so a fast mouse could hold both back for as long
//! as it moves. The loop here looks at the clock before every message and does what is due first:
//!  * a beat every 33 ms while the deck is awake (link, values, meters, one frame);
//!  * a frame for a window that asked for one with `want`, at most one per refresh of its screen.
//! A mouse movement only notes the newest place; the window works it in when its frame is due.
//!
//! Menus, dialogs and the moving of a window run message loops of their own. The deck's SetTimer stays
//! for those, and is all that runs while the deck sleeps.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplaySettingsW, GetMonitorInfoW, MonitorFromWindow, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Threading::{CreateWaitableTimerExW, SetWaitableTimer, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS};
use windows::Win32::UI::WindowsAndMessaging::*;

/// Sent to a window that asked with `want`: bring in the newest mouse position and draw.
pub const WM_FRAME: u32 = WM_APP + 0x71;
/// Sent to the deck: a beat is due. The same work as its WM_TIMER.
pub const WM_BEAT: u32 = WM_APP + 0x72;

/// The time between two beats.
const BEAT: Duration = Duration::from_millis(33);
/// The shortest time between two frames, on a screen however fast (240 a second).
const FASTEST: Duration = Duration::from_micros(4166);
/// The least time left for messages between two frames, when a frame takes longer than its share.
const REST: Duration = Duration::from_millis(1);
/// The least time between two writes of a value that follows the mouse (about 60 a second).
const WRITE_GAP: Duration = Duration::from_millis(16);

struct Clock {
    /// The deck draws: beats are timed here and not by SetTimer.
    awake: bool,
    last_beat: Option<Instant>,
    /// Windows that asked for a frame, and when the next one may be drawn.
    wanted: Vec<isize>,
    next_frame: Option<Instant>,
    /// One refresh of the screen.
    frame: Duration,
}

/// What `Clock::due` found: things to do now, or how long to wait (`None` = until a message arrives).
#[derive(Debug, PartialEq)]
struct Due {
    beat: bool,
    frame: bool,
    wait: Option<Duration>,
}

impl Clock {
    fn due(&self, now: Instant) -> Due {
        let left = |at: Option<Instant>| at.map_or(Duration::ZERO, |t| t.saturating_duration_since(now));
        let beat = self.awake.then(|| left(self.last_beat.map(|t| t + BEAT)));
        let frame = (!self.wanted.is_empty()).then(|| left(self.next_frame));
        let wait = match (beat, frame) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Due { beat: beat == Some(Duration::ZERO), frame: frame == Some(Duration::ZERO), wait }
    }

    /// A frame begun at `start` is done at `now`.
    fn drawn(&mut self, start: Instant, now: Instant) {
        self.next_frame = Some((start + self.frame).max(now + REST));
    }
}

thread_local! {
    static CLOCK: RefCell<Clock> = const { RefCell::new(Clock { awake: false, last_beat: None, wanted: Vec::new(), next_frame: None, frame: Duration::from_micros(16_667) }) };
}

fn clock<R>(f: impl FnOnce(&mut Clock) -> R) -> R {
    CLOCK.with(|c| f(&mut c.borrow_mut()))
}

/// The window has something new to show: it gets WM_FRAME as soon as its next frame is due.
pub fn want(window: HWND) {
    let window = window.0 as isize;
    clock(|c| {
        if !c.wanted.contains(&window) {
            c.wanted.push(window);
        }
    });
}

/// A beat begins. False when it comes from SetTimer and the loop's own beats already do the work.
pub fn beat(from_timer: bool) -> bool {
    let now = Instant::now();
    clock(|c| {
        if from_timer && c.last_beat.is_some_and(|t| now.duration_since(t) < BEAT) {
            return false;
        }
        c.last_beat = Some(now);
        true
    })
}

/// Whether the deck draws just now: only then the loop times its beats.
pub fn awake(on: bool) {
    clock(|c| c.awake = on);
}

/// Time for one frame at `hz` refreshes a second (0 and 1 mean "the default" in Windows).
fn frame_time(hz: u32) -> Duration {
    let hz = if hz > 1 { hz.max(30) } else { 60 };
    Duration::from_micros(1_000_000 / hz as u64).max(FASTEST)
}

/// A drag begins in the window: frames follow the refresh rate of the screen it is on.
pub unsafe fn tune(window: HWND) {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    let known = GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &mut info.monitorInfo).as_bool()
        && EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool();
    clock(|c| c.frame = frame_time(if known { mode.dmDisplayFrequency } else { 0 }));
}

/// The message loop of the deck's thread, until WM_QUIT.
pub unsafe fn run(deck: HWND) {
    // Without such a timer (before Windows 10 1803) the wait is in whole milliseconds, which is less even.
    let timer = CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).ok();
    let mut msg = MSG::default();
    loop {
        // What is due comes before the next message, so no stream of messages can hold it back.
        let due = clock(|c| c.due(Instant::now()));
        if due.beat {
            beat(false);
            SendMessageW(deck, WM_BEAT, WPARAM(0), LPARAM(0));
        }
        if due.frame {
            let start = Instant::now();
            for window in clock(|c| std::mem::take(&mut c.wanted)) {
                SendMessageW(HWND(window as *mut core::ffi::c_void), WM_FRAME, WPARAM(0), LPARAM(0));
            }
            clock(|c| c.drawn(start, Instant::now()));
        }
        if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            continue;
        }
        if due.beat || due.frame {
            continue;
        }
        let Some(wait) = due.wait else {
            MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            continue;
        };
        // A relative time, in 100 ns.
        let at = -((wait.as_nanos() / 100) as i64).max(1);
        match timer {
            // The milliseconds are only a safety net.
            Some(timer) if SetWaitableTimer(timer, &at, 0, None, None, false).is_ok() => {
                MsgWaitForMultipleObjectsEx(Some(&[timer]), wait.as_millis() as u32 + 50, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
            _ => {
                MsgWaitForMultipleObjectsEx(None, wait.as_millis() as u32 + 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
    if let Some(timer) = timer {
        let _ = CloseHandle(timer);
    }
}

/// Values that follow the mouse, on their way to the mixer: of each parameter only the newest waits, and
/// they are sent together, at most once per `WRITE_GAP`.
#[derive(Default)]
pub struct Outbox {
    waiting: Vec<(usize, f32)>,
    sent: Option<Instant>,
}

impl Outbox {
    pub fn put(&mut self, id: usize, value: f32) {
        match self.waiting.iter_mut().find(|w| w.0 == id) {
            Some(w) => w.1 = value,
            None => self.waiting.push((id, value)),
        }
    }

    /// The parameter is written in another way now: what waits for it is out of date.
    pub fn forget(&mut self, id: usize) {
        self.waiting.retain(|w| w.0 != id);
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// What is to be sent now. `last`: the mouse let go, everything goes out at once.
    pub fn take(&mut self, now: Instant, last: bool) -> Vec<(usize, f32)> {
        if self.waiting.is_empty() || (!last && self.sent.is_some_and(|t| now.duration_since(t) < WRITE_GAP)) {
            return Vec::new();
        }
        self.sent = Some(now);
        std::mem::take(&mut self.waiting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn clock_at(now: Instant) -> Clock {
        Clock { awake: true, last_beat: Some(now), wanted: Vec::new(), next_frame: None, frame: 7 * MS }
    }

    #[test]
    fn nothing_to_do_waits_for_a_message() {
        let now = Instant::now();
        let mut c = clock_at(now);
        c.awake = false;
        assert_eq!(c.due(now + 1000 * MS), Due { beat: false, frame: false, wait: None });
    }

    #[test]
    fn beats_come_by_time() {
        let now = Instant::now();
        let c = clock_at(now);
        assert_eq!(c.due(now + 13 * MS), Due { beat: false, frame: false, wait: Some(20 * MS) });
        assert!(c.due(now + BEAT).beat);
    }

    #[test]
    fn frames_keep_their_distance_and_beats_go_on() {
        let now = Instant::now();
        let mut c = clock_at(now);
        c.wanted.push(1);
        assert!(c.due(now).frame);
        c.drawn(now, now + 2 * MS);
        assert_eq!(c.due(now + 2 * MS), Due { beat: false, frame: false, wait: Some(5 * MS) });
        assert!(c.due(now + 7 * MS).frame);
        // However long the frames take, the beat is found due.
        c.drawn(now + 30 * MS, now + 70 * MS);
        assert_eq!(c.due(now + 70 * MS), Due { beat: true, frame: false, wait: Some(Duration::ZERO) });
        assert!(c.due(now + 71 * MS).frame);
    }

    #[test]
    fn frame_times() {
        assert_eq!(frame_time(0), Duration::from_micros(16_666));
        assert_eq!(frame_time(144), Duration::from_micros(6_944));
        assert_eq!(frame_time(400), FASTEST);
    }

    #[test]
    fn only_the_newest_value_is_sent_and_the_last_one_always() {
        let now = Instant::now();
        let mut out = Outbox::default();
        out.put(3, 1.0);
        assert_eq!(out.take(now, false), [(3, 1.0)]);
        out.put(3, 2.0);
        out.put(4, 5.0);
        out.put(3, 3.0);
        assert!(out.take(now + 5 * MS, false).is_empty());
        assert_eq!(out.take(now + 16 * MS, false), [(3, 3.0), (4, 5.0)]);
        assert!(out.is_empty());
        out.put(3, 4.0);
        assert_eq!(out.take(now + 17 * MS, true), [(3, 4.0)]);
        out.put(3, 6.0);
        out.forget(3);
        assert!(out.take(now + 50 * MS, true).is_empty());
    }
}
