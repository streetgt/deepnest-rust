//! Writing a finished nest as SVG, DXF or JSON.

use std::fmt::Write as _;

use deepnest_core::geom::Bounds;
use deepnest_core::{NestResult, Point};

use crate::model::{Part, Path, Seg, UNITS_PER_INCH, UNITS_PER_MM};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LengthUnit {
    Mm,
    Inch,
}

impl LengthUnit {
    /// Internal units per one of this unit.
    pub fn factor(self) -> f64 {
        match self {
            LengthUnit::Mm => UNITS_PER_MM,
            LengthUnit::Inch => UNITS_PER_INCH,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            LengthUnit::Mm => "mm",
            LengthUnit::Inch => "in",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportOptions {
    pub unit: LengthUnit,
    /// Draw the sheet outlines (green in SVG, layer `SHEET` in DXF).
    pub include_sheets: bool,
    /// Maximum deviation when curves are turned into DXF polylines, in internal units.
    pub dxf_tolerance: f64,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions { unit: LengthUnit::Mm, include_sheets: true, dxf_tolerance: 0.02 }
    }
}

/// Where every sheet of the result goes on the combined drawing: sheets are stacked
/// top to bottom with a gap of 10% of their height.
struct Layout {
    /// Translation applied to everything on sheet `i`.
    offsets: Vec<(f64, f64)>,
    width: f64,
    height: f64,
}

fn layout(parts: &[Part], result: &NestResult) -> Layout {
    let mut offsets = Vec::new();
    let mut width: f64 = 0.0;
    let mut y = 0.0;
    let count = result.sheets.len();
    for (i, sheet) in result.sheets.iter().enumerate() {
        let b: Bounds = parts[sheet.sheet_source].bounds();
        offsets.push((-b.min_x, y - b.min_y));
        width = width.max(b.width());
        y += b.height();
        if i + 1 < count {
            y += 0.1 * b.height();
        }
    }
    Layout { offsets, width, height: y }
}

fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_string() } else { s.to_string() }
}

fn path_data(path: &Path) -> String {
    let mut d = String::new();
    let _ = write!(d, "M{} {}", num(path.start.x), num(path.start.y));
    for seg in &path.segs {
        match *seg {
            Seg::Line(p) => {
                let _ = write!(d, " L{} {}", num(p.x), num(p.y));
            }
            Seg::Quad(c, p) => {
                let _ = write!(d, " Q{} {} {} {}", num(c.x), num(c.y), num(p.x), num(p.y));
            }
            Seg::Cubic(c1, c2, p) => {
                let _ = write!(
                    d,
                    " C{} {} {} {} {} {}",
                    num(c1.x),
                    num(c1.y),
                    num(c2.x),
                    num(c2.y),
                    num(p.x),
                    num(p.y)
                );
            }
        }
    }
    if path.closed {
        d.push_str(" Z");
    }
    d
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The nest as one SVG document. Part geometry keeps its original curves; each placed
/// copy is a group carrying its placement as a transform.
pub fn export_svg(parts: &[Part], result: &NestResult, options: &ExportOptions) -> String {
    let lay = layout(parts, result);
    let f = options.unit.factor();
    let unit = options.unit.suffix();
    let mut s = String::new();
    let _ = writeln!(s, r#"<?xml version="1.0" encoding="UTF-8"?>"#);
    let _ = writeln!(
        s,
        r##"<svg xmlns="http://www.w3.org/2000/svg" version="1.1" width="{}{unit}" height="{}{unit}" viewBox="0 0 {} {}" fill="none" stroke="#000000" stroke-width="1">"##,
        num(lay.width / f),
        num(lay.height / f),
        num(lay.width),
        num(lay.height),
    );
    for (i, sheet) in result.sheets.iter().enumerate() {
        let (ox, oy) = lay.offsets[i];
        let _ = writeln!(s, r#"  <g id="sheet-{}" transform="translate({} {})">"#, i + 1, num(ox), num(oy));
        if options.include_sheets {
            for path in &parts[sheet.sheet_source].paths {
                let _ = writeln!(s, r##"    <path class="sheet" stroke="#00ff00" d="{}"/>"##, path_data(path));
            }
        }
        for placement in &sheet.placements {
            let part = &parts[placement.source];
            let m = placement.motion;
            let _ = writeln!(
                s,
                r#"    <g id="part-{}" data-name="{}" transform="translate({} {}) rotate({}){}">"#,
                placement.id,
                xml_escape(&part.name),
                num(m.x),
                num(m.y),
                num(m.rotation),
                if placement.mirrored { " scale(-1 1)" } else { "" }
            );
            for path in &part.paths {
                let _ = writeln!(s, r#"      <path d="{}"/>"#, path_data(path));
            }
            s.push_str("    </g>\n");
        }
        s.push_str("  </g>\n");
    }
    s.push_str("</svg>\n");
    s
}

fn dxf_polyline(out: &mut String, points: &[Point], closed: bool, layer: &str) {
    if points.len() < 2 {
        return;
    }
    let _ = write!(out, "0\nPOLYLINE\n8\n{layer}\n66\n1\n70\n{}\n", if closed { 1 } else { 0 });
    for p in points {
        let _ = write!(out, "0\nVERTEX\n8\n{layer}\n10\n{:.6}\n20\n{:.6}\n30\n0.0\n", p.x, p.y);
    }
    let _ = write!(out, "0\nSEQEND\n8\n{layer}\n");
}

/// The nest as an ASCII DXF (R12 polylines, readable by practically everything).
/// Parts are on layer `PARTS`, sheet outlines on layer `SHEET`.
pub fn export_dxf(parts: &[Part], result: &NestResult, options: &ExportOptions) -> String {
    let lay = layout(parts, result);
    let f = options.unit.factor();
    let tol = options.dxf_tolerance.max(1e-4);
    // DXF has y up: flip around the total height so the drawing is not mirrored
    let to_dxf = |p: Point, ox: f64, oy: f64| Point::new((p.x + ox) / f, (lay.height - (p.y + oy)) / f);

    let (insunits, measurement) = match options.unit {
        LengthUnit::Mm => (4, 1),
        LengthUnit::Inch => (1, 0),
    };
    let mut s = String::new();
    let _ = write!(
        s,
        "0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1009\n9\n$INSUNITS\n70\n{insunits}\n9\n$MEASUREMENT\n70\n{measurement}\n0\nENDSEC\n"
    );
    s.push_str("0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nLAYER\n70\n2\n");
    for (name, colour) in [("PARTS", 7), ("SHEET", 3)] {
        let _ = write!(s, "0\nLAYER\n2\n{name}\n70\n0\n62\n{colour}\n6\nCONTINUOUS\n");
    }
    s.push_str("0\nENDTAB\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n");

    let emit = |s: &mut String, path: &Path, place: &dyn Fn(Point) -> Point, ox: f64, oy: f64, layer: &str| {
        let mut pts: Vec<Point> = path.map(place).flatten(tol).into_iter().map(|p| to_dxf(p, ox, oy)).collect();
        let mut closed = path.closed;
        if closed && pts.len() > 2 && pts[0].dist(pts[pts.len() - 1]) < 1e-9 {
            pts.pop();
        }
        if pts.len() < 3 {
            closed = false;
        }
        dxf_polyline(s, &pts, closed, layer);
    };

    for (i, sheet) in result.sheets.iter().enumerate() {
        let (ox, oy) = lay.offsets[i];
        if options.include_sheets {
            for path in &parts[sheet.sheet_source].paths {
                emit(&mut s, path, &|p| p, ox, oy, "SHEET");
            }
        }
        for placement in &sheet.placements {
            for path in &parts[placement.source].paths {
                emit(&mut s, path, &|p| placement.apply(p), ox, oy, "PARTS");
            }
        }
    }
    s.push_str("0\nENDSEC\n0\nEOF\n");
    s
}

/// Placement data for other tools. Lengths are in the requested unit, rotations in
/// degrees; apply "rotate about the part drawing's origin, then translate". Where
/// `mirrored` is true, negate the part's x coordinates first.
pub fn export_json(parts: &[Part], result: &NestResult, options: &ExportOptions) -> String {
    let f = options.unit.factor();
    let sheets: Vec<serde_json::Value> = result
        .sheets
        .iter()
        .map(|sheet| {
            let sp = &parts[sheet.sheet_source];
            let b = sp.bounds();
            serde_json::json!({
                "sheet": sp.name,
                "sheetIndex": sheet.sheet_source,
                "sheetInstance": sheet.sheet_instance,
                "width": b.width() / f,
                "height": b.height() / f,
                "placements": sheet.placements.iter().map(|p| serde_json::json!({
                    "id": p.id,
                    "part": parts[p.source].name,
                    "partIndex": p.source,
                    "x": p.motion.x / f,
                    "y": p.motion.y / f,
                    "rotation": p.motion.rotation,
                    "mirrored": p.mirrored,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let doc = serde_json::json!({
        "unit": options.unit.suffix(),
        "fitness": result.fitness,
        "utilisation": result.utilisation,
        "placed": result.placed,
        "total": result.total,
        "unplaced": result.unplaced,
        "mergedLength": result.merged_length / f,
        "sheets": sheets,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

/// Split a result into one result per sheet, for writing every sheet to its own file.
///
/// The statistics of each piece describe that sheet alone. The shared cut length is not
/// tracked per sheet and is reported as zero.
pub fn split_sheets(parts: &[Part], result: &NestResult) -> Vec<NestResult> {
    result
        .sheets
        .iter()
        .map(|sheet| {
            let placed_area: f64 = sheet.placements.iter().map(|p| parts[p.source].polygon.material_area()).sum();
            let sheet_area = parts[sheet.sheet_source].polygon.material_area();
            NestResult {
                fitness: result.fitness,
                sheets: vec![sheet.clone()],
                placed: sheet.placements.len(),
                total: sheet.placements.len(),
                unplaced: Vec::new(),
                placed_area,
                sheet_area,
                utilisation: if sheet_area > 0.0 { 100.0 * placed_area / sheet_area } else { 0.0 },
                merged_length: 0.0,
            }
        })
        .collect()
}

/// `nest.svg` -> `nest-2.svg` for sheet number 2.
pub fn sheet_file_name(path: &std::path::Path, number: usize) -> std::path::PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "nest".into());
    let name = match path.extension() {
        Some(ext) => format!("{stem}-{number}.{}", ext.to_string_lossy()),
        None => format!("{stem}-{number}"),
    };
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deepnest_core::{Config, nest};

    #[test]
    fn one_result_per_sheet() {
        let mut square = Part::rect_sheet(60.0, 60.0, 3);
        square.is_sheet = false;
        let parts = vec![Part::rect_sheet(100.0, 100.0, 3), square];
        let inputs = crate::nest_inputs(&parts);
        let result = nest(&inputs, Config::default(), 1).unwrap();
        assert_eq!(result.sheets.len(), 3);

        let pieces = split_sheets(&parts, &result);
        assert_eq!(pieces.len(), 3);
        for piece in &pieces {
            assert_eq!((piece.sheets.len(), piece.placed), (1, 1));
            assert!((piece.utilisation - 36.0).abs() < 1e-6);
            // a single sheet is not stacked below anything: the drawing is one sheet tall
            let svg = export_svg(&parts, piece, &ExportOptions::default());
            assert!(svg.contains(r#"viewBox="0 0 100 100""#), "{svg}");
            assert_eq!(svg.matches("<g id=\"part-").count(), 1);
        }
    }

    #[test]
    fn numbered_file_names() {
        let p = std::path::Path::new("out/nest.svg");
        assert_eq!(sheet_file_name(p, 2), std::path::Path::new("out/nest-2.svg"));
        assert_eq!(sheet_file_name(std::path::Path::new("nest"), 1), std::path::Path::new("nest-1"));
    }
}
