//! The desktop front end: one window, over `eframe`, and the audio device.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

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

/// The steps one page shows, one to each button at the foot of a column:
/// a bar of 8th notes.
const PAGE: usize = 8;

/// The pages a track's steps fill.
const PAGES: usize = app::STEPS / PAGE;

/// The window's state, drawn again on every repaint.
struct Desktop {
    app: app::App,
    /// Kept so the audio keeps running: dropping it stops the stream.
    stream: Stream,
    /// The file each track holds, kept here since the app cannot be asked.
    files: [Option<PathBuf>; TRACKS],
    /// What each track's last refused load came to.
    statuses: [String; TRACKS],
    /// The clip each track's steps put, picked on the screen; a load picks
    /// the clip it makes.
    clips: [Option<app::ClipId>; TRACKS],
    /// Each fader's place, from 0 to 1: the track's level.
    levels: [f32; TRACKS],
    /// The track the screen shows, chosen by the button at the foot of its
    /// column.
    selected: usize,
    /// What the buttons at the foot of the columns do.
    mode: Mode,
    /// The page of steps the buttons show, counted from 0.
    page: usize,
    /// Which steps of each track hold a note, kept here since the app
    /// cannot be asked.
    notes: Box<[[bool; app::STEPS]]>,
    /// Which transport button is lit, kept here since the clock cannot be
    /// asked.
    transport: Transport,
    /// The tempo field's beats per minute, kept here since the clock
    /// cannot be asked.
    bpm: f64,
    /// The file dialog that is open or the read that follows it, if there
    /// is one.
    picking: Option<Picking>,
}

/// What the buttons at the foot of the columns do, switched by the mode
/// button, as one row of buttons on hardware does two jobs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Each selects its column's track for the screen.
    Tracks,
    /// Each is a step of the selected track.
    Steps,
}

/// Where the transport was last sent; the button for it is lit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Transport {
    Stopped,
    Playing,
    Paused,
}

/// What a transport button is drawn with, as hardware prints it.
#[derive(Clone, Copy)]
enum Symbol {
    Play,
    Pause,
    Stop,
}

/// One press of Load, from its dialog opening to its file being read.
struct Picking {
    /// The track it is for.
    index: usize,
    steps: Receiver<Step>,
    /// A file was chosen and is being read.
    reading: bool,
}

/// What the dialog's thread reports, in order: `Reading` then `Read`, or
/// nothing at all when the dialog is cancelled.
enum Step {
    Reading,
    Read(PathBuf, Result<app::Audio, app::ReadError>),
}

impl Desktop {
    fn new(app: app::App, stream: Stream) -> Self {
        Self {
            app,
            stream,
            files: Default::default(),
            statuses: Default::default(),
            clips: [None; TRACKS],
            levels: [1.0; TRACKS],
            selected: 0,
            mode: Mode::Tracks,
            page: 0,
            notes: vec![[false; app::STEPS]; TRACKS].into_boxed_slice(),
            transport: Transport::Stopped,
            // The tempo the clock starts at.
            bpm: 120.0,
            picking: None,
        }
    }

    /// Whether a file chosen for the track is being read.
    fn reading(&self, index: usize) -> bool {
        self.picking
            .as_ref()
            .is_some_and(|picking| picking.index == index && picking.reading)
    }

    /// The right column: the screen over the selected track and its
    /// buttons, and the transport at the foot.
    fn side(&mut self, ui: &mut egui::Ui) {
        egui::Frame::dark_canvas(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let index = self.selected;
            ui.heading(format!("Track {}", index + 1));
            if self.mode == Mode::Steps {
                ui.strong("Step edit");
                ui.label(format!("Bar {} of {PAGES}", self.page + 1));
            }
            let name = self.files[index].as_deref().and_then(Path::file_name);
            if self.reading(index) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("loading");
                });
            } else if let Some(name) = name {
                ui.label(name.to_string_lossy());
            } else {
                ui.weak("empty");
            }
            ui.label(&self.statuses[index]);
            let ids: Vec<_> = self
                .app
                .track(index)
                .expect("the app has a track for each column")
                .list_clips()
                .collect();
            ui.horizontal_wrapped(|ui| {
                for (number, id) in ids.into_iter().enumerate() {
                    let picked = self.clips[index] == Some(id);
                    let label = format!("Clip {}", number + 1);
                    if ui.add(egui::Button::new(label).selected(picked)).clicked() {
                        self.clips[index] = Some(id);
                    }
                }
            });
        });
        if ui.button("Load").clicked() {
            let ctx = ui.ctx().clone();
            self.pick(self.selected, &ctx);
        }
        // Lit while the buttons are steps.
        let steps = self.mode == Mode::Steps;
        if ui.add(egui::Button::new("Steps").selected(steps)).clicked() {
            self.mode = if steps { Mode::Tracks } else { Mode::Steps };
        }
        // The page buttons, for steps only.
        ui.add_enabled_ui(steps, |ui| {
            ui.horizontal(|ui| {
                let first = self.page == 0;
                if ui
                    .add_enabled(!first, egui::Button::new("Prev bar"))
                    .clicked()
                {
                    self.page -= 1;
                }
                let last = self.page + 1 == PAGES;
                if ui
                    .add_enabled(!last, egui::Button::new("Next bar"))
                    .clicked()
                {
                    self.page += 1;
                }
            });
        });
        // Bottom up, so the buttons sit at the foot and the tempo above them.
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
                if transport_button(ui, size, Symbol::Play, playing) {
                    clock.start();
                    self.transport = Transport::Playing;
                }
                let paused = self.transport == Transport::Paused;
                if transport_button(ui, size, Symbol::Pause, paused) {
                    clock.pause();
                    // A pause while stopped keeps the clock at 0, so stays stopped.
                    if self.transport == Transport::Playing {
                        self.transport = Transport::Paused;
                    }
                }
                let stopped = self.transport == Transport::Stopped;
                if transport_button(ui, size, Symbol::Stop, stopped) {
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
        });
    }

    fn load(&mut self, index: usize, path: PathBuf, read: Result<app::Audio, app::ReadError>) {
        let audio = match read {
            Ok(audio) => audio,
            Err(e) => {
                self.statuses[index] = format!("not loaded: {e}");
                return;
            }
        };
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        match track.load(audio) {
            Ok(()) => {
                self.statuses[index].clear();
                self.files[index] = Some(path);
                self.clips[index] = track.list_clips().last();
            }
            Err(e) => self.statuses[index] = format!("not loaded: {e}"),
        }
    }

    /// Opens a dialog for a WAV file, starting in the repository's
    /// `samples`, and reads the file chosen. On its own thread, since the
    /// dialog and the read both take time; `take_picked` loads the result.
    fn pick(&mut self, index: usize, ctx: &egui::Context) {
        // One dialog at a time.
        if self.picking.is_some() {
            return;
        }
        let (sender, steps) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let samples = Path::new(env!("CARGO_MANIFEST_DIR")).with_file_name("samples");
            let picked = rfd::FileDialog::new()
                .set_title(format!("Audio for track {}", index + 1))
                .set_directory(samples)
                .add_filter("WAV", &["wav"])
                .pick_file();
            // Cancelled: the sender drops, which is how the window hears.
            let Some(path) = picked else {
                ctx.request_repaint();
                return;
            };
            // The window may have closed first; then nobody is waiting.
            let _ = sender.send(Step::Reading);
            ctx.request_repaint();
            let read = app::read(&path);
            let _ = sender.send(Step::Read(path, read));
            ctx.request_repaint();
        });
        self.picking = Some(Picking {
            index,
            steps,
            reading: false,
        });
    }

    /// Follows the dialog's thread, and loads the file once it is read.
    fn take_picked(&mut self) {
        loop {
            let Some(picking) = &mut self.picking else {
                return;
            };
            match picking.steps.try_recv() {
                Ok(Step::Reading) => picking.reading = true,
                Ok(Step::Read(path, read)) => {
                    let index = picking.index;
                    self.picking = None;
                    self.load(index, path, read);
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => self.picking = None,
            }
        }
    }

    /// Sets the selected track's `step` to its picked clip if it is empty,
    /// or clears it. With no clip picked, an empty step stays empty.
    fn toggle_step(&mut self, step: usize) {
        let index = self.selected;
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        let note = &mut self.notes[index][step];
        if *note {
            track.clear_step(step);
        } else {
            let Some(clip) = self.clips[index] else {
                return;
            };
            track.set_step(step, clip);
        }
        *note = !*note;
    }

    fn set_level(&mut self, index: usize) {
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        track.set_level(self.levels[index]);
    }
}

/// A transport button: lit while it is where the transport is, with its
/// symbol drawn in. True on the press, which takes as it goes down, as a
/// hardware button does.
fn transport_button(ui: &mut egui::Ui, size: egui::Vec2, symbol: Symbol, lit: bool) -> bool {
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
        Symbol::Play => {
            let points = vec![
                center + egui::vec2(-0.8 * half, -half),
                center + egui::vec2(-0.8 * half, half),
                center + egui::vec2(half, 0.0),
            ];
            painter.add(egui::Shape::convex_polygon(
                points,
                color,
                egui::Stroke::NONE,
            ));
        }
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

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The audio thread queues its complaints; this is where they are read.
        while let Some(e) = self.stream.error() {
            eprintln!("audio stream error: {e}");
        }
        self.take_picked();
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
        let playing_step = (self.transport != Transport::Stopped).then(|| self.app.playing_step());
        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(TRACKS, |columns| {
                for (index, ui) in columns.iter_mut().enumerate() {
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        let side = ui.available_width();
                        // Lit for the selected track, or as steps for a step holding a
                        // note.
                        let step = self.page * PAGE + index;
                        let lit = match self.mode {
                            Mode::Tracks => self.selected == index,
                            Mode::Steps => self.notes[self.selected][step],
                        };
                        let button = egui::Button::new("")
                            .selected(lit)
                            .min_size(egui::vec2(side, side));
                        let button = ui.add(button);
                        // A ring, so it shows over a button lit for a note.
                        if self.mode == Mode::Steps && playing_step == Some(step) {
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
                            match self.mode {
                                Mode::Tracks => self.selected = index,
                                Mode::Steps => self.toggle_step(step),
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
