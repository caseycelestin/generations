//! The desktop front end: one window, over `eframe`, and the audio device.

use std::error::Error;
use std::path::Path;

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
    /// As typed, for each track's next load.
    paths: [String; TRACKS],
    /// What each track's last load or play came to.
    statuses: [String; TRACKS],
    /// Each fader's place, from 0 to 1. Nothing reads it yet.
    levels: [f32; TRACKS],
}

impl Desktop {
    fn new(app: app::App, stream: Stream) -> Self {
        Self {
            app,
            stream,
            paths: Default::default(),
            statuses: Default::default(),
            levels: [1.0; TRACKS],
        }
    }

    fn load(&mut self, index: usize) {
        let mut track = self
            .app
            .track(index)
            .expect("the app has a track for each column");
        let path = self.paths[index].trim();
        self.statuses[index] = match track.load(Path::new(path)) {
            Ok(()) => format!("loaded {path}"),
            Err(e) => format!("not loaded: {e}"),
        };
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
}

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The audio thread queues its complaints; this is where they are read.
        while let Some(e) = self.stream.error() {
            eprintln!("audio stream error: {e}");
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.columns(TRACKS, |columns| {
                for (index, ui) in columns.iter_mut().enumerate() {
                    ui.label(format!("Track {}", index + 1));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.paths[index])
                            .hint_text("WAV file")
                            .desired_width(f32::INFINITY),
                    );
                    if ui.button("Load").clicked() {
                        self.load(index);
                    }
                    if ui.button("Play").clicked() {
                        self.play(index);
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
                        ui.put(
                            place,
                            egui::Slider::new(&mut self.levels[index], 0.0..=1.0)
                                .vertical()
                                .show_value(false),
                        );
                    });
                }
            });
        });
    }
}
