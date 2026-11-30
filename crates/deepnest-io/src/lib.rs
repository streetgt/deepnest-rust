//! Reading drawings into nestable parts and writing nests back out.

pub mod dxf_in;
pub mod export;
pub mod model;
pub mod svg_in;

use std::fmt;
use std::path::Path as FsPath;

pub use export::{ExportOptions, LengthUnit, export_dxf, export_json, export_svg, sheet_file_name, split_sheets};
pub use model::{Built, Part, Path, Seg, UNITS_PER_INCH, UNITS_PER_MM, build_parts};

#[derive(Debug, Clone, PartialEq)]
pub struct ImportOptions {
    /// Maximum deviation when curves are turned into polygons, in internal units.
    pub curve_tolerance: f64,
    /// For SVG files that give no real-world size: how many of their units make an inch.
    pub scale: f64,
    /// Read the quantity from file names like `bracket.5.svg`.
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

/// `bracket.5.svg` -> 5
fn quantity_from_name(file_name: &str) -> Option<usize> {
    let pieces: Vec<&str> = file_name.split('.').collect();
    if pieces.len() < 3 {
        return None;
    }
    pieces[pieces.len() - 2].parse::<usize>().ok().filter(|q| *q > 0)
}

/// Import a drawing; the format is chosen by file extension.
pub fn import_file(path: &FsPath, options: &ImportOptions) -> Result<Built, ImportError> {
    let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let quantity = if options.quantity_from_file_name { quantity_from_name(&file_name) } else { None };
    let mut stem = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if quantity.is_some() {
        // drop the ".5" of "bracket.5"
        if let Some(dot) = stem.rfind('.') {
            stem.truncate(dot);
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
        assert_eq!(quantity_from_name("bracket.5.svg"), Some(5));
        assert_eq!(quantity_from_name("bracket.svg"), None);
        assert_eq!(quantity_from_name("my.bracket.svg"), None);
    }
}
