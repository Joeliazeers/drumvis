use drumvis::egui;
use std::path::PathBuf;

fn main() -> eframe::Result {
    // Files given on the command line (sheet and/or song) are opened at start.
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DrumVis")
            .with_app_id("drumvis")
            .with_inner_size([1280.0, 760.0])
            .with_min_inner_size([860.0, 520.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("DrumVis", options, Box::new(move |cc| Ok(Box::new(drumvis::app::App::new(cc, files)))))
}
