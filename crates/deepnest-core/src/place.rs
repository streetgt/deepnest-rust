//! Greedy placement of an ordered list of parts onto sheets, and the fitness of the result.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::clip::{self, Shapes};
use crate::geom::{Bounds, Motion, Ring, convex_hull, ring_area};
use crate::nest::{Config, NestResult, Placement, PlacementType, SheetResult};
use crate::nfp::{NfpCache, Rotated};

/// One copy of a part to be nested.
#[derive(Debug, Clone)]
pub struct Item {
    /// Unique per copy.
    pub id: usize,
    /// Index of the part this is a copy of.
    pub source: usize,
    /// Outline area of the prepared polygon.
    pub area: f64,
    /// Material area of the original drawing, for statistics.
    pub material_area: f64,
}

/// One physical sheet.
#[derive(Debug, Clone)]
pub struct SheetInstance {
    pub source: usize,
    pub instance: usize,
    pub area: f64,
    pub material_area: f64,
}

struct Placed {
    item: usize,
    source: usize,
    rotation: f64,
    shape: Arc<Rotated>,
    x: f64,
    y: f64,
}

struct Candidate {
    x: f64,
    y: f64,
    width: f64,
    score: f64,
    merged: f64,
}

/// Total length over which the long edges of a part coincide with long edges of the
/// parts already placed: those cuts can be shared.
fn merged_length(part: &Rotated, dx: f64, dy: f64, placed: &[Placed], min_length: f64, tolerance: f64) -> f64 {
    let mut total = 0.0;
    let tol2 = tolerance * tolerance;
    let pb = part.bounds.translated(dx, dy);
    for other in placed {
        if !pb.intersects(&other.shape.bounds.translated(other.x, other.y), tolerance) {
            continue;
        }
        for &(a0, a1) in &part.long_edges {
            let a0 = a0.translated(dx, dy);
            let a1 = a1.translated(dx, dy);
            let (ux, uy) = (a1.x - a0.x, a1.y - a0.y);
            let len = (ux * ux + uy * uy).sqrt();
            let (ux, uy) = (ux / len, uy / len);
            for &(b0, b1) in &other.shape.long_edges {
                let b0 = b0.translated(other.x, other.y);
                let b1 = b1.translated(other.x, other.y);
                // perpendicular distance of both ends from the line through a0-a1
                let d0 = (b0.x - a0.x) * uy - (b0.y - a0.y) * ux;
                let d1 = (b1.x - a0.x) * uy - (b1.y - a0.y) * ux;
                if d0 * d0 > tol2 || d1 * d1 > tol2 {
                    continue;
                }
                let t0 = (b0.x - a0.x) * ux + (b0.y - a0.y) * uy;
                let t1 = (b1.x - a0.x) * ux + (b1.y - a0.y) * uy;
                let overlap = t0.max(t1).min(len) - t0.min(t1).max(0.0);
                if overlap > min_length {
                    total += overlap;
                }
            }
        }
    }
    total
}

fn quantize(v: f64) -> f64 {
    (v * 1e6).round()
}

/// Place the parts in the given order. Returns `None` when cancelled.
///
/// `order` holds `(item index, starting rotation)`.
pub fn place_parts(
    cache: &NfpCache,
    sheets: &[SheetInstance],
    items: &[Item],
    order: &[(usize, f64)],
    config: &Config,
    cancel: &AtomicBool,
) -> Option<NestResult> {
    let rotations = config.rotations.max(1);
    let step = 360.0 / rotations as f64;
    let min_merge = 0.5 * config.scale;
    let merge_tol = 0.1 * config.curve_tolerance;

    let mut remaining: Vec<(usize, f64)> = order.to_vec();
    let mut fitness = 0.0;
    let mut total_sheet_area = 0.0;
    let mut used_sheet_material = 0.0;
    let mut placed_material = 0.0;
    let mut total_merged = 0.0;
    let mut result_sheets: Vec<SheetResult> = Vec::new();

    for sheet in sheets {
        if remaining.is_empty() {
            break;
        }
        total_sheet_area += sheet.area;
        let mut placed: Vec<Placed> = Vec::new();
        let mut all_bounds = Bounds::EMPTY;
        let mut hull: Ring = Vec::new();
        let mut sheet_merged = 0.0;
        let mut unplaced: Vec<(usize, f64)> = Vec::new();

        for &(item_idx, start_rotation) in &remaining {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            let item = &items[item_idx];
            let mut chosen: Option<(f64, Arc<Rotated>, Candidate)> = None;

            // Try the allowed rotations, starting at the GA's, until the part fits.
            for attempt in 0..rotations {
                let rotation = (start_rotation + attempt as f64 * step).rem_euclid(360.0);
                let fit = cache.sheet_fit(sheet.source, item.source, rotation);
                if fit.is_empty() {
                    continue;
                }
                let shape = cache.rotated(item.source, rotation);

                let free: Shapes;
                let region: &Shapes = if placed.is_empty() {
                    &fit
                } else {
                    let mut blocked: Shapes = Vec::with_capacity(placed.len());
                    let mut failed = false;
                    for p in &placed {
                        match cache.nfp(p.source, p.rotation, item.source, rotation) {
                            Some(nfp) => blocked.push(nfp.blocked_shape(p.x, p.y)),
                            None => {
                                failed = true;
                                break;
                            }
                        }
                    }
                    if failed {
                        continue;
                    }
                    free = clip::difference(&fit, &blocked);
                    &free
                };

                let mut candidates: Vec<Candidate> = Vec::new();
                for p in region.iter().flatten().flatten() {
                    let pb = shape.bounds.translated(p.x, p.y);
                    let (width, mut score) = if placed.is_empty() {
                        // first part on the sheet: go to the top left corner
                        (0.0, 0.0)
                    } else {
                        match config.placement_type {
                            PlacementType::Gravity => {
                                let b = all_bounds.union(&pb);
                                (b.width(), b.width() * 5.0 + b.height())
                            }
                            PlacementType::Box => {
                                let b = all_bounds.union(&pb);
                                (0.0, b.width() * b.height())
                            }
                            PlacementType::ConvexHull => {
                                let mut pts = hull.clone();
                                pts.extend(shape.hull.iter().map(|q| q.translated(p.x, p.y)));
                                (0.0, ring_area(&convex_hull(&pts)))
                            }
                        }
                    };
                    let mut merged = 0.0;
                    if config.merge_lines && !placed.is_empty() {
                        merged = merged_length(&shape, p.x, p.y, &placed, min_merge, merge_tol);
                        score -= merged * config.time_ratio;
                    }
                    candidates.push(Candidate { x: p.x, y: p.y, width, score, merged });
                }

                candidates.sort_by(|a, b| {
                    quantize(a.width)
                        .total_cmp(&quantize(b.width))
                        .then(quantize(a.score).total_cmp(&quantize(b.score)))
                        .then(quantize(a.x).total_cmp(&quantize(b.x)))
                        .then(quantize(a.y).total_cmp(&quantize(b.y)))
                });

                // NFPs are computed on snapped coordinates, so confirm the winner really
                // is free of overlap before accepting it.
                let tolerance = config.overlap_tolerance.max(1e-9) * 20.0 * item.area.sqrt().max(1.0);
                let mut tries = 0;
                for c in candidates {
                    let moved = shape.polygon.translated(c.x, c.y);
                    let mb = shape.bounds.translated(c.x, c.y);
                    let overlaps = placed.iter().any(|p| {
                        mb.intersects(&p.shape.bounds.translated(p.x, p.y), 0.0)
                            && clip::intersection_area(&moved, &p.shape.polygon.translated(p.x, p.y)) > tolerance
                    });
                    if !overlaps {
                        chosen = Some((rotation, shape.clone(), c));
                        break;
                    }
                    tries += 1;
                    if tries >= 12 {
                        break;
                    }
                }
                if chosen.is_some() {
                    break;
                }
            }

            match chosen {
                Some((rotation, shape, c)) => {
                    all_bounds = all_bounds.union(&shape.bounds.translated(c.x, c.y));
                    if config.placement_type == PlacementType::ConvexHull {
                        hull.extend(shape.hull.iter().map(|q| q.translated(c.x, c.y)));
                        hull = convex_hull(&hull);
                    }
                    sheet_merged += c.merged;
                    placed_material += item.material_area;
                    placed.push(Placed { item: item_idx, source: item.source, rotation, shape, x: c.x, y: c.y });
                }
                // no rotation fits: keep the GA's rotation for the next sheet
                None => unplaced.push((item_idx, start_rotation)),
            }
        }

        if placed.is_empty() {
            // Nothing fits on this sheet (e.g. a small offcut listed before a big sheet):
            // leave it unused and try the next one.
            total_sheet_area -= sheet.area;
        } else {
            fitness += sheet.area;
            used_sheet_material += sheet.material_area;
            let quality = match config.placement_type {
                PlacementType::Gravity => {
                    all_bounds.width() / sheet.area + all_bounds.width() * 5.0 + all_bounds.height()
                }
                PlacementType::Box => all_bounds.width() * all_bounds.height(),
                PlacementType::ConvexHull => ring_area(&hull),
            };
            fitness += quality - sheet_merged * config.time_ratio;
            total_merged += sheet_merged;
            result_sheets.push(SheetResult {
                sheet_source: sheet.source,
                sheet_instance: sheet.instance,
                placements: placed
                    .iter()
                    .map(|p| Placement {
                        source: p.source,
                        id: items[p.item].id,
                        motion: Motion::new(p.rotation, p.x, p.y),
                        mirrored: false,
                    })
                    .collect(),
            });
        }
        remaining = unplaced;
    }

    // Parts that could not be placed dominate the fitness: we really want all parts in,
    // even at the cost of opening new sheets.
    let penalty_base = if total_sheet_area > 0.0 { total_sheet_area } else { 1.0 };
    for &(item_idx, _) in &remaining {
        fitness += 100_000_000.0 * (items[item_idx].area * 100.0 / penalty_base);
    }

    let placed_count = order.len() - remaining.len();
    Some(NestResult {
        fitness,
        sheets: result_sheets,
        placed: placed_count,
        total: order.len(),
        unplaced: remaining.iter().map(|&(i, _)| items[i].id).collect(),
        placed_area: placed_material,
        sheet_area: used_sheet_material,
        utilisation: if used_sheet_material > 0.0 { 100.0 * placed_material / used_sheet_material } else { 0.0 },
        merged_length: total_merged,
    })
}
