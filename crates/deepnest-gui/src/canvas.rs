//! Drawing of parts and nests.

use deepnest_core::geom::{Bounds, Motion};
use deepnest_core::{NestResult, Point};
use deepnest_io::Part;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// A part's geometry flattened once for display.
#[derive(Clone)]
pub struct PartShape {
    /// `(points, closed)`
    pub lines: Vec<(Vec<Point>, bool)>,
    pub bounds: Bounds,
}

impl PartShape {
    pub fn new(part: &Part) -> Self {
        let lines: Vec<(Vec<Point>, bool)> = part.paths.iter().map(|p| (p.flatten(0.25), p.closed)).collect();
        let mut bounds = Bounds::EMPTY;
        for (points, _) in &lines {
            for p in points {
                bounds.add(*p);
            }
        }
        PartShape { lines, bounds }
    }
}

/// Pan and zoom of the nest view.
#[derive(Clone, Copy)]
pub struct Camera {
    /// Screen pixels per drawing unit; `None` until fitted to the content.
    zoom: Option<f32>,
    /// Drawing position shown at the top left corner of the canvas.
    origin: Vec2,
    /// Size of the content the camera was fitted to.
    fitted: Vec2,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { zoom: None, origin: Vec2::ZERO, fitted: Vec2::ZERO }
    }
}

fn part_colour(index: usize, dark: bool) -> Color32 {
    // golden-angle hues give neighbouring indices clearly different colours
    let hue = (index as f32 * 0.618_034).fract();
    let (s, v) = if dark { (0.55, 0.95) } else { (0.85, 0.6) };
    egui::epaint::Hsva::new(hue, s, v, 1.0).into()
}

fn draw_lines(painter: &egui::Painter, shape: &PartShape, to_screen: impl Fn(Point) -> Pos2, stroke: Stroke) {
    for (points, closed) in &shape.lines {
        let mut pts: Vec<Pos2> = points.iter().map(|p| to_screen(*p)).collect();
        if *closed && pts.len() > 2 {
            pts.push(pts[0]);
        }
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// All parts as a grid of thumbnails. Returns the index of a clicked part.
pub fn parts_grid(
    ui: &mut egui::Ui,
    parts: &[Part],
    shapes: &[PartShape],
    selected: Option<usize>,
    unit_factor: f64,
    unit_suffix: &str,
) -> Option<usize> {
    if parts.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.weak("Import SVG or DXF files to get started.\nYou can also drop files onto this window.");
        });
        return None;
    }
    let dark = ui.visuals().dark_mode;
    let mut clicked = None;
    let cell = Vec2::new(170.0, 190.0);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            for (i, (part, shape)) in parts.iter().zip(shapes).enumerate() {
                let (rect, response) = ui.allocate_exact_size(cell, Sense::click());
                if response.clicked() {
                    clicked = Some(i);
                }
                let painter = ui.painter_at(rect);
                let visuals = ui.visuals();
                let frame_stroke = if selected == Some(i) {
                    Stroke::new(2.0, visuals.selection.bg_fill)
                } else if response.hovered() {
                    Stroke::new(1.0, visuals.widgets.hovered.bg_stroke.color)
                } else {
                    Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color)
                };
                painter.rect(rect, 6.0, visuals.extreme_bg_color, frame_stroke, egui::StrokeKind::Inside);

                let drawing = Rect::from_min_max(rect.min + Vec2::splat(10.0), rect.max - Vec2::new(10.0, 44.0));
                let b = shape.bounds;
                if !b.is_empty() {
                    let scale = (drawing.width() / b.width().max(1e-6) as f32).min(drawing.height() / b.height().max(1e-6) as f32);
                    let offset = drawing.center() - Vec2::new((b.min_x + b.max_x) as f32, (b.min_y + b.max_y) as f32) * 0.5 * scale;
                    let colour = if part.is_sheet { Color32::from_rgb(0, 170, 60) } else { part_colour(i, dark) };
                    draw_lines(
                        &painter,
                        shape,
                        |p| Pos2::new(p.x as f32 * scale + offset.x, p.y as f32 * scale + offset.y),
                        Stroke::new(1.5, colour),
                    );
                }
                let text_colour = visuals.text_color();
                painter.text(
                    Pos2::new(rect.center().x, rect.max.y - 36.0),
                    egui::Align2::CENTER_TOP,
                    truncate(&part.name, 24),
                    egui::FontId::proportional(13.0),
                    text_colour,
                );
                let kind = if part.is_sheet { "sheet" } else { "part" };
                painter.text(
                    Pos2::new(rect.center().x, rect.max.y - 19.0),
                    egui::Align2::CENTER_TOP,
                    format!(
                        "{:.1} × {:.1} {unit_suffix} · {} {kind}{}",
                        b.width() / unit_factor,
                        b.height() / unit_factor,
                        part.quantity,
                        if part.quantity == 1 { "" } else { "s" }
                    ),
                    egui::FontId::proportional(11.0),
                    visuals.weak_text_color(),
                );
            }
        });
    });
    clicked
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let head: String = text.chars().take(max - 1).collect();
        format!("{head}…")
    }
}

/// The sheets of a result stacked top to bottom, with pan (drag) and zoom (scroll).
pub fn nest_view(ui: &mut egui::Ui, parts: &[Part], shapes: &[PartShape], result: &NestResult, camera: &mut Camera) {
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let dark = ui.visuals().dark_mode;
    painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);

    // layout: same stacking as the exporters
    let mut offsets = Vec::with_capacity(result.sheets.len());
    let mut width: f32 = 0.0;
    let mut y: f32 = 0.0;
    for (i, sheet) in result.sheets.iter().enumerate() {
        let b = shapes[sheet.sheet_source].bounds;
        offsets.push(Vec2::new(-b.min_x as f32, y - b.min_y as f32));
        width = width.max(b.width() as f32);
        y += b.height() as f32;
        if i + 1 < result.sheets.len() {
            y += 0.1 * b.height() as f32;
        }
    }
    let content = Vec2::new(width.max(1.0), y.max(1.0));

    let fit = |camera: &mut Camera| {
        let margin = 24.0;
        let zoom = ((rect.width() - 2.0 * margin) / content.x).min((rect.height() - 2.0 * margin) / content.y).max(1e-4);
        camera.zoom = Some(zoom);
        camera.origin = Vec2::new(
            -(rect.width() / zoom - content.x) * 0.5,
            -(rect.height() / zoom - content.y) * 0.5,
        );
        camera.fitted = content;
    };
    // fit on first use, when the amount of content changes, or on double click
    if camera.zoom.is_none() || (camera.fitted - content).length() > 0.5 || response.double_clicked() {
        fit(camera);
    }
    let mut zoom = camera.zoom.unwrap_or(1.0);

    if response.dragged() {
        camera.origin -= response.drag_delta() / zoom;
    }
    if let Some(pointer) = response.hover_pos() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        let factor = pinch * (scroll * 0.0025).exp();
        if (factor - 1.0).abs() > 1e-4 {
            let new_zoom = (zoom * factor).clamp(1e-4, 1e4);
            // keep the point under the cursor fixed
            let local = pointer - rect.min;
            camera.origin += local / zoom - local / new_zoom;
            zoom = new_zoom;
            camera.zoom = Some(zoom);
        }
    }

    let origin = camera.origin;
    let min = rect.min;
    let to_screen = move |p: Vec2| Pos2::new(min.x + (p.x - origin.x) * zoom, min.y + (p.y - origin.y) * zoom);

    let sheet_colour = if dark { Color32::from_rgb(70, 200, 110) } else { Color32::from_rgb(0, 150, 50) };
    let sheet_fill = if dark { Color32::from_gray(38) } else { Color32::from_gray(250) };
    for (sheet, offset) in result.sheets.iter().zip(&offsets) {
        let offset = *offset;
        let sheet_shape = &shapes[sheet.sheet_source];
        let b = sheet_shape.bounds;
        if parts[sheet.sheet_source].polygon.is_rectangle() {
            let r = Rect::from_min_max(
                to_screen(Vec2::new(b.min_x as f32, b.min_y as f32) + offset),
                to_screen(Vec2::new(b.max_x as f32, b.max_y as f32) + offset),
            );
            painter.rect_filled(r, 0.0, sheet_fill);
        }
        draw_lines(
            &painter,
            sheet_shape,
            |p| to_screen(Vec2::new(p.x as f32, p.y as f32) + offset),
            Stroke::new(1.5, sheet_colour),
        );
        for placement in &sheet.placements {
            let motion: Motion = placement.motion;
            let shape = &shapes[placement.source];
            draw_lines(
                &painter,
                shape,
                |p| {
                    let q = motion.apply(p);
                    to_screen(Vec2::new(q.x as f32, q.y as f32) + offset)
                },
                Stroke::new(1.2, part_colour(placement.source, dark)),
            );
        }
    }

    painter.text(
        rect.left_bottom() + Vec2::new(8.0, -6.0),
        egui::Align2::LEFT_BOTTOM,
        "drag to pan · scroll to zoom · double-click to fit",
        egui::FontId::proportional(11.0),
        ui.visuals().weak_text_color(),
    );
}
