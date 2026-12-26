//! Drawing on the live screen: a see-through window with the drawings and a
//! small toolbar. A capture or a recording gets the drawings as marks, so they
//! can still be changed.

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use eframe::egui::{
    self, Color32, Key, Rect, RichText, Sense, Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2,
};
use image::RgbaImage;

use crate::clip::Clip;
use crate::editor::{Editor, Style};
use crate::markup::{Area, Mark, Point};
use crate::menu::{BLUE, RED, big_button};
use crate::record::Progress;
use crate::screen::{Cursor, Place, Region};
use crate::text::Typeface;

/// How often to look whether the mouse is over the toolbar, while the rest of
/// the window lets it through.
const LOOK: Duration = Duration::from_millis(60);
/// Recordings show what is on the screen, and nothing hides this window there.
const DRAWINGS_ARE_FILMED: bool = cfg!(target_os = "linux");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Capture,
    Record,
    /// Ends a recording.
    Done,
    Close,
}

pub struct Sketch {
    pub place: Place,
    pub editor: Editor,
    pub recording: Option<Recording>,
    /// The mouse goes to the apps under the drawings.
    using_apps: bool,
    /// Whether the window lets the mouse through right now.
    open: bool,
    toolbar: Rect,
    /// A question is shown on top, which needs the mouse.
    pub asking: bool,
    cursor: Option<Cursor>,
}

pub struct Recording {
    pub progress: Arc<Progress>,
    pub result: Receiver<Result<(Clip, RgbaImage), String>>,
    region: Region,
    log: Log,
}

impl Recording {
    pub fn new(
        progress: Arc<Progress>,
        result: Receiver<Result<(Clip, RgbaImage), String>>,
        region: Region,
    ) -> Self {
        Self {
            progress,
            result,
            region,
            log: Log::default(),
        }
    }

    /// The drawings for the finished recording, whose pictures are this wide.
    pub fn marks(self, length: Duration, width: u32) -> Vec<Mark> {
        if DRAWINGS_ARE_FILMED {
            return Vec::new();
        }
        fit(self.log.finish(length.as_secs_f32()), self.region, width)
    }
}

/// Covers a monitor with the window, without the full screen of the system.
pub fn cover(ctx: &egui::Context, place: &Place, per_point: f32) {
    let corner = pos2(place.origin.0 as f32, place.origin.1 as f32) / per_point;
    let mut size = vec2(place.size.0 as f32, place.size.1 as f32) / per_point;
    if cfg!(windows) {
        // Windows stops blending a window that covers all of the screen.
        size.y -= 1.0;
    }
    for command in [
        ViewportCommand::Fullscreen(false),
        ViewportCommand::Decorations(false),
        ViewportCommand::MousePassthrough(false),
        ViewportCommand::OuterPosition(corner),
        ViewportCommand::InnerSize(size),
        // On macOS a new size may move the upper left corner.
        ViewportCommand::OuterPosition(corner),
        ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop),
        ViewportCommand::Visible(true),
        ViewportCommand::Focus,
    ] {
        ctx.send_viewport_cmd(command);
    }
}

impl Sketch {
    pub fn new(place: Place) -> Self {
        Self {
            editor: Editor::over_screen(place.size),
            place,
            recording: None,
            using_apps: false,
            open: false,
            toolbar: Rect::NOTHING,
            asking: false,
            cursor: Cursor::new(),
        }
    }

    /// Covers the monitor with the window.
    pub fn cover_screen(&mut self, ctx: &egui::Context, per_point: f32) {
        self.open = false;
        cover(ctx, &self.place, per_point);
    }

    pub fn has_drawings(&self) -> bool {
        !self.editor.marks.is_empty()
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        style: &mut Style,
        only_part: &mut bool,
        message: &str,
        per_point: f32,
    ) -> Option<Action> {
        let ctx = ui.ctx().clone();
        // Where the monitor starts, seen from the window. The system may not
        // have put the window exactly where it should be.
        let window = ctx
            .input(|i| i.viewport().inner_rect)
            .map_or(pos2(0.0, 0.0), |r| r.min);
        let origin = pos2(self.place.origin.0 as f32, self.place.origin.1 as f32) / per_point;
        let known = !window.any_nan() && ctx.input(|i| i.viewport().inner_rect).is_some();
        let start = if known {
            origin - window
        } else {
            vec2(0.0, 0.0)
        };
        let screen = Rect::from_min_size(
            start.to_pos2(),
            vec2(self.place.size.0 as f32, self.place.size.1 as f32) / per_point,
        );

        let mut action = None;
        let idle = self.editor.is_idle(&ctx);
        let escape = ctx.input(|i| i.key_pressed(Key::Escape));
        if idle && escape && self.recording.is_none() {
            action = Some(Action::Close);
        }
        self.edges(ui, screen, per_point);
        self.editor.overlay(ui, screen, style, !self.using_apps);
        if let Some(recording) = &mut self.recording
            && !self.editor.busy(&ctx)
            && !ctx.input(|i| i.pointer.any_down())
        {
            let now = recording.progress.time().as_secs_f32();
            recording.log.note(&self.editor.finished_marks(), now);
        }
        let toolbar = egui::Window::new("Draw on the screen")
            .title_bar(false)
            .resizable(false)
            .default_pos(pos2(screen.center().x - 250.0, screen.top() + 24.0))
            .default_width(500.0)
            .show(&ctx, |ui| {
                action = self.controls(ui, style, only_part, message).or(action);
            });
        if let Some(toolbar) = toolbar {
            self.toolbar = toolbar.response.rect;
        }
        self.let_mouse_through(&ctx, window.to_vec2(), per_point);
        action
    }

    /// Shows that the mouse draws now, or which part is recorded.
    fn edges(&self, ui: &Ui, screen: Rect, per_point: f32) {
        let painter = ui.painter();
        if let Some(recording) = &self.recording {
            let Region {
                x,
                y,
                width,
                height,
            } = recording.region;
            let part = Rect::from_min_size(
                screen.min + vec2(x as f32, y as f32) / per_point,
                vec2(width as f32, height as f32) / per_point,
            );
            let line = Stroke::new(2.0, RED);
            // Outside the part, but still on the screen.
            let part = part.expand(2.0).intersect(screen);
            painter.rect_stroke(part, 0.0, line, StrokeKind::Inside);
        } else if !self.using_apps {
            painter.rect_stroke(screen, 0.0, Stroke::new(2.0, BLUE), StrokeKind::Inside);
        }
    }

    fn controls(
        &mut self,
        ui: &mut Ui,
        style: &mut Style,
        only_part: &mut bool,
        message: &str,
    ) -> Option<Action> {
        let mut action = None;
        ui.set_width(500.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let possible = self.cursor.is_some();
            self.editor.toolbar(ui, &mut self.using_apps, possible);
        });
        if self.using_apps {
            ui.label("The mouse works as usual now. Pick a tool to draw again.");
        } else {
            self.editor.style_controls(ui, style);
        }
        ui.separator();
        ui.horizontal(|ui| {
            if let Some(recording) = &self.recording {
                let (dot, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 6.0, RED);
                let seconds = recording.progress.time().as_secs();
                ui.strong(format!("Recording {}:{:02}", seconds / 60, seconds % 60));
                if ui.add(big_button("Done")).clicked() {
                    action = Some(Action::Done);
                }
                ui.label("or press Esc");
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                return;
            }
            let button = |name, color| {
                egui::Button::new(RichText::new(name).size(15.0).color(Color32::WHITE))
                    .fill(color)
                    .min_size(vec2(100.0, 34.0))
            };
            if ui.add(button("Capture", BLUE)).clicked() {
                action = Some(Action::Capture);
            }
            if ui.add(button("Record", RED)).clicked() {
                action = Some(Action::Record);
            }
            ui.checkbox(only_part, "Only a part");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    action = Some(Action::Close);
                }
            });
        });
        if !message.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
        action
    }

    /// While the user works with other apps, only the toolbar takes the mouse.
    fn let_mouse_through(&mut self, ctx: &egui::Context, window: egui::Vec2, per_point: f32) {
        let mut open = false;
        if self.using_apps
            && !self.asking
            && let Some((x, y)) = self.cursor.as_ref().and_then(Cursor::at)
        {
            let at = pos2(x as f32, y as f32) / per_point - window;
            open = !self.toolbar.expand(4.0).contains(at);
            ctx.request_repaint_after(LOOK);
        }
        if open != self.open {
            self.open = open;
            ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(open));
            if !open && !self.using_apps {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
    }
}

/// Marks of the whole monitor for a picture of `region` that is `width` pixels
/// wide. Those outside it are left out.
pub fn fit(marks: Vec<Mark>, region: Region, width: u32) -> Vec<Mark> {
    let factor = width as f32 / region.width.max(1) as f32;
    let (left, top) = (region.x as f32, region.y as f32);
    let part = Area {
        left,
        top,
        right: left + region.width as f32,
        bottom: top + region.height as f32,
    };
    let typeface = Typeface::load();
    marks
        .into_iter()
        .filter(|mark| {
            let reach = mark.reach();
            reach.left < part.right
                && reach.right > part.left
                && reach.top < part.bottom
                && reach.bottom > part.top
        })
        .map(|mut mark| {
            for p in [&mut mark.a, &mut mark.b] {
                *p = Point::new((p.x - left) * factor, (p.y - top) * factor);
            }
            mark.stroke *= factor;
            mark.text_size *= factor;
            mark.fit_text(&typeface);
            mark
        })
        .collect()
}

/// Remembers when each drawing came and went.
#[derive(Default)]
struct Log {
    shown: Vec<(Mark, f32)>,
    gone: Vec<(Mark, f32, f32)>,
}

impl Log {
    fn note(&mut self, marks: &[Mark], now: f32) {
        let (stay, go) = std::mem::take(&mut self.shown)
            .into_iter()
            .partition(|(mark, _)| marks.contains(mark));
        self.shown = stay;
        self.gone
            .extend(go.into_iter().map(|(mark, from)| (mark, from, now)));
        for mark in marks {
            if !self.shown.iter().any(|(shown, _)| shown == mark) {
                self.shown.push((mark.clone(), now));
            }
        }
    }

    fn finish(self, length: f32) -> Vec<Mark> {
        let shown = self.shown.into_iter().map(|(m, from)| (m, from, length));
        let mut all: Vec<_> = self.gone.into_iter().chain(shown).collect();
        all.sort_by(|a, b| a.1.total_cmp(&b.1));
        all.into_iter()
            .filter_map(|(mut mark, from, to)| {
                let to = to.min(length);
                mark.span = (from > 0.05 || to < length).then_some((from, to));
                (to - from > 0.05).then_some(mark)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::Shape;

    fn mark(x: f32) -> Mark {
        Mark {
            shape: Shape::Rectangle,
            a: Point::new(x, 100.0),
            b: Point::new(x + 50.0, 140.0),
            color: [226, 35, 35, 255],
            stroke: 4.0,
            filled: false,
            text_size: 20.0,
            lettering: Default::default(),
            span: None,
        }
    }

    #[test]
    fn a_recording_shows_drawings_while_they_were_there() {
        let mut log = Log::default();
        log.note(&[mark(1.0)], 0.0);
        log.note(&[mark(1.0), mark(2.0)], 1.5);
        log.note(&[mark(1.0), mark(2.0)], 2.0);
        // The second is moved, then everything is cleared.
        log.note(&[mark(1.0), mark(3.0)], 3.0);
        log.note(&[], 4.0);
        log.note(&[mark(4.0)], 5.0);
        let spans: Vec<_> = log.finish(6.0).iter().map(|m| (m.a.x, m.span)).collect();
        assert_eq!(
            spans,
            [
                (1.0, Some((0.0, 4.0))),
                (2.0, Some((1.5, 3.0))),
                (3.0, Some((3.0, 4.0))),
                (4.0, Some((5.0, 6.0))),
            ]
        );
        let mut log = Log::default();
        log.note(&[mark(1.0)], 0.0);
        assert_eq!(log.finish(6.0)[0].span, None, "there all the time");
    }

    #[test]
    fn drawings_land_in_the_right_place_of_a_part() {
        let region = Region {
            x: 100,
            y: 80,
            width: 200,
            height: 100,
        };
        // At half size, with one drawing left of the part.
        let marks = fit(vec![mark(10.0), mark(120.0)], region, 100);
        assert_eq!(marks.len(), 1);
        assert_eq!(
            (marks[0].a, marks[0].b),
            (Point::new(10.0, 10.0), Point::new(35.0, 30.0))
        );
        assert_eq!((marks[0].stroke, marks[0].text_size), (2.0, 10.0));
    }
}
