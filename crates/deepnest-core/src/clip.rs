//! Polygon boolean operations, offsetting and Minkowski sums, built on `i_overlay`.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};

use crate::geom::{Point, Polygon, Ring, oriented, ring_area, signed_area};

/// One region: the first ring is the outer boundary, the rest are holes.
pub type Shape = Vec<Ring>;
pub type Shapes = Vec<Shape>;

pub fn shapes_area(shapes: &Shapes) -> f64 {
    shapes
        .iter()
        .map(|s| {
            let holes: f64 = s.iter().skip(1).map(|h| ring_area(h)).sum();
            s.first().map_or(0.0, |o| ring_area(o)) - holes
        })
        .sum()
}

/// Union of arbitrary (possibly overlapping / self-intersecting) rings under the non-zero rule.
pub fn union_rings(rings: &Vec<Ring>) -> Shapes {
    if rings.is_empty() {
        return Vec::new();
    }
    rings.simplify_shape(FillRule::NonZero)
}

/// `subject - clip`. Both operands must be valid shapes (outer ccw, holes cw); shapes
/// within one operand may overlap each other.
pub fn difference(subject: &Shapes, clip: &Shapes) -> Shapes {
    if subject.is_empty() {
        return Vec::new();
    }
    if clip.is_empty() {
        return subject.clone();
    }
    subject.overlay(clip, OverlayRule::Difference, FillRule::NonZero)
}

pub fn intersection(subject: &Shapes, clip: &Shapes) -> Shapes {
    if subject.is_empty() || clip.is_empty() {
        return Vec::new();
    }
    subject.overlay(clip, OverlayRule::Intersect, FillRule::NonZero)
}

/// Area shared by the material of two polygons.
pub fn intersection_area(a: &Polygon, b: &Polygon) -> f64 {
    if !a.bounds().intersects(&b.bounds(), 0.0) {
        return 0.0;
    }
    shapes_area(&intersection(&vec![a.to_shape()], &vec![b.to_shape()]))
}

/// Resolve self-intersections and return the largest resulting outline.
pub fn clean_outline(ring: &[Point]) -> Option<Ring> {
    if ring.len() < 3 {
        return None;
    }
    let shapes = vec![ring.to_vec()].simplify_shape(FillRule::NonZero);
    shapes
        .into_iter()
        .filter_map(|mut s| if s.is_empty() { None } else { Some(s.swap_remove(0)) })
        .max_by(|a, b| ring_area(a).total_cmp(&ring_area(b)))
        .filter(|r| r.len() >= 3)
}

/// Offset a simple ring by `delta` (positive grows, negative shrinks) with mitered corners.
/// Returns the outer boundaries of the resulting regions (a shrink may split a ring apart
/// or make it vanish).
pub fn offset_ring(ring: &[Point], delta: f64) -> Vec<Ring> {
    if ring.len() < 3 {
        return Vec::new();
    }
    if delta.abs() < 1e-12 {
        return vec![ring.to_vec()];
    }
    let shape: Shape = vec![oriented(ring, true)];
    let style = OutlineStyle::new(delta).line_join(LineJoin::Miter(0.35));
    shape
        .outline(&style)
        .into_iter()
        .filter_map(|mut s| if s.is_empty() { None } else { Some(s.swap_remove(0)) })
        .filter(|r| r.len() >= 3)
        .collect()
}

/// The Minkowski sum of the *boundaries* of two rings: the set of all `a + b` with `a` on
/// the outline of `ra` and `b` on the outline of `rb`.
///
/// Its outer contour is the outer contour of the full Minkowski sum; its holes are the
/// translations at which the two outlines do not touch although one lies within the other.
pub fn minkowski_boundary_sum(ra: &[Point], rb: &[Point]) -> Shapes {
    let (n, m) = (ra.len(), rb.len());
    if n < 2 || m < 2 {
        return Vec::new();
    }
    let mut quads: Vec<Ring> = Vec::with_capacity(n * m);
    for i in 0..n {
        let a0 = ra[i];
        let a1 = ra[(i + 1) % n];
        let (ax, ay) = (a1.x - a0.x, a1.y - a0.y);
        for j in 0..m {
            let b0 = rb[j];
            let b1 = rb[(j + 1) % m];
            let (bx, by) = (b1.x - b0.x, b1.y - b0.y);
            let cross = ax * by - ay * bx;
            if cross == 0.0 {
                // Parallel edges sweep a segment, not an area. Neighbouring quads cover it.
                continue;
            }
            let q = [
                Point::new(a0.x + b0.x, a0.y + b0.y),
                Point::new(a1.x + b0.x, a1.y + b0.y),
                Point::new(a1.x + b1.x, a1.y + b1.y),
                Point::new(a0.x + b1.x, a0.y + b1.y),
            ];
            if cross > 0.0 {
                quads.push(q.to_vec());
            } else {
                quads.push(vec![q[3], q[2], q[1], q[0]]);
            }
        }
    }
    union_rings(&quads)
}

/// Mirror a ring through the origin.
pub fn negated(ring: &[Point]) -> Ring {
    ring.iter().map(|p| Point::new(-p.x, -p.y)).collect()
}

/// Largest outer contour among a set of shapes.
pub fn largest_outer(shapes: Shapes) -> Option<Ring> {
    shapes
        .into_iter()
        .filter_map(|mut s| if s.is_empty() { None } else { Some(s.swap_remove(0)) })
        .max_by(|a, b| ring_area(a).total_cmp(&ring_area(b)))
}

/// Make a ring list a valid single shape (outer ccw, holes cw).
pub fn normalize_shape(outer: &[Point], holes: &[Ring]) -> Shape {
    let mut s = Vec::with_capacity(1 + holes.len());
    s.push(oriented(outer, true));
    for h in holes {
        if signed_area(h) != 0.0 {
            s.push(oriented(h, false));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minkowski_of_two_squares() {
        let a = Polygon::rect(0.0, 0.0, 10.0, 10.0).outer;
        let b = Polygon::rect(0.0, 0.0, 2.0, 2.0).outer;
        let sum = minkowski_boundary_sum(&a, &b);
        let outer = largest_outer(sum).unwrap();
        assert!((ring_area(&outer) - 144.0).abs() < 1e-6);
    }

    #[test]
    fn boundary_sum_has_a_hole_when_one_fits_inside() {
        let a = Polygon::rect(0.0, 0.0, 10.0, 10.0).outer;
        let b = negated(&Polygon::rect(0.0, 0.0, 2.0, 2.0).outer);
        let sum = minkowski_boundary_sum(&a, &b);
        assert_eq!(sum.len(), 1);
        assert_eq!(sum[0].len(), 2);
        // the 2x2 square can slide in an 8x8 window
        assert!((ring_area(&sum[0][1]) - 64.0).abs() < 1e-6);
    }

    #[test]
    fn offset_grows_and_shrinks() {
        let a = Polygon::rect(0.0, 0.0, 10.0, 10.0).outer;
        let grown = offset_ring(&a, 1.0);
        assert_eq!(grown.len(), 1);
        assert!((ring_area(&grown[0]) - 144.0).abs() < 1e-3, "{}", ring_area(&grown[0]));
        let shrunk = offset_ring(&a, -1.0);
        assert!((ring_area(&shrunk[0]) - 64.0).abs() < 1e-3);
        assert!(offset_ring(&a, -6.0).is_empty());
    }

    #[test]
    fn difference_and_intersection() {
        let a = Polygon::rect(0.0, 0.0, 10.0, 10.0);
        let b = Polygon::rect(5.0, 5.0, 10.0, 10.0);
        assert!((intersection_area(&a, &b) - 25.0).abs() < 1e-6);
        let d = difference(&vec![a.to_shape()], &vec![b.to_shape()]);
        assert!((shapes_area(&d) - 75.0).abs() < 1e-6);
    }
}
