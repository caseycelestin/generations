//! The desktop front end: one window, over `eframe`, and the audio device.

use std::error::Error;

use eframe::egui;

mod device;
use device::{Device, Stream};

fn main() -> Result<(), Box<dyn Error>> {
    // Silence until there is a renderer to hand the periods to.
    let device = Device::default_duplex()?;
    let stream = device.start(|_capture, out| out.fill(0.0))?;
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        "generations",
        options,
        Box::new(|_| Ok(Box::new(Desktop { stream }))),
    )?;
    Ok(())
}

/// The window's state, drawn again on every repaint.
struct Desktop {
    /// Kept so the audio keeps running: dropping it stops the stream.
    stream: Stream,
}

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The audio thread queues its complaints; this is where they are read.
        while let Some(e) = self.stream.error() {
            eprintln!("audio stream error: {e}");
        }
        egui::CentralPanel::default().show(ui, |_| {});
    }
}
