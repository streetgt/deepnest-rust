//! Command line front end: nest drawings without opening the app.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use deepnest_core::{Config, Nester, PartInput, PlacementType};
use deepnest_io::{ExportOptions, ImportOptions, LengthUnit, Part, UNITS_PER_INCH, UNITS_PER_MM};

const HELP: &str = "\
deepnest-cli - nest parts on sheets

USAGE:
    deepnest-cli [OPTIONS] <FILE>...

    Every closed outline in the given SVG / DXF files becomes a part.

SHEETS (at least one is needed):
    -s, --sheet <WxH[unit][:N]>   Rectangular sheet, e.g. 600x400mm or 24x12in:3 (three sheets)
        --sheet-file <FILE>       Use the outlines in this file as sheets

OUTPUT:
    -o, --output <FILE>           Where to write the nest; .svg, .dxf or .json. May be repeated.
        --no-sheet-outline        Leave the sheet outline out of the exported drawing
        --split-sheets            Write one file per sheet: nest-1.svg, nest-2.svg, ...
    -u, --unit <mm|in>            Unit for lengths without one, and for the output [default: mm]

NESTING:
        --mirror                  Mirror all parts (flip left to right) before nesting
    -q, --quantity <N>            Copies of every part [default: 1, or from file names
                                  like '2x part.svg', 'part x2.svg' or 'part.5.svg']
        --spacing <LEN>           Minimum gap between parts [default: 0]
    -r, --rotations <N>           Orientations to try per part [default: 4]
    -p, --placement <TYPE>        gravity | box | hull [default: gravity]
    -g, --generations <N>         Generations of the genetic algorithm to run [default: 5]
    -t, --time <SECONDS>          Stop after this many seconds instead (finishes the generation)
        --tolerance <LEN>         Curve approximation tolerance [default: 0.08mm]
        --population <N>          Layouts per generation [default: 10]
        --mutation <PERCENT>      Mutation rate [default: 10]
        --no-merge                Do not reward shared cut lines
        --simplify                Nest convex hulls instead of true outlines (fast, wasteful)
        --scale <N>               Units per inch of SVG files without real-world size [default: 72]
        --seed <N>                Random seed, for reproducible results
    -h, --help                    Show this text
    -V, --version                 Show the version
";

struct Args {
    files: Vec<PathBuf>,
    sheets: Vec<(f64, f64, usize)>,
    sheet_files: Vec<PathBuf>,
    outputs: Vec<PathBuf>,
    quantity: Option<usize>,
    generations: usize,
    time: Option<f64>,
    unit: LengthUnit,
    include_sheets: bool,
    split_sheets: bool,
    mirror: bool,
    config: Config,
    scale: f64,
}

/// Parse a length like `3mm`, `0.5in`, `12px`; a bare number is in `default_unit`.
fn parse_length(text: &str, default_unit: LengthUnit) -> Result<f64, String> {
    let t = text.trim();
    let split = t.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(t.len());
    let (number, unit) = t.split_at(split);
    let value: f64 = number.trim().parse().map_err(|_| format!("\"{text}\" is not a length"))?;
    let factor = match unit.trim().to_lowercase().as_str() {
        "" => default_unit.factor(),
        "mm" => UNITS_PER_MM,
        "cm" => UNITS_PER_MM * 10.0,
        "m" => UNITS_PER_MM * 1000.0,
        "in" | "inch" => UNITS_PER_INCH,
        "px" => 1.0,
        other => return Err(format!("unknown unit \"{other}\" in \"{text}\"")),
    };
    Ok(value * factor)
}

/// `600x400mm:3` -> (width, height, quantity)
fn parse_sheet(text: &str, default_unit: LengthUnit) -> Result<(f64, f64, usize), String> {
    let (size, quantity) = match text.rsplit_once(':') {
        Some((s, q)) => (s, q.parse::<usize>().map_err(|_| format!("bad sheet count in \"{text}\""))?),
        None => (text, 1),
    };
    let (w, h) = size
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("sheet \"{text}\" should look like 600x400mm"))?;
    // a unit on the height applies to the width too: 600x400mm
    let unit_suffix: String = h.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    let w = if w.chars().any(|c| c.is_ascii_alphabetic()) { w.to_string() } else { format!("{w}{unit_suffix}") };
    let (w, h) = (parse_length(&w, default_unit)?, parse_length(h, default_unit)?);
    if w <= 0.0 || h <= 0.0 || quantity == 0 {
        return Err(format!("sheet \"{text}\" has no area"));
    }
    Ok((w, h, quantity))
}

fn parse_args() -> Result<Option<Args>, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    if raw.iter().any(|a| a == "-V" || a == "--version") {
        println!("deepnest-cli {}", env!("CARGO_PKG_VERSION"));
        std::process::exit(0);
    }
    if raw.is_empty() || raw.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(None);
    }
    // the unit decides how later lengths are read, so find it first
    let mut unit = LengthUnit::Mm;
    for pair in raw.windows(2) {
        if pair[0] == "-u" || pair[0] == "--unit" {
            unit = match pair[1].as_str() {
                "mm" => LengthUnit::Mm,
                "in" | "inch" => LengthUnit::Inch,
                other => return Err(format!("unknown unit \"{other}\" (mm or in)")),
            };
        }
    }

    let mut args = Args {
        files: Vec::new(),
        sheets: Vec::new(),
        sheet_files: Vec::new(),
        outputs: Vec::new(),
        quantity: None,
        generations: 5,
        time: None,
        unit,
        include_sheets: true,
        split_sheets: false,
        mirror: false,
        config: Config::default(),
        scale: 72.0,
    };

    let mut it = raw.into_iter();
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        fn number<T: std::str::FromStr>(name: &str, v: String) -> Result<T, String> {
            v.parse::<T>().map_err(|_| format!("\"{v}\" is not a valid value for {name}"))
        }
        match arg.as_str() {
            "-s" | "--sheet" => args.sheets.push(parse_sheet(&value("--sheet")?, unit)?),
            "--sheet-file" => args.sheet_files.push(PathBuf::from(value("--sheet-file")?)),
            "-o" | "--output" => args.outputs.push(PathBuf::from(value("--output")?)),
            "--no-sheet-outline" => args.include_sheets = false,
            "--split-sheets" => args.split_sheets = true,
            "--mirror" => args.mirror = true,
            "-u" | "--unit" => {
                value("--unit")?;
            }
            "-q" | "--quantity" => args.quantity = Some(number("--quantity", value("--quantity")?)?),
            "--spacing" => args.config.spacing = parse_length(&value("--spacing")?, unit)?,
            "-r" | "--rotations" => args.config.rotations = number("--rotations", value("--rotations")?)?,
            "-p" | "--placement" => {
                args.config.placement_type = match value("--placement")?.as_str() {
                    "gravity" => PlacementType::Gravity,
                    "box" => PlacementType::Box,
                    "hull" | "convexhull" | "squeeze" => PlacementType::ConvexHull,
                    other => return Err(format!("unknown placement type \"{other}\"")),
                }
            }
            "-g" | "--generations" => args.generations = number("--generations", value("--generations")?)?,
            "-t" | "--time" => args.time = Some(number("--time", value("--time")?)?),
            "--tolerance" => args.config.curve_tolerance = parse_length(&value("--tolerance")?, unit)?,
            "--population" => args.config.population_size = number("--population", value("--population")?)?,
            "--mutation" => args.config.mutation_rate = number("--mutation", value("--mutation")?)?,
            "--no-merge" => args.config.merge_lines = false,
            "--simplify" => args.config.simplify = true,
            "--scale" => args.scale = number("--scale", value("--scale")?)?,
            "--seed" => args.config.seed = number("--seed", value("--seed")?)?,
            other if other.starts_with('-') && other.len() > 1 => return Err(format!("unknown option {other}")),
            _ => args.files.push(PathBuf::from(arg)),
        }
    }
    if args.files.is_empty() {
        return Err("no input files given".into());
    }
    if args.config.rotations == 0 {
        return Err("--rotations must be at least 1".into());
    }
    Ok(Some(args))
}

fn run() -> Result<(), String> {
    let Some(args) = parse_args()? else {
        print!("{HELP}");
        return Ok(());
    };
    let import = ImportOptions {
        curve_tolerance: args.config.curve_tolerance,
        scale: args.scale,
        quantity_from_file_name: args.quantity.is_none(),
    };
    let unit = args.unit;
    let f = unit.factor();
    let u = unit.suffix();

    let mut parts: Vec<Part> = Vec::new();
    for (i, (w, h, quantity)) in args.sheets.iter().enumerate() {
        let mut sheet = Part::rect_sheet(*w, *h, *quantity);
        sheet.name = format!("sheet {}", i + 1);
        parts.push(sheet);
    }
    for (files, is_sheet) in [(&args.sheet_files, true), (&args.files, false)] {
        for file in files {
            let built = deepnest_io::import_file(file, &import).map_err(|e| format!("{}: {e}", file.display()))?;
            if built.parts.is_empty() {
                eprintln!("warning: {} contains no closed outlines", file.display());
            }
            if built.stray_paths > 0 {
                eprintln!("warning: {}: {} open path(s) belong to no part and are ignored", file.display(), built.stray_paths);
            }
            for mut part in built.parts {
                part.is_sheet = is_sheet;
                if args.mirror && !is_sheet {
                    part.mirror();
                }
                if let (Some(q), false) = (args.quantity, is_sheet) {
                    part.quantity = q;
                }
                parts.push(part);
            }
        }
    }

    let n_parts: usize = parts.iter().filter(|p| !p.is_sheet).map(|p| p.quantity).sum();
    let n_sheets: usize = parts.iter().filter(|p| p.is_sheet).map(|p| p.quantity).sum();
    eprintln!("nesting {n_parts} part(s) on up to {n_sheets} sheet(s)");

    let inputs: Vec<PartInput> = parts
        .iter()
        .map(|p| PartInput { polygon: p.polygon.clone(), quantity: p.quantity, is_sheet: p.is_sheet })
        .collect();
    let mut nester = Nester::new(&inputs, args.config.clone()).map_err(|e| e.to_string())?;
    for &skipped in &nester.skipped {
        eprintln!("warning: \"{}\" is too small for the chosen spacing/tolerance and is left out", parts[skipped].name);
    }

    let started = Instant::now();
    let cancel = AtomicBool::new(false);
    let deadline = args.time.map(Duration::from_secs_f64);
    loop {
        let improved = nester.step(&cancel);
        if improved {
            let best = nester.best().unwrap();
            eprintln!(
                "  generation {:>3}: {}/{} placed, {} sheet(s), {:.1}% used  [{:.1}s]",
                nester.generation(),
                best.placed,
                best.total,
                best.sheets.len(),
                best.utilisation,
                started.elapsed().as_secs_f64()
            );
        }
        let done = match deadline {
            Some(limit) => started.elapsed() >= limit,
            None => nester.generation() >= args.generations.max(1),
        };
        if done {
            break;
        }
    }

    let best = nester.best().ok_or("no layout was found")?.clone();
    println!("placed:       {} of {}", best.placed, best.total);
    println!("sheets used:  {}", best.sheets.len());
    println!("utilisation:  {:.2}%", best.utilisation);
    if args.config.merge_lines {
        println!("shared cuts:  {:.1}{u}", best.merged_length / f);
    }
    println!("layouts tried: {} in {:.1}s", nester.evaluated(), started.elapsed().as_secs_f64());
    if best.placed < best.total {
        eprintln!("warning: {} part(s) did not fit on the available sheets", best.total - best.placed);
    }

    let export = ExportOptions { unit, include_sheets: args.include_sheets, ..ExportOptions::default() };
    // one piece per file: the whole nest, or each sheet on its own
    let pieces: Vec<(Option<usize>, deepnest_core::NestResult)> = if args.split_sheets {
        deepnest_io::split_sheets(&parts, &best).into_iter().enumerate().map(|(i, r)| (Some(i + 1), r)).collect()
    } else {
        vec![(None, best.clone())]
    };
    for output in &args.outputs {
        let ext = output.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        for (number, piece) in &pieces {
            let text = match ext.as_str() {
                "svg" => deepnest_io::export_svg(&parts, piece, &export),
                "dxf" => deepnest_io::export_dxf(&parts, piece, &export),
                "json" => deepnest_io::export_json(&parts, piece, &export),
                other => return Err(format!("cannot export \"{other}\" files (use .svg, .dxf or .json)")),
            };
            let file = match number {
                Some(n) => deepnest_io::sheet_file_name(output, *n),
                None => output.clone(),
            };
            std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
            println!("wrote {}", file.display());
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths() {
        assert!((parse_length("25.4mm", LengthUnit::Inch).unwrap() - 96.0).abs() < 1e-9);
        assert!((parse_length("2", LengthUnit::Inch).unwrap() - 192.0).abs() < 1e-9);
        assert!(parse_length("3 parsecs", LengthUnit::Mm).is_err());
    }

    #[test]
    fn sheets() {
        let (w, h, q) = parse_sheet("24x12in:3", LengthUnit::Mm).unwrap();
        assert_eq!((w, h, q), (24.0 * 96.0, 12.0 * 96.0, 3));
        let (w, h, q) = parse_sheet("254x127", LengthUnit::Mm).unwrap();
        assert!((w - 960.0).abs() < 1e-9 && (h - 480.0).abs() < 1e-9 && q == 1);
        assert!(parse_sheet("600", LengthUnit::Mm).is_err());
    }
}
