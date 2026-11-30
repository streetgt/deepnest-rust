//! Reading drawings into nestable parts and writing nests back out.

pub mod dxf_in;
pub mod export;
pub mod model;
pub mod sheet_mirror;
pub mod svg_in;

use std::fmt;
use std::path::Path as FsPath;

pub use export::{ExportOptions, LengthUnit, export_dxf, export_json, export_svg, sheet_file_name, split_sheets};
pub use sheet_mirror::{MirrorBlock, finish_result, mirror_blocked, nest_inputs};
pub use model::{Built, Part, Path, Seg, UNITS_PER_INCH, UNITS_PER_MM, build_parts};

#[derive(Debug, Clone, PartialEq)]
pub struct ImportOptions {
    /// Maximum deviation when curves are turned into polygons, in internal units.
    pub curve_tolerance: f64,
    /// For SVG files that give no real-world size: how many of their units make an inch.
    pub scale: f64,
    /// Read the quantity from file names like `2x bracket.svg`, `bracket x2.svg` or
    /// `bracket.5.svg`.
    pub quantity_from_file_name: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions { curve_tolerance: 0.3, scale: 72.0, quantity_from_file_name: true }
    }
}

#[derive(Debug)]
pub enum ImportError {
    Io(std::io::Error),
    Parse(String),
    Unsupported(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Io(e) => write!(f, "{e}"),
            ImportError::Parse(e) => write!(f, "could not parse the file: {e}"),
            ImportError::Unsupported(ext) => {
                write!(f, "unsupported file type \"{ext}\" (SVG and DXF can be imported)")
            }
        }
    }
}

impl std::error::Error for ImportError {}

impl From<std::io::Error> for ImportError {
    fn from(e: std::io::Error) -> Self {
        ImportError::Io(e)
    }
}

/// A quantity token: `5`, `x5` or `5x` (the bare number only where `allow_bare`).
fn quantity_token(token: &str, allow_bare: bool) -> Option<usize> {
    let lower = token.to_ascii_lowercase();
    let digits = match (lower.strip_prefix('x'), lower.strip_suffix('x')) {
        (Some(rest), _) => rest,
        (_, Some(rest)) => rest,
        _ if allow_bare => lower.as_str(),
        _ => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok().filter(|q| *q > 0)
}

/// Read a quantity out of a file name. Returns it with the name that is left over.
///
/// Recognised, with `x` in either case:
/// - between dots before the extension: `bracket.5.svg`, `bracket.x5.svg`, `bracket.5x.svg`
/// - at the start of the name: `2x bracket.svg`, `x2_bracket.svg`
/// - at the end of the name: `bracket x2.svg`, `bracket-2x.svg`
///
/// At the start and end the `x` is required, so that `2024 bracket.svg` is not 2024 copies.
fn quantity_from_name(file_name: &str) -> Option<(usize, String)> {
    let stem = match file_name.rfind('.') {
        Some(dot) => &file_name[..dot],
        None => file_name,
    };
    let is_separator = |c: char| c == ' ' || c == '_' || c == '-';
    let tidy = |name: &str| name.trim_matches(|c: char| is_separator(c) || c == '.').to_string();

    if let Some(dot) = stem.rfind('.')
        && let Some(q) = quantity_token(&stem[dot + 1..], true) {
            return Some((q, tidy(&stem[..dot])));
        }
    if let Some(end) = stem.find(is_separator)
        && let Some(q) = quantity_token(&stem[..end], false) {
            return Some((q, tidy(&stem[end..])));
        }
    if let Some(start) = stem.rfind(is_separator)
        && let Some(q) = quantity_token(&stem[start + 1..], false) {
            return Some((q, tidy(&stem[..start])));
        }
    None
}

/// Import a drawing; the format is chosen by file extension.
pub fn import_file(path: &FsPath, options: &ImportOptions) -> Result<Built, ImportError> {
    let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut stem = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut quantity = None;
    if options.quantity_from_file_name
        && let Some((q, name)) = quantity_from_name(&file_name) {
            quantity = Some(q);
            // "2x bracket" is listed as "bracket"
            if !name.is_empty() {
                stem = name;
            }
        }
    let mut built = match ext.as_str() {
        "svg" => {
            let bytes = std::fs::read(path)?;
            svg_in::import_svg(&String::from_utf8_lossy(&bytes), &stem, options)?
        }
        "dxf" => dxf_in::import_dxf(path, &stem, options)?,
        other => return Err(ImportError::Unsupported(other.to_string())),
    };
    if let Some(q) = quantity {
        for part in &mut built.parts {
            part.quantity = q;
        }
    }
    Ok(built)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantity_in_file_name() {
        let q = |name: &str| quantity_from_name(name);
        let some = |n: usize, name: &str| Some((n, name.to_string()));
        // between dots
        assert_eq!(q("bracket.5.svg"), some(5, "bracket"));
        assert_eq!(q("bracket.x5.svg"), some(5, "bracket"));
        assert_eq!(q("bracket.5x.svg"), some(5, "bracket"));
        assert_eq!(q("side.panel.12.dxf"), some(12, "side.panel"));
        // at the start
        assert_eq!(q("2x Porta Lateral.dxf"), some(2, "Porta Lateral"));
        assert_eq!(q("4X G3 - Topo Frente.dxf"), some(4, "G3 - Topo Frente"));
        assert_eq!(q("x3_bracket.svg"), some(3, "bracket"));
        // at the end
        assert_eq!(q("Porta Lateral x2.dxf"), some(2, "Porta Lateral"));
        assert_eq!(q("bracket-10x.svg"), some(10, "bracket"));
        // not quantities
        assert_eq!(q("bracket.svg"), None);
        assert_eq!(q("my.bracket.svg"), None);
        assert_eq!(q("bracket.v2.svg"), None);
        assert_eq!(q("bracket.0.svg"), None);
        assert_eq!(q("x0 bracket.svg"), None);
        assert_eq!(q("2024 bracket.svg"), None);
        assert_eq!(q("bracket 2.svg"), None);
        assert_eq!(q("box 20x30.svg"), None);
        assert_eq!(q("xbox controller.svg"), None);
        assert_eq!(q("x.svg"), None);
    }
}
