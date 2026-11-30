use deepnest_core::clip::intersection_area;
use deepnest_core::{Config, NestResult, PartInput, PlacementType, Point, Polygon, nest};

fn part(polygon: Polygon, quantity: usize) -> PartInput {
    PartInput { polygon, quantity, is_sheet: false }
}

fn sheet(w: f64, h: f64, quantity: usize) -> PartInput {
    PartInput { polygon: Polygon::rect(0.0, 0.0, w, h), quantity, is_sheet: true }
}

/// Every placed part lies on its sheet and no two parts on a sheet overlap.
fn assert_valid(parts: &[PartInput], result: &NestResult, spacing: f64) {
    for s in &result.sheets {
        let sheet_poly = &parts[s.sheet_source].polygon;
        let placed: Vec<Polygon> =
            s.placements.iter().map(|p| parts[p.source].polygon.transformed(&p.motion)).collect();
        for (i, a) in placed.iter().enumerate() {
            let inside = intersection_area(a, sheet_poly);
            assert!(
                (inside - a.material_area()).abs() < 1e-3 * a.material_area().max(1.0),
                "part {i} sticks out of the sheet: {inside} of {}",
                a.material_area()
            );
            for (j, b) in placed.iter().enumerate().skip(i + 1) {
                let overlap = intersection_area(a, b);
                assert!(overlap < 1e-3 * a.material_area().min(b.material_area()).max(1.0), "parts {i} and {j} overlap by {overlap}");
            }
        }
    }
    let _ = spacing;
}

fn l_shape(size: f64, arm: f64) -> Polygon {
    Polygon::new(vec![
        Point::new(0.0, 0.0),
        Point::new(size, 0.0),
        Point::new(size, arm),
        Point::new(arm, arm),
        Point::new(arm, size),
        Point::new(0.0, size),
    ])
}

fn circle(r: f64, n: usize) -> Polygon {
    Polygon::new(
        (0..n)
            .map(|i| {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                Point::new(r * a.cos(), r * a.sin())
            })
            .collect(),
    )
}

#[test]
fn four_squares_fill_a_sheet_exactly() {
    let parts = vec![sheet(100.0, 100.0, 1), part(Polygon::rect(0.0, 0.0, 50.0, 50.0), 4)];
    let r = nest(&parts, Config::default(), 1).unwrap();
    assert_eq!(r.placed, 4);
    assert_eq!(r.sheets.len(), 1);
    assert!((r.utilisation - 100.0).abs() < 1e-6);
    assert_valid(&parts, &r, 0.0);
}

#[test]
fn two_half_sheets_fit_exactly() {
    // issue 137 of the original: two 500x1000 parts on a 1000x1000 sheet
    let parts = vec![sheet(1000.0, 1000.0, 1), part(Polygon::rect(0.0, 0.0, 500.0, 1000.0), 2)];
    let r = nest(&parts, Config::default(), 1).unwrap();
    assert_eq!(r.placed, 2, "{r:?}");
    assert_valid(&parts, &r, 0.0);
}

#[test]
fn overflow_goes_to_the_next_sheet() {
    let parts = vec![sheet(100.0, 100.0, 3), part(Polygon::rect(0.0, 0.0, 60.0, 60.0), 3)];
    let r = nest(&parts, Config::default(), 1).unwrap();
    assert_eq!(r.placed, 3);
    assert_eq!(r.sheets.len(), 3);
    assert_valid(&parts, &r, 0.0);
}

#[test]
fn parts_that_do_not_fit_are_reported() {
    let parts = vec![sheet(100.0, 100.0, 1), part(Polygon::rect(0.0, 0.0, 60.0, 60.0), 2)];
    let r = nest(&parts, Config::default(), 1).unwrap();
    assert_eq!(r.placed, 1);
    assert_eq!(r.unplaced.len(), 1);
}

#[test]
fn rotation_is_used_when_needed() {
    // a 90x20 strip only fits the 30x100 sheet when turned
    let parts = vec![sheet(30.0, 100.0, 1), part(Polygon::rect(0.0, 0.0, 90.0, 20.0), 1)];
    let r = nest(&parts, Config::default(), 1).unwrap();
    assert_eq!(r.placed, 1);
    assert_valid(&parts, &r, 0.0);
}

#[test]
fn irregular_parts_do_not_overlap() {
    let parts = vec![
        sheet(300.0, 200.0, 2),
        part(l_shape(80.0, 25.0), 6),
        part(circle(22.0, 40), 6),
        part(Polygon::new(vec![Point::new(0.0, 0.0), Point::new(70.0, 0.0), Point::new(0.0, 50.0)]), 6),
    ];
    for placement_type in [PlacementType::Gravity, PlacementType::Box, PlacementType::ConvexHull] {
        let config = Config { placement_type, ..Config::default() };
        let r = nest(&parts, config, 3).unwrap();
        assert_eq!(r.placed, 18, "{placement_type:?}");
        assert_valid(&parts, &r, 0.0);
    }
}

#[test]
fn small_parts_go_into_holes() {
    let mut frame = Polygon::rect(0.0, 0.0, 100.0, 100.0);
    frame.holes.push(Polygon::rect(15.0, 15.0, 70.0, 70.0).outer);
    let parts = vec![sheet(100.0, 100.0, 1), part(frame, 1), part(Polygon::rect(0.0, 0.0, 30.0, 30.0), 4)];
    let r = nest(&parts, Config::default(), 1).unwrap();
    assert_eq!(r.placed, 5, "{r:?}");
    assert_eq!(r.sheets.len(), 1);
    assert_valid(&parts, &r, 0.0);
}

#[test]
fn spacing_is_respected() {
    let spacing = 4.0;
    let parts = vec![sheet(200.0, 200.0, 1), part(circle(20.0, 32), 9), part(l_shape(60.0, 20.0), 4)];
    let config = Config { spacing, ..Config::default() };
    let r = nest(&parts, config, 2).unwrap();
    assert!(r.placed >= 10);
    assert_valid(&parts, &r, spacing);
    // minimum vertex-to-outline distance between any two parts
    for s in &r.sheets {
        let placed: Vec<Polygon> =
            s.placements.iter().map(|p| parts[p.source].polygon.transformed(&p.motion)).collect();
        for (i, a) in placed.iter().enumerate() {
            for (j, b) in placed.iter().enumerate() {
                if i == j {
                    continue;
                }
                for p in &a.outer {
                    for k in 0..b.outer.len() {
                        let d = deepnest_core::geom::seg_dist2(*p, b.outer[k], b.outer[(k + 1) % b.outer.len()]).sqrt();
                        assert!(d > spacing - 0.05, "parts {i} and {j} are only {d} apart");
                    }
                }
            }
        }
    }
}

#[test]
fn irregular_sheet() {
    // L-shaped sheet
    let parts = vec![
        PartInput { polygon: l_shape(200.0, 80.0), quantity: 1, is_sheet: true },
        part(Polygon::rect(0.0, 0.0, 70.0, 40.0), 5),
    ];
    let r = nest(&parts, Config::default(), 2).unwrap();
    assert_eq!(r.placed, 5, "{r:?}");
    assert_valid(&parts, &r, 0.0);
}

#[test]
fn same_seed_same_result() {
    let parts = vec![sheet(300.0, 200.0, 2), part(l_shape(80.0, 25.0), 6), part(circle(22.0, 24), 6)];
    let a = nest(&parts, Config::default(), 3).unwrap();
    let b = nest(&parts, Config::default(), 3).unwrap();
    assert_eq!(a, b);
}
