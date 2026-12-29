#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cbz;
mod similarity;
mod thumbnails;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let initial_path = std::env::args().nth(1).map(PathBuf::from);

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        vsync: true,
        viewport: egui::ViewportBuilder::default()
            .with_title("CBZ Editor")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([860.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "CBZ Editor",
        options,
        Box::new(move |cc| Ok(Box::new(app::CbzEditorApp::new(cc, initial_path)))),
    )
}
