//! PotatoDeck: a custom control surface for Voicemeeter Potato.
//!
//! One borderless 1645x770 window drawn with Direct2D, laid out like the Voicemeeter Potato mixer.
//! Every control reads and writes a Voicemeeter parameter through the Voicemeeter Remote API, so a
//! change made here happens in Voicemeeter and a change made in Voicemeeter shows up here.
//!
//! `potatodeck --probe <parameter> [value]` prints a parameter (and tests a value, then puts the old one back).
//! `potatodeck --set <parameter> <value>` writes one parameter.
//!
//! The same window also runs inside a host process as a child window: see embed.rs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::time::{Duration, Instant};

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
};
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, InvalidateRect, RedrawWindow, ScreenToClient, PAINTSTRUCT, RDW_INVALIDATE, RDW_UPDATENOW};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::draw::*;
use crate::layout::*;
use crate::vm::Vm;
use crate::{aim, apps, detail, embed, eq, host, insert, knobs, lamps, layers, menu, pace, panelwin, recorder, theme, valedit};

const TIMER: usize = 1;
/// For testing the embedded edition only: with the environment variable PD_EMBED_TEST set, this message
/// makes the window procedure fail on purpose, to check that the failure stays inside the deck.
const WM_TEST_FAIL: u32 = WM_APP + 0x7E;
/// Posted by the timer: a click that had to wait for the link can be carried out now (`App::waiting`).
const WM_WAITED: u32 = WM_APP + 0x53;
/// What the value box is editing, besides a parameter (its index): names from here on (8 strips, then
/// 8 buses), and the values of the detailed parameters.
const EDIT_LABEL: usize = 0x1_0000;
const EDIT_DETAIL: usize = 0x2_0000;
/// Left and right edge of the first virtual input's column.
const VIRT_COLUMN: (f32, f32) = (798.0, 906.0);
/// How long a value written here wins over what Voicemeeter reports back.
const HOLD: Duration = Duration::from_millis(350);
/// While something is dragged, the parameters are read a few at a time: once round in this time.
const SCAN: Duration = Duration::from_millis(45);
/// The least time between two reads of the names and devices, and the same during a drag.
const STRINGS_GAP: Duration = Duration::from_millis(250);
const STRINGS_GAP_DRAG: Duration = Duration::from_millis(1000);

/// What is left to do after a mouse click was handled. These steps run their own message loop (a menu, a
/// dialog, moving the window) or send messages back to this window, so they are carried out by
/// `run_after`, when nothing of the `App` is borrowed any more: timer and paint keep working meanwhile.
enum After {
    Nothing,
    /// A drag began: follow the mouse outside the window too.
    Capture,
    /// The empty header was pressed there: the window moves, and a plain click counts for what is there.
    MoveWindow { x: f32, y: f32 },
    Minimize,
    Close,
    /// The cassette label: choose an audio file.
    Cassette,
    /// The main menu, at these client coordinates.
    MainMenu { x: f32, y: f32 },
    /// The same, always PotatoDeck's own copy of it.
    OwnMenu { x: f32, y: f32 },
    /// The menu the original opens for a right click at this place, shown under the mouse.
    OriginalMenu { x: f32, y: f32 },
    /// A plain click for the original at this place (it opens no menu there).
    OriginalClick { x: f32, y: f32 },
    /// The menu of a virtual input's name (0 to 2), under the mouse.
    Virtual { k: usize, x: f32, y: f32 },
    /// The box to type a name (see `EDIT_LABEL`).
    Label(usize),
    /// The box to type a value: where, the text and what it is for.
    Value { x: f32, y: f32, text: String, tag: usize },
    /// The dialogs of the original behind a right click on VBAN and on the cassette.
    VbanChat,
    TapeOptions,
    /// The menu of the Reverb or the Delay box ("Reverb", "Delay"), at these client coordinates.
    Fx { fx: &'static str, x: f32, y: f32 },
    /// Device selection for `target` ("Bus[0]", "Strip[2]"). (x, y): where the click was;
    /// `at`: where the original puts its dialog, in client coordinates.
    Device { target: String, output: bool, x: f32, y: f32, at: (i32, i32) },
}

/// A click for the original, passed on when the mouse button is let go: the original's menus take the
/// state of the real button into account.
struct Held {
    /// The button that is down on the deck.
    right: bool,
    x: f32,
    y: f32,
    /// The mouse on the screen.
    mouse: POINT,
    /// The menu that opens (none: a plain click), and where on the screen.
    menu: Option<(POINT, host::Asked)>,
}

struct Drag {
    widget: usize,
    /// Mouse Y and parameter value when the drag began (knobs), or grab offset from the knob centre (faders).
    y0: f32,
    v0: f32,
    /// The gains a fader over several sub-mixes found when the drag began.
    mixes: Vec<(usize, f32)>,
}

/// The parts of a frame that seldom change, each drawn anew only when it did (see `App::bake`).
struct Sheets {
    /// Captions and controls, on a see-through ground.
    top: Sheet,
    /// The pictures with `top` over them: all of the window but what moves.
    base: Sheet,
}

/// Which pictures `draw_pictures` found to draw.
#[derive(Default)]
struct Pictured {
    /// The background or a section has one, or the deck has a colour of the user's.
    any: bool,
    pads: [bool; 5],
    /// The Reverb and the Delay button.
    effects: [bool; theme::EFFECTS],
}

struct App {
    hwnd: HWND,
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    gfx: Option<Gfx>,
    sheets: Option<Sheets>,
    /// The control last moved with the mouse or the wheel. It is drawn on every frame, over the sheets.
    hot: usize,
    /// During a drag: the newest mouse position, not yet worked in.
    aim: Option<(f32, f32)>,
    /// Values of the control being moved, on their way to Voicemeeter.
    outbox: pace::Outbox,
    /// Voicemeeter changed something that is not read yet.
    unread: bool,
    /// During a drag: how far the current round of reads has come, and when it last went on.
    cursor: usize,
    scanned: Instant,
    /// The same for the names and devices, and when they were read.
    strings_due: bool,
    strings_at: Instant,
    vm: Option<Vm>,
    /// Voicemeeter is running and answering.
    live: bool,
    params: Params,
    widgets: Vec<Widget>,
    drag: Option<Drag>,
    ticks: u32,
    /// Which INTELLIPAN panel each hardware input shows (right-click the panel to change it).
    panel: [usize; 5],
    /// The routing buttons show the gain the strip has on each bus ("12.0") in place of the bus name
    /// ("A1"). A right-click on any routing button switches, as in the original.
    route_values: bool,
    /// For each routing button: its parameter (Strip[i].A1 ...) -> the gain shown in that view (Strip[i].GainLayer[k]).
    layer_of: HashMap<usize, usize>,
    in_levels: [f32; 34],
    out_levels: [f32; 64],
    /// What the meters show: the levels, falling back slowly after a peak as in the original.
    in_shown: [f32; 34],
    out_shown: [f32; 64],
    /// When the shown levels were last moved.
    shown_at: std::time::Instant,
    strip_device: [String; 5],
    strip_label: [String; 8],
    out_device: String,
    out_rate: f32,
    /// The application list of the first virtual input.
    apps: apps::Apps,
    // Header text, menu state, cassette recorder
    header: menu::Header,
    recorder: recorder::Recorder,
    /// Which of the header's R and A boxes are lit.
    lamps: lamps::Lamps,
    /// The open panels of detailed compressor, gate and denoiser values.
    details: detail::Details,
    /// Ctrl and Shift as the last mouse message reported them.
    ctrl: bool,
    shift: bool,
    /// The strips' gain on each bus (`Strip[i].GainLayer[k]`), and the buses' SEL buttons.
    layers: [[usize; 8]; 8],
    sel: [usize; 8],
    /// Several SEL are on: their sub-mix faders keep their distance (the original's slider mode).
    relative: bool,
    bus_label: [String; 8],
    /// The limiter type of each input strip and each physical bus: true = the second one (green).
    limit_type: [bool; 13],
    /// The virtual insert of each input strip.
    inserts: insert::Inserts,
    /// A click to pass on when the button is released, and one that waits for the link.
    held: Option<Held>,
    waiting: Option<After>,
    /// The audio file on its way to the recorder: shown on the cassette once Voicemeeter has taken it.
    tape: Option<String>,
    /// Background picture and window size.
    theme: theme::Theme,
    /// The corner grip is being dragged: window width minus mouse X, and window height minus mouse Y, at the grab.
    resize: Option<(i32, i32)>,
    started: Instant,
    /// When a level last changed.
    moving: Instant,
    /// Inside a host: how often a login was tried after the first, and when the next try is due.
    connects: u32,
    next_connect: Instant,
}

impl App {
    fn set(&mut self, id: usize, v: f32) {
        if id == NONE {
            return;
        }
        self.outbox.forget(id);
        self.params.vals[id] = v;
        self.params.touched[id] = Some(Instant::now());
        if let Some(vm) = &self.vm {
            vm.set(&self.params.names[id], v);
        }
    }

    /// Like `set`, for a value that follows the mouse or the wheel: shown at once, written at a pace
    /// Voicemeeter can use (`send`).
    fn follow(&mut self, id: usize, v: f32) {
        if id == NONE || self.params.vals[id] == v {
            return;
        }
        self.params.vals[id] = v;
        self.params.touched[id] = Some(Instant::now());
        self.outbox.put(id, v);
    }

    /// Writes what `follow` left to write. `last`: all of it now, whenever the last write was.
    fn send(&mut self, last: bool) {
        self.details.send(last, self.vm.as_ref());
        let now = Instant::now();
        for (id, v) in self.outbox.take(now, last) {
            self.params.touched[id] = Some(now);
            if let Some(vm) = &self.vm {
                vm.set(&self.params.names[id], v);
            }
        }
    }

    /// The parameters of the control being dragged. They are the user's until the button is up.
    fn held(&self) -> Vec<usize> {
        let Some(drag) = &self.drag else { return Vec::new() };
        let Some(wd) = self.widgets.get(drag.widget) else { return Vec::new() };
        match &wd.kind {
            Kind::Pad { strip, px, py } => vec![px[self.panel[*strip]], py[self.panel[*strip]]],
            Kind::Surround { py } => vec![wd.param, *py],
            // While SEL is on, the gains on the selected buses.
            Kind::Fader { .. } if !drag.mixes.is_empty() => drag.mixes.iter().map(|m| m.0).collect(),
            Kind::Fader { .. } => self.fader_ids(wd),
            _ => vec![wd.param],
        }
    }

    fn read_params(&mut self, vm: Vm, from: usize, to: usize) {
        let held = self.held();
        for i in from..to {
            if held.contains(&i) || self.params.touched[i].is_some_and(|t| t.elapsed() < HOLD) {
                continue;
            }
            if let Some(v) = vm.get(&self.params.names[i]) {
                self.params.vals[i] = v;
            }
        }
    }

    /// During a drag nearly every tick finds something changed (the drag's own writes), so the reads are
    /// spread over the frames: `SCAN` for all parameters. What changes elsewhere still shows in time.
    fn read_some(&mut self) {
        let Some(vm) = self.vm.filter(|vm| !vm.busy()) else { return };
        let since = std::mem::replace(&mut self.scanned, Instant::now()).elapsed();
        if self.cursor == 0 && !std::mem::take(&mut self.unread) {
            return;
        }
        let all = self.params.names.len();
        let to = (self.cursor + share(all, since)).min(all);
        self.read_params(vm, self.cursor, to);
        self.cursor = if to == all { 0 } else { to };
    }

    /// Brings in the newest mouse position of a drag.
    fn aimed(&mut self) {
        if let Some((x, y)) = self.aim.take() {
            self.moved(x, y);
        }
    }

    /// One step of a drag, right before its frame. True when something is left to write.
    fn step(&mut self) -> bool {
        self.aimed();
        self.send(false);
        if self.dragging() {
            self.read_some();
        }
        !self.outbox.is_empty() || self.details.unsent()
    }

    fn val(&self, id: usize) -> f32 {
        if id == NONE {
            0.0
        } else {
            self.params.vals[id]
        }
    }

    /// Runs 30 times a second: keeps the link alive, pulls changes made in Voicemeeter, reads the meters.
    fn tick(&mut self) {
        self.ticks += 1;
        if self.ticks % 100 == 0 {
            if let Ok(path) = std::env::var("POTATODECK_LOG") {
                use std::io::Write;
                if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let _ = writeln!(file, "tick {} after {:.1} s", self.ticks, self.started.elapsed().as_secs_f32());
                }
            }
        }
        if self.vm.is_none() {
            if embed::on() {
                // Inside a host a failed login is tried again after 2 s, 10 s, then every 60 s.
                if Instant::now() >= self.next_connect {
                    self.vm = Vm::connect();
                    self.connects += 1;
                    self.next_connect = Instant::now() + Duration::from_secs(match self.connects {
                        0..=1 => 2,
                        2 => 10,
                        _ => 60,
                    });
                }
            } else if self.ticks % 60 == 1 {
                self.vm = Vm::connect();
            }
        }
        let Some(vm) = self.vm else { return };
        // Inside a host a new login runs on a helper thread: until it is done nothing is read, and the
        // values and meters stay as they are.
        if vm.busy() {
            self.moving = Instant::now();
            self.shown_at = Instant::now();
            return;
        }
        if self.ticks % 30 == 1 {
            self.live = vm.kind().is_some();
        }
        let dirty = vm.dirty();
        if dirty {
            CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        vm.check_link();
        // Besides Voicemeeter's own change flag: a full read at start-up and every two seconds.
        if dirty || self.ticks < 15 || self.ticks % 60 == 0 {
            self.unread = true;
            self.strings_due = true;
        }
        if self.dragging() {
            self.read_some();
        } else {
            // A round of reads broken off by the end of a drag begins again as a whole.
            if std::mem::take(&mut self.cursor) != 0 {
                self.unread = true;
            }
            if std::mem::take(&mut self.unread) {
                self.read_params(vm, 0, self.params.names.len());
            }
            self.scanned = Instant::now();
        }
        let gap = if self.dragging() { STRINGS_GAP_DRAG } else { STRINGS_GAP };
        if self.strings_due && (self.ticks < 15 || self.strings_at.elapsed() >= gap) {
            self.strings_due = false;
            self.strings_at = Instant::now();
            for i in 0..8 {
                self.strip_label[i] = vm.get_string(&format!("Strip[{i}].Label"));
                if i < 5 {
                    self.strip_device[i] = vm.get_string(&format!("Strip[{i}].device.name"));
                }
            }
            self.out_device = vm.get_string("Bus[0].device.name");
            self.out_rate = vm.get(&CString::new("Bus[0].device.sr").unwrap_or_default()).unwrap_or(0.0);
            self.header.refresh(&vm, &self.out_device, self.out_rate);
            // Not during a drag, which has no time to spare.
            if !self.dragging() {
                if self.inserts.read(&vm) {
                    CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                self.strings_due = self.inserts.unread();
            }
        }
        // A program began or ceased to use the insert driver: looked at twice a second.
        if self.ticks % 15 == 7 && !self.dragging() && self.inserts.look() {
            CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        // How several selected sub-mixes move together: set in the original's System Settings at any time.
        if self.ticks % 4 == 2 {
            self.read_slider_mode();
        }
        // The names of the buses, the limiter types and what the recorder records with: one of them on
        // every fourth look.
        if self.ticks % 4 == 0 {
            match (self.ticks / 4 % 23) as usize {
                21 => self.recorder.rate = vm.get_named("Recorder.samplerate").filter(|v| *v > 0.0).unwrap_or(self.out_rate),
                22 => self.recorder.channels = vm.get_named("Recorder.Channel").unwrap_or(0.0),
                k @ 0..=7 => self.bus_label[k] = vm.get_string(&format!("Bus[{k}].Label")),
                k => {
                    let i = k - 8;
                    let name = if i < 8 { format!("Option.LimTypeIn[{i}]") } else { format!("Option.LimTypeOut[{}]", i - 8) };
                    if let Some(v) = vm.get_named(&name) {
                        self.limit_type[i] = v > 0.5;
                    }
                }
            }
        }
        if self.tape.is_some() {
            if let Some(taken) = vm.answer("Recorder.load") {
                self.load_answered(taken);
            }
        }
        if self.ticks % 3 == 0 {
            self.details.read(Some(&vm));
        }
        let before = (self.in_levels, self.out_levels);
        for (ch, level) in self.in_levels.iter_mut().enumerate() {
            *level = vm.level(1, ch as i32);
        }
        for (ch, level) in self.out_levels.iter_mut().enumerate() {
            *level = vm.level(3, ch as i32);
        }
        // The meters rise at once and fall bit by bit: METER_FALL dB per second.
        let now = std::time::Instant::now();
        let fall = 10f32.powf(-METER_FALL * self.theme.meter_fall as f32 / 100.0 * now.duration_since(self.shown_at).as_secs_f32().min(0.5) / 20.0);
        self.shown_at = now;
        for (shown, level) in self.in_shown.iter_mut().zip(&self.in_levels).chain(self.out_shown.iter_mut().zip(&self.out_levels)) {
            *shown = if *level >= *shown { *level } else { (*shown * fall).max(*level) };
            if *shown < 0.000_01 {
                *shown = *level;
            }
        }
        // When another Remote API program logs out, Voicemeeter stops feeding this one: every level then
        // stays at its last value (measured). Levels that do not change at all mean that, so the link is
        // made anew: after one second when they are stuck on a sound, after five when all are zero
        // (which is also what real silence looks like).
        let stuck = before.0.iter().zip(&self.in_levels).all(|(a, b)| a.to_bits() == b.to_bits())
            && before.1.iter().zip(&self.out_levels).all(|(a, b)| a.to_bits() == b.to_bits());
        if !stuck {
            vm.alive();
            self.moving = Instant::now();
        }
        let silent = self.in_levels.iter().chain(&self.out_levels).all(|v| *v == 0.0);
        // Inside a host, silence is never taken for a dead link: a new login there disturbs every other
        // Remote API program, and silence is the ordinary state of an idle mixer.
        if silent && embed::on() {
            self.moving = Instant::now();
        }
        if self.moving.elapsed() > Duration::from_millis(if silent { 5000 } else { 1000 }) {
            vm.renew();
            // Set POTATODECK_LOG to a file path to have each renewal noted there (for testing).
            if let Ok(path) = std::env::var("POTATODECK_LOG") {
                use std::io::Write;
                if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let _ = writeln!(file, "link renewed at tick {} (silent: {silent})", self.ticks);
                }
            }
            self.moving = Instant::now();
        }
        // The cassette clock follows the transport state Voicemeeter reports.
        let (playing, recording, paused) = (self.val_named("Recorder.play") > 0.5, self.val_named("Recorder.record") > 0.5, self.val_named("Recorder.pause") > 0.5);
        self.recorder.tick(playing, recording, paused);
    }

    fn read_slider_mode(&mut self) {
        // Nothing can be read during a new login: it stays as it was.
        if let Some(v) = self.vm.as_ref().and_then(|vm| vm.get_named("Option.SliderMode")) {
            self.relative = v > 0.5;
        }
    }

    /// Voicemeeter took the audio file for its recorder, or refused it.
    fn load_answered(&mut self, taken: bool) {
        if let Some(path) = self.tape.take().filter(|_| taken) {
            self.recorder.loaded(path);
        }
    }

    /// The interface is locked, and this place belongs to what the original locks: everything but the
    /// recorder (and here the header's buttons).
    fn barred(&self, x: f32, y: f32) -> bool {
        host::locked()
            && !((1145.0..1451.0).contains(&x) && (100.0..285.0).contains(&y))
            && !self.hit(x, y).is_some_and(|i| matches!(self.widgets[i].kind, Kind::Win(_) | Kind::Toggle { style: Tog::Vban, .. }))
    }

    /// The settings window, when open, shows the free pictures as they are now.
    fn tell_layers(&self) {
        unsafe { panelwin::set_layers(panelwin::LayerRows::of(&self.theme)) };
    }

    /// The settings window, when open, says which pictures are not shown or not whole.
    fn tell_notes(&self) {
        unsafe { panelwin::set_notes((0..panelwin::COUNT).map(|i| self.theme.note(i)).chain([self.theme.image_note()])) };
        self.tell_layers();
    }

    /// The settings window, when open, shows place `panel` as it is now.
    fn tell_settings(&self, panel: usize) {
        let row = panelwin::Row::of(&self.theme, panel);
        unsafe {
            panelwin::set_caption(panel, &self.theme.caption(panel));
            panelwin::set_picture(panel, row.path, row.count, row.opacity);
            panelwin::set_fit(panel, self.theme.fit(panel));
        }
    }

    /// What is at the point, and the page of the settings window that changes it.
    fn settings_for(&self, x: f32, y: f32) -> aim::Aim {
        use panelwin::{APPS, BACKGROUND, BUTTONS, CASSETTE, COMMON, DETAILS, EFFECTS, FADERS, HEADER, LOOK, METERS, OUTPUTS, PANELS, ROUNDS, ROUTING, SURROUND_TAB};
        let found = |name: &str, area: Option<aim::Area>, page: (usize, usize), spot: Option<usize>| aim::Aim { name: name.to_string(), areas: area.into_iter().collect(), page, spot, on_deck: false, round: None };
        if self.theme.layers.on {
            return found("Free pictures", None, (BACKGROUND, 1), None);
        }
        // An open panel of Comp., Gate or Denoiser lies over everything else.
        if let Some(strip) = self.details.at(x, y) {
            return found("Comp., Gate, Denoiser panel", Some(detail::Details::area(strip)), (LOOK, DETAILS), Some(140));
        }
        // A panel's handle, before the panel around it.
        if self.gfx.iter().chain(self.sheets.as_ref().map(|s| &s.top.g)).any(|g| g.handle_near(x, y)) {
            return found("Handle", Some((x - 11.0, y - 11.0, 22.0, 22.0)), (LOOK, PANELS), Some(10));
        }
        // The level meters.
        let within = |a: &aim::Area| x >= a.0 && x < a.0 + a.2 && y >= a.1 && y < a.1 + a.3;
        let shown = |a: &aim::Area| virtual_input(a.0).is_none_or(|k| self.apps.place[k] == apps::Place::Below);
        if let Some(area) = aim::meters().into_iter().find(|a| within(a) && shown(a)) {
            return found("Level meter", Some(area), (LOOK, METERS), None);
        }
        if self.apps.over(x, y) {
            return found("App list", virtual_input(x).map(|k| ([800.0, 908.0, 1021.0][k], y - 16.0, 104.0, 32.0)), (LOOK, APPS), Some(103));
        }
        if let Some(i) = self.hit(x, y) {
            let wd = &self.widgets[i];
            let area = Some((wd.x, wd.y, wd.w, wd.h));
            let look = |name: &str, tab: usize, spot: usize| found(name, area, (LOOK, tab), Some(spot));
            return match &wd.kind {
                Kind::Pad { strip, .. } => found("INTELLIPAN panel", area, (*strip, 0), None),
                Kind::Surround { .. } => found("Front / Rear panel", area, (LOOK, SURROUND_TAB), None),
                Kind::Fader { .. } => look("Fader", FADERS, 2),
                Kind::Limit { .. } => found("Level meter", area, (LOOK, METERS), None),
                Kind::Toggle { label, style: Tog::Bus, .. } => look(&format!("{label} button"), ROUTING, 108),
                Kind::Toggle { label, style: Tog::Box, .. } => found(label, area, (theme::EFFECT + effect_of(wd).unwrap_or(0), 0), None),
                Kind::Toggle { label, color, .. } => {
                    let spot = match *color {
                        _ if *label == "EQ" && wd.h < 20.0 => 151,
                        RED => 15,
                        YELLOW => 16,
                        BLUE => 18,
                        SAND => 19,
                        _ => 17,
                    };
                    look(&format!("{label} button"), BUTTONS, spot)
                }
                Kind::Mode { .. } => look("Bus mode button", BUTTONS, 20),
                Kind::Knob { style: KnobStyle::Tiny, .. } => aim::Aim { round: round_of(wd), ..look("External FX Return knob", ROUNDS, 107) },
                Kind::Knob { .. } => aim::Aim { round: round_of(wd), ..look("Round knob", ROUNDS, 106) },
                Kind::DeviceOut { .. } => look("HARDWARE OUT button", OUTPUTS, 109),
                Kind::Win(_) => look("Menu and settings buttons", EFFECTS, 113),
                Kind::Action { .. } => look("Cassette button", CASSETTE, 112),
                Kind::Insert { .. } | Kind::DeviceIn { .. } => look("Text", COMMON, 1),
            };
        }
        if let Some((name, area, spot)) = recorder::Recorder::part(x, y) {
            return found(name, Some(area), (LOOK, panelwin::CASSETTE_PARTS), Some(spot));
        }
        // The cassette around its buttons.
        if (1156.0..1392.0).contains(&x) && (111.0..285.0).contains(&y) {
            return found("Cassette", Some((1156.0, 111.0, 236.0, 174.0)), (LOOK, CASSETTE), None);
        }
        // The separator lines: the long ones, and those beside the section titles.
        if let Some(line) = [797.0, 1133.0].into_iter().find(|line| (x - line).abs() <= 5.0) {
            return found("Separator line", Some((line - 1.0, 2.0, 3.0, H - 4.0)), (LOOK, COMMON), Some(11));
        }
        if x >= 1140.0 && ((298.0..307.0).contains(&y) || (757.0..766.0).contains(&y) || ((79.0..88.0).contains(&y) && x >= 1452.0)) {
            return found("Separator line", Some((if y < 90.0 { 1452.0 } else { 1140.0 }, y - 4.0, if y < 90.0 { 186.0 } else { 498.0 }, 8.0)), (LOOK, COMMON), Some(11));
        }
        if let Some((area, spot)) = aim::in_header(x, y) {
            return found("Header", Some(area), (LOOK, HEADER), spot);
        }
        found("Background", None, (BACKGROUND, 0), None)
    }

    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.widgets.iter().rposition(|w| !self.hidden(w) && x >= w.x && x < w.x + w.w && y >= w.y && y < w.y + w.h && self.reached(w, x))
    }

    /// A fader is found as wide as its knob's shape is (the round one fills the whole lane).
    fn reached(&self, w: &Widget, x: f32) -> bool {
        match w.kind {
            Kind::Fader { r, half, .. } => (x - w.x - w.w / 2.0).abs() <= self.theme.knob.reach(r, half),
            _ => true,
        }
    }

    /// The equalizer and panner of a virtual input exist only in its second view;
    /// in the first view the application list fills that place. The insert buttons come and go, whatever the view.
    fn hidden(&self, w: &Widget) -> bool {
        if let Kind::Insert { strip } = w.kind {
            return !self.inserts.shown(strip);
        }
        (105.0..345.0).contains(&w.y) && virtual_input(w.x + w.w / 2.0).is_some_and(|k| self.apps.place[k] == apps::Place::Top)
    }

    /// The controls that are hidden or lie under an open panel of Comp., Gate or Denoiser.
    fn unseen(&self) -> Vec<aim::Area> {
        let under = |w: &Widget| self.details.at(w.x + w.w / 2.0, w.y + w.h / 2.0).is_some();
        self.widgets.iter().filter(|w| self.hidden(w) || under(w)).map(|w| (w.x, w.y, w.w, w.h)).collect()
    }

    /// Remembers Ctrl and Shift from a mouse message.
    fn keys(&mut self, wparam: WPARAM) {
        self.shift = wparam.0 & 0x4 != 0;
        self.ctrl = wparam.0 & 0x8 != 0;
    }

    unsafe fn down(&mut self, x: f32, y: f32, double: bool) -> After {
        self.held = None;
        // What the wheel left to write goes out before the click changes anything.
        self.send(true);
        // While pictures are moved, no control reacts.
        if self.theme.layers.on {
            let press = self.theme.layers.down(x, y);
            self.tell_layers();
            return if press == layers::Press::Grabbed { After::Capture } else { After::Nothing };
        }
        if self.barred(x, y) {
            return if y < HEADER_H && self.hit(x, y).is_none() { After::MoveWindow { x, y } } else { After::Nothing };
        }
        // The application list takes its own clicks, but for the insert button at its top edge.
        let inserted = self.hit(x, y).is_some_and(|i| matches!(self.widgets[i].kind, Kind::Insert { .. }));
        if !inserted && self.apps.down(x, y) {
            return After::Capture;
        }
        // So do the open panels of detailed values.
        if self.details.at(x, y).is_some() {
            return if self.details.down(x, y, double, self.vm.as_ref()) { After::Capture } else { After::Nothing };
        }
        // The cassette label opens the file dialog.
        if recorder::Recorder::hit(x, y) {
            return After::Cassette;
        }
        // The strip of tape: the original goes to that place in the file.
        if recorder::Recorder::tape(x, y) {
            return After::OriginalClick { x, y };
        }
        let Some(i) = self.hit(x, y) else {
            // Empty part of the header: drag the window.
            return if y < HEADER_H { After::MoveWindow { x, y } } else { After::Nothing };
        };
        let wd = self.widgets[i].clone();
        let v = self.shown(&wd);
        match wd.kind {
            Kind::Knob { def, .. } => {
                if double {
                    self.set(wd.param, def);
                } else {
                    self.grab(i, y, v);
                    return After::Capture;
                }
            }
            // Like the original: a click on the track does not jump, the knob follows the drag from where it is.
            Kind::Fader { .. } => {
                if double {
                    self.set_fader(&wd, 0.0, false);
                } else {
                    self.grab(i, y, v);
                    return After::Capture;
                }
            }
            // Like the original, the VBAN button opens the VBAN dialog; it does not switch VBAN.
            Kind::Toggle { style: Tog::Vban, .. } => menu::vban(self.vm.as_ref()),
            Kind::Toggle { label: "SEL", .. } => self.select(wd.param),
            // With Ctrl, a gain of the value view is typed.
            Kind::Toggle { style: Tog::Bus, .. } if self.ctrl && self.route_values && self.layer_of.contains_key(&wd.param) => {
                let layer = self.layer_of[&wd.param];
                return After::Value { x: wd.x + wd.w / 2.0, y: wd.y, text: format!("{:.1}", self.val(layer)), tag: layer };
            }
            Kind::Toggle { states, .. } => self.set(wd.param, ((v.round() as i32 + 1) % states) as f32),
            // The limiter of a meter: Ctrl changes its type, a double click switches it off.
            Kind::Limit { .. } => {
                if double {
                    self.set(wd.param, LIMIT_OFF);
                } else if self.ctrl {
                    self.limit_kind(wd.param);
                } else {
                    self.grab(i, y, v);
                    return After::Capture;
                }
            }
            Kind::Pad { strip, px, py } => {
                if double {
                    self.set(px[self.panel[strip]], 0.0);
                    self.set(py[self.panel[strip]], 0.0);
                } else {
                    self.grab(i, 0.0, 0.0);
                    self.moved(x, y);
                    return After::Capture;
                }
            }
            Kind::Surround { py } => {
                if double {
                    self.set(wd.param, 0.0);
                    self.set(py, 0.0);
                    // The original goes back to the normal multichannel mode too.
                    if let (Some(vm), Some(strip)) = (&self.vm, self.strip_of(wd.param)) {
                        vm.set(&CString::new(format!("Strip[{strip}].Mode")).unwrap_or_default(), 0.0);
                    }
                } else {
                    self.grab(i, 0.0, 0.0);
                    self.moved(x, y);
                    return After::Capture;
                }
            }
            Kind::Mode { ids } => {
                let next = (self.mode_of(&ids) + 1) % ids.len();
                self.pick_mode(&ids, next);
            }
            // The record button once more: the original pauses, and goes on.
            Kind::Action { icon: Icon::Record } if self.val_named("Recorder.record") > 0.5 || self.val_named("Recorder.pause") > 0.5 => {
                return After::OriginalClick { x: wd.x + wd.w / 2.0, y: wd.y + wd.h / 2.0 };
            }
            Kind::Action { icon } => {
                if let Some(vm) = &self.vm {
                    let name = &self.params.names[wd.param];
                    if matches!(icon, Icon::Rewind | Icon::Forward) { vm.fire(name) } else { vm.press(name) }
                }
            }
            // The original opens its dialog over its own window at these places (measured).
            Kind::DeviceOut { bus } => return After::Device { target: format!("Bus[{bus}]"), output: true, x: wd.x + wd.w / 2.0, y: wd.y + wd.h / 2.0, at: (1041, 42) },
            Kind::Insert { strip } => self.inserts.switch(strip, self.vm.as_ref()),
            Kind::DeviceIn { strip } => {
                return After::Device { target: format!("Strip[{strip}]"), output: false, x: wd.x + 57.0, y: wd.y + 31.0, at: (wd.x as i32, 98) }
            }
            Kind::Win(WinBtn::Minimize) => return After::Minimize,
            Kind::Win(WinBtn::Close) => return After::Close,
            Kind::Win(WinBtn::Menu) => return After::MainMenu { x: wd.x, y: wd.y + wd.h },
            Kind::Win(WinBtn::Help) => menu::help(self.vm.as_ref()),
            Kind::Win(WinBtn::Settings) => menu::settings(self.vm.as_ref()),
        }
        After::Nothing
    }

    /// The mouse was taken away in the middle of a drag (another window came to the front, a menu
    /// opened): the drag is over. Without this the control would go on following the bare cursor.
    fn end_drag(&mut self) {
        // Where the mouse was last still counts, and the last value is written whatever the pace.
        self.aimed();
        self.send(true);
        for id in self.held() {
            if id != NONE {
                self.params.touched[id] = Some(Instant::now());
            }
        }
        self.drag = None;
        self.apps.up();
        self.details.up();
        if self.theme.layers.up() {
            self.theme.save();
            self.tell_layers();
        }
    }

    fn grab(&mut self, widget: usize, y0: f32, v0: f32) {
        let wd = &self.widgets[widget];
        let mixes = match wd.kind {
            Kind::Fader { .. } => self.fader_ids(wd).into_iter().map(|id| (id, self.val(id))).collect(),
            _ => Vec::new(),
        };
        self.hot = widget;
        self.aim = None;
        self.drag = Some(Drag { widget, y0, v0, mixes });
    }

    /// Something follows the mouse.
    fn dragging(&self) -> bool {
        self.drag.is_some() || self.apps.dragging() || self.details.dragging() || self.theme.layers.dragging()
    }

    fn moved(&mut self, x: f32, y: f32) {
        self.apps.moved(x);
        self.details.moved(x, self.shift);
        self.theme.layers.moved(x, y);
        let Some(d) = &self.drag else { return };
        let (y0, v0) = (d.y0, d.v0);
        let wd = self.widgets[d.widget].clone();
        match wd.kind {
            Kind::Knob { min, max, .. } => {
                // 150 px of vertical travel covers the whole range.
                let v = (v0 + (y0 - y) * (max - min) / 150.0).clamp(min, max);
                self.follow(wd.param, (v * 10.0).round() / 10.0);
            }
            // Measured fader law (layout::fader_y / fader_db) and INTELLIPAN handle travel.
            Kind::Fader { zero_y, px_db, .. } => {
                let v = fader_db(zero_y, px_db, fader_y(zero_y, px_db, v0) + (y - y0));
                if !self.relative || d.mixes.len() < 2 {
                    return self.set_fader(&wd, v, true);
                }
                // From where each sub-mix was at the start, so that the end of the scale costs no distance.
                for (id, start) in d.mixes.clone() {
                    self.follow(id, ((start + v - v0).clamp(GAIN_MIN, GAIN_MAX) * 10.0).round() / 10.0);
                }
            }
            // A bare click on a meter changes nothing: the limit follows the mouse once it has moved.
            Kind::Limit { strip, top, h } => {
                if (y - y0).abs() >= 3.0 || self.val(wd.param) != v0 {
                    self.follow(wd.param, meter_db(strip, top, h, y).clamp(self.range_of(wd.param).0, LIMIT_OFF));
                }
            }
            Kind::Pad { strip, px, py } => {
                let k = self.panel[strip];
                let (cx, home) = pad_centre(&wd);
                self.follow(px[k], (((x - cx) / PAD_PX_X).clamp(-0.5, 0.5) * 100.0).round() / 100.0);
                self.follow(py[k], (((home - y) / PAD_PX_Y).clamp(0.0, 1.0) * 100.0).round() / 100.0);
            }
            Kind::Surround { py } => {
                let (cx, cy) = (wd.x + wd.w / 2.0, wd.y + wd.h / 2.0);
                self.follow(wd.param, (((x - cx) / (wd.w - 15.0)).clamp(-0.5, 0.5) * 100.0).round() / 100.0);
                self.follow(py, (((cy - y) / (wd.h - 14.0)).clamp(-0.5, 0.5) * 100.0).round() / 100.0);
            }
            _ => {}
        }
    }

    fn wheel(&mut self, x: f32, y: f32, notches: f32) {
        if self.theme.layers.on || self.barred(x, y) {
            return;
        }
        if self.details.at(x, y).is_some() {
            return self.details.wheel(x, y, notches);
        }
        if self.apps.wheel(x, y, notches) {
            return;
        }
        let Some(i) = self.hit(x, y) else { return };
        let wd = self.widgets[i].clone();
        if matches!(wd.kind, Kind::Knob { .. } | Kind::Fader { .. }) && self.drag.is_none() {
            self.hot = i;
        }
        let v = self.shown(&wd);
        // Whole notches go to whole decibels; the small steps of a fine wheel or a touchpad count as they are.
        let step_db = |v: f32| if notches.abs() >= 1.0 { (v + notches).round() } else { ((v + notches) * 10.0).round() / 10.0 };
        match wd.kind {
            Kind::Toggle { style: Tog::Bus, .. } if self.route_values && self.layer_of.contains_key(&wd.param) => {
                let layer = self.layer_of[&wd.param];
                self.follow(layer, step_db(self.val(layer)).clamp(GAIN_MIN, GAIN_MAX));
            }
            Kind::Knob { min, max, .. } => {
                let step = if max - min > 20.0 { 0.5 } else { (max - min) / 50.0 };
                self.follow(wd.param, (v + notches * step).clamp(min, max));
            }
            Kind::Fader { .. } => self.set_fader(&wd, step_db(v).clamp(GAIN_MIN, GAIN_MAX), true),
            _ => {}
        }
    }

    // Right-click behaviour checked on the original: the INTELLIPAN panel changes type, a fader opens a
    // box to type the gain, a bus mono button and a bus mode button step backwards, a routing button
    // switches all routing buttons between bus names and gain values, the Comp, Gate and Denoiser knobs
    // open their detailed values, a meter's limit is typed, and captions have the original's own menus.
    fn right(&mut self, x: f32, y: f32) -> After {
        self.held = None;
        self.send(true);
        if self.theme.layers.on {
            return After::Nothing;
        }
        // The two views of the first virtual input are the deck's own: they switch also while locked.
        if self.barred(x, y) && !(x >= VIRT_COLUMN.0 && x < 1133.0 && (105.0..490.0).contains(&y)) {
            return After::Nothing;
        }
        if self.details.at(x, y).is_some() {
            return match self.details.right(x, y) {
                Some((which, text, (x, y))) => After::Value { x: x + 30.0, y, text, tag: EDIT_DETAIL + which },
                None => After::Nothing,
            };
        }
        // The name of a virtual input.
        if x >= VIRT_COLUMN.0 && x < 1133.0 && (46.0..105.0).contains(&y) {
            return After::Virtual { k: virtual_input(x).unwrap_or(2), x, y };
        }
        // The INTELLIPAN caption: the strip's menu (reset, copy, paste, save, load).
        if (105.0..125.0).contains(&y) && STRIP_X.iter().any(|x0| x >= x0 + 7.0 && x < x0 + 120.0) {
            return After::OriginalMenu { x, y: 114.0 };
        }
        if recorder::Recorder::shell(x, y) {
            return After::TapeOptions;
        }
        // A bus's name beside its fader.
        if let Some(bus) = BUS_METER_X.iter().position(|m| x >= m - 2.0 && x < m + 17.0 && (576.0..604.0).contains(&y)) {
            return After::Label(8 + bus);
        }
        // The captions of the three knobs count as the knobs.
        let y = if (262.0..290.0).contains(&y) && x < VIRT_COLUMN.0 { 310.0 } else { y };
        // A right-click on the application list, or on the equalizer knobs above it, switches that
        // virtual input between its two views: application list alone, or equalizer and panner with the
        // list under them. (What switches the view in the original was not found; it has both views.)
        // Any right-click in the virtual inputs' upper area does it: application list, equalizer or panner.
        if x >= VIRT_COLUMN.0 && x < 1133.0 && (105.0..490.0).contains(&y) {
            if let Some(k) = virtual_input(x) {
                self.apps.place[k] = if self.apps.place[k] == apps::Place::Top { apps::Place::Below } else { apps::Place::Top };
            }
            return After::Nothing;
        }
        let Some(i) = self.hit(x, y) else { return After::Nothing };
        let wd = self.widgets[i].clone();
        let v = self.shown(&wd);
        // The Reverb and the Delay box of the SPECIAL FX section have a menu.
        if let Kind::Toggle { label, style: Tog::Box, .. } = &wd.kind {
            if let Some(fx) = ["Reverb", "Delay"].into_iter().find(|f| f == label) {
                return After::Fx { fx, x: wd.x, y: wd.y + wd.h };
            }
        }
        match wd.kind {
            Kind::Pad { strip, .. } => {
                self.panel[strip] = (self.panel[strip] + 1) % 3;
                // The panel's picture goes with its view.
                if self.theme.show_view(strip, self.panel[strip]) {
                    self.tell_settings(strip);
                }
            }
            Kind::Fader { .. } => {
                // The bottom end of a fader is for the name of its strip or bus, the rest for its value.
                if y >= wd.y + wd.h - 17.0 {
                    if let Some(k) = self.strip_of(wd.param).or(self.bus_of(wd.param).map(|bus| 8 + bus)) {
                        return After::Label(k);
                    }
                }
                return After::Value { x: wd.x + wd.w / 2.0, y: wd.y, text: format!("{v:.1}"), tag: wd.param };
            }
            Kind::Limit { .. } => return After::Value { x: wd.x + wd.w / 2.0, y: wd.y, text: format!("{v:.1}"), tag: wd.param },
            Kind::Knob { .. } => {
                let part = self.params.names[wd.param].to_string_lossy().rsplit('.').next().and_then(|name| match name {
                    "Comp" => Some(detail::Part::Comp),
                    "Gate" => Some(detail::Part::Gate),
                    "Denoiser" => Some(detail::Part::Denoiser),
                    _ => None,
                });
                match (part, self.strip_of(wd.param)) {
                    (Some(part), Some(strip)) => self.details.toggle(strip, part, self.vm.as_ref()),
                    _ => return After::Value { x: wd.x + wd.w / 2.0, y: wd.y, text: format!("{v:.1}"), tag: wd.param },
                }
            }
            // The device list, under the mouse. On the title and the device line of an input, too.
            Kind::DeviceIn { strip } => return After::Device { target: format!("Strip[{strip}]"), output: false, x: x + 14.0, y: y - 18.0, at: (0, 0) },
            Kind::DeviceOut { bus } => return After::Device { target: format!("Bus[{bus}]"), output: true, x: x + 14.0, y: y - 18.0, at: (0, 0) },
            Kind::Toggle { style: Tog::Vban, .. } => return After::VbanChat,
            // Right-click on an EQ button opens its parametric EQ editor, as in Voicemeeter.
            Kind::Toggle { label: "EQ", .. } => {
                let name = self.params.names[wd.param].to_string_lossy().into_owned();
                if let Some(target) = name.strip_suffix(".EQ.on") {
                    eq::open(self.hwnd, &self.d2d, &self.dwrite, self.vm, target);
                }
            }
            Kind::Toggle { style: Tog::Bus, .. } if self.layer_of.contains_key(&wd.param) => self.route_values = !self.route_values,
            // Buttons with more than two states step backwards.
            Kind::Toggle { states, .. } if states > 2 => self.set(wd.param, ((v.round() as i32 + states - 1) % states) as f32),
            Kind::Mode { ids } => {
                let previous = (self.mode_of(&ids) + ids.len() - 1) % ids.len();
                self.pick_mode(&ids, previous);
            }
            _ => {}
        }
        After::Nothing
    }

    /// The input strip a parameter belongs to (`Strip[3].Gain`: 3).
    fn strip_of(&self, id: usize) -> Option<usize> {
        index_in(self.params.names.get(id)?.to_bytes(), b"Strip[")
    }

    fn bus_of(&self, id: usize) -> Option<usize> {
        index_in(self.params.names.get(id)?.to_bytes(), b"Bus[")
    }

    /// The gains a fader moves: its own, or, while SEL is on for one or more buses, those the strip has
    /// on these buses (the original's faders then show the mix of the selected bus).
    fn fader_ids(&self, wd: &Widget) -> Vec<usize> {
        let layers: Vec<usize> = match self.strip_of(wd.param) {
            Some(strip) => (0..8).filter(|&bus| self.val(self.sel[bus]) > 0.5).map(|bus| self.layers[strip][bus]).collect(),
            None => Vec::new(),
        };
        if layers.is_empty() { vec![wd.param] } else { layers }
    }

    /// The value a control shows. A fader over several sub-mixes shows the highest, as in the original.
    fn shown(&self, wd: &Widget) -> f32 {
        match wd.kind {
            Kind::Fader { .. } => self.fader_ids(wd).into_iter().map(|id| self.val(id)).fold(f32::NEG_INFINITY, f32::max),
            _ => self.val(wd.param),
        }
    }

    /// `follows`: the value follows the mouse or the wheel (see `follow`).
    fn set_fader(&mut self, wd: &Widget, v: f32, follows: bool) {
        let put = if follows { Self::follow } else { Self::set };
        let ids = self.fader_ids(wd);
        if ids.len() == 1 {
            return put(self, ids[0], v);
        }
        // Several sub-mixes: all to the same gain, or all by the same amount in the "relative" slider mode.
        let by = v - self.shown(wd);
        for id in ids {
            let to = if self.relative { self.val(id) + by } else { v };
            put(self, id, (to.clamp(GAIN_MIN, GAIN_MAX) * 10.0).round() / 10.0);
        }
    }

    /// A click on a SEL button: this bus alone, or none when it already was the only one. With Ctrl it is
    /// added or taken away.
    fn select(&mut self, id: usize) {
        self.read_slider_mode();
        let on = self.val(id) > 0.5;
        let others: Vec<usize> = self.sel.iter().copied().filter(|&other| other != id && self.val(other) > 0.5).collect();
        if self.ctrl {
            return self.set(id, if on { 0.0 } else { 1.0 });
        }
        if on && !others.is_empty() {
            // It stays, the others go.
        } else {
            self.set(id, if on { 0.0 } else { 1.0 });
        }
        for other in others {
            self.set(other, 0.0);
        }
    }

    /// Ctrl and a click on a meter: the other of the two limiter types.
    fn limit_kind(&mut self, id: usize) {
        let (i, name) = match (self.strip_of(id), self.bus_of(id)) {
            (Some(strip), _) => (strip, format!("Option.LimTypeIn[{strip}]")),
            (_, Some(bus)) if bus < 5 => (8 + bus, format!("Option.LimTypeOut[{bus}]")),
            _ => return,
        };
        self.limit_type[i] = !self.limit_type[i];
        if let Some(vm) = &self.vm {
            vm.set(&CString::new(name).unwrap_or_default(), if self.limit_type[i] { 1.0 } else { 0.0 });
        }
    }

    /// The lowest and highest value of a parameter, for what is typed.
    fn range_of(&self, id: usize) -> (f32, f32) {
        match self.widgets.iter().find(|wd| wd.param == id).map(|wd| &wd.kind) {
            Some(Kind::Knob { min, max, .. }) => (*min, *max),
            Some(Kind::Limit { .. }) => (if self.strip_of(id).is_some() { STRIP_LIMIT_MIN } else { BUS_LIMIT_MIN }, LIMIT_OFF),
            _ => (GAIN_MIN, GAIN_MAX),
        }
    }

    /// What was typed in the value box.
    fn typed(&mut self, tag: usize, text: &str) {
        if let Some(k) = (EDIT_LABEL..EDIT_LABEL + 16).contains(&tag).then(|| tag - EDIT_LABEL) {
            let (name, shown) = if k < 8 { (format!("Strip[{k}].Label"), &mut self.strip_label[k]) } else { (format!("Bus[{}].Label", k - 8), &mut self.bus_label[k - 8]) };
            *shown = text.to_string();
            if let Some(vm) = &self.vm {
                vm.set_string(&name, text);
            }
            return;
        }
        let Some(value) = valedit::number(text) else { return };
        if tag >= EDIT_DETAIL {
            return self.details.typed(tag - EDIT_DETAIL, value, self.vm.as_ref());
        }
        let (low, high) = self.range_of(tag);
        let value = (value.clamp(low, high) * 10.0).round() / 10.0;
        // A fader's value goes where the fader goes.
        match self.widgets.iter().find(|wd| wd.param == tag && matches!(wd.kind, Kind::Fader { .. })).cloned() {
            Some(wd) => self.set_fader(&wd, value, false),
            None => self.set(tag, value),
        }
    }

    fn pick_mode(&mut self, ids: &[usize; MODE_COUNT], mode: usize) {
        self.set(ids[mode], 1.0);
        for (k, id) in ids.iter().enumerate() {
            if k != mode {
                self.params.vals[*id] = 0.0;
                self.params.touched[*id] = Some(Instant::now());
            }
        }
    }

    fn mode_of(&self, ids: &[usize; MODE_COUNT]) -> usize {
        (1..ids.len()).find(|&k| self.params.vals[ids[k]] > 0.5).unwrap_or(0)
    }

    /// Draws the window. True when the render target was lost and the window must be drawn again.
    unsafe fn paint(&mut self) -> Result<bool> {
        if self.gfx.is_none() {
            let mut rc = RECT::default();
            GetClientRect(self.hwnd, &mut rc)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                // For the small picture in the settings window (aim::shoot).
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U { width: rc.right.max(1) as u32, height: rc.bottom.max(1) as u32 },
                // The frames are timed by pace.rs. Waiting for the screen as well could hold the thread for
                // 30 ms and more, when Windows composes slowly.
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
                ..Default::default()
            };
            let target = self.d2d.CreateHwndRenderTarget(&props, &hwnd_props)?;
            let g = Gfx::new(&target, self.dwrite.clone())?;
            g.hold_texts();
            self.gfx = Some(g);
            self.sheets = None;
            self.apps.new_target();
            self.theme.new_target();
        }
        if self.sheets.is_none() {
            let sheets = self.gfx.as_ref().and_then(|g| Some(Sheets { top: Sheet::new(g, false).ok()?, base: Sheet::new(g, true).ok()? }));
            self.sheets = sheets;
        }
        let Some(g) = self.gfx.as_ref() else { return Ok(false) };
        let under = self.sheets.as_ref().map(|sheets| (sheets, self.bake(sheets)));
        g.t.BeginDraw();
        self.look(g);
        let (pictured, handles, baked) = match under {
            Some((sheets, Ok(pictured))) => {
                let copied = g.sheet(&sheets.base).is_ok();
                g.see_through(pictured.any);
                g.handle_pic(self.theme.handle_pictured());
                self.draw_widgets(g, &pictured, |n| self.moving_part(n));
                (pictured, sheets.top.g.handle_spots(), copied)
            }
            Some((_, Err(_))) => (Pictured::default(), Vec::new(), false),
            // No room for the sheets: everything goes straight to the window.
            None => {
                g.t.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }));
                let pictured = self.draw_pictures(g);
                self.draw_frame(g, &pictured);
                g.texts();
                g.handle_pic(self.theme.handle_pictured());
                self.draw_widgets(g, &pictured, |_| Part::All);
                (pictured, Vec::new(), true)
            }
        };
        g.texts();
        g.see_through(false);
        self.recorder.draw_reels(g);
        g.see_through(pictured.any);
        // The handles' picture, where the handles would have been drawn.
        for (cx, cy, half, (px, py, pw, ph)) in g.handle_spots().into_iter().chain(handles) {
            // Made larger, it stays inside its panel.
            g.clip(px + 1.0, py + 1.0, pw - 2.0, ph - 2.0);
            self.theme.draw_handle(g, cx, cy, half);
            g.unclip();
        }
        // Before the apps: their texts and the lamps' letters go out in one group.
        self.draw_lamps(g);
        g.place(Some(knobs::PLACE_APPS));
        self.apps.draw(g);
        g.place(None);
        g.texts();
        self.draw_meters(g);
        self.draw_limits(g);
        g.place(Some(knobs::PLACE_DETAILS));
        self.details.draw(g, &self.theme, || {
            self.draw_pictures(g);
        });
        g.place(None);
        g.texts();
        // The frame of the picture being arranged keeps its own look, as the cassette does.
        if self.theme.layers.on {
            g.see_through(false);
            g.tints(None, None);
            g.thickness(1.0);
            g.lit([None; 9]);
            self.theme.layers.draw_frame(g);
            g.texts();
            self.look(g);
        }
        // The resize grip: three strokes in the bottom right corner.
        for k in 0..3 {
            let d = 4.0 + 4.0 * k as f32;
            g.line(W - 2.0, H - d, W - d, H - 2.0, 1.3, 0xAEBBC6, 0.8);
        }
        // For the settings window: a small picture of all this, then the marks of what is pointed at.
        if aim::shoot(g) | (panelwin::is_open() && aim::unseen(self.unseen())) {
            panelwin::redraw();
        }
        aim::draw(g);
        g.texts();
        // A failed EndDraw (device lost) means a new target next time.
        if g.t.EndDraw(None, None).is_err() || !baked {
            self.gfx = None;
            self.sheets = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// Brings the two sheets up to date. What goes on them is first only noted, which is quick, and drawn
    /// only when that differs from what they show; so nothing has to be kept in step with it by hand.
    unsafe fn bake(&self, sheets: &Sheets) -> Result<Pictured> {
        let (base, top) = (&sheets.base.g, &sheets.top.g);
        self.look(base);
        self.look(top);
        let mut pictured = Pictured::default();
        let under = base.note(|| pictured = self.draw_pictures(base));
        let controls = |g: &Gfx| {
            self.draw_frame(g, &pictured);
            self.draw_widgets(g, &pictured, |n| self.still_part(n));
        };
        top.handle_pic(self.theme.handle_pictured());
        let over = top.note(|| controls(top));
        if sheets.top.key.get() != Some((over, 0)) {
            top.handle_pic(self.theme.handle_pictured());
            sheets.top.draw((over, 0), controls)?;
        }
        if sheets.base.key.get() != Some((under, over)) {
            let mut copied = Ok(());
            sheets.base.draw((under, over), |g| {
                self.draw_pictures(g);
                copied = g.sheet(&sheets.top);
                g.texts_of(&sheets.top);
            })?;
            copied?;
        }
        Ok(pictured)
    }

    /// The zoom and the user's colours and sizes.
    unsafe fn look(&self, g: &Gfx) {
        g.zoom(zoom_of(self.hwnd));
        g.tints(self.theme.outlines, self.theme.text);
        g.fader_colour(self.theme.fader, self.theme.fader_line);
        g.meter_colour(self.theme.meter, self.theme.meter_back);
        g.more_colours(self.theme.fader_text, self.theme.meter_frame);
        g.meter_bars(self.theme.meter_bars);
        g.meter_top(self.theme.meter_top);
        g.handle(self.theme.handle);
        g.lit(self.theme.lit);
        g.sep(self.theme.sep, self.theme.shown[0]);
        g.surround_look(self.theme.surround);
        g.arrows(self.theme.arrows);
        g.set_knob_look(self.theme.knob);
        g.marks(self.theme.marks);
        g.sep_look(self.theme.sep_thick as f32 / 100.0, self.theme.sep_opacity as f32 / 100.0);
        g.handle_look(self.theme.handle_size as f32 / 100.0, self.theme.shown[3]);
        g.tape_btn(self.theme.tape_btn, self.theme.shown[2]);
        g.meter_look(self.theme.meter_mid, self.theme.meter_opacity, self.theme.meter_bright);
        g.thickness(self.theme.lines as f32 / 100.0);
    }

    /// The background and every picture that lies under the captions and controls.
    fn draw_pictures(&self, g: &Gfx) -> Pictured {
        // The deck's own colour lies under everything: it shows beside a picture that was moved or made
        // smaller, and through one that is not solid.
        g.see_through(false);
        match self.theme.base {
            Some(base) => g.own(|| g.fill(0.0, 0.0, W, H, base, 1.0)),
            None => {
                g.fill(0.0, 0.0, W, H, BG, 1.0);
                g.fill(0.0, 0.0, W, HEADER_H, HEADER, 1.0);
            }
        }
        let pictured = self.theme.draw(g);
        g.see_through(false);
        // The pictures of the sections lie over the background, under every control.
        let mut sectioned = false;
        for (k, (x, y, w, h)) in theme::SECTIONS.iter().enumerate() {
            sectioned |= self.theme.draw_panel(g, 5 + k, *x, *y, *w, *h, 0.0);
        }
        // The free pictures lie over these, from the lowest to the topmost.
        let free = self.theme.draw_layers(g);
        let mut found = Pictured { any: pictured || sectioned || free || self.theme.base.is_some(), pads: [false; 5], effects: [false; theme::EFFECTS] };
        // Each INTELLIPAN panel's own picture lies under the panel's drawing.
        for wd in &self.widgets {
            if let Kind::Pad { strip, .. } = &wd.kind {
                found.pads[*strip] = !self.hidden(wd) && self.theme.draw_panel(g, *strip, wd.x, wd.y, wd.w, wd.h, 8.0);
            }
            // So does the picture of the Reverb and of the Delay button: inside the middle of its outline, over
            // the colour the user gave the inside.
            if let Some(k) = effect_of(wd).filter(|k| self.theme.pictured(theme::EFFECT + k)) {
                let (x, y, w, h) = (wd.x + 1.0, wd.y + 1.0, wd.w - 2.0, wd.h - 2.0);
                g.inside(knobs::Inside::Effect, |hex| g.rr(x, y, w, h, 9.0, hex, 1.0));
                found.effects[k] = self.theme.draw_panel(g, theme::EFFECT + k, x, y, w, h, 9.0);
            }
        }
        // Inside a host whose client area is taller than the deck's shape: the rest takes the background colour.
        if embed::on() {
            let mut rc = RECT::default();
            let bottom = unsafe {
                let _ = GetClientRect(self.hwnd, &mut rc);
                rc.bottom as f32 / zoom_of(self.hwnd)
            };
            if bottom > H {
                g.own(|| g.fill(0.0, H, W, bottom - H + 1.0, self.theme.base.unwrap_or(BG), 1.0));
            }
        }
        found
    }

    /// Separators and every fixed caption.
    fn draw_frame(&self, g: &Gfx, pictured: &Pictured) {
        // With any picture shown, the dark panel fills are left out so it is not covered.
        g.see_through(pictured.any);
        g.fill(0.0, 0.0, W, 1.0, 0x40586F, 1.0);
        g.fill(0.0, 0.0, 1.0, HEADER_H, 0x40586F, 1.0);
        let sep = 0x5A6D7E;
        let caption = 0x8195A8;

        // Logo block. The name is this program's own; the layout follows the original.
        // The user can hide it, with the banner in the middle of the header.
        let brand = self.theme.brand;
        let logo = self.theme.knob.logo;
        if brand[0] {
            g.in_own(logo[0], 0xFF4628, |c| g.fill(12.0, 12.0, 49.0, 19.0, c, 1.0));
            g.in_own(logo[1], 0xF4F0F0, |c| g.text_sx("VOICE", 12.0, 12.0, 49.0, 19.0, 16.0, BOLD, c, CENTER, 0.88));
            g.in_own(logo[2], 0xCCCDD1, |c| g.text_sx("MEETER", 64.0, 12.0, 60.0, 19.0, 16.0, BOLD, c, LEFT, 0.73));
        }
        if brand[1] {
            g.in_own(logo[3], 0xD9B278, |c| g.text("Potato", 128.0, 2.0, 96.0, 38.0, 23.0, SCRIPT | BOLD, c, LEFT));
        }
        // Dark here: the lit ones are drawn over them, by `draw_lamps`.
        for k in 0..if brand[5] { 8 } else { 0 } {
            let (x, y) = (230.0 + 20.0 * (k % 4) as f32, 6.0 + 20.0 * (k / 4) as f32);
            g.rr_o(x + 0.5, y + 0.5, 16.0, 14.0, 4.0, 2.0, 0x10181F, 1.0);
            g.text("R", x, y, 17.0, 15.0, 12.0, BOLD, 0x10181F, CENTER);
        }
        if brand[5] {
            g.rr_o(315.5, 13.5, 15.0, 14.0, 4.0, 2.0, 0x10181F, 1.0);
            g.text("A", 315.0, 13.0, 16.0, 15.0, 12.0, BOLD, 0x10181F, CENTER);
        }
        if !self.live {
            let note = if self.vm.is_none() { "Voicemeeter Remote API not found" } else { "Voicemeeter is not running" };
            g.text(note, 360.0, 12.0, 640.0, 24.0, 15.0, BOLD, RED, CENTER);
        } else if host::locked() {
            g.text("Interface locked (Menu: Lock Graphic User Interface)", 360.0, 12.0, 640.0, 24.0, 15.0, BOLD, YELLOW, CENTER);
        } else {
            // The faint banner in the middle of the header (drawn like the original's, in the darker header tone).
            let mark = 0x2E3E4D;
            if brand[2] {
                g.text_sx("www.voicemeeter.com", 378.0, 8.0, 157.0, 17.0, 14.0, BOLD, mark, RIGHT, 1.12);
                g.text_sx("www.vb-audio.com", 378.0, 22.0, 157.0, 17.0, 14.0, BOLD, mark, RIGHT, 1.12);
            }
            if brand[4] {
                g.text_sx("VB-AUDIO Software", 600.0, 6.0, 185.0, 20.0, 16.5, BOLD, mark, LEFT, 1.1);
                g.text("Audio Mechanic & Sound Breeder", 601.0, 23.0, 190.0, 15.0, 11.5, SERIF | ITALIC, mark, LEFT);
            }
            // The two facing loudspeakers with the sound between them.
            let speakers: &[(f32, f32)] = if brand[3] { &[(544.0, 1.0), (590.0, -1.0)] } else { &[] };
            for &(edge, dir) in speakers {
                g.rr_o(edge.min(edge + 5.0 * dir), 17.0, 6.0, 15.0, 0.0, 1.3, mark, 1.0);
                let (a, b) = (edge + 5.5 * dir, edge + 12.5 * dir);
                g.line(a, 17.5, b, 12.5, 1.3, mark, 1.0);
                g.line(a, 31.5, b, 36.5, 1.3, mark, 1.0);
                g.line(b, 12.5, b, 36.5, 1.3, mark, 1.0);
            }
            if brand[3] {
                g.circ(563.5, 22.5, 1.5, mark, 1.0);
                g.circ(570.5, 22.5, 1.5, mark, 1.0);
            }
            for k in 0..if brand[3] { 5 } else { 0 } {
                let x = 559.0 + 4.0 * k as f32;
                g.line(x, 6.0, x + (k as f32 - 2.0) * 0.6, 14.0, 1.0, mark, 1.0);
            }
        }

        // Hardware inputs.
        for i in 0..5 {
            let x0 = STRIP_X[i];
            if i > 0 {
                for (y, h) in [(49.0, 37.0), (105.0, 153.0), (274.0, 62.0), (351.0, 62.0), (426.0, 60.0), (493.0, 252.0)] {
                    g.sep_line(x0 - 2.0, y, 1.0, h, sep);
                }
            }
            let title = if self.strip_label[i].is_empty() { format!("Stereo Input {}", i + 1) } else { self.strip_label[i].clone() };
            g.text(&title, x0 + 5.0, 46.0, 150.0, 22.0, 17.0, BOLD | CT, TITLE, LEFT);
            let (device, color) = if self.strip_device[i].is_empty() { ("Select Input Device", 0x8FA3B5) } else { (self.strip_device[i].as_str(), 0xC8D2DA) };
            g.text(device, x0 + 6.0, 70.0, 144.0, 14.0, 11.0, CT, color, LEFT);

            g.text_sx("INTELLI", x0 + 32.0, 107.0, 59.0, 15.0, 13.0, BOLD, caption, RIGHT, 0.92);
            g.text_sx("PAN", x0 + 91.0, 107.0, 40.0, 15.0, 13.0, 0, caption, LEFT, 0.92);
            for (k, name) in ["Comp.", "Gate", "Denoiser"].iter().enumerate() {
                let cx = x0 + [27.0, 77.0, 128.0][k] + STRIP_KNOB_DX[i];
                let half = [16.0, 15.0, 19.0][k];
                g.text_sx(name, cx - 30.0, 264.0, 60.0, 14.0, 11.0, CT, TITLE, CENTER, if k == 2 { 0.84 } else { 1.0 });
                g.fill(cx - half, 279.0, half * 2.0, 1.0, HEADER, 1.0);
                g.fill(cx, 280.0, 1.0, 8.0, HEADER, 1.0);
            }
            for (row, (left, mid, right)) in [("Reverb", "SPECIAL FX", "Delay"), ("Send", "External FX", "Send")].iter().enumerate() {
                let y = 341.0 + 75.0 * row as f32;
                let side = if row == 0 { TITLE } else { 0x5A6E80 };
                let (size, sx) = if row == 0 { (11.0, 1.0) } else { (11.0, 0.88) };
                let ct = if row == 0 { CT } else { 0 };
                g.text_sx(left, x0 + 10.0, y, 44.0, 15.0, size, ct, side, LEFT, sx);
                g.text_sx(mid, x0 + 39.0, y - 1.0, 84.0, 16.0, 13.0, BOLD, caption, CENTER, 0.85);
                g.text_sx(right, x0 + 105.0, y, 44.0, 15.0, size, ct, side, RIGHT, sx);
                // The faint brackets behind the knobs.
                g.fill(x0 + 10.0, y + 15.0, 29.0, 1.0, HEADER, 1.0);
                g.fill(x0 + 10.0, y + 15.0, 1.0, 28.0, HEADER, 1.0);
                g.fill(x0 + 123.0, y + 15.0, 26.0, 1.0, HEADER, 1.0);
                g.fill(x0 + 148.0, y + 15.0, 1.0, 28.0, HEADER, 1.0);
                if row == 1 {
                    g.text("1", x0 + 14.0, y + 17.0, 12.0, 15.0, 13.0, 0, 0x66798B, LEFT);
                    g.text("2", x0 + 133.0, y + 17.0, 12.0, 15.0, 13.0, 0, 0x66798B, RIGHT);
                }
            }
        }

        // Virtual inputs.
        g.sep_line(797.0, 49.0, 1.0, 37.0, sep);
        g.sep_line(797.0, 105.0, 1.0, 640.0, sep);
        g.sep_line(906.0, 265.0, 1.0, 180.0, 0x4D6377);
        g.sep_line(1019.0, 265.0, 1.0, 180.0, 0x4D6377);
        // With names of the user's the title moves up and makes room: a name stands there as the names of the
        // stereo inputs do, large and bold, over the input's own name.
        let names = &self.strip_label[5..8];
        let up = names.iter().any(|name| !name.is_empty());
        g.text_sx("VIRTUAL INPUTS", 862.0, if up { 27.0 } else { 49.0 }, 200.0, 18.0, 15.0, BOLD, caption, CENTER, 0.83);
        // The original adds a line ("48.0 kHz - 7168 L") under each name; the API has no parameter for it.
        for (k, name) in ["Voicemeeter Input", "Voicemeeter AUX Input", "Voicemeeter VAIO3"].iter().enumerate() {
            // In the middle of its column. A long name is written smaller; one without room keeps its beginning.
            let (label, x, w) = (&names[k], [801.0, 911.0, 1023.0][k], [106.0, 108.0, 108.0][k]);
            let small = [11.0, 10.5, 10.0].into_iter().find(|size| g.fits(name, w, 14.0, *size, CT));
            g.text(name, x, if up { 70.0 } else { 67.0 }, w, 14.0, small.unwrap_or(10.0), CT, 0xC8D2DA, if small.is_some() { CENTER } else { LEFT });
            let size = [17.0, 15.0, 13.0, 12.0].into_iter().find(|size| g.fits(label, w, 22.0, *size, BOLD | CT));
            g.text(label, x, 46.0, w, 22.0, size.unwrap_or(12.0), BOLD | CT, TITLE, if size.is_some() { CENTER } else { LEFT });
        }
        for (_, bx) in VIRT_EQ_X.iter().enumerate().filter(|(k, _)| self.apps.place[*k] == apps::Place::Below) {
            g.text_sx("EQUALIZER", bx - 25.0, 108.0, 100.0, 16.0, 14.0, BOLD, caption, CENTER, 0.84);
            g.text("Treble", bx + 24.0, 126.0, 50.0, 14.0, 11.0, CT, 0x5F86A8, CENTER);
            g.text("Bass", bx + 27.0, 247.0, 50.0, 14.0, 11.0, CT, 0x5F86A8, CENTER);
        }

        // Divider before the master side.
        g.sep_line(1132.0, 0.0, 1.0, H, 0x000000);
        g.sep_line(1133.0, 0.0, 1.0, H, 0x495B6D);
        g.sep_line(1134.0, 0.0, 1.0, H, 0x596F84);

        // Hardware out header.
        g.text_sx("HARDWARE OUT", 1250.0, 3.0, 130.0, 18.0, 15.0, BOLD, 0x8FA9C0, LEFT, 0.84);
        self.header.draw(g);
        g.text(&self.out_device, 1250.0, 20.0, 170.0, 14.0, 11.0, CT, 0xC8D2DA, LEFT);

        // Special FX captions.
        g.sep_line(1455.0, 83.0, 45.0, 1.0, DIM);
        g.sep_line(1592.0, 83.0, 45.0, 1.0, DIM);
        g.text_sx("SPECIAL FX", 1500.0, 70.0, 92.0, 18.0, 15.0, BOLD, 0x6E8AA0, CENTER, 0.86);
        g.sep_line(1460.0, 173.0, 28.0, 1.0, DIM);
        g.sep_line(1604.0, 173.0, 32.0, 1.0, DIM);
        g.text_sx("External FX Return", 1488.0, 160.0, 116.0, 17.0, 14.0, BOLD, 0x6E8AA0, CENTER, 0.86);
        g.text("Return 1", 1459.0, 180.0, 60.0, 14.0, 10.5, 0, DIM, LEFT);
        g.text("Return 2", 1459.0, 221.0, 60.0, 14.0, 10.5, 0, DIM, LEFT);
        for (k, name) in BUS_NAMES.iter().enumerate() {
            g.text_sx(name, 1468.0 + 23.0 * k as f32 - 12.0, 262.0, 24.0, 15.0, 13.0, 0, DIM, CENTER, 0.82);
        }

        // The cassette is drawn by recorder.rs.
        // It keeps its own look whatever the background picture and the chosen colours are.
        let was = g.see_through(false);
        g.tints(None, None);
        g.thickness(1.0);
        g.place(Some(knobs::PLACE_TAPE));
        self.recorder.draw(g, self.val_named("Recorder.play") > 0.5, self.val_named("Recorder.record") > 0.5, !was, self.theme.shown[1].then(|| self.theme.tape_edge.unwrap_or(0x8A96A2)));
        g.see_through(was);
        g.tints(self.theme.outlines, self.theme.text);
        g.thickness(self.theme.lines as f32 / 100.0);

        // Master section captions.
        g.sep_line(1144.0, 302.0, 182.0, 1.0, DIM);
        g.sep_line(1447.0, 302.0, 190.0, 1.0, DIM);
        g.text_sx("MASTER SECTION", 1326.0, 290.0, 122.0, 17.0, 15.0, BOLD, 0x6E8AA0, CENTER, 0.84);
        for (bus, c) in BUS_X.iter().enumerate() {
            g.text("FX RET.", c - 19.0, 383.0, 42.0, 12.0, 8.5, 0, DIM, CENTER);
            g.text("R", c + 17.0, 425.0, 13.0, 15.0, 11.0, CT, 0x5B7A96, CENTER);
            g.text("D", c + 17.0, 470.0, 13.0, 15.0, 11.0, CT, 0x5B7A96, CENTER);
            g.text_sx(BUS_NAMES[bus], BUS_METER_X[bus] + 2.0, 588.0, 24.0, 16.0, 14.0, 0, DIM, LEFT, 0.82);
            if bus > 0 {
                let x = (BUS_X[bus - 1] + c) / 2.0 + if bus == 5 { 2.0 } else { 1.0 };
                g.sep_line(x, 310.0, 1.0, 23.0, 0x4D6377);
                g.sep_line(x, 341.0, 1.0, 405.0, 0x4D6377);
            }
        }
        g.sep_line(1142.0, 761.0, 124.0, 1.0, DIM);
        g.sep_line(1320.0, 761.0, 128.0, 1.0, DIM);
        g.text_sx("PHYSICAL", 1266.0, 751.0, 54.0, 14.0, 10.0, 0, DIM, CENTER, 0.97);
        g.sep_line(1456.0, 761.0, 66.0, 1.0, DIM);
        g.sep_line(1570.0, 761.0, 66.0, 1.0, DIM);
        g.text_sx("VIRTUAL", 1522.0, 751.0, 48.0, 14.0, 10.0, 0, DIM, CENTER, 0.97);
        // The dark line along the right and bottom edge of the original window.
        g.fill(W - 2.0, 0.0, 1.0, H, 0x000000, 1.0);
        g.fill(0.0, H - 3.0, W, 2.0, 0x000000, 1.0);
    }

    /// What of control `n` stands still and goes on the sheets, and what is drawn on every frame over them:
    /// the control being moved, and the faders' knobs while a GIF moves in them.
    fn still_part(&self, n: usize) -> Part {
        match self.widgets[n].kind {
            _ if n == self.hot => Part::Nothing,
            Kind::Fader { .. } if self.theme.knob_moves() => Part::Track,
            Kind::Knob { .. } if self.round_moves(n) => Part::Nothing,
            _ => Part::All,
        }
    }

    fn round_moves(&self, n: usize) -> bool {
        round_of(&self.widgets[n]).is_some_and(|k| self.theme.round_moves(k))
    }

    fn moving_part(&self, n: usize) -> Part {
        match self.widgets[n].kind {
            _ if n == self.hot => Part::All,
            Kind::Fader { .. } if self.theme.knob_moves() => Part::Knob,
            Kind::Knob { .. } if self.round_moves(n) => Part::All,
            _ => Part::Nothing,
        }
    }

    /// The user's name of the channel whose fader has this parameter ("" = none).
    fn fader_name(&self, param: usize) -> &str {
        let strip = self.strip_of(param).and_then(|k| self.strip_label.get(k));
        strip.or_else(|| self.bus_of(param).and_then(|k| self.bus_label.get(k))).map_or("", |name| name.as_str())
    }

    /// The controls, of each the part `which` picks by its place in `widgets`.
    fn draw_widgets(&self, g: &Gfx, pictured: &Pictured, which: impl Fn(usize) -> Part) {
        let playing = self.val_named("Recorder.play") > 0.5;
        let recording = self.val_named("Recorder.record") > 0.5;
        for (n, wd) in self.widgets.iter().enumerate() {
            let part = which(n);
            if part == Part::Nothing || self.hidden(wd) {
                continue;
            }
            let v = self.shown(wd);
            self.kind_look(g, &wd.kind);
            match &wd.kind {
                Kind::Knob { min, max, def, style } => {
                    let place = round_of(wd);
                    knob(g, wd, v, *min, *max, *def, *style, |o| place.is_some_and(|k| self.theme.draw_round(g, k, o)))
                }
                Kind::Fader { zero_y, px_db, r, half } => fader(g, wd, v, *zero_y, *px_db, *r, *half, self.fader_name(wd.param), part, |o| self.theme.draw_knob(g, o)),
                Kind::Toggle { style: Tog::Bus, color, .. } if self.route_values && self.layer_of.contains_key(&wd.param) => {
                    route_value(g, wd, v, self.val(self.layer_of[&wd.param]), *color)
                }
                Kind::Toggle { label, style, color, .. } if effect_of(wd).is_some_and(|k| pictured.effects[k]) => {
                    // Its inside is drawn already, under the picture.
                    let (look, was) = (g.knob_look(), g.see_through(true));
                    let mut bare = look;
                    bare.fills[knobs::Inside::Effect as usize] = None;
                    g.set_knob_look(bare);
                    toggle(g, wd, v, label, *style, *color);
                    g.set_knob_look(look);
                    g.see_through(was);
                }
                Kind::Toggle { label, style, color, .. } => toggle(g, wd, v, label, *style, *color),
                Kind::Pad { strip, px, py } => {
                    // The three squares: colour, FX and 3D panel away from rest.
                    let k = self.panel[*strip];
                    let away = |n: usize| self.val(px[n]).abs() > 0.001 || self.val(py[n]).abs() > 0.001;
                    // Over the panel's own picture its dark fill is left out.
                    let was = if pictured.pads[*strip] { g.see_through(true) } else { g.pictured() };
                    pad(g, wd, k, self.val(px[k]), self.val(py[k]), [away(1), away(2), away(0)]);
                    g.see_through(was);
                }
                Kind::Surround { py } => surround(g, wd, v, self.val(*py)),
                Kind::Mode { ids } => mode(g, wd, self.mode_of(ids)),
                Kind::Action { icon } => {
                    let lit = match icon {
                        Icon::Play => playing,
                        Icon::Record => recording,
                        Icon::Stop => !playing && !recording,
                        _ => false,
                    };
                    action(g, wd, *icon, lit);
                }
                Kind::DeviceOut { bus } => device_out(g, wd, *bus),
                // Drawn over the meters, by `draw_limits`.
                Kind::DeviceIn { .. } | Kind::Limit { .. } => {}
                Kind::Insert { strip } => insert_button(g, wd, self.inserts.on(*strip)),
                Kind::Win(button) => win_button(g, wd, *button),
            }
        }
        g.tints(self.theme.outlines, self.theme.text);
        g.place(None);
        g.lit(self.theme.lit);
    }

    /// The colours of the kind of control that is drawn next, where the user gave it its own.
    fn kind_look(&self, g: &Gfx, kind: &Kind) {
        let (theme, group) = (&self.theme, aim::group_of(kind));
        let own = |colours: &[Option<u32>; 7]| group.and_then(|n| colours[n]);
        g.tints(own(&theme.knob.outlines).or(theme.outlines), own(&theme.knob.texts).or(theme.text));
        g.place(aim::place_of(kind));
        let mut lit = theme.lit;
        lit[0] = match group {
            Some(3 | 4) => theme.knob.on[0],
            Some(5) => theme.knob.on[1],
            _ => None,
        }
        .or(lit[0]);
        g.lit(lit);
    }

    fn val_named(&self, name: &str) -> f32 {
        self.params.names.iter().position(|n| n.to_bytes() == name.as_bytes()).map_or(0.0, |i| self.params.vals[i])
    }

    /// Every meter whose limiter is set: a line at the limit, the coloured area above it, and the value there.
    fn draw_limits(&self, g: &Gfx) {
        for wd in &self.widgets {
            let Kind::Limit { strip, top, h } = wd.kind else { continue };
            let v = self.val(wd.param);
            // A bus's limiter counts as 0 dB from there up: only below that it is set.
            let bus = self.bus_of(wd.param);
            if self.hidden(wd) || v >= if bus.is_some() { 0.0 } else { LIMIT_OFF - 0.05 } {
                continue;
            }
            let second = self.strip_of(wd.param).or(bus.filter(|b| *b < 5).map(|b| 8 + b)).is_some_and(|i| self.limit_type[i]);
            // Only inside the meter's two columns: how far in and how wide they are (see `strip_meter` and `thin_meter`).
            let narrow = wd.w < 25.0;
            let (columns, column, inset) = match (narrow, self.theme.meter_bars) {
                (false, _) => ([7.0, 21.0], 11.0, 8.0),
                (true, true) => ([3.0, 9.0], 5.0, 4.0),
                (true, false) => ([1.0, 9.0], 7.0, 3.0),
            };
            let from = wd.y + inset;
            let y = meter_y(strip, top, h, v).clamp(from, wd.y + wd.h - 3.0);
            let ([area, ink], solid) = (self.theme.knob.limit, self.theme.knob.limit_back as f32 / 100.0);
            let (x, w) = (wd.x + 1.0, wd.w - 2.0);
            g.in_own(area, if second { GREEN } else { YELLOW }, |c| {
                for at in columns {
                    if solid > 0.0 {
                        g.fill(wd.x + at, from, column, y - from, c, solid);
                    }
                    g.fill(wd.x + at, y, column, 2.0, c, 1.0);
                }
            });
            // "Lim" and the value in the area; the value alone, or that below the line, where it is low.
            let room = y - from;
            let (size, step) = if narrow { (8.5, 9.0) } else { (12.0, 13.0) };
            let whole = narrow || (v - v.round()).abs() < 0.05;
            let value = if whole { format!("{:.0}", v.round() + 0.0) } else { format!("{v:.1}") };
            let line = |s: &str, y: f32| g.in_own(ink.or(self.theme.text), 0xF2E28A, |c| g.text(s, x - 4.0, y, w + 8.0, step + 2.0, size, CT, c, CENTER));
            if room >= step * 2.0 + 3.0 {
                let top = from + (room - step * 2.0) / 2.0 - 1.0;
                line("Lim", top);
                line(&value, top + step);
            } else if room >= step + 1.0 {
                line(&value, from + (room - step) / 2.0 - 1.0);
            } else {
                line(&value, y + 2.0);
            }
        }
    }

    /// The header's R and A boxes that are lit, over the dark ones of `draw_frame`. On every frame and not
    /// on the sheets: while the deck works the mixer, its own R changes several times a second.
    fn draw_lamps(&self, g: &Gfx) {
        if !self.theme.brand[5] {
            return;
        }
        let lit = |x: f32, y: f32, w: f32, letter: &str, look: lamps::Lit| {
            // The face is drawn over a picture too: it covers the dark letter.
            let pictured = g.see_through(false);
            g.rr(x + 1.0, y + 1.0, w - 2.0, 13.0, 4.0, look.fill, 1.0);
            g.see_through(pictured);
            g.rr_o(x + 0.5, y + 0.5, w - 1.0, 14.0, 4.0, 2.0, look.line, 1.0);
            g.text(letter, x, y, w, 15.0, 12.0, BOLD, look.letter, CENTER);
        };
        for k in 0..8 {
            if let Some(look) = self.lamps.remote(k) {
                lit(230.0 + 20.0 * (k % 4) as f32, 6.0 + 20.0 * (k / 4) as f32, 17.0, "R", look);
            }
        }
        if let Some(look) = self.lamps.audio() {
            lit(315.0, 13.0, 16.0, "A", look);
        }
    }

    fn draw_meters(&self, g: &Gfx) {
        // Positions and sizes measured on the original.
        for i in 0..5 {
            strip_meter(g, STRIP_X[i] + 6.0, self.in_shown[i * 2], self.in_shown[i * 2 + 1]);
        }
        // Virtual inputs carry 8 channels each, after the 10 hardware channels.
        for (k, x) in [884.0, 994.0, 1104.0].into_iter().enumerate() {
            if self.apps.place[k] == apps::Place::Below {
                thin_meter(g, x, 273.0, 66.0, 0.0, &self.in_shown[10 + k * 8..18 + k * 8]);
            }
        }
        for (bus, x) in BUS_METER_X.iter().enumerate() {
            thin_meter(g, *x, 604.0, 143.0, 2.0, &self.out_shown[bus * 8..bus * 8 + 8]);
        }
    }
}

/// The virtual input whose column holds this X.
fn virtual_input(x: f32) -> Option<usize> {
    (VIRT_COLUMN.0..1133.0).contains(&x).then_some(if x < VIRT_COLUMN.1 { 0 } else if x < 1019.0 { 1 } else { 2 })
}

/// The number between the brackets of a parameter name that begins with `start`.
fn index_in(name: &[u8], start: &[u8]) -> Option<usize> {
    let digit = name.strip_prefix(start)?.first()?;
    digit.is_ascii_digit().then(|| (digit - b'0') as usize)
}

/// Which INTELLIPAN panel each hardware input showed when Voicemeeter last saved its settings.
fn saved_panels() -> [usize; 5] {
    let mut panels = [0; 5];
    let Ok(home) = std::env::var("USERPROFILE") else { return panels };
    let Ok(bytes) = std::fs::read(format!(r"{home}\Documents\Voicemeeter\VoicemeeterPotato_LastSettings.xml")) else { return panels };
    let text = String::from_utf8_lossy(&bytes);
    for (i, part) in text.split("paneltype='").skip(1).take(5).enumerate() {
        panels[i] = part.chars().next().and_then(|c| c.to_digit(10)).map_or(0, |d| (d as usize).min(2));
    }
    panels
}

fn probe(args: &[String]) {
    let Some(vm) = Vm::connect() else { return println!("no Voicemeeter Remote API") };
    std::thread::sleep(Duration::from_millis(300));
    vm.dirty();
    let name = CString::new(args[0].as_str()).unwrap();
    let before = vm.get(&name);
    println!("type={:?} {} = {:?} / {:?}", vm.kind(), args[0], before, vm.get_string(&args[0]));
    if let (Some(value), Some(before)) = (args.get(1).and_then(|v| v.parse::<f32>().ok()), before) {
        vm.set(&name, value);
        std::thread::sleep(Duration::from_millis(300));
        vm.dirty();
        println!("after set {value}: {:?}", vm.get(&name));
        vm.set(&name, before);
        std::thread::sleep(Duration::from_millis(300));
        vm.dirty();
        println!("restored: {:?}", vm.get(&name));
    }
    vm.logout();
}

/// The standalone program: the command-line helpers, or the deck in its own window.
pub fn standalone_main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--read` and `--script`
    if menu::cli(&args) {
        return Ok(());
    }
    if args.len() == 3 && args[0] == "--set" {
        // Writes one parameter and leaves it: `potatodeck --set "Strip[4].Mute" 1`.
        if let (Some(vm), Ok(value)) = (Vm::connect(), args[2].parse::<f32>()) {
            vm.set(&CString::new(args[1].as_str()).unwrap(), value);
            std::thread::sleep(Duration::from_millis(200));
            vm.logout();
        }
        return Ok(());
    }
    // Diagnostic: lists the audio sessions the application list is built from.
    if apps::cli(&args) {
        return Ok(());
    }
    // Diagnostic: prints the state of the link twice a second for 8 seconds.
    if args.first().is_some_and(|a| a == "--watch") {
        if let Some(vm) = Vm::connect() {
            for step in 0..16 {
                std::thread::sleep(Duration::from_millis(500));
                let dirty = vm.dirty();
        if dirty {
            CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
        }
                let (code, _) = vm.level_code(1, 0);
                let inputs: f32 = (0..34).map(|ch| vm.level(1, ch)).sum();
                let buses: f32 = (0..64).map(|ch| vm.level(3, ch)).sum();
                println!("{step:2} kind={:?} dirty={dirty} level_code={code} inputs={inputs:.4} buses={buses:.4} gain0={:?}", vm.kind(), vm.get(&CString::new("Strip[0].Gain").unwrap()));
            }
            vm.logout();
        }
        return Ok(());
    }
    if args.len() >= 2 && args[0] == "--probe" {
        probe(&args[1..]);
        return Ok(());
    }
    unsafe { run() }
}

/// Creates the deck window and runs its message loop on the calling thread: the program's own
/// borderless window, or inside a host (`embed::on()`) a child window over the host's whole client area.
pub(crate) unsafe fn run() -> Result<()> {
    let embedded = embed::on();
    // Inside a host the process's DPI mode is the host's business.
    if !embedded {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let instance = embed::module();
    let class = w!("PotatoDeck");
    RegisterClassW(&WNDCLASSW {
        style: CS_DBLCLKS,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: class,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        ..Default::default()
    });
    let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let mut theme = theme::Theme::load();
    // The first login, before the child window exists: while it runs, nothing of the host waits for this thread.
    let vm = Vm::connect();
    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
    let hwnd = if embedded {
        let host = embed::parent();
        // The saved width is the width of the host's client area. With none saved yet, the host keeps
        // the width it was found with.
        let mut rc = RECT::default();
        GetClientRect(host, &mut rc)?;
        if !theme.width_saved {
            theme.width = rc.right;
        } else if theme.width != rc.right {
            embed::size_parent(theme.width);
            GetClientRect(host, &mut rc)?;
        }
        // WS_CLIPCHILDREN: the value box is a child of the deck, and the deck's frames must not cover it.
        CreateWindowExW(WS_EX_NOPARENTNOTIFY, class, w!("PotatoDeck"), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN, 0, 0, rc.right.max(1), rc.bottom.max(1), host, None, instance, None)?
    } else {
        let x = (GetSystemMetrics(SM_CXSCREEN) - theme.width) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - theme.height()) / 2;
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("PotatoDeck"),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            x.max(0),
            y.max(0),
            theme.width,
            theme.height(),
            None,
            None,
            instance,
            None,
        )?
    };

    let mut params = Params::new();
    let widgets = build(&mut params);
    // Read by name when drawing the transport buttons.
    params.id("Recorder.play");
    params.id("Recorder.record");
    params.id("Recorder.pause");
    // The gain each routing button shows in the value view.
    let mut layer_of = HashMap::new();
    for wd in &widgets {
        if let Kind::Toggle { label, style: Tog::Bus, .. } = &wd.kind {
            let name = params.names[wd.param].to_string_lossy().into_owned();
            if let (Some(strip), Some(bus)) = (name.strip_suffix(&format!(".{label}")).filter(|s| s.starts_with("Strip[")), BUS_NAMES.iter().position(|b| b == label)) {
                layer_of.insert(wd.param, params.id(&format!("{strip}.GainLayer[{bus}]")));
            }
        }
    }
    let layers = std::array::from_fn(|strip| std::array::from_fn(|bus| params.id(&format!("Strip[{strip}].GainLayer[{bus}]"))));
    let sel = std::array::from_fn(|bus| params.id(&format!("Bus[{bus}].Sel")));
    let app = Box::new(RefCell::new(App {
        hwnd,
        d2d,
        dwrite,
        gfx: None,
        sheets: None,
        hot: NONE,
        aim: None,
        outbox: pace::Outbox::default(),
        unread: false,
        cursor: 0,
        scanned: Instant::now(),
        strings_due: false,
        strings_at: Instant::now(),
        vm,
        live: false,
        params,
        widgets,
        drag: None,
        ticks: 0,
        panel: saved_panels(),
        route_values: false,
        layer_of,
        in_levels: [0.0; 34],
        out_levels: [0.0; 64],
        in_shown: [0.0; 34],
        out_shown: [0.0; 64],
        shown_at: std::time::Instant::now(),
        strip_device: Default::default(),
        strip_label: Default::default(),
        out_device: String::new(),
        out_rate: 0.0,
        apps: apps::Apps::start(),
        header: menu::Header::default(),
        recorder: recorder::Recorder::new(),
        lamps: lamps::Lamps::new(),
        details: detail::Details::default(),
        ctrl: false,
        shift: false,
        layers,
        sel,
        relative: false,
        bus_label: Default::default(),
        limit_type: [false; 13],
        inserts: insert::Inserts::default(),
        held: None,
        waiting: None,
        tape: None,
        theme,
        resize: None,
        started: Instant::now(),
        moving: Instant::now(),
        connects: 0,
        next_connect: Instant::now() + Duration::from_secs(2),
    }));
    // Each INTELLIPAN panel starts with the picture of the view it shows.
    if let Ok(mut app) = app.try_borrow_mut() {
        for strip in 0..5 {
            let view = app.panel[strip];
            app.theme.show_view(strip, view);
        }
    }
    let state = Box::into_raw(app);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
    SetTimer(hwnd, TIMER, 33, None);
    crate::bake::set_deck(hwnd);
    if embedded {
        embed::set_deck(hwnd);
        // The host's own painting, and that of its other children, must not draw over the deck.
        embed::cover(hwnd);
        embed::note("the deck window was created");
    } else {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    pace::run(hwnd);
    // Inside a host the process lives on: the deck's state is given back. No window procedure of the
    // deck is running any more at this point. (The standalone program simply ends.)
    if embedded && !embed::failed() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(Box::from_raw(state))));
        if com.is_ok() {
            CoUninitialize();
        }
    }
    Ok(())
}

/// The bottom edge of the deck's drawing in real pixels: the window's bottom edge, or inside a host
/// that is taller than the deck's shape, where the 770 units end.
fn deck_bottom(rc: &RECT) -> i32 {
    if embed::on() {
        rc.bottom.min((H * rc.right as f32 / W).round() as i32)
    } else {
        rc.bottom
    }
}

/// Inside a host: keeps the deck over the host's whole client area and above the host's own child
/// windows. Cheap: two size reads on every call, the order and style checks about once a second.
unsafe fn follow_host(hwnd: HWND) {
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let host = embed::parent();
    let (mut theirs, mut ours) = (RECT::default(), RECT::default());
    if GetClientRect(host, &mut theirs).is_err() || GetClientRect(hwnd, &mut ours).is_err() {
        return;
    }
    // A minimized host has no client area: nothing to follow.
    if theirs.right > 0 && theirs.bottom > 0 && (theirs.right != ours.right || theirs.bottom != ours.bottom) {
        let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, theirs.right, theirs.bottom, SWP_NOACTIVATE);
    } else if CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 30 == 29 {
        embed::cover(hwnd);
    }
    // Windows gives the keyboard focus to the host's window whenever the host is activated (back from
    // another program, a dialog closed, restored). The deck takes it over, so that the wheel goes to
    // the deck and not to the mixer under it; keys are passed on to the host all the same. Not while a
    // mouse mode (a drag, a menu, the host's move loop) is running.
    if GetFocus() == host && GetCapture().0.is_null() && IsWindowVisible(hwnd).as_bool() {
        let _ = SetFocus(hwnd);
    }
}

/// Inside a host the deck's minimize and close buttons stand for the host's own. Where the host is the
/// mixer in the version the deck was measured on, at its measured size, the click is passed to the
/// host's button at the same place, so the host's own options decide what happens (`menu::original`).
/// Otherwise both buttons only minimize the host's window: the deck never closes a host on a guess,
/// because closing the mixer ends the audio that runs through it.
unsafe fn host_button(vm: Option<&Vm>, x: i32) {
    match menu::original(vm) {
        Some(host) => {
            let at = LPARAM(((24 << 16) | x) as isize);
            let _ = PostMessageW(host, WM_LBUTTONDOWN, WPARAM(1), at);
            let _ = PostMessageW(host, WM_LBUTTONUP, WPARAM(0), at);
        }
        None => {
            let _ = PostMessageW(embed::parent(), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
        }
    }
}

/// Inside a host: takes only the deck away, for good in this run of the host. The host's own interface
/// shows again, in the size and with the styles it was found with.
unsafe fn remove_deck(hwnd: HWND) {
    embed::dismiss();
    let _ = DestroyWindow(hwnd);
    embed::leave();
}

/// Window width / 1645: how much the 1645x770 layout is scaled on screen.
unsafe fn zoom_of(hwnd: HWND) -> f32 {
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    if rc.right > 0 {
        rc.right as f32 / W
    } else {
        1.0
    }
}

/// True when the client point (real pixels) is on the resize grip in the bottom right corner.
unsafe fn in_grip(hwnd: HWND, x: i32, y: i32) -> bool {
    let mut rc = RECT::default();
    let _ = GetClientRect(hwnd, &mut rc);
    let grip = ((18.0 * rc.right as f32 / W) as i32).max(16);
    let bottom = deck_bottom(&rc);
    x >= rc.right - grip && x <= rc.right && y >= bottom - grip && y <= bottom
}

/// A plain popup menu at client coordinates. `items`: (caption, ticked); an empty caption is a separator.
/// Returns the index of the chosen item.
unsafe fn popup(hwnd: HWND, items: &[(String, bool)], x: f32, y: f32) -> Option<usize> {
    let menu = CreatePopupMenu().ok()?;
    for (i, (item, ticked)) in items.iter().enumerate() {
        if item.is_empty() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        } else {
            let _ = AppendMenuW(menu, if *ticked { MF_STRING | MF_CHECKED } else { MF_STRING }, i + 1, &HSTRING::from(item.as_str()));
        }
    }
    let z = zoom_of(hwnd);
    let mut pt = POINT { x: (x * z) as i32, y: (y * z) as i32 };
    let _ = ClientToScreen(hwnd, &mut pt);
    let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None).0;
    let _ = DestroyMenu(menu);
    (picked > 0).then(|| picked as usize - 1)
}

/// What is left to do after the device list closed.
enum Listed {
    Done,
    Rename,
    /// The original's own device window, and its strip menu.
    Window,
    Strip,
}

/// The device list of the Remote API as a menu, the current device ticked. For an input the entry to
/// rename it follows. `original`: the original's own window and strip menu can be opened from here.
unsafe fn device_menu(hwnd: HWND, vm: &Vm, target: &str, output: bool, original: bool, x: f32, y: f32) -> Listed {
    let devices = vm.devices(output);
    let current = vm.get_string(&format!("{target}.device.name"));
    let mut items: Vec<(String, bool)> = devices.iter().map(|d| (format!("{}: {}", d.driver.to_uppercase(), d.name), !current.is_empty() && d.name == current)).collect();
    // With no list there is nothing to choose, and a click must not land on "remove" instead.
    if !devices.is_empty() {
        items.push((String::new(), false));
        items.push(("- remove device selection -".into(), false));
        items.push((String::new(), false));
    }
    let more = items.len();
    let mut extra = Vec::new();
    if !output {
        extra.push(("Rename...", Listed::Rename));
    }
    if original {
        extra.push(("Voicemeeter's own device window...", Listed::Window));
        if !output {
            extra.push(("Strip menu (reset, copy, paste, save, load)...", Listed::Strip));
        }
    }
    items.extend(extra.iter().map(|(caption, _)| (caption.to_string(), false)));
    let Some(picked) = popup(hwnd, &items, x, y) else { return Listed::Done };
    if picked >= more {
        return extra.into_iter().nth(picked - more).map_or(Listed::Done, |(_, what)| what);
    }
    match devices.get(picked) {
        Some(d) => vm.set_string(&format!("{target}.device.{}", d.driver), &d.name),
        None => vm.set_string(&format!("{target}.device.wdm"), ""),
    };
    Listed::Done
}

/// Passes a click to the original at this place of the 1645x770 units, now. `menu`: it opens a menu
/// there, which shall appear at this screen position.
unsafe fn pass_on(hwnd: HWND, vm: Option<&Vm>, x: f32, y: f32, right: bool, menu: Option<(POINT, host::Asked)>) {
    let Some(target) = host::ready(vm) else { return };
    let (x, y) = (x.round() as i32, y.round() as i32);
    match menu {
        Some((at, what)) => host::open_menu(hwnd, target, right, x, y, at, what),
        None => host::click(target, right, x, y),
    }
}

/// How many of `all` parameters are read when `since` has passed (see `SCAN`).
fn share(all: usize, since: Duration) -> usize {
    ((all as f32 * since.as_secs_f32() / SCAN.as_secs_f32()).ceil() as usize).clamp(1, all.max(1))
}

/// A value of the mixer changed since the last look: the deck draws once even while it sleeps.
static CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How fast the meters fall after a peak, in dB per second.
const METER_FALL: f32 = 26.0;

/// Something changed outside the beat: it is drawn with the next frame.
unsafe fn show_now(hwnd: HWND) {
    let _ = InvalidateRect(hwnd, None, false);
    pace::want(hwnd);
}

/// Carries out what a click left to do, with nothing of the `App` borrowed (see `After`).
unsafe fn run_after(hwnd: HWND, cell: &RefCell<App>, after: After) {
    let vm = cell.try_borrow().ok().and_then(|app| app.vm);
    let hold = |right: bool, x: f32, y: f32, menu: Option<(POINT, host::Asked)>| {
        let mut mouse = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut mouse);
        }
        if let Ok(mut app) = cell.try_borrow_mut() {
            app.held = Some(Held { right, x, y, mouse, menu });
        }
    };
    // A place of the deck on the screen.
    let on_screen = |x: f32, y: f32| {
        let z = unsafe { zoom_of(hwnd) };
        let mut pt = POINT { x: (x * z) as i32, y: (y * z) as i32 };
        unsafe {
            let _ = ClientToScreen(hwnd, &mut pt);
        }
        pt
    };
    match after {
        After::Nothing => {}
        After::OriginalMenu { x, y } => hold(true, x, y, Some((on_screen(x, y), host::Asked::Strip))),
        After::OriginalClick { x, y } => {
            if host::ready(vm.as_ref()).is_some() {
                hold(false, x, y, None);
            } else if let Some(vm) = vm.filter(|_| y > 250.0) {
                // The record button, without the original's window: a pause, or on again after one.
                let paused = cell.try_borrow().is_ok_and(|app| app.val_named("Recorder.pause") > 0.5);
                vm.set_named("Recorder.pause", if paused { 0.0 } else { 1.0 });
            }
        }
        After::VbanChat => menu::vban_chat(vm.as_ref()),
        After::TapeOptions => menu::tape_options(vm.as_ref()),
        After::Label(k) => {
            let text = cell.try_borrow().map(|app| if k < 8 { app.strip_label[k].clone() } else { app.bus_label[k - 8].clone() }).unwrap_or_default();
            let (x, y) = match k {
                0..=4 => (STRIP_X[k] + 4.0, 46.0),
                5..=7 => ([809.0, 919.0, 1029.0][k - 5], 46.0),
                _ => (BUS_METER_X[k - 8] - 2.0, 570.0),
            };
            let mut at = on_screen(x, y);
            let edge = on_screen(W, 0.0).x - valedit::LABEL_WIDTH - 4;
            at.x = at.x.min(edge);
            valedit::open(hwnd, at.x, at.y, valedit::LABEL_WIDTH, &text, EDIT_LABEL + k);
        }
        After::Value { x, y, text, tag } => {
            let mut at = on_screen(x, y);
            let edge = on_screen(W, 0.0).x - valedit::WIDTH - 4;
            at.x = (at.x - valedit::WIDTH / 2 + 4).min(edge);
            valedit::open(hwnd, at.x, at.y - 2, valedit::WIDTH, &text, tag);
        }
        After::Virtual { k, x, y } => {
            let mode = format!("Strip[{}].Mode", 5 + k);
            let now = vm.and_then(|vm| vm.get_named(&mode)).map(|v| v.round().max(0.0) as usize);
            let at = on_screen(x, y);
            match menu::virtual_menu(hwnd, at, now, host::ready(vm.as_ref()).is_some()) {
                menu::Virtual::Nothing => {}
                menu::Virtual::Rename => run_after(hwnd, cell, After::Label(5 + k)),
                menu::Virtual::Mode(n) => {
                    if let Some(vm) = vm {
                        vm.set(&CString::new(mode).unwrap_or_default(), n as f32);
                    }
                }
                // The original's menus on "EQUALIZER" and on the line with the sample rate, under the name.
                menu::Virtual::Strip => pass_on(hwnd, vm.as_ref(), VIRT_EQ_X[k] + 18.0, 112.0, true, Some((at, host::Asked::Strip))),
                menu::Virtual::Latency => pass_on(hwnd, vm.as_ref(), [850.0, 960.0, 1070.0][k], 86.0, true, Some((at, host::Asked::Strip))),
            }
        }
        After::Capture => {
            SetCapture(hwnd);
            pace::tune(hwnd);
            show_now(hwnd);
        }
        After::MoveWindow { x, y } => {
            // Inside a host it is the host's window that moves.
            let _ = ReleaseCapture();
            let window = embed::top(hwnd);
            let (mut before, mut now) = (RECT::default(), RECT::default());
            let _ = GetWindowRect(window, &mut before);
            SendMessageW(window, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            // The window stayed where it was: a plain click. The original's product name opens its About
            // box, and its "A" lists the programs connected to its audio callback.
            let _ = GetWindowRect(window, &mut now);
            if before != now {
                return;
            }
            if (12.0..224.0).contains(&x) && (2.0..44.0).contains(&y) {
                if let Some(target) = menu::original(vm.as_ref()) {
                    menu::forward(target, menu::ID_ABOUT);
                }
            } else if (314.0..332.0).contains(&x) && (12.0..29.0).contains(&y) {
                pass_on(hwnd, vm.as_ref(), 323.0, 20.0, false, Some((on_screen(314.0, 30.0), host::Asked::Other)));
            }
        }
        After::Minimize => {
            if embed::on() {
                host_button(vm.as_ref(), 1595);
            } else {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
        After::Close => {
            if embed::on() {
                host_button(vm.as_ref(), 1625);
            } else {
                let _ = DestroyWindow(hwnd);
            }
        }
        After::Cassette => {
            let (Some(vm), Ok(dir)) = (vm, cell.try_borrow().map(|app| app.recorder.dir())) else { return };
            if let Some(path) = recorder::Recorder::pick(hwnd, &dir) {
                let taken = vm.set_string("Recorder.load", &path);
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.tape = Some(path);
                    // Not sent yet: the answer comes in `tick`.
                    if let Some(taken) = taken {
                        app.load_answered(taken);
                    }
                }
            }
        }
        // Inside the mixer: its own main menu, with its own ticks, under this Menu button.
        After::MainMenu { x, y } if host::ready(vm.as_ref()).is_some() => hold(false, 1503.0, 24.0, Some((on_screen(x, y), host::Asked::Main))),
        After::MainMenu { x, y } | After::OwnMenu { x, y } => {
            let Ok(state) = cell.try_borrow().map(|app| menu::MenuState { lines: app.theme.lines, bright: app.theme.image_fit()[5] as u8, image: app.theme.has_image() }) else { return };
            let z = zoom_of(hwnd);
            let done = menu::main_menu(hwnd, vm.as_ref(), &state, x * z, y * z);
            if let Ok(mut app) = cell.try_borrow_mut() {
                if done == menu::Done::Ejected {
                    app.recorder.eject();
                }
            }
            match done {
                // Inside a host this takes only the deck away: the host's own interface shows again.
                menu::Done::CloseDeck => {
                    if embed::on() {
                        remove_deck(hwnd);
                    } else {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                menu::Done::PickImage => {
                    let pictures = std::env::var("USERPROFILE").map(|home| format!(r"{home}\Pictures")).unwrap_or_default();
                    if let Some(path) = menu::file_dialog(hwnd, "Background picture", crate::pictures::FILTER, &pictures, None) {
                        if let Ok(mut app) = cell.try_borrow_mut() {
                            app.theme.add_image(path);
                        }
                    }
                }
                // Both are at the top of the settings' first section.
                menu::Done::PickOutlines | menu::Done::PickText => {
                    if let Some(rows) = cell.try_borrow().ok().map(|app| panelwin::Row::all(&app.theme)) {
                        panelwin::open_at(hwnd, &rows, (panelwin::LOOK, panelwin::COMMON), None);
                    }
                }
                menu::Done::Panels => {
                    let _ = PostMessageW(hwnd, panelwin::WM_PANEL_OPEN, WPARAM(0), LPARAM(0));
                }
                menu::Done::Bright(percent) => {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.theme.set_image_fit(Some(5), percent as i32);
                    }
                }
                menu::Done::Lines(percent) => {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.theme.lines = percent;
                        app.theme.save();
                    }
                }
                menu::Done::ResetColors => {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.theme.outlines = None;
                        app.theme.text = None;
                        app.theme.save();
                    }
                }
                menu::Done::ClearImage => {
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.theme.remove_image();
                    }
                }
                menu::Done::ResetSize => {
                    reset_size(hwnd);
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.theme.width = W as i32;
                        app.theme.save();
                    }
                }
                _ => {}
            }
        }
        After::Fx { fx, x, y } => {
            // The original's own Reverb / Delay window, as its right click opens it.
            if menu::fx_window(vm.as_ref(), fx) {
                return;
            }
            let Some(vm) = vm else { return };
            // Without the original in the known version: what the Remote API has of the two effects: on / off, and which of their two settings (A, B).
            let on = vm.get_named(&format!("Fx.{fx}.On")).unwrap_or(0.0) > 0.5;
            let b = vm.get_named(&format!("Fx.{fx}.AB")).unwrap_or(0.0) > 0.5;
            let items = [
                (format!("{fx}: ON"), on),
                (format!("{fx}: OFF"), !on),
                (String::new(), false),
                (format!("{fx} setting A"), !b),
                (format!("{fx} setting B"), b),
            ];
            match popup(hwnd, &items, x, y + 2.0) {
                Some(0) => vm.set_named(&format!("Fx.{fx}.On"), 1.0),
                Some(1) => vm.set_named(&format!("Fx.{fx}.On"), 0.0),
                Some(3) => vm.set_named(&format!("Fx.{fx}.AB"), 0.0),
                Some(4) => vm.set_named(&format!("Fx.{fx}.AB"), 1.0),
                _ => {}
            }
        }
        After::Device { target, output, x, y, at } => {
            let Some(vm) = vm else { return };
            // A new login is under way (a third of a second): the list is not there to read. The click waits.
            if vm.busy() {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.waiting = Some(After::Device { target, output, x, y, at });
                }
                return;
            }
            let _ = at;
            let k = index_in(target.as_bytes(), if output { b"Bus[" } else { b"Strip[" }).unwrap_or(0);
            let there = on_screen(x - 14.0, y + 18.0);
            match device_menu(hwnd, &vm, &target, output, host::ready(Some(&vm)).is_some(), x - 14.0, y + 18.0) {
                Listed::Done => {}
                Listed::Rename => run_after(hwnd, cell, After::Label(k)),
                Listed::Window => {
                    let (x, y) = if output { [(1160.0, 23.0), (1193.0, 23.0), (1226.0, 23.0), (1193.0, 68.0), (1226.0, 68.0)][k.min(4)] } else { (STRIP_X[k.min(4)] + 61.0, 77.0) };
                    pass_on(hwnd, Some(&vm), x, y, false, None);
                }
                Listed::Strip => pass_on(hwnd, Some(&vm), STRIP_X[k.min(4)] + 76.0, 114.0, true, Some((there, host::Asked::Strip))),
            }
        }
    }
}

/// Does `action` of the settings window in every place that belongs together with `lead`, the one whose values
/// the window shows.
unsafe fn change_all(hwnd: HWND, cell: &RefCell<App>, lead: usize, action: usize, lparam: LPARAM) {
    thread_local!(static BEFORE: RefCell<Vec<(usize, String, theme::FitOf)>> = const { RefCell::new(Vec::new()) });
    let places = panelwin::members(lead);
    let one = |place: usize| {
        SendMessageW(hwnd, panelwin::WM_PANEL, WPARAM(place | action << 8), lparam);
    };
    // A colour that is only tried in the colour window: each place's own can come back.
    let trying = crate::colours::trying();
    if let (true, Ok(app)) = (trying, cell.try_borrow()) {
        BEFORE.with(|before| {
            let mut before = before.borrow_mut();
            if before.is_empty() {
                before.extend(places.clone().filter_map(|i| Some((i, app.theme.shown(i)?.clone(), app.theme.fit(i)))));
            }
        });
    }
    let before = if trying { Vec::new() } else { BEFORE.with(|before| before.take()) };
    match action {
        panelwin::CHOSEN => {
            let Some(path) = panelwin::take_picked() else { return };
            for place in places.clone() {
                panelwin::put_picked(path.clone());
                one(place);
            }
        }
        // The picture shown goes, from every place that has it.
        panelwin::REMOVE => {
            let Ok(mut app) = cell.try_borrow_mut() else { return };
            let Some(path) = app.theme.shown(lead).cloned() else { return };
            for place in places.clone() {
                app.theme.remove_path(place, &path);
                if place < 5 {
                    let view = app.panel[place];
                    app.theme.show_view(place, view);
                }
            }
        }
        // The others follow to the picture shown now, where they have it.
        panelwin::PREVIOUS | panelwin::NEXT => {
            one(lead);
            let Ok(mut app) = cell.try_borrow_mut() else { return };
            let Some(path) = app.theme.shown(lead).cloned() else { return };
            for place in places.clone() {
                app.theme.show_path(place, &path);
                if let (true, Some(view)) = (place < 5, app.theme.view_of(place)) {
                    app.panel[place] = view;
                }
            }
        }
        panelwin::PUT_BACK => {
            let Ok(mut app) = cell.try_borrow_mut() else { return };
            for (place, path, fit) in before {
                if app.theme.shown(place) == Some(&path) {
                    app.theme.change_fit(place, |now| *now = fit);
                }
            }
        }
        _ => places.clone().for_each(one),
    }
    if let Ok(app) = cell.try_borrow() {
        for place in places {
            panelwin::set_row(place, panelwin::Row::of(&app.theme, place));
        }
    }
    let _ = InvalidateRect(hwnd, None, false);
}

/// Inside a host: gives the host's window a new width with the deck covering it at every moment.
/// The deck is made as large as the new client area before the host grows, and is drawn at once after
/// it, so the host's own interface never shows through in the part that was just added.
unsafe fn size_host(hwnd: HWND, width: i32) {
    let mut ours = RECT::default();
    let _ = GetClientRect(hwnd, &mut ours);
    let height = (width as f32 * embed::shape()).round() as i32;
    if width > ours.right || height > ours.bottom {
        let _ = SetWindowPos(hwnd, HWND_TOP, 0, 0, width.max(ours.right), height.max(ours.bottom), SWP_NOACTIVATE | SWP_NOCOPYBITS);
    }
    embed::size_parent(width);
    follow_host(hwnd);
    let _ = RedrawWindow(hwnd, None, None, RDW_INVALIDATE | RDW_UPDATENOW);
}

/// Back to the natural size: the window itself, or inside a host the host's window.
unsafe fn reset_size(hwnd: HWND) {
    if embed::on() {
        size_host(hwnd, W as i32);
    } else {
        let _ = SetWindowPos(hwnd, None, 0, 0, W as i32, H as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    embed::guard("the deck window", || DefWindowProcW(hwnd, msg, wparam, lparam), || deck_proc(hwnd, msg, wparam, lparam))
}

unsafe fn deck_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<App>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    // The state is borrowed only for the length of one handler. A message that arrives while a handler is
    // still running (sent from inside it) finds the state taken and is skipped, never a second `&mut App`.
    let cell = &*ptr;
    // Mouse positions are turned into the 1645x770 units everything is laid out in.
    let zoom = zoom_of(hwnd);
    let mouse = || ((lparam.0 & 0xFFFF) as i16 as f32 / zoom, (lparam.0 >> 16 & 0xFFFF) as i16 as f32 / zoom);
    // The Esc key ends the moving of pictures. Its repeats and its way up are not the host's either.
    if wparam.0 == VK_ESCAPE.0 as usize {
        thread_local!(static ENDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
        match msg {
            // Bit 30: the same press, still held.
            WM_KEYDOWN if lparam.0 >> 30 & 1 == 1 && ENDED.with(|e| e.get()) => return LRESULT(0),
            WM_KEYDOWN => {
                ENDED.with(|e| e.set(false));
                let ended = cell.try_borrow_mut().is_ok_and(|mut app| {
                    let on = app.theme.layers.on;
                    if on {
                        app.end_drag();
                        app.theme.layers.arrange(false);
                        app.tell_layers();
                    }
                    on
                });
                if ended {
                    ENDED.with(|e| e.set(true));
                    show_now(hwnd);
                    return LRESULT(0);
                }
            }
            WM_KEYUP if ENDED.with(|e| e.replace(false)) => return LRESULT(0),
            _ => {}
        }
    }
    // The same position in real pixels.
    let raw = || ((lparam.0 & 0xFFFF) as i16 as i32, (lparam.0 >> 16 & 0xFFFF) as i16 as i32);
    // What only the child window inside a host needs.
    if embed::on() {
        match msg {
            // The child takes the keyboard focus on a click, so that the wheel arrives here.
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => {
                if GetFocus() != hwnd {
                    let _ = SetFocus(hwnd);
                }
            }
            // The deck has no keys of its own: the host's shortcuts keep working while the deck has the focus.
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
                let _ = PostMessageW(embed::parent(), msg, wparam, lparam);
                return LRESULT(0);
            }
            // The state is freed when the message loop has ended (see `run`); from here on it is not reached.
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                embed::set_deck(HWND::default());
                crate::bake::set_deck(HWND::default());
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            // A click for the original is passed on now that the button is up again, unless the mouse was
            // taken elsewhere meanwhile.
            WM_RBUTTONUP | WM_LBUTTONUP => {
                let held = cell.try_borrow_mut().ok().and_then(|mut app| app.held.take()).filter(|held| held.right == (msg == WM_RBUTTONUP));
                if let Some(held) = held {
                    let mut mouse = POINT::default();
                    let _ = GetCursorPos(&mut mouse);
                    if (mouse.x - held.mouse.x).abs() < 30 && (mouse.y - held.mouse.y).abs() < 30 {
                        let vm = cell.try_borrow().ok().and_then(|app| app.vm);
                        pass_on(hwnd, vm.as_ref(), held.x, held.y, held.menu.is_some_and(|(_, what)| what != host::Asked::Main), held.menu);
                    }
                }
                if msg == WM_RBUTTONUP {
                    return LRESULT(0);
                }
            }
            // A child's default answer hands these on to its parent, here the mixer under the deck (a
            // right button-up, handled above, becomes WM_CONTEXTMENU there). They end at the deck.
            WM_CONTEXTMENU | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP | WM_XBUTTONDBLCLK | WM_MOUSEHWHEEL => return LRESULT(0),
            // A child window is never sized by its frame.
            WM_SIZING => return LRESULT(0),
            WM_TEST_FAIL if embed::testing() => panic!("failure asked for by PD_EMBED_TEST"),
            _ => {}
        }
    }
    match msg {
        // Over the corner grip the cursor becomes the diagonal resize arrow.
        WM_SETCURSOR => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = ScreenToClient(hwnd, &mut pt);
            let under = cell.try_borrow().ok().filter(|app| app.theme.layers.on).map(|app| app.theme.layers.under(pt.x as f32 / zoom, pt.y as f32 / zoom));
            let shape = match under {
                Some(layers::Under::Corner(true)) => Some(IDC_SIZENWSE),
                Some(layers::Under::Corner(false)) => Some(IDC_SIZENESW),
                Some(layers::Under::Picture) if !in_grip(hwnd, pt.x, pt.y) => Some(IDC_SIZEALL),
                _ => None,
            };
            if let Some(cursor) = shape.and_then(|shape| LoadCursorW(None, shape).ok()) {
                SetCursor(cursor);
                return LRESULT(1);
            }
            if in_grip(hwnd, pt.x, pt.y) {
                if let Ok(cursor) = LoadCursorW(None, IDC_SIZENWSE) {
                    SetCursor(cursor);
                    return LRESULT(1);
                }
            }
            // A child's default answer asks the parent first: inside a host the deck sets its own arrow.
            if embed::on() && (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Ok(cursor) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(cursor);
                    return LRESULT(1);
                }
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        // Keep the window's shape while it is resized.
        WM_SIZING => {
            if lparam.0 == 0 {
                return LRESULT(0);
            }
            let r = &mut *(lparam.0 as *mut RECT);
            let width = (r.right - r.left).clamp(theme::MIN_WIDTH, theme::MAX_WIDTH);
            r.right = r.left + width;
            r.bottom = r.top + theme::height_for(width);
            return LRESULT(1);
        }
        WM_SIZE => {
            let (width, height) = ((lparam.0 & 0xFFFF) as u32, (lparam.0 >> 16 & 0xFFFF) as u32);
            if width > 0 && height > 0 {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    // A target that cannot be resized is made anew at the next paint.
                    if app.gfx.as_ref().is_some_and(|g| g.resize(width, height).is_err()) {
                        app.gfx = None;
                    }
                    app.sheets = None;
                    // Inside a host the saved width is the one the user chose with the grip, not whatever
                    // size the host gives its own window.
                    if !embed::on() {
                        app.theme.width = width as i32;
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        WM_EXITSIZEMOVE => {
            if let Ok(app) = cell.try_borrow() {
                app.theme.save();
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            static LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            let drawn = cell.try_borrow_mut().ok().map(|mut app| {
                let drawn = app.paint();
                if theme::news() {
                    app.tell_notes();
                }
                drawn
            });
            let _ = EndPaint(hwnd, &ps);
            match drawn {
                // After a lost target one more frame is asked for at once, but only one: while the
                // display device stays away, the timer's frames try again, as slowly as they come.
                Some(Ok(true)) => {
                    if !LOST.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                Some(Ok(false)) => LOST.store(false, std::sync::atomic::Ordering::Relaxed),
                _ => {}
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        // The next frame of something that follows the mouse (see pace.rs). It is only drawn when there is
        // something new; a value may just wait for its turn to be written.
        pace::WM_FRAME => {
            if let Ok(mut app) = cell.try_borrow_mut() {
                if app.aim.is_some() {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                if app.step() {
                    pace::want(hwnd);
                }
            }
            let _ = RedrawWindow(hwnd, None, None, RDW_UPDATENOW);
        }
        // The original's menu had its time to open. The main menu that did not come is shown from here.
        WM_TIMER if wparam.0 == host::WAIT_TIMER => {
            match host::missed(hwnd, embed::parent()) {
                Some((host::Asked::Main, _)) => {
                    embed::note("the original's main menu did not open: PotatoDeck's own is shown");
                    run_after(hwnd, cell, After::OwnMenu { x: 1462.0, y: 36.0 });
                }
                Some((host::Asked::Strip, at)) => menu::no_menu(hwnd, at),
                _ => {}
            }
        }
        // An entry of the original's main menu was chosen.
        host::WM_PICKED => match wparam.0 {
            host::PICK_SETTINGS => {
                let _ = PostMessageW(hwnd, panelwin::WM_PANEL_OPEN, WPARAM(0), LPARAM(0));
            }
            host::PICK_CLOSE => remove_deck(hwnd),
            menu::ID_EJECT => {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.recorder.eject();
                }
            }
            _ => {}
        },
        WM_WAITED => {
            let after = cell.try_borrow_mut().ok().and_then(|mut app| app.waiting.take());
            if let Some(after) = after {
                run_after(hwnd, cell, after);
            }
        }
        WM_TIMER | pace::WM_BEAT => {
            // The timer is there for the times when a menu or a dialog runs its own message loop.
            if msg == WM_TIMER && !pace::beat(true) {
                return LRESULT(0);
            }
            if embed::on() {
                follow_host(hwnd);
            }
            let mut sleep_after = 0u64;
            if let Ok(mut app) = cell.try_borrow_mut() {
                // What a drag or the wheel left, when no frame came to it.
                app.aimed();
                app.send(false);
                app.tick();
                // Posted, not run here: a menu runs its own message loop.
                if app.waiting.is_some() && app.vm.is_some_and(|vm| !vm.busy()) {
                    let _ = PostMessageW(hwnd, WM_WAITED, WPARAM(0), LPARAM(0));
                }
                sleep_after = app.theme.sleep_after as u64;
            }
            // Minimized: nothing is drawn. The user is working in another program: the deck goes on
            // drawing for the chosen number of seconds, then stops (no pictures, no GIF frames, no
            // meters) while the link stays alive. The deck's own windows (settings, equalizer) count as
            // the deck, and so does the mouse over the deck. A changed value of the mixer is drawn
            // even while the deck sleeps.
            thread_local!(static ACTIVE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) });
            let mut owner = 0u32;
            GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut owner));
            let mut pt = POINT::default();
            let over = GetCursorPos(&mut pt).is_ok() && GetAncestor(WindowFromPoint(pt), GA_ROOT) == embed::top(hwnd);
            if !over && aim::left_deck() {
                let _ = InvalidateRect(hwnd, None, false);
                panelwin::redraw();
            }
            if owner == std::process::id() || over {
                ACTIVE.with(|a| a.set(Some(Instant::now())));
            }
            let awake = ACTIVE.with(|a| a.get()).is_some_and(|t| t.elapsed().as_millis() < (sleep_after * 1000).max(200) as u128);
            let changed = CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed);
            // Inside a host it is the host's window that is minimized, hidden or in front.
            let shown = !embed::on() || IsWindowVisible(hwnd).as_bool();
            let shown = shown && !IsIconic(embed::top(hwnd)).as_bool();
            pace::awake(shown && awake);
            let settle = cell.try_borrow_mut().is_ok_and(|mut app| {
                let seen = shown && awake && app.theme.brand[5];
                app.lamps.beat(seen)
            });
            if shown && (awake || changed || settle) {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            // The corner grip: this program resizes the window itself while the button is held.
            let (px, py) = raw();
            let (x, y) = mouse();
            // A corner of the picture being arranged comes before the grip.
            let corner = cell.try_borrow().is_ok_and(|app| app.theme.layers.on && matches!(app.theme.layers.under(x, y), layers::Under::Corner(_)));
            if in_grip(hwnd, px, py) && !corner {
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.resize = Some((rc.right - px, deck_bottom(&rc) - py));
                }
                SetCapture(hwnd);
                return LRESULT(0);
            }
            let after = cell.try_borrow_mut().map_or(After::Nothing, |mut app| {
                app.keys(wparam);
                app.down(x, y, msg == WM_LBUTTONDBLCLK)
            });
            run_after(hwnd, cell, after);
        }
        WM_MOUSEMOVE => {
            let grabbed = cell.try_borrow().ok().and_then(|app| app.resize);
            if let Some((dx, dy)) = grabbed {
                // Follow whichever of the two directions asks for the larger window, keeping the shape.
                let (px, py) = raw();
                let by_height = ((py + dy) as f32 * W / H).round() as i32;
                let width = (px + dx).max(by_height).clamp(theme::MIN_WIDTH, theme::MAX_WIDTH);
                // Nothing is borrowed here: WM_SIZE arrives inside this call and needs the state.
                if embed::on() {
                    // The host's window is resized, in its own shape; the deck follows its client area.
                    size_host(hwnd, width);
                    if let Ok(mut app) = cell.try_borrow_mut() {
                        app.theme.width = width;
                    }
                } else {
                    let _ = SetWindowPos(hwnd, None, 0, 0, width, theme::height_for(width), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
                }
                return LRESULT(0);
            }
            let (x, y) = mouse();
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.keys(wparam);
                if app.dragging() {
                    app.aim = Some((x, y));
                    pace::want(hwnd);
                }
            }
            // The settings window is open: what is under the mouse is marked, here and there.
            if panelwin::is_open() {
                let found = cell.try_borrow().ok().map(|app| (!app.dragging() && !app.theme.layers.on).then(|| aim::Aim { on_deck: true, ..app.settings_for(x, y) }));
                if found.is_some_and(aim::set) {
                    let _ = InvalidateRect(hwnd, None, false);
                    panelwin::redraw();
                }
            }
        }
        WM_LBUTTONUP => {
            if let Ok(mut app) = cell.try_borrow_mut() {
                if app.resize.take().is_some() {
                    app.theme.save();
                }
                app.end_drag();
                show_now(hwnd);
            }
            // Inside a host the capture is shared with the host's thread: only the deck's own is released.
            if !embed::on() || GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
        }
        // The mouse capture went to another window (lparam), or Windows cancels the mouse mode: any drag is over.
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if msg == WM_CANCELMODE || lparam.0 != hwnd.0 as isize {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.resize = None;
                    app.end_drag();
                }
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        // The value box of a right-clicked fader was confirmed or cancelled.
        // The mouse is on the small picture in the settings window: lparam = that point of the deck.
        panelwin::WM_PANEL_AT => {
            let (x, y) = ((lparam.0 & 0xFFFF) as f32, (lparam.0 >> 16 & 0xFFFF) as f32);
            if cell.try_borrow().ok().map(|app| Some(app.settings_for(x, y))).is_some_and(aim::set) {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        panelwin::WM_PANEL_OPEN => {
            let rows = cell.try_borrow().ok().map(|app| panelwin::Row::all(&app.theme));
            if let Some(rows) = rows {
                panelwin::open(hwnd, &rows);
            }
        }
        // The Panel Images window changed something.
        // "All" of several places: each of them is changed as if it were the one chosen.
        panelwin::WM_PANEL if wparam.0 & panelwin::ALL != 0 => {
            let hold = theme::Hold::new();
            change_all(hwnd, cell, wparam.0 & 0xFF & !panelwin::ALL, wparam.0 >> 8, lparam);
            drop(hold);
            if let Ok(app) = cell.try_borrow() {
                app.theme.save();
            }
        }
        panelwin::WM_PANEL => {
            let (panel, action) = (wparam.0 & 0xFF, wparam.0 >> 8);
            // The two entries that are not picture places: the main background, and colours and lines.
            if panel == panelwin::BACKGROUND || panel == panelwin::LOOK {
                if action == panelwin::RESET_SIZE {
                    reset_size(hwnd);
                }
                if let Ok(mut app) = cell.try_borrow_mut() {
                    let value = lparam.0;
                    match (panel, action) {
                        (panelwin::BACKGROUND, panelwin::CHOSEN) => {
                            if let Some(path) = panelwin::take_picked() {
                                app.theme.add_image(path);
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::REMOVE) => app.theme.remove_image(),
                        (panelwin::BACKGROUND, panelwin::PREVIOUS) => app.theme.step_image(false),
                        (panelwin::BACKGROUND, panelwin::NEXT) => app.theme.step_image(true),
                        (panelwin::BACKGROUND, panelwin::LAYER_ADD) => {
                            if let Some(path) = panelwin::take_picked() {
                                app.theme.layers.add(path);
                                app.theme.pictures_changed();
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::LAYER_REMOVE) => {
                            app.theme.layers.remove(value.max(0) as usize);
                            app.theme.pictures_changed();
                        }
                        (panelwin::BACKGROUND, panelwin::LAYER_PICK) => app.theme.layers.choose(value.max(0) as usize),
                        (panelwin::BACKGROUND, panelwin::LAYER_UP | panelwin::LAYER_DOWN) => app.theme.layers.step(value.max(0) as usize, action == panelwin::LAYER_UP),
                        (panelwin::BACKGROUND, panelwin::LAYER_SHOW) => {
                            if let Some(layer) = app.theme.layers.list.get_mut(value.max(0) as usize) {
                                layer.shown = !layer.shown;
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::LAYER_OPACITY) => {
                            if let Some(layer) = app.theme.layers.chosen() {
                                layer.opacity = value.clamp(0, 100) as u8;
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::LAYER_SIZE) => {
                            if let Some(layer) = app.theme.layers.chosen() {
                                layer.size = value.clamp(layers::SIZE_MIN as isize, layers::SIZE_MAX as isize) as f32;
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::LAYER_TREAT..=panelwin::LAYER_PLAIN_TONE) => app.theme.treat_layer(Some(action - panelwin::LAYER_TREAT).filter(|_| action < panelwin::LAYER_PLAIN_TONE), value as i32),
                        (panelwin::BACKGROUND, panelwin::PLAIN_TONE) => app.theme.plain_tone(None),
                        (panelwin::BACKGROUND, panelwin::PUT_BACK) => match panelwin::take_before() {
                            Some((path, treat)) if value == 1 => app.theme.put_layer_back(&path, &treat),
                            Some((path, treat)) => app.theme.put_back(None, &path, &treat),
                            None => {}
                        },
                        (panelwin::BACKGROUND, panelwin::LAYER_CROP) => app.theme.crop_layer(crate::crop::Crop::unpack(value as i64)),
                        (panelwin::BACKGROUND, panelwin::LAYER_RESET) => app.theme.layers.reset(),
                        (panelwin::BACKGROUND, panelwin::LAYER_MOVE) => app.theme.layers.arrange(value != 0),
                        (panelwin::BACKGROUND, panelwin::LAYER_BRIGHT) => {
                            if let Some(layer) = app.theme.layers.chosen() {
                                layer.bright = value.clamp(10, 150) as u8;
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::LAYER_X | panelwin::LAYER_Y) => {
                            if let Some(layer) = app.theme.layers.chosen() {
                                let to = Some(value as i32);
                                layer.set_offset(to.filter(|_| action == panelwin::LAYER_X), to.filter(|_| action == panelwin::LAYER_Y));
                            }
                        }
                        (panelwin::BACKGROUND, panelwin::BASE) => app.theme.base = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::BACKGROUND, panelwin::BASE_RESET) => app.theme.base = None,
                        (panelwin::BACKGROUND, panelwin::RESET) => app.theme.set_image_fit(None, 0),
                        (panelwin::BACKGROUND, _) if panelwin::fit_of(action).is_some() => app.theme.set_image_fit(panelwin::fit_of(action), value as i32),
                        (panelwin::LOOK, panelwin::LINES) => app.theme.lines = value.clamp(10, 250) as u8,
                        (panelwin::LOOK, panelwin::OUTLINES) => app.theme.outlines = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::TEXT_COLOUR) => app.theme.text = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::FADER) => app.theme.fader = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::FADER_LINE) => app.theme.fader_line = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::METER) => app.theme.meter = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::METER_BACK) => app.theme.meter_back = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::METER_TOP) => app.theme.meter_top = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::METER_MID) => app.theme.meter_mid = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::METER_OPACITY) => app.theme.meter_opacity = value.clamp(0, 100) as u8,
                        (panelwin::LOOK, panelwin::METER_BRIGHT) => app.theme.meter_bright = value.clamp(10, 150) as u8,
                        (panelwin::LOOK, panelwin::SURROUND) => {
                            // 3: the routing buttons' arrows.
                            if value == 3 {
                                app.theme.arrows = !app.theme.arrows;
                            } else {
                                let part = (value.max(0) as usize).min(2);
                                app.theme.surround[part] = !app.theme.surround[part];
                            }
                        }
                        (panelwin::LOOK, n) if n == knobs::SIZE || (knobs::SHAPE..=knobs::OUT_ARROWS).contains(&n) || (knobs::ARROW_FIRST..=knobs::EDGE_BRIGHT).contains(&n) || (knobs::STATE_FIRST..=knobs::STATE_BACK).contains(&n) || (knobs::LINE_FIRST..knobs::LINE_FIRST + knobs::PLACES).contains(&n) => app.theme.knob.change(n, value),
                        (panelwin::LOOK, panelwin::MARKS) => app.theme.marks = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::SEP_THICK) => app.theme.sep_thick = value.clamp(10, 400) as u16,
                        (_, panelwin::SLEEP_AFTER) => app.theme.sleep_after = value.clamp(0, 60) as u16,
                        (panelwin::LOOK, panelwin::METER_FALL) => app.theme.meter_fall = value.clamp(10, 400) as u16,
                        (panelwin::LOOK, panelwin::SEP_OPACITY) => app.theme.sep_opacity = value.clamp(0, 100) as u8,
                        (panelwin::LOOK, panelwin::HANDLE_SIZE) => app.theme.handle_size = value.clamp(10, 400) as u16,
                        (panelwin::LOOK, panelwin::SEP) => app.theme.sep = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::TAPE_EDGE) => app.theme.tape_edge = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::TAPE_BTN) => app.theme.tape_btn = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::TOGGLE) => {
                            if let Some(on) = app.theme.shown.get_mut(value.clamp(0, 3) as usize) {
                                *on = !*on;
                            }
                        }
                        (panelwin::LOOK, n) if (panelwin::LIT_MORE..panelwin::LIT_MORE + 3).contains(&n) => app.theme.lit[6 + n - panelwin::LIT_MORE] = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, n) if (panelwin::LIT_FIRST..panelwin::LIT_FIRST + 6).contains(&n) => app.theme.lit[n - panelwin::LIT_FIRST] = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::HANDLE) => app.theme.handle = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::BRAND) => {
                            let part = (value.max(0) as usize).min(5);
                            app.theme.brand[part] = !app.theme.brand[part];
                        }
                        (panelwin::LOOK, panelwin::METER_STYLE) => app.theme.meter_bars = !app.theme.meter_bars,
                        (panelwin::LOOK, panelwin::FADER_TEXT) => app.theme.fader_text = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::METER_FRAME) => app.theme.meter_frame = Some(value as u32 & 0xFF_FFFF),
                        (panelwin::LOOK, panelwin::RESET_ONE) => match value {
                            0 => app.theme.outlines = None,
                            1 => app.theme.text = None,
                            2 => app.theme.fader = None,
                            3 => app.theme.fader_line = None,
                            4 => app.theme.fader_text = None,
                            5 => app.theme.meter = None,
                            6 => app.theme.meter_mid = None,
                            7 => app.theme.meter_top = None,
                            8 => app.theme.meter_back = None,
                            9 => app.theme.meter_frame = None,
                            10 => app.theme.handle = None,
                            11 => app.theme.sep = None,
                            12 => app.theme.tape_edge = None,
                            13 => app.theme.tape_btn = None,
                            14..=22 => app.theme.lit[value as usize - 14] = None,
                            23 => app.theme.marks = None,
                            _ => {}
                        },
                        (panelwin::LOOK, panelwin::RESET_COLOURS) => {
                            app.theme.outlines = None;
                            app.theme.text = None;
                            app.theme.fader = None;
                            app.theme.fader_line = None;
                            app.theme.meter = None;
                            app.theme.meter_back = None;
                        }
                        (_, panelwin::RESET_SIZE) => app.theme.width = W as i32,
                        (_, panelwin::PRESET) if (0..5).contains(&value) => app.theme.save_preset(value as usize),
                        (_, panelwin::PRESET | panelwin::OPEN_THEME) => {
                            app.theme.save();
                            let width = app.theme.width;
                            let new = match action {
                                panelwin::OPEN_THEME => panelwin::take_picked().and_then(|text| theme::Theme::take(&text, width)),
                                _ if value == 10 => theme::Theme::load_preset(None, width),
                                _ if value == panelwin::UNDO => theme::Theme::undo(width),
                                _ => theme::Theme::load_preset(Some((value - 5).clamp(0, 4) as usize), width),
                            };
                            if let Some(theme) = new {
                                app.theme = theme;
                                if action == panelwin::OPEN_THEME || value != panelwin::UNDO {
                                    app.theme.just_replaced();
                                }
                                // Every page of the settings window shows the new theme.
                                for place in 0..panelwin::COUNT {
                                    panelwin::set_row(place, panelwin::Row::of(&app.theme, place));
                                }
                                panelwin::set_row(panelwin::BACKGROUND, panelwin::Row::background(&app.theme));
                                panelwin::set_row(panelwin::LOOK, panelwin::Row::look(&app.theme));
                            }
                        }
                        _ => {}
                    }
                    if action != panelwin::SELECT {
                        app.theme.save();
                    }
                    // Not while a slider is dragged: it already shows the value.
                    if !(knobs::LINE_FIRST..knobs::LINE_FIRST + knobs::PLACES).contains(&action) && !matches!(action, 0 | panelwin::BRIGHT | panelwin::MOVE_X | panelwin::MOVE_Y | panelwin::SIZE | panelwin::CUT | panelwin::LINES | panelwin::METER_OPACITY | panelwin::METER_BRIGHT | panelwin::HANDLE_SIZE | panelwin::SEP_THICK | panelwin::SEP_OPACITY | panelwin::METER_FALL | panelwin::SLEEP_AFTER | knobs::SIZE | knobs::DETAIL_BACK | knobs::LIMIT_BACK | knobs::PAD_SOLID | knobs::EDGE_SOLID | knobs::EDGE_BRIGHT) {
                        let row = if panel == panelwin::BACKGROUND { panelwin::Row::background(&app.theme) } else { panelwin::Row::look(&app.theme) };
                        panelwin::set_row(panel, row);
                    }
                    app.tell_layers();
                }
                let _ = InvalidateRect(hwnd, None, false);
            } else if panel < panelwin::COUNT {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    match action {
                        panelwin::CHOSEN => {
                            if let Some(path) = panelwin::take_picked() {
                                app.theme.add_picture(panel, path);
                            }
                        }
                        panelwin::REMOVE => app.theme.remove_picture(panel),
                        panelwin::PREVIOUS => app.theme.step_picture(panel, false),
                        panelwin::NEXT => app.theme.step_picture(panel, true),
                        panelwin::RESET => app.theme.set_fit(panel, None, 0),
                        panelwin::PLAIN_TONE => app.theme.plain_tone(Some(panel)),
                        panelwin::PUT_BACK => {
                            if let Some((path, treat)) = panelwin::take_before() {
                                app.theme.put_back(Some(panel), &path, &treat);
                            }
                        }
                        _ => {
                            if let Some(which) = panelwin::fit_of(action) {
                                app.theme.set_fit(panel, Some(which), lparam.0 as i32);
                            }
                        }
                    }
                    // An INTELLIPAN panel's pictures go by its view: the deck turns to the view of the picture
                    // picked in the window, and keeps to it when a picture was taken away.
                    if panel < 5 && matches!(action, panelwin::CHOSEN | panelwin::PREVIOUS | panelwin::NEXT | panelwin::REMOVE) {
                        match app.theme.view_of(panel) {
                            Some(view) if action != panelwin::REMOVE => app.panel[panel] = view,
                            _ => {
                                let view = app.panel[panel];
                                app.theme.show_view(panel, view);
                            }
                        }
                    }
                    panelwin::set_caption(panel, &app.theme.caption(panel));
                    let row = panelwin::Row::of(&app.theme, panel);
                    panelwin::set_picture(panel, row.path, row.count, row.opacity);
                    // Not while a slider is being dragged: it already shows the value.
                    if !matches!(action, 0 | panelwin::BRIGHT | panelwin::MOVE_X | panelwin::MOVE_Y | panelwin::SIZE | panelwin::CUT) {
                        panelwin::set_fit(panel, app.theme.fit(panel));
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        valedit::WM_VALEDIT => {
            if let Some((tag, text)) = valedit::finish(wparam.0, lparam.0) {
                if let Ok(mut app) = cell.try_borrow_mut() {
                    app.typed(tag, &text);
                }
            }
            // The box was a child of the deck: the focus it held comes back to the deck.
            if embed::on() && GetFocus().0.is_null() {
                let _ = SetFocus(hwnd);
            }
        }
        WM_CTLCOLOREDIT => return valedit::colors(wparam, lparam).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam)),
        // A middle click opens the settings of what is under the mouse.
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => {
            let (x, y) = mouse();
            let found = cell.try_borrow().ok().map(|app| (app.settings_for(x, y), panelwin::Row::all(&app.theme)));
            if let Some((found, rows)) = found {
                panelwin::pick_round(found.round);
                panelwin::open_at(hwnd, &rows, found.page, found.spot);
            }
        }
        // The second of two quick right clicks arrives as a double click: it counts like the first.
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => {
            let (x, y) = mouse();
            let after = cell.try_borrow_mut().map_or(After::Nothing, |mut app| {
                app.keys(wparam);
                app.right(x, y)
            });
            run_after(hwnd, cell, after);
        }
        WM_MOUSEWHEEL => {
            // Wheel coordinates are screen coordinates.
            let (x, y) = mouse();
            let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: (lparam.0 >> 16 & 0xFFFF) as i16 as i32 };
            let _ = (x, y);
            let _ = ScreenToClient(hwnd, &mut pt);
            let notches = (wparam.0 >> 16 & 0xFFFF) as i16 as f32 / 120.0;
            if let Ok(mut app) = cell.try_borrow_mut() {
                app.wheel(pt.x as f32 / zoom, pt.y as f32 / zoom, notches);
                show_now(hwnd);
            }
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER);
            valedit::cleanup();
            panelwin::close();
            if embed::on() {
                // Inside a host the link is never logged out, and the process lives on: the deck's other
                // windows go with it.
                eq::close_all();
            } else if let Ok(app) = cell.try_borrow() {
                if let Some(vm) = &app.vm {
                    vm.logout();
                }
            }
            // Ends the message loop of the thread this window belongs to: the deck's own.
            PostQuitMessage(0);
        }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_reads_all_parameters_in_one_scan() {
        // At any pace of frames, one round takes about SCAN and no frame reads nearly everything.
        for frame in [Duration::from_micros(4166), Duration::from_micros(6944), Duration::from_micros(16_666)] {
            let part = share(468, frame);
            let rounds = 468usize.div_ceil(part) as u32;
            assert!(frame * rounds <= SCAN + frame && part < 200, "{frame:?}: {part}");
        }
        assert_eq!(share(468, Duration::from_secs(5)), 468);
        assert_eq!(share(468, Duration::ZERO), 1);
    }
}
