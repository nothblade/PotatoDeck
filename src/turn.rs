//! Turning and flipping a picture, both only while it is drawn: its pixels stay as they are. First the part
//! that is shown is cut out (crop.rs), then it is flipped, then turned about its own middle.

use windows::Foundation::Numerics::Matrix3x2;

use crate::treat::{self, Treat};

/// How a picture is turned and flipped.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Turn {
    /// Clockwise.
    degrees: i32,
    cos: f32,
    sin: f32,
    /// -1 = left and right are changed over; the same for top and bottom.
    flip: (f32, f32),
}

/// A quarter further, for the button: always a value the slider has.
pub fn quarter(degrees: i32) -> i32 {
    if degrees + 90 > 180 { degrees - 270 } else { degrees + 90 }
}

/// `first`, then `then`.
pub fn after(first: &Matrix3x2, then: &Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        M11: first.M11 * then.M11 + first.M12 * then.M21,
        M12: first.M11 * then.M12 + first.M12 * then.M22,
        M21: first.M21 * then.M11 + first.M22 * then.M21,
        M22: first.M21 * then.M12 + first.M22 * then.M22,
        M31: first.M31 * then.M11 + first.M32 * then.M21 + then.M31,
        M32: first.M31 * then.M12 + first.M32 * then.M22 + then.M32,
    }
}

impl Turn {
    pub fn of(treat: &Treat) -> Turn {
        let degrees = treat.get(treat::TURN);
        // Quarters exactly, so that the edges stay on the pixels.
        let (cos, sin) = match degrees.rem_euclid(360) {
            0 => (1.0, 0.0),
            90 => (0.0, 1.0),
            180 => (-1.0, 0.0),
            270 => (0.0, -1.0),
            _ => ((degrees as f32).to_radians().cos(), (degrees as f32).to_radians().sin()),
        };
        let side = |k: usize| if treat.get(k) == 1 { -1.0 } else { 1.0 };
        Turn { degrees, cos, sin, flip: (side(treat::MIRROR), side(treat::UPEND)) }
    }

    /// The picture is drawn as it is.
    pub fn none(&self) -> bool {
        self.degrees == 0 && self.flip == (1.0, 1.0)
    }

    /// Its edges are level and upright.
    pub fn level(&self) -> bool {
        self.degrees % 90 == 0
    }

    /// Where a point beside the middle comes to by turning, and back.
    pub fn spin(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.cos - y * self.sin, x * self.sin + y * self.cos)
    }

    pub fn unspin(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.cos + y * self.sin, y * self.cos - x * self.sin)
    }

    /// The same for a point of the picture: flipped, then turned.
    pub fn carry(&self, x: f32, y: f32) -> (f32, f32) {
        self.spin(x * self.flip.0, y * self.flip.1)
    }

    /// For drawing: all of it about the point.
    pub fn about(&self, x: f32, y: f32) -> Matrix3x2 {
        let ((a, b), (c, d), (mx, my)) = (self.carry(1.0, 0.0), self.carry(0.0, 1.0), self.carry(x, y));
        Matrix3x2 { M11: a, M12: b, M21: c, M22: d, M31: x - mx, M32: y - my }
    }

    /// The width and height of the area that a picture of this size takes when it is turned.
    pub fn reach(&self, w: f32, h: f32) -> (f32, f32) {
        let (cos, sin) = (self.cos.abs(), self.sin.abs());
        (w * cos + h * sin, w * sin + h * cos)
    }

    /// The picture's middle is at `at`, seen from the middle of a level area `room`. How far it has to move so
    /// that no edge of its own keeps it away from there ((0, 0) = not at all).
    pub fn apart(&self, at: (f32, f32), size: (f32, f32), room: (f32, f32)) -> (f32, f32) {
        let mut way = (0.0, 0.0);
        for ((x, y), side) in [(self.spin(1.0, 0.0), size.0), (self.spin(0.0, 1.0), size.1)] {
            let far = at.0 * x + at.1 * y;
            let over = far.abs() - (side + room.0 * x.abs() + room.1 * y.abs()) / 2.0;
            if over > 0.0 {
                way = (way.0 - far.signum() * over * x, way.1 - far.signum() * over * y);
            }
        }
        way
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(degrees: i32, mirror: i32, upend: i32) -> Turn {
        let mut treat = Treat::default();
        [(treat::TURN, degrees), (treat::MIRROR, mirror), (treat::UPEND, upend)].into_iter().for_each(|(k, v)| treat.set(k, v));
        Turn::of(&treat)
    }

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!((a.0 - b.0).abs() < 0.001 && (a.1 - b.1).abs() < 0.001, "{a:?} {b:?}");
    }

    fn put(m: &Matrix3x2, (x, y): (f32, f32)) -> (f32, f32) {
        (x * m.M11 + y * m.M21 + m.M31, x * m.M12 + y * m.M22 + m.M32)
    }

    #[test]
    fn it_flips_first_and_turns_about_the_middle() {
        assert!(turn(0, 0, 0).none() && !turn(0, 1, 0).none() && !turn(180, 0, 0).none());
        // Clockwise: what was on the right is below.
        assert_eq!(turn(90, 0, 0).carry(1.0, 0.0), (0.0, 1.0));
        assert_eq!(turn(90, 1, 0).carry(1.0, 0.0), (0.0, -1.0));
        assert_eq!(turn(-90, 0, 1).carry(2.0, 1.0), (-1.0, -2.0));
        assert_eq!(turn(180, 0, 0).carry(2.0, 1.0), turn(-180, 0, 0).carry(2.0, 1.0));
        for t in [turn(30, 0, 0), turn(-135, 1, 0), turn(90, 0, 1), turn(0, 1, 1)] {
            let m = t.about(7.0, -3.0);
            near(put(&m, (7.0, -3.0)), (7.0, -3.0));
            let (dx, dy) = t.carry(2.0, 5.0);
            near(put(&m, (9.0, 2.0)), (7.0 + dx, -3.0 + dy));
            let (sx, sy) = t.spin(2.0, 5.0);
            near(t.unspin(sx, sy), (2.0, 5.0));
        }
    }

    #[test]
    fn one_transform_after_the_other() {
        let (a, b) = (turn(30, 1, 0).about(5.0, 6.0), Matrix3x2 { M11: 2.0, M12: 0.0, M21: 0.0, M22: 3.0, M31: 4.0, M32: 5.0 });
        near(put(&after(&a, &b), (1.0, 2.0)), put(&b, put(&a, (1.0, 2.0))));
    }

    #[test]
    fn the_button_goes_round() {
        assert_eq!([0, 90, 180, -90, 45, 100, -180].map(quarter), [90, 180, -90, 0, 135, -170, -90]);
    }

    #[test]
    fn a_turned_picture_needs_more_room_and_is_found() {
        assert_eq!(turn(0, 1, 0).reach(200.0, 100.0), (200.0, 100.0));
        assert_eq!(turn(-90, 0, 0).reach(200.0, 100.0), (100.0, 200.0));
        let t = turn(45, 0, 0);
        near(t.reach(100.0, 100.0), (141.4214, 141.4214));
        // Its area reaches the other's corner, the picture itself does not.
        let at = (110.0, 110.0);
        let way = t.apart(at, (100.0, 100.0), (100.0, 100.0));
        assert!(way.0 < -10.0 && (way.0 - way.1).abs() < 0.001);
        near(t.apart((at.0 + way.0, at.1 + way.1), (100.0, 100.0), (100.0, 100.0)), (0.0, 0.0));
    }
}
