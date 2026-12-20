#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cd_service;
mod library_service;
mod media_keys;
mod persistence;
mod player;
mod settings;
mod ui;

use eframe::egui::{self, Pos2, WindowLevel};
use gz_library::{storage::app_data_dir, user_playlists::UserPlaylists};

use settings::{AppState, Settings, WindowRect};

fn main() -> eframe::Result<()> {
    let dir = app_data_dir();
    let settings = dir.as_deref().map(Settings::load).unwrap_or_default();
    let state = dir.as_deref().map(AppState::load).unwrap_or_default();
    let playlists = dir
        .as_deref()
        .map_or_else(|| Ok(UserPlaylists::default()), UserPlaylists::try_load);
    let fonts = ui::fonts::load();
    let saved_window = state.window.as_ref();
    let width = saved_window
        .filter(|window| window.width.is_finite())
        .map_or(360.0, |window| window.width)
        .max(ui::MIN_WIDTH);
    let height = if state.mini_mode {
        ui::MINI_HEIGHT
    } else {
        ui::normal_height(saved_window)
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([width, height])
        .with_min_inner_size([
            ui::MIN_WIDTH,
            if state.mini_mode {
                ui::MINI_HEIGHT
            } else {
                ui::MIN_HEIGHT
            },
        ])
        .with_resizable(!state.mini_mode)
        .with_clamp_size_to_monitor_size(true);
    if settings.always_on_top {
        viewport = viewport.with_window_level(WindowLevel::AlwaysOnTop);
    }
    let options = eframe::NativeOptions {
        viewport,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "gzplayer",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(fonts);
            restore_position(cc, state.window.as_ref());
            let engine = gz_audio::Engine::spawn().ok();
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

fn restore_position(cc: &eframe::CreationContext<'_>, saved: Option<&WindowRect>) {
    let (Some(window), Some(saved)) = (
        cc.winit_window(),
        saved.filter(|rect| rect.x.is_finite() && rect.y.is_finite()),
    ) else {
        return;
    };
    let monitor = window
        .available_monitors()
        .find(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            let x = saved.x - origin.x as f32;
            let y = saved.y - origin.y as f32;
            x >= 0.0 && y >= 0.0 && x < size.width as f32 && y < size.height as f32
        })
        .or_else(|| window.primary_monitor())
        .or_else(|| window.available_monitors().next());
    if let Some(monitor) = monitor {
        let origin = monitor.position();
        let screen = monitor.size();
        let outer = window.outer_size();
        let inner = window.inner_size();
        let scale = window.scale_factor() as f32 * cc.egui_ctx.zoom_factor();
        if outer.width > screen.width || outer.height > screen.height {
            let width = inner.width.min(
                screen
                    .width
                    .saturating_sub(outer.width.saturating_sub(inner.width)),
            );
            let height = inner.height.min(
                screen
                    .height
                    .saturating_sub(outer.height.saturating_sub(inner.height)),
            );
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    width as f32 / scale,
                    height as f32 / scale,
                )));
        }
        let x = saved.x.clamp(
            origin.x as f32,
            origin.x as f32 + screen.width.saturating_sub(outer.width) as f32,
        );
        let y = saved.y.clamp(
            origin.y as f32,
            origin.y as f32 + screen.height.saturating_sub(outer.height) as f32,
        );
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::OuterPosition(Pos2::new(
                x / scale,
                y / scale,
            )));
    }
}
