//! The application lists of the virtual inputs (the first one's: x 798..905, y 108..275 in the Potato window).
//!
//! Voicemeeter shows there the applications that play into the "Voicemeeter Input" device: icon,
//! name, a small level tick, a volume slider and an M (mute) button. The Remote API cannot read
//! that list (`Strip[5].App[k].*` is write-only and carries no name), so it is built the way
//! Voicemeeter builds it: from the Windows audio sessions of that render endpoint, in the order
//! Windows lists them, without the system-sounds session. The slider and the M button are the
//! session's own volume and mute, which is the very value Voicemeeter's row shows and changes.
//!
//! The other two virtual inputs have a list of their own under their equalizer. An application sent to
//! another device leaves its old session behind for a while: `places` tells where it really is.
//!
//! A worker thread owns every COM object; the window thread only reads a snapshot and sends commands.
//!
//! Interface for main.rs: `Apps::start()`, `draw`, `down`, `moved`, `up`, and `cli` for the
//! `--apps*` diagnostics.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{IInspectable, IUnknown, Interface, Result, GUID, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS,
};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ};
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, EnumWindows, GetWindow, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PrivateExtractIconsW, DI_NORMAL, GW_OWNER,
    HICON,
};

use crate::draw::{Gfx, BG, BOLD, CENTER, LEFT};

/// Where the list sits. Voicemeeter has two views of the first virtual input.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    /// The list fills the top of the column in place of the equalizer: 5 rows from y 108.
    Top,
    /// Equalizer and panner on top like the other two virtual inputs, the list under them: 4 rows from y 342.
    Below,
}

/// The views at the start.
const PLACES: [Place; 3] = [Place::Top, Place::Below, Place::Below];

// ---- Geometry, measured from the original window (in the `Place::Top` view). Row k is 32 px below row k-1.
const PITCH: f32 = 32.0;
/// How far right the list of each virtual input is from the first one's.
const COLUMN_DX: [f32; 3] = [0.0, 110.0, 222.0];
/// What the names of the three virtual inputs' playback devices begin with.
const DEVICES: [&str; 3] = ["voicemeeter input", "voicemeeter aux input", "voicemeeter vaio3 input"];
/// The list area (x, y, width): clicks inside it never reach another control.
const AREA: (f32, f32, f32) = (798.0, 108.0, 107.0);
/// How much lower everything is in the `Place::Below` view.
const BELOW_DY: f32 = 234.0;
const ICON_X: f32 = 801.0;
const ICON_Y: f32 = 116.0;
const ICON: u32 = 16;
const NAME_X: f32 = 821.0;
const NAME_W: f32 = 81.0;
/// The slider line runs from x 801 to 880; the 6 px handle's left edge travels 801..875 (volume 0..1).
const TRACK_X: f32 = 801.0;
const TRACK_W: f32 = 74.0;
const LINE_W: f32 = 80.0;
const LINE_Y: f32 = 139.0;
const HANDLE: (f32, f32, f32) = (134.0, 6.0, 12.0); // y, w, h
const MUTE: (f32, f32, f32, f32) = (884.0, 133.0, 17.0, 14.0);
const LINE: u32 = 0x6F8CA0;
const NAME: u32 = 0xA9B8C6;
const LEVEL: u32 = 0x24A731;
const MUTED: u32 = 0xF8634D;

/// How long a value set here wins over what Windows reports back.
const HOLD: Duration = Duration::from_millis(350);

/// One application of the list, as last seen by the worker.
#[derive(Clone)]
pub struct Row {
    /// Stable while the audio session lives.
    pub id: u64,
    /// The virtual input it plays into, 0..=2.
    pub column: usize,
    pub pid: u32,
    pub name: String,
    /// 16x16 premultiplied BGRA, when the executable carries an icon.
    pub icon: Option<Arc<Vec<u8>>>,
    /// 0..1, the session volume.
    pub vol: f32,
    pub mute: bool,
    /// 0..1, the session's peak level, with a short fall-back time.
    pub peak: f32,
}

/// Set once when the embedded deck was taken away after a failure: its state is not dropped then, so
/// the helper thread is told to end this way.
static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn stop_all() {
    STOP.store(true, std::sync::atomic::Ordering::Relaxed);
}

enum Cmd {
    Vol(u64, f32),
    Mute(u64, bool),
}

pub struct Apps {
    rows: Arc<Mutex<Vec<Row>>>,
    tx: Sender<Cmd>,
    /// Row being dragged: (id, grab offset from the handle's left edge, with the list's own offset).
    drag: Option<(u64, f32)>,
    /// Values written here a moment ago: id -> (volume, mute, when).
    held: HashMap<u64, (Option<f32>, Option<bool>, Instant)>,
    /// Icon bitmaps made for the current render target: id -> bitmap. Emptied by `new_target`.
    bitmaps: RefCell<HashMap<u64, ID2D1Bitmap>>,
    /// Which of Voicemeeter's two views each virtual input shows. The Remote API does not tell, so it is
    /// set by hand.
    pub place: [Place; 3],
    /// How many applications are scrolled off the top of each list.
    first: [f32; 3],
}

impl Apps {
    /// Starts the worker thread. It ends by itself when the `Apps` is dropped.
    pub fn start() -> Apps {
        let rows = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = channel::<Cmd>();
        let shared = rows.clone();
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            {
                let mut w = Worker::default();
                let mut n = 0u32;
                let mut due = Instant::now();
                loop {
                    if STOP.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    // 20 times a second: commands, volumes, levels. Once a second: the list itself.
                    // A command is carried out at once, but does not bring the rest forward: the row
                    // dragged shows the value set here meanwhile.
                    match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                        Ok(cmd) => {
                            w.run(cmd);
                            if Instant::now() < due {
                                continue;
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                    due = Instant::now() + Duration::from_millis(50);
                    if n % 20 == 0 {
                        w.refresh();
                    }
                    n += 1;
                    let snapshot = w.rows();
                    if let Ok(mut guard) = shared.lock() {
                        *guard = snapshot;
                    }
                }
            }
            CoUninitialize();
        });
        Apps { rows, tx, drag: None, held: HashMap::new(), bitmaps: RefCell::new(HashMap::new()), place: PLACES, first: [0.0; 3] }
    }

    /// (rows shown, Y offset of the whole list) of a virtual input's list in the current view.
    fn view(&self, column: usize) -> (usize, f32) {
        match self.place[column] {
            Place::Top => (5, 0.0),
            Place::Below => (4, BELOW_DY),
        }
    }

    /// The virtual input whose list area holds the point, and the point as the first list would see it.
    fn area(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        (0..3).find_map(|column| {
            let (count, top) = self.view(column);
            let (x, y) = (x - COLUMN_DX[column], y - top);
            (x >= AREA.0 && x < AREA.0 + AREA.2 && y >= AREA.1 && y < AREA.1 + PITCH * count as f32 + 4.0).then_some((column, x, y))
        })
    }

    /// The rows to show, with values written here a moment ago still winning.
    fn snapshot(&self, column: usize) -> Vec<Row> {
        let mut rows: Vec<Row> = self.rows.lock().map(|r| r.iter().filter(|r| r.column == column).cloned().collect()).unwrap_or_default();
        let shown = self.view(column).0;
        rows.drain(..(self.first[column] as usize).min(rows.len().saturating_sub(shown)));
        rows.truncate(shown);
        for r in &mut rows {
            if let Some((vol, mute, at)) = self.held.get(&r.id) {
                if at.elapsed() < HOLD || self.drag.is_some_and(|d| d.0 == r.id) {
                    r.vol = vol.unwrap_or(r.vol);
                    r.mute = mute.unwrap_or(r.mute);
                }
            }
        }
        rows
    }

    fn set_vol(&mut self, id: u64, v: f32) {
        let v = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        // The mouse moved, but not by a whole step.
        if self.held.get(&id).is_some_and(|h| h.0 == Some(v) && h.2.elapsed() < HOLD) {
            return;
        }
        let entry = self.held.entry(id).or_insert((None, None, Instant::now()));
        entry.0 = Some(v);
        entry.2 = Instant::now();
        let _ = self.tx.send(Cmd::Vol(id, v));
    }

    /// The point is on an application of the list.
    pub fn over(&self, x: f32, y: f32) -> bool {
        self.area(x, y).is_some_and(|(column, _, y)| {
            let rows = self.snapshot(column).len();
            rows > 0 && y < AREA.1 + PITCH * rows as f32 + 4.0
        })
    }

    /// Left button down. True when the click belongs to the list (the caller then captures the mouse).
    pub fn down(&mut self, x: f32, y: f32) -> bool {
        let Some((column, x, y)) = self.area(x, y) else { return false };
        self.held.retain(|_, h| h.2.elapsed() < HOLD);
        let rows = self.snapshot(column);
        // A row's controls reach 9 px into the next 32 px band (the M button ends at y 147 in row 1).
        let k = ((y - AREA.1 - 9.0).max(0.0) / PITCH) as usize;
        let Some(row) = rows.get(k) else { return true };
        let dy = PITCH * k as f32;
        if x >= MUTE.0 - 1.0 && y >= MUTE.1 + dy - 2.0 && y < MUTE.1 + MUTE.3 + dy + 2.0 {
            let entry = self.held.entry(row.id).or_insert((None, None, Instant::now()));
            entry.1 = Some(!row.mute);
            entry.2 = Instant::now();
            let _ = self.tx.send(Cmd::Mute(row.id, !row.mute));
        } else if y >= HANDLE.0 + dy - 3.0 && y < HANDLE.0 + HANDLE.2 + dy + 3.0 {
            // Grabbing the handle keeps it under the cursor; clicking the line jumps there.
            let hx = TRACK_X + row.vol * TRACK_W;
            let off = if x >= hx - 1.0 && x < hx + HANDLE.1 + 1.0 { x - hx } else { HANDLE.1 / 2.0 };
            self.drag = Some((row.id, off + COLUMN_DX[column]));
            self.moved(x + COLUMN_DX[column]);
        }
        true
    }

    /// The wheel over the list scrolls it when it has more applications than places. True when the
    /// point is on the list.
    pub fn wheel(&mut self, x: f32, y: f32, notches: f32) -> bool {
        let Some((column, _, _)) = self.area(x, y) else { return false };
        let rows = self.rows.lock().map_or(0, |rows| rows.iter().filter(|r| r.column == column).count());
        let more = rows.saturating_sub(self.view(column).0);
        if self.drag.is_none() {
            self.first[column] = (self.first[column].min(more as f32) - notches).clamp(0.0, more as f32);
        }
        true
    }

    pub fn moved(&mut self, x: f32) {
        if let Some((id, off)) = self.drag {
            self.set_vol(id, (x - off - TRACK_X) / TRACK_W);
        }
    }

    /// A volume follows the mouse.
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn up(&mut self) {
        if let Some((id, _)) = self.drag.take() {
            if let Some(h) = self.held.get_mut(&id) {
                h.2 = Instant::now();
            }
        }
    }

    /// The render target was created anew (at start, or after the display device was lost): bitmaps
    /// belong to the target they were made for, so the old ones must go.
    pub fn new_target(&self) {
        self.bitmaps.borrow_mut().clear();
    }

    fn bitmap(&self, g: &Gfx, row: &Row) -> Option<ID2D1Bitmap> {
        let pixels = row.icon.as_ref()?;
        let mut cache = self.bitmaps.borrow_mut();
        if let Some(b) = cache.get(&row.id) {
            return Some(b.clone());
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let b = unsafe { g.t.CreateBitmap(D2D_SIZE_U { width: ICON, height: ICON }, Some(pixels.as_ptr() as *const c_void), ICON * 4, &props).ok()? };
        cache.insert(row.id, b.clone());
        Some(b)
    }

    pub fn draw(&self, g: &Gfx) {
        let lists: [Vec<Row>; 3] = std::array::from_fn(|column| self.snapshot(column));
        let [line, level_colour] = g.knob_look().apps;
        let (line, level_colour) = (line.unwrap_or(LINE), level_colour.unwrap_or(LEVEL));
        // Bitmaps of sessions that are gone.
        self.bitmaps.borrow_mut().retain(|id, _| lists.iter().flatten().any(|r| r.id == *id));
        for (column, k, row) in lists.iter().enumerate().flat_map(|(column, rows)| rows.iter().enumerate().map(move |(k, row)| (column, k, row))) {
            let (dx, dy) = (COLUMN_DX[column], PITCH * k as f32 + self.view(column).1);
            if let Some(b) = self.bitmap(g, row) {
                let rc = D2D_RECT_F { left: ICON_X + dx, top: ICON_Y + dy, right: ICON_X + dx + ICON as f32, bottom: ICON_Y + dy + ICON as f32 };
                unsafe { g.t.DrawBitmap(&b, Some(&rc), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
            }
            g.text(&row.name, NAME_X + dx, ICON_Y - 1.0 + dy, NAME_W, 16.0, 11.0, 0, NAME, LEFT);

            // Level tick above the line, then the line: black with a light edge under it.
            let level = (row.peak * LEVEL_PX).round().clamp(0.0, TRACK_W);
            if level >= 1.0 && !row.mute {
                g.fill(TRACK_X + dx, LINE_Y - 3.0 + dy, level, 3.0, level_colour, 1.0);
            }
            g.fill(TRACK_X + dx, LINE_Y + dy, LINE_W, 1.0, 0x000000, 1.0);
            g.fill(TRACK_X + dx, LINE_Y + 1.0 + dy, LINE_W, g.place_line(crate::knobs::PLACE_APPS).unwrap_or(1.0), line, 1.0);

            let hx = (TRACK_X + dx + row.vol.clamp(0.0, 1.0) * TRACK_W).round();
            g.fill(hx, HANDLE.0 + dy, HANDLE.1, HANDLE.2, BG, 1.0);
            g.rr_o(hx, HANDLE.0 + dy, HANDLE.1, HANDLE.2, 0.0, 1.0, LINE, 1.0);

            // Muted: the button is filled red with a white M.
            if row.mute {
                g.rr(MUTE.0 + dx, MUTE.1 + dy, MUTE.2, MUTE.3, 3.0, MUTED, 1.0);
            } else {
                g.rr_o(MUTE.0 + dx, MUTE.1 + dy, MUTE.2, MUTE.3, 2.5, 1.0, LINE, 1.0);
            }
            g.text("M", MUTE.0 + dx, MUTE.1 + dy, MUTE.2 + 1.0, MUTE.3 + 1.0, 10.0, if row.mute { BOLD } else { 0 }, if row.mute { 0xFFFFFF } else { LINE }, CENTER);
        }
    }
}

/// Width of the level tick at full scale (measured: the original draws about 72 px per unit of peak).
const LEVEL_PX: f32 = 72.0;

// ---------------------------------------------------------------------------------------------
// Worker side: everything below runs on the worker thread (or in the command-line diagnostics).

struct Sess {
    id: u64,
    column: usize,
    inst: String,
    pid: u32,
    exe: String,
    product: String,
    name: String,
    icon: Option<Arc<Vec<u8>>>,
    vol: ISimpleAudioVolume,
    meter: Option<IAudioMeterInformation>,
    /// The level shown: the peak, falling back gradually like the original's tick.
    level: f32,
}

#[derive(Default)]
struct Worker {
    devices: Vec<Device>,
    /// Refreshes left until the playback devices are looked up again.
    keep: u32,
    /// Where each process last played.
    last: HashMap<u32, Vec<usize>>,
    choice: Option<Choice>,
    sess: Vec<Sess>,
    next_id: u64,
}

impl Worker {
    unsafe fn run(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Vol(id, v) => {
                if let Some(s) = self.sess.iter().find(|s| s.id == id) {
                    let _ = s.vol.SetMasterVolume(v, &GUID::zeroed());
                }
            }
            Cmd::Mute(id, m) => {
                if let Some(s) = self.sess.iter().find(|s| s.id == id) {
                    let _ = s.vol.SetMute(m, &GUID::zeroed());
                }
            }
        }
    }

    /// Reads the session lists of the playback devices again, keeping what is known of old sessions.
    unsafe fn refresh(&mut self) {
        if self.keep == 0 || self.devices.is_empty() {
            self.devices = devices().unwrap_or_default();
            self.keep = 10;
        }
        self.keep -= 1;
        let mut all = Vec::new();
        for (d, device) in self.devices.iter().enumerate() {
            match sessions(&device.mgr) {
                Ok(list) => all.extend(list.into_iter().map(|s| (d, s))),
                // The device went away (driver restart): look for them all again next time.
                Err(_) => self.keep = 0,
            }
        }
        let seen: Vec<Seen> = all.iter().map(|(d, s)| Seen { pid: s.pid, device: *d, active: s.active }).collect();
        let (devices, choice) = (&self.devices, &mut self.choice);
        let shown = places(&seen, &mut self.last, |pid| {
            let id = choice.get_or_insert_with(|| Choice::new()).of(pid)?;
            devices.iter().position(|d| id.contains(&d.id))
        }, devices.iter().position(|d| d.default));
        let list = all.into_iter().zip(shown).filter_map(|((_, s), at)| Some((self.devices[at?].column?, s)));
        let mut list: Vec<(usize, Found)> = list.collect();
        list.sort_by_key(|(column, _)| *column);
        let mut old = std::mem::take(&mut self.sess);
        for (column, Found { ctl, inst, pid, .. }) in list {
            let Ok(vol) = ctl.cast::<ISimpleAudioVolume>() else { continue };
            let meter = ctl.cast::<IAudioMeterInformation>().ok();
            let mut s = match old.iter().position(|o| o.inst == inst) {
                Some(i) => {
                    let mut s = old.swap_remove(i);
                    s.vol = vol;
                    s.meter = meter;
                    s.column = column;
                    s
                }
                None => {
                    let exe = exe_path(pid);
                    self.next_id += 1;
                    Sess {
                        id: self.next_id,
                        column,
                        inst,
                        pid,
                        product: product_name(&exe),
                        icon: icon_pixels(&exe).map(Arc::new),
                        exe,
                        name: String::new(),
                        vol,
                        meter,
                        level: 0.0,
                    }
                }
            };
            // Voicemeeter shows the title of the process's own window when it has one (so a browser
            // row follows the tab), otherwise the product name of the executable.
            s.name = window_titles(s.pid).into_iter().next().unwrap_or_else(|| s.product.clone());
            self.sess.push(s);
        }
    }

    unsafe fn rows(&mut self) -> Vec<Row> {
        for s in &mut self.sess {
            let peak = s.meter.as_ref().and_then(|m| m.GetPeakValue().ok()).unwrap_or(0.0);
            s.level = peak.max(s.level * 0.8);
        }
        self.sess
            .iter()
            .map(|s| Row {
                id: s.id,
                column: s.column,
                pid: s.pid,
                name: s.name.clone(),
                icon: s.icon.clone(),
                vol: s.vol.GetMasterVolume().unwrap_or(1.0),
                mute: s.vol.GetMute().map_or(false, |m| m.as_bool()),
                peak: s.level,
            })
            .collect()
    }
}

/// A playback device of Windows.
struct Device {
    /// Its identifier, in small letters.
    id: String,
    /// The virtual input behind it. `None` for all other devices.
    column: Option<usize>,
    default: bool,
    mgr: IAudioSessionManager2,
}

/// The playback devices in use. The others than the virtual inputs' only tell that an application left.
unsafe fn devices() -> Result<Vec<Device>> {
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let default = en.GetDefaultAudioEndpoint(eRender, eMultimedia).and_then(|d| d.GetId()).map(|p| take(p).to_lowercase()).unwrap_or_default();
    let col = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
    let mut out = Vec::new();
    for i in 0..col.GetCount()? {
        let dev = col.Item(i)?;
        let Ok(id) = dev.GetId().map(|p| take(p).to_lowercase()) else { continue };
        let Ok(name) = dev.OpenPropertyStore(STGM_READ).and_then(|p| p.GetValue(&PKEY_Device_FriendlyName)) else { continue };
        let name = name.to_string().to_ascii_lowercase();
        let Ok(mgr) = dev.Activate(CLSCTX_ALL, None) else { continue };
        out.push(Device { column: DEVICES.iter().position(|d| name.starts_with(d)), default: id == default, id, mgr });
    }
    Ok(out)
}

/// A session of a process on a device.
struct Seen {
    pid: u32,
    device: usize,
    active: bool,
}

/// On which device to show each session, `None`: not at all. A process is shown where it plays. While it
/// is silent it is where the user sent it in Windows, even before it has a session there; else where it
/// played last, else on the default device.
fn places(seen: &[Seen], last: &mut HashMap<u32, Vec<usize>>, mut chosen: impl FnMut(u32) -> Option<usize>, default: Option<usize>) -> Vec<Option<usize>> {
    last.retain(|pid, _| seen.iter().any(|s| s.pid == *pid));
    let mut out = vec![None; seen.len()];
    for (first, s) in seen.iter().enumerate() {
        if seen[..first].iter().any(|o| o.pid == s.pid) {
            continue;
        }
        let of = |active: bool| seen.iter().filter(move |o| o.pid == s.pid && (o.active || !active)).map(|o| o.device).collect::<Vec<_>>();
        let (on, playing) = (of(false), of(true));
        let place = if !playing.is_empty() {
            last.insert(s.pid, playing.clone());
            playing
        } else if let Some(d) = chosen(s.pid) {
            // Once the choice is taken back, it is on the default device.
            last.insert(s.pid, default.into_iter().collect());
            if !on.contains(&d) {
                // One of its old sessions stands for it until it plays there.
                out[first] = Some(d);
                continue;
            }
            vec![d]
        } else if let Some(before) = last.get(&s.pid).filter(|b| b.iter().any(|d| on.contains(d))) {
            before.clone()
        } else if let Some(d) = default.filter(|d| on.contains(d)) {
            vec![d]
        } else {
            on
        };
        for (o, out) in seen.iter().zip(&mut out) {
            if o.pid == s.pid && place.contains(&o.device) {
                *out = Some(o.device);
            }
        }
    }
    out
}

/// Reads which playback device the user gave an application in Windows' volume mixer. Windows has no
/// public interface for it; without the known one the answer is always `None`.
struct Choice(Option<IUnknown>);

impl Choice {
    /// Windows 11, and Windows 10 before it: the same methods under two identifiers.
    const IDS: [GUID; 2] = [GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324), GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258)];
    /// The place of the reading method in the interface.
    const READ: usize = 26;

    unsafe fn new() -> Choice {
        let factory = RoGetActivationFactory::<IInspectable>(&HSTRING::from("Windows.Media.Internal.AudioPolicyConfig"));
        Choice(factory.ok().and_then(|f| {
            Self::IDS.iter().find_map(|id| {
                let mut p = std::ptr::null_mut();
                (f.query(id, &mut p).is_ok() && !p.is_null()).then(|| IUnknown::from_raw(p))
            })
        }))
    }

    /// The identifier of the device, in small letters. `None` when the application follows the default.
    unsafe fn of(&self, pid: u32) -> Option<String> {
        type Read = unsafe extern "system" fn(*mut c_void, u32, i32, i32, *mut HSTRING) -> HRESULT;
        let this = self.0.as_ref()?.as_raw();
        let read: Read = std::mem::transmute(*(*(this as *const *const *const c_void)).add(Self::READ));
        let mut id = HSTRING::new();
        read(this, pid, eRender.0, eMultimedia.0, &mut id).ok().ok()?;
        (!id.is_empty()).then(|| id.to_string_lossy().to_lowercase())
    }
}

/// An application's session on a device.
struct Found {
    ctl: IAudioSessionControl2,
    inst: String,
    pid: u32,
    active: bool,
}

/// The application sessions of an endpoint in Windows' order.
unsafe fn sessions(mgr: &IAudioSessionManager2) -> Result<Vec<Found>> {
    let list = mgr.GetSessionEnumerator()?;
    let mut out = Vec::new();
    for j in 0..list.GetCount()? {
        let Ok(ctl) = list.GetSession(j).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
        // S_OK (0) = the system-sounds session, which Voicemeeter does not list.
        let Ok(state) = ctl.GetState() else { continue };
        if ctl.IsSystemSoundsSession().0 == 0 || state == AudioSessionStateExpired {
            continue;
        }
        let pid = ctl.GetProcessId().unwrap_or(0);
        if pid == 0 {
            continue;
        }
        let inst = ctl.GetSessionInstanceIdentifier().map(|p| take(p)).unwrap_or_default();
        out.push(Found { ctl, inst, pid, active: state == AudioSessionStateActive });
    }
    Ok(out)
}

unsafe fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

unsafe fn exe_path(pid: u32) -> String {
    let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(h);
    if ok {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

/// A string of the executable's version resource ("ProductName", "FileDescription").
pub unsafe fn version_string(path: &str, field: &str) -> String {
    let wpath = wide(path);
    let size = GetFileVersionInfoSizeW(PCWSTR(wpath.as_ptr()), None);
    if size == 0 {
        return String::new();
    }
    let mut data = vec![0u8; size as usize];
    if GetFileVersionInfoW(PCWSTR(wpath.as_ptr()), 0, size, data.as_mut_ptr() as *mut _).is_err() {
        return String::new();
    }
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let tr = wide("\\VarFileInfo\\Translation");
    if !VerQueryValueW(data.as_ptr() as *const _, PCWSTR(tr.as_ptr()), &mut ptr, &mut len).as_bool() || len < 4 {
        return String::new();
    }
    let (lang, cp) = (*(ptr as *const u16), *(ptr as *const u16).add(1));
    let q = wide(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}"));
    if !VerQueryValueW(data.as_ptr() as *const _, PCWSTR(q.as_ptr()), &mut ptr, &mut len).as_bool() || len == 0 {
        return String::new();
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize)).trim_end_matches('\0').trim().to_string()
}

unsafe fn product_name(exe: &str) -> String {
    for field in ["ProductName", "FileDescription"] {
        let s = version_string(exe, field);
        if !s.is_empty() {
            return s;
        }
    }
    // No version resource: the file name without ".exe".
    let file = exe.rsplit('\\').next().unwrap_or(exe);
    file.strip_suffix(".exe").unwrap_or(file).to_string()
}

struct Find {
    pid: u32,
    titles: Vec<String>,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lp: LPARAM) -> BOOL {
    // No failure may leave this callback (inside a host it would end the host): the window is skipped.
    std::panic::catch_unwind(|| enum_window(hwnd, lp)).unwrap_or(BOOL(1))
}

unsafe fn enum_window(hwnd: HWND, lp: LPARAM) -> BOOL {
    let find = &mut *(lp.0 as *mut Find);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == find.pid && IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).map_or(true, |o| o.0.is_null()) {
        let mut buf = [0u16; 256];
        let n = GetWindowTextW(hwnd, &mut buf);
        if n > 0 {
            find.titles.push(String::from_utf16_lossy(&buf[..n as usize]));
        }
    }
    BOOL(1)
}

/// Titles of the visible top-level windows of a process, topmost first.
unsafe fn window_titles(pid: u32) -> Vec<String> {
    let mut find = Find { pid, titles: Vec::new() };
    let _ = EnumWindows(Some(enum_proc), LPARAM(&mut find as *mut _ as isize));
    find.titles
}

/// The executable's own 16x16 icon as premultiplied BGRA. `None` when it has none (a service, say).
unsafe fn icon_pixels(exe: &str) -> Option<Vec<u8>> {
    let w: Vec<u16> = exe.encode_utf16().collect();
    if w.is_empty() || w.len() >= 260 {
        return None;
    }
    let mut name = [0u16; 260];
    name[..w.len()].copy_from_slice(&w);
    let mut icons = [HICON::default()];
    let n = PrivateExtractIconsW(&name, 0, ICON as i32, ICON as i32, Some(&mut icons), None, 0);
    let icon = icons[0];
    if n == 0 || n == u32::MAX || icon.is_invalid() {
        return None;
    }
    let size = ICON as usize;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: ICON as i32,
            biHeight: -(ICON as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let dc = CreateCompatibleDC(None);
    let mut bits: *mut c_void = std::ptr::null_mut();
    let mut out = None;
    if let Ok(dib) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
        if !bits.is_null() {
            let old = SelectObject(dc, dib);
            let px = std::slice::from_raw_parts_mut(bits as *mut u8, size * size * 4);
            // Drawn once on black and once on white: the difference is the coverage, and the
            // picture on black is already the premultiplied colour.
            px.fill(0);
            let _ = DrawIconEx(dc, 0, 0, icon, ICON as i32, ICON as i32, 0, None, DI_NORMAL);
            let black = px.to_vec();
            px.fill(255);
            let _ = DrawIconEx(dc, 0, 0, icon, ICON as i32, ICON as i32, 0, None, DI_NORMAL);
            let mut bgra = black;
            for i in 0..size * size {
                let diff = (0..3).map(|c| px[i * 4 + c] as i32 - bgra[i * 4 + c] as i32).max().unwrap_or(0);
                bgra[i * 4 + 3] = (255 - diff).clamp(0, 255) as u8;
            }
            SelectObject(dc, old);
            out = Some(bgra);
        }
        let _ = DeleteObject(dib);
    }
    let _ = DeleteDC(dc);
    let _ = DestroyIcon(icon);
    out
}

// ---------------------------------------------------------------------------------------------
// Command-line diagnostics.

/// Handles `--apps`, `--apps-vol <row> <0..1>` and `--apps-mute <row> <0|1>`. False when `args` is something else.
///
/// `--apps` prints the lists exactly as the window shows them, `--apps-where` every session of every device. The other two write one row's volume
/// or mute (row 1 = the top row) and leave it.
pub fn cli(args: &[String]) -> bool {
    let Some(first) = args.first() else { return false };
    if !first.starts_with("--apps") {
        return false;
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut w = Worker::default();
        w.refresh();
        if w.devices.iter().all(|d| d.column.is_none()) {
            println!("no playback device of Voicemeeter");
        }
        // Every session on every device, and the device chosen in Windows for its process.
        if first == "--apps-where" {
            let choice = Choice::new();
            for d in &w.devices {
                println!("{:?} default={} {}", d.column.map(|c| c + 1), d.default as u8, d.id);
                for s in sessions(&d.mgr).unwrap_or_default() {
                    println!("    pid={} playing={} chosen={:?} {}", s.pid, s.active as u8, choice.of(s.pid), exe_path(s.pid).rsplit('\\').next().unwrap_or(""));
                }
            }
            return true;
        }
        let row = args.get(1).and_then(|a| a.parse::<usize>().ok()).and_then(|n| w.sess.get(n.wrapping_sub(1)));
        match (first.as_str(), row, args.get(2).and_then(|a| a.parse::<f32>().ok())) {
            ("--apps-vol", Some(s), Some(v)) => {
                let _ = s.vol.SetMasterVolume(v.clamp(0.0, 1.0), &GUID::zeroed());
            }
            ("--apps-mute", Some(s), Some(v)) => {
                let _ = s.vol.SetMute(v > 0.5, &GUID::zeroed());
            }
            _ => {}
        }
        let rows = w.rows();
        for (k, (s, r)) in w.sess.iter().zip(rows).enumerate() {
            println!(
                "{} input={} pid={} vol={:.3} mute={} peak={:.4} icon={} name={:?} exe={}",
                k + 1,
                r.column + 1,
                r.pid,
                r.vol,
                r.mute as u8,
                r.peak,
                r.icon.is_some() as u8,
                r.name,
                s.exe
            );
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(list: &[(u32, usize, bool)]) -> Vec<Seen> {
        list.iter().map(|&(pid, device, active)| Seen { pid, device, active }).collect()
    }

    #[test]
    fn an_application_is_shown_where_it_plays() {
        let mut last = HashMap::new();
        // Playing on 0, then moved to 2 with the old session left behind, then silent.
        assert_eq!(places(&seen(&[(7, 0, true)]), &mut last, |_| None, None), [Some(0)]);
        assert_eq!(places(&seen(&[(7, 0, false), (7, 2, true)]), &mut last, |_| None, Some(0)), [None, Some(2)]);
        assert_eq!(places(&seen(&[(7, 0, false), (7, 2, false)]), &mut last, |_| None, Some(0)), [None, Some(2)]);
        // Sent elsewhere while silent: to a device it was on before, and to a new one.
        assert_eq!(places(&seen(&[(7, 0, false), (7, 2, false)]), &mut last, |_| Some(0), None), [Some(0), None]);
        assert_eq!(places(&seen(&[(7, 0, false), (7, 2, false)]), &mut last, |_| Some(1), Some(0)), [Some(1), None]);
        // And back to the default device.
        assert_eq!(places(&seen(&[(7, 0, false), (7, 2, false)]), &mut last, |_| None, Some(0)), [Some(0), None]);
        assert_eq!(places(&seen(&[(9, 0, false)]), &mut HashMap::new(), |_| Some(1), Some(0)), [Some(1)]);
        // Two devices at once, and another process beside it.
        assert_eq!(places(&seen(&[(7, 0, true), (7, 1, true), (8, 0, false)]), &mut last, |_| None, None), [Some(0), Some(1), Some(0)]);
    }

    #[test]
    fn the_mouse_works_on_every_list() {
        let row = |id, column| Row { id, column, pid: 1, name: String::new(), icon: None, vol: 1.0, mute: false, peak: 0.0 };
        let (tx, rx) = channel();
        let rows = Arc::new(Mutex::new(vec![row(1, 0), row(2, 1), row(3, 2), row(4, 2)]));
        let mut apps = Apps { rows, tx, drag: None, held: HashMap::new(), bitmaps: RefCell::new(HashMap::new()), place: PLACES, first: [0.0; 3] };
        // The second application of the third list: its line in the middle, then dragged to a quarter.
        let (x, y) = (TRACK_X + COLUMN_DX[2], LINE_Y + BELOW_DY + PITCH);
        assert!(apps.down(x + TRACK_W / 2.0 + 3.0, y));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Vol(4, v)) if (v - 0.5).abs() < 0.02));
        apps.moved(x + TRACK_W / 4.0 + 3.0);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Vol(4, v)) if (v - 0.25).abs() < 0.02));
        apps.up();
        // Its M button on the second list, and the first list where it always was.
        assert!(apps.down(MUTE.0 + COLUMN_DX[1] + 5.0, MUTE.1 + BELOW_DY + 5.0));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Mute(2, true))));
        assert!(apps.down(MUTE.0 + 5.0, MUTE.1 + 5.0));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Mute(1, true))));
        // The equalizer above the second list is not the list's.
        assert!(!apps.down(MUTE.0 + COLUMN_DX[1] + 5.0, MUTE.1 + 5.0));
        // Until that input alone shows its list on top.
        apps.place[1] = Place::Top;
        assert!(apps.down(MUTE.0 + COLUMN_DX[1] + 5.0, MUTE.1 + 5.0));
        assert!(!apps.down(MUTE.0 + COLUMN_DX[2] + 5.0, MUTE.1 + 5.0));
    }

    #[test]
    fn a_silent_application_nothing_is_known_of() {
        let two = [(7, 0, false), (7, 2, false)];
        assert_eq!(places(&seen(&two), &mut HashMap::new(), |_| None, Some(2)), [None, Some(2)]);
        assert_eq!(places(&seen(&two), &mut HashMap::new(), |_| None, None), [Some(0), Some(2)]);
    }
}
