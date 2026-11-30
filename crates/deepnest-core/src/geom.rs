//! Basic 2D geometry: points, rings, polygons with holes.

use i_overlay::i_float::float::compatible::FloatPointCompatible;
use serde::{Deserialize, Serialize};

/// Floating point comparison tolerance used throughout the nesting engine.
pub const TOL: f64 = 1e-9;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    #[inline]
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    #[inline]
    pub fn dist2(self, o: Point) -> f64 {
        let dx = self.x - o.x;
        let dy = self.y - o.y;
        dx * dx + dy * dy
    }

    #[inline]
    pub fn dist(self, o: Point) -> f64 {
        self.dist2(o).sqrt()
    }

    #[inline]
    pub fn translated(self, dx: f64, dy: f64) -> Point {
        Point::new(self.x + dx, self.y + dy)
    }
}

impl FloatPointCompatible for Point {
    type Scalar = f64;

    #[inline(always)]
    fn from_xy(x: f64, y: f64) -> Self {
        Point { x, y }
    }

    #[inline(always)]
    fn x(&self) -> f64 {
        self.x
    }

    #[inline(always)]
    fn y(&self) -> f64 {
        self.y
    }
}

/// A closed ring of points. The closing edge (last -> first) is implicit.
pub type Ring = Vec<Point>;

#[inline]
pub fn almost_equal(a: f64, b: f64) -> bool {
    (a - b).abs() < TOL
}

/// An affine "rotate about the origin, then translate" transform, the only kind
/// of motion the nester applies to parts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    /// Counter-clockwise rotation in degrees (in a y-down drawing this appears clockwise,
    /// exactly like SVG's `rotate()`).
    pub rotation: f64,
    pub x: f64,
    pub y: f64,
}

impl Motion {
    pub const IDENTITY: Motion = Motion { rotation: 0.0, x: 0.0, y: 0.0 };

    pub fn new(rotation: f64, x: f64, y: f64) -> Self {
        Self { rotation, x, y }
    }

    fn sin_cos(&self) -> (f64, f64) {
        // exact values at quarter turns keep rectangles axis-aligned
        let r = self.rotation.rem_euclid(360.0);
        if r == 0.0 {
            (0.0, 1.0)
        } else if r == 90.0 {
            (1.0, 0.0)
        } else if r == 180.0 {
            (0.0, -1.0)
        } else if r == 270.0 {
            (-1.0, 0.0)
        } else {
            r.to_radians().sin_cos()
        }
    }

    #[inline]
    pub fn apply(&self, p: Point) -> Point {
        let (s, c) = self.sin_cos();
        Point::new(p.x * c - p.y * s + self.x, p.x * s + p.y * c + self.y)
    }

    pub fn apply_ring(&self, ring: &[Point]) -> Ring {
        let (s, c) = self.sin_cos();
        ring.iter()
            .map(|p| Point::new(p.x * c - p.y * s + self.x, p.x * s + p.y * c + self.y))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Bounds {
    pub const EMPTY: Bounds = Bounds {
        min_x: f64::INFINITY,
        min_y: f64::INFINITY,
        max_x: f64::NEG_INFINITY,
        max_y: f64::NEG_INFINITY,
    };

    pub fn of(points: &[Point]) -> Bounds {
        let mut b = Bounds::EMPTY;
        for p in points {
            b.add(*p);
        }
        b
    }

    #[inline]
    pub fn add(&mut self, p: Point) {
        self.min_x = self.min_x.min(p.x);
        self.min_y = self.min_y.min(p.y);
        self.max_x = self.max_x.max(p.x);
        self.max_y = self.max_y.max(p.y);
    }

    pub fn union(&self, o: &Bounds) -> Bounds {
        Bounds {
            min_x: self.min_x.min(o.min_x),
            min_y: self.min_y.min(o.min_y),
            max_x: self.max_x.max(o.max_x),
            max_y: self.max_y.max(o.max_y),
        }
    }

    pub fn translated(&self, dx: f64, dy: f64) -> Bounds {
        Bounds {
            min_x: self.min_x + dx,
            min_y: self.min_y + dy,
            max_x: self.max_x + dx,
            max_y: self.max_y + dy,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.min_x > self.max_x || self.min_y > self.max_y
    }

    pub fn width(&self) -> f64 {
        (self.max_x - self.min_x).max(0.0)
    }

    pub fn height(&self) -> f64 {
        (self.max_y - self.min_y).max(0.0)
    }

    pub fn intersects(&self, o: &Bounds, margin: f64) -> bool {
        self.min_x < o.max_x + margin
            && o.min_x < self.max_x + margin
            && self.min_y < o.max_y + margin
            && o.min_y < self.max_y + margin
    }
}

/// Signed area of a ring. Positive when the ring is counter-clockwise in a y-up
/// frame (i_overlay's "outer boundary" direction).
pub fn signed_area(ring: &[Point]) -> f64 {
    let n = ring.len();
    if n < 3 {
        return 0.0;
    }
    let mut a = 0.0;
    let mut j = n - 1;
    for i in 0..n {
        a += (ring[j].x * ring[i].y) - (ring[i].x * ring[j].y);
        j = i;
    }
    0.5 * a
}

pub fn ring_area(ring: &[Point]) -> f64 {
    signed_area(ring).abs()
}

/// Even-odd point in ring test. Points on the boundary may land on either side.
pub fn point_in_ring(p: Point, ring: &[Point]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Squared distance from `p` to the segment `a`-`b`.
pub fn seg_dist2(p: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len2 = dx * dx + dy * dy;
    if len2 <= 0.0 {
        return p.dist2(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    p.dist2(Point::new(a.x + t * dx, a.y + t * dy))
}

/// A point strictly inside the ring (for any simple ring with non-zero area).
pub fn interior_point(ring: &[Point]) -> Option<Point> {
    let n = ring.len();
    if n < 3 {
        return None;
    }
    // Cast a horizontal scanline through the ring at a height that avoids all
    // vertices, then take the midpoint of the widest inside span.
    let mut ys: Vec<f64> = ring.iter().map(|p| p.y).collect();
    ys.sort_by(|a, b| a.total_cmp(b));
    ys.dedup();
    let mut best: Option<(f64, Point)> = None;
    for w in ys.windows(2) {
        let y = 0.5 * (w[0] + w[1]);
        let mut xs: Vec<f64> = Vec::new();
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (ring[i], ring[j]);
            if (a.y > y) != (b.y > y) {
                xs.push((b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x);
            }
            j = i;
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        for pair in xs.chunks_exact(2) {
            let span = (pair[1] - pair[0]) * (w[1] - w[0]).min(pair[1] - pair[0]);
            if best.is_none_or(|(s, _)| span > s) {
                best = Some((span, Point::new(0.5 * (pair[0] + pair[1]), y)));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Convex hull (Andrew's monotone chain), counter-clockwise in a y-up frame.
pub fn convex_hull(points: &[Point]) -> Ring {
    let mut pts: Vec<Point> = points.to_vec();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: Point, a: Point, b: Point| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut hull: Vec<Point> = Vec::with_capacity(pts.len() * 2);
    for &p in &pts {
        while hull.len() >= 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
            hull.pop();
        }
        hull.push(p);
    }
    let lower = hull.len() + 1;
    for &p in pts.iter().rev().skip(1) {
        while hull.len() >= lower && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0.0 {
            hull.pop();
        }
        hull.push(p);
    }
    hull.pop();
    hull
}

/// Ramer-Douglas-Peucker simplification of a closed ring.
pub fn simplify_ring(ring: &[Point], tolerance: f64) -> Ring {
    let n = ring.len();
    if n <= 4 || tolerance <= 0.0 {
        return ring.to_vec();
    }
    // Anchor the ring at two far-apart vertices so that both halves are open polylines.
    let a = 0;
    let mut b = 0;
    let mut far = -1.0;
    for (i, p) in ring.iter().enumerate() {
        let d = p.dist2(ring[a]);
        if d > far {
            far = d;
            b = i;
        }
    }
    if b == 0 {
        return ring.to_vec();
    }
    let mut keep = vec![false; n + 1];
    keep[a] = true;
    keep[b] = true;
    let mut closed: Vec<Point> = ring.to_vec();
    closed.push(ring[0]);
    keep[n] = true;
    let tol2 = tolerance * tolerance;
    let mut stack = vec![(a, b), (b, n)];
    while let Some((s, e)) = stack.pop() {
        if e <= s + 1 {
            continue;
        }
        let mut worst = 0.0;
        let mut idx = s;
        for i in s + 1..e {
            let d = seg_dist2(closed[i], closed[s], closed[e]);
            if d > worst {
                worst = d;
                idx = i;
            }
        }
        if worst > tol2 {
            keep[idx] = true;
            stack.push((s, idx));
            stack.push((idx, e));
        }
    }
    (0..n).filter(|&i| keep[i]).map(|i| ring[i]).collect()
}

/// Drop consecutive duplicate points and exactly collinear midpoints.
pub fn clean_ring(ring: &[Point], eps: f64) -> Ring {
    let mut out: Ring = Vec::with_capacity(ring.len());
    let eps2 = eps * eps;
    for &p in ring {
        if out.last().is_none_or(|l| l.dist2(p) > eps2) {
            out.push(p);
        }
    }
    while out.len() > 1 && out[0].dist2(out[out.len() - 1]) <= eps2 {
        out.pop();
    }
    // remove collinear points
    let mut changed = true;
    while changed && out.len() > 3 {
        changed = false;
        let n = out.len();
        for i in 0..n {
            let prev = out[(i + n - 1) % n];
            let next = out[(i + 1) % n];
            let cur = out[i];
            let between = (cur.x - prev.x) * (next.x - cur.x) + (cur.y - prev.y) * (next.y - cur.y) >= 0.0;
            if between && seg_dist2(cur, prev, next) <= eps2 {
                out.remove(i);
                changed = true;
                break;
            }
        }
    }
    out
}

/// A polygon with holes. `outer` and `holes` are plain rings with no orientation
/// requirement; orientation is normalised wherever it matters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Polygon {
    pub outer: Ring,
    pub holes: Vec<Ring>,
}

impl Polygon {
    pub fn new(outer: Ring) -> Self {
        Self { outer, holes: Vec::new() }
    }

    pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self::new(vec![
            Point::new(x, y),
            Point::new(x + w, y),
            Point::new(x + w, y + h),
            Point::new(x, y + h),
        ])
    }

    pub fn bounds(&self) -> Bounds {
        Bounds::of(&self.outer)
    }

    /// Area of the outer outline, ignoring holes.
    pub fn outer_area(&self) -> f64 {
        ring_area(&self.outer)
    }

    /// Area of actual material: outline minus holes.
    pub fn material_area(&self) -> f64 {
        (self.outer_area() - self.holes.iter().map(|h| ring_area(h)).sum::<f64>()).max(0.0)
    }

    pub fn transformed(&self, m: &Motion) -> Polygon {
        Polygon {
            outer: m.apply_ring(&self.outer),
            holes: self.holes.iter().map(|h| m.apply_ring(h)).collect(),
        }
    }

    pub fn translated(&self, dx: f64, dy: f64) -> Polygon {
        let f = |r: &Ring| r.iter().map(|p| p.translated(dx, dy)).collect::<Ring>();
        Polygon { outer: f(&self.outer), holes: self.holes.iter().map(f).collect() }
    }

    /// True when the point is in the material of the polygon (inside the outline, outside holes).
    pub fn contains(&self, p: Point) -> bool {
        point_in_ring(p, &self.outer) && !self.holes.iter().any(|h| point_in_ring(p, h))
    }

    /// Rings in the orientation i_overlay expects for a valid shape:
    /// outer counter-clockwise, holes clockwise.
    pub fn to_shape(&self) -> Vec<Ring> {
        let mut shape = Vec::with_capacity(1 + self.holes.len());
        shape.push(oriented(&self.outer, true));
        for h in &self.holes {
            shape.push(oriented(h, false));
        }
        shape
    }

    /// Axis-aligned rectangle test (with no holes).
    pub fn is_rectangle(&self) -> bool {
        if !self.holes.is_empty() || self.outer.len() != 4 {
            return false;
        }
        let b = self.bounds();
        let eps = 1e-7 * (1.0 + b.width().max(b.height()));
        self.outer.iter().all(|p| {
            ((p.x - b.min_x).abs() < eps || (p.x - b.max_x).abs() < eps)
                && ((p.y - b.min_y).abs() < eps || (p.y - b.max_y).abs() < eps)
        }) && (self.outer_area() - b.width() * b.height()).abs() < eps * (b.width() + b.height())
    }
}

/// Copy of the ring with the requested orientation (`ccw` in a y-up frame).
pub fn oriented(ring: &[Point], ccw: bool) -> Ring {
    let mut r = ring.to_vec();
    if (signed_area(&r) > 0.0) != ccw {
        r.reverse();
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_and_orientation() {
        let sq = Polygon::rect(0.0, 0.0, 2.0, 3.0);
        assert!((sq.outer_area() - 6.0).abs() < 1e-12);
        assert!(signed_area(&oriented(&sq.outer, true)) > 0.0);
        assert!(signed_area(&oriented(&sq.outer, false)) < 0.0);
        assert!(sq.is_rectangle());
    }

    #[test]
    fn rotation_is_exact_at_quarter_turns() {
        let m = Motion::new(90.0, 0.0, 0.0);
        let p = m.apply(Point::new(1.0, 0.0));
        assert_eq!(p, Point::new(0.0, 1.0));
    }

    #[test]
    fn interior_point_of_concave_ring() {
        // a "U" shape whose centroid lies outside the material
        let u = vec![
            Point::new(0.0, 0.0),
            Point::new(10.0, 0.0),
            Point::new(10.0, 10.0),
            Point::new(8.0, 10.0),
            Point::new(8.0, 2.0),
            Point::new(2.0, 2.0),
            Point::new(2.0, 10.0),
            Point::new(0.0, 10.0),
        ];
        let p = interior_point(&u).unwrap();
        assert!(point_in_ring(p, &u));
    }

    #[test]
    fn simplify_keeps_corners() {
        let mut ring = Vec::new();
        for i in 0..=10 {
            ring.push(Point::new(i as f64, 0.0));
        }
        ring.push(Point::new(10.0, 10.0));
        ring.push(Point::new(0.0, 10.0));
        let s = simplify_ring(&ring, 0.01);
        assert_eq!(s.len(), 4);
        assert!((ring_area(&s) - 100.0).abs() < 1e-9);
    }
}
