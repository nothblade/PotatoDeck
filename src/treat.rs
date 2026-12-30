//! What the user has done to one picture in one place: the colours removed from it, its filter and the
//! rest. `Treat` holds the numbers, `make` is the one function that applies them to pixels. The file itself
//! is never changed.
//!
//! Where a picture keeps its `Treat`: a free picture in `Layer::treat`; every other one among the numbers of
//! its `theme::FitOf` (`theme::treat_of` reads it, `theme::slot_of` names the place of each number).

use windows::core::Result;

use crate::theme::{copy_of, zeroed};

/// The numbers of a `Treat`. How much of colour 1 is removed (0 = nothing), and that colour (0xRRGGBB, or
/// -1 = the colour of the picture's top left corner); then the same for colour 2, where -1 is the most common
/// colour of the picture's edge that colour 1 does not take.
pub const CUT1: usize = 0;
pub const KEY1: usize = 1;
pub const CUT2: usize = 2;
pub const KEY2: usize = 3;
/// 0 = the colours go where they reach the picture's edge, 1 = everywhere.
pub const EVERYWHERE: usize = 4;
/// Which of `FILTERS`, how strong, and the colour of the last one.
pub const FILTER: usize = 5;
pub const STRENGTH: usize = 6;
pub const TINT: usize = 7;
pub const CONTRAST: usize = 8;
pub const SATURATION: usize = 9;
pub const BLUR: usize = 10;
/// Only the way it is drawn, not its pixels (see turn.rs): degrees clockwise, and 1 = flipped left to right,
/// top to bottom.
pub const TURN: usize = 11;
pub const MIRROR: usize = 12;
pub const UPEND: usize = 13;
pub const COUNT: usize = 14;

pub const FILTERS: [&str; 7] = ["None", "Black & White", "Sepia", "Invert", "Warm", "Cool", "Tint"];
pub const TINTED: i32 = 6;
/// How much of a colour is removed when it is chosen while nothing of it is.
pub const CUT_NEW: i32 = 20;

/// The lowest, the highest and the usual value of each.
const RANGES: [(i32, i32, i32); COUNT] = [
    (0, 100, 0),
    (-1, 0xFF_FFFF, -1),
    (0, 100, 0),
    (-1, 0xFF_FFFF, -1),
    (0, 1, 0),
    (0, FILTERS.len() as i32 - 1, 0),
    (0, 100, 100),
    (0, 0xFF_FFFF, 0x41C8A0),
    (-100, 100, 0),
    (-100, 100, 0),
    (0, 100, 0),
    (-180, 180, 0),
    (0, 1, 0),
    (0, 1, 0),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Treat([i32; COUNT]);

impl Default for Treat {
    fn default() -> Treat {
        Treat(std::array::from_fn(usual))
    }
}

/// Number `k` kept in its limits, and its usual value.
pub const fn within(k: usize, value: i32) -> i32 {
    let (low, high, _) = RANGES[k];
    if value < low {
        low
    } else if value > high {
        high
    } else {
        value
    }
}

pub const fn usual(k: usize) -> i32 {
    RANGES[k].2
}

impl Treat {
    pub fn get(&self, k: usize) -> i32 {
        self.0[k]
    }

    pub fn set(&mut self, k: usize, value: i32) {
        self.0[k] = within(k, value);
    }

    /// The same, set by the user: a colour is chosen to see it at work, so what it is for is switched on.
    /// (A strength below 0: none of the colour is removed, and it is the automatic one again.)
    pub fn choose(&mut self, k: usize, value: i32) {
        self.set(k, value);
        match k {
            KEY1 | KEY2 if self.0[k - 1] == 0 => self.0[k - 1] = CUT_NEW,
            CUT1 | CUT2 if value < 0 => self.0[k + 1] = usual(k + 1),
            TINT => self.0[FILTER] = TINTED,
            _ => {}
        }
    }

    /// Only what changes pixels: the numbers that do nothing now are the usual ones.
    pub fn working(mut self) -> Treat {
        for (cut, key) in [(CUT1, KEY1), (CUT2, KEY2)] {
            if self.0[cut] == 0 {
                self.0[key] = usual(key);
            }
        }
        if self.0[CUT1] == 0 && self.0[CUT2] == 0 {
            self.0[EVERYWHERE] = usual(EVERYWHERE);
        }
        if self.0[FILTER] == 0 || self.0[STRENGTH] == 0 {
            (self.0[FILTER], self.0[STRENGTH]) = (usual(FILTER), usual(STRENGTH));
        }
        if self.0[FILTER] != TINTED {
            self.0[TINT] = usual(TINT);
        }
        for k in [TURN, MIRROR, UPEND] {
            self.0[k] = usual(k);
        }
        self
    }

    /// No filter, and contrast, saturation and blur as usual. The tint's colour stays.
    pub fn plain_tone(&mut self) {
        for k in [FILTER, STRENGTH, CONTRAST, SATURATION, BLUR] {
            self.0[k] = usual(k);
        }
    }
}

/// How the pixels of a bitmap are made from a picture's.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Recipe {
    /// Only the numbers at work (see `Treat::working`).
    pub treat: Treat,
    /// How often width and height are halved first, and how many times smaller the picture is made once the
    /// colours are out of it.
    pub halved: u8,
    pub less: u32,
    /// Brightness in percent.
    pub bright: i32,
}

impl Recipe {
    /// Takes next to no time: the pixels stay as they are, or are only made fewer.
    pub fn quick(&self) -> bool {
        self.treat == Treat::default()
    }
}

/// The premultiplied BGRA pixels of a picture made after the recipe, with their width and height. No pixels:
/// the picture's own are right as they are. An error when there is no memory.
pub fn make(source: &[u8], w: u32, h: u32, recipe: &Recipe) -> Result<(u32, u32, Option<Vec<u8>>)> {
    let treat = &recipe.treat;
    let (mut w, mut h) = (w as usize, h as usize);
    let mut own: Option<Vec<u8>> = None;
    for _ in 0..recipe.halved {
        own = Some(half(own.as_deref().unwrap_or(source), w, h)?);
        (w, h) = (w / 2, h / 2);
    }
    if treat.get(CUT1) > 0 || treat.get(CUT2) > 0 {
        let mut px = own.map_or_else(|| copy_of(source), Ok)?;
        cut_colours(&mut px, w, h, treat);
        own = Some(px);
    }
    if recipe.less > 1 {
        let n = recipe.less as usize;
        own = Some(shrink(own.as_deref().unwrap_or(source), w, h, n)?);
        (w, h) = (w / n, h / n);
    }
    if let Some(mix) = colours_of(treat) {
        let mut px = own.map_or_else(|| copy_of(source), Ok)?;
        recolour(&mut px, &mix);
        own = Some(px);
    }
    if treat.get(BLUR) > 0 {
        // As a part of the picture's size, so that it looks the same in every resolution.
        let mut reach = w.max(h) as f32 * 0.03 * treat.get(BLUR) as f32 / 100.0;
        let mut px = own.map_or_else(|| copy_of(source), Ok)?;
        // A strong blur leaves nothing that needs all the pixels.
        while reach >= 4.0 && w > 16 && h > 16 {
            px = half(&px, w, h)?;
            (w, h, reach) = (w / 2, h / 2, reach / 2.0);
        }
        blur(&mut px, w, h, reach)?;
        own = Some(px);
    }
    if recipe.bright != 100 {
        let mut px = own.map_or_else(|| copy_of(source), Ok)?;
        brighten(&mut px, recipe.bright);
        own = Some(px);
    }
    Ok((w as u32, h as u32, own))
}

/// So many frames of a moving picture at most are looked at for its second colour.
const LOOKED_AT: usize = 12;

/// The recipe for all frames of a moving picture: an automatic colour 2 is one and the same in them all. Found anew
/// in each, it would be the subject's own colour whenever that covers much of the edge. (Colour 1 is looked up in
/// each frame, as it always was.)
pub fn settled(frames: &[Vec<u8>], w: u32, h: u32, recipe: &Recipe) -> Result<Recipe> {
    let mut out = *recipe;
    if frames.len() < 2 || recipe.treat.get(CUT2) == 0 || recipe.treat.get(KEY2) >= 0 {
        return Ok(out);
    }
    out.treat.set(CUT2, 0);
    let mut found = Edge::new();
    let looked = frames.len().min(LOOKED_AT);
    for k in 0..looked {
        let source = &frames[k * frames.len() / looked];
        let (mut w, mut h) = (w as usize, h as usize);
        let mut own: Option<Vec<u8>> = None;
        for _ in 0..recipe.halved {
            own = Some(half(own.as_deref().unwrap_or(source), w, h)?);
            (w, h) = (w / 2, h / 2);
        }
        let px = own.as_deref().unwrap_or(source);
        if w == 0 || h == 0 || px.len() < w * h * 4 {
            return Ok(out);
        }
        for (step, (count, sum)) in edge_colours(px, w, h, first_colour(px, &recipe.treat)) {
            let (counts, all, sums) = found.entry(step).or_default();
            counts[k] = count;
            *all += count;
            (0..3).for_each(|k| sums[k] += sum[k]);
        }
    }
    // What is there in most of them is the background, however much a subject covers in some: the middle one counts.
    let middle = |counts: &[i32; LOOKED_AT]| {
        let mut counts = *counts;
        counts[..looked].sort_unstable();
        counts[(looked - 1) / 2]
    };
    if let Some((_, (_, count, sum))) = found.into_iter().max_by_key(|(step, (counts, count, _))| (middle(counts), *count, *step)) {
        let [b, g, r] = sum.map(|v| v / count);
        // Hardly any of it: the background is of one colour.
        if count as usize * 50 >= 2 * ((w as usize + h as usize) >> recipe.halved) * looked {
            out.treat.set(CUT2, recipe.treat.get(CUT2));
            out.treat.set(KEY2, r << 16 | g << 8 | b);
        }
    }
    Ok(out)
}

/// The colour of a pixel without its alpha (b, g, r), or None when it is fully see-through.
fn colour(p: &[u8]) -> Option<[i32; 3]> {
    match p[3] {
        0 => None,
        255 => Some([p[0] as i32, p[1] as i32, p[2] as i32]),
        a => Some([p[0], p[1], p[2]].map(|c| c as i32 * 255 / a as i32)),
    }
}

fn apart(a: [i32; 3], b: [i32; 3]) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs())
}

/// How far a colour may be from the one that is removed, for a strength of 1..100.
fn limit_of(cut: i32) -> i32 {
    cut * 160 / 100
}

/// Colours this much beyond the limit fade out: the rim of the subject does not end in a hard step.
const SOFT: i32 = 24;

/// A colour that the user has set (b, g, r). None: the automatic one.
fn given(treat: &Treat, k: usize) -> Option<[i32; 3]> {
    Some(treat.get(k)).filter(|c| *c >= 0).map(|c| [c & 0xFF, c >> 8 & 0xFF, c >> 16 & 0xFF])
}

/// Colour 1 of these pixels, and how far from it another may be. None: it is not removed.
fn first_colour(px: &[u8], treat: &Treat) -> Option<([i32; 3], i32)> {
    let cut = treat.get(CUT1);
    (cut > 0).then(|| given(treat, KEY1).or_else(|| colour(px))).flatten().map(|key| (key, limit_of(cut)))
}

/// Makes the two colours see-through. From the edges: only areas that reach the picture's edge, so the same
/// colour inside the subject stays. Everywhere: wherever they are.
fn cut_colours(px: &mut [u8], w: usize, h: usize, treat: &Treat) {
    if w == 0 || h == 0 || px.len() < w * h * 4 || w * h > u32::MAX as usize {
        return;
    }
    let first = first_colour(px, treat);
    let second = (treat.get(CUT2) > 0).then(|| given(treat, KEY2).or_else(|| edge_colour(px, w, h, first))).flatten().map(|key| (key, limit_of(treat.get(CUT2))));
    // Two of them at any time: a colour that is not removed is as good as the other one.
    let (Some(a), Some(b)) = (first.or(second), second.or(first)) else { return };
    // How far a pixel is beyond what is removed; 0 or less: it goes.
    let beyond = |px: &[u8], i: usize| -> i32 { colour(&px[i * 4..i * 4 + 4]).map_or(-1, |c| (apart(c, a.0) - a.1).min(apart(c, b.0) - b.1)) };
    let fade = |px: &mut [u8], i: usize, keep: i32| px[i * 4..i * 4 + 4].iter_mut().for_each(|c| *c = (*c as i32 * keep / SOFT) as u8);
    if treat.get(EVERYWHERE) == 1 {
        for i in 0..w * h {
            let d = beyond(px, i);
            if d < SOFT {
                fade(px, i, d.max(0));
            }
        }
        return;
    }
    // No memory for the work lists: the picture stays as it is (never the end of the process).
    let mut seen: Vec<bool> = Vec::new();
    let mut todo: Vec<u32> = Vec::new();
    if seen.try_reserve_exact(w * h).is_err() || todo.try_reserve_exact(w * h).is_err() {
        return;
    }
    seen.resize(w * h, false);
    for i in rim(w, h) {
        if !seen[i] && beyond(px, i) <= 0 {
            seen[i] = true;
            todo.push(i as u32);
        }
    }
    while let Some(i) = todo.pop() {
        let i = i as usize;
        px[i * 4..i * 4 + 4].fill(0);
        let (x, y) = (i % w, i / w);
        let around = [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)];
        for n in around.into_iter().flatten() {
            if seen[n] {
                continue;
            }
            seen[n] = true;
            let d = beyond(px, n);
            if d <= 0 {
                todo.push(n as u32);
            } else if d < SOFT {
                fade(px, n, d);
            }
        }
    }
}

/// The pixels on the picture's edge (its corners twice).
fn rim(w: usize, h: usize) -> impl Iterator<Item = usize> {
    (0..w).flat_map(move |x| [x, (h - 1) * w + x]).chain((0..h).flat_map(move |y| [y * w, y * w + w - 1]))
}

/// The same over several frames: how many pixels in each, in all of them, and their sum.
type Edge = std::collections::HashMap<[i32; 3], ([i32; LOOKED_AT], i32, [i32; 3])>;

/// The colours on the picture's edge that `other` does not take, near ones together (16 steps of each part): how many
/// pixels, and their sum.
fn edge_colours(px: &[u8], w: usize, h: usize, other: Option<([i32; 3], i32)>) -> std::collections::HashMap<[i32; 3], (i32, [i32; 3])> {
    let mut found: std::collections::HashMap<[i32; 3], (i32, [i32; 3])> = std::collections::HashMap::new();
    for c in rim(w, h).filter_map(|i| colour(&px[i * 4..i * 4 + 4])) {
        if other.is_none_or(|(key, limit)| apart(c, key) > limit) {
            let (count, sum) = found.entry(c.map(|v| v / 16)).or_default();
            *count += 1;
            (0..3).for_each(|k| sum[k] += c[k]);
        }
    }
    found
}

/// The most common of them: the second colour of a background made of two, such as a painted chequerboard. None when
/// there is hardly any.
fn edge_colour(px: &[u8], w: usize, h: usize, other: Option<([i32; 3], i32)>) -> Option<[i32; 3]> {
    // Of two as common ones always the same.
    let (_, (count, sum)) = edge_colours(px, w, h, other).into_iter().max_by_key(|(step, (count, _))| (*count, *step))?;
    (count as usize * 50 >= 2 * (w + h)).then(|| sum.map(|v| v / count))
}

/// What becomes of a colour: each new part (r, g, b) from the old three and a fixed one, 1.0 = full.
type Mix = [[f32; 4]; 3];
const SAME: Mix = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
/// How bright the eye sees the three parts of a colour.
const LIGHT: [f32; 3] = [0.299, 0.587, 0.114];

/// `then` after `first`.
fn after(first: Mix, then: Mix) -> Mix {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| then[r][k] * first[k][c]).sum::<f32>() + if c == 3 { then[r][3] } else { 0.0 }))
}

/// `part` (0..1, or more) of the way from the same colours to `to`.
fn toward(to: Mix, part: f32) -> Mix {
    std::array::from_fn(|r| std::array::from_fn(|c| SAME[r][c] + (to[r][c] - SAME[r][c]) * part))
}

/// Saturation, the filter and the contrast in one. None: the colours stay as they are.
fn colours_of(treat: &Treat) -> Option<Mix> {
    // Each part of the colour from the brightness alone.
    let grey = |to: [f32; 3]| -> Mix { std::array::from_fn(|r| [LIGHT[0] * to[r], LIGHT[1] * to[r], LIGHT[2] * to[r], 0.0]) };
    let times = |by: [f32; 3]| -> Mix { std::array::from_fn(|r| std::array::from_fn(|c| if r == c { by[r] } else { 0.0 })) };
    let tint = treat.get(TINT);
    let filter = match treat.get(FILTER) {
        1 => grey([1.0; 3]),
        2 => [[0.393, 0.769, 0.189, 0.0], [0.349, 0.686, 0.168, 0.0], [0.272, 0.534, 0.131, 0.0]],
        3 => [[-1.0, 0.0, 0.0, 1.0], [0.0, -1.0, 0.0, 1.0], [0.0, 0.0, -1.0, 1.0]],
        4 => times([1.16, 1.02, 0.72]),
        5 => times([0.76, 0.98, 1.2]),
        TINTED => grey([16, 8, 0].map(|at| (tint >> at & 0xFF) as f32 / 255.0)),
        _ => SAME,
    };
    // -100 takes it all away, 100 gives three times as much.
    let much = |k: usize| treat.get(k) as f32 / 100.0 * if treat.get(k) > 0 { 2.0 } else { 1.0 };
    let (saturation, contrast) = (much(SATURATION), much(CONTRAST));
    let harder: Mix = std::array::from_fn(|r| std::array::from_fn(|c| if r == c { 1.0 + contrast } else if c == 3 { -0.5 * contrast } else { 0.0 }));
    let all = after(after(toward(grey([1.0; 3]), -saturation), toward(filter, treat.get(STRENGTH) as f32 / 100.0)), harder);
    (all != SAME).then_some(all)
}

/// The premultiplied pixels in other colours; what is see-through stays so.
fn recolour(px: &mut [u8], mix: &Mix) {
    const ONE: f32 = 8192.0;
    // As the pixels lie in memory: b, g, r, and a for the fixed part.
    let m: [[i32; 4]; 3] = std::array::from_fn(|r| [mix[2 - r][2], mix[2 - r][1], mix[2 - r][0], mix[2 - r][3]].map(|v| (v * ONE).round() as i32));
    for p in px.chunks_exact_mut(4) {
        let [b, g, r, a] = [p[0] as i32, p[1] as i32, p[2] as i32, p[3] as i32];
        for (to, m) in p[..3].iter_mut().zip(&m) {
            *to = ((m[0] * b + m[1] * g + m[2] * r + m[3] * a + 4096) >> 13).clamp(0, a) as u8;
        }
    }
}

/// Softens the premultiplied pixels: three plain means over `reach` pixels to each side are near to a
/// Gaussian blur. Beyond the picture's edge its last pixels go on.
fn blur(px: &mut [u8], w: usize, h: usize, reach: f32) -> Result<()> {
    if w == 0 || h == 0 || px.len() < w * h * 4 {
        return Ok(());
    }
    // Whole pixels to each side, and how much (of 256) of the next one.
    let (n, part) = (reach as usize, (reach.fract() * 256.0) as i32);
    let share = 1.0 / (256 * (2 * n as i32 + 1) + 2 * part) as f32;
    // (By way of whole numbers that the processor can do many of at once.)
    let mean = |sum: i32, ends: i32| ((sum * 256 + part * ends) as f32 * share + 0.5) as i32 as u8;
    // A line with its ends going on.
    let mut line = zeroed((w + 2 * n + 2) * 4)?;
    let mut out = zeroed(w * h * 4)?;
    let mut sums: Vec<i32> = Vec::new();
    sums.try_reserve_exact(w * 4).map_err(|_| windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY))?;
    for _ in 0..3 {
        for row in px.chunks_exact_mut(w * 4) {
            let (start, end) = line.split_at_mut((n + 1) * 4);
            start.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&row[..4]));
            let (middle, end) = end.split_at_mut(w * 4);
            middle.copy_from_slice(row);
            end.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&row[(w - 1) * 4..]));
            let mut sum = [0i32; 4];
            line[4..(2 * n + 2) * 4].chunks_exact(4).for_each(|p| (0..4).for_each(|c| sum[c] += p[c] as i32));
            let (before, last, next) = (line.chunks_exact(4), line[4..].chunks_exact(4), line[(2 * n + 2) * 4..].chunks_exact(4));
            for (((to, before), last), next) in row.chunks_exact_mut(4).zip(before).zip(last).zip(next) {
                for c in 0..4 {
                    to[c] = mean(sum[c], before[c] as i32 + next[c] as i32);
                    sum[c] += next[c] as i32 - last[c] as i32;
                }
            }
        }
        // Downwards all columns go together, line by line: that is how they lie in memory.
        let at = |y: isize| &px[y.clamp(0, h as isize - 1) as usize * w * 4..][..w * 4];
        sums.clear();
        sums.resize(w * 4, 0);
        let n = n as isize;
        for y in -n..=n {
            sums.iter_mut().zip(at(y)).for_each(|(sum, v)| *sum += *v as i32);
        }
        for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
            let y = y as isize;
            let (before, next, last) = (at(y - n - 1), at(y + n + 1), at(y - n));
            for ((((to, sum), before), next), last) in row.iter_mut().zip(&mut sums).zip(before).zip(next).zip(last) {
                *to = mean(*sum, *before as i32 + *next as i32);
                *sum += *next as i32 - *last as i32;
            }
        }
        px.copy_from_slice(&out);
    }
    Ok(())
}

/// The premultiplied pixels in another brightness (10 to 150 percent), as `Gfx::picture_lit` shows it.
fn brighten(px: &mut [u8], bright: i32) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as i32;
        for c in &mut p[..3] {
            let v = *c as i32;
            *c = (if bright <= 100 { v * bright / 100 } else { v + (a - v).max(0) * (bright - 100) / 100 }).clamp(0, 255) as u8;
        }
    }
}

/// Premultiplied BGRA pixels at half the width and height: each the mean of four.
fn half(px: &[u8], w: usize, h: usize) -> Result<Vec<u8>> {
    let (nw, nh) = (w / 2, h / 2);
    let mut out = zeroed(nw * nh * 4)?;
    for (y, line) in out.chunks_exact_mut((nw * 4).max(1)).enumerate() {
        let above = &px[y * 2 * w * 4..][..w * 4];
        let below = &px[(y * 2 + 1) * w * 4..][..w * 4];
        for ((to, a), b) in line.chunks_exact_mut(4).zip(above.chunks_exact(8)).zip(below.chunks_exact(8)) {
            for c in 0..4 {
                to[c] = ((a[c] as u32 + a[c + 4] as u32 + b[c] as u32 + b[c + 4] as u32 + 2) / 4) as u8;
            }
        }
    }
    Ok(out)
}

/// The premultiplied pixels made `n` times smaller: each new pixel is the middle of `n` x `n` old ones.
pub fn shrink(px: &[u8], w: usize, h: usize, n: usize) -> Result<Vec<u8>> {
    let (sw, sh) = (w / n, h / n);
    let mut out = zeroed(sw * sh * 4)?;
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0u32; 4];
            for row in y * n..(y + 1) * n {
                let at = (row * w + x * n) * 4;
                for p in px[at..at + n * 4].chunks_exact(4) {
                    for (s, c) in sum.iter_mut().zip(p) {
                        *s += *c as u32;
                    }
                }
            }
            for (o, s) in out[(y * sw + x) * 4..].iter_mut().zip(sum) {
                *o = (s / (n * n) as u32) as u8;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn treat(numbers: &[(usize, i32)]) -> Treat {
        let mut out = Treat::default();
        numbers.iter().for_each(|(k, v)| out.set(*k, *v));
        out
    }

    fn made(px: &[u8], w: u32, h: u32, numbers: &[(usize, i32)]) -> Vec<u8> {
        make(px, w, h, &Recipe { treat: treat(numbers).working(), halved: 0, less: 1, bright: 100 }).unwrap().2.unwrap_or_else(|| px.to_vec())
    }

    #[test]
    fn only_the_background_joined_to_the_edge_goes() {
        // 5 x 5: white, a black ring in it, and a white middle inside the ring.
        let ring = |x: usize, y: usize| (1..4).contains(&x) && (1..4).contains(&y) && (x, y) != (2, 2);
        let picture: Vec<u8> = (0..25).flat_map(|i| if ring(i % 5, i / 5) { [0, 0, 0, 255] } else { [255; 4] }).collect();
        for key in [-1, 0xFFFFFF] {
            let mut px = picture.clone();
            cut_colours(&mut px, 5, 5, &treat(&[(CUT1, 20), (KEY1, key)]));
            for i in 0..25 {
                let (x, y) = (i % 5, i / 5);
                let inside = (1..4).contains(&x) && (1..4).contains(&y);
                assert_eq!(px[i * 4 + 3], if inside { 255 } else { 0 }, "{x},{y}");
            }
        }
        // Another colour than the background's: nothing goes.
        let mut px = picture.clone();
        cut_colours(&mut px, 5, 5, &treat(&[(CUT1, 20), (KEY1, 0x0000FF)]));
        assert_eq!(px, picture);
    }

    #[test]
    fn shrinking_takes_the_middle() {
        let px: Vec<u8> = [0u8, 100, 200, 40].iter().flat_map(|v| [*v; 4]).collect();
        assert_eq!(shrink(&px, 2, 2, 2).unwrap(), [85; 4]);
        // An odd row and column at the end are left out.
        assert_eq!(shrink(&[7; 3 * 3 * 4], 3, 3, 2).unwrap(), [7; 4]);
    }

    #[test]
    fn brightness_keeps_what_is_see_through() {
        let mut px = [200, 100, 0, 255, 50, 50, 50, 100, 0, 0, 0, 0];
        brighten(&mut px, 50);
        assert_eq!(px, [100, 50, 0, 255, 25, 25, 25, 100, 0, 0, 0, 0]);
        brighten(&mut px, 150);
        assert_eq!(px, [177, 152, 127, 255, 62, 62, 62, 100, 0, 0, 0, 0]);
    }

    #[test]
    fn halving_takes_the_mean_of_four() {
        let px: Vec<u8> = (0..3 * 2 * 4).map(|n| n as u8 * 4).collect();
        assert_eq!(half(&px, 3, 2).unwrap(), [32, 36, 40, 44]);
    }

    /// 6 x 6: a painted chequerboard of white and light grey, and a black square in it with white inside.
    fn board() -> Vec<u8> {
        let at = |x: usize, y: usize| match (x, y) {
            (2, 2) => [255; 4],
            (1..=3, 1..=3) => [0, 0, 0, 255],
            _ if (x + y) % 2 == 0 => [255; 4],
            _ => [200, 200, 200, 255],
        };
        (0..36).flat_map(|i| at(i % 6, i / 6)).collect()
    }

    fn solid(px: &[u8]) -> Vec<usize> {
        (0..px.len() / 4).filter(|i| px[i * 4 + 3] > 0).collect()
    }

    #[test]
    fn two_colours_go_together() {
        let square: Vec<usize> = [1, 2, 3].into_iter().flat_map(|y| [1, 2, 3].map(|x| y * 6 + x)).collect();
        // One colour alone is stopped by the other; the second one finds it by itself, or is given.
        assert!(solid(&made(&board(), 6, 6, &[(CUT1, 5)])).len() > 9);
        assert_eq!(solid(&made(&board(), 6, 6, &[(CUT1, 5), (CUT2, 5)])), square);
        assert_eq!(solid(&made(&board(), 6, 6, &[(CUT1, 5), (CUT2, 5), (KEY2, 0xC8C8C8)])), square);
        // Everywhere: the white inside the square goes too.
        let ring: Vec<usize> = square.into_iter().filter(|i| *i != 14).collect();
        assert_eq!(solid(&made(&board(), 6, 6, &[(CUT1, 5), (CUT2, 5), (EVERYWHERE, 1)])), ring);
        // The second one alone works as well.
        assert_eq!(solid(&made(&board(), 6, 6, &[(CUT2, 5), (KEY2, 0), (EVERYWHERE, 1)])).len(), 28);
    }

    #[test]
    fn the_second_colour_is_the_same_in_every_frame() {
        // The first frame: some red on the edge already. The second: a red block over all of it but the top row.
        let mut first = board();
        first[30 * 4..32 * 4].chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[0, 0, 255, 255]));
        let mut second = first.clone();
        second[6 * 4..].chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[0, 0, 255, 255]));
        let recipe = Recipe { treat: treat(&[(CUT1, 5), (CUT2, 5)]), halved: 0, less: 1, bright: 100 };
        // By itself that frame loses the block.
        assert!(solid(&make(&second, 6, 6, &recipe).unwrap().2.unwrap()).len() < 30);
        for frames in [[first.clone(), second.clone()], [second.clone(), first.clone()]] {
            let settled = settled(&frames, 6, 6, &recipe).unwrap();
            assert_eq!((settled.treat.get(CUT2), settled.treat.get(KEY2)), (5, 0xC8C8C8));
            assert_eq!(solid(&make(&second, 6, 6, &settled).unwrap().2.unwrap()), (6..36).collect::<Vec<_>>());
        }
        // A still picture, and a colour that was set, stay as they are; a plain background has no second colour.
        assert_eq!(settled(&[first.clone()], 6, 6, &recipe).unwrap(), recipe);
        let set = Recipe { treat: treat(&[(CUT2, 5), (KEY2, 7)]), ..recipe };
        assert_eq!(settled(&[first, second], 6, 6, &set).unwrap(), set);
        assert_eq!(settled(&[vec![255; 144], vec![255; 144]], 6, 6, &recipe).unwrap().treat.get(CUT2), 0);
    }

    #[test]
    fn a_plain_background_has_no_second_colour() {
        let px = [255u8; 5 * 5 * 4];
        assert_eq!(edge_colour(&px, 5, 5, Some(([255; 3], 8))), None);
        assert_eq!(edge_colour(&px, 5, 5, None), Some([255; 3]));
        assert_eq!(edge_colour(&[0; 5 * 5 * 4], 5, 5, None), None);
    }

    #[test]
    fn filters_change_colours_and_keep_what_is_see_through() {
        // Red, half see-through green, nothing.
        let px = [0, 0, 255, 255, 0, 100, 0, 128, 0, 0, 0, 0];
        assert_eq!(made(&px, 3, 1, &[(FILTER, 1)]), [76, 76, 76, 255, 59, 59, 59, 128, 0, 0, 0, 0]);
        assert_eq!(made(&px, 3, 1, &[(FILTER, 3)]), [255, 255, 0, 255, 128, 28, 128, 128, 0, 0, 0, 0]);
        assert_eq!(made(&px, 3, 1, &[(FILTER, 1), (STRENGTH, 0)]), px);
        assert_eq!(made(&px, 3, 1, &[(SATURATION, -100)]), made(&px, 3, 1, &[(FILTER, 1)]));
        assert_eq!(made(&[255; 4], 1, 1, &[(FILTER, TINTED), (TINT, 0x204080)]), [0x80, 0x40, 0x20, 255]);
        // No contrast at all is a middle grey.
        assert_eq!(made(&px, 3, 1, &[(CONTRAST, -100)]), [128, 128, 128, 255, 64, 64, 64, 128, 0, 0, 0, 0]);
        // Whatever is set, no colour is stronger than its pixel is solid.
        let all = made(&px, 3, 1, &[(FILTER, 4), (CONTRAST, 100), (SATURATION, 100)]);
        assert!(all.chunks(4).all(|p| p[..3].iter().all(|c| *c <= p[3])));
    }

    #[test]
    fn a_blur_spreads_and_loses_nothing() {
        let mut px = vec![0u8; 21 * 21 * 4];
        px[(10 * 21 + 10) * 4..][..4].fill(255);
        blur(&mut px, 21, 21, 1.5).unwrap();
        let at = |x: usize, y: usize| px[(y * 21 + x) * 4 + 3];
        assert!(at(10, 10) > at(12, 10) && at(12, 10) > 0 && at(12, 10) == at(8, 10) && at(10, 12) == at(12, 10) && at(20, 20) == 0);
        // An even picture stays even, up to its edges, and in pictures of any size.
        for (w, h, reach) in [(1, 1, 9.0), (7, 2, 3.3), (3, 9, 0.2)] {
            let mut px = vec![77u8; w * h * 4];
            blur(&mut px, w, h, reach).unwrap();
            assert!(px.iter().all(|v| *v == 77));
        }
        // A strong one makes the picture smaller: it has the same colours still.
        let (w, h, px) = make(&vec![90; 1000 * 600 * 4], 1000, 600, &Recipe { treat: treat(&[(BLUR, 100)]), halved: 0, less: 1, bright: 100 }).unwrap();
        assert!(w == 125 && h == 75 && px.unwrap().iter().all(|v| *v == 90));
    }

    #[test]
    fn what_does_nothing_is_left_out() {
        // (A turned or flipped picture has the same pixels.)
        assert_eq!(treat(&[(KEY1, 5), (KEY2, 5), (EVERYWHERE, 1), (TINT, 9), (FILTER, 2), (STRENGTH, 0), (TURN, 30), (MIRROR, 1), (UPEND, 1)]).working(), Treat::default());
        let t = treat(&[(CUT2, 5), (KEY2, 5), (EVERYWHERE, 1), (FILTER, 6), (TINT, 9)]);
        assert_eq!(t.working(), t);
        assert!(make(&[1, 2, 3, 4], 1, 1, &Recipe { treat: Treat::default(), halved: 0, less: 1, bright: 100 }).unwrap().2.is_none());
    }

    #[test]
    fn choosing_a_colour_shows_it() {
        let mut t = Treat::default();
        t.choose(KEY2, 0xFFFFFF);
        t.choose(TINT, 0xFF00FF);
        t.choose(CONTRAST, 900);
        assert_eq!((t.get(CUT1), t.get(CUT2), t.get(FILTER), t.get(CONTRAST)), (0, CUT_NEW, TINTED, 100));
        t.choose(CUT2, 70);
        t.choose(KEY2, -1);
        assert_eq!((t.get(CUT2), t.get(KEY2)), (70, -1));
        t.choose(KEY2, 5);
        t.choose(CUT2, 0);
        assert_eq!((t.get(CUT2), t.get(KEY2)), (0, 5));
        t.choose(CUT2, -1);
        assert_eq!((t.get(CUT2), t.get(KEY2)), (0, -1));
        t.choose(CUT2, 70);
        t.plain_tone();
        assert_eq!((t.get(FILTER), t.get(CONTRAST), t.get(TINT), t.get(CUT2)), (0, 0, 0xFF00FF, 70));
    }

    /// Not a check but a measurement: cargo test --release --lib how_long -- --ignored --nocapture
    #[test]
    #[ignore]
    fn how_long_a_large_picture_takes() {
        let (w, h) = (3840u32, 2160u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w % 253) as u8, 200, 255]).collect();
        for (name, numbers) in [("edges", &[(CUT1, 60), (KEY1, 0xC88080)][..]), ("everywhere", &[(CUT1, 60), (EVERYWHERE, 1)]), ("filter", &[(FILTER, 1)]), ("small blur", &[(BLUR, 3)]), ("blur", &[(BLUR, 60)]), ("all", &[(CUT1, 60), (KEY1, 0xC88080), (CUT2, 20), (FILTER, 2), (CONTRAST, 20), (BLUR, 5)])] {
            let from = std::time::Instant::now();
            make(&px, w, h, &Recipe { treat: treat(numbers), halved: 0, less: 1, bright: 100 }).unwrap();
            println!("{name}: {} ms", from.elapsed().as_millis());
        }
    }
}
