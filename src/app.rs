//! The app window and the steps of a capture: the menu, hide, take a picture,
//! let the user choose an area, scroll or record if asked, then edit.

use std::path::PathBuf;
use std::sync::Arc;

use std::sync::mpsc::{Receiver, TryRecvError, channel, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, Vec2, ViewportCommand, WindowLevel, pos2, vec2,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use image::RgbaImage;

use crate::clip::{Clip, Work};
use crate::editor::{Editor, panel_id, to_egui};
use crate::export::{self, Options};
use crate::instance::{self, Claim, Door, Knock};
use crate::markup;
use crate::menu::{self, Pick, Task, big_button};
use crate::record::{self, Format, Progress, Recipe};
use crate::screen::{Job, Permission, Place, Region, Shot, capture_scrolling, shoot};
use crate::session::{Capture, Control, End};
use crate::settings::Settings;
use crate::sketch::{self, Action, Sketch};
use crate::text::Typeface;

/// The window while it is the editor. The menu needs much less.
const WINDOW: Vec2 = vec2(1100.0, 760.0);
/// Where the window comes back after a capture.
const CORNER: Pos2 = pos2(80.0, 60.0);
const PANEL: Vec2 = vec2(330.0, 118.0);
/// Time for windows to finish hiding or moving before the screen is read.
const SETTLE: Duration = Duration::from_millis(350);
/// Taking a picture of the screen never takes this long unless it is stuck.
const SHOOTING_LIMIT: Duration = Duration::from_secs(10);
const APP_ID: &str = "awesome-capture";
const STORAGE_KEY: &str = "settings";

/// A recording that is being edited. The editor shows one moment of it.
struct Film {
    clip: Arc<Clip>,
    /// The moment to show and the one that is shown, in seconds.
    wanted: f32,
    shown: f32,
    looking: Option<Receiver<Result<RgbaImage, String>>>,
    playing: Option<Playing>,
}

/// Pictures arrive a little early and wait here until they are due.
struct Playing {
    pictures: Receiver<Result<(RgbaImage, Duration), String>>,
    next: Option<(RgbaImage, Duration)>,
    from: Duration,
    started: Instant,
}

/// Work on a file while the window stays usable.
struct Saving {
    result: Receiver<Result<String, String>>,
    work: Arc<Work>,
}

enum Stage {
    /// The menu, or the editor if there is something to edit.
    Main,
    /// A small panel counts down, so that menus can be opened.
    Waiting { until: Instant, task: Task },
    /// The window is hidden while the picture is taken.
    Shooting {
        result: Receiver<Result<Shot, String>>,
        since: Instant,
        task: Task,
    },
    Choosing {
        shot: Shot,
        texture: TextureHandle,
        start: Option<Pos2>,
        task: Task,
    },
    Scrolling {
        control: Arc<Control>,
        result: Receiver<Result<Capture, String>>,
        by_hand: bool,
    },
    Recording {
        progress: Arc<Progress>,
        result: Receiver<Result<(Clip, RgbaImage), String>>,
    },
    /// The window is see-through and covers the screen.
    Drawing,
}

/// What to do once the user agrees to lose unsaved work.
#[derive(Clone, PartialEq, Eq)]
enum Leave {
    Menu,
    Capture(Task),
    Open(PathBuf),
    Close,
}

struct App {
    settings: Settings,
    stage: Stage,
    /// Drawings on the live screen, until they are captured or thrown away.
    sketch: Option<Sketch>,
    editor: Option<Editor>,
    /// Set if the editor shows a recording.
    film: Option<Film>,
    message: String,
    /// The size last given to the ordinary window. None if a capture has turned
    /// it into something else.
    sized: Option<Vec2>,
    /// What the last capture could not start without.
    missing: Option<Permission>,
    #[cfg(target_os = "macos")]
    following: Option<(bool, bool)>,
    asking: Option<Leave>,
    closing: bool,
    saving: Option<Saving>,
    clipboard: Option<arboard::Clipboard>,
    keys: Option<Keys>,
    /// Later starts of the app, which this window answers instead.
    knocks: Receiver<Knock>,
}

/// Opens the app window, or brings the one that is already open to the front.
/// Returns when it is closed.
pub fn run(open: Option<PathBuf>) -> Result<(), String> {
    let folder = eframe::storage_dir(APP_ID).unwrap_or_else(|| std::env::temp_dir().join(APP_ID));
    let mut door = match instance::claim(&folder, open.as_deref())? {
        Claim::First(door) => door,
        Claim::Answered => return Ok(()),
    };
    let first = open.map(|path| open_path(&path)).transpose()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Awesome Capture")
            .with_inner_size(size_for(first.is_some()))
            // On a Mac the icon belongs to the app, not to the window.
            .with_icon(if cfg!(target_os = "macos") {
                egui::IconData::default()
            } else {
                icon()
            })
            // Only used while drawing on the screen.
            .with_transparent(true),
        centered: true,
        // The window changes size and place during a capture, so the last
        // one is not worth restoring.
        persist_window: false,
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(|creation| Ok(Box::new(App::new(creation, first, &mut door)))),
    )
    .map_err(|e| format!("Could not open the window: {e}"))
}

/// A recording that runs beside the window.
type Filming = (Arc<Progress>, Receiver<Result<(Clip, RgbaImage), String>>);

/// What was opened: something to edit, the recording it belongs to, and a note.
type Opened = (Editor, Option<Film>, String);

fn open_path(path: &std::path::Path) -> Result<Opened, String> {
    let problem = |e: String| format!("Could not open {}: {e}", path.display());
    let Some(format) = Clip::kind(path) else {
        let image = image::open(path)
            .map_err(|e| problem(e.to_string()))?
            .to_rgba8();
        return Ok((opened(image), None, String::new()));
    };
    let clip = Clip::open(path, format).map_err(problem)?;
    let first = clip.picture_at(Duration::ZERO).map_err(problem)?;
    if clip.is_still() {
        return Ok((opened(first), None, String::new()));
    }
    let note = if clip.has_sound() {
        "The sound does not play here. It is kept when you save."
    } else {
        ""
    };
    Ok((opened(first), Some(Film::new(clip)), note.into()))
}

fn opened(image: RgbaImage) -> Editor {
    let mut editor = Editor::new(image);
    editor.unsaved = false;
    editor
}

impl App {
    fn new(
        creation: &eframe::CreationContext<'_>,
        opened: Option<Opened>,
        door: &mut Door,
    ) -> Self {
        let (editor, film, message) = match opened {
            Some((editor, film, note)) => (Some(editor), film, note),
            None => (None, None, String::new()),
        };
        let ctx = creation.egui_ctx.clone();
        let knocks = door.listen(move || ctx.request_repaint());
        let settings: Settings = creation
            .storage
            .and_then(|s| eframe::get_value(s, STORAGE_KEY))
            .unwrap_or_default();
        creation.egui_ctx.all_styles_mut(style);
        let sized = Some(size_for(editor.is_some()));
        Self {
            settings,
            stage: Stage::Main,
            sketch: None,
            editor,
            film,
            message,
            sized,
            missing: None,
            #[cfg(target_os = "macos")]
            following: None,
            asking: None,
            closing: false,
            saving: None,
            clipboard: None,
            keys: Keys::new(&creation.egui_ctx),
            knocks,
        }
    }

    // ----- Capture steps -----

    fn at_risk(&self) -> bool {
        match &self.sketch {
            Some(sketch) => sketch.has_drawings(),
            None => self.editor.as_ref().is_some_and(|e| e.unsaved),
        }
    }

    /// Asks first if there is unsaved work.
    fn leave(&mut self, ctx: &egui::Context, leave: Leave) {
        if self.at_risk() {
            self.asking = Some(leave);
        } else {
            self.leave_now(ctx, leave);
        }
    }

    fn leave_now(&mut self, ctx: &egui::Context, leave: Leave) {
        if self.sketch.take().is_some() {
            self.restore_window(ctx);
        }
        match leave {
            Leave::Menu => {
                self.editor = None;
                self.film = None;
                self.message.clear();
                self.missing = None;
            }
            Leave::Capture(task) => self.start(ctx, task),
            Leave::Open(path) => self.open_file(&path),
            Leave::Close => {
                self.closing = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn open(&mut self, frame: &eframe::Frame) {
        let picked = rfd::FileDialog::new()
            .set_parent(frame)
            .add_filter(
                "Pictures and videos",
                &["png", "jpg", "jpeg", "mp4", "m4v", "mov", "gif"],
            )
            .pick_file();
        if let Some(path) = picked {
            self.open_file(&path);
        }
    }

    fn open_file(&mut self, path: &std::path::Path) {
        match open_path(path) {
            Ok((editor, film, note)) => {
                self.edit(editor, note);
                self.film = film;
            }
            Err(problem) => self.message = problem,
        }
    }

    /// The app was started again while this window is open.
    fn answer(&mut self, ctx: &egui::Context, knock: Knock) {
        // A window that is closing leaves the visitor to open a new one.
        if self.closing {
            return;
        }
        // In the middle of a capture, coming to the front would disturb it.
        if matches!(self.stage, Stage::Main) {
            for command in [
                ViewportCommand::Minimized(false),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ] {
                ctx.send_viewport_cmd(command);
            }
            if let Some(path) = knock.file.clone()
                && self.asking.is_none()
            {
                self.leave(ctx, Leave::Open(path));
            }
        }
        knock.answer();
    }

    fn start(&mut self, ctx: &egui::Context, task: Task) {
        self.message.clear();
        self.missing = task
            .needs(&self.settings)
            .iter()
            .copied()
            .find(|permission| !permission.granted());
        if let Some(permission) = self.missing {
            // The shortcut works while the window is out of sight.
            for command in [
                ViewportCommand::Minimized(false),
                ViewportCommand::Visible(true),
                ViewportCommand::Focus,
            ] {
                ctx.send_viewport_cmd(command);
            }
            self.message = permission.explanation().into();
            return;
        }
        if task == Task::Draw {
            match Place::under_mouse() {
                Ok(place) => {
                    self.editor = None;
                    self.film = None;
                    self.sketch = Some(Sketch::new(place));
                    self.draw(ctx);
                }
                Err(problem) => self.message = problem,
            }
            return;
        }
        if self.settings.delay == 0 {
            self.shoot(ctx, task);
            return;
        }
        let screen = ctx.input(|i| i.viewport().monitor_size);
        let corner = pos2(screen.map_or(16.0, |s| s.x - PANEL.x - 16.0), 16.0);
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
        Self::shrink_to_panel(ctx, corner);
        self.stage = Stage::Waiting {
            until: Instant::now() + Duration::from_secs(self.settings.delay),
            task,
        };
    }

    /// Covers the screen with the see-through window, with the drawings so far.
    fn draw(&mut self, ctx: &egui::Context) {
        if let Some(sketch) = &mut self.sketch {
            sketch.cover_screen(ctx, units_per_point(ctx));
            self.stage = Stage::Drawing;
        }
    }

    /// Back to where a capture was started from.
    fn give_up(&mut self, ctx: &egui::Context) {
        if self.sketch.is_some() {
            self.draw(ctx);
        } else {
            self.restore_window(ctx);
        }
    }

    /// A finished picture of `region`, with what was drawn on the screen there.
    fn edit_picture(&mut self, ctx: &egui::Context, image: RgbaImage, region: Region) {
        let marks = self.sketch.take().map(|sketch| {
            let marks = sketch.editor.finished_marks();
            sketch::fit(marks, region, image.width())
        });
        self.restore_window(ctx);
        let editor = Editor::with_marks(image, marks.unwrap_or_default());
        self.edit(editor, String::new());
    }

    /// Records while the user goes on drawing.
    fn record_drawing(&mut self, ctx: &egui::Context, region: Region) {
        // Keeps the toolbar out, and the drawings, which are added as marks.
        ctx.send_viewport_cmd(ViewportCommand::ContentProtected(true));
        let Some(place) = self.sketch.as_ref().map(|s| s.place) else {
            return;
        };
        let (progress, result) = self.start_recording(ctx, &place, region);
        if let Some(sketch) = &mut self.sketch {
            sketch.recording = Some(sketch::Recording::new(progress, result, region));
        }
    }

    fn drawing_screen(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Some(sketch) = &mut self.sketch else {
            return;
        };
        let region = sketch.place.region();
        sketch.asking = self.asking.is_some();
        let action = sketch.show(
            ui,
            &mut self.settings.style,
            &mut self.settings.draw_part,
            &self.message,
            units_per_point(&ctx),
        );
        let part = self.settings.draw_part;
        if self.asking.is_none() {
            match action {
                Some(Action::Capture) if part => self.shoot(&ctx, Task::Area),
                Some(Action::Capture) => self.shoot(&ctx, Task::Screen),
                Some(Action::Record) if part => self.shoot(&ctx, Task::RecordArea),
                Some(Action::Record) => self.record_drawing(&ctx, region),
                Some(Action::Done) => self.end_drawn_recording(),
                Some(Action::Close) => self.leave(&ctx, Leave::Menu),
                None => {}
            }
        }
        self.ask(&ctx);
    }

    fn end_drawn_recording(&self) {
        if let Some(recording) = self.sketch.as_ref().and_then(|s| s.recording.as_ref()) {
            recording.progress.stop();
        }
    }

    fn shoot(&mut self, ctx: &egui::Context, task: Task) {
        self.message.clear();
        ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(false));
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        let monitor = self.sketch.as_ref().map(|s| s.place.monitor_id);
        let (send, result) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            thread::sleep(SETTLE);
            let _ = send.send(shoot(monitor));
            ctx.request_repaint();
        });
        self.stage = Stage::Shooting {
            result,
            since: Instant::now(),
            task,
        };
    }

    fn choose(&mut self, ctx: &egui::Context, shot: Shot, task: Task) {
        let picture = match &self.sketch {
            Some(sketch) => {
                let marks = sketch.editor.finished_marks();
                let marks = sketch::fit(marks, shot.place.region(), shot.image.width());
                let drawn = markup::render(&shot.image, &marks, None, &Typeface::load());
                export::shrink_to_fit(&drawn, 8192).into_owned()
            }
            None => export::shrink_to_fit(&shot.image, 8192).into_owned(),
        };
        let texture = ctx.load_texture("screen", to_egui(&picture), TextureOptions::LINEAR);
        let per_point = units_per_point(ctx);
        if cfg!(target_os = "macos") {
            // Full screen moves the window to a desktop of its own there, and
            // its slow end undoes what is done to the window in the meantime.
            sketch::cover(ctx, &shot.place, per_point);
        } else {
            let corner = pos2(shot.place.origin.0 as f32, shot.place.origin.1 as f32) / per_point;
            ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(corner));
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        self.stage = Stage::Choosing {
            shot,
            texture,
            start: None,
            task,
        };
    }

    /// Turns the window into the small panel shown during long captures.
    fn show_panel(ctx: &egui::Context, screen: &Place, region: Region) {
        let per_point = units_per_point(ctx);
        let place = panel_place(screen, region, PANEL * per_point);
        Self::shrink_to_panel(ctx, place / per_point);
    }

    fn shrink_to_panel(ctx: &egui::Context, place: Pos2) {
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(PANEL));
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(place));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
        // Keeps the panel out of the capture where the system supports it.
        ctx.send_viewport_cmd(ViewportCommand::ContentProtected(true));
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    }

    fn record(&mut self, ctx: &egui::Context, screen: &Place, region: Region) {
        ctx.send_viewport_cmd(ViewportCommand::Decorations(false));
        Self::show_panel(ctx, screen, region);
        let (progress, result) = self.start_recording(ctx, screen, region);
        self.stage = Stage::Recording { progress, result };
    }

    fn start_recording(&self, ctx: &egui::Context, screen: &Place, region: Region) -> Filming {
        let progress = Arc::<Progress>::default();
        let (send, result) = channel();
        let format = self.settings.record_as;
        let recipe = Recipe {
            monitor_id: screen.monitor_id,
            region,
            format,
            scale: self.settings.record_scale,
            path: Clip::new_path(format),
        };
        let (shared, ctx) = (progress.clone(), ctx.clone());
        thread::spawn(move || {
            thread::sleep(SETTLE * 2);
            let outcome = record::record(recipe, &shared).and_then(|clip| {
                let first = clip.picture_at(Duration::ZERO)?;
                Ok((clip, first))
            });
            let _ = send.send(outcome);
            ctx.request_repaint();
        });
        (progress, result)
    }

    fn scroll(&mut self, ctx: &egui::Context, shot: &Shot, region: Region) {
        let mode = self.settings.direction;
        let by_hand = self.settings.user_scrolls();
        Self::show_panel(ctx, &shot.place, region);
        let control = Arc::<Control>::default();
        let (send, result) = channel();
        let job = Job {
            monitor_id: shot.place.monitor_id,
            region,
            mode,
            by_hand,
        };
        let (shared, ctx) = (control.clone(), ctx.clone());
        thread::spawn(move || {
            thread::sleep(SETTLE * 2);
            let _ = send.send(capture_scrolling(job, shared));
            ctx.request_repaint();
        });
        self.stage = Stage::Scrolling {
            control,
            result,
            by_hand,
        };
    }

    fn edit(&mut self, editor: Editor, message: String) {
        self.editor = Some(editor);
        self.film = None;
        self.message = message;
        self.stage = Stage::Main;
    }

    /// Back to the ordinary window, whatever the capture turned it into.
    fn restore_window(&mut self, ctx: &egui::Context) {
        for command in [
            ViewportCommand::Fullscreen(false),
            ViewportCommand::MousePassthrough(false),
            ViewportCommand::ContentProtected(false),
            ViewportCommand::Decorations(true),
        ] {
            ctx.send_viewport_cmd(command);
        }
        if !cfg!(target_os = "macos") {
            // There, `follow_user` takes care of it.
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
        }
        // Shown by `fit_window`, once it is known what the window is for.
        self.sized = None;
        self.stage = Stage::Main;
    }

    /// Gives the ordinary window the size for what it shows, only when that
    /// changes. Until then the user may give it another size.
    fn fit_window(&mut self, ctx: &egui::Context) {
        let size = size_for(self.editor.is_some());
        if !matches!(self.stage, Stage::Main) || self.sized == Some(size) {
            return;
        }
        let back = self.sized.replace(size).is_none();
        let corner = if back {
            Some(CORNER)
        } else {
            let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
            outer.zip(inner).map(|(outer, inner)| {
                let size = size + (outer.size() - inner.size()).max(Vec2::ZERO);
                let per_point = units_per_point(ctx);
                let screen = Place::under_mouse().ok().map(|place| {
                    let corner = pos2(place.origin.0 as f32, place.origin.1 as f32);
                    let size = vec2(place.size.0 as f32, place.size.1 as f32);
                    Rect::from_min_size(corner / per_point, size / per_point)
                });
                grown_corner(outer, size, screen)
            })
        };
        if cfg!(windows) {
            // A maximized window would get its earlier size back afterwards.
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
        if let Some(corner) = corner {
            // After the size, which may move the upper left corner on macOS.
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(corner));
        }
        if back {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// macOS shows the window on every desktop and on top, so that its buttons
    /// stay within reach. The editor is an ordinary window.
    #[cfg_attr(not(target_os = "macos"), expect(clippy::unused_self))]
    fn follow_user(&mut self, _ctx: &egui::Context, _frame: &eframe::Frame) {
        #[cfg(target_os = "macos")]
        {
            let main = matches!(self.stage, Stage::Main);
            let every = !main || self.editor.is_none();
            // Not above System Settings, where a permission is given.
            let on_top = every && !(main && self.missing.is_some());
            if self.following != Some((every, on_top)) {
                crate::mac::show_on_every_desktop(_frame, every, on_top);
                self.following = Some((every, on_top));
                if main {
                    // Leaving the Dock for a moment can take the keyboard away.
                    _ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
            }
        }
    }

    /// Moves on when a background step has finished.
    fn advance(&mut self, ctx: &egui::Context) {
        while let Ok(knock) = self.knocks.try_recv() {
            self.answer(ctx, knock);
        }
        // Esc belongs to other apps except while there is something to finish.
        let busy = matches!(
            self.stage,
            Stage::Waiting { .. } | Stage::Scrolling { .. } | Stage::Recording { .. }
        ) || self.sketch.as_ref().is_some_and(|s| s.recording.is_some());
        let (shortcut, escape) = self
            .keys
            .as_mut()
            .map_or((false, false), |keys| keys.pressed(busy));
        let escape = escape || (busy && ctx.input(|i| i.key_pressed(Key::Escape)));
        let done = shortcut || escape;
        match &self.stage {
            Stage::Waiting { until, task } => {
                let (left, task) = (until.saturating_duration_since(Instant::now()), *task);
                if escape {
                    self.restore_window(ctx);
                } else if left.is_zero() || shortcut {
                    self.shoot(ctx, task);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
            Stage::Shooting {
                result,
                since,
                task,
            } => {
                let task = *task;
                match received(result) {
                    Some(Ok(shot)) if task == Task::RecordScreen => {
                        self.record(ctx, &shot.place, shot.place.region());
                    }
                    Some(Ok(shot)) if task.whole_screen() => {
                        self.edit_picture(ctx, shot.image, shot.place.region());
                    }
                    Some(Ok(shot)) => self.choose(ctx, shot, task),
                    Some(Err(problem)) => {
                        self.give_up(ctx);
                        self.message = problem;
                    }
                    None if since.elapsed() > SHOOTING_LIMIT => {
                        self.give_up(ctx);
                        self.message = "The screen did not answer. Please try again.".into();
                    }
                    // The window is hidden, so never rely on being woken up.
                    None => ctx.request_repaint_after(Duration::from_millis(100)),
                }
            }
            Stage::Scrolling {
                control, result, ..
            } => {
                if done {
                    control.stop();
                }
                match received(result) {
                    Some(outcome) => {
                        self.restore_window(ctx);
                        match outcome {
                            Ok(capture) => {
                                let note = explain(capture.end).to_string();
                                self.edit(Editor::new(capture.image), note);
                            }
                            Err(problem) => self.message = problem,
                        }
                    }
                    None => ctx.request_repaint_after(Duration::from_millis(100)),
                }
            }
            Stage::Recording { progress, result } => {
                if done {
                    progress.stop();
                }
                match received(result) {
                    Some(outcome) => {
                        let time = clock(progress.time());
                        self.restore_window(ctx);
                        match outcome {
                            Ok((clip, first)) => {
                                self.edit(Editor::new(first), format!("Recorded {time}."));
                                self.film = Some(Film::new(clip));
                            }
                            Err(problem) => self.message = problem,
                        }
                    }
                    None => ctx.request_repaint_after(Duration::from_millis(200)),
                }
            }
            Stage::Drawing if self.asking.is_none() => self.advance_drawing(ctx, shortcut, done),
            Stage::Main if shortcut && self.asking.is_none() => {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
                self.leave(ctx, Leave::Capture(Task::Area));
            }
            _ => {}
        }
        if let Some(film) = &mut self.film
            && let Some(editor) = &mut self.editor
            && let Err(problem) = film.look(ctx, editor)
        {
            self.message = problem;
        }
        if let Some(saving) = &self.saving
            && let Some(result) = received(&saving.result)
        {
            self.saving = None;
            match result {
                Ok(done) => self.message = done,
                Err(problem) => {
                    self.message = problem;
                    if let Some(editor) = &mut self.editor {
                        editor.unsaved = true;
                    }
                }
            }
        }
    }

    // ----- Screens -----

    fn advance_drawing(&mut self, ctx: &egui::Context, shortcut: bool, done: bool) {
        let Some(sketch) = &mut self.sketch else {
            return;
        };
        let Some(recording) = &sketch.recording else {
            if shortcut {
                self.shoot(ctx, Task::Area);
            }
            return;
        };
        if done {
            recording.progress.stop();
        }
        let Some(outcome) = received(&recording.result) else {
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        };
        let Some(recording) = sketch.recording.take() else {
            return;
        };
        match outcome {
            Ok((clip, first)) => {
                let marks = recording.marks(clip.length(), first.width());
                self.sketch = None;
                self.restore_window(ctx);
                let note = format!("Recorded {}.", clock(clip.length()));
                self.edit(Editor::with_marks(first, marks), note);
                self.film = Some(Film::new(clip));
            }
            Err(problem) => {
                ctx.send_viewport_cmd(ViewportCommand::ContentProtected(false));
                self.message = problem;
            }
        }
    }

    fn save_recording(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let (Some(film), Some(editor)) = (&self.film, &mut self.editor) else {
            return;
        };
        let clip = film.clip.clone();
        let extension = clip.format().extension();
        let picked = rfd::FileDialog::new()
            .set_parent(frame)
            .add_filter(extension.to_uppercase(), &[extension])
            .set_file_name(format!("{}.{extension}", clip.new_name()))
            .save_file();
        let Some(mut path) = picked else {
            return;
        };
        if Format::of(&path) != Some(clip.format()) {
            path.as_mut_os_string().push(format!(".{extension}"));
            if path.exists() {
                self.message = format!("{} already exists. Choose another name.", path.display());
                return;
            }
        }
        if clip.is_at(&path) {
            self.message = "That is the video you opened. Choose another name.".into();
            return;
        }
        let marks = editor.finished_marks();
        let watermark = editor.watermark(&self.settings.watermark);
        self.save_in_background(ctx, move |work| {
            let copy = |clip: &Clip| {
                std::fs::copy(clip.path(), &path)
                    .map(|size| format!("Saved {} ({})", path.display(), file_size(size)))
                    .map_err(|e| format!("Could not save {}: {e}", path.display()))
            };
            if marks.is_empty() && watermark.is_none() {
                return copy(&clip);
            }
            let typeface = Typeface::load();
            copy(&clip.painted(&marks, watermark.as_ref(), &typeface, work)?)
        });
    }

    fn save_frames(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let (Some(film), Some(editor)) = (&self.film, &mut self.editor) else {
            return;
        };
        let picked = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Choose where to put the folder with the pictures")
            .pick_folder();
        let Some(parent) = picked else {
            return;
        };
        let clip = film.clip.clone();
        let marks = editor.finished_marks();
        let watermark = editor.watermark(&self.settings.watermark);
        let unsaved = editor.unsaved;
        let gap = (!self.settings.every_frame)
            .then(|| Duration::from_secs_f32(self.settings.frame_gap.clamp(0.5, 5.0)));
        self.save_in_background(ctx, move |work| {
            let typeface = Typeface::load();
            let done = clip.frames(&parent, gap, &marks, watermark.as_ref(), &typeface, work)?;
            let start = if done.complete {
                "Saved"
            } else {
                "Stopped after"
            };
            let (count, folder) = (done.count, done.folder.display());
            Ok(format!("{start} {count} pictures in {folder}"))
        });
        self.keep_unsaved(unsaved);
    }

    /// Pictures of a recording do not save the recording itself.
    fn keep_unsaved(&mut self, unsaved: bool) {
        if self.film.is_some()
            && let Some(editor) = &mut self.editor
        {
            editor.unsaved = unsaved;
        }
    }

    fn save_in_background(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce(&Work) -> Result<String, String> + Send + 'static,
    ) {
        let (send, result) = channel();
        let work = Arc::<Work>::default();
        let (shared, ctx) = (work.clone(), ctx.clone());
        thread::spawn(move || {
            let _ = send.send(job(&shared));
            ctx.request_repaint();
        });
        self.message.clear();
        self.saving = Some(Saving { result, work });
        // From here on, only later changes count as unsaved.
        if let Some(editor) = &mut self.editor {
            editor.unsaved = false;
        }
    }

    fn save_recording_controls(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        ui.heading("Save");
        let ready = self.saving.is_none();
        let save = big_button("Save recording…");
        if ui
            .horizontal(|ui| ui.add_enabled(ready, save).clicked())
            .inner
        {
            self.save_recording(ui.ctx(), frame);
        }
        let settled = self.film.as_ref().is_some_and(|f| f.looking.is_none());
        let (mut this, mut many) = (false, false);
        ui.horizontal(|ui| {
            ui.label("As pictures");
            this = ui
                .add_enabled(ready && settled, egui::Button::new("This frame…"))
                .on_hover_text("Saves what you see now, with its drawings")
                .clicked();
            many = ui
                .add_enabled(ready, egui::Button::new("Many frames…"))
                .on_hover_text("Saves frames as PNG pictures in a new folder")
                .clicked();
        });
        if !self.settings.every_frame {
            let gap = egui::Slider::new(&mut self.settings.frame_gap, 0.5..=5.0)
                .step_by(0.5)
                .fixed_decimals(1)
                .suffix(" s")
                .text("Between frames");
            ui.add_enabled(ready, gap);
        }
        ui.add_enabled(
            ready,
            egui::Checkbox::new(&mut self.settings.every_frame, "Every single frame"),
        );
        if (this || many)
            && let Some(film) = &mut self.film
        {
            film.playing = None;
        }
        if this {
            self.save(ui.ctx(), frame);
        } else if many {
            self.save_frames(ui.ctx(), frame);
        }
        if let Some(saving) = &self.saving {
            let done = saving.work.percent();
            ui.add(egui::ProgressBar::new(done as f32 / 100.0).text(format!("Saving {done}%")));
            if ui.button("Cancel").clicked() {
                saving.work.cancel();
            }
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        } else {
            ui.small("A drawing shows at the moment you place it. A watermark always shows.");
        }
    }

    fn save_controls(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        ui.heading("Save");
        let ready = self.saving.is_none();
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, big_button("Save as…")).clicked() {
                self.save(ui.ctx(), frame);
            }
            let copy = egui::Button::new("Copy").min_size(vec2(70.0, 36.0));
            if ui
                .add_enabled(ready, copy)
                .on_hover_text("Copy the picture, to paste it elsewhere")
                .clicked()
            {
                self.copy();
            }
            if !ready {
                ui.spinner();
            }
        });
        let settings = &mut self.settings;
        ui.collapsing("Smaller file, PDF pages", |ui| {
            ui.horizontal(|ui| {
                ui.label("Size");
                for (scale, label) in [(1.0, "100%"), (0.75, "75%"), (0.5, "50%"), (0.25, "25%")] {
                    ui.radio_value(&mut settings.scale, scale, label);
                }
            });
            if let Some(editor) = &self.editor {
                let side = |n: u32| ((n as f32 * settings.scale).round() as u32).max(1);
                let (w, h) = editor.image.dimensions();
                ui.small(format!("{} × {} pixels", side(w), side(h)));
            }
            ui.add(egui::Slider::new(&mut settings.jpeg_quality, 30..=100).text("JPEG quality"))
                .on_hover_text("Lower makes smaller JPEG files. PNG and PDF never lose quality.");
            ui.checkbox(&mut settings.paged, "Split PDF into A4 pages")
                .on_hover_text("Cuts a long capture into pages for printing. Without it, a PDF has one very long page.");
        });
    }

    /// Saves the picture, or of a recording the moment that is shown.
    fn save(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let picked = rfd::FileDialog::new()
            .set_parent(frame)
            .add_filter("PNG picture", &["png"])
            .add_filter("JPEG picture", &["jpg", "jpeg"])
            .add_filter("PDF document", &["pdf"])
            .set_file_name(match &self.film {
                Some(film) => format!("recording-{:.1}s.png", film.wanted),
                None => "capture.png".into(),
            })
            .save_file();
        let Some(path) = picked else {
            return;
        };
        let (image, marks) = (editor.image.clone(), editor.marks_in_time());
        let watermark = editor.watermark(&self.settings.watermark);
        // The options are not on screen for a recording, so they do not count.
        let options = match self.film {
            Some(_) => Options::default(),
            None => Options {
                scale: self.settings.scale,
                jpeg_quality: self.settings.jpeg_quality,
                paged: self.settings.paged,
            },
        };
        let unsaved = editor.unsaved;
        // Long captures take seconds to pack, so keep the window alive.
        self.save_in_background(ctx, move |_| {
            let typeface = Typeface::load();
            let picture = markup::render(&image, &marks, watermark.as_ref(), &typeface);
            export::save(&picture, &path, options)?;
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            Ok(format!("Saved {} ({})", path.display(), file_size(size)))
        });
        self.keep_unsaved(unsaved);
    }

    fn copy(&mut self) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let watermark = editor.watermark(&self.settings.watermark);
        let picture = markup::render(
            &editor.image,
            &editor.finished_marks(),
            watermark.as_ref(),
            &Typeface::load(),
        );
        let picture = export::shrink(&picture, self.settings.scale);
        let data = arboard::ImageData {
            width: picture.width() as usize,
            height: picture.height() as usize,
            bytes: picture.as_raw().into(),
        };
        // Kept open because on Linux the content is gone once it is closed.
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.message = match self.clipboard.as_mut().map(|c| c.set_image(data)) {
            Some(Ok(())) => {
                editor.unsaved = false;
                "Copied.".into()
            }
            Some(Err(e)) => format!("Could not copy: {e}"),
            None => "Could not reach the clipboard.".into(),
        };
    }

    fn main_screen(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        if self.editor.is_some() {
            self.editing_screen(ui, frame);
        } else {
            self.menu_screen(ui, frame);
        }
        self.ask(ui.ctx());
    }

    fn menu_screen(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        egui::Panel::bottom("status").show(ui, |ui| {
            if let Some(permission) = self.missing {
                ui.colored_label(ui.visuals().warn_fg_color, permission.explanation());
                if ui.button("Open System Settings").clicked() {
                    permission.open_settings();
                }
            } else if !self.message.is_empty() {
                ui.label(&self.message);
            } else if self.keys.is_some() {
                ui.label("Ctrl + Alt + S captures part of the screen at any time.");
            } else {
                ui.label("");
            }
        });
        let pick = egui::CentralPanel::default()
            .show(ui, |ui| menu::show(ui, &mut self.settings))
            .inner;
        match pick {
            Some(Pick::Do(task)) => self.start(ui.ctx(), task),
            Some(Pick::Open) => self.open(frame),
            None => {}
        }
    }

    fn editing_screen(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        egui::Panel::left(panel_id())
            .resizable(false)
            .exact_size(292.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(6.0);
                    if ui.button("‹ New capture or recording").clicked() {
                        self.leave(&ui.ctx().clone(), Leave::Menu);
                    }
                    let Some(editor) = &mut self.editor else {
                        return;
                    };
                    ui.separator();
                    editor.side_panel(
                        ui,
                        frame,
                        &mut self.settings.style,
                        &mut self.settings.watermark,
                    );
                    ui.separator();
                    if self.film.is_some() {
                        self.save_recording_controls(ui, frame);
                    } else {
                        self.save_controls(ui, frame);
                    }
                });
            });
        let Some(editor) = &mut self.editor else {
            return;
        };
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                editor.zoom_controls(ui);
                ui.separator();
                ui.label(&self.message);
            });
        });
        if let Some(film) = &mut self.film {
            egui::Panel::bottom("moment").show(ui, |ui| film.moment_slider(ui, editor));
            editor.set_moment(film.wanted, film.clip.length().as_secs_f32());
        }
        egui::CentralPanel::default().show(ui, |ui| {
            editor.canvas(ui, &self.settings.style, &self.settings.watermark);
        });
        if let Some(film) = &mut self.film
            && editor.busy(ui.ctx())
        {
            // Nobody can draw on a picture that runs away.
            film.playing = None;
        }
    }

    fn ask(&mut self, ctx: &egui::Context) {
        let Some(leave) = self.asking.clone() else {
            return;
        };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_width(320.0);
            let (question, reason) = if self.sketch.is_some() {
                ("Discard your drawings?", "They have not been captured.")
            } else if self.film.is_some() {
                (
                    "Discard this recording?",
                    "You have not saved it since the last change.",
                )
            } else {
                (
                    "Discard this capture?",
                    "You have not saved it since the last change.",
                )
            };
            ui.heading(question);
            ui.label(reason);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .button(if self.sketch.is_some() {
                        "Keep drawing"
                    } else {
                        "Keep editing"
                    })
                    .clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    answer = Some(false);
                }
                if ui.button("Discard").clicked() {
                    answer = Some(true);
                }
            });
        });
        if let Some(discard) = answer {
            self.asking = None;
            if discard {
                self.leave_now(ctx, leave);
            }
        }
    }

    fn choosing_screen(&mut self, ui: &mut Ui) {
        let Stage::Choosing {
            shot,
            texture,
            start,
            task,
        } = &mut self.stage
        else {
            return;
        };
        let task = *task;
        let (screen, response) = ui.allocate_exact_size(ui.available_size(), Sense::drag());
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        let painter = ui.painter();
        let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        painter.image(texture.id(), screen, all, Color32::WHITE);

        let pointer = ui.input(|i| i.pointer.latest_pos());
        if response.drag_started() {
            *start = ui.input(|i| i.pointer.press_origin()).or(pointer);
        }
        let chosen = start
            .zip(pointer)
            .map(|(a, b)| Rect::from_two_pos(a, b).intersect(screen));
        let shade = Color32::from_black_alpha(110);
        if let Some(rect) = chosen {
            for part in around(screen, rect) {
                painter.rect_filled(part, 0.0, shade);
            }
            let line = Stroke::new(1.5, Color32::from_rgb(80, 170, 255));
            painter.rect_stroke(rect, 0.0, line, StrokeKind::Outside);
            let region = to_region(rect, screen, shot.place.size);
            label(
                ui,
                rect.left_top() - vec2(0.0, 8.0),
                Align2::LEFT_BOTTOM,
                &format!("{} × {}", region.width, region.height),
            );
        } else {
            painter.rect_filled(screen, 0.0, shade);
            label(
                ui,
                screen.center_top() + vec2(0.0, 40.0),
                Align2::CENTER_TOP,
                if task.records() {
                    "Drag over the area to record. Press Esc to cancel."
                } else {
                    "Drag over the area to capture. Press Esc to cancel."
                },
            );
        }

        if ui.input(|i| i.key_pressed(Key::Escape)) {
            self.give_up(&ui.ctx().clone());
            return;
        }
        if response.drag_stopped() {
            let rect = chosen.unwrap_or(Rect::ZERO);
            if rect.width() < 8.0 || rect.height() < 8.0 {
                *start = None;
                return;
            }
            let region = to_region(rect, screen, shot.place.size);
            let ctx = ui.ctx().clone();
            let Stage::Choosing { shot, .. } = std::mem::replace(&mut self.stage, Stage::Main)
            else {
                return;
            };
            match task {
                Task::RecordArea | Task::RecordScreen if self.sketch.is_some() => {
                    self.draw(&ctx);
                    self.record_drawing(&ctx, region);
                }
                Task::RecordArea | Task::RecordScreen => self.record(&ctx, &shot.place, region),
                Task::LongPage => self.scroll(&ctx, &shot, region),
                Task::Area | Task::Screen | Task::Draw => {
                    self.edit_picture(&ctx, shot.crop(region), region);
                }
            }
        }
    }

    fn scrolling_screen(&self, ui: &mut Ui) {
        let Stage::Scrolling {
            control, by_hand, ..
        } = &self.stage
        else {
            return;
        };
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.strong(format!("Captured {} pixels", control.length()));
            });
            if control.lost() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Lost the place. Please scroll back a little.",
                );
            } else if *by_hand {
                ui.label("Scroll at your own speed.");
            } else {
                ui.label("Scrolling to the end of the page…");
            }
            if finish_button(ui, "Done", self.keys.is_some()) {
                control.stop();
            }
        });
    }
}

/// The button that ends a scroll or a recording, and the key that does the same.
fn finish_button(ui: &mut Ui, name: &str, keys: bool) -> bool {
    ui.horizontal(|ui| {
        let clicked = ui.add(big_button(name)).clicked();
        if keys {
            ui.strong("or press Esc");
        }
        clicked
    })
    .inner
}

fn recording_screen(ui: &mut Ui, progress: &Progress, keys: bool) {
    egui::CentralPanel::default().show(ui, |ui| {
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            ui.painter()
                .circle_filled(dot.center(), 6.0, Color32::from_rgb(230, 50, 50));
            ui.strong(format!("Recording {}", clock(progress.time())));
        });
        ui.add_space(6.0);
        if finish_button(ui, "Done", keys) {
            progress.stop();
        }
    });
}

/// Counts down in large figures. True if the user wants to stop waiting.
fn waiting_screen(ui: &mut Ui, until: Instant, keys: bool) -> bool {
    egui::CentralPanel::default()
        .show(ui, |ui| {
            let left = until.saturating_duration_since(Instant::now());
            let seconds = (left.as_secs_f32().ceil() as u64).max(1);
            ui.horizontal(|ui| {
                let (place, _) = ui.allocate_exact_size(vec2(84.0, 98.0), Sense::hover());
                ui.painter().text(
                    place.center(),
                    egui::Align2::CENTER_CENTER,
                    seconds,
                    egui::FontId::proportional(68.0),
                    ui.visuals().strong_text_color(),
                );
                ui.vertical(|ui| {
                    ui.add_space(8.0);
                    ui.strong("Starting soon");
                    ui.label("Open what you want to capture.");
                    ui.horizontal(|ui| {
                        let cancel = big_button("Cancel").min_size(vec2(96.0, 34.0));
                        let clicked = ui.add(cancel).clicked();
                        if keys {
                            ui.strong("or press Esc");
                        }
                        clicked
                    })
                    .inner
                })
                .inner
            })
            .inner
        })
        .inner
}

/// The outcome of a background step, once there is one. A step that broke off
/// counts as failed, so that the window always comes back.
fn received<T>(result: &Receiver<Result<T, String>>) -> Option<Result<T, String>> {
    match result.try_recv() {
        Ok(outcome) => Some(outcome),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => {
            Some(Err("Something went wrong. Please try again.".into()))
        }
    }
}

impl Film {
    fn new(clip: Clip) -> Self {
        Self {
            clip: Arc::new(clip),
            wanted: 0.0,
            shown: 0.0,
            looking: None,
            playing: None,
        }
    }

    /// Shows the wanted moment in the editor. Finding it can take a second, so
    /// this happens on the side.
    fn look(&mut self, ctx: &egui::Context, editor: &mut Editor) -> Result<(), String> {
        if let Some(looking) = &self.looking {
            let Some(found) = received(looking) else {
                return Ok(());
            };
            self.looking = None;
            editor.replace_image(found?);
        }
        if self.playing.is_some() {
            return self.show_playing(ctx, editor);
        }
        if self.wanted != self.shown {
            let (send, looking) = channel();
            let (clip, ctx) = (self.clip.clone(), ctx.clone());
            let time = Duration::from_secs_f32(self.wanted);
            thread::spawn(move || {
                let _ = send.send(clip.picture_at(time));
                ctx.request_repaint();
            });
            self.shown = self.wanted;
            self.looking = Some(looking);
        }
        Ok(())
    }

    fn play(&mut self) {
        let length = self.clip.length();
        let mut from = Duration::from_secs_f32(self.wanted);
        if from + Duration::from_millis(100) >= length {
            from = Duration::ZERO;
        }
        let (send, pictures) = sync_channel(2);
        let clip = self.clip.clone();
        thread::spawn(move || {
            // Sending fails once the user pauses, which ends this.
            let outcome =
                clip.each_picture(from, |picture, at| send.send(Ok((picture, at))).is_ok());
            if let Err(problem) = outcome {
                let _ = send.send(Err(problem));
            }
        });
        self.playing = Some(Playing {
            pictures,
            next: None,
            from,
            started: Instant::now(),
        });
    }

    fn show_playing(&mut self, ctx: &egui::Context, editor: &mut Editor) -> Result<(), String> {
        let Some(playing) = &mut self.playing else {
            return Ok(());
        };
        let length = self.clip.length();
        let mut now = (playing.from + playing.started.elapsed()).min(length);
        let mut due = None;
        let mut ended = false;
        loop {
            if playing.next.is_none() {
                match playing.pictures.try_recv() {
                    Ok(Ok(next)) => playing.next = Some(next),
                    Ok(Err(problem)) => {
                        self.playing = None;
                        return Err(problem);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        ended = now >= length;
                        break;
                    }
                }
            }
            match playing.next.take() {
                Some((picture, at)) if at <= now => due = Some((picture, at)),
                early => {
                    playing.next = early;
                    break;
                }
            }
        }
        if let Some((picture, at)) = due {
            editor.replace_image(picture);
            // Reading a large video can be too slow. Then time slows down as
            // well, so that a mark is placed at the moment that is seen.
            let late = now.saturating_sub(at);
            if late > Duration::from_millis(100) {
                playing.started += late;
                now = at;
            }
        }
        self.wanted = now.as_secs_f32();
        self.shown = self.wanted;
        if ended {
            self.playing = None;
            return Ok(());
        }
        // Drawing the window is most of the work, so only do it when there is
        // something new: a picture, a mark, or now and then the slider.
        let mut wait = Duration::from_millis(100).min(length.saturating_sub(now));
        match &playing.next {
            Some((_, at)) => wait = wait.min(at.saturating_sub(now)),
            None => wait = wait.min(Duration::from_millis(10)),
        }
        if let Some(change) = editor.next_change(self.wanted) {
            wait = wait.min(Duration::from_secs_f32(change - self.wanted));
        }
        ctx.request_repaint_after(wait.max(Duration::from_millis(2)));
        Ok(())
    }

    fn moment_slider(&mut self, ui: &mut Ui, editor: &mut Editor) {
        let length = self.clip.length();
        let track = ui.horizontal(|ui| {
            let name = if self.playing.is_some() {
                "⏸ Pause"
            } else {
                "▶ Play"
            };
            let button = egui::Button::new(name).min_size(vec2(80.0, 26.0));
            if ui.add(button).clicked() {
                if self.playing.take().is_none() {
                    self.play();
                }
                ui.ctx().request_repaint();
            }
            ui.spacing_mut().slider_width = (ui.available_width() - 110.0).max(80.0);
            let slider = egui::Slider::new(&mut self.wanted, 0.0..=length.as_secs_f32());
            let slider = ui.add(slider.show_value(false));
            if slider.changed() {
                self.playing = None;
            }
            let time = Duration::from_secs_f32(self.wanted);
            ui.label(format!("{} / {}", clock(time), clock(length)));
            // The knob stops before the ends of the slider.
            slider.rect.x_range().shrink(slider.rect.height() / 2.5)
        });
        if let Some(moment) = editor.timeline(ui, track.inner) {
            self.playing = None;
            self.wanted = moment;
        }
    }
}

/// Minutes and seconds.
fn clock(time: Duration) -> String {
    format!("{}:{:02}", time.as_secs() / 60, time.as_secs() % 60)
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.advance(ctx);
        self.fit_window(ctx);
        self.follow_user(ctx, frame);
        let close = ctx.input(|i| i.viewport().close_requested());
        if close && !self.closing {
            if self.at_risk() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.asking = Some(Leave::Close);
            } else {
                self.closing = true;
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        match self.stage {
            Stage::Main => self.main_screen(ui, frame),
            Stage::Choosing { .. } => self.choosing_screen(ui),
            Stage::Scrolling { .. } => self.scrolling_screen(ui),
            Stage::Recording { ref progress, .. } => {
                recording_screen(ui, progress, self.keys.is_some());
            }
            Stage::Waiting { until, .. } => {
                if waiting_screen(ui, until, self.keys.is_some()) {
                    self.restore_window(&ui.ctx().clone());
                }
            }
            Stage::Shooting { .. } => {}
            Stage::Drawing => self.drawing_screen(ui),
        }
        self.fit_window(ui.ctx());
        self.follow_user(&ui.ctx().clone(), frame);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if matches!(self.stage, Stage::Drawing) {
            [0.0; 4]
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.settings);
    }
}

/// How everything in the window looks.
pub fn style(style: &mut egui::Style) {
    style.spacing.item_spacing = vec2(8.0, 7.0);
    // Icons have no name on them, so show it soon.
    style.interaction.tooltip_delay = 0.2;
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    // The fade at the edges would look like part of the picture.
    style.spacing.scroll.fade.strength = 0.0;
    if let Some(small) = style.text_styles.get_mut(&egui::TextStyle::Small) {
        small.size = 12.0;
    }
}

/// For the title bar and the taskbar. The Mac app and the Windows programs carry
/// theirs in other files, made from the same drawing in `packaging/icons`.
fn icon() -> egui::IconData {
    const PNG: &[u8] = include_bytes!("../packaging/icons/icon-256.png");
    eframe::icon_data::from_png_bytes(PNG).unwrap_or_default()
}

/// Keys that work while another app is in front.
struct Keys {
    manager: GlobalHotKeyManager,
    pressed: Receiver<u32>,
    capture: HotKey,
    escape: HotKey,
    /// Whether Esc is taken from other apps at the moment.
    escape_taken: bool,
}

impl Keys {
    fn new(ctx: &egui::Context) -> Option<Self> {
        let manager = GlobalHotKeyManager::new().ok()?;
        let capture = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyS);
        manager.register(capture).ok()?;
        let (send, pressed) = channel();
        let ctx = ctx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state() == HotKeyState::Pressed {
                let _ = send.send(event.id());
                ctx.request_repaint();
            }
        }));
        Some(Self {
            manager,
            pressed,
            capture,
            escape: HotKey::new(None, Code::Escape),
            escape_taken: false,
        })
    }

    /// Whether the capture shortcut and Esc were pressed since the last call.
    fn pressed(&mut self, take_escape: bool) -> (bool, bool) {
        if take_escape != self.escape_taken {
            let _ = if take_escape {
                self.manager.register(self.escape)
            } else {
                self.manager.unregister(self.escape)
            };
            self.escape_taken = take_escape;
        }
        let ids: Vec<u32> = self.pressed.try_iter().collect();
        let was = |key: &HotKey| ids.contains(&key.id());
        (was(&self.capture), take_escape && was(&self.escape))
    }
}

fn explain(end: End) -> &'static str {
    match end {
        End::ReachedEnd => "Captured to the end.",
        End::Stopped => "Stopped. Everything up to there was captured.",
        End::TooLarge => "Stopped because the capture became very large.",
        End::LostTrack => {
            "The picture changed too much to follow, so the rest is missing. Try again with \"I scroll\"."
        }
    }
}

/// The inside of the ordinary window, for the editor or for the menu.
fn size_for(editor: bool) -> Vec2 {
    if editor { WINDOW } else { menu::SIZE }
}

/// Where a window goes that gets another size: around the same middle, but not
/// over the edges of the screen it is on.
fn grown_corner(window: Rect, size: Vec2, screen: Option<Rect>) -> Pos2 {
    let corner = window.center() - size / 2.0;
    match screen {
        // The mouse can be on another screen, which says nothing about this one.
        Some(screen) if screen.contains(window.center()) => {
            corner.min(screen.max - size).max(screen.min)
        }
        _ => corner,
    }
}

/// Screen units (as used for monitors and the mouse) per interface point.
fn units_per_point(ctx: &egui::Context) -> f32 {
    if cfg!(target_os = "macos") {
        // macOS already measures the screen in points.
        1.0
    } else {
        ctx.native_pixels_per_point().unwrap_or(1.0)
    }
}

/// The corner of the monitor for the progress panel: off the captured region
/// if possible, otherwise as far from its middle as possible.
fn panel_place(screen: &Place, region: Region, panel: Vec2) -> Pos2 {
    let origin = pos2(screen.origin.0 as f32, screen.origin.1 as f32);
    let monitor = Rect::from_min_size(origin, vec2(screen.size.0 as f32, screen.size.1 as f32));
    let region = Rect::from_min_size(
        origin + vec2(region.x as f32, region.y as f32),
        vec2(region.width as f32, region.height as f32),
    );
    let room = monitor.shrink(16.0);
    let far = room.max - panel;
    [
        far,
        pos2(room.left(), far.y),
        pos2(far.x, room.top()),
        room.min,
    ]
    .into_iter()
    .max_by_key(|&corner| {
        let place = Rect::from_min_size(corner, panel);
        let clear = !place.intersects(region);
        (clear, place.center().distance(region.center()) as i64)
    })
    .unwrap_or(room.min)
}

fn to_region(rect: Rect, screen: Rect, size: (u32, u32)) -> Region {
    let along = |from: f32, to: f32, start: f32, length: f32, units: u32| {
        let at = |v: f32| (((v - start) / length * units as f32).round() as u32).min(units);
        let first = at(from).min(units - 1);
        (first, (at(to).max(first + 1)) - first)
    };
    let (x, width) = along(
        rect.left(),
        rect.right(),
        screen.left(),
        screen.width(),
        size.0,
    );
    let (y, height) = along(
        rect.top(),
        rect.bottom(),
        screen.top(),
        screen.height(),
        size.1,
    );
    Region {
        x,
        y,
        width,
        height,
    }
}

/// The four areas of `outer` that `inner` leaves uncovered.
fn around(outer: Rect, inner: Rect) -> [Rect; 4] {
    [
        Rect::from_min_max(outer.min, pos2(outer.right(), inner.top())),
        Rect::from_min_max(pos2(outer.left(), inner.bottom()), outer.max),
        Rect::from_min_max(pos2(outer.left(), inner.top()), inner.left_bottom()),
        Rect::from_min_max(inner.right_top(), pos2(outer.right(), inner.bottom())),
    ]
}

fn label(ui: &Ui, at: Pos2, anchor: Align2, text: &str) {
    let font = FontId::proportional(16.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), font, Color32::WHITE);
    let rect = anchor.anchor_size(at, galley.size());
    let rect = rect.translate(vec2(0.0, (ui.max_rect().top() + 6.0 - rect.top()).max(0.0)));
    ui.painter()
        .rect_filled(rect.expand(5.0), 4.0, Color32::from_black_alpha(190));
    ui.painter().galley(rect.min, galley, Color32::WHITE);
}

fn file_size(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{} KB", bytes.div_ceil(1000))
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(origin: (i32, i32)) -> Place {
        Place {
            monitor_id: 0,
            origin,
            size: (1920, 1080),
        }
    }

    #[test]
    fn the_window_has_its_icon() {
        let icon = icon();
        assert_eq!((icon.width, icon.height), (256, 256));
    }

    #[test]
    fn a_window_grows_around_its_middle_but_stays_on_the_screen() {
        let screen = Rect::from_min_size(pos2(100.0, 0.0), vec2(1800.0, 1100.0));
        let at = |x, y| Rect::from_min_size(pos2(x, y), vec2(600.0, 500.0));
        let size = vec2(1100.0, 700.0);
        let grown = |window| grown_corner(window, size, Some(screen));
        assert_eq!(grown(at(700.0, 300.0)), pos2(450.0, 200.0));
        assert_eq!(grown(at(100.0, 0.0)), screen.min);
        assert_eq!(grown(at(1300.0, 600.0)), screen.max - size);
        // A window that is too large keeps its title bar on the screen.
        let large = grown_corner(at(700.0, 300.0), vec2(1100.0, 1300.0), Some(screen));
        assert_eq!(large, pos2(450.0, 0.0));
        // On another screen than the mouse, or if nothing is known.
        assert_eq!(grown(at(-900.0, 300.0)), pos2(-1150.0, 200.0));
        assert_eq!(
            grown_corner(at(100.0, 0.0), size, None),
            pos2(-150.0, -100.0)
        );
    }

    #[test]
    fn a_dragged_area_becomes_monitor_units() {
        // A 1920 x 1080 monitor shown at 1280 x 720 points.
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let rect = Rect::from_min_max(pos2(100.0, 50.0), pos2(300.0, 250.0));
        let region = to_region(rect, screen, (1920, 1080));
        assert_eq!((region.x, region.y), (150, 75));
        assert_eq!((region.width, region.height), (300, 300));
        let all = to_region(screen, screen, (1920, 1080));
        assert_eq!((all.x, all.width, all.height), (0, 1920, 1080));
    }

    #[test]
    fn the_panel_avoids_the_captured_area() {
        let left_half = Region {
            x: 0,
            y: 0,
            width: 1300,
            height: 1080,
        };
        let place = panel_place(&screen((-1920, 0)), left_half, PANEL);
        assert!(place.x > -1920.0 + 1300.0 && place.x + PANEL.x <= 0.0);
        assert!(place.y >= 0.0 && place.y + PANEL.y <= 1080.0);
    }

    #[test]
    fn a_step_that_breaks_off_counts_as_failed() {
        let (send, result) = channel::<Result<(), String>>();
        assert!(received(&result).is_none());
        drop(send);
        assert!(received(&result).unwrap().is_err());
    }

    #[test]
    fn time_reads_like_a_clock() {
        assert_eq!(clock(Duration::from_millis(9_900)), "0:09");
        assert_eq!(clock(Duration::from_secs(754)), "12:34");
    }
}
