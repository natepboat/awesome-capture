//! Icon buttons for the drawing tools. The name shows when the mouse rests on
//! one, and screen readers read it out.

use eframe::egui::{
    self, Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2,
    vec2,
};

use crate::menu::BLUE;

/// Draws into a square with the given stroke.
pub type Icon = fn(&Painter, Rect, Stroke);

const BUTTON: f32 = 30.0;

pub fn button(ui: &mut Ui, icon: Icon, name: &str, hint: &str, chosen: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(BUTTON), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, chosen, name));
    let look = *ui.style().interact(&response);
    let (fill, color) = if chosen {
        (BLUE, Color32::WHITE)
    } else {
        (look.weak_bg_fill, look.text_color())
    };
    let edge = if response.has_focus() || (response.hovered() && enabled) {
        Stroke::new(1.0, color)
    } else {
        Stroke::NONE
    };
    ui.painter().rect(rect, 5.0, fill, edge, StrokeKind::Inside);
    icon(ui.painter(), rect.shrink(7.0), Stroke::new(1.8, color));
    let tip = |ui: &mut Ui| {
        ui.strong(name);
        ui.label(hint);
    };
    response.on_hover_ui(tip).on_disabled_hover_ui(tip)
}

/// A place in the square, from (0, 0) at the top left to (1, 1).
fn at(rect: Rect, x: f32, y: f32) -> Pos2 {
    pos2(
        rect.left() + rect.width() * x,
        rect.top() + rect.height() * y,
    )
}

fn line(painter: &Painter, rect: Rect, points: &[(f32, f32)], stroke: Stroke) {
    let points = points.iter().map(|&(x, y)| at(rect, x, y)).collect();
    painter.add(Shape::line(points, stroke));
}

pub fn select(painter: &Painter, rect: Rect, stroke: Stroke) {
    // The mouse pointer, in two parts because only those without a dent can be
    // filled.
    for part in [
        [(0.15, 0.0), (0.85, 0.62), (0.45, 0.64)],
        [(0.15, 0.0), (0.45, 0.64), (0.15, 0.92)],
    ] {
        let points = part.map(|(x, y)| at(rect, x, y)).to_vec();
        painter.add(Shape::convex_polygon(points, stroke.color, Stroke::NONE));
    }
    let tail = Stroke::new(stroke.width * 1.4, stroke.color);
    line(painter, rect, &[(0.42, 0.55), (0.62, 1.0)], tail);
}

/// A mouse with its wheel.
pub fn mouse(painter: &Painter, rect: Rect, stroke: Stroke) {
    let body = rect.shrink2(vec2(rect.width() * 0.2, 0.0));
    painter.rect_stroke(body, body.width() / 2.0, stroke, StrokeKind::Middle);
    line(painter, rect, &[(0.5, 0.2), (0.5, 0.42)], stroke);
}

pub fn rectangle(painter: &Painter, rect: Rect, stroke: Stroke) {
    let rect = rect.shrink2(vec2(0.0, 2.0));
    painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Middle);
}

pub fn oval(painter: &Painter, rect: Rect, stroke: Stroke) {
    let radius = vec2(rect.width() / 2.0, rect.height() / 2.6);
    painter.add(Shape::ellipse_stroke(rect.center(), radius, stroke));
}

pub fn triangle(painter: &Painter, rect: Rect, stroke: Stroke) {
    let points = [(0.5, 0.05), (1.0, 0.95), (0.0, 0.95)];
    let points = points.map(|(x, y)| at(rect, x, y)).to_vec();
    painter.add(Shape::closed_line(points, stroke));
}

pub fn diagonal(painter: &Painter, rect: Rect, stroke: Stroke) {
    line(painter, rect, &[(0.05, 0.95), (0.95, 0.05)], stroke);
}

pub fn arrow(painter: &Painter, rect: Rect, stroke: Stroke) {
    line(painter, rect, &[(0.05, 0.95), (0.95, 0.05)], stroke);
    line(
        painter,
        rect,
        &[(0.4, 0.05), (0.95, 0.05), (0.95, 0.6)],
        stroke,
    );
}

/// An eye that is crossed out.
pub fn hide(painter: &Painter, rect: Rect, stroke: Stroke) {
    let lid = |side: f32| {
        (0..=12)
            .map(|step| {
                let x = step as f32 / 12.0;
                (x, 0.5 + side * 0.36 * (x * std::f32::consts::PI).sin())
            })
            .collect::<Vec<_>>()
    };
    line(painter, rect, &lid(-1.0), stroke);
    line(painter, rect, &lid(1.0), stroke);
    painter.circle_filled(rect.center(), rect.width() * 0.15, stroke.color);
    line(painter, rect, &[(0.12, 0.98), (0.88, 0.02)], stroke);
}

pub fn pencil(painter: &Painter, rect: Rect, stroke: Stroke) {
    let body = [
        (0.02, 0.98),
        (0.1, 0.68),
        (0.74, 0.04),
        (0.96, 0.26),
        (0.32, 0.9),
    ];
    let points = body.map(|(x, y)| at(rect, x, y)).to_vec();
    painter.add(Shape::closed_line(points, stroke));
    line(painter, rect, &[(0.58, 0.2), (0.8, 0.42)], stroke);
}

/// A wide tip above the line it leaves.
pub fn highlighter(painter: &Painter, rect: Rect, stroke: Stroke) {
    let body = [(0.3, 0.42), (0.68, 0.0), (1.0, 0.3), (0.6, 0.7)];
    let points = body.map(|(x, y)| at(rect, x, y)).to_vec();
    painter.add(Shape::closed_line(points, stroke));
    let tip = [(0.3, 0.42), (0.6, 0.7), (0.34, 0.76), (0.2, 0.64)];
    let points = tip.map(|(x, y)| at(rect, x, y)).to_vec();
    painter.add(Shape::convex_polygon(points, stroke.color, Stroke::NONE));
    let ink = Stroke::new(stroke.width * 1.8, stroke.color);
    line(painter, rect, &[(0.0, 0.97), (1.0, 0.97)], ink);
}

pub fn text(painter: &Painter, rect: Rect, stroke: Stroke) {
    let stroke = Stroke::new(stroke.width * 1.2, stroke.color);
    line(
        painter,
        rect,
        &[(0.08, 0.25), (0.08, 0.06), (0.92, 0.06), (0.92, 0.25)],
        stroke,
    );
    line(painter, rect, &[(0.5, 0.06), (0.5, 0.96)], stroke);
    line(painter, rect, &[(0.32, 0.96), (0.68, 0.96)], stroke);
}

pub fn bold(painter: &Painter, rect: Rect, stroke: Stroke) {
    let font = egui::FontId::proportional(rect.height() * 1.25);
    // The app's own font has no bold version.
    for shift in [-0.8, 0.0, 0.8] {
        let middle = rect.center() + vec2(shift, 0.0);
        painter.text(
            middle,
            egui::Align2::CENTER_CENTER,
            "B",
            font.clone(),
            stroke.color,
        );
    }
}

pub fn italic(painter: &Painter, rect: Rect, stroke: Stroke) {
    line(painter, rect, &[(0.62, 0.06), (0.38, 0.94)], stroke);
    line(painter, rect, &[(0.4, 0.06), (0.84, 0.06)], stroke);
    line(painter, rect, &[(0.16, 0.94), (0.6, 0.94)], stroke);
}

pub fn magnifier(painter: &Painter, rect: Rect, stroke: Stroke) {
    painter.circle_stroke(at(rect, 0.41, 0.41), rect.width() * 0.39, stroke);
    let handle = Stroke::new(stroke.width * 1.5, stroke.color);
    line(painter, rect, &[(0.7, 0.7), (1.0, 1.0)], handle);
    line(painter, rect, &[(0.22, 0.41), (0.6, 0.41)], stroke);
    line(painter, rect, &[(0.41, 0.22), (0.41, 0.6)], stroke);
}

/// Arrows from the middle to all corners.
pub fn zoom_to(painter: &Painter, rect: Rect, stroke: Stroke) {
    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let toward = |corner: f32, by: f32| corner + (0.5 - corner) * by;
        let corner = [(toward(x, 0.64), y), (x, y), (x, toward(y, 0.64))];
        line(painter, rect, &corner, stroke);
        line(
            painter,
            rect,
            &[(x, y), (toward(x, 0.72), toward(y, 0.72))],
            stroke,
        );
    }
}

pub fn undo(painter: &Painter, rect: Rect, stroke: Stroke) {
    turn(painter, rect, stroke, |x| x);
}

pub fn redo(painter: &Painter, rect: Rect, stroke: Stroke) {
    turn(painter, rect, stroke, |x| 1.0 - x);
}

/// An arrow that turns back.
fn turn(painter: &Painter, rect: Rect, stroke: Stroke, side: fn(f32) -> f32) {
    let mut path = vec![(side(0.05), 0.32), (side(0.62), 0.32)];
    path.extend((0..=12).map(|step| {
        let angle = (step as f32 / 12.0 - 0.5) * std::f32::consts::PI;
        (side(0.66 + 0.3 * angle.cos()), 0.62 + 0.3 * angle.sin())
    }));
    path.push((side(0.3), 0.92));
    line(painter, rect, &path, stroke);
    let head = [(side(0.32), 0.04), (side(0.04), 0.32), (side(0.32), 0.6)];
    line(painter, rect, &head, stroke);
}

/// A bin.
pub fn delete(painter: &Painter, rect: Rect, stroke: Stroke) {
    line(painter, rect, &[(0.05, 0.2), (0.95, 0.2)], stroke);
    let lid = [(0.34, 0.2), (0.34, 0.02), (0.66, 0.02), (0.66, 0.2)];
    line(painter, rect, &lid, stroke);
    let bin = [(0.16, 0.2), (0.22, 1.0), (0.78, 1.0), (0.84, 0.2)];
    line(painter, rect, &bin, stroke);
    for x in [0.4, 0.6] {
        line(painter, rect, &[(x, 0.4), (x, 0.8)], stroke);
    }
}
