//! The look the user chose for the window: a background picture and the window size.
//! Both are kept in `potatodeck.cfg` beside the exe. The picture is only a layer under the controls:
//! it never moves, hides or resizes a control.

use std::cell::{Cell, RefCell};

use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::draw::Gfx;
use crate::layout::{H, W};

/// The larger picture places (x, y, w, h), which are `Theme::panels[5..]`: the right section from the dividing
/// line, the virtual inputs, the five stereo inputs together, then each stereo input's strip.
/// The settings file's names for the lit colours.
const LIT_KEYS: [&str; 9] = ["lit_on", "lit_mute", "lit_solo", "lit_mono", "lit_bus_eq", "lit_sel", "lit_mode", "lit_mode_composite", "lit_mode_single"];
/// The place of `Theme::panels` that holds the picture of the panels' handles.
pub const HANDLES: usize = 13;
pub const SECTIONS: [(f32, f32, f32, f32); 8] = [
    (1133.0, 0.0, 512.0, 770.0),
    (798.0, 0.0, 334.0, 770.0),
    (0.0, 0.0, 798.0, 770.0),
    (0.0, 0.0, 160.0, 770.0),
    (160.0, 0.0, 160.0, 770.0),
    (320.0, 0.0, 159.0, 770.0),
    (479.0, 0.0, 160.0, 770.0),
    (639.0, 0.0, 159.0, 770.0),
];
pub const MIN_WIDTH: i32 = 820;
pub const MAX_WIDTH: i32 = 3290;

/// Of a picture in its place: x, y, size, how much background is cut away (0 = none .. 100), and the
/// background's colour (0xRRGGBB, or -1 = the colour of the picture's top left corner).
pub type FitOf = [i32; 5];
const DEFAULT_FIT: FitOf = [0, 0, 100, 0, -1];

/// A decoded picture: its size and its frames as premultiplied BGRA pixels (one frame, or all the
/// frames of a moving GIF, each a whole picture), with how long each frame stays, in milliseconds.
struct Frames {
    w: u32,
    h: u32,
    frames: Vec<Vec<u8>>,
    delays: Vec<u32>,
    total: u32,
}

impl Frames {
    /// The frame to show now.
    fn at(&self, now: u32) -> usize {
        if self.frames.len() < 2 || self.total == 0 {
            return 0;
        }
        let mut t = now % self.total;
        for (i, d) in self.delays.iter().enumerate() {
            if t < *d {
                return i;
            }
            t -= *d;
        }
        0
    }
}

/// All frames of one moving picture together may take this many bytes; frames beyond that are left out.
const FRAMES_BUDGET: usize = 384 << 20;

/// Milliseconds since the program started (wraps after 49 days, which only makes a GIF jump once).
fn now_ms() -> u32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u32
}

/// The pictures of one place.
pub struct PanelImage {
    /// The pictures added to this place; `current` is the one shown.
    pub paths: Vec<String>,
    /// For each picture: x and y offset (-100 to 100, percent of the place's width and height) and size
    /// in percent (100 = it just fills the place).
    pub fits: Vec<FitOf>,
    pub current: usize,
    /// 0 = invisible, 100 = solid.
    pub opacity: u8,
    /// One bitmap per frame of the shown picture, each made when it is first drawn.
    bitmap: RefCell<Vec<Option<ID2D1Bitmap>>>,
    /// The shown picture as decoded from its file, kept so that cutting its background anew is quick.
    pixels: RefCell<Option<Frames>>,
    failed: Cell<bool>,
    /// Width / height of the place as it was drawn last (0 = not drawn yet).
    pub shape: Cell<f32>,
}

pub struct Theme {
    /// The pictures of the places listed in panelwin::LABELS: 0..5 the INTELLIPAN panels, then the sections of SECTIONS.
    /// The last one (HANDLES) is the picture of the panels' handles.
    pub panels: [PanelImage; 14],
    image: Option<String>,
    /// The user's colour for outlines, and for text and numbers (0xRRGGBB). None = Voicemeeter's own.
    pub outlines: Option<u32>,
    pub text: Option<u32>,
    /// The user's colour for the faders (0xRRGGBB). None = not filled, outlined in green / red.
    pub fader: Option<u32>,
    /// The user's colour for the faders' outline, knob ring and "Fader Gain" caption. None = as the fill,
    /// or the deck's outline tone.
    pub fader_line: Option<u32>,
    /// The user's colours for the level meters: lit cells, and backing. None = Voicemeeter's own.
    pub meter: Option<u32>,
    pub meter_back: Option<u32>,
    /// The user's colour for the "Fader Gain" caption, and for a frame around the level meters.
    pub fader_text: Option<u32>,
    pub meter_frame: Option<u32>,
    /// The strips' meters as two plain bars in a dark frame (the user's style), not Voicemeeter's cells.
    pub meter_bars: bool,
    /// The user's colour for the handles of the panels (None = Voicemeeter's grey-blue).
    pub handle: Option<u32>,
    /// The user's colours for lit controls (see `layout::LIT`).
    pub lit: [Option<u32>; 9],
    /// The user's colours (None = Voicemeeter's own) for the separator lines, the cassette's outline and
    /// its transport buttons, and whether each of the three is shown.
    pub sep: Option<u32>,
    pub tape_edge: Option<u32>,
    pub tape_btn: Option<u32>,
    /// The fourth: the panels' handles.
    pub shown: [bool; 4],
    /// Size of the panels' handles, in percent of Voicemeeter's.
    pub handle_size: u16,
    /// The separator lines: thickness in percent (10..400) and opacity in percent.
    /// The surround panels (Front / L / R / Rear): corner squares, square frame, outer outline.
    pub surround: [bool; 3],
    /// The small arrows of the routing buttons (A1..B3).
    pub arrows: bool,
    /// The colour of the three small marks above each INTELLIPAN panel.
    pub marks: Option<u32>,
    pub sep_thick: u16,
    pub sep_opacity: u8,
    /// How fast the meters fall after a peak, in percent of the usual speed.
    pub meter_fall: u16,
    /// The header's logo, "Potato", the two web addresses and the VB-Audio name and mark are shown.
    /// The header's pieces, each shown or hidden: the VOICEMEETER logo, "Potato", the two web
    /// addresses, the loudspeakers, and the VB-AUDIO Software name.
    pub brand: [bool; 5],
    /// For the bars: the colour between the two marks (None = green), the opacity of the frame and
    /// tracks in percent (0 = no background), and the brightness of the level's colours in percent.
    pub meter_mid: Option<u32>,
    /// For the bars: the colour above the 0 dB mark (None = red).
    pub meter_top: Option<u32>,
    pub meter_opacity: u8,
    pub meter_bright: u8,
    /// Thickness of outlines and lines, in percent of Voicemeeter's.
    pub lines: u8,
    /// Brightness of the background picture in percent: under 100 darker, over 100 lighter.
    pub bright: u8,
    /// How solid the background picture is over the deck's own colour: 0 = invisible, 100 = solid.
    pub opacity: u8,
    /// Window width in pixels; the height follows from the 1645:770 shape.
    pub width: i32,
    /// The background picture as read from its file (all frames of a moving GIF). Loaded on first use.
    frames: RefCell<Option<Frames>>,
    /// One bitmap per frame for the current render target, each made when it is first drawn.
    bitmap: RefCell<Vec<Option<ID2D1Bitmap>>>,
    /// The file could not be read: do not try again on every frame.
    failed: Cell<bool>,
}

fn config_path() -> Option<std::path::PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("potatodeck.cfg"))
}

impl Theme {
    pub fn load() -> Theme {
        let mut theme = Theme { panels: std::array::from_fn(|_| PanelImage { paths: Vec::new(), fits: Vec::new(), current: 0, opacity: 100, bitmap: RefCell::new(Vec::new()), pixels: RefCell::new(None), failed: Cell::new(false), shape: Cell::new(0.0) }), lines: 100, bright: 100, opacity: 100, fader: None, fader_line: None, meter: None, meter_back: None, fader_text: None, meter_frame: None, meter_bars: false, handle: None, lit: [None; 9], sep_thick: 100, sep_opacity: 100, surround: [true; 3], arrows: true, marks: None, meter_fall: 100, sep: None, tape_edge: None, tape_btn: None, shown: [true; 4], handle_size: 100, brand: [true; 5], meter_mid: None, meter_top: None, meter_opacity: 100, meter_bright: 100, outlines: None, text: None, image: None, width: W as i32, frames: RefCell::new(None), bitmap: RefCell::new(Vec::new()), failed: Cell::new(false) };
        let text = config_path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("image", path)) if !path.trim().is_empty() => theme.image = Some(path.trim().to_string()),
                Some(("outlines", c)) => theme.outlines = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter", c)) => theme.meter = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("fader_text", c)) => theme.fader_text = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_top", c)) => theme.meter_top = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_mid", c)) => theme.meter_mid = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_opacity", c)) => theme.meter_opacity = c.trim().parse::<u8>().unwrap_or(100).min(100),
                Some(("meter_bright", c)) => theme.meter_bright = c.trim().parse::<u8>().unwrap_or(100).clamp(10, 150),
                Some(("lines_colour", c)) => theme.sep = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("tape_edge", c)) => theme.tape_edge = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("tape_buttons", c)) => theme.tape_btn = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("show_handles", c)) => theme.shown[3] = c.trim() != "no",
                Some(("lines_thick", c)) => theme.sep_thick = c.trim().parse::<u16>().unwrap_or(100).clamp(10, 400),
                Some(("meter_fall", c)) => theme.meter_fall = c.trim().parse::<u16>().unwrap_or(100).clamp(10, 400),
                Some(("lines_opacity", c)) => theme.sep_opacity = c.trim().parse::<u8>().unwrap_or(100).min(100),
                Some(("handle_size", c)) => theme.handle_size = c.trim().parse::<u16>().unwrap_or(100).clamp(10, 400),
                Some(("show_lines", c)) => theme.shown[0] = c.trim() != "no",
                Some(("show_tape_edge", c)) => theme.shown[1] = c.trim() != "no",
                Some(("show_tape_buttons", c)) => theme.shown[2] = c.trim() != "no",
                Some((key, c)) if LIT_KEYS.contains(&key) => {
                    let n = LIT_KEYS.iter().position(|k| *k == key).unwrap_or(0);
                    theme.lit[n] = u32::from_str_radix(c.trim(), 16).ok();
                }
                Some(("handle", c)) => theme.handle = u32::from_str_radix(c.trim(), 16).ok(),
                // The older setting hid or showed all of them together.
                Some(("header_names", c)) => {
                    if c.trim() == "hidden" {
                        theme.brand = [false; 5];
                    }
                }
                Some(("panel_marks", c)) => theme.marks = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("route_arrows", c)) => theme.arrows = c.trim() != "hidden",
                Some(("surround_parts", c)) => {
                    for (part, ch) in theme.surround.iter_mut().zip(c.trim().chars()) {
                        *part = ch != '0';
                    }
                }
                Some(("header_parts", c)) => {
                    for (part, ch) in theme.brand.iter_mut().zip(c.trim().chars()) {
                        *part = ch != '0';
                    }
                }
                Some(("meter_style", c)) => theme.meter_bars = c.trim() == "bars",
                Some(("meter_frame", c)) => theme.meter_frame = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("meter_back", c)) => theme.meter_back = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("fader_line", c)) => theme.fader_line = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("fader", c)) => theme.fader = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("text", c)) => theme.text = u32::from_str_radix(c.trim(), 16).ok(),
                Some(("lines", n)) => theme.lines = n.trim().parse().unwrap_or(100u8).clamp(10, 250),
                Some(("image_opacity", n)) => theme.opacity = n.trim().parse().unwrap_or(100u8).min(100),
                Some(("bright", n)) => theme.bright = n.trim().parse().unwrap_or(100u8).clamp(10, 150),
                Some(("width", w)) => theme.width = w.trim().parse().unwrap_or(W as i32).clamp(MIN_WIDTH, MAX_WIDTH),
                // panel1 ... panel5 = picture path, panel1_opacity ... = 0..100
                Some((key, value)) if key.starts_with("panel") => {
                    let rest = &key[5..];
                    let (number, what) = if let Some(n) = rest.strip_suffix("_opacity") {
                        (n, 1)
                    } else if let Some(n) = rest.strip_suffix("_current") {
                        (n, 2)
                    } else {
                        (rest, 0)
                    };
                    if let Some(panel) = number.parse::<usize>().ok().filter(|n| (1..=theme.panels.len()).contains(n)).map(|n| &mut theme.panels[n - 1]) {
                        match what {
                            1 => panel.opacity = value.trim().parse().unwrap_or(100u8).min(100),
                            2 => panel.current = value.trim().parse().unwrap_or(0),
                            // Several pictures are separated by | (which no Windows path contains).
                            // After a picture's path may follow *x*y*size*cut*colour.
                            _ => {
                                panel.paths.clear();
                                panel.fits.clear();
                                for entry in value.split('|').map(str::trim).filter(|s| !s.is_empty()) {
                                    let mut parts = entry.split('*');
                                    panel.paths.push(parts.next().unwrap_or("").trim().to_string());
                                    let mut fit = DEFAULT_FIT;
                                    for (slot, part) in fit.iter_mut().zip(parts) {
                                        *slot = part.trim().parse().unwrap_or(*slot);
                                    }
                                    fit[0] = fit[0].clamp(-100, 100);
                                    fit[1] = fit[1].clamp(-100, 100);
                                    fit[2] = fit[2].clamp(10, 400);
                                    fit[3] = fit[3].clamp(0, 100);
                                    fit[4] = fit[4].clamp(-1, 0xFF_FFFF);
                                    panel.fits.push(fit);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for panel in &mut theme.panels {
            if panel.current >= panel.paths.len() {
                panel.current = 0;
            }
        }
        theme
    }

    pub fn save(&self) {
        if let Some(path) = config_path() {
            let hex = |c: Option<u32>| c.map(|c| format!("{c:06X}")).unwrap_or_default();
            let mut text = format!("width={}\nimage={}\noutlines={}\ntext={}\nlines={}\nbright={}\nimage_opacity={}\nfader={}\nfader_line={}\nmeter={}\nmeter_back={}\nfader_text={}\nmeter_frame={}\nmeter_style={}\nmeter_mid={}\nmeter_opacity={}\nmeter_bright={}\nmeter_top={}\nheader_names={}\nhandle={}\nlines_colour={}\ntape_edge={}\ntape_buttons={}\nshow_lines={}\nshow_tape_edge={}\nshow_tape_buttons={}\nshow_handles={}\nhandle_size={}\n", self.width, self.image.as_deref().unwrap_or(""), hex(self.outlines), hex(self.text), self.lines, self.bright, self.opacity, hex(self.fader), hex(self.fader_line), hex(self.meter), hex(self.meter_back), hex(self.fader_text), hex(self.meter_frame), if self.meter_bars { "bars" } else { "cells" }, hex(self.meter_mid), self.meter_opacity, self.meter_bright, hex(self.meter_top), if self.brand.iter().any(|b| *b) { "shown" } else { "hidden" }, hex(self.handle), hex(self.sep), hex(self.tape_edge), hex(self.tape_btn), if self.shown[0] { "yes" } else { "no" }, if self.shown[1] { "yes" } else { "no" }, if self.shown[2] { "yes" } else { "no" }, if self.shown[3] { "yes" } else { "no" }, self.handle_size);
            text += &format!("header_parts={}\n", self.brand.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>());
            text += &format!("surround_parts={}\n", self.surround.iter().map(|b| if *b { '1' } else { '0' }).collect::<String>());
            text += &format!("panel_marks={}\n", hex(self.marks));
            text += &format!("route_arrows={}\n", if self.arrows { "shown" } else { "hidden" });
            text += &format!("meter_fall={}\n", self.meter_fall);
            text += &format!("lines_thick={}\nlines_opacity={}\n", self.sep_thick, self.sep_opacity);
            for (key, colour) in LIT_KEYS.iter().zip(self.lit) {
                text += &format!("{key}={}\n", hex(colour));
            }
            for (i, panel) in self.panels.iter().enumerate() {
                let n = i + 1;
                let pictures: Vec<String> = panel.paths.iter().zip(&panel.fits).map(|(p, f)| format!("{p}*{}*{}*{}*{}*{}", f[0], f[1], f[2], f[3], f[4])).collect();
                text += &format!("panel{n}={}\npanel{n}_opacity={}\npanel{n}_current={}\n", pictures.join("|"), panel.opacity, panel.current);
            }
            let _ = std::fs::write(path, text);
        }
    }

    pub fn height(&self) -> i32 {
        height_for(self.width)
    }

    /// A background picture is set (whether or not its file can be read).
    pub fn has_image(&self) -> bool {
        self.image.is_some()
    }

    /// The background picture's file.
    pub fn image(&self) -> Option<&String> {
        self.image.as_ref()
    }

    pub fn set_image(&mut self, path: Option<String>) {
        self.image = path;
        *self.frames.borrow_mut() = None;
        self.new_target();
        self.save();
    }

    /// The render target was recreated, or the picture changed: decode again on the next frame.
    pub fn new_target(&self) {
        self.bitmap.borrow_mut().clear();
        self.failed.set(false);
        for panel in &self.panels {
            panel.bitmap.borrow_mut().clear();
            panel.failed.set(false);
        }
    }

    fn changed(&mut self, i: usize) {
        let panel = &mut self.panels[i];
        panel.bitmap.borrow_mut().clear();
        *panel.pixels.borrow_mut() = None;
        panel.failed.set(false);
        self.save();
    }

    /// Adds a picture to place `i` and shows it.
    pub fn add_picture(&mut self, i: usize, path: String) {
        let panel = &mut self.panels[i];
        match panel.paths.iter().position(|p| *p == path) {
            Some(at) => panel.current = at,
            None => {
                panel.paths.push(path);
                panel.fits.push(DEFAULT_FIT);
                panel.current = panel.paths.len() - 1;
            }
        }
        self.changed(i);
    }

    /// Takes the picture shown in place `i` off its list; the one before it is shown then.
    pub fn remove_picture(&mut self, i: usize) {
        let panel = &mut self.panels[i];
        if panel.current < panel.paths.len() {
            panel.paths.remove(panel.current);
            panel.fits.remove(panel.current);
            panel.current = panel.current.saturating_sub(1);
        }
        self.changed(i);
    }

    /// An INTELLIPAN panel (place 0..4) with two or more pictures shows one per view: picture 1 with the
    /// 3D panel (view 0), 2 with the colour panel, 3 with the FX panel; a view with no picture of its own
    /// shows the first. A single picture stays with every view. True when the picture shown changed.
    pub fn show_view(&mut self, i: usize, view: usize) -> bool {
        let panel = &mut self.panels[i];
        let n = panel.paths.len();
        let target = if view < n { view } else { 0 };
        if n < 2 || panel.current == target {
            return false;
        }
        panel.current = target;
        self.changed(i);
        true
    }

    /// The view that shows the picture now selected in panel place `i`, when its pictures go by view.
    pub fn view_of(&self, i: usize) -> Option<usize> {
        let panel = &self.panels[i];
        (i < 5 && panel.paths.len() >= 2 && panel.current < 3).then_some(panel.current)
    }

    /// Shows the next (`forward`) or previous picture of place `i`, going round at the ends.
    pub fn step_picture(&mut self, i: usize, forward: bool) {
        let panel = &mut self.panels[i];
        let n = panel.paths.len();
        if n > 1 {
            panel.current = if forward { (panel.current + 1) % n } else { (panel.current + n - 1) % n };
            self.changed(i);
        }
    }

    /// Position and size of the picture shown in place `i`.
    pub fn fit(&self, i: usize) -> FitOf {
        let panel = &self.panels[i];
        panel.fits.get(panel.current).copied().unwrap_or(DEFAULT_FIT)
    }

    /// Sets x (0), y (1), size (2), background cut (3) or background colour (4) of the picture shown in
    /// place `i`; `None` puts position and size back.
    pub fn set_fit(&mut self, i: usize, which: Option<usize>, value: i32) {
        let panel = &mut self.panels[i];
        let current = panel.current;
        if let Some(fit) = panel.fits.get_mut(current) {
            match which {
                Some(k) if k < 2 => fit[k] = value.clamp(-100, 100),
                Some(2) => fit[2] = value.clamp(10, 400),
                Some(3) => fit[3] = value.clamp(0, 100),
                Some(_) => fit[4] = value.clamp(-1, 0xFF_FFFF),
                None => fit[..3].copy_from_slice(&DEFAULT_FIT[..3]),
            }
            // The background cut is part of the bitmap: make it anew.
            if matches!(which, Some(3) | Some(4)) {
                panel.bitmap.borrow_mut().clear();
                panel.failed.set(false);
            }
            self.save();
        }
    }

    /// What the Panel Images window shows for place `i`: "2/3  name.jpg".
    pub fn caption(&self, i: usize) -> String {
        let panel = &self.panels[i];
        match panel.paths.get(panel.current) {
            Some(path) => {
                let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.clone());
                match self.view_of(i) {
                    Some(view) => format!("{}/{}  {}:  {name}", panel.current + 1, panel.paths.len(), ["Position (3D Panel)", "Voice (Color Panel)", "Modulation (Fx Panel)"][view]),
                    None => format!("{}/{}  {name}", panel.current + 1, panel.paths.len()),
                }
            }
            None => "(no picture)".to_string(),
        }
    }

    /// Draws panel `i`'s picture into the rectangle (with corners rounded by `round`), cut off at its
    /// edges. False when it has none.
    /// The handles of the panels have a picture to show.
    pub fn handle_pictured(&self) -> bool {
        let panel = &self.panels[HANDLES];
        !panel.paths.is_empty() && !panel.failed.get()
    }

    /// The handles' picture at one handle: centre and half size of the handle as Voicemeeter draws it.
    /// Its "Size" makes the whole handle larger or smaller.
    pub fn draw_handle(&self, g: &Gfx, cx: f32, cy: f32, half: f32) {
        // Rounded like the square it stands for (a quarter of its side).
        self.draw_place(g, HANDLES, cx - half, cy - half, half * 2.0, half * 2.0, half * 0.5, true);
    }

    pub fn draw_panel(&self, g: &Gfx, i: usize, x: f32, y: f32, w: f32, h: f32, round: f32) -> bool {
        self.draw_place(g, i, x, y, w, h, round, false)
    }

    /// `grow`: the picture's size setting resizes the place itself about its centre (the handles).
    #[allow(clippy::too_many_arguments)]
    fn draw_place(&self, g: &Gfx, i: usize, x: f32, y: f32, w: f32, h: f32, round: f32, grow: bool) -> bool {
        let panel = &self.panels[i];
        if w >= 1.0 && h >= 1.0 {
            panel.shape.set(w / h);
        }
        let Some(path) = panel.paths.get(panel.current) else { return false };
        if panel.failed.get() {
            return false;
        }
        let fit = panel.fits.get(panel.current).copied().unwrap_or(DEFAULT_FIT);
        let (x, y, w, h, fit, round) = if grow {
            let s = fit[2] as f32 / 100.0;
            (x + w / 2.0 - w * s / 2.0, y + h / 2.0 - h * s / 2.0, w * s, h * s, [0, 0, 100, fit[3], fit[4]], round * s)
        } else {
            (x, y, w, h, fit, round)
        };
        unsafe {
            if panel.pixels.borrow().is_none() {
                match decode_frames(path) {
                    Ok(frames) => *panel.pixels.borrow_mut() = Some(frames),
                    Err(_) => {
                        panel.failed.set(true);
                        return false;
                    }
                }
            }
            let frames = panel.pixels.borrow();
            let Some(frames) = frames.as_ref() else { return false };
            let shown = frames.at(now_ms());
            let mut bitmaps = panel.bitmap.borrow_mut();
            if bitmaps.len() != frames.frames.len() {
                bitmaps.clear();
                bitmaps.resize(frames.frames.len(), None);
            }
            if bitmaps[shown].is_none() {
                match Self::frame_bitmap(g, frames, shown, fit[3], fit[4]) {
                    Ok(bitmap) => bitmaps[shown] = Some(bitmap),
                    Err(_) => {
                        panel.failed.set(true);
                        return false;
                    }
                }
            }
            let Some(bitmap) = bitmaps[shown].as_ref() else { return false };
            let size = bitmap.GetSize();
            if size.width < 1.0 || size.height < 1.0 {
                return false;
            }
            // At 100% the picture just fills the place; it is moved and resized from there, and whatever
            // falls outside the place is cut off.
            let k = (w / size.width).max(h / size.height) * fit[2] as f32 / 100.0;
            let (dw, dh) = (size.width * k, size.height * k);
            let (cx, cy) = (x + w / 2.0 + w * fit[0] as f32 / 100.0, y + h / 2.0 + h * fit[1] as f32 / 100.0);
            let dest = D2D_RECT_F { left: cx - dw / 2.0, top: cy - dh / 2.0, right: cx + dw / 2.0, bottom: cy + dh / 2.0 };
            let rounded = round > 0.0 && g.clip_round(x, y, w, h, round);
            if !rounded {
                g.clip(x, y, w, h);
            }
            g.t.DrawBitmap(bitmap, Some(&dest), panel.opacity as f32 / 100.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            if rounded {
                g.unclip_round();
            } else {
                g.unclip();
            }
        }
        true
    }

    /// One frame of the picture as a bitmap, with `cut` percent of its background (colour `key`) made see-through.
    unsafe fn frame_bitmap(g: &Gfx, frames: &Frames, shown: usize, cut: i32, key: i32) -> Result<ID2D1Bitmap> {
        let (w, h) = (&frames.w, &frames.h);
        let Some(source) = frames.frames.get(shown) else { return Err(windows::core::Error::empty()) };
        let cut_copy;
        let pixels: &[u8] = if cut > 0 {
            let mut copy = source.clone();
            cut_background(&mut copy, *w as usize, *h as usize, cut, key);
            cut_copy = copy;
            &cut_copy
        } else {
            source
        };
        let props = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
        g.t.CreateBitmap(D2D_SIZE_U { width: *w, height: *h }, Some(pixels.as_ptr() as *const core::ffi::c_void), *w * 4, &props)
    }

    /// Draws the picture over the whole window, cropped (not stretched) to the window's shape.
    /// False when there is no picture, so the caller paints the plain background.
    pub fn draw(&self, g: &Gfx) -> bool {
        let Some(path) = &self.image else { return false };
        if self.failed.get() {
            return false;
        }
        unsafe {
            if self.frames.borrow().is_none() {
                match decode_frames(path) {
                    Ok(frames) => *self.frames.borrow_mut() = Some(frames),
                    Err(_) => {
                        self.failed.set(true);
                        return false;
                    }
                }
            }
            let frames = self.frames.borrow();
            let Some(frames) = frames.as_ref() else { return false };
            // A moving GIF shows the frame whose time it is.
            let shown = frames.at(now_ms());
            let mut bitmaps = self.bitmap.borrow_mut();
            if bitmaps.len() != frames.frames.len() {
                bitmaps.clear();
                bitmaps.resize(frames.frames.len(), None);
            }
            if bitmaps[shown].is_none() {
                match Self::frame_bitmap(g, frames, shown, 0, -1) {
                    Ok(bitmap) => bitmaps[shown] = Some(bitmap),
                    Err(_) => {
                        self.failed.set(true);
                        return false;
                    }
                }
            }
            let Some(bitmap) = bitmaps[shown].as_ref() else { return false };
            let size = bitmap.GetSize();
            if size.width < 1.0 || size.height < 1.0 {
                return false;
            }
            // The largest centred part of the picture that has the window's shape.
            let (mut sw, mut sh) = (size.width, size.width * H / W);
            if sh > size.height {
                sh = size.height;
                sw = size.height * W / H;
            }
            let (sx, sy) = ((size.width - sw) / 2.0, (size.height - sh) / 2.0);
            let source = D2D_RECT_F { left: sx, top: sy, right: sx + sw, bottom: sy + sh };
            let dest = D2D_RECT_F { left: 0.0, top: 0.0, right: W, bottom: H };
            g.t.DrawBitmap(bitmap, Some(&dest), self.opacity as f32 / 100.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&source));
        }
        // Brightness: a black or a white layer over the picture, under everything else.
        if self.bright != 100 {
            let was = g.see_through(false);
            // As strong as the picture is solid, so a faint picture is not buried under the layer.
            let solid = self.opacity as f32 / 100.0;
            if self.bright < 100 {
                g.fill(0.0, 0.0, W, H, 0x000000, (100 - self.bright) as f32 / 100.0 * solid);
            } else {
                g.fill(0.0, 0.0, W, H, 0xFFFFFF, (self.bright - 100) as f32 / 100.0 * solid);
            }
            g.see_through(was);
        }
        true
    }
}

/// Makes the picture's background see-through: every area of the background colour that reaches the
/// picture's edge. The same colour inside the subject stays, as it is not connected to the edge.
/// `cut` (1..100) is how far a colour may be from the background's to count as background.
fn cut_background(px: &mut [u8], w: usize, h: usize, cut: i32, key: i32) {
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return;
    }
    // Colour of a pixel without its alpha: (b, g, r), or None when it is fully see-through already.
    let colour = |px: &[u8], i: usize| -> Option<[i32; 3]> {
        let a = px[i * 4 + 3] as i32;
        if a == 0 {
            return None;
        }
        Some([px[i * 4] as i32 * 255 / a, px[i * 4 + 1] as i32 * 255 / a, px[i * 4 + 2] as i32 * 255 / a])
    };
    let key = if key >= 0 {
        [key & 0xFF, key >> 8 & 0xFF, key >> 16 & 0xFF]
    } else {
        match colour(px, 0) {
            Some(c) => c,
            None => return,
        }
    };
    let limit = cut * 160 / 100;
    const SOFT: i32 = 24;
    let away = |px: &[u8], i: usize| -> i32 {
        match colour(px, i) {
            Some(c) => (c[0] - key[0]).abs().max((c[1] - key[1]).abs()).max((c[2] - key[2]).abs()),
            None => 0,
        }
    };
    let mut seen = vec![false; w * h];
    let mut todo: Vec<usize> = Vec::new();
    let start = |i: usize, seen: &mut Vec<bool>, todo: &mut Vec<usize>, px: &[u8]| {
        if !seen[i] && away(px, i) <= limit {
            seen[i] = true;
            todo.push(i);
        }
    };
    for x in 0..w {
        start(x, &mut seen, &mut todo, px);
        start((h - 1) * w + x, &mut seen, &mut todo, px);
    }
    for y in 0..h {
        start(y * w, &mut seen, &mut todo, px);
        start(y * w + w - 1, &mut seen, &mut todo, px);
    }
    while let Some(i) = todo.pop() {
        px[i * 4..i * 4 + 4].fill(0);
        let (x, y) = (i % w, i / w);
        let around = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)];
        for n in around.into_iter().flatten() {
            if seen[n] {
                continue;
            }
            seen[n] = true;
            let d = away(px, n);
            if d <= limit {
                todo.push(n);
            } else if d < limit + SOFT {
                // The rim of the subject fades out instead of ending in a hard step.
                let keep = d - limit;
                for c in &mut px[n * 4..n * 4 + 4] {
                    *c = (*c as i32 * keep / SOFT) as u8;
                }
            }
        }
    }
}

/// Frame `i` of the file as premultiplied BGRA pixels: width, height, pixels.
unsafe fn wic_frame(wic: &IWICImagingFactory, decoder: &windows::Win32::Graphics::Imaging::IWICBitmapDecoder, i: u32) -> Result<(u32, u32, Vec<u8>)> {
    let frame = decoder.GetFrame(i)?;
    let converter = wic.CreateFormatConverter()?;
    converter.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)?;
    let (mut w, mut h) = (0u32, 0u32);
    converter.GetSize(&mut w, &mut h)?;
    if w == 0 || h == 0 || w as u64 * h as u64 * 4 > FRAMES_BUDGET as u64 {
        return Err(windows::core::Error::empty());
    }
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
    Ok((w, h, pixels))
}

/// Reads the picture; of a moving GIF, all its frames, each put together to a whole picture.
unsafe fn decode_frames(path: &str) -> Result<Frames> {
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let decoder = wic.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
    let count = decoder.GetFrameCount().unwrap_or(1) as usize;
    let gif = if count > 1 { std::fs::read(path).ok().and_then(|bytes| gif_layout(&bytes)) } else { None };
    let Some((w, h, parts)) = gif.filter(|(w, h, parts)| *w > 0 && *h > 0 && parts.len() == count) else {
        let (w, h, pixels) = wic_frame(&wic, &decoder, 0)?;
        return Ok(Frames { w, h, frames: vec![pixels], delays: vec![0], total: 0 });
    };
    let (cw, ch) = (w as usize, h as usize);
    let size = cw * ch * 4;
    if size > FRAMES_BUDGET {
        return Err(windows::core::Error::empty());
    }
    let mut canvas = vec![0u8; size];
    let mut out = Frames { w: w as u32, h: h as u32, frames: Vec::new(), delays: Vec::new(), total: 0 };
    for (i, part) in parts.iter().enumerate() {
        if (out.frames.len() + 1) * size > FRAMES_BUDGET {
            break;
        }
        let (fw, fh, pixels) = wic_frame(&wic, &decoder, i as u32)?;
        let before = (part.dispose == 3).then(|| canvas.clone());
        // The frame's own part of the picture, clipped to the picture.
        let (left, top) = (part.left as usize, part.top as usize);
        let (pw, ph) = ((fw as usize).min(cw.saturating_sub(left)), (fh as usize).min(ch.saturating_sub(top)));
        for y in 0..ph {
            for x in 0..pw {
                let s = (y * fw as usize + x) * 4;
                if pixels[s + 3] != 0 {
                    let d = ((top + y) * cw + left + x) * 4;
                    canvas[d..d + 4].copy_from_slice(&pixels[s..s + 4]);
                }
            }
        }
        out.frames.push(canvas.clone());
        out.delays.push(part.delay);
        out.total = out.total.saturating_add(part.delay);
        match part.dispose {
            // Back to the background: that part becomes see-through again.
            2 => {
                for y in 0..ph {
                    let d = ((top + y) * cw + left) * 4;
                    canvas[d..d + pw * 4].fill(0);
                }
            }
            3 => {
                if let Some(before) = before {
                    canvas = before;
                }
            }
            _ => {}
        }
    }
    if out.frames.is_empty() {
        return Err(windows::core::Error::empty());
    }
    Ok(out)
}

/// Where a frame of a GIF sits in the whole picture, how long it stays (ms) and what happens to it after.
struct GifPart {
    left: u16,
    top: u16,
    delay: u32,
    dispose: u8,
}

/// Reads a GIF file's size and the layout of its frames (not the pixels). None when it is not a GIF.
fn gif_layout(b: &[u8]) -> Option<(u16, u16, Vec<GifPart>)> {
    if b.len() < 13 || (&b[..6] != b"GIF89a" && &b[..6] != b"GIF87a") {
        return None;
    }
    let u16_at = |i: usize| -> Option<u16> { Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])) };
    let table = |packed: u8| -> usize { if packed & 0x80 != 0 { 3 << ((packed & 7) + 1) } else { 0 } };
    // Skips data sub-blocks; gives the position after their end mark.
    let skip = |mut at: usize| -> Option<usize> {
        loop {
            let n = *b.get(at)? as usize;
            at += 1 + n;
            if n == 0 {
                return Some(at);
            }
        }
    };
    let (w, h) = (u16_at(6)?, u16_at(8)?);
    let mut at = 13 + table(b[10]);
    let mut parts = Vec::new();
    let (mut delay, mut dispose) = (0u32, 0u8);
    loop {
        match *b.get(at)? {
            0x21 => {
                if *b.get(at + 1)? == 0xF9 && *b.get(at + 2)? == 4 {
                    dispose = (*b.get(at + 3)? >> 2) & 7;
                    delay = u16_at(at + 4)? as u32 * 10;
                }
                at = skip(at + 2)?;
            }
            0x2C => {
                // Very short times are shown as a tenth of a second, as browsers do.
                parts.push(GifPart { left: u16_at(at + 1)?, top: u16_at(at + 3)?, delay: if delay < 20 { 100 } else { delay }, dispose });
                at = skip(at + 10 + table(*b.get(at + 9)?) + 1)?;
                delay = 0;
                dispose = 0;
            }
            0x3B => break,
            _ => return None,
        }
    }
    Some((w, h, parts))
}

pub fn height_for(width: i32) -> i32 {
    (width as f32 * H / W).round() as i32
}
