//! The editor: shows a capture, lets the user zoom, draw on it and add a
//! watermark.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, ColorImage, CursorIcon, Id, Key, Modifiers, Painter, Pos2, Rect, Response,
    ScrollArea, Sense, Shape as Drawn, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
    pos2, vec2,
};
use image::{RgbaImage, imageops};
use serde::{Deserialize, Serialize};

use crate::icons::{self, Icon};
use crate::markup::{
    Anchor, Area, Mark, Point, Shape, Stamp, Watermark, arrow, blurred, connectors, constrain,
    measure_path, place_magnifier, preview, snap, triangle,
};
use crate::text::{Lettering, Typeface};

/// Side of the squares a capture is cut into for the graphics card, which
/// cannot hold very long images in one piece.
const TILE: u32 = 1024;
const HANDLE: f32 = 5.0;
/// Height of a bar in the timeline, and how many fit below each other.
const LANE: f32 = 13.0;
const MAX_LANES: usize = 4;
const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.02..=16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Rectangle,
    Ellipse,
    Triangle,
    Line,
    Arrow,
    Pencil,
    Highlighter,
    Text,
    Hide,
    Magnifier,
    ZoomTo,
}

impl Tool {
    fn by_hand(self) -> bool {
        matches!(self, Tool::Pencil | Tool::Highlighter)
    }
}

/// How many of [`TOOLS`] also work on the live screen.
const SCREEN_TOOLS: usize = 9;
const TOOLS: [(Tool, Icon, &str, &str); 12] = [
    (
        Tool::Select,
        icons::select,
        "Select",
        "Move, resize or delete a drawing",
    ),
    (
        Tool::Pencil,
        icons::pencil,
        "Pencil",
        "Draw by hand. Hold Shift for a straight line",
    ),
    (
        Tool::Highlighter,
        icons::highlighter,
        "Highlighter",
        "Marks text in a see-through color. Hold Shift for a straight line",
    ),
    (
        Tool::Rectangle,
        icons::rectangle,
        "Rectangle",
        "Hold Shift for a square",
    ),
    (
        Tool::Ellipse,
        icons::oval,
        "Oval",
        "Hold Shift for a circle",
    ),
    (
        Tool::Triangle,
        icons::triangle,
        "Triangle",
        "Hold Shift for equal sides",
    ),
    (
        Tool::Line,
        icons::diagonal,
        "Line",
        "Hold Shift for a straight line",
    ),
    (
        Tool::Arrow,
        icons::arrow,
        "Arrow",
        "Drag to what it should point at. Hold Shift for a straight one",
    ),
    (
        Tool::Text,
        icons::text,
        "Text",
        "Click where the text should go",
    ),
    (
        Tool::Hide,
        icons::hide,
        "Hide",
        "Drag over private details to blur or cover them",
    ),
    (
        Tool::Magnifier,
        icons::magnifier,
        "Magnifier",
        "Drag over a part to show it enlarged in the picture",
    ),
    (
        Tool::ZoomTo,
        icons::zoom_to,
        "Zoom to area",
        "Drag over a part to look at it closely. The picture stays as it is",
    ),
];

/// Remembered between runs.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    color: [u8; 4],
    stroke: f32,
    filled: bool,
    text_size: f32,
    lettering: Lettering,
    /// The highlighter has a color and thickness of its own.
    marker: [u8; 4],
    marker_width: f32,
    /// In a recording: how many seconds a mark shows, unless always.
    show_for: f32,
    always: bool,
    /// Hide with a solid color, not with a blur.
    solid: bool,
    cover: [u8; 3],
}

impl Default for Style {
    fn default() -> Self {
        Self {
            color: [226, 35, 35, 255],
            stroke: 4.0,
            filled: false,
            text_size: 32.0,
            lettering: Lettering::default(),
            marker: [255, 220, 0, 110],
            marker_width: 24.0,
            show_for: 2.0,
            always: false,
            solid: false,
            cover: [0; 3],
        }
    }
}

/// Remembered between runs.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatermarkChoice {
    enabled: bool,
    use_logo: bool,
    text: String,
    color: [u8; 3],
    logo: Option<PathBuf>,
    /// 0, 1, 2 for left/top, middle, right/bottom.
    across: u8,
    down: u8,
    size: f32,
    opacity: f32,
    repeat: bool,
}

impl Default for WatermarkChoice {
    fn default() -> Self {
        Self {
            enabled: false,
            use_logo: false,
            text: String::new(),
            color: [90, 90, 90],
            logo: None,
            across: 2,
            down: 2,
            size: 0.25,
            opacity: 0.4,
            repeat: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Drag {
    /// Drawing from this point.
    New(Point),
    /// Moving the selected mark; holds the last pointer position.
    Move(Point),
    /// Resizing the selected mark; holds the opposite, fixed corner.
    Resize(Point),
}

/// The place in a recording that the picture comes from, in seconds.
#[derive(Clone, Copy)]
struct Moment {
    now: f32,
    length: f32,
}

impl Moment {
    /// The time for a mark that is placed now.
    fn span(self, style: &Style) -> Option<(f32, f32)> {
        (!style.always).then(|| self.part(style.show_for))
    }

    fn part(self, seconds: f32) -> (f32, f32) {
        // At the very end there would be nothing left to see.
        let start = self.now.min(self.length - 0.5).max(0.0);
        (start, (start + seconds).min(self.length))
    }
}

enum Veil {
    Blur(TextureHandle),
    Cover(Color32),
}

pub struct Editor {
    pub image: Arc<RgbaImage>,
    pub marks: Vec<Mark>,
    /// Changes since the last save or copy.
    pub unsaved: bool,
    tool: Tool,
    selected: Option<usize>,
    drag: Option<Drag>,
    drag_end: Point,
    /// What is being drawn by hand.
    path: Vec<Point>,
    committed: Vec<Mark>,
    undo: Vec<Vec<Mark>>,
    redo: Vec<Vec<Mark>>,
    /// Screen points per image pixel. `None` fits the width of the window.
    zoom: Option<f32>,
    /// The zoom used for the last frame.
    shown_zoom: f32,
    /// Scroll position to apply on the next frame.
    jump: Option<Vec2>,
    focus_text: bool,
    typeface: Typeface,
    /// Pieces of the picture on the graphics card, each with the number of the
    /// picture it was made from.
    tiles: HashMap<(u32, u32), (u64, TextureHandle)>,
    picture: u64,
    /// Set for recordings.
    moment: Option<Moment>,
    /// Text and drawings by hand on the graphics card.
    pictures: HashMap<usize, (Mark, TextureHandle)>,
    /// The colors of blurred parts, each with where and from which picture.
    blurs: HashMap<usize, (Area, u64, TextureHandle)>,
    /// What is hidden on the picture right now.
    hidden: Vec<(Area, Veil)>,
    logo: Option<(PathBuf, Result<RgbaImage, String>)>,
    /// The watermark as drawn, for the choice it was made from.
    stamp: Option<(WatermarkChoice, Option<(Watermark, TextureHandle)>)>,
    /// The part of the screen the picture is shown in.
    window: Rect,
    /// There is no picture: the marks are on the live screen.
    over_screen: bool,
}

impl Editor {
    pub fn new(image: RgbaImage) -> Self {
        Self {
            image: Arc::new(image),
            marks: Vec::new(),
            unsaved: true,
            tool: Tool::Select,
            selected: None,
            drag: None,
            drag_end: Point::default(),
            path: Vec::new(),
            committed: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            zoom: None,
            shown_zoom: 1.0,
            jump: None,
            focus_text: false,
            typeface: Typeface::load(),
            tiles: HashMap::new(),
            picture: 0,
            moment: None,
            pictures: HashMap::new(),
            blurs: HashMap::new(),
            hidden: Vec::new(),
            logo: None,
            stamp: None,
            window: Rect::ZERO,
            over_screen: false,
        }
    }

    /// For drawing on a screen of this size.
    pub fn over_screen((width, height): (u32, u32)) -> Self {
        Self {
            over_screen: true,
            tool: Tool::Pencil,
            unsaved: false,
            ..Self::new(RgbaImage::new(width, height))
        }
    }

    /// Starts with marks that can be changed like any other.
    pub fn with_marks(image: RgbaImage, marks: Vec<Mark>) -> Self {
        Self {
            committed: marks.clone(),
            marks,
            ..Self::new(image)
        }
    }

    /// Shows another picture of the same size under the marks.
    pub fn replace_image(&mut self, image: RgbaImage) {
        self.image = Arc::new(image);
        self.picture += 1;
    }

    /// Tells which moment of a recording is shown, in seconds.
    pub fn set_moment(&mut self, now: f32, length: f32) {
        let moved = self.moment.is_none_or(|m| m.now != now);
        self.moment = Some(Moment { now, length });
        if moved
            && self.drag.is_none()
            && let Some(mark) = self.selected.and_then(|i| self.marks.get(i))
            && !self.in_time(mark)
        {
            self.select(None);
        }
    }

    /// Whether the user is drawing or typing at the moment.
    pub fn busy(&self, ctx: &egui::Context) -> bool {
        self.drag.is_some() || self.focus_text || ctx.text_edit_focused()
    }

    /// Whether there is nothing that Esc could end.
    pub fn is_idle(&self, ctx: &egui::Context) -> bool {
        self.tool == Tool::Select && self.selected.is_none() && !self.busy(ctx)
    }

    fn in_time(&self, mark: &Mark) -> bool {
        self.moment
            // The last picture stays after the end.
            .is_none_or(|m| mark.shown_at(m.now.min(m.length - 0.01)))
    }

    /// When a mark next appears or goes, so that playing can show it on time.
    pub fn next_change(&self, now: f32) -> Option<f32> {
        self.marks
            .iter()
            .filter_map(|mark| mark.span)
            .flat_map(|(start, end)| [start, end])
            .filter(|&change| change > now)
            .min_by(f32::total_cmp)
    }

    /// Bars that show when each mark is visible. Dragging one moves the mark in
    /// time. Returns the moment to show, if one was used. `track` is where the
    /// recording starts and ends on screen.
    pub fn timeline(&mut self, ui: &mut Ui, track: egui::Rangef) -> Option<f32> {
        let length = self.moment?.length.max(0.01);
        let place = |seconds: f32| track.min + track.span() * (seconds / length).clamp(0.0, 1.0);
        // Bars that overlap in time go below each other.
        let mut lanes: Vec<f32> = Vec::new();
        let bars: Vec<_> = self
            .marks
            .iter()
            .map(|mark| {
                let (start, end) = mark.span.unwrap_or((0.0, length));
                let lane = lanes.iter().position(|&taken| taken <= start);
                let lane = lane.unwrap_or(lanes.len());
                if lane < lanes.len() {
                    lanes[lane] = end;
                } else {
                    lanes.push(end);
                }
                (start, end, lane.min(MAX_LANES - 1))
            })
            .collect();
        // Room for two is always there, so that the slider above stays put.
        let height = lanes.len().clamp(2, MAX_LANES) as f32 * LANE;
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        if self.marks.is_empty() {
            ui.painter().text(
                pos2(track.min, area.center().y),
                egui::Align2::LEFT_CENTER,
                "Go to a moment and draw. The drawing shows from there.",
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().weak_text_color(),
            );
        }
        let mut used = None;
        for (i, (start, end, lane)) in bars.into_iter().enumerate() {
            let top = area.top() + lane as f32 * LANE;
            let right = place(end).max(place(start) + 6.0);
            let bar = Rect::from_min_max(pos2(place(start), top), pos2(right, top + LANE - 3.0));
            let id = ui.scope_id().with(("bar", i));
            let mark = &self.marks[i];
            let hint = match mark.span {
                Some(_) => format!(
                    "{}: from {start:.1} s, for {:.1} s. Drag to move it in time.",
                    name(&mark.shape),
                    end - start
                ),
                None => format!("{}: during the whole recording", name(&mark.shape)),
            };
            let response = ui
                .interact(bar, id, Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(hint);
            // Black would not show here.
            let color = if mark.shape.hides() {
                Color32::from_gray(130)
            } else {
                color32(mark.color)
            };
            ui.painter().rect_filled(bar, 3.0, color);
            if self.selected == Some(i) {
                let outline = Stroke::new(2.0, ui.visuals().strong_text_color());
                ui.painter()
                    .rect_stroke(bar, 3.0, outline, StrokeKind::Outside);
            }
            if response.clicked() || response.dragged() {
                used = Some((i, response.drag_delta().x * length / track.span().max(1.0)));
            }
        }
        let (i, by) = used?;
        if let Some((start, end)) = &mut self.marks[i].span {
            let by = by.clamp(-*start, (length - *end).max(0.0));
            *start += by;
            *end += by;
        }
        let moment = self.marks[i].span.map(|(start, _)| start);
        self.tool = Tool::Select;
        self.select(Some(i));
        moment
    }

    /// Marks to save, without text boxes that were left empty.
    pub fn finished_marks(&self) -> Vec<Mark> {
        self.marks
            .iter()
            .filter(|m| !matches!(&m.shape, Shape::Text(t) if t.trim().is_empty()))
            .cloned()
            .collect()
    }

    /// Those that show in the picture as it is now.
    pub fn marks_in_time(&self) -> Vec<Mark> {
        let mut marks = self.finished_marks();
        marks.retain(|mark| self.in_time(mark));
        marks
    }

    /// The watermark as chosen, or `None` if it is off or incomplete.
    pub fn watermark(&mut self, choice: &WatermarkChoice) -> Option<Watermark> {
        if !choice.enabled {
            return None;
        }
        let stamp = if choice.use_logo {
            let path = choice.logo.as_ref()?;
            if self.logo.as_ref().is_none_or(|(loaded, _)| loaded != path) {
                let logo = image::open(path)
                    .map(|i| i.to_rgba8())
                    .map_err(|e| e.to_string());
                self.logo = Some((path.clone(), logo));
            }
            Stamp::Logo(self.logo.as_ref()?.1.as_ref().ok()?.clone())
        } else {
            Stamp::Text {
                text: choice.text.clone(),
                color: choice.color,
            }
        };
        let anchor = |place| match place {
            0 => Anchor::Start,
            1 => Anchor::Middle,
            _ => Anchor::End,
        };
        Some(Watermark {
            stamp,
            across: anchor(choice.across),
            down: anchor(choice.down),
            size: choice.size,
            opacity: choice.opacity,
            repeat: choice.repeat,
        })
    }

    // ----- Side panel -----

    pub fn side_panel(
        &mut self,
        ui: &mut Ui,
        frame: &eframe::Frame,
        style: &mut Style,
        choice: &mut WatermarkChoice,
    ) {
        ui.heading("Draw");
        let (first, second) = TOOLS.split_at(8);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            self.tools(ui, first);
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            self.tools(ui, second);
            ui.separator();
            self.changes(ui);
        });
        ui.add_space(4.0);
        self.style_controls(ui, style);
        ui.separator();
        let before = choice.clone();
        self.watermark_controls(ui, frame, choice);
        self.unsaved |= *choice != before;
    }

    /// Undo, redo and delete.
    fn changes(&mut self, ui: &mut Ui) {
        let mut action = |possible, icon, name, hint| {
            ui.add_enabled_ui(possible, |ui| {
                icons::button(ui, icon, name, hint, false).clicked()
            })
            .inner
        };
        let command = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        let undo = format!("{command} + Z");
        let redo = format!("{command} + Shift + Z");
        if action(!self.undo.is_empty(), icons::undo as Icon, "Undo", &undo) {
            self.step_back();
        }
        if action(!self.redo.is_empty(), icons::redo, "Redo", &redo) {
            self.step_forward();
        }
        let hint = "Removes the selected drawing. Or press Delete";
        if action(self.selected.is_some(), icons::delete, "Delete", hint) {
            self.delete_selected();
        }
    }

    /// The tools for drawing on the live screen, in one row. `using_apps` is on
    /// while the mouse goes to the apps below.
    pub fn toolbar(&mut self, ui: &mut Ui, using_apps: &mut bool, can_use_apps: bool) {
        let (name, hint) = (
            "Use the mouse",
            "Click and scroll in your apps. The drawings stay",
        );
        ui.add_enabled_ui(can_use_apps, |ui| {
            if icons::button(ui, icons::mouse, name, hint, *using_apps).clicked() {
                self.select(None);
                *using_apps = true;
            }
        });
        for &(tool, icon, name, hint) in &TOOLS[..SCREEN_TOOLS] {
            let chosen = self.tool == tool && !*using_apps;
            if icons::button(ui, icon, name, hint, chosen).clicked() {
                *using_apps = false;
                self.tool = tool;
                if tool != Tool::Select {
                    self.select(None);
                }
            }
        }
        ui.separator();
        self.changes(ui);
        let clear = ui.add_enabled(!self.marks.is_empty(), egui::Button::new("Clear"));
        if clear.on_hover_text("Removes all drawings").clicked() {
            self.selected = None;
            self.marks.clear();
        }
    }

    fn tools(&mut self, ui: &mut Ui, tools: &[(Tool, Icon, &str, &str)]) {
        for &(tool, icon, name, hint) in tools {
            if icons::button(ui, icon, name, hint, self.tool == tool).clicked() {
                self.tool = tool;
                if tool != Tool::Select {
                    self.select(None);
                }
            }
        }
    }

    /// Edits the selected mark, or the style of the next one.
    pub fn style_controls(&mut self, ui: &mut Ui, style: &mut Style) {
        let mut draft = style.clone();
        let mut shape = None;
        if let Some(mark) = self.selected.and_then(|i| self.marks.get(i)) {
            draft = Style {
                color: mark.color,
                stroke: mark.stroke,
                filled: mark.filled,
                text_size: mark.text_size,
                lettering: mark.lettering.clone(),
                ..draft
            };
            shape = Some(mark.shape.clone());
        }
        let highlighting = match &shape {
            Some(shape) => matches!(shape, Shape::Highlighter(_)),
            None => self.tool == Tool::Highlighter,
        };
        if highlighting && shape.is_none() {
            (draft.color, draft.stroke) = (style.marker, style.marker_width);
        }
        let is_text = match &shape {
            Some(shape) => matches!(shape, Shape::Text(_)),
            None => self.tool == Tool::Text,
        };
        let can_fill = match &shape {
            Some(shape) => matches!(shape, Shape::Rectangle | Shape::Ellipse | Shape::Triangle),
            None => matches!(self.tool, Tool::Rectangle | Tool::Ellipse | Tool::Triangle),
        };
        if shape.is_none() && matches!(self.tool, Tool::Select | Tool::ZoomTo) {
            ui.label(match self.tool {
                Tool::ZoomTo => "Drag over the part you want to see larger.",
                _ if self.over_screen => "Pick a tool, then drag on the screen.",
                _ => "Pick a tool, then drag on the picture.",
            });
            return;
        }
        let hiding = match &shape {
            Some(shape) => shape.hides(),
            None => self.tool == Tool::Hide,
        };
        if hiding {
            self.hide_controls(ui, style);
            self.time_controls(ui, style);
            let always = match self.selected.and_then(|i| self.marks.get(i)) {
                Some(mark) => mark.span.is_none(),
                None => style.always,
            };
            if self.moment.is_some() && !always {
                ui.label("Before and after this time, the details can be seen.");
            }
            return;
        }
        let before = draft.clone();
        ui.horizontal(|ui| {
            ui.label("Color");
            ui.color_edit_button_srgba_unmultiplied(&mut draft.color);
            if can_fill {
                ui.checkbox(&mut draft.filled, "Filled");
            }
            if is_text {
                let Lettering { bold, italic, .. } = &mut draft.lettering;
                if icons::button(ui, icons::bold, "Bold", "Thick letters", *bold).clicked() {
                    *bold = !*bold;
                }
                if icons::button(ui, icons::italic, "Italic", "Slanted letters", *italic).clicked()
                {
                    *italic = !*italic;
                }
            }
        });
        if is_text {
            self.font_choice(ui, &mut draft.lettering.family);
            ui.add(
                egui::Slider::new(&mut draft.text_size, 8.0..=300.0)
                    .logarithmic(true)
                    .text("Text size"),
            );
        } else {
            ui.add(
                egui::Slider::new(
                    &mut draft.stroke,
                    1.0..=if highlighting { 100.0 } else { 40.0 },
                )
                .logarithmic(true)
                .text("Thickness"),
            );
        }
        if draft != before {
            let ink = (style.color, style.stroke);
            *style = draft.clone();
            if highlighting {
                (style.marker, style.marker_width) = (draft.color, draft.stroke);
                (style.color, style.stroke) = ink;
            }
            if let Some(mark) = self.selected.and_then(|i| self.marks.get_mut(i)) {
                mark.color = draft.color;
                mark.stroke = draft.stroke;
                mark.filled = draft.filled;
                mark.text_size = draft.text_size;
                mark.lettering = draft.lettering;
                mark.fit_text(&self.typeface);
            }
        }
        if let Some(mark) = self.selected.and_then(|i| self.marks.get_mut(i))
            && let Shape::Text(text) = &mut mark.shape
        {
            let field = ui.add(
                egui::TextEdit::multiline(text)
                    .hint_text("Type your text")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_text) {
                field.request_focus();
            }
            if field.changed() {
                mark.fit_text(&self.typeface);
            }
        }
        self.time_controls(ui, style);
    }

    /// How the selected part, or the next one, is hidden.
    fn hide_controls(&mut self, ui: &mut Ui, style: &mut Style) {
        let mark = self.selected.and_then(|i| self.marks.get_mut(i));
        let (mut solid, mut color) = (style.solid, style.cover);
        if let Some(mark) = &mark {
            solid = mark.shape == Shape::Cover;
            if solid {
                let [r, g, b, _] = mark.color;
                color = [r, g, b];
            }
        }
        let before = (solid, color);
        ui.horizontal(|ui| {
            ui.radio_value(&mut solid, false, "Blur");
            ui.radio_value(&mut solid, true, "Solid color");
            if solid {
                ui.color_edit_button_srgb(&mut color);
            }
        });
        if !solid {
            ui.label(
                "Blurred letters can sometimes be guessed. For passwords and card numbers, \
                 use a solid color.",
            );
        }
        if (solid, color) != before {
            (style.solid, style.cover) = (solid, color);
            if let Some(mark) = mark {
                (mark.shape, mark.color) = veil(style);
            }
        }
    }

    fn font_choice(&self, ui: &mut Ui, family: &mut Option<String>) {
        const STANDARD: &str = "Standard";
        egui::ComboBox::from_label("Font")
            .selected_text(family.as_deref().unwrap_or(STANDARD))
            .width(180.0)
            .truncate()
            .height(320.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(family, None, STANDARD);
                for name in self.typeface.families() {
                    ui.selectable_value(family, Some(name.clone()), name);
                }
            });
    }

    /// How long the selected mark, or the next one, shows in a recording.
    fn time_controls(&mut self, ui: &mut Ui, style: &mut Style) {
        let Some(moment) = self.moment else {
            return;
        };
        let mark = self.selected.and_then(|i| self.marks.get_mut(i));
        let (mut show_for, mut always) = match &mark {
            Some(mark) => match mark.span {
                Some((start, end)) => (end - start, false),
                None => (style.show_for, true),
            },
            None => (style.show_for, style.always),
        };
        show_for = show_for.min(moment.length);
        let mut changed = false;
        if !always {
            let slider = egui::Slider::new(&mut show_for, 0.1..=moment.length.max(0.2))
                .logarithmic(true)
                .fixed_decimals(1)
                .suffix(" s")
                .text("Show for");
            changed |= ui.add(slider).changed();
        }
        changed |= ui
            .checkbox(&mut always, "Show during the whole recording")
            .changed();
        if changed {
            style.show_for = show_for;
            let start = mark.as_ref().and_then(|m| m.span).map(|(start, _)| start);
            let part = Moment {
                now: start.unwrap_or(moment.now),
                ..moment
            }
            .part(show_for);
            style.always = always;
            if let Some(mark) = mark {
                mark.span = (!always).then_some(part);
            }
        }
    }

    fn watermark_controls(
        &mut self,
        ui: &mut Ui,
        frame: &eframe::Frame,
        choice: &mut WatermarkChoice,
    ) {
        ui.checkbox(&mut choice.enabled, "Watermark");
        if !choice.enabled {
            return;
        }
        ui.horizontal(|ui| {
            ui.radio_value(&mut choice.use_logo, false, "Text");
            ui.radio_value(&mut choice.use_logo, true, "Logo");
        });
        if choice.use_logo {
            if ui.button("Choose logo…").clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_parent(frame)
                    .add_filter("Pictures", &["png", "jpg", "jpeg"])
                    .pick_file()
            {
                self.logo = None;
                self.stamp = None;
                choice.logo = Some(path);
            }
            if let Some(path) = &choice.logo {
                ui.small(path.file_name().unwrap_or_default().to_string_lossy());
            }
            if let Some((_, Err(problem))) = &self.logo {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("Could not open it: {problem}"),
                );
            }
        } else {
            ui.horizontal(|ui| {
                ui.color_edit_button_srgb(&mut choice.color);
                ui.add(egui::TextEdit::singleline(&mut choice.text).hint_text("Your text"));
            });
        }
        ui.add(
            egui::Slider::new(&mut choice.size, 0.05..=1.0)
                .custom_formatter(percent)
                .text("Size"),
        );
        ui.add(
            egui::Slider::new(&mut choice.opacity, 0.05..=1.0)
                .custom_formatter(percent)
                .text("Strength"),
        );
        ui.checkbox(&mut choice.repeat, "Repeat over the whole picture");
        if !choice.repeat {
            ui.label("Position");
            egui::Grid::new("position")
                .spacing(vec2(4.0, 4.0))
                .show(ui, |ui| {
                    for down in 0..3 {
                        for across in 0..3 {
                            let chosen = (choice.across, choice.down) == (across, down);
                            let name = POSITIONS[down as usize][across as usize];
                            let button =
                                egui::Button::selectable(chosen, if chosen { "●" } else { "○" })
                                    .min_size(vec2(26.0, 20.0));
                            if ui.add(button).on_hover_text(name).clicked() {
                                (choice.across, choice.down) = (across, down);
                            }
                        }
                        ui.end_row();
                    }
                });
        }
    }

    // ----- Zoom -----

    pub fn zoom_controls(&mut self, ui: &mut Ui) {
        let current = self.shown_zoom;
        if ui.button("−").on_hover_text("Zoom out").clicked() {
            self.zoom = Some((current / 1.25).clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end()));
        }
        ui.label(format!(
            "{:.0}%",
            current * 100.0 * ui.ctx().pixels_per_point()
        ));
        if ui.button("+").on_hover_text("Zoom in").clicked() {
            self.zoom = Some((current * 1.25).clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end()));
        }
        if ui.button("Fit").on_hover_text("Fit the width").clicked() {
            self.zoom = None;
        }
        if ui.button("100%").on_hover_text("Actual size").clicked() {
            self.zoom = Some(1.0 / ui.ctx().pixels_per_point());
        }
    }

    // ----- Canvas -----

    pub fn canvas(&mut self, ui: &mut Ui, style: &Style, choice: &WatermarkChoice) {
        let available = ui.available_size();
        let (width, height) = (self.image.width() as f32, self.image.height() as f32);
        let fit = ((available.x - 16.0) / width).min(1.0 / ui.ctx().pixels_per_point());
        let zoom = self
            .zoom
            .unwrap_or(fit.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end()));
        self.shown_zoom = zoom;

        let mut area =
            ScrollArea::both()
                .auto_shrink(false)
                .scroll_source(egui::scroll_area::ScrollSource {
                    drag: egui::scroll_area::DragScroll::Never,
                    ..egui::scroll_area::ScrollSource::ALL
                });
        if let Some(offset) = self.jump.take() {
            area = area.scroll_offset(offset.max(Vec2::ZERO));
        }
        let output = area.show_viewport(ui, |ui, _| {
            self.window = ui.clip_rect();
            let size = vec2(width, height) * zoom;
            let room = size.max(ui.available_size());
            let (rect, response) = ui.allocate_exact_size(room, Sense::click_and_drag());
            // Center a picture that is smaller than the window.
            let origin = rect.min + ((room - size) / 2.0).max(Vec2::ZERO);
            let view = Frame { origin, zoom };
            self.pointer(ui, &response, view, style);
            self.paint(ui, view, style, choice);
            response
        });

        self.zoom_with_wheel(
            ui,
            &output.inner,
            zoom,
            output.state.clamped_offset(),
            output.inner_rect,
        );
        self.keys(ui);
        self.commit(ui);
    }

    /// The marks on the live screen, which takes up `screen` of the window.
    pub fn overlay(&mut self, ui: &mut Ui, screen: Rect, style: &Style, drawing: bool) {
        let view = Frame {
            origin: screen.min,
            zoom: screen.width() / self.image.width() as f32,
        };
        self.shown_zoom = view.zoom;
        if drawing {
            let response = ui.allocate_rect(ui.max_rect(), Sense::click_and_drag());
            self.pointer(ui, &response, view, style);
        }
        self.paint(ui, view, style, &WatermarkChoice::default());
        self.keys(ui);
        self.commit(ui);
    }

    /// Ctrl + wheel or a pinch zooms around the pointer.
    fn zoom_with_wheel(
        &mut self,
        ui: &Ui,
        response: &Response,
        zoom: f32,
        offset: Vec2,
        visible: Rect,
    ) {
        let factor = ui.input(|i| i.zoom_delta());
        if factor == 1.0 {
            return;
        }
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        let next = (zoom * factor).clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
        let from_corner = pointer - visible.min;
        self.zoom = Some(next);
        self.jump = Some((offset + from_corner) * (next / zoom) - from_corner);
        ui.ctx().request_repaint();
    }

    fn pointer(&mut self, ui: &Ui, response: &Response, view: Frame, style: &Style) {
        let Some(at) = response.interact_pointer_pos().or(response.hover_pos()) else {
            return;
        };
        let p = view.to_image(at);
        let slack = 6.0 / view.zoom;
        let shift = ui.input(|i| i.modifiers.shift);

        if response.hovered() {
            let icon = if self.tool != Tool::Select {
                CursorIcon::Crosshair
            } else if self.mark_at(p, slack).is_some() {
                CursorIcon::Move
            } else {
                CursorIcon::Default
            };
            ui.ctx().set_cursor_icon(icon);
        }

        if response.drag_started() {
            // Where the button went down, not where the drag was noticed.
            let start = ui
                .input(|i| i.pointer.press_origin())
                .map_or(p, |o| view.to_image(o));
            self.start_drag(start, slack);
        }
        if response.dragged() {
            if self.tool.by_hand() {
                // All places since the last frame, so that quick curves stay round.
                ui.input(|i| {
                    for event in &i.events {
                        if let egui::Event::PointerMoved(at) = event {
                            self.path.push(view.to_image(*at));
                        }
                    }
                });
            }
            self.continue_drag(p, shift);
        }
        if response.drag_stopped() {
            self.finish_drag(style);
        }
        if response.clicked() {
            if self.tool == Tool::Text {
                self.add_text(p, style);
            } else if self.tool.by_hand() {
                self.path = vec![p];
                self.add_path(style);
            } else {
                self.select(self.mark_at(p, slack));
            }
        }
    }

    fn start_drag(&mut self, start: Point, slack: f32) {
        self.drag_end = start;
        if self.tool.by_hand() {
            // Never takes hold of what is there: writing puts lines close together.
            self.select(None);
            self.path = vec![start];
            self.drag = Some(Drag::New(start));
            return;
        }
        if let Some(fixed) = self.handle_at(start, slack) {
            self.drag = Some(Drag::Resize(fixed));
            return;
        }
        if self.tool == Tool::Select {
            self.select(self.mark_at(start, slack));
            self.drag = self.selected.map(|_| Drag::Move(start));
        } else if self.tool != Tool::Text {
            self.select(None);
            self.drag = Some(Drag::New(start));
        }
    }

    fn continue_drag(&mut self, p: Point, shift: bool) {
        self.drag_end = p;
        let mark = self.selected.and_then(|i| self.marks.get_mut(i));
        match (self.drag, mark) {
            (Some(Drag::New(start)), _) if self.tool.by_hand() => {
                if shift {
                    self.path = vec![start, constrain(&Shape::Line, start, p)];
                } else if self.path.last() != Some(&p) {
                    self.path.push(p);
                }
            }
            (Some(Drag::New(start)), _) => {
                if shift && !matches!(self.tool, Tool::Magnifier | Tool::ZoomTo) {
                    let shape = self.new_shape().unwrap_or(Shape::Rectangle);
                    self.drag_end = constrain(&shape, start, p);
                }
            }
            (Some(Drag::Move(last)), Some(mark)) => {
                mark.move_by(p.x - last.x, p.y - last.y);
                self.drag = Some(Drag::Move(p));
            }
            (Some(Drag::Resize(fixed)), Some(mark)) => {
                if mark.shape.by_hand() {
                    // Keeps its left on the left, whichever corner is pulled.
                    for (from, to, fixed, end) in [
                        (&mut mark.a.x, &mut mark.b.x, fixed.x, p.x),
                        (&mut mark.a.y, &mut mark.b.y, fixed.y, p.y),
                    ] {
                        if *from == fixed {
                            *to = end;
                        } else {
                            (*from, *to) = (end, fixed);
                        }
                    }
                    return;
                }
                let end = match &mark.shape {
                    // A stretched magnifier would show a distorted picture.
                    Shape::Magnifier { source } => {
                        let width = (p.x - fixed.x).abs().max(8.0);
                        let height = width * source.height() / source.width();
                        Point::new(
                            fixed.x + width.copysign(p.x - fixed.x),
                            fixed.y + height.copysign(p.y - fixed.y),
                        )
                    }
                    shape if shift => constrain(shape, fixed, p),
                    _ => p,
                };
                (mark.a, mark.b) = (fixed, end);
            }
            _ => {}
        }
    }

    fn finish_drag(&mut self, style: &Style) {
        let Some(Drag::New(start)) = self.drag.take() else {
            return;
        };
        if self.tool.by_hand() {
            self.add_path(style);
            return;
        }
        let end = self.drag_end;
        let area = self.clip(Area::between(start, end));
        if self.tool == Tool::ZoomTo {
            self.zoom_to(area);
            return;
        }
        let (mut a, mut b) = (start, end);
        let shape = if self.tool == Tool::Magnifier {
            if area.width() < 4.0 || area.height() < 4.0 {
                return;
            }
            let size = (self.image.width() as f32, self.image.height() as f32);
            let lens = place_magnifier(area, size.0, size.1);
            a = Point::new(lens.left, lens.top);
            b = Point::new(lens.right, lens.bottom);
            // The next thing to do is usually to move it into place.
            self.tool = Tool::Select;
            Shape::Magnifier { source: area }
        } else {
            let Some(shape) = self.new_shape() else {
                return;
            };
            if (b.x - a.x).hypot(b.y - a.y) < 3.0 {
                return;
            }
            shape
        };
        let (shape, color) = if shape.hides() {
            veil(style)
        } else {
            (shape, style.color)
        };
        self.marks.push(Mark {
            shape,
            a,
            b,
            color,
            stroke: style.stroke,
            filled: style.filled,
            text_size: style.text_size,
            lettering: style.lettering.clone(),
            span: self.moment.and_then(|m| m.span(style)),
        });
        self.select(Some(self.marks.len() - 1));
    }

    /// Turns what was drawn by hand into a mark. It is not selected, so that the
    /// next line can start anywhere.
    fn add_path(&mut self, style: &Style) {
        let (a, b, shares) = measure_path(&std::mem::take(&mut self.path));
        let (shape, color, stroke) = if self.tool == Tool::Highlighter {
            (Shape::Highlighter(shares), style.marker, style.marker_width)
        } else {
            (Shape::Pencil(shares), style.color, style.stroke)
        };
        self.marks.push(Mark {
            shape,
            a,
            b,
            color,
            stroke,
            filled: false,
            text_size: style.text_size,
            lettering: style.lettering.clone(),
            span: self.moment.and_then(|m| m.span(style)),
        });
        self.select(None);
    }

    /// Keeps the part of an area that lies on the picture.
    fn clip(&self, area: Area) -> Area {
        let (w, h) = (self.image.width() as f32, self.image.height() as f32);
        Area {
            left: area.left.clamp(0.0, w),
            top: area.top.clamp(0.0, h),
            right: area.right.clamp(0.0, w),
            bottom: area.bottom.clamp(0.0, h),
        }
    }

    fn zoom_to(&mut self, area: Area) {
        self.tool = Tool::Select;
        if area.width() < 4.0 || area.height() < 4.0 {
            return;
        }
        let window = self.window.size();
        let next = (window.x / area.width())
            .min(window.y / area.height())
            .clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
        self.zoom = Some(next);
        let middle = vec2(area.left + area.right, area.top + area.bottom) / 2.0;
        self.jump = Some(middle * next - window / 2.0);
    }

    fn new_shape(&self) -> Option<Shape> {
        match self.tool {
            Tool::Rectangle => Some(Shape::Rectangle),
            Tool::Ellipse => Some(Shape::Ellipse),
            Tool::Triangle => Some(Shape::Triangle),
            Tool::Line => Some(Shape::Line),
            Tool::Arrow => Some(Shape::Arrow),
            Tool::Hide => Some(Shape::Blur),
            _ => None,
        }
    }

    fn add_text(&mut self, p: Point, style: &Style) {
        self.select(None);
        let mut mark = Mark {
            shape: Shape::Text(String::new()),
            a: p,
            b: p,
            color: style.color,
            stroke: style.stroke,
            filled: false,
            text_size: style.text_size,
            lettering: style.lettering.clone(),
            span: self.moment.and_then(|m| m.span(style)),
        };
        mark.fit_text(&self.typeface);
        self.marks.push(mark);
        self.selected = Some(self.marks.len() - 1);
        self.focus_text = true;
        self.tool = Tool::Select;
    }

    fn select(&mut self, mark: Option<usize>) {
        if self.selected == mark {
            return;
        }
        // A text box that was left empty would be invisible, so drop it.
        let empty = self.selected.filter(
            |&i| matches!(self.marks.get(i).map(|m| &m.shape), Some(Shape::Text(t)) if t.trim().is_empty()),
        );
        self.selected = mark;
        if let Some(gone) = empty {
            self.marks.remove(gone);
            self.selected = mark.map(|i| if i > gone { i - 1 } else { i });
        }
    }

    fn mark_at(&self, p: Point, slack: f32) -> Option<usize> {
        self.marks
            .iter()
            .rposition(|m| self.in_time(m) && m.hit(p, slack))
    }

    /// If `p` is on a handle of the selected mark, the corner opposite to it.
    fn handle_at(&self, p: Point, slack: f32) -> Option<Point> {
        let mark = self.marks.get(self.selected?)?;
        handles(mark)
            .into_iter()
            .find(|(corner, _)| (corner.x - p.x).abs().max((corner.y - p.y).abs()) <= slack * 1.5)
            .map(|(_, opposite)| opposite)
    }

    // ----- Undo -----

    /// Stores a finished change. Drags and typing count as one change each.
    fn commit(&mut self, ui: &Ui) {
        let busy = self.drag.is_some()
            || ui.input(|i| i.pointer.any_down())
            || ui.ctx().text_edit_focused();
        if !busy && self.marks != self.committed {
            self.undo
                .push(std::mem::replace(&mut self.committed, self.marks.clone()));
            self.redo.clear();
            self.unsaved = true;
        }
    }

    fn step_back(&mut self) {
        if let Some(earlier) = self.undo.pop() {
            self.redo.push(self.marks.clone());
            self.restore(earlier);
        }
    }

    fn step_forward(&mut self) {
        if let Some(later) = self.redo.pop() {
            self.undo.push(self.marks.clone());
            self.restore(later);
        }
    }

    fn restore(&mut self, marks: Vec<Mark>) {
        self.selected = None;
        self.committed = marks.clone();
        self.marks = marks;
        self.unsaved = true;
    }

    fn delete_selected(&mut self) {
        if let Some(i) = self.selected.take() {
            self.marks.remove(i);
        }
    }

    fn keys(&mut self, ui: &Ui) {
        // Keys belong to a text box, or to a question shown on top.
        let covered = !ui.memory(|m| m.is_above_modal_layer(ui.layer_id()));
        if covered || ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
            || pressed(Modifiers::COMMAND, Key::Y)
        {
            self.step_forward();
        } else if pressed(Modifiers::COMMAND, Key::Z) {
            self.step_back();
        } else if pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace)
        {
            self.delete_selected();
        } else if pressed(Modifiers::NONE, Key::Escape) {
            self.drag = None;
            self.select(None);
            self.tool = Tool::Select;
        }
    }

    // ----- Painting -----

    fn paint(&mut self, ui: &Ui, view: Frame, style: &Style, choice: &WatermarkChoice) {
        let painter = ui.painter().clone();
        let whole = Area {
            left: 0.0,
            top: 0.0,
            right: self.image.width() as f32,
            bottom: self.image.height() as f32,
        };
        if !self.over_screen {
            self.hide_parts(painter.ctx());
            self.paint_part(&painter, &whole, view.rect(&whole));
        }

        for i in 0..self.marks.len() {
            // A selected mark stays, so that its time can be changed.
            if self.selected != Some(i) && !self.in_time(&self.marks[i]) {
                continue;
            }
            let mark = self.marks[i].clone();
            self.paint_mark(&painter, view, i, &mark);
        }
        self.pictures.retain(|i, _| *i < self.marks.len());
        self.paint_watermark(&painter, view, choice);

        if let Some(mark) = self.selected.and_then(|i| self.marks.get(i)) {
            let accent = ui.visuals().selection.stroke.color;
            let outline = Stroke::new(1.0, accent);
            if !mark.shape.is_straight() {
                let rect = view.rect(&mark.area()).expand(3.0);
                painter.rect_stroke(rect, 0.0, outline, StrokeKind::Outside);
            }
            for (corner, _) in handles(mark) {
                let rect =
                    Rect::from_center_size(view.to_screen(corner), Vec2::splat(HANDLE * 2.0));
                painter.rect_filled(rect, 2.0, Color32::WHITE);
                painter.rect_stroke(rect, 2.0, Stroke::new(1.5, accent), StrokeKind::Middle);
            }
        }
        if let Some(Drag::New(start)) = self.drag {
            self.paint_draft(ui, &painter, view, start, style);
        }
    }

    /// What the current drag would create.
    fn paint_draft(&self, ui: &Ui, painter: &Painter, view: Frame, start: Point, style: &Style) {
        if self.tool.by_hand() {
            let (color, width) = if self.tool == Tool::Highlighter {
                (style.marker, style.marker_width)
            } else {
                (style.color, style.stroke)
            };
            let points = self.path.iter().map(|&p| view.to_screen(p)).collect();
            painter.add(Drawn::line(
                points,
                Stroke::new(width * view.zoom, color32(color)),
            ));
            return;
        }
        let accent = ui.visuals().selection.stroke.color;
        let mark = Mark {
            shape: self.new_shape().unwrap_or(Shape::Rectangle),
            a: start,
            b: self.drag_end,
            color: accent.to_array(),
            stroke: 1.5 / view.zoom,
            filled: false,
            text_size: 1.0,
            lettering: Lettering::default(),
            span: None,
        };
        paint_vectors(painter, view, &mark);
    }

    /// Finds out what is hidden on the picture now, and what a blur leaves of it.
    fn hide_parts(&mut self, ctx: &egui::Context) {
        self.blurs.retain(|i, _| *i < self.marks.len());
        self.hidden.clear();
        for (i, mark) in self.marks.iter().enumerate() {
            let shown = self.selected == Some(i) || self.in_time(mark);
            if !mark.shape.hides() || !shown {
                continue;
            }
            let Some(area) = snap(&mark.area(), self.image.dimensions()) else {
                continue;
            };
            if mark.shape == Shape::Cover {
                let [r, g, b, _] = mark.color;
                let color = Color32::from_rgb(r, g, b);
                self.hidden.push((area, Veil::Cover(color)));
                continue;
            }
            let known = self
                .blurs
                .get(&i)
                .filter(|(of, picture, _)| (*of, *picture) == (area, self.picture));
            let texture = if let Some((_, _, texture)) = known {
                texture.clone()
            } else {
                let Some(colors) = blurred(&self.image, &area) else {
                    continue;
                };
                // The graphics card spreads the colors as saving does.
                let options = TextureOptions::LINEAR;
                let texture = ctx.load_texture(format!("blur {i}"), to_egui(&colors), options);
                self.blurs.insert(i, (area, self.picture, texture.clone()));
                texture
            };
            self.hidden.push((area, Veil::Blur(texture)));
        }
    }

    /// Draws a part of the capture into a rectangle on screen.
    fn paint_part(&mut self, painter: &Painter, part: &Area, target: Rect) {
        if part.width() <= 0.0 || part.height() <= 0.0 {
            return;
        }
        let scale = vec2(
            target.width() / part.width(),
            target.height() / part.height(),
        );
        let clip = painter.clip_rect().intersect(target);
        if !clip.is_positive() {
            return;
        }
        // Only load the tiles that can be seen.
        let seen_left = part.left + (clip.left() - target.left()) / scale.x;
        let seen_right = part.left + (clip.right() - target.left()) / scale.x;
        let seen_top = part.top + (clip.top() - target.top()) / scale.y;
        let seen_bottom = part.top + (clip.bottom() - target.top()) / scale.y;
        let painter = painter.with_clip_rect(clip);
        let tile = TILE as f32;
        let last = |length: u32| (length.saturating_sub(1)) / TILE;
        for row in (seen_top.max(0.0) / tile) as u32
            ..=((seen_bottom.max(0.0) / tile) as u32).min(last(self.image.height()))
        {
            for column in (seen_left.max(0.0) / tile) as u32
                ..=((seen_right.max(0.0) / tile) as u32).min(last(self.image.width()))
            {
                let texture = self.tile(painter.ctx(), column, row);
                let corner = pos2(column as f32 * tile, row as f32 * tile);
                let min = target.min + (corner - pos2(part.left, part.top)) * scale;
                let size = texture.resolution_vec2() * scale;
                painter.image(
                    texture.id(),
                    Rect::from_min_size(min, size),
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        for (area, veil) in &self.hidden {
            let place =
                |x: f32, y: f32| target.min + (pos2(x, y) - pos2(part.left, part.top)) * scale;
            let rect =
                Rect::from_min_max(place(area.left, area.top), place(area.right, area.bottom));
            match veil {
                Veil::Blur(texture) => {
                    let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                    painter.image(texture.id(), rect, all, Color32::WHITE);
                }
                Veil::Cover(color) => {
                    painter.rect_filled(rect, 0.0, *color);
                }
            }
        }
    }

    fn tile(&mut self, ctx: &egui::Context, column: u32, row: u32) -> TextureHandle {
        let known = self.tiles.get(&(column, row));
        if let Some((picture, texture)) = known
            && *picture == self.picture
        {
            return texture.clone();
        }
        let (x, y) = (column * TILE, row * TILE);
        let width = TILE.min(self.image.width() - x);
        let height = TILE.min(self.image.height() - y);
        let part = imageops::crop_imm(&*self.image, x, y, width, height).to_image();
        let options = TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..TextureOptions::LINEAR
        };
        // A playing recording reuses the space on the graphics card.
        let texture = match known {
            Some((_, texture)) => {
                let mut texture = texture.clone();
                texture.set(to_egui(&part), options);
                texture
            }
            None => ctx.load_texture(format!("tile {column} {row}"), to_egui(&part), options),
        };
        self.tiles
            .insert((column, row), (self.picture, texture.clone()));
        texture
    }

    fn paint_mark(&mut self, painter: &Painter, view: Frame, index: usize, mark: &Mark) {
        match &mark.shape {
            Shape::Text(_) | Shape::Pencil(_) | Shape::Highlighter(_) => {
                let resized = |drawn: &Mark| {
                    let (new, old) = (mark.area(), drawn.area());
                    (new.width() - old.width()).abs() + (new.height() - old.height()).abs() > 0.05
                };
                let stale = self.pictures.get(&index).is_none_or(|(drawn, _)| {
                    drawn.shape != mark.shape
                        || drawn.color != mark.color
                        || drawn.text_size != mark.text_size
                        || drawn.lettering != mark.lettering
                        || drawn.stroke != mark.stroke
                        || resized(drawn)
                });
                if stale {
                    let picture = match &mark.shape {
                        Shape::Text(text) if text.is_empty() => None,
                        Shape::Text(text) => {
                            let letters = self.typeface.draw(
                                text,
                                mark.text_size,
                                mark.color,
                                &mark.lettering,
                            );
                            Some(fit_texture(letters))
                        }
                        _ => preview(mark, 4096.0),
                    };
                    let Some(picture) = picture else {
                        return;
                    };
                    let texture = painter.ctx().load_texture(
                        format!("mark {index}"),
                        to_egui(&picture),
                        TextureOptions::LINEAR,
                    );
                    self.pictures.insert(index, (mark.clone(), texture));
                }
                let area = if mark.shape.by_hand() {
                    mark.reach()
                } else {
                    mark.area()
                };
                let id = self.pictures[&index].1.id();
                let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                painter.image(id, view.rect(&area), all, Color32::WHITE);
            }
            Shape::Magnifier { source } => {
                let stroke = Stroke::new(mark.stroke * view.zoom, color32(mark.color));
                let lens = mark.area();
                painter.rect_stroke(view.rect(source), 0.0, stroke, StrokeKind::Middle);
                for (from, to) in connectors(source, &lens) {
                    painter.line_segment([view.to_screen(from), view.to_screen(to)], stroke);
                }
                self.paint_part(painter, source, view.rect(&lens));
                painter.rect_stroke(view.rect(&lens), 0.0, stroke, StrokeKind::Middle);
            }
            // Part of the picture.
            Shape::Blur | Shape::Cover => {}
            _ => paint_vectors(painter, view, mark),
        }
    }

    fn paint_watermark(&mut self, painter: &Painter, view: Frame, choice: &WatermarkChoice) {
        let (width, height) = self.image.dimensions();
        if self.stamp.as_ref().is_none_or(|(drawn, _)| drawn != choice) {
            let stamp = self.watermark(choice).and_then(|watermark| {
                let stamp = watermark.image(width, height, &self.typeface)?;
                let texture = painter.ctx().load_texture(
                    "watermark",
                    to_egui(&fit_texture(stamp)),
                    TextureOptions::LINEAR,
                );
                Some((watermark, texture))
            });
            self.stamp = Some((choice.clone(), stamp));
        }
        let Some((_, Some((watermark, texture)))) = &self.stamp else {
            return;
        };
        let size = texture.resolution();
        let (w, h) = (size[0] as u32, size[1] as u32);
        let whole = view.rect(&Area {
            left: 0.0,
            top: 0.0,
            right: width as f32,
            bottom: height as f32,
        });
        let painter = painter.with_clip_rect(whole);
        for (x, y) in watermark.positions(width, height, (w, h)) {
            let min = view.to_screen(Point::new(x as f32, y as f32));
            let rect = Rect::from_min_size(min, vec2(w as f32, h as f32) * view.zoom);
            if painter.clip_rect().intersects(rect) {
                let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                painter.image(texture.id(), rect, all, Color32::WHITE);
            }
        }
    }
}

fn name(shape: &Shape) -> &str {
    match shape {
        Shape::Rectangle => "Rectangle",
        Shape::Ellipse => "Oval",
        Shape::Triangle => "Triangle",
        Shape::Line => "Line",
        Shape::Arrow => "Arrow",
        Shape::Pencil(_) => "Pencil",
        Shape::Highlighter(_) => "Highlighter",
        Shape::Text(_) => "Text",
        Shape::Magnifier { .. } => "Magnifier",
        Shape::Blur => "Blur",
        Shape::Cover => "Cover",
    }
}

/// The chosen way to hide something, and its color.
fn veil(style: &Style) -> (Shape, [u8; 4]) {
    let [r, g, b] = style.cover;
    let shape = if style.solid {
        Shape::Cover
    } else {
        Shape::Blur
    };
    (shape, [r, g, b, 255])
}

const POSITIONS: [[&str; 3]; 3] = [
    ["Top left", "Top middle", "Top right"],
    ["Middle left", "Center", "Middle right"],
    ["Bottom left", "Bottom middle", "Bottom right"],
];

fn percent(value: f64, _: std::ops::RangeInclusive<usize>) -> String {
    format!("{:.0}%", value * 100.0)
}

/// Maps image pixels to the screen.
#[derive(Clone, Copy)]
struct Frame {
    origin: Pos2,
    zoom: f32,
}

impl Frame {
    fn to_screen(self, p: Point) -> Pos2 {
        self.origin + vec2(p.x, p.y) * self.zoom
    }
    fn to_image(self, p: Pos2) -> Point {
        let v = (p - self.origin) / self.zoom;
        Point::new(v.x, v.y)
    }
    fn rect(self, area: &Area) -> Rect {
        Rect::from_min_max(
            self.to_screen(Point::new(area.left, area.top)),
            self.to_screen(Point::new(area.right, area.bottom)),
        )
    }
}

/// Resize handles, each with the point that stays put.
fn handles(mark: &Mark) -> Vec<(Point, Point)> {
    let area = mark.area();
    let p = Point::new;
    match mark.shape {
        Shape::Text(_) => Vec::new(),
        Shape::Line | Shape::Arrow => vec![(mark.a, mark.b), (mark.b, mark.a)],
        _ => vec![
            (p(area.left, area.top), p(area.right, area.bottom)),
            (p(area.right, area.top), p(area.left, area.bottom)),
            (p(area.left, area.bottom), p(area.right, area.top)),
            (p(area.right, area.bottom), p(area.left, area.top)),
        ],
    }
}

fn paint_vectors(painter: &Painter, view: Frame, mark: &Mark) {
    let color = color32(mark.color);
    let stroke = Stroke::new(mark.stroke * view.zoom, color);
    let area = mark.area();
    let rect = view.rect(&area);
    match mark.shape {
        Shape::Ellipse if mark.filled => {
            painter.add(Drawn::ellipse_filled(
                rect.center(),
                rect.size() / 2.0,
                color,
            ));
        }
        Shape::Ellipse => {
            painter.add(Drawn::ellipse_stroke(
                rect.center(),
                rect.size() / 2.0,
                stroke,
            ));
        }
        Shape::Triangle => {
            let points = triangle(&area).map(|p| view.to_screen(p)).to_vec();
            painter.add(if mark.filled {
                Drawn::convex_polygon(points, color, Stroke::NONE)
            } else {
                Drawn::closed_line(points, stroke)
            });
        }
        Shape::Line => {
            painter.line_segment([view.to_screen(mark.a), view.to_screen(mark.b)], stroke);
        }
        Shape::Arrow => {
            // In two parts, because only those without a dent can be filled.
            let [a, b, c, tip, d, e, f] =
                arrow(mark.a, mark.b, mark.stroke).map(|p| view.to_screen(p));
            for part in [vec![a, b, e, f], vec![c, tip, d]] {
                painter.add(Drawn::convex_polygon(part, color, Stroke::NONE));
            }
        }
        _ if mark.filled => {
            painter.rect_filled(rect, 0.0, color);
        }
        _ => {
            painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Middle);
        }
    }
}

fn color32([r, g, b, a]: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub fn to_egui(image: &RgbaImage) -> ColorImage {
    let size = [image.width() as usize, image.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, image.as_raw())
}

/// Previews larger than any graphics card accepts are cropped on screen only.
fn fit_texture(image: RgbaImage) -> RgbaImage {
    const LIMIT: u32 = 8192;
    if image.width().max(image.height()) <= LIMIT {
        return image;
    }
    let (w, h) = (image.width().min(LIMIT), image.height().min(LIMIT));
    imageops::crop_imm(&image, 0, 0, w, h).to_image()
}

/// Keeps ids of the editor's widgets apart from the rest of the app.
pub fn panel_id() -> Id {
    Id::unique("editor side panel")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::noise_page;
    use eframe::egui::{Event, PointerButton, RawInput};

    /// Drives the editor's canvas with made-up mouse and key events.
    struct Bench {
        ctx: egui::Context,
        editor: Editor,
        style: Style,
        choice: WatermarkChoice,
        time: f64,
        width: f32,
        /// Whether a question covers the editor, and Esc reached it.
        asking: bool,
        answered: bool,
    }

    impl Bench {
        fn new(width: u32, height: u32) -> Self {
            let mut bench = Self {
                ctx: egui::Context::default(),
                editor: Editor::new(noise_page(width, height)),
                style: Style::default(),
                choice: WatermarkChoice::default(),
                time: 0.0,
                width: 800.0,
                asking: false,
                answered: false,
            };
            bench.frame(vec![]);
            // One picture pixel per screen point, from the top left corner.
            bench.editor.zoom = Some(1.0);
            bench.frame(vec![]);
            bench
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.frame_with(events, Modifiers::NONE);
        }

        fn frame_with(&mut self, mut events: Vec<Event>, modifiers: Modifiers) {
            self.time += 0.1;
            events.insert(0, Event::ModifiersChanged(modifiers));
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(self.width, 600.0))),
                time: Some(self.time),
                events,
                ..RawInput::default()
            };
            let ctx = self.ctx.clone();
            let mut output = ctx.run_ui(input, |ui| {
                self.editor.canvas(ui, &self.style, &self.choice);
                if self.asking {
                    egui::Modal::new(Id::unique("question")).show(ui.ctx(), |ui| {
                        self.answered |= ui.input(|i| i.key_pressed(Key::Escape));
                    });
                }
            });
            output.textures_delta.clear();
        }

        fn button(at: (f32, f32), pressed: bool, modifiers: Modifiers) -> Event {
            Event::PointerButton {
                pos: at.into(),
                button: PointerButton::Primary,
                pressed,
                modifiers,
            }
        }

        fn drag_with(&mut self, from: (f32, f32), to: (f32, f32), modifiers: Modifiers) {
            self.frame_with(vec![Event::PointerMoved(from.into())], modifiers);
            self.frame_with(vec![Self::button(from, true, modifiers)], modifiers);
            let half = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
            self.frame_with(vec![Event::PointerMoved(half.into())], modifiers);
            self.frame_with(vec![Event::PointerMoved(to.into())], modifiers);
            self.frame_with(vec![Self::button(to, false, modifiers)], modifiers);
            self.frame(vec![]);
        }

        fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
            self.drag_with(from, to, Modifiers::NONE);
        }

        fn click(&mut self, at: (f32, f32)) {
            self.frame(vec![Event::PointerMoved(at.into())]);
            self.frame(vec![Self::button(at, true, Modifiers::NONE)]);
            self.frame(vec![Self::button(at, false, Modifiers::NONE)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            };
            self.frame_with(vec![event], modifiers);
            self.frame(vec![]);
        }

        fn area(&self, mark: usize) -> [f32; 4] {
            let a = self.editor.marks[mark].area();
            [a.left, a.top, a.right, a.bottom]
        }
    }

    #[test]
    fn draws_every_shape_where_it_was_dragged() {
        for (tool, shape) in [
            (Tool::Rectangle, Shape::Rectangle),
            (Tool::Ellipse, Shape::Ellipse),
            (Tool::Triangle, Shape::Triangle),
            (Tool::Line, Shape::Line),
            (Tool::Arrow, Shape::Arrow),
            (Tool::Hide, Shape::Blur),
        ] {
            let mut bench = Bench::new(1000, 900);
            bench.editor.tool = tool;
            bench.drag((100.0, 120.0), (300.0, 200.0));
            assert_eq!(bench.editor.marks.len(), 1, "{tool:?}");
            assert_eq!(bench.editor.marks[0].shape, shape);
            assert_eq!(bench.area(0), [100.0, 120.0, 300.0, 200.0]);
        }
    }

    #[test]
    fn a_hidden_part_of_a_recording_has_its_own_time() {
        let mut bench = Bench::new(1000, 900);
        bench.style.solid = true;
        for (always, span, later) in [(false, Some((3.0, 5.0)), 0), (true, None, 1)] {
            bench.editor.marks.clear();
            bench.editor.set_moment(3.0, 10.0);
            bench.style.always = always;
            bench.editor.tool = Tool::Hide;
            bench.drag((100.0, 100.0), (300.0, 200.0));
            let cover = &bench.editor.marks[0];
            assert_eq!((&cover.shape, cover.span), (&Shape::Cover, span));
            assert_eq!(cover.color, [0, 0, 0, 255]);
            assert_eq!(bench.editor.hidden.len(), 1);
            bench.editor.set_moment(6.0, 10.0);
            bench.frame(vec![]);
            assert_eq!(bench.editor.hidden.len(), later);
            bench.editor.select(None);
        }
    }

    #[test]
    fn a_blur_follows_the_picture_and_its_place() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Hide;
        bench.drag((100.0, 100.0), (300.0, 200.0));
        let made_from = |bench: &Bench| {
            let (area, picture, _) = &bench.editor.blurs[&0];
            (area.left, *picture)
        };
        assert_eq!(made_from(&bench), (100.0, 0));
        bench.editor.replace_image(noise_page(1000, 900));
        bench.frame(vec![]);
        assert_eq!(made_from(&bench), (100.0, 1));
        bench.editor.tool = Tool::Select;
        bench.drag((200.0, 150.0), (250.0, 150.0));
        assert_eq!(made_from(&bench), (150.0, 1));
        bench.key(Key::Delete, Modifiers::NONE);
        assert!(bench.editor.blurs.is_empty() && bench.editor.hidden.is_empty());
    }

    #[test]
    fn draws_by_hand_without_taking_hold_of_earlier_lines() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Pencil;
        bench.drag((100.0, 100.0), (200.0, 150.0));
        // Starts on a corner of the first line.
        bench.drag((200.0, 150.0), (260.0, 110.0));
        bench.editor.tool = Tool::Highlighter;
        bench.drag_with((100.0, 300.0), (400.0, 310.0), Modifiers::SHIFT);
        bench.click((500.0, 300.0));
        assert_eq!(bench.editor.marks.len(), 4);
        assert_eq!(bench.area(0), [100.0, 100.0, 200.0, 150.0]);
        assert_eq!(bench.area(1), [200.0, 110.0, 260.0, 150.0]);
        let level = bench.area(2);
        assert!((level[1] - level[3]).abs() < 0.01 && level[2] > 399.0);
        assert_eq!(bench.area(3), [500.0, 300.0, 500.0, 300.0]);
        let marker = &bench.editor.marks[2];
        assert!(matches!(marker.shape, Shape::Highlighter(_)) && marker.color[3] < 255);
        bench.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(bench.editor.marks.len(), 3);
    }

    #[test]
    fn a_drawing_by_hand_keeps_its_direction_when_resized() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Pencil;
        bench.drag((100.0, 100.0), (200.0, 200.0));
        bench.editor.tool = Tool::Select;
        bench.click((150.0, 150.0));
        // Pulls the top left corner, then the bottom left one.
        bench.drag((100.0, 100.0), (60.0, 80.0));
        assert_eq!(bench.area(0), [60.0, 80.0, 200.0, 200.0]);
        bench.drag((60.0, 200.0), (50.0, 240.0));
        assert_eq!(bench.area(0), [50.0, 80.0, 200.0, 240.0]);
        let mark = &bench.editor.marks[0];
        assert!(mark.a.x < mark.b.x && mark.a.y < mark.b.y);
    }

    #[test]
    fn shift_draws_a_square() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Rectangle;
        bench.drag_with((100.0, 100.0), (300.0, 150.0), Modifiers::SHIFT);
        assert_eq!(bench.area(0), [100.0, 100.0, 300.0, 300.0]);
    }

    #[test]
    fn moves_resizes_and_deletes_a_mark() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Rectangle;
        bench.drag((100.0, 100.0), (200.0, 200.0));
        bench.editor.tool = Tool::Select;
        bench.drag((150.0, 150.0), (180.0, 170.0));
        assert_eq!(bench.area(0), [130.0, 120.0, 230.0, 220.0]);
        bench.drag((230.0, 220.0), (300.0, 260.0));
        assert_eq!(bench.area(0), [130.0, 120.0, 300.0, 260.0]);
        bench.key(Key::Delete, Modifiers::NONE);
        assert!(bench.editor.marks.is_empty());
    }

    #[test]
    fn keys_go_to_a_question_on_top() {
        let mut bench = Bench::new(400, 300);
        bench.editor.tool = Tool::Rectangle;
        bench.drag((50.0, 50.0), (150.0, 120.0));
        assert!(bench.editor.selected.is_some());
        bench.asking = true;
        bench.frame(vec![]);
        bench.frame(vec![]);
        bench.key(Key::Delete, Modifiers::NONE);
        assert_eq!(bench.editor.marks.len(), 1);
        bench.key(Key::Escape, Modifiers::NONE);
        assert!(bench.answered);
    }

    #[test]
    fn undo_and_redo_go_one_change_at_a_time() {
        let mut bench = Bench::new(1000, 900);
        for x in [100.0, 300.0] {
            bench.editor.tool = Tool::Ellipse;
            bench.drag((x, 100.0), (x + 80.0, 180.0));
        }
        bench.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(bench.editor.marks.len(), 1);
        bench.key(Key::Z, Modifiers::COMMAND);
        assert_eq!(bench.editor.marks.len(), 0);
        bench.key(Key::Y, Modifiers::COMMAND);
        bench.key(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(bench.editor.marks.len(), 2);
    }

    #[test]
    fn magnifier_keeps_its_source_when_moved() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Magnifier;
        bench.drag((100.0, 100.0), (200.0, 150.0));
        let source = Area::between(Point::new(100.0, 100.0), Point::new(200.0, 150.0));
        assert_eq!(bench.editor.marks[0].shape, Shape::Magnifier { source });
        let before = bench.area(0);
        let middle = ((before[0] + before[2]) / 2.0, (before[1] + before[3]) / 2.0);
        bench.drag(middle, (middle.0 + 40.0, middle.1 + 60.0));
        assert_eq!(bench.editor.marks.len(), 1);
        assert_eq!(bench.area(0)[0], before[0] + 40.0);
        assert_eq!(bench.editor.marks[0].shape, Shape::Magnifier { source });
    }

    #[test]
    fn zoom_to_area_fills_the_window_with_it() {
        let mut bench = Bench::new(3000, 3000);
        bench.editor.tool = Tool::ZoomTo;
        bench.drag((100.0, 100.0), (300.0, 200.0));
        let zoom = bench.editor.zoom.unwrap();
        assert!((3.5..=4.0).contains(&zoom), "zoom was {zoom}");
        assert!(bench.editor.marks.is_empty());
        // Marks still land where the pointer is after zooming.
        bench.frame(vec![]);
        bench.editor.tool = Tool::Rectangle;
        bench.drag((200.0, 200.0), (400.0, 400.0));
        let area = bench.editor.marks[0].area();
        assert!(area.left > 100.0 && area.right < 300.0, "{area:?}");
        assert!((area.width() - 200.0 / zoom).abs() < 0.5);
    }

    #[test]
    fn a_fitted_picture_follows_the_window_size() {
        let mut bench = Bench::new(1600, 900);
        bench.editor.zoom = None;
        for (width, expected) in [(100.0, 0.05..0.06), (800.0, 0.48..0.5)] {
            bench.width = width;
            bench.frame(vec![]);
            let zoom = bench.editor.shown_zoom;
            assert!(expected.contains(&zoom), "{zoom} at width {width}");
        }
    }

    #[test]
    fn empty_text_boxes_disappear() {
        let mut bench = Bench::new(1000, 900);
        bench.editor.tool = Tool::Text;
        bench.click((200.0, 200.0));
        assert_eq!(bench.editor.marks.len(), 1);
        assert!(bench.editor.finished_marks().is_empty());
        bench.click((600.0, 500.0));
        assert!(bench.editor.marks.is_empty());
    }

    #[test]
    fn only_loads_the_visible_part_of_a_long_capture() {
        let bench = Bench::new(1000, 20_000);
        assert!(
            bench.editor.tiles.len() <= 2,
            "{}",
            bench.editor.tiles.len()
        );
    }

    #[test]
    fn watermark_needs_text_or_a_readable_logo() {
        let mut editor = Editor::new(noise_page(100, 100));
        let mut choice = WatermarkChoice::default();
        assert!(editor.watermark(&choice).is_none());
        choice.enabled = true;
        choice.text = "Mine".into();
        assert!(editor.watermark(&choice).is_some());
        choice.use_logo = true;
        assert!(editor.watermark(&choice).is_none());
        choice.logo = Some("missing.png".into());
        assert!(editor.watermark(&choice).is_none());
    }

    #[test]
    fn a_mark_in_a_recording_shows_from_the_moment_it_is_placed() {
        let mut bench = Bench::new(400, 300);
        bench.editor.set_moment(3.0, 10.0);
        bench.editor.tool = Tool::Rectangle;
        bench.drag((20.0, 20.0), (120.0, 90.0));
        assert_eq!(bench.editor.marks[0].span, Some((3.0, 5.0)));

        // Gone at another moment, so it cannot be clicked there either.
        bench.editor.tool = Tool::Select;
        bench.editor.set_moment(6.0, 10.0);
        assert_eq!(bench.editor.selected, None);
        bench.click((60.0, 50.0));
        assert_eq!(bench.editor.selected, None);
        bench.editor.set_moment(4.0, 10.0);
        bench.click((60.0, 50.0));
        assert_eq!(bench.editor.selected, Some(0));

        // At the end it stays long enough to be seen.
        bench.editor.set_moment(10.0, 10.0);
        bench.editor.tool = Tool::Line;
        bench.drag((20.0, 120.0), (120.0, 190.0));
        assert_eq!(bench.editor.marks[1].span, Some((9.5, 10.0)));
        assert!(bench.editor.in_time(&bench.editor.marks[1]));

        bench.style.always = true;
        bench.editor.tool = Tool::Ellipse;
        bench.drag((220.0, 120.0), (320.0, 190.0));
        assert_eq!(bench.editor.marks[2].span, None);
        assert_eq!(bench.editor.next_change(4.0), Some(5.0));

        // A single picture gets only what shows at that moment.
        bench.editor.set_moment(4.0, 10.0);
        let shapes: Vec<_> = bench.editor.marks_in_time();
        let shapes: Vec<_> = shapes.into_iter().map(|m| m.shape).collect();
        assert_eq!(shapes, [Shape::Rectangle, Shape::Ellipse]);
    }

    #[test]
    fn dragging_a_bar_moves_the_mark_in_time() {
        let mut bench = Bench::new(400, 300);
        bench.editor.set_moment(3.0, 10.0);
        bench.editor.tool = Tool::Rectangle;
        bench.drag((20.0, 20.0), (120.0, 90.0));
        let ctx = egui::Context::default();
        let mut moment = None;
        let mut frame = |editor: &mut Editor, events: Vec<Event>| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 100.0))),
                events,
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let used = editor.timeline(ui, egui::Rangef::new(0.0, 500.0));
                moment = used.or(moment);
            });
            output.textures_delta.clear();
        };
        // 50 points are one second, so the bar goes from 150 to 250.
        let editor = &mut bench.editor;
        frame(editor, vec![Event::PointerMoved(pos2(200.0, 5.0))]);
        frame(
            editor,
            vec![Bench::button((200.0, 5.0), true, Modifiers::NONE)],
        );
        frame(editor, vec![Event::PointerMoved(pos2(240.0, 5.0))]);
        frame(editor, vec![Event::PointerMoved(pos2(300.0, 5.0))]);
        frame(
            editor,
            vec![Bench::button((300.0, 5.0), false, Modifiers::NONE)],
        );
        let (start, end) = editor.marks[0].span.unwrap();
        assert!((start - 5.0).abs() < 0.01 && (end - 7.0).abs() < 0.01);
        assert_eq!(moment, Some(start));
    }
}
