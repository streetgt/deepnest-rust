//! Mirrored sheets: a sheet whose `mirrored` flag is set comes out with everything that
//! is nested on it mirrored too, as if the finished sheet had been turned over.
//!
//! The nest is computed on the un-mirrored sheet and the whole sheet is then flipped left
//! to right: its outline (which is how the part is stored) and every placement on it.

use deepnest_core::{NestResult, PartInput, Point};

use crate::model::Part;

/// The parts in the form the nester takes them.
pub fn nest_inputs(parts: &[Part]) -> Vec<PartInput> {
    parts
        .iter()
        .map(|part| {
            let mut polygon = part.polygon.clone();
            if part.is_sheet && part.mirrored {
                // nest on the sheet as it was before mirroring; `finish_result` flips it back
                let b = polygon.bounds();
                let axis = b.min_x + b.max_x;
                let flip = |ring: &mut Vec<Point>| ring.iter_mut().for_each(|p| p.x = axis - p.x);
                flip(&mut polygon.outer);
                polygon.holes.iter_mut().for_each(flip);
            }
            PartInput { polygon, quantity: part.quantity, is_sheet: part.is_sheet }
        })
        .collect()
}

/// Flip the placements on mirrored sheets. Call this on every result of a nest that was
/// started from [`nest_inputs`].
pub fn finish_result(parts: &[Part], mut result: NestResult) -> NestResult {
    for sheet in &mut result.sheets {
        let sheet_part = &parts[sheet.sheet_source];
        if !(sheet_part.is_sheet && sheet_part.mirrored) {
            continue;
        }
        let b = sheet_part.bounds();
        let axis = b.min_x + b.max_x;
        for placement in &mut sheet.placements {
            // Reflecting "rotate by r, move by (x, y)" in a vertical line gives
            // "flip the part, rotate by -r, move by (axis - x, y)".
            placement.mirrored = !placement.mirrored;
            placement.motion.rotation = (-placement.motion.rotation).rem_euclid(360.0);
            placement.motion.x = axis - placement.motion.x;
        }
    }
    result
}

/// Why a part or sheet may not be mirrored right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirrorBlock {
    /// A sheet cannot be mirrored while individual parts are.
    PartsAreMirrored,
    /// A part cannot be mirrored while a sheet is.
    SheetIsMirrored,
}

impl MirrorBlock {
    pub fn message(self) -> &'static str {
        match self {
            MirrorBlock::PartsAreMirrored => {
                "A sheet can only be mirrored when no single part is. Un-mirror the parts first."
            }
            MirrorBlock::SheetIsMirrored => {
                "A sheet is mirrored, which already mirrors every part on it. Un-mirror the sheet to mirror single parts."
            }
        }
    }
}

/// Mirroring single parts and mirroring whole sheets do not mix: one job uses one or the
/// other. Returns why `parts[index]` cannot be mirrored, if it cannot. Un-mirroring is
/// always allowed.
pub fn mirror_blocked(parts: &[Part], index: usize) -> Option<MirrorBlock> {
    let target = &parts[index];
    if target.mirrored {
        return None;
    }
    let others = || parts.iter().enumerate().filter(move |(i, _)| *i != index).map(|(_, p)| p);
    if target.is_sheet {
        others().any(|p| !p.is_sheet && p.mirrored).then_some(MirrorBlock::PartsAreMirrored)
    } else {
        others().any(|p| p.is_sheet && p.mirrored).then_some(MirrorBlock::SheetIsMirrored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Path, build_parts};
    use deepnest_core::clip::intersection_area;
    use deepnest_core::{Config, Polygon, nest};

    fn part_from(points: &[(f64, f64)], name: &str) -> Part {
        let pts: Vec<Point> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
        build_parts(vec![Path::from_points(&pts, true).unwrap()], name, 0.1).parts.remove(0)
    }

    /// An L-shaped sheet (not symmetric) and wedge-shaped parts (not symmetric either).
    fn job() -> Vec<Part> {
        let l = [(0.0, 0.0), (300.0, 0.0), (300.0, 100.0), (120.0, 100.0), (120.0, 260.0), (0.0, 260.0)];
        let mut sheet = part_from(&l, "sheet");
        sheet.is_sheet = true;
        let mut wedge = part_from(&[(0.0, 0.0), (90.0, 0.0), (90.0, 20.0), (0.0, 60.0)], "wedge");
        wedge.quantity = 5;
        vec![sheet, wedge]
    }

    fn run(parts: &[Part]) -> NestResult {
        finish_result(parts, nest(&nest_inputs(parts), Config::default(), 1).unwrap())
    }

    fn placed(parts: &[Part], result: &NestResult) -> Vec<Polygon> {
        result.sheets[0].placements.iter().map(|p| p.place(&parts[p.source].polygon)).collect()
    }

    #[test]
    fn mirrored_sheet_mirrors_everything_on_it() {
        let plain = job();
        let plain_result = run(&plain);
        assert_eq!(plain_result.placed, 5);
        assert!(plain_result.sheets[0].placements.iter().all(|p| !p.mirrored));

        let mut flipped = job();
        flipped[0].mirror();
        let result = run(&flipped);
        assert_eq!(result.placed, 5);
        assert!(result.sheets[0].placements.iter().all(|p| p.mirrored));

        // the layout is the exact mirror image of the plain one ...
        let b = plain[0].bounds();
        let axis = b.min_x + b.max_x;
        let (before, after) = (placed(&plain, &plain_result), placed(&flipped, &result));
        for (a, m) in before.iter().zip(&after) {
            assert_eq!(a.outer.len(), m.outer.len());
            for (p, q) in a.outer.iter().zip(&m.outer) {
                assert!((axis - p.x - q.x).abs() < 1e-6 && (p.y - q.y).abs() < 1e-6, "{p:?} vs {q:?}");
            }
        }
        // ... so every part lies on the mirrored sheet, and none overlap
        let sheet = &flipped[0].polygon;
        for (i, a) in after.iter().enumerate() {
            let inside = intersection_area(a, sheet);
            assert!((inside - a.material_area()).abs() < 1e-3 * a.material_area(), "part {i} leaves the mirrored sheet");
            for other in after.iter().skip(i + 1) {
                assert!(intersection_area(a, other) < 1e-3 * a.material_area());
            }
        }
        // and the mirrored sheet really is a different shape from the plain one
        assert!(intersection_area(sheet, &plain[0].polygon) < 0.9 * sheet.material_area());
    }

    #[test]
    fn part_and_sheet_mirroring_exclude_each_other() {
        // [sheet, wedge, second wedge]
        let mut parts = job();
        parts.push(parts[1].clone());
        assert_eq!(mirror_blocked(&parts, 0), None);
        assert_eq!(mirror_blocked(&parts, 1), None);

        // a mirrored part blocks the sheet, but not the other parts
        parts[1].mirror();
        assert_eq!(mirror_blocked(&parts, 0), Some(MirrorBlock::PartsAreMirrored));
        assert_eq!(mirror_blocked(&parts, 2), None);
        // ... and can always be flipped back
        assert_eq!(mirror_blocked(&parts, 1), None);
        parts[1].mirror();
        assert_eq!(mirror_blocked(&parts, 0), None);

        // a mirrored sheet blocks every part, and can always be flipped back
        parts[0].mirror();
        assert_eq!(mirror_blocked(&parts, 1), Some(MirrorBlock::SheetIsMirrored));
        assert_eq!(mirror_blocked(&parts, 2), Some(MirrorBlock::SheetIsMirrored));
        assert_eq!(mirror_blocked(&parts, 0), None);
    }

    #[test]
    fn mirroring_a_sheet_twice_changes_nothing() {
        let plain = job();
        let mut twice = job();
        twice[0].mirror();
        twice[0].mirror();
        assert_eq!(run(&plain), run(&twice));
    }

    #[test]
    fn exports_follow_the_mirroring() {
        let mut parts = job();
        parts[0].mirror();
        let result = run(&parts);
        let originals = placed(&parts, &result);
        let expected: f64 = originals.iter().map(|p| p.material_area()).sum();
        let options = crate::ExportOptions { include_sheets: false, ..Default::default() };
        let b = parts[0].bounds();

        // SVG: read the exported drawing back and compare where the material is
        let svg = crate::export_svg(&parts, &result, &options);
        assert_eq!(svg.matches("scale(-1 1)").count(), 5);
        let back = crate::svg_in::import_svg(&svg, "back", &crate::ImportOptions::default()).unwrap().parts;
        assert_eq!(back.len(), 5);
        for part in &back {
            // the export moves the sheet's corner to the origin
            let moved = part.polygon.translated(b.min_x, b.min_y);
            let best = originals.iter().map(|o| intersection_area(o, &moved)).fold(0.0, f64::max);
            assert!(
                (best - moved.material_area()).abs() < 1e-2 * moved.material_area(),
                "an exported part is not where it was placed"
            );
        }
        let total: f64 = back.iter().map(|p| p.polygon.material_area()).sum();
        assert!((total - expected).abs() < 1e-3 * expected);

        // DXF: same check (its y axis is flipped back on import)
        let file = std::env::temp_dir().join(format!("deepnest-mirror-{}.dxf", std::process::id()));
        std::fs::write(&file, crate::export_dxf(&parts, &result, &options)).unwrap();
        let dxf = crate::import_file(&file, &crate::ImportOptions::default());
        let _ = std::fs::remove_file(&file);
        let dxf = dxf.unwrap().parts;
        assert_eq!(dxf.len(), 5);
        let dxf_bounds = dxf.iter().fold(deepnest_core::Bounds::EMPTY, |acc, p| acc.union(&p.bounds()));
        let all = originals.iter().fold(deepnest_core::Bounds::EMPTY, |acc, p| acc.union(&p.bounds()));
        for part in &dxf {
            let moved = part.polygon.translated(all.min_x - dxf_bounds.min_x, all.min_y - dxf_bounds.min_y);
            let best = originals.iter().map(|o| intersection_area(o, &moved)).fold(0.0, f64::max);
            assert!(
                (best - moved.material_area()).abs() < 1e-2 * moved.material_area(),
                "a part in the DXF is not where it was placed"
            );
        }

        // JSON carries the flag
        let json = crate::export_json(&parts, &result, &options);
        assert_eq!(json.matches("\"mirrored\": true").count(), 5);
    }
}
