//! Drawing model shared by all importers and exporters, and the logic that turns loose
//! paths into nestable parts.

use deepnest_core::clip::clean_outline;
use deepnest_core::geom::{Bounds, Motion, clean_ring, point_in_ring, ring_area};
use deepnest_core::{Point, Polygon, Ring};

/// Internal drawing units per inch. Everything is kept in CSS pixels, like SVG.
pub const UNITS_PER_INCH: f64 = 96.0;
pub const UNITS_PER_MM: f64 = UNITS_PER_INCH / 25.4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
}

impl Seg {
    pub fn end(&self) -> Point {
        match *self {
            Seg::Line(p) | Seg::Quad(_, p) | Seg::Cubic(_, _, p) => p,
        }
    }

    fn map(&self, f: &impl Fn(Point) -> Point) -> Seg {
        match *self {
            Seg::Line(p) => Seg::Line(f(p)),
            Seg::Quad(c, p) => Seg::Quad(f(c), f(p)),
            Seg::Cubic(c1, c2, p) => Seg::Cubic(f(c1), f(c2), f(p)),
        }
    }
}

/// One continuous stroke of the original drawing, with its curves intact.
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub start: Point,
    pub segs: Vec<Seg>,
    pub closed: bool,
}

impl Path {
    pub fn from_points(points: &[Point], closed: bool) -> Option<Path> {
        let (&start, rest) = points.split_first()?;
        Some(Path { start, segs: rest.iter().map(|p| Seg::Line(*p)).collect(), closed })
    }

    pub fn end(&self) -> Point {
        self.segs.last().map_or(self.start, |s| s.end())
    }

    pub fn map(&self, f: impl Fn(Point) -> Point) -> Path {
        Path { start: f(self.start), segs: self.segs.iter().map(|s| s.map(&f)).collect(), closed: self.closed }
    }

    pub fn transformed(&self, m: &Motion) -> Path {
        self.map(|p| m.apply(p))
    }

    /// Approximate the path by straight segments, staying within `tolerance` of the curve.
    pub fn flatten(&self, tolerance: f64) -> Vec<Point> {
        let tol = tolerance.max(1e-9);
        let mut out = vec![self.start];
        let mut cur = self.start;
        for seg in &self.segs {
            match *seg {
                Seg::Line(p) => out.push(p),
                Seg::Quad(c, p) => {
                    let d = ((cur.x - 2.0 * c.x + p.x).powi(2) + (cur.y - 2.0 * c.y + p.y).powi(2)).sqrt();
                    let n = ((d / (4.0 * tol)).sqrt().ceil() as usize).clamp(1, 2000);
                    for i in 1..=n {
                        let t = i as f64 / n as f64;
                        let u = 1.0 - t;
                        out.push(Point::new(
                            u * u * cur.x + 2.0 * u * t * c.x + t * t * p.x,
                            u * u * cur.y + 2.0 * u * t * c.y + t * t * p.y,
                        ));
                    }
                }
                Seg::Cubic(c1, c2, p) => {
                    let d1 = ((cur.x - 2.0 * c1.x + c2.x).powi(2) + (cur.y - 2.0 * c1.y + c2.y).powi(2)).sqrt();
                    let d2 = ((c1.x - 2.0 * c2.x + p.x).powi(2) + (c1.y - 2.0 * c2.y + p.y).powi(2)).sqrt();
                    let n = ((3.0 * d1.max(d2) / (4.0 * tol)).sqrt().ceil() as usize).clamp(1, 2000);
                    for i in 1..=n {
                        let t = i as f64 / n as f64;
                        let u = 1.0 - t;
                        let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                        out.push(Point::new(
                            a * cur.x + b * c1.x + c * c2.x + d * p.x,
                            a * cur.y + b * c1.y + c * c2.y + d * p.y,
                        ));
                    }
                }
            }
            cur = seg.end();
        }
        out
    }

    /// The same path walked backwards.
    pub fn reversed(&self) -> Path {
        let mut points = vec![self.start];
        points.extend(self.segs.iter().map(|s| s.end()));
        let mut segs = Vec::with_capacity(self.segs.len());
        for (i, seg) in self.segs.iter().enumerate().rev() {
            let to = points[i];
            segs.push(match *seg {
                Seg::Line(_) => Seg::Line(to),
                Seg::Quad(c, _) => Seg::Quad(c, to),
                Seg::Cubic(c1, c2, _) => Seg::Cubic(c2, c1, to),
            });
        }
        Path { start: self.end(), segs, closed: self.closed }
    }
}

/// Append a circular/elliptical arc as cubic Bezier segments.
///
/// The ellipse has its centre at `c`, semi axes `rx`/`ry`, and is rotated by `phi`; the arc
/// runs from parameter angle `a0` to `a1` (radians, any direction).
pub fn arc_segs(c: Point, rx: f64, ry: f64, phi: f64, a0: f64, a1: f64) -> (Point, Vec<Seg>) {
    let sweep = a1 - a0;
    let n = ((sweep.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize).max(1);
    let step = sweep / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let (sp, cp) = phi.sin_cos();
    let at = |a: f64, da: f64| {
        // point on the ellipse at angle a, moved by da along the tangent
        let (s, co) = a.sin_cos();
        let x = rx * (co - da * s);
        let y = ry * (s + da * co);
        Point::new(c.x + x * cp - y * sp, c.y + x * sp + y * cp)
    };
    let mut segs = Vec::with_capacity(n);
    for i in 0..n {
        let s = a0 + step * i as f64;
        let e = s + step;
        segs.push(Seg::Cubic(at(s, k), at(e, -k), at(e, 0.0)));
    }
    (at(a0, 0.0), segs)
}

/// Something that can be nested (or nested on).
#[derive(Debug, Clone)]
pub struct Part {
    pub name: String,
    /// Outline and holes as polygons, in drawing units.
    pub polygon: Polygon,
    /// The original geometry belonging to this part: outline, holes, and any open paths
    /// (engravings, score lines) that lie on it. Used for export.
    pub paths: Vec<Path>,
    pub quantity: usize,
    pub is_sheet: bool,
    /// True when the part has been flipped relative to its drawing.
    pub mirrored: bool,
}

impl Part {
    pub fn bounds(&self) -> Bounds {
        self.polygon.bounds()
    }

    /// Flip the part left to right, in place: it keeps its bounding box. Mirroring twice
    /// gives the original back.
    ///
    /// On a sheet this also mirrors everything that gets nested on it; see
    /// [`crate::sheet_mirror`].
    pub fn mirror(&mut self) {
        let b = self.bounds();
        let axis = b.min_x + b.max_x;
        let flip = |p: Point| Point::new(axis - p.x, p.y);
        self.polygon.outer = self.polygon.outer.iter().map(|p| flip(*p)).collect();
        for hole in &mut self.polygon.holes {
            *hole = hole.iter().map(|p| flip(*p)).collect();
        }
        self.paths = self.paths.iter().map(|path| path.map(flip)).collect();
        self.mirrored = !self.mirrored;
    }

    /// A rectangular sheet of the given size.
    pub fn rect_sheet(width: f64, height: f64, quantity: usize) -> Part {
        let polygon = Polygon::rect(0.0, 0.0, width, height);
        Part {
            name: "sheet".into(),
            paths: vec![Path::from_points(&polygon.outer, true).unwrap()],
            polygon,
            quantity,
            is_sheet: true,
            mirrored: false,
        }
    }
}

struct Loop {
    ring: Ring,
    area: f64,
    bounds: Bounds,
    paths: Vec<Path>,
    parent: Option<usize>,
    depth: usize,
}

/// Fraction-based containment test: is ring `inner` (mostly) inside ring `outer`?
fn ring_inside(inner: &[Point], outer: &[Point]) -> bool {
    let step = (inner.len() / 12).max(1);
    let samples: Vec<&Point> = inner.iter().step_by(step).collect();
    let inside = samples.iter().filter(|p| point_in_ring(***p, outer)).count();
    2 * inside > samples.len()
}

/// Outcome of [`build_parts`].
#[derive(Debug, Default)]
pub struct Built {
    pub parts: Vec<Part>,
    /// Number of open paths that belong to no part and were dropped.
    pub stray_paths: usize,
}

/// Turn a flat list of paths into parts.
///
/// Closed outlines become parts; outlines inside them become holes; outlines inside holes
/// become parts of their own again. Open paths are joined end to end where they meet, and
/// those that stay open are attached to the part they lie on.
pub fn build_parts(paths: Vec<Path>, name: &str, tolerance: f64) -> Built {
    let tol = tolerance.max(1e-6);
    let join2 = (2.0 * tol) * (2.0 * tol);

    let mut closed: Vec<(Vec<Point>, Vec<Path>)> = Vec::new();
    let mut open: Vec<(Vec<Point>, Vec<Path>)> = Vec::new();
    for path in paths {
        let pts = path.flatten(tol);
        if pts.len() < 2 {
            continue;
        }
        if path.closed || (pts.len() > 2 && pts[0].dist2(pts[pts.len() - 1]) <= join2) {
            closed.push((pts, vec![path]));
        } else {
            open.push((pts, vec![path]));
        }
    }

    // Chain open paths whose end points coincide (typical for DXF: outlines made of
    // separate lines and arcs).
    let mut chains: Vec<(Vec<Point>, Vec<Path>)> = Vec::new();
    while let Some((mut pts, mut src)) = open.pop() {
        loop {
            if pts.len() > 2 && pts[0].dist2(pts[pts.len() - 1]) <= join2 {
                break;
            }
            let end = pts[pts.len() - 1];
            let start = pts[0];
            let mut found = None;
            for (i, (other, _)) in open.iter().enumerate() {
                let (os, oe) = (other[0], other[other.len() - 1]);
                if os.dist2(end) <= join2 {
                    found = Some((i, false, false));
                } else if oe.dist2(end) <= join2 {
                    found = Some((i, true, false));
                } else if oe.dist2(start) <= join2 {
                    found = Some((i, false, true));
                } else if os.dist2(start) <= join2 {
                    found = Some((i, true, true));
                }
                if found.is_some() {
                    break;
                }
            }
            let Some((i, reverse, prepend)) = found else { break };
            let (mut other, mut other_src) = open.swap_remove(i);
            if reverse {
                other.reverse();
                other_src = other_src.iter().rev().map(|p| p.reversed()).collect();
            }
            if prepend {
                other.extend(pts.into_iter().skip(1));
                pts = other;
                other_src.extend(src);
                src = other_src;
            } else {
                pts.extend(other.into_iter().skip(1));
                src.extend(other_src);
            }
        }
        if pts.len() > 2 && pts[0].dist2(pts[pts.len() - 1]) <= join2 {
            closed.push((pts, src));
        } else {
            chains.push((pts, src));
        }
    }

    // closed point lists -> clean rings
    let mut loops: Vec<Loop> = Vec::new();
    for (pts, src) in closed {
        let ring = clean_ring(&pts, 1e-9);
        let Some(ring) = clean_outline(&ring) else { continue };
        let area = ring_area(&ring);
        if ring.len() < 3 || area <= tol * tol {
            continue;
        }
        let bounds = Bounds::of(&ring);
        // the same outline twice (e.g. a fill and a stroke copy) counts once
        let duplicate = loops.iter().any(|l| {
            (l.area - area).abs() <= 1e-6 * area
                && (l.bounds.min_x - bounds.min_x).abs() <= tol
                && (l.bounds.min_y - bounds.min_y).abs() <= tol
                && (l.bounds.max_x - bounds.max_x).abs() <= tol
                && (l.bounds.max_y - bounds.max_y).abs() <= tol
        });
        if !duplicate {
            loops.push(Loop { ring, area, bounds, paths: src, parent: None, depth: 0 });
        }
    }

    // containment tree: the parent of a loop is the smallest loop around it
    loops.sort_by(|a, b| b.area.total_cmp(&a.area));
    for i in 0..loops.len() {
        let mut parent = None;
        for j in (0..i).rev() {
            let (inner, outer) = (&loops[i], &loops[j]);
            if outer.area > inner.area
                && outer.bounds.intersects(&inner.bounds, 0.0)
                && ring_inside(&inner.ring, &outer.ring)
            {
                parent = Some(j);
                break;
            }
        }
        loops[i].parent = parent;
        loops[i].depth = parent.map_or(0, |p| loops[p].depth + 1);
    }

    // even depth: part; odd depth: hole of its parent
    let mut part_of_loop: Vec<Option<usize>> = vec![None; loops.len()];
    let mut parts: Vec<Part> = Vec::new();
    for (i, l) in loops.iter().enumerate() {
        if l.depth % 2 == 0 {
            part_of_loop[i] = Some(parts.len());
            parts.push(Part {
                name: String::new(),
                polygon: Polygon::new(l.ring.clone()),
                paths: l.paths.clone(),
                quantity: 1,
                is_sheet: false,
                mirrored: false,
            });
        }
    }
    for (i, l) in loops.iter().enumerate() {
        if l.depth % 2 == 1 {
            let part = &mut parts[part_of_loop[l.parent.unwrap()].unwrap()];
            part.polygon.holes.push(l.ring.clone());
            part.paths.extend(l.paths.iter().cloned());
            let _ = i;
        }
    }

    // open paths go to the smallest part whose material they touch
    let mut by_area: Vec<usize> = (0..parts.len()).collect();
    by_area.sort_by(|&a, &b| parts[a].polygon.outer_area().total_cmp(&parts[b].polygon.outer_area()));
    let mut stray_paths = 0;
    for (pts, src) in chains {
        let mut probes: Vec<Point> = pts.clone();
        probes.extend(pts.windows(2).map(|w| Point::new(0.5 * (w[0].x + w[1].x), 0.5 * (w[0].y + w[1].y))));
        match by_area.iter().find(|&&p| probes.iter().any(|q| parts[p].polygon.contains(*q))) {
            Some(&p) => parts[p].paths.extend(src),
            None => stray_paths += src.len(),
        }
    }

    // stable, readable order: top to bottom, left to right
    parts.sort_by(|a, b| {
        let (ba, bb) = (a.bounds(), b.bounds());
        ba.min_y.total_cmp(&bb.min_y).then(ba.min_x.total_cmp(&bb.min_x))
    });
    let many = parts.len() > 1;
    for (i, part) in parts.iter_mut().enumerate() {
        part.name = if many { format!("{name} #{}", i + 1) } else { name.to_string() };
    }

    Built { parts, stray_paths }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
        Path::from_points(&Polygon::rect(x, y, w, h).outer, true).unwrap()
    }

    #[test]
    fn holes_and_islands() {
        let built = build_parts(
            vec![rect(0.0, 0.0, 100.0, 100.0), rect(10.0, 10.0, 80.0, 80.0), rect(20.0, 20.0, 10.0, 10.0), rect(200.0, 0.0, 5.0, 5.0)],
            "t",
            0.1,
        );
        assert_eq!(built.parts.len(), 3);
        let frame = built.parts.iter().find(|p| p.polygon.outer_area() > 9000.0).unwrap();
        assert_eq!(frame.polygon.holes.len(), 1);
        assert_eq!(frame.paths.len(), 2);
    }

    #[test]
    fn open_segments_are_joined() {
        let p = |x, y| Point::new(x, y);
        let line = |a, b| Path::from_points(&[a, b], false).unwrap();
        let built = build_parts(
            vec![
                line(p(0.0, 0.0), p(10.0, 0.0)),
                line(p(10.0, 10.0), p(10.0, 0.0)),
                line(p(10.0, 10.0), p(0.0, 10.0)),
                line(p(0.0, 0.0), p(0.0, 10.0)),
                line(p(2.0, 5.0), p(8.0, 5.0)),
                line(p(50.0, 50.0), p(60.0, 60.0)),
            ],
            "t",
            0.1,
        );
        assert_eq!(built.parts.len(), 1);
        assert!((built.parts[0].polygon.outer_area() - 100.0).abs() < 1e-9);
        // four outline pieces plus the engraving line inside
        assert_eq!(built.parts[0].paths.len(), 5);
        assert_eq!(built.stray_paths, 1);
    }

    #[test]
    fn mirroring_flips_in_place() {
        // an "L": tall stem on the left, foot pointing right
        let l = [(0.0, 0.0), (4.0, 0.0), (4.0, 20.0), (10.0, 20.0), (10.0, 24.0), (0.0, 24.0)];
        let pts: Vec<Point> = l.iter().map(|&(x, y)| Point::new(x + 100.0, y)).collect();
        let mut part = build_parts(vec![Path::from_points(&pts, true).unwrap()], "l", 0.1).parts.remove(0);
        let original = part.clone();
        let stem = |p: &Part| p.polygon.contains(Point::new(102.0, 10.0));

        assert!(stem(&part));
        part.mirror();
        assert!(part.mirrored);
        assert!(!stem(&part) && part.polygon.contains(Point::new(108.0, 10.0)));
        assert_eq!(part.bounds(), original.bounds());
        assert!((part.polygon.material_area() - original.polygon.material_area()).abs() < 1e-9);
        // the export geometry moves with the polygon
        assert!(part.paths[0].flatten(0.1).iter().all(|q| part.polygon.outer.iter().any(|v| v.dist(*q) < 1e-9)));

        part.mirror();
        assert!(!part.mirrored);
        assert_eq!(part.polygon, original.polygon);
        assert_eq!(part.paths, original.paths);
    }

    #[test]
    fn arcs_become_accurate_curves() {
        let (start, segs) = arc_segs(Point::new(0.0, 0.0), 10.0, 10.0, 0.0, 0.0, std::f64::consts::TAU);
        let path = Path { start, segs, closed: true };
        let pts = path.flatten(0.001);
        for p in &pts {
            assert!(((p.x * p.x + p.y * p.y).sqrt() - 10.0).abs() < 0.01);
        }
        let area = ring_area(&pts);
        assert!((area - std::f64::consts::PI * 100.0).abs() < 0.5, "{area}");
    }

    #[test]
    fn reversing_keeps_the_shape() {
        let path = Path {
            start: Point::new(0.0, 0.0),
            segs: vec![
                Seg::Cubic(Point::new(1.0, 2.0), Point::new(3.0, 2.0), Point::new(4.0, 0.0)),
                Seg::Line(Point::new(6.0, 0.0)),
            ],
            closed: false,
        };
        let back = path.reversed().reversed();
        assert_eq!(back, path);
        let mut f = path.reversed().flatten(0.01);
        f.reverse();
        let g = path.flatten(0.01);
        assert_eq!(f.len(), g.len());
        for (a, b) in f.iter().zip(&g) {
            assert!(a.dist(*b) < 1e-9);
        }
    }
}
