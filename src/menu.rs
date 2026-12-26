//! The menu before a capture: toggles on one page and a single button to start.
//! Only options that matter for the chosen mode are shown.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Painter, Rect, Response, RichText,
    Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::record::Format;
use crate::screen::Permission;
use crate::session::Mode;
use crate::settings::{Extent, Settings};

pub const BLUE: Color32 = Color32::from_rgb(20, 100, 190);
pub const RED: Color32 = Color32::from_rgb(190, 40, 40);
/// Room for the largest page and a warning below it, and little more.
pub const SIZE: Vec2 = vec2(620.0, 576.0);
const GAP: f32 = 16.0;
const WIDTH: f32 = 560.0;
/// Room for the names in front of the options.
const NAMES: f32 = 92.0;

/// Something to capture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    Area,
    Screen,
    LongPage,
    RecordArea,
    RecordScreen,
    Draw,
}

impl Task {
    pub fn whole_screen(self) -> bool {
        matches!(self, Self::Screen | Self::RecordScreen)
    }

    pub fn records(self) -> bool {
        matches!(self, Self::RecordArea | Self::RecordScreen)
    }

    /// What the user has to allow first, on systems that ask.
    pub fn needs(self, settings: &Settings) -> &'static [Permission] {
        if self == Self::LongPage && !settings.user_scrolls() {
            &[Permission::SeeScreen, Permission::ControlMouse]
        } else {
            &[Permission::SeeScreen]
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    Do(Task),
    Open,
}

impl Task {
    pub fn chosen(settings: &Settings) -> Self {
        if settings.draw {
            return Self::Draw;
        }
        match (settings.record, settings.extent) {
            (true, Extent::Whole) => Self::RecordScreen,
            (true, _) => Self::RecordArea,
            (false, Extent::Part) => Self::Area,
            (false, Extent::Whole) => Self::Screen,
            (false, Extent::LongPage) => Self::LongPage,
        }
    }
}

/// Shows the menu. Returns what was picked, if anything.
pub fn show(ui: &mut Ui, settings: &mut Settings) -> Option<Pick> {
    let mut pick = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        let width = WIDTH.min(ui.available_width() - 2.0 * GAP);
        let side = ((ui.available_width() - width) / 2.0).max(0.0);
        ui.add_space((ui.available_height() * 0.04).clamp(8.0, 80.0));
        ui.horizontal_top(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_width(width);
                pick = page(ui, settings);
            });
        });
    });
    pick
}

fn page(ui: &mut Ui, settings: &mut Settings) -> Option<Pick> {
    let third = vec2((ui.available_width() - 16.0) / 3.0, 44.0);
    let mut start = match (settings.draw, settings.record) {
        (true, _) => Start::Draw,
        (_, true) => Start::Record,
        _ => Start::Capture,
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (choice, name) in [
            (Start::Capture, "Capture a picture"),
            (Start::Record, "Record the screen"),
            (Start::Draw, "Draw on the screen"),
        ] {
            toggle(ui, &mut start, choice, name, third, 16.0);
        }
    });
    settings.draw = start == Start::Draw;
    if start != Start::Draw {
        settings.record = start == Start::Record;
    }
    ui.add_space(GAP);

    let task = Task::chosen(settings);
    if task == Task::Draw {
        draw_options(ui, settings);
    } else {
        capture_options(ui, settings);
    }
    let task = Task::chosen(settings);

    ui.add_space(GAP);
    let (name, color) = match task {
        Task::Draw => ("Start drawing", BLUE),
        Task::RecordArea | Task::RecordScreen => ("Start recording", RED),
        _ => ("Capture", BLUE),
    };
    let full = vec2(ui.available_width(), 46.0);
    let text = RichText::new(name).size(18.0).color(Color32::WHITE);
    let start = egui::Button::new(text).fill(color).min_size(full);
    let started = ui.horizontal(|ui| ui.add(start).clicked()).inner;
    ui.horizontal(|ui| {
        ui.label(match task {
            Task::LongPage => {
                "Drag over the part that scrolls. Press Esc as soon as you have enough."
            }
            Task::RecordArea | Task::RecordScreen => "Press Esc to finish. There is no sound.",
            Task::Area => "Next, drag over the part you want.",
            Task::Screen => "",
            Task::Draw => "A small toolbar opens on top of everything.",
        });
    });
    ui.add_space(GAP);
    let open = ui.button("Open a picture or video…").clicked();
    if started {
        Some(Pick::Do(task))
    } else {
        open.then_some(Pick::Open)
    }
}

/// What the first page starts with.
#[derive(Clone, Copy, PartialEq)]
enum Start {
    Capture,
    Record,
    Draw,
}

fn draw_options(ui: &mut Ui, settings: &mut Settings) {
    ui.label(
        RichText::new("Draw over anything on your screen, then capture or record it.").size(15.0),
    );
    ui.label("You can switch between drawing and using your apps at any time.");
    ui.add_space(GAP);
    ui.strong("If you record");
    recording_options(ui, settings);
}

fn recording_options(ui: &mut Ui, settings: &mut Settings) {
    row(ui, "File", |ui| {
        option(ui, &mut settings.record_as, Format::Mp4, "Video (MP4)");
        option(ui, &mut settings.record_as, Format::Gif, "Animated GIF");
    });
    row(ui, "Size", |ui| {
        for (scale, name) in [(1.0, "100%"), (0.75, "75%"), (0.5, "50%")] {
            option(ui, &mut settings.record_scale, scale, name);
        }
    });
}

fn capture_options(ui: &mut Ui, settings: &mut Settings) {
    if settings.record && settings.extent == Extent::LongPage {
        settings.extent = Extent::Part;
    }
    let mut cards = vec![
        (
            Extent::Part,
            "Part of the screen",
            "Drag over it",
            draw_area as Icon,
        ),
        (
            Extent::Whole,
            "Whole screen",
            "Everything you see",
            draw_screen,
        ),
    ];
    if !settings.record {
        cards.push((
            Extent::LongPage,
            "Long page",
            "Web, PDF, Word",
            draw_long_page,
        ));
    }
    let gap = 8.0;
    let count = cards.len() as f32;
    let size = vec2((ui.available_width() - gap * (count - 1.0)) / count, 132.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (extent, name, note, icon) in cards {
            let chosen = settings.extent == extent;
            if card(ui, size, chosen, name, note, icon).clicked() {
                settings.extent = extent;
            }
        }
    });
    ui.add_space(GAP);

    if settings.record {
        recording_options(ui, settings);
    } else if settings.extent == Extent::LongPage {
        row(ui, "It goes on", |ui| {
            option(ui, &mut settings.direction, Mode::Down, "Down");
            option(ui, &mut settings.direction, Mode::Right, "To the right");
            option(ui, &mut settings.direction, Mode::Both, "Both");
        });
        if settings.direction != Mode::Both {
            row(ui, "Scrolling", |ui| {
                option(ui, &mut settings.by_hand, false, "Scroll for me");
                option(ui, &mut settings.by_hand, true, "I scroll");
            });
        }
    }
    row(ui, "Start", |ui| {
        for (seconds, name) in [(0, "At once"), (3, "After 3 s"), (10, "After 10 s")] {
            option(ui, &mut settings.delay, seconds, name);
        }
    });
}

// ----- Parts of a page -----

fn row(ui: &mut Ui, name: &str, options: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(NAMES, 30.0), Sense::hover());
        let color = ui.visuals().text_color();
        let font = FontId::proportional(15.0);
        ui.painter()
            .text(rect.left_center(), Align2::LEFT_CENTER, name, font, color);
        options(ui);
    });
}

fn option<T: PartialEq>(ui: &mut Ui, value: &mut T, choice: T, name: &str) {
    toggle(ui, value, choice, name, vec2(124.0, 30.0), 14.0);
}

/// A button that stays down. One of several is chosen at a time.
fn toggle<T: PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    choice: T,
    name: &str,
    size: Vec2,
    text_size: f32,
) {
    let chosen = *value == choice;
    let mut text = RichText::new(name).size(text_size);
    if chosen {
        text = text.color(Color32::WHITE);
    }
    let mut button = egui::Button::new(text).min_size(size);
    if chosen {
        button = button.fill(BLUE);
    }
    let response = ui.add(button);
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    if response.clicked() {
        *value = choice;
    }
}

pub fn big_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).size(15.0).color(Color32::WHITE))
        .fill(BLUE)
        .min_size(vec2(150.0, 34.0))
}

type Icon = fn(&Painter, Rect, Stroke);

/// A large toggle with a picture.
fn card(ui: &mut Ui, size: Vec2, chosen: bool, name: &str, note: &str, icon: Icon) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, name));
    let look = *ui.style().interact(&response);
    let edge = if chosen {
        Stroke::new(3.0, BLUE)
    } else if response.hovered() || response.has_focus() {
        Stroke::new(1.5, look.text_color())
    } else {
        look.bg_stroke
    };
    let round = CornerRadius::same(8);
    ui.painter()
        .rect(rect, round, look.weak_bg_fill, edge, StrokeKind::Inside);

    let place = Rect::from_center_size(pos2(rect.center().x, rect.top() + 40.0), vec2(56.0, 44.0));
    icon(ui.painter(), place, Stroke::new(2.5, look.text_color()));
    let text = Rect::from_min_max(
        pos2(rect.left() + 6.0, place.bottom() + 12.0),
        rect.max - vec2(6.0, 6.0),
    );
    let mut inside = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text)
            .layout(Layout::top_down(Align::Center)),
    );
    let label = |text| egui::Label::new(text).selectable(false).wrap();
    inside.add(label(
        RichText::new(name)
            .font(FontId::proportional(16.0))
            .color(look.text_color()),
    ));
    inside.add(label(RichText::new(note)));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ----- Icons -----

fn draw_area(painter: &Painter, rect: Rect, line: Stroke) {
    let corners = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
    ];
    painter.extend(egui::Shape::dashed_line(&corners, line, 6.0, 5.0));
}

fn draw_screen(painter: &Painter, rect: Rect, line: Stroke) {
    let screen = Rect::from_min_max(rect.min, rect.max - vec2(0.0, 9.0));
    painter.rect(screen, 3.0, BLUE, line, StrokeKind::Inside);
    let foot = rect.center_bottom();
    painter.line_segment([foot - vec2(12.0, 0.0), foot + vec2(12.0, 0.0)], line);
    painter.line_segment([foot, foot - vec2(0.0, 9.0)], line);
}

/// A sheet that runs on below, with an arrow.
fn draw_long_page(painter: &Painter, rect: Rect, line: Stroke) {
    let page = Rect::from_center_size(rect.center(), vec2(34.0, rect.height()));
    painter.rect_stroke(page, 3.0, line, StrokeKind::Inside);
    let arrow = Stroke::new(3.0, BLUE);
    let tip = page.center_bottom() - vec2(0.0, 9.0);
    painter.line_segment([page.center_top() + vec2(0.0, 10.0), tip], arrow);
    painter.line(
        vec![tip + vec2(-8.0, -8.0), tip, tip + vec2(8.0, -8.0)],
        arrow,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_to_control_the_mouse_only_when_the_app_scrolls() {
        let mut settings = Settings::default();
        let asks = |task: Task, s: &Settings| task.needs(s).contains(&Permission::ControlMouse);
        for task in [
            Task::Area,
            Task::Screen,
            Task::RecordArea,
            Task::RecordScreen,
            Task::Draw,
        ] {
            assert_eq!(task.needs(&settings), [Permission::SeeScreen]);
        }
        assert!(asks(Task::LongPage, &settings));
        settings.by_hand = true;
        assert!(!asks(Task::LongPage, &settings));
        // Going both ways is always done by the app.
        settings.direction = Mode::Both;
        assert!(asks(Task::LongPage, &settings));
    }

    /// Shows the menu, clicks the middle of whatever carries `name`.
    fn click(settings: &mut Settings, width: f32, name: &str) -> Option<Pick> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 1200.0));
        let mut frame = |events: Vec<egui::Event>| {
            let mut pick = None;
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| pick = show(ui, settings));
            });
            output.textures_delta.clear();
            (pick, output)
        };
        frame(vec![]);
        let (_, output) = frame(vec![]);
        let tree = output.platform_output.accesskit_update.unwrap();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(name))
            .unwrap_or_else(|| panic!("no {name}"));
        let at = node.bounds().unwrap();
        let pos = pos2((at.x0 + at.x1) as f32 / 2.0, (at.y0 + at.y1) as f32 / 2.0);
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos)]);
        frame(vec![press(true)]);
        frame(vec![press(false)]).0
    }

    #[test]
    fn the_button_starts_what_the_toggles_say() {
        let settings = &mut Settings::default();
        for width in [1100.0, 500.0] {
            for (mode, extent, start, task) in [
                (
                    "Capture a picture",
                    "Part of the screen",
                    "Capture",
                    Task::Area,
                ),
                ("Capture a picture", "Whole screen", "Capture", Task::Screen),
                ("Capture a picture", "Long page", "Capture", Task::LongPage),
                (
                    "Record the screen",
                    "Part of the screen",
                    "Start recording",
                    Task::RecordArea,
                ),
                (
                    "Record the screen",
                    "Whole screen",
                    "Start recording",
                    Task::RecordScreen,
                ),
            ] {
                assert_eq!(click(settings, width, mode), None);
                assert_eq!(click(settings, width, extent), None);
                assert_eq!(click(settings, width, start), Some(Pick::Do(task)));
            }
            assert_eq!(
                click(settings, width, "Open a picture or video…"),
                Some(Pick::Open)
            );
        }
    }

    #[test]
    fn drawing_first_leaves_the_other_choices_alone() {
        let settings = &mut Settings::default();
        for width in [1100.0, 500.0] {
            click(settings, width, "Record the screen");
            click(settings, width, "Whole screen");
            click(settings, width, "Draw on the screen");
            let start = click(settings, width, "Start drawing");
            assert_eq!(start, Some(Pick::Do(Task::Draw)));
            assert!(settings.record && settings.extent == Extent::Whole);
            click(settings, width, "Capture a picture");
            assert_eq!(
                click(settings, width, "Capture"),
                Some(Pick::Do(Task::Screen))
            );
        }
    }

    /// Where the lowest button of the menu ends and where the room for it does,
    /// with a warning below the menu.
    fn lowest(settings: &mut Settings) -> (f32, f32) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(crate::app::style);
        let mut room = 0.0;
        let mut frame = || {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SIZE)),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::Panel::bottom("status").show(ui, |ui| {
                    ui.label(Permission::SeeScreen.explanation());
                    let _ = ui.button("Open System Settings");
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    room = ui.max_rect().bottom();
                    show(ui, settings);
                });
            });
            output.textures_delta.clear();
            output
        };
        frame();
        let tree = frame().platform_output.accesskit_update.unwrap();
        let (_, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Open a picture or video…"))
            .unwrap();
        (node.bounds().unwrap().y1 as f32, room)
    }

    #[test]
    fn every_page_fits_without_scrolling_and_wastes_little() {
        let mut spare = f32::INFINITY;
        for (draw, record, extent) in [
            (true, false, Extent::Part),
            (false, true, Extent::Part),
            (false, false, Extent::Part),
            (false, false, Extent::Whole),
            (false, false, Extent::LongPage),
        ] {
            let settings = &mut Settings {
                draw,
                record,
                extent,
                ..Settings::default()
            };
            let (end, room) = lowest(settings);
            println!("draw {draw} record {record}: ends at {end} of {room}");
            spare = spare.min(room - end);
        }
        assert!((0.0..24.0).contains(&spare), "{spare} to spare");
    }

    #[test]
    fn options_are_remembered() {
        let settings = &mut Settings::default();
        for name in ["Long page", "To the right", "I scroll", "After 3 s"] {
            assert_eq!(click(settings, 1100.0, name), None);
        }
        assert!(settings.direction == Mode::Right && settings.by_hand && settings.delay == 3);
        // A recording cannot be a long page.
        assert_eq!(click(settings, 1100.0, "Record the screen"), None);
        assert_eq!(click(settings, 1100.0, "Animated GIF"), None);
        assert!(settings.record_as == Format::Gif && settings.extent == Extent::Part);
    }
}
