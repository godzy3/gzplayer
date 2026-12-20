#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// UI（#7）から使うまでの間だけ許す
#[allow(dead_code)]
mod settings;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([360.0, 540.0]),
        ..Default::default()
    };
    eframe::run_native("gzplayer", options, Box::new(|_cc| Ok(Box::new(App))))
}

struct App;

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Frame::central_panel(ui.style()).show(ui, |ui| {
            ui.label("gzplayer");
        });
    }
}
