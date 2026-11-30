//! Native DXF import: lines, arcs, circles, ellipses, (lw)polylines with bulges, splines
//! and block inserts.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::path::Path as FsPath;

use deepnest_core::Point;
use dxf::entities::{Entity, EntityType};
use dxf::enums::Units;

use crate::model::{Built, Path, Seg, UNITS_PER_INCH, UNITS_PER_MM, arc_segs, build_parts};
use crate::{ImportError, ImportOptions};

/// 2D affine transform `[a c e; b d f]`.
#[derive(Debug, Clone, Copy)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Affine {
    const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn apply(&self, p: Point) -> Point {
        Point::new(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f)
    }

    /// `self` after `inner`.
    fn then(&self, inner: &Affine) -> Affine {
        Affine {
            a: self.a * inner.a + self.c * inner.b,
            b: self.b * inner.a + self.d * inner.b,
            c: self.a * inner.c + self.c * inner.d,
            d: self.b * inner.c + self.d * inner.d,
            e: self.a * inner.e + self.c * inner.f + self.e,
            f: self.b * inner.e + self.d * inner.f + self.f,
        }
    }
}

fn pt(p: &dxf::Point) -> Point {
    Point::new(p.x, p.y)
}

/// Path through vertices connected by straight lines or "bulge" arcs.
fn bulge_path(vertices: &[(Point, f64)], closed: bool) -> Option<Path> {
    let (first, _) = *vertices.first()?;
    let mut segs = Vec::new();
    let count = if closed { vertices.len() } else { vertices.len() - 1 };
    for i in 0..count {
        let (p0, bulge) = vertices[i];
        let (p1, _) = vertices[(i + 1) % vertices.len()];
        let chord = p0.dist(p1);
        if bulge.abs() < 1e-12 || chord < 1e-12 {
            segs.push(Seg::Line(p1));
            continue;
        }
        // bulge = tan(included angle / 4), positive = counter-clockwise
        let sweep = 4.0 * bulge.atan();
        let radius = chord * (1.0 + bulge * bulge) / (4.0 * bulge.abs());
        let k = (1.0 - bulge * bulge) / (4.0 * bulge);
        let centre = Point::new(
            0.5 * (p0.x + p1.x) - k * (p1.y - p0.y),
            0.5 * (p0.y + p1.y) + k * (p1.x - p0.x),
        );
        let a0 = (p0.y - centre.y).atan2(p0.x - centre.x);
        let (_, mut arc) = arc_segs(centre, radius, radius, 0.0, a0, a0 + sweep);
        // land exactly on the vertex
        if let Some(Seg::Cubic(c1, c2, _)) = arc.pop() {
            arc.push(Seg::Cubic(c1, c2, p1));
        }
        segs.extend(arc);
    }
    Some(Path { start: first, segs, closed })
}

/// Evaluate a (rational) B-spline by de Boor's algorithm.
fn spline_points(degree: usize, knots: &[f64], control: &[Point], weights: &[f64]) -> Vec<Point> {
    let n = control.len();
    if n < 2 || degree < 1 || knots.len() < n + degree + 1 {
        return control.to_vec();
    }
    let w = |i: usize| if weights.len() == n { weights[i] } else { 1.0 };
    let (t0, t1) = (knots[degree], knots[n]);
    let samples = (n * 12).clamp(24, 4000);
    let mut out = Vec::with_capacity(samples + 1);
    for s in 0..=samples {
        let t = t0 + (t1 - t0) * s as f64 / samples as f64;
        // knot span containing t
        let mut k = degree;
        while k < n - 1 && t >= knots[k + 1] {
            k += 1;
        }
        let mut d: Vec<(f64, f64, f64)> = (0..=degree)
            .map(|j| {
                let i = k - degree + j;
                (control[i].x * w(i), control[i].y * w(i), w(i))
            })
            .collect();
        for r in 1..=degree {
            for j in (r..=degree).rev() {
                let i = k - degree + j;
                let denom = knots[i + degree - r + 1] - knots[i];
                let alpha = if denom.abs() < 1e-14 { 0.0 } else { (t - knots[i]) / denom };
                d[j] = (
                    (1.0 - alpha) * d[j - 1].0 + alpha * d[j].0,
                    (1.0 - alpha) * d[j - 1].1 + alpha * d[j].1,
                    (1.0 - alpha) * d[j - 1].2 + alpha * d[j].2,
                );
            }
        }
        let (x, y, wt) = d[degree];
        if wt.abs() > 1e-14 {
            out.push(Point::new(x / wt, y / wt));
        }
    }
    out
}

fn convert(
    entity: &Entity,
    ts: &Affine,
    blocks: &HashMap<String, &dxf::Block>,
    depth: usize,
    out: &mut Vec<Path>,
) {
    let mut push = |path: Path| out.push(path.map(|p| ts.apply(p)));
    match &entity.specific {
        EntityType::Line(l) => {
            push(Path { start: pt(&l.p1), segs: vec![Seg::Line(pt(&l.p2))], closed: false });
        }
        EntityType::Circle(c) => {
            let (start, segs) = arc_segs(pt(&c.center), c.radius, c.radius, 0.0, 0.0, TAU);
            push(Path { start, segs, closed: true });
        }
        EntityType::Arc(a) => {
            let a0 = a.start_angle.to_radians();
            let mut a1 = a.end_angle.to_radians();
            while a1 <= a0 {
                a1 += TAU;
            }
            let (start, segs) = arc_segs(pt(&a.center), a.radius, a.radius, 0.0, a0, a1);
            push(Path { start, segs, closed: false });
        }
        EntityType::Ellipse(e) => {
            let rx = (e.major_axis.x * e.major_axis.x + e.major_axis.y * e.major_axis.y).sqrt();
            let ry = rx * e.minor_axis_ratio;
            let phi = e.major_axis.y.atan2(e.major_axis.x);
            let a0 = e.start_parameter;
            let mut a1 = e.end_parameter;
            while a1 <= a0 {
                a1 += TAU;
            }
            let full = (a1 - a0 - TAU).abs() < 1e-9;
            let (start, segs) = arc_segs(pt(&e.center), rx, ry, phi, a0, a1);
            push(Path { start, segs, closed: full });
        }
        EntityType::LwPolyline(p) => {
            let vertices: Vec<(Point, f64)> = p.vertices.iter().map(|v| (Point::new(v.x, v.y), v.bulge)).collect();
            if let Some(path) = bulge_path(&vertices, p.flags & 1 != 0 && vertices.len() > 2) {
                push(path);
            }
        }
        EntityType::Polyline(p) => {
            // skip meshes and polyface meshes
            if p.flags & (16 | 64) != 0 {
                return;
            }
            let vertices: Vec<(Point, f64)> = p.vertices().map(|v| (pt(&v.location), v.bulge)).collect();
            if let Some(path) = bulge_path(&vertices, p.flags & 1 != 0 && vertices.len() > 2) {
                push(path);
            }
        }
        EntityType::Spline(s) => {
            let control: Vec<Point> = s.control_points.iter().map(pt).collect();
            let points = if control.len() >= 2 {
                spline_points(s.degree_of_curve.max(1) as usize, &s.knot_values, &control, &s.weight_values)
            } else {
                s.fit_points.iter().map(pt).collect()
            };
            if let Some(path) = Path::from_points(&points, s.flags & 1 != 0 && points.len() > 2) {
                push(path);
            }
        }
        EntityType::Insert(insert) => {
            if depth >= 16 {
                return;
            }
            let Some(block) = blocks.get(&insert.name) else { return };
            let (sin, cos) = insert.rotation.to_radians().sin_cos();
            let (sx, sy) = (insert.x_scale_factor, insert.y_scale_factor);
            let place = Affine {
                a: cos * sx,
                b: sin * sx,
                c: -sin * sy,
                d: cos * sy,
                e: insert.location.x,
                f: insert.location.y,
            };
            let base = Affine { e: -block.base_point.x, f: -block.base_point.y, ..Affine::IDENTITY };
            let inner = ts.then(&place).then(&base);
            for child in &block.entities {
                convert(child, &inner, blocks, depth + 1, out);
            }
        }
        _ => {}
    }
}

/// Read all supported geometry of a DXF drawing as paths in internal units, y pointing down.
pub fn dxf_paths(drawing: &dxf::Drawing) -> Vec<Path> {
    let unit = match drawing.header.default_drawing_units {
        Units::Inches => UNITS_PER_INCH,
        Units::Feet => UNITS_PER_INCH * 12.0,
        Units::Centimeters => UNITS_PER_MM * 10.0,
        Units::Meters => UNITS_PER_MM * 1000.0,
        // millimetres are by far the most common unit of unit-less cut files
        _ => UNITS_PER_MM,
    };
    let blocks: HashMap<String, &dxf::Block> = drawing.blocks().map(|b| (b.name.clone(), b)).collect();
    let mut paths = Vec::new();
    for entity in drawing.entities() {
        convert(entity, &Affine::IDENTITY, &blocks, 0, &mut paths);
    }
    // DXF has y up, our drawings have y down
    paths.iter().map(|p| p.map(|q| Point::new(q.x * unit, -q.y * unit))).collect()
}

pub fn import_dxf(path: &FsPath, name: &str, options: &ImportOptions) -> Result<Built, ImportError> {
    let drawing = dxf::Drawing::load_file(path).map_err(|e| ImportError::Parse(e.to_string()))?;
    Ok(build_parts(dxf_paths(&drawing), name, options.curve_tolerance))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bulge_semicircle() {
        // two vertices joined by two half circles: a full circle of radius 5
        let path = bulge_path(&[(Point::new(0.0, 0.0), 1.0), (Point::new(10.0, 0.0), 1.0)], true).unwrap();
        let pts = path.flatten(0.001);
        for p in &pts {
            assert!((p.dist(Point::new(5.0, 0.0)) - 5.0).abs() < 0.01, "{p:?}");
        }
        assert!(pts.iter().any(|p| p.y < -4.9) && pts.iter().any(|p| p.y > 4.9));
    }

    #[test]
    fn spline_interpolates_its_ends() {
        let control = [Point::new(0.0, 0.0), Point::new(1.0, 2.0), Point::new(3.0, 2.0), Point::new(4.0, 0.0)];
        let knots = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        let pts = spline_points(3, &knots, &control, &[]);
        assert!(pts[0].dist(control[0]) < 1e-9);
        assert!(pts[pts.len() - 1].dist(control[3]) < 1e-9);
        // a clamped cubic with 4 control points is a Bezier: midpoint at t = 0.5
        let mid = pts[pts.len() / 2];
        assert!(mid.dist(Point::new(2.0, 1.5)) < 1e-6, "{mid:?}");
    }
}
