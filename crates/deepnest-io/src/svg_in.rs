//! SVG import, built on `usvg` (which resolves transforms, units, `<use>`, CSS and basic
//! shapes for us).

use deepnest_core::Point;

use crate::model::{Built, Path, Seg, UNITS_PER_INCH, build_parts};
use crate::{ImportError, ImportOptions};

/// True when the root element gives its size in real-world units.
fn has_physical_size(text: &str) -> bool {
    let options = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let Ok(doc) = usvg::roxmltree::Document::parse_with_options(text, options) else {
        return false;
    };
    let root = doc.root_element();
    ["width", "height"].iter().any(|a| {
        root.attribute(*a).is_some_and(|v| {
            let v = v.trim();
            ["mm", "cm", "in", "pt", "pc"].iter().any(|u| v.ends_with(u))
        })
    })
}

fn collect(group: &usvg::Group, factor: f64, out: &mut Vec<Path>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => collect(g, factor, out),
            usvg::Node::Path(path) => {
                let ts = path.abs_transform();
                let map = |p: usvg::tiny_skia_path::Point| {
                    let (x, y) = (p.x as f64, p.y as f64);
                    Point::new(
                        (ts.sx as f64 * x + ts.kx as f64 * y + ts.tx as f64) * factor,
                        (ts.ky as f64 * x + ts.sy as f64 * y + ts.ty as f64) * factor,
                    )
                };
                let mut current: Option<Path> = None;
                for segment in path.data().segments() {
                    use usvg::tiny_skia_path::PathSegment as S;
                    match segment {
                        S::MoveTo(p) => {
                            out.extend(current.take().filter(|c| !c.segs.is_empty()));
                            current = Some(Path { start: map(p), segs: Vec::new(), closed: false });
                        }
                        S::LineTo(p) => {
                            if let Some(c) = current.as_mut() {
                                c.segs.push(Seg::Line(map(p)));
                            }
                        }
                        S::QuadTo(c1, p) => {
                            if let Some(c) = current.as_mut() {
                                c.segs.push(Seg::Quad(map(c1), map(p)));
                            }
                        }
                        S::CubicTo(c1, c2, p) => {
                            if let Some(c) = current.as_mut() {
                                c.segs.push(Seg::Cubic(map(c1), map(c2), map(p)));
                            }
                        }
                        S::Close => {
                            if let Some(mut c) = current.take() {
                                c.closed = true;
                                let start = c.start;
                                if !c.segs.is_empty() {
                                    out.push(c);
                                }
                                // a following segment without a move continues from the start
                                current = Some(Path { start, segs: Vec::new(), closed: false });
                            }
                        }
                    }
                }
                out.extend(current.take().filter(|c| !c.segs.is_empty()));
            }
            _ => {}
        }
    }
}

/// Read all paths of an SVG document, in internal units (96 per inch).
pub fn svg_paths(text: &str, options: &ImportOptions) -> Result<Vec<Path>, ImportError> {
    let opt = usvg::Options {
        // Cut files often carry outlines with neither fill nor stroke, which a renderer
        // (and usvg) would discard as invisible. Give everything a stroke.
        style_sheet: Some("path,rect,circle,ellipse,polygon,polyline,line{stroke:#000;stroke-width:1}".into()),
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(text, &opt).map_err(|e| ImportError::Parse(e.to_string()))?;

    // Without real-world units, user units are taken to be `options.scale` per inch.
    let factor = if has_physical_size(text) || options.scale <= 0.0 { 1.0 } else { UNITS_PER_INCH / options.scale };

    let mut paths = Vec::new();
    collect(tree.root(), factor, &mut paths);
    Ok(paths)
}

pub fn import_svg(text: &str, name: &str, options: &ImportOptions) -> Result<Built, ImportError> {
    let paths = svg_paths(text, options)?;
    Ok(build_parts(paths, name, options.curve_tolerance))
}
