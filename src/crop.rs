//! Cropping: which part of a picture is shown. The file and its decoded pixels stay whole; the part is
//! only the source rectangle when the picture is drawn, so that it can be changed at any time and what else
//! is done to the picture (its background, a GIF's frames) does not depend on it.
//!
//! Also the frame that sets the part: its edges and corners are dragged over the whole picture.

/// So much of the width and height stays at least.
const LEAST: f32 = 0.02;
/// So near to an edge of the frame the mouse takes hold of it.
const REACH: f32 = 10.0;

type Rc4 = (f32, f32, f32, f32);

/// The part of a picture that is shown: its edges as fractions of the width and the height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Crop {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl Crop {
    pub const WHOLE: Crop = Crop { l: 0.0, t: 0.0, r: 1.0, b: 1.0 };

    /// Any numbers are put right.
    pub fn new(l: f32, t: f32, r: f32, b: f32) -> Crop {
        if ![l, t, r, b].iter().all(|v| v.is_finite()) {
            return Crop::WHOLE;
        }
        let (l, t) = (l.clamp(0.0, 1.0 - LEAST), t.clamp(0.0, 1.0 - LEAST));
        Crop { l, t, r: r.clamp(l + LEAST, 1.0), b: b.clamp(t + LEAST, 1.0) }
    }

    pub fn whole(&self) -> bool {
        *self == Crop::WHOLE
    }

    /// Its width and height, and its middle, as fractions of the picture's.
    pub fn size(&self) -> (f32, f32) {
        (self.r - self.l, self.b - self.t)
    }

    pub fn middle(&self) -> (f32, f32) {
        ((self.l + self.r) / 2.0, (self.t + self.b) / 2.0)
    }

    /// The part of the area where the whole picture is: x, y, width, height.
    pub fn of(&self, (x, y, w, h): Rc4) -> Rc4 {
        (x + self.l * w, y + self.t * h, (self.r - self.l) * w, (self.b - self.t) * h)
    }

    /// The part in the pixels of a bitmap of this size: left, top, right, bottom. None = all of it. Half a
    /// pixel is left out where something was cut off, or it would shine through at the edge.
    pub fn source(&self, w: f32, h: f32) -> Option<[f32; 4]> {
        if self.whole() {
            return None;
        }
        let side = |from: f32, to: f32, all: f32| {
            let (a, b) = (from * all, to * all);
            if b - a <= 2.0 {
                return (a, b);
            }
            (if from > 0.0 { a + 0.5 } else { a }, if to < 1.0 { b - 0.5 } else { b })
        };
        let ((l, r), (t, b)) = (side(self.l, self.r, w), side(self.t, self.b, h));
        Some([l, t, r, b])
    }

    /// For the settings file, and back.
    pub fn text(&self) -> String {
        format!("{:.5},{:.5},{:.5},{:.5}", self.l, self.t, self.r, self.b)
    }

    pub fn parse(text: &str) -> Crop {
        let mut parts = text.split(',').map(|s| s.trim().parse::<f32>().unwrap_or(f32::NAN));
        let mut next = || parts.next().unwrap_or(f32::NAN);
        Crop::new(next(), next(), next(), next())
    }

    /// In one number, for a window message, and back.
    pub fn pack(&self) -> i64 {
        [self.l, self.t, self.r, self.b].iter().fold(0u64, |n, v| n << 16 | (v * 65535.0).round() as u64) as i64
    }

    pub fn unpack(n: i64) -> Crop {
        let part = |k: u32| (n as u64 >> (16 * k) & 0xFFFF) as f32 / 65535.0;
        Crop::new(part(3), part(2), part(1), part(0))
    }
}

/// What the mouse takes hold of: -1 = the left or top edge, 1 = the right or bottom one, 0 = neither. Both
/// 0 = the frame itself, two edges = a corner.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Hold {
    pub x: i8,
    pub y: i8,
}

/// The frame over the whole picture. `view`: where that picture is drawn.
pub struct Frame {
    pub crop: Crop,
    /// While it is dragged: by what, the mouse, and the part when it began.
    grab: Option<(Hold, (f32, f32), Crop)>,
}

impl Frame {
    pub fn new(crop: Crop) -> Frame {
        Frame { crop, grab: None }
    }

    /// What is at the point.
    pub fn hold(&self, view: Rc4, x: f32, y: f32) -> Option<Hold> {
        let (l, t, w, h) = self.crop.of(view);
        let side = |at: f32, from: f32, size: f32| {
            // In a small frame the edges reach less far in, so that it can still be moved.
            let inner = REACH.min(size / 4.0);
            if at < from - REACH || at > from + size + REACH {
                None
            } else if at < from + inner {
                Some(-1)
            } else if at > from + size - inner {
                Some(1)
            } else {
                Some(0)
            }
        };
        Some(Hold { x: side(x, l, w)?, y: side(y, t, h)? })
    }

    /// True when the mouse has hold of something there.
    pub fn down(&mut self, view: Rc4, x: f32, y: f32) -> bool {
        self.grab = self.hold(view, x, y).map(|hold| (hold, (x, y), self.crop));
        self.dragging()
    }

    pub fn dragging(&self) -> bool {
        self.grab.is_some()
    }

    pub fn moved(&mut self, view: Rc4, x: f32, y: f32) {
        let Some((hold, from, c)) = self.grab else { return };
        let side = |hold: i8, d: f32, from: f32, to: f32| match hold {
            _ if !d.is_finite() => (from, to),
            // It keeps its size: at an edge of the picture it stops.
            0 => {
                let d = d.clamp(-from, 1.0 - to);
                (from + d, to + d)
            }
            -1 => ((from + d).clamp(0.0, to - LEAST), to),
            _ => (from, (to + d).clamp(from + LEAST, 1.0)),
        };
        let (dx, dy) = ((x - from.0) / view.2.max(1.0), (y - from.1) / view.3.max(1.0));
        // Held by one edge, the other direction stays.
        let still = hold != Hold { x: 0, y: 0 };
        let (l, r) = side(hold.x, if still && hold.x == 0 { 0.0 } else { dx }, c.l, c.r);
        let (t, b) = side(hold.y, if still && hold.y == 0 { 0.0 } else { dy }, c.t, c.b);
        self.crop = Crop::new(l, t, r, b);
    }

    /// The mouse button is up, or the drag is over for another reason. True when there was one.
    pub fn up(&mut self) -> bool {
        self.grab.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Rc4 = (100.0, 50.0, 400.0, 200.0);

    fn near(a: Crop, b: [f32; 4]) {
        for (x, y) in [a.l, a.t, a.r, a.b].into_iter().zip(b) {
            assert!((x - y).abs() < 0.0001, "{a:?} is not {b:?}");
        }
    }

    fn drag(crop: Crop, from: (f32, f32), to: (f32, f32)) -> Crop {
        let mut frame = Frame::new(crop);
        assert!(frame.down(VIEW, from.0, from.1));
        frame.moved(VIEW, to.0, to.1);
        assert!(frame.up() && !frame.dragging());
        frame.crop
    }

    #[test]
    fn numbers_are_put_right() {
        near(Crop::new(-3.0, 0.2, 9.0, 0.1), [0.0, 0.2, 1.0, 0.22]);
        near(Crop::new(5.0, 5.0, 5.0, 5.0), [0.98, 0.98, 1.0, 1.0]);
        for bad in ["", "0.1", "a,b,c,d", "NaN,0,1,1", "0,0,inf,1"] {
            assert!(Crop::parse(bad).whole(), "{bad}");
        }
    }

    #[test]
    fn text_and_number_keep_it() {
        assert!(Crop::unpack(Crop::WHOLE.pack()).whole() && Crop::parse(&Crop::WHOLE.text()).whole());
        let crop = Crop::new(0.123, 0.25, 0.77, 0.9);
        near(Crop::unpack(crop.pack()), [0.123, 0.25, 0.77, 0.9]);
        near(Crop::parse(&crop.text()), [0.123, 0.25, 0.77, 0.9]);
        assert_eq!(Crop::parse(&crop.text()).text(), crop.text());
    }

    #[test]
    fn the_source_is_the_part_without_the_cut_off_neighbours() {
        assert_eq!(Crop::WHOLE.source(100.0, 50.0), None);
        assert_eq!(Crop::new(0.25, 0.0, 0.75, 0.5).source(100.0, 50.0), Some([25.5, 0.0, 74.5, 24.5]));
        // Never turned inside out.
        let [l, t, r, b] = Crop::new(0.5, 0.5, 0.52, 0.52).source(3.0, 1.0).unwrap();
        assert!(l < r && t < b);
    }

    #[test]
    fn edges_corners_and_the_frame_are_dragged() {
        let half = Crop::new(0.25, 0.25, 0.75, 0.75);
        // The frame is at 200..400, 100..200.
        near(drag(half, (200.0, 150.0), (240.0, 999.0)), [0.35, 0.25, 0.75, 0.75]);
        near(drag(half, (300.0, 200.0), (0.0, 220.0)), [0.25, 0.25, 0.75, 0.85]);
        near(drag(half, (400.0, 100.0), (440.0, 80.0)), [0.25, 0.15, 0.85, 0.75]);
        near(drag(half, (300.0, 150.0), (340.0, 130.0)), [0.35, 0.15, 0.85, 0.65]);
        // It stops at the picture's edges with its size, and an edge before the one across.
        near(drag(half, (300.0, 150.0), (9000.0, -9000.0)), [0.5, 0.0, 1.0, 0.5]);
        near(drag(half, (200.0, 100.0), (9000.0, 9000.0)), [0.73, 0.73, 0.75, 0.75]);
        near(drag(Crop::WHOLE, (500.0, 250.0), (9000.0, 9000.0)), [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn what_the_mouse_holds() {
        let frame = Frame::new(Crop::new(0.25, 0.25, 0.75, 0.75));
        assert_eq!(frame.hold(VIEW, 150.0, 150.0), None);
        assert_eq!(frame.hold(VIEW, 195.0, 205.0), Some(Hold { x: -1, y: 1 }));
        assert_eq!(frame.hold(VIEW, 300.0, 150.0), Some(Hold { x: 0, y: 0 }));
        // The smallest one can still be moved and made larger.
        let small = Frame::new(Crop::new(0.5, 0.5, 0.5, 0.5));
        assert_eq!(small.hold(VIEW, 304.0, 152.0), Some(Hold { x: 0, y: 0 }));
        assert_eq!(small.hold(VIEW, 315.0, 160.0), Some(Hold { x: 1, y: 1 }));
    }
}
