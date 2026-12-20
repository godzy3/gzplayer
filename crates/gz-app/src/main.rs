#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cd_service;
mod library_service;
mod media_keys;
mod persistence;
mod player;
mod settings;
mod ui;

use gz_library::{storage::app_data_dir, user_playlists::UserPlaylists};

use player::PlaybackEngine;
use settings::{AppState, Settings};

fn main() -> eframe::Result<()> {
    let dir = app_data_dir();
    let settings = dir.as_deref().map(Settings::load).unwrap_or_default();
    let state = dir.as_deref().map(AppState::load).unwrap_or_default();
    let playlists = dir
        .as_deref()
        .map_or_else(|| Ok(UserPlaylists::default()), UserPlaylists::try_load);
    let fonts = ui::fonts::load();
    let options = eframe::NativeOptions {
        viewport: ui::window::viewport(&state, &settings),
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "gzplayer",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(fonts);
            let engine = gz_audio::Engine::spawn()
                .ok()
                .map(|engine| Box::new(engine) as Box<dyn PlaybackEngine>);
            let mut app = ui::App::new(
                &cc.egui_ctx,
                dir.clone(),
                settings,
                state,
                engine,
                playlists,
            );
            app.connect_desktop_playback(cc, dir);
            Ok(Box::new(app))
        }),
    )
}
