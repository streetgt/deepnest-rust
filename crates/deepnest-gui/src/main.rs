//! Deepnest desktop application.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod canvas;
mod worker;

use std::path::PathBuf;
use std::sync::Arc;

use deepnest_core::{Config, NestResult, PlacementType};
use deepnest_io::{ExportOptions, ImportOptions, LengthUnit, Part, UNITS_PER_MM};
use eframe::egui;
use serde::{Deserialize, Serialize};

use canvas::{Camera, PartShape};
use worker::{Job, Update};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Unit {
    Mm,
    Inch,
}

impl Unit {
    fn length(self) -> LengthUnit {
        match self {
            Unit::Mm => LengthUnit::Mm,
            Unit::Inch => LengthUnit::Inch,
        }
    }

    fn factor(self) -> f64 {
        self.length().factor()
    }

    fn suffix(self) -> &'static str {
        self.length().suffix()
    }
}

/// Everything the user can tune; remembered between sessions. Lengths are in internal
/// units (96 per inch) and shown in the chosen unit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    unit: Unit,
    config: Config,
    /// Units per inch for SVG files without real-world size.
    svg_scale: f64,
    quantity_from_file_name: bool,
    export_sheet_outline: bool,
    /// Write every sheet to its own numbered file.
    export_split_sheets: bool,
    sheet_width: f64,
    sheet_height: f64,
    sheet_quantity: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            unit: Unit::Mm,
            config: Config::default(),
            svg_scale: 72.0,
            quantity_from_file_name: true,
            export_sheet_outline: true,
            export_split_sheets: false,
            sheet_width: 600.0 * UNITS_PER_MM,
            sheet_height: 400.0 * UNITS_PER_MM,
            sheet_quantity: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Parts,
    Nest,
}

struct App {
    settings: Settings,
    parts: Vec<Part>,
    shapes: Vec<PartShape>,
    selected: Option<usize>,
    view: View,

    job: Option<Job>,
    /// Parts as they were when the nest was started; results index into this.
    nest_parts: Arc<Vec<Part>>,
    nest_shapes: Vec<PartShape>,
    results: Vec<NestResult>,
    shown_result: usize,
    generation: usize,
    evaluated: usize,

    nest_camera: Camera,
    show_sheet_dialog: bool,
    /// Sheet whose mirroring is waiting for the user to confirm the warning.
    confirm_sheet_mirror: Option<usize>,
    /// Start nesting as soon as the window is up (`--start` on the command line).
    start_pending: bool,
    status: String,
    error: Option<String>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let settings = cc.storage.and_then(|s| eframe::get_value::<Settings>(s, "settings")).unwrap_or_default();
        let mut app = App {
            settings,
            parts: Vec::new(),
            shapes: Vec::new(),
            selected: None,
            view: View::Parts,
            job: None,
            nest_parts: Arc::new(Vec::new()),
            nest_shapes: Vec::new(),
            results: Vec::new(),
            shown_result: 0,
            generation: 0,
            evaluated: 0,
            nest_camera: Camera::default(),
            show_sheet_dialog: false,
            confirm_sheet_mirror: None,
            start_pending: startup.start,
            status: "Import SVG or DXF files, add a sheet, then press Start nest.".into(),
            error: None,
        };
        for (width, height, quantity) in startup.sheets {
            let mut sheet = Part::rect_sheet(width * UNITS_PER_MM, height * UNITS_PER_MM, quantity);
            sheet.name = format!("Sheet {width:.0} × {height:.0} mm");
            app.add_part(sheet);
        }
        if !startup.files.is_empty() {
            app.import(startup.files);
        }
        app
    }

    fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|j| !j.finished)
    }

    fn add_part(&mut self, part: Part) {
        self.shapes.push(PartShape::new(&part));
        self.parts.push(part);
    }

    fn import(&mut self, paths: Vec<PathBuf>) {
        let options = ImportOptions {
            curve_tolerance: self.settings.config.curve_tolerance,
            scale: self.settings.svg_scale,
            quantity_from_file_name: self.settings.quantity_from_file_name,
        };
        let mut imported = 0;
        let mut problems = Vec::new();
        for path in paths {
            match deepnest_io::import_file(&path, &options) {
                Ok(built) => {
                    if built.parts.is_empty() {
                        problems.push(format!("{}: no closed outlines found", path.display()));
                    }
                    imported += built.parts.len();
                    for part in built.parts {
                        self.add_part(part);
                    }
                }
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
        if imported > 0 {
            self.status = format!("Imported {imported} part(s).");
            self.view = View::Parts;
        }
        if !problems.is_empty() {
            self.error = Some(problems.join("\n"));
        }
    }

    fn import_dialog(&mut self) {
        let files = rfd::FileDialog::new()
            .set_title("Import parts")
            .add_filter("Drawings", &["svg", "dxf"])
            .add_filter("SVG", &["svg"])
            .add_filter("DXF", &["dxf"])
            .pick_files();
        if let Some(files) = files {
            self.import(files);
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        if self.running() {
            return;
        }
        let parts = Arc::new(self.parts.clone());
        match Job::start(parts.clone(), self.settings.config.clone(), ctx.clone()) {
            Ok(job) => {
                self.job = Some(job);
                self.nest_shapes = self.shapes.clone();
                self.nest_parts = parts;
                self.results.clear();
                self.shown_result = 0;
                self.generation = 0;
                self.evaluated = 0;
                self.nest_camera = Camera::default();
                self.view = View::Nest;
                self.status = "Nesting…".into();
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn stop(&mut self) {
        if let Some(job) = &self.job {
            job.stop();
        }
    }

    fn poll(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        for update in job.drain() {
            match update {
                Update::Progress { generation, evaluated, results, skipped } => {
                    let following_best = self.shown_result == 0;
                    self.generation = generation;
                    self.evaluated = evaluated;
                    if !results.is_empty() {
                        self.results = results;
                    }
                    if following_best || self.shown_result >= self.results.len() {
                        self.shown_result = 0;
                    }
                    if !skipped.is_empty() {
                        let names: Vec<&str> = skipped.iter().map(|&i| self.nest_parts[i].name.as_str()).collect();
                        self.error = Some(format!(
                            "Left out (too small for the chosen spacing / tolerance): {}",
                            names.join(", ")
                        ));
                    }
                }
                Update::Finished => {
                    job.finished = true;
                    self.status = match self.results.first() {
                        Some(best) => format!(
                            "Stopped. Best layout: {} of {} parts on {} sheet(s).",
                            best.placed,
                            best.total,
                            best.sheets.len()
                        ),
                        None => "Stopped.".into(),
                    };
                }
            }
        }
    }

    fn export(&mut self, kind: &str) {
        let Some(result) = self.results.get(self.shown_result) else { return };
        let options = ExportOptions {
            unit: self.settings.unit.length(),
            include_sheets: self.settings.export_sheet_outline,
            ..ExportOptions::default()
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Export nest")
            .add_filter(kind.to_uppercase(), &[kind])
            .set_file_name(format!("nest.{kind}"))
            .save_file()
        else {
            return;
        };
        let write = |file: &std::path::Path, piece: &NestResult| {
            let text = match kind {
                "svg" => deepnest_io::export_svg(&self.nest_parts, piece, &options),
                "dxf" => deepnest_io::export_dxf(&self.nest_parts, piece, &options),
                _ => deepnest_io::export_json(&self.nest_parts, piece, &options),
            };
            std::fs::write(file, text).map_err(|e| format!("{}: {e}", file.display()))
        };
        let outcome = if self.settings.export_split_sheets {
            let pieces = deepnest_io::split_sheets(&self.nest_parts, result);
            let first = deepnest_io::sheet_file_name(&path, 1);
            pieces
                .iter()
                .enumerate()
                .try_for_each(|(i, piece)| write(&deepnest_io::sheet_file_name(&path, i + 1), piece))
                .map(|()| match pieces.len() {
                    1 => format!("Exported {}", first.display()),
                    n => format!("Exported {n} files: {} … {}", first.display(), deepnest_io::sheet_file_name(&path, n).display()),
                })
        } else {
            write(&path, result).map(|()| format!("Exported {}", path.display()))
        };
        match outcome {
            Ok(message) => self.status = message,
            Err(e) => self.error = Some(e),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let running = self.running();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                if ui.button("📂 Import…").on_hover_text("Add parts from SVG or DXF files (or drop files on the window)").clicked() {
                    self.import_dialog();
                }
                if ui.button("➕ Add sheet…").clicked() {
                    self.show_sheet_dialog = true;
                }
            });
            ui.separator();
            if running {
                if ui.button("⏹ Stop nest").clicked() {
                    self.stop();
                }
                ui.spinner();
            } else if ui
                .add_enabled(!self.parts.is_empty(), egui::Button::new("▶ Start nest"))
                .on_hover_text("Search for the best layout. It keeps improving until you stop it.")
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.start(&ctx);
            }
            ui.separator();
            ui.add_enabled_ui(!self.results.is_empty(), |ui| {
                ui.menu_button("💾 Export", |ui| {
                    for (label, kind) in [("SVG…", "svg"), ("DXF…", "dxf"), ("JSON (placement data)…", "json")] {
                        if ui.button(label).clicked() {
                            self.export(kind);
                            ui.close();
                        }
                    }
                });
            });
            ui.separator();
            ui.selectable_value(&mut self.view, View::Parts, "Parts");
            ui.selectable_value(&mut self.view, View::Nest, "Nest");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::widgets::global_theme_preference_buttons(ui);
            });
        });
    }

    fn parts_panel(&mut self, ui: &mut egui::Ui) {
        let unit = self.settings.unit;
        let running = self.running();
        ui.heading("Parts");
        if self.parts.is_empty() {
            ui.weak("Nothing imported yet.");
            return;
        }
        let mut remove = None;
        let mut mirror = None;
        let mut sheet_toggled = None;
        // mirroring single parts and mirroring whole sheets exclude each other
        let blocked: Vec<Option<deepnest_io::MirrorBlock>> =
            (0..self.parts.len()).map(|i| deepnest_io::mirror_blocked(&self.parts, i)).collect();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_enabled_ui(!running, |ui| {
                egui::Grid::new("parts").num_columns(6).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
                    ui.strong("Name");
                    ui.strong(format!("Size ({})", unit.suffix()));
                    ui.strong("Sheet").on_hover_text("Tick to use this outline as material to nest on");
                    ui.strong("Qty");
                    ui.strong("Mirror").on_hover_text(
                        "Flip a part left to right, e.g. for a drawing made from the other side. On a sheet, everything nested on it is mirrored too. Use one or the other: mirrored parts and mirrored sheets cannot be combined.",
                    );
                    ui.label("");
                    ui.end_row();
                    for (i, part) in self.parts.iter_mut().enumerate() {
                        let b = part.bounds();
                        if ui.selectable_label(self.selected == Some(i), &part.name).clicked() {
                            self.selected = Some(i);
                            self.view = View::Parts;
                        }
                        ui.label(format!("{:.1} × {:.1}", b.width() / unit.factor(), b.height() / unit.factor()));
                        if ui.checkbox(&mut part.is_sheet, "").changed() {
                            sheet_toggled = Some(i);
                        }
                        ui.add(egui::DragValue::new(&mut part.quantity).range(0..=9999).speed(0.1));
                        let button = egui::Button::selectable(part.mirrored, "⬌");
                        let response = ui.add_enabled(blocked[i].is_none(), button);
                        let response = match (blocked[i], part.is_sheet, part.mirrored) {
                            (Some(block), _, _) => response.on_disabled_hover_text(block.message()),
                            (None, _, true) => response.on_hover_text("Mirrored. Click to flip back."),
                            (None, true, false) => {
                                response.on_hover_text("Mirror this sheet together with everything nested on it")
                            }
                            (None, false, false) => response.on_hover_text("Mirror this part"),
                        };
                        if response.clicked() {
                            mirror = Some(i);
                        }
                        if ui.small_button("✖").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                        ui.end_row();
                    }
                });
            });
        });
        if let Some(i) = sheet_toggled {
            // A mirrored outline that changes between part and sheet would switch from one
            // kind of mirroring to the other behind the user's back: start it un-mirrored.
            if self.parts[i].mirrored {
                self.parts[i].mirror();
                self.shapes[i] = PartShape::new(&self.parts[i]);
                self.status = format!("\"{}\" is no longer mirrored.", self.parts[i].name);
            }
        }
        if let Some(i) = mirror {
            let part = &self.parts[i];
            if part.is_sheet && !part.mirrored {
                // mirroring a sheet changes every part on it: ask first
                self.confirm_sheet_mirror = Some(i);
            } else {
                self.toggle_mirror(i);
            }
        }
        if let Some(i) = remove {
            self.parts.remove(i);
            self.shapes.remove(i);
            self.selected = None;
            self.confirm_sheet_mirror = None;
        }
    }

    fn toggle_mirror(&mut self, i: usize) {
        self.parts[i].mirror();
        self.shapes[i] = PartShape::new(&self.parts[i]);
        self.selected = Some(i);
        self.view = View::Parts;
    }

    /// The warning shown before a sheet is mirrored.
    fn sheet_mirror_dialog(&mut self, ctx: &egui::Context) {
        let Some(i) = self.confirm_sheet_mirror else { return };
        // the list may have changed while the warning was open
        if i >= self.parts.len() || deepnest_io::mirror_blocked(&self.parts, i).is_some() || self.running() {
            self.confirm_sheet_mirror = None;
            return;
        }
        let mut open = true;
        let mut decision = None;
        egui::Window::new("Mirror the whole sheet?")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.label(format!(
                    "Every part nested on \"{}\" will be cut mirrored, as if the finished sheet had been turned over.",
                    self.parts[i].name
                ));
                ui.add_space(4.0);
                ui.label("This applies to all parts on the sheet. While it is on, single parts cannot be mirrored.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Mirror sheet").clicked() {
                        decision = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        decision = Some(false);
                    }
                });
            });
        match decision {
            Some(true) => {
                self.confirm_sheet_mirror = None;
                self.toggle_mirror(i);
                self.status = format!("\"{}\" is mirrored: everything nested on it comes out mirrored.", self.parts[i].name);
            }
            Some(false) => self.confirm_sheet_mirror = None,
            None if !open => self.confirm_sheet_mirror = None,
            None => {}
        }
    }

    fn length(ui: &mut egui::Ui, value: &mut f64, unit: Unit, max: f64) -> egui::Response {
        let mut shown = *value / unit.factor();
        let (speed, decimals) = match unit {
            Unit::Mm => (0.1, 2),
            Unit::Inch => (0.005, 3),
        };
        let response = ui.add(
            egui::DragValue::new(&mut shown)
                .range(0.0..=max / unit.factor())
                .speed(speed)
                .max_decimals(decimals)
                .suffix(format!(" {}", unit.suffix())),
        );
        if response.changed() {
            *value = shown * unit.factor();
        }
        response
    }

    fn settings_panel(&mut self, ui: &mut egui::Ui) {
        let running = self.running();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if !self.results.is_empty() {
                self.results_section(ui);
                ui.separator();
            }
            ui.heading("Settings");
            ui.add_enabled_ui(!running, |ui| {
                let s = &mut self.settings;
                let unit = s.unit;
                egui::Grid::new("settings").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Units");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut s.unit, Unit::Mm, "mm");
                        ui.selectable_value(&mut s.unit, Unit::Inch, "inch");
                    });
                    ui.end_row();

                    ui.label("Space between parts").on_hover_text("Minimum gap between parts, e.g. for the kerf of the cutter");
                    Self::length(ui, &mut s.config.spacing, unit, 100.0 * UNITS_PER_MM);
                    ui.end_row();

                    ui.label("Curve tolerance").on_hover_text(
                        "How closely curves are followed. Smaller is more precise but slower. Applies to files imported afterwards.",
                    );
                    Self::length(ui, &mut s.config.curve_tolerance, unit, 5.0 * UNITS_PER_MM);
                    if s.config.curve_tolerance < 0.01 {
                        s.config.curve_tolerance = 0.01;
                    }
                    ui.end_row();

                    ui.label("Part rotations").on_hover_text("Number of orientations to try: 4 means 0°, 90°, 180° and 270°. 1 keeps parts as drawn.");
                    ui.add(egui::DragValue::new(&mut s.config.rotations).range(1..=360).speed(0.1));
                    ui.end_row();

                    ui.label("Optimization type");
                    egui::ComboBox::from_id_salt("placement")
                        .selected_text(match s.config.placement_type {
                            PlacementType::Gravity => "Gravity",
                            PlacementType::Box => "Bounding box",
                            PlacementType::ConvexHull => "Squeeze",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.config.placement_type, PlacementType::Gravity, "Gravity")
                                .on_hover_text("Keeps the nest narrow, so the leftover strip stays usable");
                            ui.selectable_value(&mut s.config.placement_type, PlacementType::Box, "Bounding box")
                                .on_hover_text("Smallest rectangular area");
                            ui.selectable_value(&mut s.config.placement_type, PlacementType::ConvexHull, "Squeeze")
                                .on_hover_text("Smallest overall area (convex hull)");
                        });
                    ui.end_row();

                    ui.label("Use rough approximation").on_hover_text("Nest the convex hull of each part: much faster, wastes material");
                    ui.checkbox(&mut s.config.simplify, "");
                    ui.end_row();

                    ui.label("Merge common lines").on_hover_text("Prefer layouts in which neighbouring parts share cut lines");
                    ui.checkbox(&mut s.config.merge_lines, "");
                    ui.end_row();

                    ui.label("Optimization ratio").on_hover_text("0 optimizes for material only, 1 weighs shared cut lines as much as possible");
                    ui.add_enabled(s.config.merge_lines, egui::Slider::new(&mut s.config.time_ratio, 0.0..=1.0));
                    ui.end_row();

                    ui.label("GA population").on_hover_text("Layouts evaluated per generation");
                    ui.add(egui::DragValue::new(&mut s.config.population_size).range(3..=200).speed(0.1));
                    ui.end_row();

                    ui.label("GA mutation rate").on_hover_text("How much layouts change between generations, in percent");
                    ui.add(egui::DragValue::new(&mut s.config.mutation_rate).range(1.0..=50.0).speed(0.1).suffix(" %"));
                    ui.end_row();

                    ui.label("SVG scale").on_hover_text("Units per inch for SVG files that give no real-world size (72 for Illustrator, 96 for Inkscape)");
                    ui.add(egui::DragValue::new(&mut s.svg_scale).range(1.0..=10000.0).speed(0.5).suffix(" units/in"));
                    ui.end_row();

                    ui.label("Quantity from file name").on_hover_text("Read the quantity from names like \"2x bracket.svg\", \"bracket x2.svg\" or \"bracket.5.svg\"");
                    ui.checkbox(&mut s.quantity_from_file_name, "");
                    ui.end_row();

                    ui.label("Export sheet outline");
                    ui.checkbox(&mut s.export_sheet_outline, "");
                    ui.end_row();

                    ui.label("One file per sheet").on_hover_text("Export every sheet to its own file: nest-1.svg, nest-2.svg, …");
                    ui.checkbox(&mut s.export_split_sheets, "");
                    ui.end_row();
                });
                ui.add_space(6.0);
                if ui.button("Reset to defaults").clicked() {
                    let unit = self.settings.unit;
                    self.settings = Settings { unit, ..Settings::default() };
                }
            });
        });
    }

    fn results_section(&mut self, ui: &mut egui::Ui) {
        let unit = self.settings.unit;
        ui.heading("Nest");
        if let Some(r) = self.results.get(self.shown_result) {
            egui::Grid::new("stats").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                ui.label("Parts placed");
                ui.label(format!("{} of {}", r.placed, r.total));
                ui.end_row();
                ui.label("Sheets used");
                ui.label(r.sheets.len().to_string());
                ui.end_row();
                ui.label("Material used");
                ui.label(format!("{:.1} %", r.utilisation));
                ui.end_row();
                if r.merged_length > 0.0 {
                    ui.label("Shared cut lines");
                    ui.label(format!("{:.1} {}", r.merged_length / unit.factor(), unit.suffix()));
                    ui.end_row();
                }
                ui.label("Layouts tried");
                ui.label(format!("{} ({} generations)", self.evaluated, self.generation));
                ui.end_row();
            });
            if r.placed < r.total {
                ui.colored_label(ui.visuals().warn_fg_color, format!("{} part(s) do not fit: add more sheets.", r.total - r.placed));
            }
        }
        if self.results.len() > 1 {
            ui.add_space(4.0);
            ui.label("Best layouts");
            for i in 0..self.results.len() {
                let r = &self.results[i];
                let label = format!("#{}  {} sheet(s), {:.1} %", i + 1, r.sheets.len(), r.utilisation);
                if ui.selectable_label(self.shown_result == i, label).clicked() {
                    self.shown_result = i;
                    self.view = View::Nest;
                }
            }
        }
    }

    fn sheet_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_sheet_dialog {
            return;
        }
        let mut open = true;
        let mut add = false;
        let unit = self.settings.unit;
        egui::Window::new("Add sheet").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("sheet").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label("Width");
                Self::length(ui, &mut self.settings.sheet_width, unit, 100_000.0 * UNITS_PER_MM);
                ui.end_row();
                ui.label("Height");
                Self::length(ui, &mut self.settings.sheet_height, unit, 100_000.0 * UNITS_PER_MM);
                ui.end_row();
                ui.label("Quantity");
                ui.add(egui::DragValue::new(&mut self.settings.sheet_quantity).range(1..=999).speed(0.1));
                ui.end_row();
            });
            ui.add_space(6.0);
            let valid = self.settings.sheet_width > 0.0 && self.settings.sheet_height > 0.0;
            if ui.add_enabled(valid, egui::Button::new("Add sheet")).clicked() {
                add = true;
            }
        });
        if add {
            let s = &self.settings;
            let mut sheet = Part::rect_sheet(s.sheet_width, s.sheet_height, s.sheet_quantity);
            sheet.name = format!(
                "Sheet {:.0} × {:.0} {}",
                s.sheet_width / unit.factor(),
                s.sheet_height / unit.factor(),
                unit.suffix()
            );
            self.add_part(sheet);
            self.show_sheet_dialog = false;
        } else if !open {
            self.show_sheet_dialog = false;
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        if std::mem::take(&mut self.start_pending) {
            self.start(ctx);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() && !self.running() {
            self.import(dropped);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(4.0);
            self.toolbar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status);
                if self.running() {
                    ui.separator();
                    ui.label(format!("generation {}, {} layouts tried", self.generation + 1, self.evaluated));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(concat!("v", env!("CARGO_PKG_VERSION")));
                });
            });
        });
        egui::Panel::left("parts").resizable(true).default_size(410.0).show(ui, |ui| self.parts_panel(ui));
        egui::Panel::right("settings").resizable(true).default_size(330.0).show(ui, |ui| self.settings_panel(ui));
        egui::CentralPanel::default().show(ui, |ui| match self.view {
            View::Parts => {
                if let Some(clicked) = canvas::parts_grid(ui, &self.parts, &self.shapes, self.selected, self.settings.unit.factor(), self.settings.unit.suffix()) {
                    self.selected = Some(clicked);
                }
            }
            View::Nest => match self.results.get(self.shown_result) {
                Some(result) => canvas::nest_view(ui, &self.nest_parts, &self.nest_shapes, result, &mut self.nest_camera),
                None => {
                    ui.centered_and_justified(|ui| {
                        if self.running() {
                            ui.label("Computing the first layout…");
                        } else {
                            ui.weak("No nest yet. Press Start nest.");
                        }
                    });
                }
            },
        });

        self.sheet_dialog(&ctx);
        self.sheet_mirror_dialog(&ctx);

        if let Some(message) = self.error.clone() {
            let mut open = true;
            egui::Window::new("Notice").open(&mut open).collapsible(false).resizable(false).show(&ctx, |ui| {
                ui.label(message);
                ui.add_space(6.0);
                if ui.button("OK").clicked() {
                    self.error = None;
                }
            });
            if !open {
                self.error = None;
            }
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "settings", &self.settings);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What the command line asks for: `deepnest [FILES] [--sheet WxH[:N]] [--start]`.
#[derive(Default)]
struct Startup {
    files: Vec<PathBuf>,
    /// Width, height (mm) and quantity.
    sheets: Vec<(f64, f64, usize)>,
    start: bool,
}

fn parse_startup() -> Startup {
    let mut startup = Startup::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--start" => startup.start = true,
            "--sheet" => {
                let Some(spec) = args.next() else { continue };
                let (size, quantity) = match spec.rsplit_once(':') {
                    Some((s, q)) => (s.to_string(), q.parse().unwrap_or(1)),
                    None => (spec.clone(), 1),
                };
                if let Some((w, h)) = size.split_once(['x', 'X'])
                    && let (Ok(w), Ok(h)) = (w.parse::<f64>(), h.parse::<f64>())
                        && w > 0.0 && h > 0.0 {
                            startup.sheets.push((w, h, quantity));
                        }
            }
            _ => startup.files.push(PathBuf::from(arg)),
        }
    }
    startup
}

fn main() -> eframe::Result {
    let startup = parse_startup();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the bundled icon is a valid PNG");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_title(concat!("deepnest-rust ", env!("CARGO_PKG_VERSION"), " (unofficial Rust port of Deepnest)"))
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([900.0, 500.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("deepnest-rust", options, Box::new(move |cc| Ok(Box::new(App::new(cc, startup)))))
}
