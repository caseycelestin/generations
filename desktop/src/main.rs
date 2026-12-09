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

/// The window's state, drawn again on every repaint.
struct Desktop {
    app: app::App,
    /// Kept so the audio keeps running: dropping it stops the stream.
    stream: Stream,
    /// The file each track holds, kept here since the app cannot be asked.
    files: [Option<PathBuf>; TRACKS],
    /// What each track's last refused load or play came to.
    statuses: [String; TRACKS],
    /// Each fader's place, from 0 to 1: the track's level.
    levels: [f32; TRACKS],
    /// The file dialog that is open or the read that follows it, if there
    /// is one.
    picking: Option<Picking>,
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
            levels: [1.0; TRACKS],
            picking: None,
        }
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

    fn play(&mut self, index: usize) {
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        if let Err(e) = track.play() {
            self.statuses[index] = format!("not played: {e}");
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

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The audio thread queues its complaints; this is where they are read.
        while let Some(e) = self.stream.error() {
            eprintln!("audio stream error: {e}");
        }
        self.take_picked();
        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(TRACKS, |columns| {
                for (index, ui) in columns.iter_mut().enumerate() {
                    ui.label(format!("Track {}", index + 1));
                    if ui.button("Load").clicked() {
                        let ctx = ui.ctx().clone();
                        self.pick(index, &ctx);
                    }
                    let reading = self
                        .picking
                        .as_ref()
                        .is_some_and(|picking| picking.index == index && picking.reading);
                    let name = self.files[index].as_deref().and_then(Path::file_name);
                    if reading {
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
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        let side = ui.available_width();
                        let pad = ui.add(egui::Button::new("").min_size(egui::vec2(side, side)));
                        // A pad sounds as it goes down, not on the release a click waits for.
                        let pressed = ui.input(|input| input.pointer.any_pressed());
                        if pressed && pad.is_pointer_button_down_on() {
                            self.play(index);
                        }
                        // Bottom up, so what is added after the pad sits above it.
                        // Placed by hand: a vertical slider lays itself out from the left edge.
                        let space = ui.available_rect_before_wrap();
                        let size = egui::vec2(ui.spacing().interact_size.y, space.height());
                        let place = egui::Rect::from_center_size(space.center(), size);
                        ui.spacing_mut().slider_width = space.height();
                        let fader = ui.put(
                            place,
                            egui::Slider::new(&mut self.levels[index], 0.0..=1.0)
                                .vertical()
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
