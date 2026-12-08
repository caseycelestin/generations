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
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "generations",
        options,
        Box::new(|_| Ok(Box::new(Desktop::new(app, stream)))),
    )?;
    Ok(())
}

/// The one track the window loads and plays.
const TRACK: usize = 0;

/// The window's state, drawn again on every repaint.
struct Desktop {
    app: app::App,
    /// Kept so the audio keeps running: dropping it stops the stream.
    stream: Stream,
    /// As typed, for the next load.
    path: String,
    /// What the last load or play came to.
    status: String,
}

impl Desktop {
    fn new(app: app::App, stream: Stream) -> Self {
        Self {
            app,
            stream,
            path: String::new(),
            status: String::new(),
        }
    }

    fn load(&mut self) {
        let mut track = self.app.track(TRACK).expect("the app has a first track");
        self.status = match track.load(Path::new(self.path.trim())) {
            Ok(()) => format!("loaded {}", self.path.trim()),
            Err(e) => format!("not loaded: {e}"),
        };
    }

    fn play(&mut self) {
        let mut track = self.app.track(TRACK).expect("the app has a first track");
        if let Err(e) = track.play() {
            self.status = format!("not played: {e}");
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
            ui.horizontal(|ui| {
                ui.label("WAV file");
                ui.text_edit_singleline(&mut self.path);
                if ui.button("Load").clicked() {
                    self.load();
                }
                if ui.button("Play").clicked() {
                    self.play();
                }
            });
            ui.label(&self.status);
        });
    }
}
