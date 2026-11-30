use std::path::PathBuf;

use deepnest_core::clip::intersection_area;
use deepnest_core::{Config, NestResult, PartInput, Polygon, nest};
use deepnest_io::{ImportOptions, Part, UNITS_PER_MM, import_file};

fn asset(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets").join(name)
}

fn load(name: &str) -> Vec<Part> {
    import_file(&asset(name), &ImportOptions::default()).unwrap().parts
}

fn inputs(parts: &[Part]) -> Vec<PartInput> {
    parts.iter().map(|p| PartInput { polygon: p.polygon.clone(), quantity: p.quantity, is_sheet: p.is_sheet }).collect()
}

/// Largest overlap between any two placed parts, relative to the smaller part.
fn worst_overlap(parts: &[Part], result: &NestResult) -> f64 {
    let mut worst: f64 = 0.0;
    for s in &result.sheets {
        let placed: Vec<Polygon> = s.placements.iter().map(|p| parts[p.source].polygon.transformed(&p.motion)).collect();
        for (i, a) in placed.iter().enumerate() {
            for b in placed.iter().skip(i + 1) {
                let o = intersection_area(a, b) / a.material_area().min(b.material_area());
                worst = worst.max(o);
            }
        }
    }
    worst
}

#[test]
fn letters_nest_without_overlap() {
    let mut parts = load("henny-penny.svg");
    assert_eq!(parts.len(), 27);
    let total: f64 = parts.iter().map(|p| p.polygon.material_area()).sum();
    eprintln!("material area {:.0} mm2", total / UNITS_PER_MM / UNITS_PER_MM);
    parts.insert(0, Part::rect_sheet(185.0 * UNITS_PER_MM, 110.0 * UNITS_PER_MM, 2));
    for p in parts.iter_mut().filter(|p| !p.is_sheet) {
        p.quantity = 2;
    }
    let result = nest(&inputs(&parts), Config::default(), 10).unwrap();
    assert_eq!(result.placed, 54);
    eprintln!("utilisation {:.1}% on {} sheets", result.utilisation, result.sheets.len());
    let worst = worst_overlap(&parts, &result);
    assert!(worst < 1e-3, "parts overlap by {:.2}% of the smaller part", worst * 100.0);
    // everything stays on its sheet
    for s in &result.sheets {
        let sheet = &parts[s.sheet_source].polygon;
        for p in &s.placements {
            let placed = parts[p.source].polygon.transformed(&p.motion);
            let inside = intersection_area(&placed, sheet);
            assert!((inside - placed.material_area()).abs() < 1e-3 * placed.material_area(), "{} leaves the sheet", parts[p.source].name);
        }
    }
}

#[test]
fn exact_fit_from_files() {
    // two 500x1000 parts fill a 1000x1000 sheet completely
    let mut parts = load("issue-137/two-500x1000.svg");
    let mut sheet = load("issue-137/box-1000x1000.svg");
    assert_eq!((parts.len(), sheet.len()), (2, 1));
    sheet[0].is_sheet = true;
    parts.extend(sheet);
    let result = nest(&inputs(&parts), Config::default(), 1).unwrap();
    assert_eq!(result.placed, 2);
    assert!((result.utilisation - 100.0).abs() < 1e-6);
}

#[test]
fn island_inside_a_hole_is_its_own_part() {
    let parts = load("islands/frame-with-island.svg");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts.iter().filter(|p| p.polygon.holes.len() == 1).count(), 1);
}

#[test]
fn physical_units_are_respected() {
    let parts = load("svg-precision/box-1000mm.svg");
    assert_eq!(parts.len(), 1);
    let b = parts[0].bounds();
    assert!((b.width() / UNITS_PER_MM - 1000.0).abs() < 0.01, "{}", b.width() / UNITS_PER_MM);
}

#[test]
fn dxf_round_trip() {
    let mut parts = load("issue-160/rounded-holes.svg");
    assert!(!parts.is_empty());
    let holes: usize = parts.iter().map(|p| p.polygon.holes.len()).sum();
    let area: f64 = parts.iter().map(|p| p.polygon.material_area()).sum();
    let b = parts.iter().fold(deepnest_core::Bounds::EMPTY, |acc, p| acc.union(&p.bounds()));
    parts.insert(0, Part::rect_sheet(b.width() * 3.0, b.height() * 3.0, 1));
    let result = nest(&inputs(&parts), Config::default(), 1).unwrap();
    assert_eq!(result.placed, result.total);

    let options = deepnest_io::ExportOptions { include_sheets: false, ..Default::default() };
    let file = std::env::temp_dir().join(format!("deepnest-round-trip-{}.dxf", std::process::id()));
    std::fs::write(&file, deepnest_io::export_dxf(&parts, &result, &options)).unwrap();
    let back = import_file(&file, &ImportOptions::default());
    let _ = std::fs::remove_file(&file);
    let back = back.unwrap().parts;

    assert_eq!(back.len(), parts.len() - 1);
    assert_eq!(back.iter().map(|p| p.polygon.holes.len()).sum::<usize>(), holes);
    let area_back: f64 = back.iter().map(|p| p.polygon.material_area()).sum();
    assert!((area_back - area).abs() < 2e-3 * area, "{area_back} vs {area}");
}

#[test]
fn svg_export_can_be_imported_again() {
    let mut parts = load("mrs-saint-delafield.svg");
    let count = parts.len();
    let area: f64 = parts.iter().map(|p| p.polygon.material_area()).sum();
    let b = parts.iter().fold(deepnest_core::Bounds::EMPTY, |acc, p| acc.union(&p.bounds()));
    parts.insert(0, Part::rect_sheet(b.width().max(b.height()) * 2.0, b.width().max(b.height()) * 2.0, 1));
    let result = nest(&inputs(&parts), Config::default(), 1).unwrap();
    assert_eq!(result.placed, result.total);
    let options = deepnest_io::ExportOptions { include_sheets: false, ..Default::default() };
    let svg = deepnest_io::export_svg(&parts, &result, &options);
    let back = deepnest_io::svg_in::import_svg(&svg, "back", &ImportOptions::default()).unwrap().parts;
    assert_eq!(back.len(), count);
    let area_back: f64 = back.iter().map(|p| p.polygon.material_area()).sum();
    assert!((area_back - area).abs() < 1e-3 * area, "{area_back} vs {area}");
}
