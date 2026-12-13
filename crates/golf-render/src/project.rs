//! Projective maps: what a corner pin does to a flat picture.

use tiny_skia::Transform;

/// A map of the plane that keeps straight lines straight: an affine
/// transform, or the view of a flat picture from an angle. It is a 3 by 3
/// matrix in row order, applied to `(x, y, 1)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection([f64; 9]);

impl Projection {
    pub fn from_affine(ts: Transform) -> Projection {
        Projection([
            f64::from(ts.sx),
            f64::from(ts.kx),
            f64::from(ts.tx),
            f64::from(ts.ky),
            f64::from(ts.sy),
            f64::from(ts.ty),
            0.0,
            0.0,
            1.0,
        ])
    }

    /// The map that takes the rectangle at `(x, y)` of size `w` by `h` to
    /// four points: its top-left, top-right, bottom-right and bottom-left
    /// corners, in that order. `None` unless the points are the corners of
    /// a convex shape, which is the only kind a flat rectangle can look
    /// like.
    pub fn pin(rect: [f64; 4], to: [(f64, f64); 4]) -> Option<Projection> {
        if !golf_core::pin_is_convex(&to) {
            return None;
        }
        let [x, y, w, h] = rect;
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        // The unit square to the four points (Heckbert, 1989).
        let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = to;
        let (dx1, dy1) = (x1 - x2, y1 - y2);
        let (dx2, dy2) = (x3 - x2, y3 - y2);
        let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
        let det = dx1 * dy2 - dx2 * dy1;
        if det == 0.0 {
            return None;
        }
        let g = (sx * dy2 - dx2 * sy) / det;
        let k = (dx1 * sy - sx * dy1) / det;
        let square = Projection([
            x1 - x0 + g * x1,
            x3 - x0 + k * x3,
            x0,
            y1 - y0 + g * y1,
            y3 - y0 + k * y3,
            y0,
            g,
            k,
            1.0,
        ]);
        // The rectangle to the unit square first.
        let unit = Projection([1.0 / w, 0.0, -x / w, 0.0, 1.0 / h, -y / h, 0.0, 0.0, 1.0]);
        Some(unit.then(&square))
    }

    /// The matrix, in row order.
    pub fn rows(&self) -> [f64; 9] {
        self.0
    }

    /// This map followed by another.
    pub fn then(&self, next: &Projection) -> Projection {
        let (a, b) = (&next.0, &self.0);
        let mut out = [0.0; 9];
        for row in 0..3 {
            for col in 0..3 {
                out[row * 3 + col] = (0..3).map(|i| a[row * 3 + i] * b[i * 3 + col]).sum();
            }
        }
        Projection(out)
    }

    /// The map that undoes this one, if it can be undone.
    pub fn inverse(&self) -> Option<Projection> {
        let m = &self.0;
        let cofactor = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        let out = [
            cofactor(4, 5, 7, 8),
            -cofactor(1, 2, 7, 8),
            cofactor(1, 2, 4, 5),
            -cofactor(3, 5, 6, 8),
            cofactor(0, 2, 6, 8),
            -cofactor(0, 2, 3, 5),
            cofactor(3, 4, 6, 7),
            -cofactor(0, 1, 6, 7),
            cofactor(0, 1, 3, 4),
        ];
        let det = m[0] * out[0] + m[1] * out[3] + m[2] * out[6];
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        Some(Projection(out.map(|v| v / det)))
    }

    /// Where a point goes. `None` for a point on or beyond the horizon,
    /// which has no place in the picture.
    pub fn map(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        if w <= 1e-9 {
            return None;
        }
        Some((
            (m[0] * x + m[1] * y + m[2]) / w,
            (m[3] * x + m[4] * y + m[5]) / w,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Option<(f64, f64)>, b: (f64, f64)) -> bool {
        a.is_some_and(|a| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6)
    }

    #[test]
    fn a_pin_takes_the_corners_to_the_points() {
        let to = [(10.0, 20.0), (210.0, 40.0), (190.0, 160.0), (30.0, 120.0)];
        let p = Projection::pin([5.0, 5.0, 100.0, 50.0], to).unwrap();
        assert!(near(p.map(5.0, 5.0), to[0]));
        assert!(near(p.map(105.0, 5.0), to[1]));
        assert!(near(p.map(105.0, 55.0), to[2]));
        assert!(near(p.map(5.0, 55.0), to[3]));
        // The middle of the box goes where the diagonals cross.
        let middle = p.map(55.0, 30.0).unwrap();
        let on_line = |a: (f64, f64), b: (f64, f64)| {
            ((b.0 - a.0) * (middle.1 - a.1) - (b.1 - a.1) * (middle.0 - a.0)).abs() < 1e-6
        };
        assert!(on_line(to[0], to[2]) && on_line(to[1], to[3]));
        let back = p.inverse().unwrap();
        assert!(near(back.map(190.0, 160.0), (105.0, 55.0)));
    }

    #[test]
    fn a_pin_to_a_parallelogram_is_affine() {
        let to = [(0.0, 0.0), (20.0, 10.0), (30.0, 40.0), (10.0, 30.0)];
        let p = Projection::pin([0.0, 0.0, 10.0, 10.0], to).unwrap();
        assert!(near(p.map(5.0, 5.0), (15.0, 20.0)));
        assert!(near(p.map(20.0, 0.0), (40.0, 20.0)));
    }

    #[test]
    fn maps_compose_in_order() {
        let move_right = Projection::from_affine(Transform::from_translate(10.0, 0.0));
        let double = Projection::from_affine(Transform::from_scale(2.0, 2.0));
        assert!(near(move_right.then(&double).map(1.0, 1.0), (22.0, 2.0)));
        assert!(near(double.then(&move_right).map(1.0, 1.0), (12.0, 2.0)));
    }

    #[test]
    fn a_bow_tie_is_no_pin() {
        let to = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (10.0, 10.0)];
        assert_eq!(Projection::pin([0.0, 0.0, 1.0, 1.0], to), None);
    }
}
