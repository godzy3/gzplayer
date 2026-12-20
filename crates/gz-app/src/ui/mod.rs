//! 画面の配置、キー操作、バックグラウンド処理とのやり取り。

mod browser;
mod catalog;
mod cd;
mod desktop;
pub mod fonts;
mod keys;
#[cfg(test)]
mod tests;
mod theme;
mod top_bar;
mod track_list;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Rect, Ui, Vec2, ViewportCommand, WindowLevel};
use gz_audio::{Engine, PlayState};
use gz_library::{LibraryIndex, storage::StorageError, user_playlists::UserPlaylists};

use self::browser::{Browser, BrowserAction, LoadState};
use self::desktop::{Desktop, DesktopEvent};
use self::top_bar::{TopAction, TopBar};
use crate::cd_service::CdService;
use crate::library_service::{LibraryEvent, LibraryService};
use crate::persistence::{Persistence, SaveError};
use crate::player::Player;
use crate::settings::{AppState, Settings, Tab, WindowRect};

pub const MIN_WIDTH: f32 = 300.0;
pub const MIN_HEIGHT: f32 = 200.0;
pub const MINI_HEIGHT: f32 = top_bar::HEIGHT + 2.0 * theme::MARGIN as f32;
const FOOTER: f32 = 20.0;
const REPAINT_INTERVAL: Duration = Duration::from_millis(250);
const NOTICE_TIME: Duration = Duration::from_secs(5);

pub struct App {
    settings: Settings,
    mini: bool,
    window: Option<WindowRect>,
    full_height: f32,
    top: TopBar,
    browser: Browser,
    cd: cd::CdTab,
    media_keys: Option<crate::media_keys::MediaKeys>,
    player: Player,
    library: Option<Arc<LibraryIndex>>,
    library_service: Option<LibraryService>,
    load_state: LoadState,
    persistence: Option<Persistence>,
    persisted_revision: u64,
    playlists_writable: bool,
    notice: Option<(String, Instant)>,
    desktop: Desktop,
}

impl App {
    pub fn new(
        ctx: &egui::Context,
        dir: Option<PathBuf>,
        settings: Settings,
        state: AppState,
        engine: Option<Engine>,
        playlists: Result<UserPlaylists, StorageError>,
    ) -> Self {
        theme::install(ctx);
        let wake: Arc<dyn Fn() + Send + Sync> = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let engine_failed = engine.is_none();
        if let Some(engine) = &engine {
            let wake = Arc::clone(&wake);
            engine.set_waker(Box::new(move || wake()));
        }
        let library_service = LibraryService::spawn(dir.clone(), Arc::clone(&wake)).ok();
        let persistence = dir.and_then(|dir| Persistence::spawn(dir, wake).ok());
        let playlists_writable = playlists.is_ok();
        let mut app = Self {
            settings,
            mini: state.mini_mode,
            full_height: normal_height(state.window.as_ref()),
            window: state.window,
            top: TopBar::default(),
            browser: Browser::new(state.tab, playlists.unwrap_or_default()),
            cd: cd::CdTab::default(),
            media_keys: None,
            player: Player::new(engine, state.queue, state.volume, state.position_ms),
            library: None,
            library_service,
            load_state: LoadState::Missing,
            persistence,
            persisted_revision: 0,
            playlists_writable,
            notice: None,
            desktop: Desktop::new(),
        };
        if app.persistence.is_none() {
            app.notify(ctx, "設定と状態を保存できません");
        }
        if engine_failed {
            app.notify(ctx, "再生エンジンを起動できません");
        }
        app.reload(ctx);
        if !playlists_writable {
            app.notify(ctx, "自作プレイリストを読み込めませんでした");
        }
        app
    }

    pub fn connect_desktop_playback(
        &mut self,
        cc: &eframe::CreationContext<'_>,
        dir: Option<PathBuf>,
    ) {
        let ctx = cc.egui_ctx.clone();
        self.cd.service = CdService::spawn(
            crate::cd_service::OpticalDrives,
            dir,
            Arc::new(move || ctx.request_repaint()),
        )
        .ok();
        self.media_keys = crate::media_keys::MediaKeys::attach(cc);
    }

    fn reload(&mut self, ctx: &egui::Context) {
        if let Some(service) = &mut self.library_service {
            self.load_state = LoadState::Loading;
            service.read(self.settings.library_path.clone());
        } else {
            self.load_state = LoadState::Failed;
            self.notify(ctx, "ライブラリの読み込みを開始できません");
        }
    }

    fn library_events(&mut self, ctx: &egui::Context) {
        while let Some(event) = self
            .library_service
            .as_ref()
            .and_then(LibraryService::try_recv)
        {
            match event {
                LibraryEvent::Loaded(index) => {
                    self.load_state = LoadState::Missing;
                    let reloaded = self.library.is_some();
                    self.player.set_library(Arc::clone(&index));
                    self.browser.replace_index(&index);
                    self.cd.set_library(Arc::clone(&index));
                    self.library = Some(index);
                    if reloaded {
                        self.notify(ctx, "ライブラリを読み直しました");
                    }
                }
                LibraryEvent::Missing => {
                    self.load_state = LoadState::Missing;
                    if self.library.is_some() {
                        self.notify(ctx, "ライブラリが見つからないため、読み直せませんでした");
                    }
                }
                LibraryEvent::ReadFailed => {
                    self.load_state = LoadState::Failed;
                    self.notify(ctx, "ライブラリを読み込めませんでした");
                }
                LibraryEvent::WatchFailed => self.notify(ctx, "ライブラリの変更を監視できません"),
            }
        }
    }

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now() + NOTICE_TIME));
        ctx.request_repaint_after(NOTICE_TIME);
    }

    fn snapshot(&self) -> AppState {
        AppState {
            volume: self.player.volume(),
            queue: self.player.saved_queue(),
            position_ms: top_bar::ms(self.player.saved_position()),
            window: self.window.clone(),
            tab: self.browser.tab(),
            mini_mode: self.mini,
        }
    }

    fn schedule_save(&mut self) {
        if let Some(persistence) = &self.persistence {
            let revision = self.player.revision();
            if self.persisted_revision != revision {
                self.persisted_revision = revision;
                persistence.schedule(self.snapshot());
            } else if self.player.state() == PlayState::Playing {
                persistence.update_position(top_bar::ms(self.player.saved_position()));
            }
        }
    }

    fn remember_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(window) = frame.winit_window() else {
            return;
        };
        let Ok(pos) = window.outer_position() else {
            return;
        };
        if let Some(rect) = ctx.input(|input| input.viewport().inner_rect)
            && rect.width() >= MIN_WIDTH - 1.0
        {
            if !self.mini && rect.height() >= MIN_HEIGHT {
                self.full_height = rect.height();
            }
            self.window = Some(WindowRect {
                x: pos.x as f32,
                y: pos.y as f32,
                width: rect.width(),
                height: self.full_height,
            });
        }
    }

    fn toggle_mini(&mut self, ctx: &egui::Context) {
        self.mini = !self.mini;
        ctx.memory_mut(|memory| memory.surrender_focus(Browser::search_id()));
        let width = self
            .window
            .as_ref()
            .map_or(MIN_WIDTH, |window| window.width.max(MIN_WIDTH));
        let min = if self.mini { MINI_HEIGHT } else { MIN_HEIGHT };
        let height = if self.mini {
            MINI_HEIGHT
        } else {
            self.full_height
        };
        ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
        ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(Vec2::new(MIN_WIDTH, min)));
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(width, height)));
        ctx.send_viewport_cmd(ViewportCommand::Resizable(!self.mini));
    }

    fn top_action(&mut self, ctx: &egui::Context, action: TopAction) {
        match action {
            TopAction::OpenAlbum(id) => {
                if self.mini {
                    self.toggle_mini(ctx);
                }
                if let Some(index) = &self.library {
                    self.browser.open_album(index, id);
                }
            }
            TopAction::PickLibrary => self.pick_library(ctx),
            TopAction::Reload => self.reload(ctx),
            TopAction::ToggleMini => self.toggle_mini(ctx),
            TopAction::ToggleAlwaysOnTop => {
                self.settings.always_on_top = !self.settings.always_on_top;
                let level = if self.settings.always_on_top {
                    WindowLevel::AlwaysOnTop
                } else {
                    WindowLevel::Normal
                };
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
                self.save_settings(ctx);
            }
        }
    }

    fn save_settings(&mut self, ctx: &egui::Context) {
        if let Some(persistence) = &self.persistence {
            persistence.save_settings(&self.settings);
        } else {
            self.notify(ctx, "設定を保存できません");
        }
    }

    fn pick_library(&mut self, ctx: &egui::Context) {
        let directory = self
            .settings
            .library_path
            .as_ref()
            .and_then(|path| path.parent())
            .map(ToOwned::to_owned);
        if !self.desktop.pick_library(ctx, directory) {
            self.notify(ctx, "ファイル選択を開けません");
        }
    }

    fn reveal(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !self.desktop.reveal(ctx, path) {
            self.notify(ctx, "エクスプローラーで表示できません");
        }
    }

    fn footer(&self, ui: &mut Ui, rect: Rect) {
        let mut footer = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("status-footer")
                .max_rect(rect),
        );
        footer.horizontal_centered(|ui| {
            if let Some((message, _)) = &self.notice {
                theme::label(ui, message, theme::SMALL, theme::SECONDARY);
            } else if self.library.is_some() && self.browser.tab() != Tab::Cd {
                let (count, duration) = self.browser.summary();
                theme::label(
                    ui,
                    format!("{count} 曲・{}", theme::clock(duration)),
                    theme::SMALL,
                    theme::SECONDARY,
                );
            }
        });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.remember_window(ctx, frame);
        self.player.poll();
        self.library_events(ctx);
        if self.cd.poll(&mut self.player) {
            self.notify(ctx, "CD の候補を保存できませんでした");
        }
        if self.cd.absent() {
            self.browser.hide_cd();
        }
        if let Some(media_keys) = &mut self.media_keys
            && media_keys.poll(&mut self.player).is_none()
        {
            self.media_keys = None;
        }
        if let Some(notice) = self.player.take_notice() {
            self.notify(ctx, notice);
        }
        while let Some(event) = self.desktop.try_recv() {
            match event {
                DesktopEvent::LibrarySelected(path) => {
                    if let Some(path) = path {
                        self.settings.library_path = Some(path);
                        self.save_settings(ctx);
                        self.reload(ctx);
                    }
                }
                DesktopEvent::RevealFailed => self.notify(ctx, "エクスプローラーで表示できません"),
                DesktopEvent::PlaylistExported(Some(true)) => {
                    self.notify(ctx, "M3U8 に書き出しました")
                }
                DesktopEvent::PlaylistExported(Some(false)) => {
                    self.notify(ctx, "M3U8 に書き出せませんでした")
                }
                DesktopEvent::PlaylistExported(None) => {}
            }
        }
        if let Some(error) = self.persistence.as_ref().and_then(Persistence::take_error) {
            self.notify(
                ctx,
                match error {
                    SaveError::Playlists => "自作プレイリストを保存できませんでした",
                    SaveError::SettingsOrState => "設定または状態を保存できませんでした",
                },
            );
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, end)| Instant::now() >= *end)
        {
            self.notice = None;
        }
        if self.player.state() == PlayState::Playing {
            ctx.request_repaint_after(REPAINT_INTERVAL);
        }
        self.schedule_save();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let focused = self.browser.editing_name()
            || ctx.memory(|memory| memory.has_focus(Browser::search_id()));
        let keys = keys::read(&ctx, self.mini, focused, &mut self.player);
        if keys.toggle_mini {
            self.toggle_mini(&ctx);
        }
        egui::Frame::central_panel(ui.style())
            .inner_margin(egui::Margin::same(theme::MARGIN))
            .show(ui, |ui| {
                if let Some(action) =
                    self.top
                        .show(ui, &mut self.player, self.mini, self.settings.always_on_top)
                {
                    self.top_action(&ctx, action);
                }
                if !self.mini && ui.available_height() >= FOOTER {
                    let area = ui.available_rect_before_wrap();
                    let split = (area.bottom() - FOOTER).max(area.top());
                    let body = Rect::from_min_max(area.min, egui::pos2(area.right(), split));
                    let footer = Rect::from_min_max(egui::pos2(area.left(), split), area.max);
                    let mut body_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("browser-body")
                            .max_rect(body)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
                    match self.browser.show(
                        &mut body_ui,
                        self.library.as_deref(),
                        self.load_state,
                        keys,
                        &mut self.player,
                        &mut self.cd,
                    ) {
                        Some(BrowserAction::PickLibrary) => self.pick_library(&ctx),
                        Some(BrowserAction::Reveal(path)) => self.reveal(&ctx, path),
                        Some(BrowserAction::SavePlaylists(notice)) => {
                            if self.playlists_writable
                                && self.persistence.as_ref().is_some_and(|persistence| {
                                    persistence.save_playlists(&self.browser.playlists)
                                })
                            {
                                if let Some(notice) = notice {
                                    self.notify(&ctx, notice);
                                }
                            } else {
                                self.notify(&ctx, "自作プレイリストを保存できませんでした");
                            }
                        }
                        Some(BrowserAction::ExportPlaylist { name, contents }) => {
                            if !self.desktop.export_playlist(&ctx, &name, contents) {
                                self.notify(&ctx, "M3U8 に書き出せませんでした");
                            }
                        }
                        Some(BrowserAction::Notice(text)) => self.notify(&ctx, text),
                        None => {}
                    }
                    self.footer(ui, footer);
                    ui.advance_cursor_after_rect(area);
                }
            });
        if self.player.state() == PlayState::Playing {
            ctx.request_repaint_after(REPAINT_INTERVAL);
        }
        self.schedule_save();
    }

    fn on_exit(&mut self) {
        self.save_on_exit();
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_on_exit();
    }
}

impl App {
    fn save_on_exit(&mut self) {
        if let Some(mut persistence) = self.persistence.take() {
            persistence.finish(self.snapshot());
        }
    }
}

pub fn normal_height(window: Option<&WindowRect>) -> f32 {
    window
        .filter(|window| window.height.is_finite())
        .map_or(540.0, |window| window.height)
        .max(MIN_HEIGHT)
}
