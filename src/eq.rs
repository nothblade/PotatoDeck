//! The parametric EQ editor: a second window laid out like the "EQPro-G6" dialog that Voicemeeter
//! Potato opens when the EQ button of a hardware input or of a bus is right-clicked.
//!
//! Six bands per channel (on, type, frequency, gain, Q), the summed response curve, the A/B memory
//! and, on buses, the per-channel trim and delay. Every control reads and writes the matching
//! Voicemeeter Remote API parameter (`Bus[i].EQ.channel[c].cell[k].on/.type/.f/.gain/.q`,
//! `Bus[i].EQ.channel[c].trim/.delay`, `Bus[i].EQ.on`, `Bus[i].EQ.AB`; the same names under
//! `Strip[i]`, which has two channels and no trim/delay).
//!
//! All coordinates are client pixels measured from the original dialog: 915x650 for a bus,
//! 840x650 for an input strip.
//!
//! Use: `eq::open(owner_hwnd, &d2d, &dwrite, vm, "Bus[7]")`.

use std::cell::RefCell;
use std::ffi::CString;
use std::time::{Duration, Instant};

use windows::core::{w, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BLACK, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, GetStockObject, InvalidateRect, RedrawWindow, ScreenToClient, DEFAULT_GUI_FONT, PAINTSTRUCT, RDW_UPDATENOW};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::*;
use crate::pace;
use crate::vm::Vm;

const TIMER: usize = 1;
/// Posted by the value box to its editor: wparam 1 = Enter (use the text), 0 = Escape or focus lost.
const WM_EDIT_DONE: u32 = WM_APP + 1;
/// Posted to the editor by its Load and Save buttons (wparam 1 = save): a file dialog runs its own message loop.
const WM_FILE: u32 = WM_APP + 2;
/// Posted to the editor by a right click on its curve: the menu of scales, for the same reason.
const WM_SCALE: u32 = WM_APP + 3;
/// The scales of that menu in the original: lowest and highest dB.
const SCALES: [(i32, i32); 4] = [(-18, 18), (-36, 18), (-54, 24), (-72, 30)];
/// How long a value written here wins over what Voicemeeter reports back.
const HOLD: Duration = Duration::from_millis(350);
const H: f32 = 650.0;
const BANDS: usize = 6;
const BAND_W: f32 = 140.0;
/// Frequency of each band after FLAT.
const BAND_F: [f32; BANDS] = [50.0, 200.0, 800.0, 2000.0, 8000.0, 12000.0];
/// The response is drawn for a 48 kHz engine, which is what the original's curve matches.
const FS: f32 = 48000.0;

// Colours sampled from the original dialog.
const BAR: u32 = 0x36495A;
const BODY: u32 = 0x2C3D4D;
const PLOT: u32 = 0x122029;
const BTN: u32 = 0x6F8CA0;
const LIT: u32 = 0x68E6FA;
const OFF: u32 = 0x5F7889;
const KNOB_ON: u32 = 0x5D9F83;
const KNOB_OFF: u32 = 0x496073;
const VALUE: u32 = 0xE6E6E6;
const UNIT: u32 = 0x969696;
const CAPTION: u32 = 0xC8C8C8;
const AXIS: u32 = 0xB4B4B4;

// Fields of one cell, in parameter order.
const ON: usize = 0;
const TYPE: usize = 1;
const FREQ: usize = 2;
const GAIN: usize = 3;
const QF: usize = 4;
const FIELDS: [&str; 5] = ["on", "type", "f", "gain", "q"];
/// Values of one channel on the clipboard: 6 cells x 5 fields, then trim and delay.
const CHAN_VALUES: usize = BANDS * 5 + 2;

#[derive(Clone, Copy, PartialEq)]
enum Knob {
    Freq(usize),
    Gain(usize),
    Q(usize),
    Trim,
    Delay,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Flat,
    Ab(usize),
    /// 0 = All, 1.. = one channel.
    Chan(usize),
    ChCopy,
    CopyAll,
    Paste,
    /// The equalizer itself on or off.
    Switch,
    Load,
    Save,
    On(usize),
    Type(usize, usize),
    Knob(Knob),
}

struct Param {
    name: CString,
    val: f32,
    touched: Option<Instant>,
}

struct Drag {
    knob: Knob,
    x0: f32,
    y0: f32,
    v0: f32,
}

struct Eq {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    gfx: Option<Gfx>,
    vm: Option<Vm>,
    bus: bool,
    /// Which bus or strip.
    index: usize,
    channels: usize,
    w: f32,
    /// Per channel: 30 cell values, trim, delay. Then EQ.on and EQ.AB.
    p: Vec<Param>,
    /// 0 = All (shows channel 1, writes every channel), 1.. = one channel.
    sel: usize,
    drag: Option<Drag>,
    /// During a drag: the newest mouse position, and values on their way to Voicemeeter (see pace.rs).
    aim: Option<(f32, f32)>,
    outbox: pace::Outbox,
    edit: Option<(HWND, Knob)>,
    /// The scale of the curve (see `SCALES`).
    scale: usize,
}

thread_local! {
    /// Open editors, so a second right-click brings the window forward instead of opening another.
    static OPEN: RefCell<Vec<(String, isize)>> = const { RefCell::new(Vec::new()) };
    /// Ch.Copy / Copy All: one entry per copied channel. Shared by all editors, so a curve can go from one bus to another.
    static CLIP: RefCell<Vec<[f32; CHAN_VALUES]>> = const { RefCell::new(Vec::new()) };
}

/// Closes every open editor (the deck goes away while its process lives on).
pub unsafe fn close_all() {
    let open: Vec<isize> = OPEN.with(|o| o.try_borrow().map(|list| list.iter().map(|(_, h)| *h).collect()).unwrap_or_default());
    for h in open {
        let _ = DestroyWindow(HWND(h as *mut _));
    }
}

/// Opens the EQ editor of `target` ("Bus[0]".."Bus[7]" or "Strip[0]".."Strip[4]"), or brings it forward when it is already open.
pub fn open(owner: HWND, d2d: &ID2D1Factory, dwrite: &IDWriteFactory, vm: Option<Vm>, target: &str) {
    let existing = OPEN.with(|o| o.borrow().iter().find(|(t, _)| t == target).map(|(_, h)| *h));
    unsafe {
        if let Some(h) = existing {
            let hwnd = HWND(h as *mut _);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
            return;
        }
        let bus = target.starts_with("Bus");
        let index: usize = target.split(['[', ']']).nth(1).and_then(|n| n.parse().ok()).unwrap_or(0);
        let (channels, width) = if bus { (8, 915.0) } else { (2, 840.0) };
        let title = if bus {
            let name = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"].get(index).copied().unwrap_or("?");
            format!("EQPro-G6 BUS {name} ({})", if index < 5 { "Physical" } else { "Virtual" })
        } else {
            format!("EQPro-G6 Stereo Input #{}", index + 1)
        };

        let instance = crate::embed::module();
        let class = w!("PotatoDeckEq");
        // Registering twice fails harmlessly.
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        });
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rc = RECT { left: 0, top: 0, right: width as i32, bottom: H as i32 };
        let _ = AdjustWindowRectEx(&mut rc, style, false, WINDOW_EX_STYLE(0));
        // The original opens a strip's editor at its EQ button and a bus editor over the master section.
        let mut at = if bus { POINT { x: 870, y: 14 } } else { POINT { x: 160 * index as i32 + 123, y: 106 } };
        // The deck may be shown larger or smaller than its 1645 units.
        let mut deck = RECT::default();
        if GetClientRect(owner, &mut deck).is_ok() && deck.right > 0 {
            let zoom = deck.right as f32 / crate::layout::W;
            at = POINT { x: (at.x as f32 * zoom) as i32, y: (at.y as f32 * zoom) as i32 };
        }
        let _ = ClientToScreen(owner, &mut at);
        let (ww, wh) = (rc.right - rc.left, rc.bottom - rc.top);
        let x = at.x.min(GetSystemMetrics(SM_CXVIRTUALSCREEN) + GetSystemMetrics(SM_XVIRTUALSCREEN) - ww).max(GetSystemMetrics(SM_XVIRTUALSCREEN));
        let y = at.y.min(GetSystemMetrics(SM_CYVIRTUALSCREEN) + GetSystemMetrics(SM_YVIRTUALSCREEN) - wh).max(GetSystemMetrics(SM_YVIRTUALSCREEN));
        let Ok(hwnd) = CreateWindowExW(WINDOW_EX_STYLE(0), class, &HSTRING::from(title), style, x, y, ww, wh, owner, None, instance, None) else { return };

        let mut p = Vec::new();
        let mut add = |name: String, val: f32| p.push(Param { name: CString::new(name).unwrap_or_default(), val, touched: None });
        for ch in 0..channels {
            for cell in 0..BANDS {
                for (k, field) in FIELDS.iter().enumerate() {
                    add(format!("{target}.EQ.channel[{ch}].cell[{cell}].{field}"), flat_value(cell * 5 + k));
                }
            }
            add(format!("{target}.EQ.channel[{ch}].trim"), 0.0);
            add(format!("{target}.EQ.channel[{ch}].delay"), 0.0);
        }
        add(format!("{target}.EQ.on"), 0.0);
        add(format!("{target}.EQ.AB"), 0.0);

        let mut eq = Box::new(Eq {
            hwnd,
            d2d: d2d.clone(),
            dwrite: dwrite.clone(),
            gfx: None,
            vm,
            bus,
            index,
            channels,
            w: width,
            p,
            sel: 0,
            drag: None,
            aim: None,
            outbox: pace::Outbox::default(),
            edit: None,
            scale: if bus { 1 } else { 2 },
        });
        eq.tick();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(eq) as isize);
        OPEN.with(|o| o.borrow_mut().push((target.to_string(), hwnd.0 as isize)));
        SetTimer(hwnd, TIMER, 33, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
}

/// What FLAT writes into value `k` of a channel (see `CHAN_VALUES`).
fn flat_value(k: usize) -> f32 {
    if k >= BANDS * 5 {
        return 0.0;
    }
    match k % 5 {
        ON => 1.0,
        FREQ => BAND_F[k / 5],
        QF => 3.0,
        _ => 0.0,
    }
}

/// Gain in dB of one band at `f` Hz. Matches the curve the original draws: Voicemeeter's Q is twice the
/// usual biquad Q, the bell keeps its width when the gain changes, and pass and shelf filters ignore Q.
fn cell_db(kind: i32, f0: f32, gain: f32, q: f32, f: f32) -> f32 {
    // In f64: at low frequencies the coefficients nearly cancel and f32 leaves a ragged curve.
    let (f0, gain, q, f, fs) = (f0 as f64, gain as f64, q as f64, f as f64, FS as f64);
    use std::f64::consts::PI;
    let w0 = (2.0 * PI * f0 / fs).clamp(0.0005, PI * 0.98);
    let (sn, cs) = w0.sin_cos();
    let wide = sn / q.max(0.05);
    let fixed = sn / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
    let (b, a): ([f64; 3], [f64; 3]) = match kind {
        // Bell.
        0 => {
            let g = 10f64.powf(gain.abs() / 20.0);
            let (boost, plain) = ([1.0 + wide * g, -2.0 * cs, 1.0 - wide * g], [1.0 + wide, -2.0 * cs, 1.0 - wide]);
            if gain >= 0.0 {
                (boost, plain)
            } else {
                (plain, boost)
            }
        }
        // Notch.
        1 => ([1.0, -2.0 * cs, 1.0], [1.0 + wide, -2.0 * cs, 1.0 - wide]),
        // Band pass.
        2 => ([wide, 0.0, -wide], [1.0 + wide, -2.0 * cs, 1.0 - wide]),
        // Low pass, high pass.
        3 => ([(1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0], [1.0 + fixed, -2.0 * cs, 1.0 - fixed]),
        4 => ([(1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0], [1.0 + fixed, -2.0 * cs, 1.0 - fixed]),
        // Low shelf, high shelf.
        _ => {
            let am = 10f64.powf(gain / 40.0);
            let s = 2.0 * am.sqrt() * fixed;
            let sign = if kind == 5 { 1.0 } else { -1.0 };
            (
                [am * ((am + 1.0) - sign * (am - 1.0) * cs + s), sign * 2.0 * am * ((am - 1.0) - sign * (am + 1.0) * cs), am * ((am + 1.0) - sign * (am - 1.0) * cs - s)],
                [(am + 1.0) + sign * (am - 1.0) * cs + s, -sign * 2.0 * ((am - 1.0) + sign * (am + 1.0) * cs), (am + 1.0) + sign * (am - 1.0) * cs - s],
            )
        }
    };
    let w = 2.0 * PI * f / fs;
    let (c1, c2) = (w.cos(), (2.0 * w).cos());
    let power = |k: [f64; 3]| k[0] * k[0] + k[1] * k[1] + k[2] * k[2] + 2.0 * (k[0] * k[1] + k[1] * k[2]) * c1 + 2.0 * k[0] * k[2] * c2;
    (10.0 * (power(b).max(1e-30) / power(a).max(1e-30)).log10()) as f32
}

struct Plot {
    x0: f32,
    x1: f32,
    /// X of 100 Hz and pixels per decade.
    x100: f32,
    decade: f32,
    /// Y of 0 dB and pixels per dB.
    y0: f32,
    px_db: f32,
    /// Horizontal grid lines: (label, y).
    rows: &'static [(&'static str, f32)],
}

const PLOT_TOP: f32 = 275.0;
const PLOT_BOTTOM: f32 = 629.0;
const BUS_PLOT: Plot = Plot {
    x0: 20.0,
    x1: 905.0,
    x100: 226.0,
    decade: 295.0,
    y0: 393.0,
    px_db: 354.0 / 54.0,
    rows: &[("+18", 275.0), ("+12", 315.0), ("+6", 354.0), ("+3", 374.0), ("-3", 412.0), ("-6", 432.0), ("-12", 471.0), ("-18", 511.0), ("-24", 550.0), ("-36", 629.0)],
};
const STRIP_PLOT: Plot = Plot {
    x0: 20.0,
    x1: 830.0,
    x100: 208.0,
    decade: 270.0,
    y0: 384.0,
    px_db: 354.0 / 78.0,
    rows: &[
        ("+24", 275.0),
        ("+18", 303.0),
        ("+12", 330.0),
        ("+6", 357.0),
        ("+3", 371.0),
        ("-3", 397.0),
        ("-6", 411.0),
        ("-12", 438.0),
        ("-18", 465.0),
        ("-24", 493.0),
        ("-36", 547.0),
        ("-48", 602.0),
        ("-54", 629.0),
    ],
};

impl Eq {
    fn idx(&self, ch: usize, k: usize) -> usize {
        ch * CHAN_VALUES + k
    }

    fn idx_on(&self) -> usize {
        self.channels * CHAN_VALUES
    }

    fn idx_ab(&self) -> usize {
        self.channels * CHAN_VALUES + 1
    }

    /// The channel whose values are on screen.
    fn shown(&self) -> usize {
        self.sel.saturating_sub(1)
    }

    /// Value `k` of the shown channel.
    fn val(&self, k: usize) -> f32 {
        self.p[self.idx(self.shown(), k)].val
    }

    fn write(&mut self, i: usize, v: f32) {
        self.outbox.forget(i);
        self.p[i].val = v;
        self.p[i].touched = Some(Instant::now());
        if let Some(vm) = &self.vm {
            vm.set(&self.p[i].name, v);
        }
    }

    /// The selected channel, or every channel when "All" is selected.
    fn targets(&self) -> std::ops::Range<usize> {
        if self.sel == 0 {
            0..self.channels
        } else {
            self.sel - 1..self.sel
        }
    }

    /// Writes value `k` to the selected channels.
    fn set(&mut self, k: usize, v: f32) {
        for ch in self.targets() {
            self.write(self.idx(ch, k), v);
        }
    }

    /// Like `set`, for a value that follows the mouse or the wheel: shown at once, written by `step`.
    /// Only the shown channel is kept up to date, so it alone tells whether something changed; with "All"
    /// the value then goes to every channel.
    fn follow(&mut self, k: usize, v: f32) {
        if self.val(k) == v {
            return;
        }
        for ch in self.targets() {
            let i = self.idx(ch, k);
            self.p[i].val = v;
            self.p[i].touched = Some(Instant::now());
            self.outbox.put(i, v);
        }
    }

    /// Brings in the newest mouse position and writes what is due (`last`: everything). True when
    /// something is left to write.
    fn step(&mut self, last: bool) -> bool {
        if let Some((x, y)) = self.aim.take() {
            self.moved(x, y);
        }
        let now = Instant::now();
        for (i, v) in self.outbox.take(now, last) {
            self.p[i].touched = Some(now);
            if let Some(vm) = &self.vm {
                vm.set(&self.p[i].name, v);
            }
        }
        !self.outbox.is_empty()
    }

    fn end_drag(&mut self) {
        self.step(true);
        self.drag = None;
    }

    /// Writes a whole channel in one request.
    fn set_channel(&mut self, ch: usize, values: &[f32; CHAN_VALUES]) {
        let count = if self.bus { CHAN_VALUES } else { BANDS * 5 };
        let mut script = String::new();
        for k in 0..count {
            let i = self.idx(ch, k);
            self.outbox.forget(i);
            self.p[i].val = values[k];
            self.p[i].touched = Some(Instant::now());
            script.push_str(&format!("{}={};", self.p[i].name.to_string_lossy(), values[k]));
        }
        if let Some(vm) = &self.vm {
            vm.script(&script);
        }
    }

    /// 30 times a second: pulls the shown channel from Voicemeeter, so changes made there show up here.
    /// The main window polls Voicemeeter's change flag, which keeps these reads fresh.
    fn tick(&mut self) {
        let Some(vm) = self.vm else { return };
        let ch = self.shown();
        let count = if self.bus { CHAN_VALUES } else { BANDS * 5 };
        let range = (0..count).map(|k| self.idx(ch, k)).chain([self.idx_on(), self.idx_ab()]);
        // The value being dragged is the user's until the button is up.
        let held = self.drag.as_ref().map(|d| self.idx(ch, self.knob_range(d.knob).0));
        for i in range.collect::<Vec<_>>() {
            if held == Some(i) || self.p[i].touched.is_some_and(|t| t.elapsed() < HOLD) {
                continue;
            }
            if let Some(v) = vm.get(&self.p[i].name) {
                self.p[i].val = v;
            }
        }
    }

    /// Reads a channel straight from Voicemeeter (for the channels that are not on screen).
    fn read_channel(&mut self, ch: usize) -> [f32; CHAN_VALUES] {
        let mut out = [0.0; CHAN_VALUES];
        for (k, slot) in out.iter_mut().enumerate() {
            let i = self.idx(ch, k);
            let held = self.p[i].touched.is_some_and(|t| t.elapsed() < HOLD);
            if let (Some(vm), false, true) = (&self.vm, held, self.bus || k < BANDS * 5) {
                if let Some(v) = vm.get(&self.p[i].name) {
                    self.p[i].val = v;
                }
            }
            *slot = self.p[i].val;
        }
        out
    }

    // ---- Layout.

    fn knob_centre(&self, knob: Knob) -> (f32, f32) {
        match knob {
            Knob::Freq(b) => (BAND_W * b as f32 + 34.0, 119.0),
            Knob::Gain(b) => (BAND_W * b as f32 + 59.0, 174.0),
            Knob::Q(b) => (BAND_W * b as f32 + 34.0, 229.0),
            Knob::Trim => (876.0, 119.0),
            Knob::Delay => (876.0, 219.0),
        }
    }

    /// (index of the value in a channel, min, max, value after a double-click).
    fn knob_range(&self, knob: Knob) -> (usize, f32, f32, f32) {
        match knob {
            Knob::Freq(b) => (b * 5 + FREQ, 20.0, 20000.0, BAND_F[b]),
            Knob::Gain(b) => (b * 5 + GAIN, -36.0, 18.0, 0.0),
            Knob::Q(b) => (b * 5 + QF, 0.3, 100.0, 3.0),
            Knob::Trim => (BANDS * 5, -24.0, 24.0, 0.0),
            Knob::Delay => (BANDS * 5 + 1, 0.0, 500.0, 0.0),
        }
    }

    /// Position of the dot, 0..1 from lower left clockwise to lower right.
    fn knob_turn(knob: Knob, v: f32) -> f32 {
        let t = match knob {
            Knob::Freq(_) => (v.max(1.0) / 20.0).log10() / 3.0,
            // The gain scale is drawn symmetric although the parameter stops at +18.
            Knob::Gain(_) => (v + 36.0) / 72.0,
            Knob::Q(_) => (v - 0.3) / 99.7,
            Knob::Trim => (v + 24.0) / 48.0,
            Knob::Delay => v / 500.0,
        };
        t.clamp(0.0, 1.0)
    }

    /// The value a knob takes for `v`: in its steps and its range, and which value it is.
    fn fit(&self, knob: Knob, v: f32, step: f32) -> (usize, f32) {
        let (k, min, max, _) = self.knob_range(knob);
        let v = if matches!(knob, Knob::Freq(_)) { v } else { (v / step).round() * step };
        (k, v.clamp(min, max))
    }

    fn set_knob(&mut self, knob: Knob, v: f32, step: f32) {
        let (k, v) = self.fit(knob, v, step);
        self.follow(k, v);
    }

    fn knobs(&self) -> Vec<Knob> {
        let mut list = Vec::new();
        for b in 0..BANDS {
            list.extend([Knob::Freq(b), Knob::Gain(b), Knob::Q(b)]);
        }
        if self.bus {
            list.extend([Knob::Trim, Knob::Delay]);
        }
        list
    }

    /// Top bar buttons: (x, width, what, caption).
    fn bar(&self) -> Vec<(f32, f32, Hit, String)> {
        let mut list = vec![(10.0, 50.0, Hit::Flat, "FLAT".to_string()), (80.0, 30.0, Hit::Ab(0), "A".into()), (120.0, 30.0, Hit::Ab(1), "B".into()), (165.0, 40.0, Hit::Switch, "ON".into()), (300.0, 30.0, Hit::Chan(0), "All".into())];
        for ch in 1..=self.channels {
            list.push((305.0 + 30.0 * ch as f32, 25.0, Hit::Chan(ch), ch.to_string()));
        }
        list.push((self.w - 335.0, 45.0, Hit::Load, "Load".into()));
        list.push((self.w - 280.0, 45.0, Hit::Save, "Save".into()));
        list.push((self.w - 220.0, 70.0, Hit::ChCopy, "Ch.Copy".into()));
        list.push((self.w - 140.0, 70.0, Hit::CopyAll, "Copy All".into()));
        list.push((self.w - 60.0, 50.0, Hit::Paste, "Paste".into()));
        list
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if (10.0..30.0).contains(&y) {
            return self.bar().into_iter().find(|(bx, bw, ..)| x >= *bx && x < bx + bw).map(|(_, _, hit, _)| hit);
        }
        for knob in self.knobs() {
            let (cx, cy) = self.knob_centre(knob);
            if (x - cx).hypot(y - cy) <= 24.0 {
                return Some(Hit::Knob(knob));
            }
        }
        let band = (x / BAND_W) as usize;
        if x < 0.0 || band >= BANDS {
            return None;
        }
        let lx = x - BAND_W * band as f32;
        if (10.0..45.0).contains(&lx) && (50.0..76.0).contains(&y) {
            return Some(Hit::On(band));
        }
        if (92.0..127.0).contains(&lx) && y >= 50.0 {
            let k = ((y - 50.0) / 30.0) as usize;
            if k < 7 && y - 50.0 - 30.0 * k as f32 <= 26.0 {
                return Some(Hit::Type(band, k));
            }
        }
        None
    }

    // ---- Input.

    unsafe fn down(&mut self, x: f32, y: f32, double: bool) {
        self.close_edit(false);
        let Some(hit) = self.hit(x, y).filter(|_| !crate::host::locked()) else { return };
        match hit {
            Hit::Flat => {
                let mut flat = [0.0; CHAN_VALUES];
                for (k, v) in flat.iter_mut().enumerate() {
                    *v = flat_value(k);
                }
                let targets = if self.sel == 0 { 0..self.channels } else { self.sel - 1..self.sel };
                for ch in targets {
                    self.set_channel(ch, &flat);
                }
            }
            Hit::Ab(side) => self.write(self.idx_ab(), side as f32),
            Hit::Switch => {
                let on = self.p[self.idx_on()].val > 0.5;
                self.write(self.idx_on(), if on { 0.0 } else { 1.0 });
            }
            Hit::Load | Hit::Save => {
                let _ = PostMessageW(self.hwnd, WM_FILE, WPARAM(matches!(hit, Hit::Save) as usize), LPARAM(0));
            }
            Hit::Chan(ch) => {
                self.sel = ch;
                self.tick();
            }
            Hit::ChCopy => {
                let values = self.read_channel(self.shown());
                CLIP.with(|c| *c.borrow_mut() = vec![values]);
            }
            Hit::CopyAll => {
                let all: Vec<_> = (0..self.channels).map(|ch| self.read_channel(ch)).collect();
                CLIP.with(|c| *c.borrow_mut() = all);
            }
            Hit::Paste => {
                let clip = CLIP.with(|c| c.borrow().clone());
                match clip.len() {
                    0 => {}
                    // One copied channel goes to the selected channel, or to all of them.
                    1 => {
                        let targets = if self.sel == 0 { 0..self.channels } else { self.sel - 1..self.sel };
                        for ch in targets {
                            self.set_channel(ch, &clip[0]);
                        }
                    }
                    n => {
                        for ch in 0..n.min(self.channels) {
                            self.set_channel(ch, &clip[ch]);
                        }
                    }
                }
            }
            Hit::On(band) => {
                let on = self.val(band * 5 + ON) > 0.5;
                self.set(band * 5 + ON, if on { 0.0 } else { 1.0 });
            }
            Hit::Type(band, kind) => self.set(band * 5 + TYPE, kind as f32),
            Hit::Knob(knob) => {
                let (k, _, _, def) = self.knob_range(knob);
                if double {
                    self.set(k, def);
                } else {
                    self.drag = Some(Drag { knob, x0: x, y0: y, v0: self.val(k) });
                    self.aim = None;
                    SetCapture(self.hwnd);
                    pace::tune(self.hwnd);
                }
            }
        }
    }

    fn moved(&mut self, x: f32, y: f32) {
        let Some(d) = &self.drag else { return };
        let (knob, v0) = (d.knob, d.v0);
        // Right or up raises the value, as in the original.
        let travel = (x - d.x0) - (y - d.y0);
        match knob {
            // 80 px per decade.
            Knob::Freq(_) => self.set_knob(knob, v0 * 10f32.powf(travel / 80.0), 1.0),
            Knob::Delay => self.set_knob(knob, v0 + travel, 1.0),
            _ => self.set_knob(knob, v0 + travel * 0.1, 0.1),
        }
    }

    fn wheel(&mut self, x: f32, y: f32, notches: f32) {
        let Some(Hit::Knob(knob)) = self.hit(x, y).filter(|_| !crate::host::locked()) else { return };
        let v = self.val(self.knob_range(knob).0);
        match knob {
            Knob::Freq(_) => self.set_knob(knob, v * 10f32.powf(notches / 16.0), 1.0),
            Knob::Delay => self.set_knob(knob, v + notches * 5.0, 1.0),
            _ => self.set_knob(knob, v + notches * 0.5, 0.1),
        }
    }

    /// Right-click on a knob: a small box to type the value, as in the original.
    unsafe fn right(&mut self, x: f32, y: f32) {
        self.close_edit(false);
        if (PLOT_TOP..=PLOT_BOTTOM).contains(&y) {
            let _ = PostMessageW(self.hwnd, WM_SCALE, WPARAM(0), LPARAM(((y as i32) << 16 | x as i32) as isize));
            return;
        }
        let Some(Hit::Knob(knob)) = self.hit(x, y).filter(|_| !crate::host::locked()) else { return };
        let instance = crate::embed::module();
        let text = format!("{:.2}", self.val(self.knob_range(knob).0));
        let mut pt = POINT { x: x as i32 - 2, y: y as i32 - 2 };
        let _ = ClientToScreen(self.hwnd, &mut pt);
        // ES_AUTOHSCROLL.
        let style = WS_POPUP | WS_BORDER | WINDOW_STYLE(0x80);
        let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), &HSTRING::from(text), style, pt.x, pt.y, 60, 24, self.hwnd, None, instance, None) else { return };
        let old = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as isize);
        SetWindowLongPtrW(edit, GWLP_USERDATA, old);
        SendMessageW(edit, WM_SETFONT, WPARAM(GetStockObject(DEFAULT_GUI_FONT).0 as usize), LPARAM(1));
        // EM_SETSEL: select everything, so typing replaces the value.
        SendMessageW(edit, 0x00B1, WPARAM(0), LPARAM(-1));
        self.edit = Some((edit, knob));
        let _ = ShowWindow(edit, SW_SHOW);
        let _ = SetFocus(edit);
    }

    unsafe fn close_edit(&mut self, commit: bool) {
        let Some((edit, knob)) = self.edit.take() else { return };
        if commit {
            let mut buf = [0u16; 64];
            let n = GetWindowTextW(edit, &mut buf) as usize;
            let text = String::from_utf16_lossy(&buf[..n]).trim().replace(',', ".");
            if let Ok(v) = text.parse::<f32>() {
                if v.is_finite() {
                    // Typed: written whatever is shown.
                    let (k, v) = self.fit(knob, v, 0.01);
                    self.set(k, v);
                }
            }
        }
        let _ = DestroyWindow(edit);
    }

    // ---- Drawing.

    unsafe fn paint(&mut self) {
        if self.gfx.is_none() {
            let mut rc = RECT::default();
            if GetClientRect(self.hwnd, &mut rc).is_err() {
                return;
            }
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U { width: rc.right.max(1) as u32, height: rc.bottom.max(1) as u32 },
                // As in the deck: no waiting for the screen.
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
                ..Default::default()
            };
            let Ok(target) = self.d2d.CreateHwndRenderTarget(&props, &hwnd_props) else { return };
            self.gfx = Gfx::new(&target, self.dwrite.clone()).ok();
        }
        let Some(g) = self.gfx.as_ref() else { return };
        g.t.BeginDraw();
        g.t.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
        g.hold_texts();
        self.draw_bar(g);
        self.draw_bands(g);
        self.draw_plot(g);
        g.texts();
        if self.p[self.idx_on()].val < 0.5 {
            self.draw_off(g);
        }
        if g.t.EndDraw(None, None).is_err() {
            self.gfx = None;
        }
    }

    fn draw_bar(&self, g: &Gfx) {
        g.fill(0.0, 0.0, self.w, 40.0, BAR, 1.0);
        g.fill(0.0, 40.0, self.w, 225.0, BODY, 1.0);
        let ab = self.p[self.idx_ab()].val.round() as usize;
        for (x, w, hit, caption) in self.bar() {
            let lit = match hit {
                Hit::Ab(side) => side == ab,
                Hit::Chan(ch) => ch == self.sel,
                Hit::Switch => self.p[self.idx_on()].val > 0.5,
                _ => false,
            };
            g.rr(x, 10.0, w, 20.0, 4.0, if lit { LIT } else { BTN }, 1.0);
            g.text(&caption, x, 10.0, w, 20.0, 13.0, BOLD, 0x000000, CENTER);
        }
        g.text("Channel:", 234.0, 13.0, 60.0, 14.0, 10.0, 0, CAPTION, RIGHT);
    }

    fn draw_knob(&self, g: &Gfx, knob: Knob) {
        let (cx, cy) = self.knob_centre(knob);
        let v = self.val(self.knob_range(knob).0);
        // Frequency and Q rings are always lit; the others light up when they leave zero.
        let lit = matches!(knob, Knob::Freq(_) | Knob::Q(_)) || v.abs() > 0.004;
        g.ellipse_o(cx, cy, 22.25, 22.25, 3.5, if lit { KNOB_ON } else { KNOB_OFF }, 1.0);
        let ang = (135.0 + 270.0 * Self::knob_turn(knob, v)).to_radians();
        g.circ(cx + ang.cos() * 14.5, cy + ang.sin() * 14.5, 3.3, 0xD2D4D8, 1.0);
    }

    fn draw_bands(&self, g: &Gfx) {
        for band in 0..BANDS {
            let bx = BAND_W * band as f32;
            let k = band * 5;
            let on = self.val(k + ON) > 0.5;
            let c = if on { LIT } else { OFF };
            g.rr_o(bx + 10.0, 50.0, 35.0, 26.0, 6.0, 1.0, c, 1.0);
            g.text("On", bx + 10.0, 50.0, 35.0, 25.0, 14.0, 0, c, CENTER);

            let kind = self.val(k + TYPE).round() as usize;
            for t in 0..7 {
                let (x, y) = (bx + 92.0, 50.0 + 30.0 * t as f32);
                let c = if t == kind { LIT } else { OFF };
                g.rr_o(x, y, 35.0, 26.0, 6.0, 1.0, c, 1.0);
                type_icon(g, t, x, y, c);
            }

            for knob in [Knob::Freq(band), Knob::Gain(band), Knob::Q(band)] {
                self.draw_knob(g, knob);
            }
            g.text(&format!("{:.1}", self.val(k + FREQ)), bx + 45.0, 81.0, 80.0, 14.0, 11.0, 0, VALUE, LEFT);
            g.text("Hz", bx + 70.0, 110.0, 20.0, 14.0, 11.0, 0, UNIT, LEFT);
            g.text(&format!("{:.1}", self.val(k + GAIN)), bx - 2.0, 160.0, 41.0, 14.0, 11.0, 0, VALUE, CENTER);
            g.text("db", bx, 174.0, 31.0, 14.0, 11.0, 0, UNIT, CENTER);
            g.text(&format!("{:.1}", self.val(k + QF)), bx + 61.0, 215.0, 40.0, 14.0, 11.0, 0, VALUE, LEFT);
            g.text("Q", bx + 56.5, 229.0, 30.0, 14.0, 11.0, 0, UNIT, CENTER);

            if band + 1 < BANDS {
                g.fill(bx + 134.0, 42.0, 2.0, 220.0, BAR, 1.0);
            }
        }
        // The line before the Gain / Delay column (the strip editor ends on it).
        g.fill(834.0, 42.0, 3.0, 220.0, BAR, 1.0);
        g.fill(835.0, 42.0, 1.0, 220.0, 0x000000, 1.0);
        if self.bus {
            g.text("Gain / Delay", 834.0, 45.0, 78.0, 14.0, 10.5, 0, CAPTION, CENTER);
            g.text("Trim", 847.0, 75.0, 60.0, 14.0, 11.0, 0, UNIT, CENTER);
            g.text("Delay", 847.0, 175.0, 60.0, 14.0, 11.0, 0, UNIT, CENTER);
            self.draw_knob(g, Knob::Trim);
            self.draw_knob(g, Knob::Delay);
            g.text(&format!("{:.1} dB", self.val(BANDS * 5)), 842.0, 145.0, 71.0, 14.0, 11.0, 0, VALUE, CENTER);
            g.text(&format!("{:.1} ms", self.val(BANDS * 5 + 1)), 842.0, 245.0, 71.0, 14.0, 11.0, 0, VALUE, CENTER);
        }
    }

    /// The big "EQ is OFF" across the plot, in Arial Black like the original.
    fn draw_off(&self, g: &Gfx) {
        let text: Vec<u16> = "EQ is OFF".encode_utf16().collect();
        unsafe {
            let Ok(format) = self.dwrite.CreateTextFormat(w!("Arial Black"), None, DWRITE_FONT_WEIGHT_BLACK, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 110.0, w!("en-us")) else { return };
            let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let Ok(brush) = g.t.CreateSolidColorBrush(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, None) else { return };
            let rc = D2D_RECT_F { left: 0.0, top: 475.0, right: self.w, bottom: 619.0 };
            // The original's letters are wider than the font's own: stretched about the middle of the plot.
            let wide = 1.14;
            g.t.SetTransform(&Matrix3x2 { M11: wide, M12: 0.0, M21: 0.0, M22: 1.0, M31: (1.0 - wide) * self.w / 2.0, M32: 0.0 });
            g.t.DrawText(&text, &format, &rc, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            g.t.SetTransform(&Matrix3x2::identity());
        }
    }

    /// Y of 0 dB, pixels per dB and the grid lines in the chosen scale. The editor's first scale is the
    /// one measured on the original.
    fn scaled(&self, plot: &Plot) -> (f32, f32, Vec<(String, f32)>) {
        if self.scale == if self.bus { 1 } else { 2 } {
            return (plot.y0, plot.px_db, plot.rows.iter().map(|(label, y)| (label.to_string(), *y)).collect());
        }
        let (low, high) = SCALES[self.scale];
        let px_db = (PLOT_BOTTOM - PLOT_TOP) / (high - low) as f32;
        let y = |db: i32| (PLOT_TOP + (high - db) as f32 * px_db).round();
        let lines = [30, 24, 18, 12, 6, 3, -3, -6, -12, -18, -24, -36, -48, -54, -72];
        // The lines at 3 dB only where they have room.
        let rows = lines.into_iter().filter(|db| (low..=high).contains(db) && (db.abs() > 3 || px_db > 4.0)).map(|db| (format!("{db:+}"), y(db))).collect();
        (y(0), px_db, rows)
    }

    fn draw_plot(&self, g: &Gfx) {
        let plot = if self.bus { &BUS_PLOT } else { &STRIP_PLOT };
        let (y0, px_db, rows) = self.scaled(plot);
        g.fill(0.0, 265.0, self.w, H - 265.0, BAR, 1.0);
        g.fill(1.0, 266.0, self.w - 2.0, H - 267.0, PLOT, 1.0);

        // Grid: 20, 30 .. 80, then 100 .. 800, 1000 .. 8000, 10000, 20000 Hz.
        for decade in 0..4 {
            for step in 1..=8 {
                let f = step as f32 * 10f32.powi(decade + 1);
                if !(20.0..=20000.0).contains(&f) {
                    continue;
                }
                let x = (plot.x100 + plot.decade * (f / 100.0).log10() + 0.01).floor();
                g.fill(x, PLOT_TOP, 1.0, PLOT_BOTTOM - PLOT_TOP + 1.0, BAR, 1.0);
                if step == 1 {
                    g.text(&format!("{f:.0}"), x - 27.0, 635.0, 60.0, 12.0, 10.0, 0, AXIS, CENTER);
                } else {
                    g.text(&step.to_string(), x - 8.0, 631.0, 20.0, 12.0, 10.0, 0, AXIS, CENTER);
                }
            }
        }
        for (label, y) in &rows {
            g.fill(plot.x0, *y, plot.x1 - plot.x0 + 1.0, 1.0, BAR, 1.0);
            g.text(label, 0.0, (y - 5.0).max(271.0), 18.0, 12.0, 10.0, 0, AXIS, RIGHT);
        }

        // The response of the shown channel: one pixel column at a time, like the original's thin line.
        let cells: Vec<(i32, f32, f32, f32)> = (0..BANDS)
            .filter(|b| self.val(b * 5 + ON) > 0.5)
            .map(|b| (self.val(b * 5 + TYPE).round() as i32, self.val(b * 5 + FREQ), self.val(b * 5 + GAIN), self.val(b * 5 + QF)))
            .collect();
        let mut last: Option<f32> = None;
        let mut x = plot.x0 + 1.0;
        while x < plot.x1 {
            let f = 100.0 * 10f32.powf((x - plot.x100) / plot.decade);
            let db: f32 = cells.iter().map(|(kind, f0, gain, q)| cell_db(*kind, *f0, *gain, *q, f)).sum();
            let y = (y0 - (db * px_db).trunc()).clamp(PLOT_TOP, PLOT_BOTTOM);
            let (top, bottom) = match last {
                Some(prev) if prev < y - 1.0 => (prev + 1.0, y),
                Some(prev) if prev > y + 1.0 => (y, prev - 1.0),
                _ => (y, y),
            };
            g.fill(x, top, 1.0, bottom - top + 1.0, LIT, 1.0);
            last = Some(y);
            x += 1.0;
        }
    }
}

/// The little curve drawn inside each filter type button (35x26, top left at x, y).
fn type_icon(g: &Gfx, kind: usize, x: f32, y: f32, color: u32) {
    let shapes: &[&[(f32, f32)]] = match kind {
        0 => &[&[(7.0, 12.0), (29.0, 12.0)], &[(16.0, 5.0), (19.0, 5.0), (21.0, 9.0), (21.0, 16.0), (19.0, 20.0), (16.0, 20.0), (14.0, 16.0), (14.0, 9.0), (16.0, 5.0)]],
        1 => &[&[(7.0, 12.0), (28.0, 12.0)], &[(17.0, 12.0), (17.0, 22.0)]],
        2 => &[&[(7.0, 19.5), (11.0, 19.5), (15.0, 16.5), (17.0, 11.5), (17.5, 6.0), (18.0, 11.5), (20.5, 16.5), (24.5, 19.5), (28.5, 19.5)]],
        3 => &[&[(7.0, 11.0), (19.0, 11.0), (29.0, 21.5)]],
        4 => &[&[(6.0, 21.5), (16.0, 11.0), (28.0, 11.0)]],
        5 => &[&[(6.0, 9.0), (12.5, 9.0), (17.5, 14.0), (29.0, 14.0)]],
        _ => &[&[(6.0, 15.0), (18.0, 15.0), (22.5, 10.0), (29.0, 10.0)]],
    };
    for shape in shapes {
        for pair in shape.windows(2) {
            g.line(x + pair[0].0 + 0.5, y + pair[0].1 + 0.5, x + pair[1].0 + 0.5, y + pair[1].1 + 0.5, 1.0, color, 1.0);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::embed::guard("an equalizer window", || DefWindowProcW(hwnd, msg, wparam, lparam), || window_proc(hwnd, msg, wparam, lparam))
}

unsafe fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Eq;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // Load or save the whole equalizer as a file, as the original does. Nothing of the editor is held
    // while the file dialog is open: its timer goes on.
    if msg == WM_FILE {
        let (vm, bus, index) = ((*ptr).vm, (*ptr).bus, (*ptr).index);
        let save = wparam.0 == 1;
        let title = format!("{} {}", if save { "Save" } else { "Load" }, if bus { "BUS EQ" } else { "Strip EQ" });
        let path = crate::menu::file_dialog(hwnd, &title, crate::menu::SETTINGS_FILTER, &crate::menu::settings_dir(), save.then_some("xml"));
        if let (Some(vm), Some(path)) = (vm, path) {
            vm.set_string(&format!("Command.{}{}[{index}]", if save { "Save" } else { "Load" }, if bus { "BUSEQ" } else { "StripEQ" }), &path);
        }
        return LRESULT(0);
    }
    if msg == WM_SCALE {
        let Ok(menu) = CreatePopupMenu() else { return LRESULT(0) };
        for (k, (low, high)) in SCALES.iter().enumerate() {
            let _ = AppendMenuW(menu, if k == (*ptr).scale { MF_STRING | MF_CHECKED } else { MF_STRING }, k + 1, &HSTRING::from(format!("Scale: {low} to {high:+} dB")));
        }
        let mut at = POINT { x: (lparam.0 & 0xFFFF) as i32, y: (lparam.0 >> 16 & 0xFFFF) as i32 };
        let _ = ClientToScreen(hwnd, &mut at);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, 0, hwnd, None).0;
        let _ = DestroyMenu(menu);
        // The editor may have been closed while its menu was open.
        if picked > 0 && GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Eq == ptr {
            (*ptr).scale = picked as usize - 1;
            let _ = InvalidateRect(hwnd, None, false);
        }
        return LRESULT(0);
    }
    let eq = &mut *ptr;
    let mouse = || ((lparam.0 & 0xFFFF) as i16 as f32, (lparam.0 >> 16 & 0xFFFF) as i16 as f32);
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            eq.paint();
            let _ = EndPaint(hwnd, &ps);
        }
        WM_ERASEBKGND => return LRESULT(1),
        // The next frame of a knob that follows the mouse (see pace.rs).
        pace::WM_FRAME => {
            if eq.aim.is_some() {
                let _ = InvalidateRect(hwnd, None, false);
            }
            if eq.step(false) {
                pace::want(hwnd);
            }
            let _ = RedrawWindow(hwnd, None, None, RDW_UPDATENOW);
        }
        WM_TIMER => {
            eq.step(false);
            eq.tick();
            let _ = InvalidateRect(hwnd, None, false);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let (x, y) = mouse();
            eq.down(x, y, msg == WM_LBUTTONDBLCLK);
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse();
            if eq.drag.is_some() {
                eq.aim = Some((x, y));
                pace::want(hwnd);
            }
        }
        WM_LBUTTONUP => {
            eq.end_drag();
            let _ = InvalidateRect(hwnd, None, false);
            let _ = ReleaseCapture();
        }
        WM_CAPTURECHANGED => eq.end_drag(),
        // The second of two quick clicks arrives as a double click.
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => {
            let (x, y) = mouse();
            eq.right(x, y);
        }
        WM_MOUSEWHEEL => {
            let (x, y) = mouse();
            let mut pt = POINT { x: x as i32, y: y as i32 };
            let _ = ScreenToClient(hwnd, &mut pt);
            eq.wheel(pt.x as f32, pt.y as f32, (wparam.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0);
            let _ = InvalidateRect(hwnd, None, false);
            pace::want(hwnd);
        }
        WM_EDIT_DONE => {
            if eq.edit.is_some_and(|(edit, _)| edit.0 as isize == lparam.0) {
                eq.close_edit(wparam.0 == 1);
            }
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER);
            OPEN.with(|o| o.borrow_mut().retain(|(_, h)| *h != hwnd.0 as isize));
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(ptr));
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

/// The value box: Enter and Escape (and losing the focus) report to the editor instead of beeping.
unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    crate::embed::guard("an equalizer value box", || DefWindowProcW(hwnd, msg, wparam, lparam), || box_proc(hwnd, msg, wparam, lparam))
}

unsafe fn box_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let old = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    let done = |commit: bool| {
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            let _ = PostMessageW(owner, WM_EDIT_DONE, WPARAM(commit as usize), LPARAM(hwnd.0 as isize));
        }
    };
    let enter_or_escape = wparam.0 == 0x0D || wparam.0 == 0x1B;
    match msg {
        WM_KEYDOWN if enter_or_escape => {
            done(wparam.0 == 0x0D);
            return LRESULT(0);
        }
        WM_CHAR if enter_or_escape => return LRESULT(0),
        WM_KILLFOCUS => done(false),
        _ => {}
    }
    CallWindowProcW(std::mem::transmute::<isize, WNDPROC>(old), hwnd, msg, wparam, lparam)
}
