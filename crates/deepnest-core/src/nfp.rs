//! No-fit polygons (where a part may not go next to another) and inner-fit regions
//! (where a part may go inside a container), plus the cache shared by all workers.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::clip::{self, Shape, Shapes};
use crate::geom::{Bounds, Motion, Point, Polygon, Ring, interior_point, point_in_ring};

/// Width of the band that keeps zero-area inner-fit regions (exact fits) alive.
pub const EXACT_FIT_BAND: f64 = 1e-4;

/// The no-fit polygon of a stationary polygon `A` and a moving polygon `B`.
///
/// It lives in translation space: `B` translated by `t` overlaps `A` exactly when `t` lies
/// inside `outer` and outside every ring of `inside`.
#[derive(Debug, Clone)]
pub struct Nfp {
    pub outer: Ring,
    /// Regions where `B` sits completely within one of `A`'s holes.
    pub inside: Vec<Ring>,
    pub bounds: Bounds,
}

impl Nfp {
    pub fn blocked_shape(&self, dx: f64, dy: f64) -> Shape {
        let shift = |r: &Ring| r.iter().map(|p| p.translated(dx, dy)).collect::<Ring>();
        let inside: Vec<Ring> = self.inside.iter().map(shift).collect();
        clip::normalize_shape(&shift(&self.outer), &inside)
    }
}

/// Translations of `b` for which it overlaps the solid ring `a`.
pub fn outer_nfp_ring(a: &[Point], b: &[Point]) -> Option<Ring> {
    clip::largest_outer(clip::minkowski_boundary_sum(a, &clip::negated(b))).filter(|r| r.len() >= 3)
}

/// Translations of `b` for which it lies completely inside the ring `container`.
pub fn inner_fit_rings(container: &[Point], b: &[Point]) -> Vec<Ring> {
    let cb = Bounds::of(container);
    let bb = Bounds::of(b);
    if bb.width() > cb.width() + EXACT_FIT_BAND || bb.height() > cb.height() + EXACT_FIT_BAND {
        return Vec::new();
    }

    if Polygon::new(container.to_vec()).is_rectangle() {
        // Valid positions form a closed set: a part that fits a gap exactly has a
        // zero-width range, which boolean operations would drop. Moving the far sides out
        // by a hair keeps such positions (and their exact coordinates) as vertices.
        let x0 = cb.min_x - bb.min_x;
        let y0 = cb.min_y - bb.min_y;
        let x1 = (cb.max_x - bb.max_x).max(x0) + EXACT_FIT_BAND;
        let y1 = (cb.max_y - bb.max_y).max(y0) + EXACT_FIT_BAND;
        return vec![vec![
            Point::new(x0, y0),
            Point::new(x1, y0),
            Point::new(x1, y1),
            Point::new(x0, y1),
        ]];
    }

    // Wherever the outlines of the container and the part do not touch, the part is either
    // completely inside or completely outside. Those translations are the holes of the
    // boundary sum; one sample per hole tells the two cases apart.
    let sum = clip::minkowski_boundary_sum(container, &clip::negated(b));
    let probe = b[0];
    let mut out = Vec::new();
    for shape in sum {
        for hole in shape.into_iter().skip(1) {
            if hole.len() < 3 {
                continue;
            }
            if let Some(t) = interior_point(&hole)
                && point_in_ring(probe.translated(t.x, t.y), container) {
                    out.push(hole);
                }
        }
    }
    out
}

/// Full NFP of two polygons with holes.
pub fn compute_nfp(a: &Polygon, b: &Polygon) -> Option<Nfp> {
    let outer = outer_nfp_ring(&a.outer, &b.outer)?;
    let mut inside = Vec::new();
    if !a.holes.is_empty() {
        let bb = Bounds::of(&b.outer);
        for hole in &a.holes {
            let hb = Bounds::of(hole);
            if hb.width() >= bb.width() && hb.height() >= bb.height() {
                inside.extend(inner_fit_rings(hole, &b.outer));
            }
        }
    }
    let bounds = Bounds::of(&outer);
    Some(Nfp { outer, inside, bounds })
}

/// Region of translations that keep `b` on the sheet: inside its outline and clear of
/// its holes.
pub fn sheet_fit(sheet: &Polygon, b: &Polygon) -> Shapes {
    let rings = inner_fit_rings(&sheet.outer, &b.outer);
    if rings.is_empty() {
        return Vec::new();
    }
    let shapes: Shapes = rings.into_iter().map(|r| clip::normalize_shape(&r, &[])).collect();
    if sheet.holes.is_empty() {
        return shapes;
    }
    let blocked: Shapes = sheet
        .holes
        .iter()
        .filter_map(|h| outer_nfp_ring(h, &b.outer))
        .map(|r| clip::normalize_shape(&r, &[]))
        .collect();
    clip::difference(&shapes, &blocked)
}

/// A part outline at one specific rotation, with the derived data placement needs.
#[derive(Debug)]
pub struct Rotated {
    pub polygon: Polygon,
    pub bounds: Bounds,
    /// Edges long enough to count for common-line merging.
    pub long_edges: Vec<(Point, Point)>,
    /// Convex hull of the outline.
    pub hull: Ring,
}

fn rot_key(rotation: f64) -> i32 {
    (rotation.rem_euclid(360.0) * 1000.0).round() as i32 % 360_000
}

type PairKey = (usize, i32, usize, i32);

/// Thread-safe cache of rotated outlines, NFPs and sheet-fit regions.
pub struct NfpCache {
    sources: Vec<Polygon>,
    min_merge_length: f64,
    rotated: RwLock<HashMap<(usize, i32), Arc<Rotated>>>,
    pairs: RwLock<HashMap<PairKey, Option<Arc<Nfp>>>>,
    sheets: RwLock<HashMap<(usize, usize, i32), Arc<Shapes>>>,
}

impl NfpCache {
    /// `sources` are the prepared (offset, simplified) outlines indexed by source id.
    pub fn new(sources: Vec<Polygon>, min_merge_length: f64) -> Self {
        Self {
            sources,
            min_merge_length,
            rotated: RwLock::default(),
            pairs: RwLock::default(),
            sheets: RwLock::default(),
        }
    }

    pub fn source(&self, source: usize) -> &Polygon {
        &self.sources[source]
    }

    pub fn rotated(&self, source: usize, rotation: f64) -> Arc<Rotated> {
        let key = (source, rot_key(rotation));
        if let Some(r) = self.rotated.read().unwrap().get(&key) {
            return r.clone();
        }
        let polygon = self.sources[source].transformed(&Motion::new(rotation, 0.0, 0.0));
        let bounds = polygon.bounds();
        let mut long_edges = Vec::new();
        let min2 = self.min_merge_length * self.min_merge_length;
        for ring in std::iter::once(&polygon.outer).chain(polygon.holes.iter()) {
            for i in 0..ring.len() {
                let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
                if a.dist2(b) >= min2 {
                    long_edges.push((a, b));
                }
            }
        }
        let hull = crate::geom::convex_hull(&polygon.outer);
        let r = Arc::new(Rotated { polygon, bounds, long_edges, hull });
        self.rotated.write().unwrap().entry(key).or_insert(r).clone()
    }

    pub fn has_nfp(&self, a: usize, a_rot: f64, b: usize, b_rot: f64) -> bool {
        self.pairs.read().unwrap().contains_key(&(a, rot_key(a_rot), b, rot_key(b_rot)))
    }

    /// NFP of stationary `a` and moving `b`, both rotated about their own origin.
    pub fn nfp(&self, a: usize, a_rot: f64, b: usize, b_rot: f64) -> Option<Arc<Nfp>> {
        let key = (a, rot_key(a_rot), b, rot_key(b_rot));
        if let Some(n) = self.pairs.read().unwrap().get(&key) {
            return n.clone();
        }
        let ra = self.rotated(a, a_rot);
        let rb = self.rotated(b, b_rot);
        let nfp = compute_nfp(&ra.polygon, &rb.polygon).map(Arc::new);
        self.pairs.write().unwrap().entry(key).or_insert(nfp).clone()
    }

    /// Where part `b` may be put on the (unrotated) sheet `sheet`.
    pub fn sheet_fit(&self, sheet: usize, b: usize, b_rot: f64) -> Arc<Shapes> {
        let key = (sheet, b, rot_key(b_rot));
        if let Some(s) = self.sheets.read().unwrap().get(&key) {
            return s.clone();
        }
        let rb = self.rotated(b, b_rot);
        let fit = Arc::new(sheet_fit(&self.sources[sheet], &rb.polygon));
        self.sheets.write().unwrap().entry(key).or_insert(fit).clone()
    }

    pub fn nfp_count(&self) -> usize {
        self.pairs.read().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::ring_area;

    #[test]
    fn rectangle_inner_fit() {
        let sheet = Polygon::rect(0.0, 0.0, 100.0, 50.0).outer;
        let part = Polygon::rect(10.0, 10.0, 20.0, 10.0).outer;
        let fit = inner_fit_rings(&sheet, &part);
        assert_eq!(fit.len(), 1);
        let b = Bounds::of(&fit[0]);
        assert_eq!((b.min_x, b.min_y), (-10.0, -10.0));
        assert!((b.max_x - 70.0).abs() <= 2.0 * EXACT_FIT_BAND && (b.max_y - 30.0).abs() <= 2.0 * EXACT_FIT_BAND);
    }

    #[test]
    fn exact_fit_keeps_a_band() {
        let sheet = Polygon::rect(0.0, 0.0, 100.0, 50.0).outer;
        let part = Polygon::rect(0.0, 0.0, 100.0, 50.0).outer;
        assert_eq!(inner_fit_rings(&sheet, &part).len(), 1);
        let too_big = Polygon::rect(0.0, 0.0, 100.1, 50.0).outer;
        assert!(inner_fit_rings(&sheet, &too_big).is_empty());
    }

    #[test]
    fn l_shaped_container() {
        // 100x100 square with the top-right 50x50 quadrant removed
        let l = vec![
            Point::new(0.0, 0.0),
            Point::new(100.0, 0.0),
            Point::new(100.0, 50.0),
            Point::new(50.0, 50.0),
            Point::new(50.0, 100.0),
            Point::new(0.0, 100.0),
        ];
        let part = Polygon::rect(0.0, 0.0, 10.0, 10.0).outer;
        let fit = inner_fit_rings(&l, &part);
        assert_eq!(fit.len(), 1);
        // L of arm width 40 inside a 90x90 box: 90*40 + 40*50
        assert!((ring_area(&fit[0]) - 5600.0).abs() < 1e-3, "{}", ring_area(&fit[0]));
    }

    #[test]
    fn part_fits_in_hole_of_other_part() {
        let mut frame = Polygon::rect(0.0, 0.0, 100.0, 100.0);
        frame.holes.push(Polygon::rect(20.0, 20.0, 60.0, 60.0).outer);
        let small = Polygon::rect(0.0, 0.0, 10.0, 10.0);
        let nfp = compute_nfp(&frame, &small).unwrap();
        assert!((ring_area(&nfp.outer) - 110.0 * 110.0).abs() < 1e-3);
        assert_eq!(nfp.inside.len(), 1);
        assert!((ring_area(&nfp.inside[0]) - 2500.0).abs() < 0.1);
    }
}
