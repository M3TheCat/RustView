#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod chrome;
mod config;
mod files;
mod icons;
mod model;
mod shell;
mod theme;

use eframe::egui;

fn main() -> eframe::Result {
    shell::init_process();
    let icon = image::load_from_memory(include_bytes!("../assets/logo.png")).expect("Logo").into_rgba8();
    let (width, height) = icon.dimensions();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Rust Explorer")
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([560.0, 340.0])
            .with_decorations(false)
            .with_icon(egui::IconData { rgba: icon.into_raw(), width, height }),
        centered: true,
        // Strg+C/X/V gilt hier meist Dateien; für Textfelder übersetzt die App selbst.
        clipboard_shortcuts: false,
        // Muss aus bleiben: Das PeekMessage vor jedem Bild verschluckt sonst gelegentlich
        // das nächste WM_PAINT, und das Fenster friert direkt nach dem Start ein.
        dispatch_timers_before_paint: false,
        ..Default::default()
    };
    eframe::run_native("Rust Explorer", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
