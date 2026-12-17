#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod auth;
mod dsp;
mod image_loader;
mod lyrics;
mod models;
mod os_integration;
mod player;
mod settings;
mod ui;

use std::sync::Arc;
use ui::SpotiRustApp;

fn load_app_icon() -> Option<eframe::egui::IconData> {
    let bytes = include_bytes!("../assets/icon_64.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(eframe::egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let instance_listener = match std::net::TcpListener::bind("127.0.0.1:47891") {
        Ok(listener) => Some(listener),
        Err(_) => {
            // Another instance is already running: ask it to show/focus its window and exit
            let _ = std::net::TcpStream::connect("127.0.0.1:47891");
            return Ok(());
        }
    };

    let rt = Arc::new(
        tokio::runtime::Runtime::new().expect("No se pudo inicializar el runtime de Tokio"),
    );

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("SpotiRust — Spotify Desktop Client")
        .with_inner_size([1200.0, 780.0])
        .with_min_inner_size([860.0, 560.0]);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "SpotiRust",
        options,
        Box::new(move |cc| {
            Ok(Box::new(SpotiRustApp::new(
                cc,
                Arc::clone(&rt),
                instance_listener,
            )))
        }),
    )
}
