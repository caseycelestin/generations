//! The desktop front end: one window, over `eframe`, and the audio device.

use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use eframe::egui;

mod device;
use device::{Device, Stream};

fn main() -> Result<(), Box<dyn Error>> {
    let app::Created { app, mut renderer } = app::create();
    let device = Device::default_duplex()?;
    let stream = device.start(move |capture, out| renderer.render(capture, out))?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_maximized(true),
        ..Default::default()
    };
    eframe::run_native(
        "generations",
        options,
        Box::new(|creation| {
            // Beside Ctrl+Q, which egui closes on already.
            let close = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::W);
            creation
                .egui_ctx
                .options_mut(|options| options.quit_shortcuts.push(close));
            Ok(Box::new(Desktop::new(app, stream)))
        }),
    )?;
    Ok(())
}

/// The columns the window shows, one for each of the app's tracks.
const TRACKS: usize = 8;

/// What one button at the foot of a column stands for in ARRANGE mode: a
/// bar.
const STEP_LENGTH: engine::TickCount = engine::TickCount(4 * engine::PPQN as u32);

/// The steps one page shows, one to each button at the foot of a column.
const PAGE: usize = 8;

/// The pages the timeline fills: 64 bars.
const PAGES: usize = 8;

/// The screen's height; it never grows with what it shows.
const SCREEN_HEIGHT: f32 = 220.0;

/// The lines a list on the screen shows at once.
const SCREEN_LINES: usize = 8;

/// The window's state, drawn again on every repaint.
struct Desktop {
    app: app::App,
    /// Kept so the audio keeps running: dropping it stops the stream.
    stream: Stream,
    /// The file name each clip was loaded from, by track, kept here since
    /// the app cannot be asked.
    names: [HashMap<app::ClipId, String>; TRACKS],
    /// What the last refused load came to, shown at the foot of the screen
    /// until the next press.
    message: Option<String>,
    /// The clip under each track's cursor in CLIP view, which ARRANGE
    /// places;
    /// `None` is the ADD CLIP line at the list's end. A load moves it to
    /// the clip it makes.
    clips: [Option<app::ClipId>; TRACKS],
    /// Each fader's place, from 0 to 1: the track's level.
    levels: [f32; TRACKS],
    /// The track the screen shows, chosen by the button at the foot of its
    /// column.
    selected: usize,
    /// What the buttons at the foot of the columns do.
    mode: Mode,
    /// The page of the timeline the buttons show, counted from 0.
    page: usize,
    /// Which transport button is lit, kept here since the clock cannot be
    /// asked.
    transport: Transport,
    /// The tempo field's beats per minute, kept here since the clock
    /// cannot be asked.
    bpm: f64,
    /// The file list on the screen, while it is open.
    browser: Option<Browser>,
    /// The clip menu on the screen, while it is open.
    menu: Option<Menu>,
    /// The chosen file being read, if one is.
    reading: Option<Reading>,
}

/// What the buttons at the foot of the columns do, switched by the mode
/// buttons under the screen, as one row of buttons on hardware does
/// several jobs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Each selects its column's track for the screen.
    Track,
    /// Each is a step of the selected track's timeline.
    Arrange,
    /// Each plays a clip of the selected track, in load order, moving the
    /// screen's cursor to it.
    Clip,
}

/// Where the transport was last sent; the button for it is lit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Transport {
    Stopped,
    Playing,
    Paused,
}

/// What a button is drawn with, as hardware prints it.
#[derive(Clone, Copy)]
enum Symbol {
    Play,
    Pause,
    Stop,
    Up,
    Down,
    Left,
    Right,
}

/// The menu for one clip, opened by Right on the clip in CLIP view: Up
/// and Down move the cursor, Right takes the item under it and Left goes
/// back.
struct Menu {
    /// The clip the menu is for.
    clip: app::ClipId,
    /// The item Right takes, an index into [`CLIP_MENU`].
    cursor: usize,
}

/// What the clip menu offers.
#[derive(Clone, Copy)]
enum MenuItem {
    /// Takes the clip off its track.
    Delete,
}

/// The clip menu's items, top to bottom.
const CLIP_MENU: [MenuItem; 1] = [MenuItem::Delete];

impl MenuItem {
    /// What the screen shows for it.
    fn label(self) -> &'static str {
        match self {
            MenuItem::Delete => "DELETE",
        }
    }
}

/// The file list on the screen, opened by Right on ADD CLIP in CLIP view: Up
/// and Down move the cursor, Right loads the file under it and Left goes
/// back.
struct Browser {
    /// The track the file is for.
    index: usize,
    /// The WAV files in the repository's `samples`, by name.
    files: Vec<PathBuf>,
    /// The file Right loads.
    cursor: usize,
}

/// A chosen file being read on its own thread, since a read takes time.
struct Reading {
    /// The track it is for.
    index: usize,
    read: Receiver<(PathBuf, Result<app::Audio, app::ReadError>)>,
}

impl Desktop {
    fn new(app: app::App, stream: Stream) -> Self {
        Self {
            app,
            stream,
            names: Default::default(),
            message: None,
            clips: [None; TRACKS],
            levels: [1.0; TRACKS],
            selected: 0,
            mode: Mode::Track,
            page: 0,
            transport: Transport::Stopped,
            // The tempo the clock starts at.
            bpm: 120.0,
            browser: None,
            menu: None,
            reading: None,
        }
    }

    /// Whether a file chosen for the track is being read.
    fn reading(&self, index: usize) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.index == index)
    }

    /// The right column: the screen over the selected track and its
    /// buttons, and the transport at the foot.
    fn side(&mut self, ui: &mut egui::Ui) {
        self.screen(ui);
        // The mode buttons; the screen shows the mode. Three across, as the
        // transport row is.
        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let size = egui::vec2((ui.available_width() - 2.0 * gap) / 3.0, 32.0);
            for (mode, legend) in [
                (Mode::Track, "TRACK"),
                (Mode::Arrange, "ARRANGE"),
                (Mode::Clip, "CLIP"),
            ] {
                let button = ui.add(egui::Button::new(legend).min_size(size));
                // Takes as it goes down, as a hardware button does.
                let pressed = ui.input(|input| input.pointer.any_pressed());
                if pressed && button.is_pointer_button_down_on() {
                    self.mode = mode;
                    self.message = None;
                    self.browser = None;
                    self.menu = None;
                }
            }
        });
        let steps = self.mode == Mode::Arrange;
        // Bottom up, so the buttons sit at the foot, the tempo above them and
        // the arrows above that.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            let clock = self.app.clock();
            // Off the window's edge.
            ui.add_space(16.0);
            // A row its buttons' height, reserved before they are added: a
            // plain `horizontal` grows down from the foot, past the window.
            let row = egui::vec2(ui.available_width(), 44.0);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(row, layout, |ui| {
                let gap = ui.spacing().item_spacing.x;
                let width = (ui.available_width() - 2.0 * gap) / 3.0;
                let size = egui::vec2(width, row.y);
                let playing = self.transport == Transport::Playing;
                if symbol_button(ui, size, Symbol::Play, playing) {
                    clock.start();
                    self.transport = Transport::Playing;
                }
                let paused = self.transport == Transport::Paused;
                if symbol_button(ui, size, Symbol::Pause, paused) {
                    clock.pause();
                    // A pause while stopped keeps the clock at 0, so stays stopped.
                    if self.transport == Transport::Playing {
                        self.transport = Transport::Paused;
                    }
                }
                let stopped = self.transport == Transport::Stopped;
                if symbol_button(ui, size, Symbol::Stop, stopped) {
                    clock.stop();
                    self.transport = Transport::Stopped;
                }
            });
            let tempo = egui::DragValue::new(&mut self.bpm)
                .range(engine::MIN_BPM..=engine::MAX_BPM)
                .speed(0.5)
                .max_decimals(1)
                .suffix(" BPM");
            if ui.add(tempo).changed() {
                clock.set_tempo(self.bpm);
            }
            // Above the tempo, near the transport.
            ui.add_space(8.0);
            // Arrows whose job depends on what the screen shows, as on
            // hardware: with the file list or clip menu open, Up and Down move
            // its cursor, Left goes back and Right takes; else Up and Down move
            // the clip cursor, Right opens the file list on ADD CLIP or the
            // menu on a clip, Left and Right turn the page in ARRANGE, and
            // they choose the track in TRACK mode.
            let browsing = self.browser.is_some();
            let in_menu = self.menu.is_some();
            let clips = self.mode == Mode::Clip;
            let tracks = self.mode == Mode::Track;
            let first_track = self.selected == 0;
            let last_track = self.selected + 1 == TRACKS;
            let under = self.clips[self.selected];
            let first = self.page == 0;
            let last = self.page + 1 == PAGES;
            // Where Up and Down's cursor is, and its last line.
            let (line, last_line) = match (&self.browser, &self.menu) {
                (Some(browser), _) => (browser.cursor, browser.files.len() - 1),
                (None, Some(menu)) => (menu.cursor, CLIP_MENU.len() - 1),
                (None, None) => {
                    let ids: Vec<_> = self
                        .app
                        .track(self.selected)
                        .expect("the app has a track for each column")
                        .list_clips()
                        .collect();
                    // The ADD CLIP line is one past the last clip.
                    let at = under.and_then(|clip| ids.iter().position(|&id| id == clip));
                    (at.unwrap_or(ids.len()), ids.len())
                }
            };
            let arrows = [
                (Symbol::Up, 1.0, 0.0, line > 0),
                (
                    Symbol::Left,
                    0.0,
                    1.0,
                    browsing || in_menu || (steps && !first) || (tracks && !first_track),
                ),
                (
                    Symbol::Right,
                    2.0,
                    1.0,
                    browsing || in_menu || clips || (steps && !last) || (tracks && !last_track),
                ),
                (Symbol::Down, 1.0, 1.0, line < last_line),
            ];
            {
                let gap = ui.spacing().item_spacing.x;
                // Three across the column, as the transport row is.
                let size = egui::vec2((ui.available_width() - 2.0 * gap) / 3.0, 44.0);
                let cross = egui::vec2(3.0 * size.x + 2.0 * gap, 2.0 * size.y + gap);
                let (cross, _) = ui.allocate_exact_size(cross, egui::Sense::hover());
                for (symbol, column, row, enabled) in arrows {
                    let corner =
                        cross.min + egui::vec2(column, row) * (size + egui::vec2(gap, gap));
                    let mut cell =
                        egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(corner, size));
                    if !enabled {
                        cell = cell.disabled();
                    }
                    let clicked = ui
                        .scope_builder(cell, |ui| symbol_button(ui, size, symbol, false))
                        .inner;
                    // The keyboard's arrow keys press them too.
                    let key = match symbol {
                        Symbol::Up => Some(egui::Key::ArrowUp),
                        Symbol::Down => Some(egui::Key::ArrowDown),
                        Symbol::Left => Some(egui::Key::ArrowLeft),
                        Symbol::Right => Some(egui::Key::ArrowRight),
                        Symbol::Play | Symbol::Pause | Symbol::Stop => None,
                    };
                    let typed = key.is_some_and(|key| ui.input(|input| input.key_pressed(key)));
                    if !clicked && !(enabled && typed) {
                        continue;
                    }
                    match symbol {
                        Symbol::Up => self.move_cursor(-1),
                        Symbol::Down => self.move_cursor(1),
                        Symbol::Left if browsing => self.browser = None,
                        Symbol::Right if browsing => self.open_file(&ui.ctx().clone()),
                        Symbol::Left if in_menu => self.menu = None,
                        Symbol::Right if in_menu => self.choose(),
                        Symbol::Right if clips => match under {
                            Some(clip) => self.menu = Some(Menu { clip, cursor: 0 }),
                            None => self.browse(self.selected),
                        },
                        Symbol::Left if tracks => self.selected -= 1,
                        Symbol::Right if tracks => self.selected += 1,
                        Symbol::Left => self.page -= 1,
                        Symbol::Right => self.page += 1,
                        Symbol::Play | Symbol::Pause | Symbol::Stop => {}
                    }
                }
            }
        });
    }

    /// The screen: a fixed size, as a hardware display is, showing the
    /// mode and track on top, what the mode works on in the middle, and a
    /// message at the foot when there is one.
    fn screen(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(ui.available_width(), SCREEN_HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let inside = rect.shrink(8.0);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inside));
        // Nothing drawn past the glass.
        ui.set_clip_rect(inside);
        let index = self.selected;
        let ids: Vec<_> = self
            .app
            .track(index)
            .expect("the app has a track for each column")
            .list_clips()
            .collect();
        let name = |id: &app::ClipId| self.names[index].get(id).map_or("?", String::as_str);
        let picked = self.clips[index].filter(|clip| ids.contains(clip));
        let mode = match self.mode {
            _ if self.browser.is_some() => "LOAD",
            _ if self.menu.is_some() => "MENU",
            Mode::Track => "TRACK",
            Mode::Arrange => "ARRANGE",
            Mode::Clip => "CLIP",
        };
        ui.horizontal(|ui| {
            line(ui, mode);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                line(ui, &format!("T{}", index + 1));
            });
        });
        ui.separator();
        if let Some(browser) = &self.browser {
            // The cursor's line always shows: the list scrolls under it.
            let first = browser.cursor.saturating_sub(SCREEN_LINES - 1);
            let shown = browser
                .files
                .iter()
                .enumerate()
                .skip(first)
                .take(SCREEN_LINES);
            for (number, path) in shown {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                cursor_line(&mut ui, &name, number == browser.cursor);
            }
        } else if let Some(menu) = &self.menu {
            for (number, item) in CLIP_MENU.iter().enumerate() {
                cursor_line(&mut ui, item.label(), number == menu.cursor);
            }
        } else {
            match self.mode {
                Mode::Track => {
                    line(&mut ui, &format!("CLIPS   {}", ids.len()));
                    line(
                        &mut ui,
                        &format!("PICKED  {}", picked.as_ref().map_or("-", name)),
                    );
                }
                Mode::Arrange => {
                    line(&mut ui, &format!("PAGE    {}/{PAGES}", self.page + 1));
                    line(
                        &mut ui,
                        &format!("PLACES  {}", picked.as_ref().map_or("- (no clip)", name)),
                    );
                }
                Mode::Clip => {
                    // The clips, then the line that adds one.
                    let under = picked.and_then(|clip| ids.iter().position(|&id| id == clip));
                    let under = under.unwrap_or(ids.len());
                    let lines = ids
                        .iter()
                        .map(|id| name(id).to_owned())
                        .chain(["+ ADD CLIP".to_owned()]);
                    // The cursor's line always shows: the list scrolls under it.
                    let first = under.saturating_sub(SCREEN_LINES - 1);
                    for (number, text) in lines.enumerate().skip(first).take(SCREEN_LINES) {
                        cursor_line(&mut ui, &text, number == under);
                    }
                }
            }
        }
        let foot = if self.reading(index) {
            Some("LOADING...")
        } else {
            self.message.as_deref()
        };
        if let Some(foot) = foot {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                line(ui, foot)
            });
        }
    }

    fn load(&mut self, index: usize, path: PathBuf, read: Result<app::Audio, app::ReadError>) {
        let audio = match read {
            Ok(audio) => audio,
            Err(e) => {
                self.message = Some(format!("LOAD FAILED: {e}"));
                return;
            }
        };
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        match track.load(audio) {
            Ok(()) => {
                let id = track.list_clips().last().expect("the clip just loaded");
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.names[index].insert(id, name.into_owned());
                self.clips[index] = Some(id);
            }
            Err(e) => self.message = Some(format!("LOAD FAILED: {e}")),
        }
    }

    /// Opens the file list on the screen over the repository's `samples`,
    /// for a new clip on the track.
    fn browse(&mut self, index: usize) {
        // One read at a time.
        if self.reading.is_some() {
            return;
        }
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("samples");
        let entries = match fs::read_dir(&samples) {
            Ok(entries) => entries,
            Err(e) => {
                self.message = Some(format!("NO SAMPLES: {e}"));
                return;
            }
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
            })
            .collect();
        if files.is_empty() {
            self.message = Some("NO WAV FILES".to_owned());
            return;
        }
        files.sort();
        self.browser = Some(Browser {
            index,
            files,
            cursor: 0,
        });
    }

    /// Closes the file list and reads the file under its cursor, on its own
    /// thread; `take_read` loads the result.
    fn open_file(&mut self, ctx: &egui::Context) {
        let Some(browser) = self.browser.take() else {
            return;
        };
        let path = browser.files[browser.cursor].clone();
        let (sender, read) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let audio = app::read(&path);
            // The window may have closed first; then nobody is waiting.
            let _ = sender.send((path, audio));
            ctx.request_repaint();
        });
        self.reading = Some(Reading {
            index: browser.index,
            read,
        });
    }

    /// Loads the file being read, once it is.
    fn take_read(&mut self) {
        let Some(reading) = &self.reading else {
            return;
        };
        match reading.read.try_recv() {
            Ok((path, read)) => {
                let index = reading.index;
                self.reading = None;
                self.load(index, path, read);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.reading = None,
        }
    }

    /// Up and Down: the cursor of the file list or clip menu while one is
    /// open, else the selected track's clip cursor. Held at the first and
    /// last.
    fn move_cursor(&mut self, by: isize) {
        if let Some(browser) = &mut self.browser {
            let last = browser.files.len() - 1;
            browser.cursor = browser.cursor.saturating_add_signed(by).min(last);
        } else if let Some(menu) = &mut self.menu {
            let last = CLIP_MENU.len() - 1;
            menu.cursor = menu.cursor.saturating_add_signed(by).min(last);
        } else {
            self.move_clip(by);
        }
    }

    /// Takes the clip menu's item under its cursor, closing the menu.
    fn choose(&mut self) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        match CLIP_MENU[menu.cursor] {
            MenuItem::Delete => self.delete_clip(menu.clip),
        }
    }

    /// Takes `clip` off the selected track. The cursor stays on its line,
    /// now the next clip's, or ADD CLIP past the last.
    fn delete_clip(&mut self, clip: app::ClipId) {
        let index = self.selected;
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        let Some(line) = track.list_clips().position(|id| id == clip) else {
            return;
        };
        if let Err(e) = track.delete_clip(clip) {
            self.message = Some(format!("NOT DELETED: {e}"));
            return;
        }
        self.clips[index] = track.list_clips().nth(line);
        self.names[index].remove(&clip);
    }

    /// Moves the selected track's clip cursor `by` lines, over its clips
    /// and then the ADD CLIP line; held at the first and last.
    fn move_clip(&mut self, by: isize) {
        let index = self.selected;
        let ids: Vec<_> = self
            .app
            .track(index)
            .expect("the app has a track for each column")
            .list_clips()
            .collect();
        // The ADD CLIP line is one past the last clip.
        let add = ids.len();
        let at = self.clips[index].and_then(|clip| ids.iter().position(|&id| id == clip));
        let to = at.unwrap_or(add).saturating_add_signed(by).min(add);
        self.clips[index] = ids.get(to).copied();
    }

    /// Moves the selected track's clip cursor to `clip` and plays it.
    fn play_clip(&mut self, clip: app::ClipId) {
        self.clips[self.selected] = Some(clip);
        let mut track = self
            .app
            .track(self.selected)
            .expect("the app has a track for each column");
        let mut clip = track.clip(clip).expect("an id from the track's list");
        if let Err(e) = clip.play() {
            self.message = Some(format!("NOT PLAYED: {e}"));
        }
    }

    /// Places the selected track's picked clip at the start of `step` if
    /// no placement starts there, or removes the one that does. With no
    /// clip picked, an empty step stays empty.
    fn toggle_step(&mut self, step: usize) {
        let index = self.selected;
        let at = step_start(step);
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        if track.placement(at).is_some() {
            track.remove_placement(at);
            return;
        }
        let Some(clip) = self.clips[index] else {
            return;
        };
        if let Err(e) = track.place(clip, at) {
            self.message = Some(format!("NOT PLACED: {e}"));
        }
    }

    fn set_level(&mut self, index: usize) {
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        track.set_level(self.levels[index]);
    }
}

/// One line of the screen, cut at its edge rather than wrapped.
fn line(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).monospace()).truncate());
}

/// A line of a list on the screen, marked with `>` when the cursor is on
/// it.
fn cursor_line(ui: &mut egui::Ui, text: &str, under: bool) {
    let cursor = if under { ">" } else { " " };
    line(ui, &format!("{cursor} {text}"));
}

/// A button with its symbol drawn in, lit when `lit`. True on the press,
/// which takes as it goes down, as a hardware button does.
fn symbol_button(ui: &mut egui::Ui, size: egui::Vec2, symbol: Symbol, lit: bool) -> bool {
    let response = ui.add(egui::Button::new("").selected(lit).min_size(size));
    let color = ui
        .style()
        .interact_selectable(&response, lit)
        .fg_stroke
        .color;
    let center = response.rect.center();
    // Half the symbol's height.
    let half = 9.0;
    let painter = ui.painter();
    match symbol {
        Symbol::Play => triangle(painter, center, egui::vec2(1.0, 0.0), half, color),
        Symbol::Up => triangle(painter, center, egui::vec2(0.0, -1.0), 0.7 * half, color),
        Symbol::Down => triangle(painter, center, egui::vec2(0.0, 1.0), 0.7 * half, color),
        Symbol::Left => triangle(painter, center, egui::vec2(-1.0, 0.0), 0.7 * half, color),
        Symbol::Right => triangle(painter, center, egui::vec2(1.0, 0.0), 0.7 * half, color),
        Symbol::Pause => {
            for (left, right) in [(-0.8, -0.25), (0.25, 0.8)] {
                let bar = egui::Rect::from_min_max(
                    center + egui::vec2(left * half, -half),
                    center + egui::vec2(right * half, half),
                );
                painter.rect_filled(bar, 0.0, color);
            }
        }
        Symbol::Stop => {
            let square = egui::Rect::from_center_size(center, egui::vec2(1.6 * half, 1.6 * half));
            painter.rect_filled(square, 0.0, color);
        }
    }
    let pressed = ui.input(|input| input.pointer.any_pressed());
    pressed && response.is_pointer_button_down_on()
}

/// A filled triangle about `center`, `half` from it to its tip along
/// `toward` and to each corner across it.
fn triangle(
    painter: &egui::Painter,
    center: egui::Pos2,
    toward: egui::Vec2,
    half: f32,
    color: egui::Color32,
) {
    let across = toward.rot90();
    let back = center - 0.8 * half * toward;
    let points = vec![
        back - half * across,
        back + half * across,
        center + half * toward,
    ];
    painter.add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}

/// Saves a picture of the window to `target/screenshot.png` when F12 is
/// pressed or `target/screenshot.request` appears, so the window can be
/// looked at away from the screen; the request file is taken away.
fn screenshot(ctx: &egui::Context) {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("target");
    let request = target.join("screenshot.request");
    let asked = fs::remove_file(&request).is_ok();
    // Drawn now and then while idle, so a request file is seen.
    ctx.request_repaint_after(Duration::from_millis(250));
    if !asked && !ctx.input(|input| input.key_pressed(egui::Key::F12)) {
        return;
    }
    let path = target.join("screenshot.png");
    ctx.request_screenshot(move |image| {
        let [width, height] = image.resolution();
        let bytes = image
            .pixels()
            .iter()
            .flat_map(|pixel| pixel.to_array())
            .collect();
        let saved = image::RgbaImage::from_raw(width as u32, height as u32, bytes)
            .expect("a pixel for every place in the image")
            .save(&path);
        match saved {
            Ok(()) => eprintln!("screenshot saved to {}", path.display()),
            Err(e) => eprintln!("screenshot not saved: {e}"),
        }
    });
}

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The audio thread queues its complaints; this is where they are read.
        while let Some(e) = self.stream.error() {
            eprintln!("audio stream error: {e}");
        }
        self.take_read();
        screenshot(ui.ctx());
        // Before the central panel, which takes the space left.
        egui::Panel::right("side")
            .resizable(false)
            .exact_size(260.0)
            .show(ui, |ui| self.side(ui));
        // Redrawn every frame while playing, so the step light keeps up:
        // egui otherwise draws only on input.
        if self.transport == Transport::Playing {
            ui.ctx().request_repaint();
        }
        // Held while paused; none while stopped.
        let playing_step = (self.transport != Transport::Stopped)
            .then(|| (self.app.clock().position() / STEP_LENGTH) as usize);
        let track = self
            .app
            .track(self.selected)
            .expect("the app has a track for each column");
        // For CLIP mode: the column buttons stand for these.
        let clip_ids: Vec<_> = track.list_clips().collect();
        // For ARRANGE mode: which of the page's steps a placement starts on,
        // read before the buttons change any.
        let held: Vec<_> = (0..PAGE)
            .map(|index| {
                track
                    .placement(step_start(self.page * PAGE + index))
                    .is_some()
            })
            .collect();
        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(TRACKS, |columns| {
                for (index, ui) in columns.iter_mut().enumerate() {
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        let side = ui.available_width();
                        // Lit for the selected track, a step a placement starts on, or the
                        // clip under the cursor, by mode.
                        let step = self.page * PAGE + index;
                        let lit = match self.mode {
                            Mode::Track => self.selected == index,
                            Mode::Arrange => held[index],
                            Mode::Clip => clip_ids
                                .get(index)
                                .is_some_and(|&id| self.clips[self.selected] == Some(id)),
                        };
                        let button = egui::Button::new("")
                            .selected(lit)
                            .min_size(egui::vec2(side, side));
                        let button = ui.add(button);
                        // A ring, so it shows over a button lit for a placement.
                        if self.mode == Mode::Arrange && playing_step == Some(step) {
                            let corner = ui.visuals().widgets.inactive.corner_radius;
                            let ring = egui::Stroke::new(3.0, egui::Color32::from_rgb(255, 170, 0));
                            ui.painter().rect_stroke(
                                button.rect,
                                corner,
                                ring,
                                egui::StrokeKind::Inside,
                            );
                        }
                        // Takes as it goes down, as a hardware button does, not on the
                        // release a click waits for.
                        let pressed = ui.input(|input| input.pointer.any_pressed());
                        if pressed && button.is_pointer_button_down_on() {
                            self.message = None;
                            match self.mode {
                                Mode::Track => self.selected = index,
                                Mode::Arrange => self.toggle_step(step),
                                // Moves the screen's cursor to the pad's clip and
                                // plays it; a pad past the last clip does nothing.
                                Mode::Clip => {
                                    if let Some(&id) = clip_ids.get(index) {
                                        self.play_clip(id);
                                    }
                                }
                            }
                        }
                        // Bottom up, so what is added after the button sits above it.
                        // Placed by hand: a vertical slider lays itself out from the left edge.
                        let space = ui.available_rect_before_wrap();
                        // Wide, since egui sizes the handle from the widget's width, and
                        // takes that width from `interact_size.y`, not the place given.
                        let size = egui::vec2(80.0, space.height());
                        let place = egui::Rect::from_center_size(space.center(), size);
                        ui.spacing_mut().slider_width = size.y;
                        ui.spacing_mut().interact_size.y = size.x;
                        let fader = ui.put(
                            place,
                            egui::Slider::new(&mut self.levels[index], 0.0..=1.0)
                                .vertical()
                                // A short, wide cap across the rail, as a mixer's fader has.
                                .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.25 })
                                .show_value(false),
                        );
                        if fader.changed() {
                            self.set_level(index);
                        }
                    });
                }
            });
        });
    }
}

/// The tick `step` of the timeline starts on.
fn step_start(step: usize) -> engine::TickPos {
    engine::TickPos(step as u32 * STEP_LENGTH.0)
}
