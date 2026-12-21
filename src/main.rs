#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod app;
mod data;
mod lcu;
mod model;
mod store;
mod update;

use std::path::PathBuf;

use directories::ProjectDirs;
use eframe::egui;

fn main() -> eframe::Result<()> {
    let data_dir = ProjectDirs::from("io", "Runesmith", "Runesmith")
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".runesmith"));
    std::fs::create_dir_all(&data_dir).expect("Could not create Runesmith data directory");

    if std::env::args().any(|arg| arg == "--background") {
        lcu::run_monitor(data_dir);
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([860.0, 600.0])
            .with_icon(load_icon()),
        ..Default::default()
    };

    eframe::run_native(
        "Runesmith",
        options,
        Box::new(move |cc| Ok(Box::new(app::RunesmithApp::new(cc, data_dir)))),
    )
}

fn load_icon() -> egui::IconData {
    let decoded = image::load_from_memory(include_bytes!("../resources/favicon.ico"))
        .expect("Embedded Runesmith favicon must be a valid ICO")
        .to_rgba8();
    egui::IconData {
        rgba: decoded.as_raw().clone(),
        width: decoded.width(),
        height: decoded.height(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_favicon_decodes() {
        let icon = load_icon();
        assert!(icon.width > 0);
        assert!(icon.height > 0);
    }
}
