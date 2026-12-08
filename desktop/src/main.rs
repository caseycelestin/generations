//! The desktop front end: one window, over `eframe`.

use eframe::egui;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions::default();
    eframe::run_native("generations", options, Box::new(|_| Ok(Box::new(Desktop))))
}

/// The window's state, drawn again on every repaint.
struct Desktop;

impl eframe::App for Desktop {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |_| {});
    }
}
