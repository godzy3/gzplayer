//! 通常表示とミニプレイヤーの窓の切り替えと位置の復元。

use eframe::egui::{self, Pos2, Vec2, ViewportBuilder, ViewportCommand, WindowLevel, vec2};

use crate::settings::{AppState, Settings, WindowPosition, WindowRect};

use super::mini;

const MIN_NORMAL: Vec2 = vec2(300.0, 200.0);

pub fn viewport(state: &AppState, settings: &Settings) -> ViewportBuilder {
    let mut viewport =
        ViewportBuilder::default().with_window_level(level(state.mini_mode, settings));
    // 窓とタスクバーのアイコン。exe のアイコンは build.rs で埋め込む。
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon256.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    if state.mini_mode {
        viewport
            .with_inner_size(mini::SIZE)
            .with_min_inner_size(mini::SIZE)
            .with_max_inner_size(mini::SIZE)
            .with_decorations(false)
            .with_resizable(false)
    } else {
        viewport
            .with_inner_size(normal_size(state.window.as_ref()))
            .with_min_inner_size(MIN_NORMAL)
            .with_clamp_size_to_monitor_size(true)
    }
}

pub fn level(mini: bool, settings: &Settings) -> WindowLevel {
    if if mini {
        settings.mini_always_on_top
    } else {
        settings.always_on_top
    } {
        WindowLevel::AlwaysOnTop
    } else {
        WindowLevel::Normal
    }
}

pub struct Windows {
    pub mini: bool,
    pub normal: Option<WindowRect>,
    pub mini_position: Option<WindowPosition>,
    // モード変更の装飾・サイズが反映されてから位置を補正する。
    restore: bool,
    normal_outer_width: Option<f32>,
    normal_maximized: bool,
}

impl Windows {
    pub fn new(state: &AppState) -> Self {
        Self {
            mini: state.mini_mode,
            normal: state.window.clone(),
            mini_position: state.mini_position,
            restore: true,
            normal_outer_width: None,
            normal_maximized: false,
        }
    }

    pub fn switch(&mut self, ctx: &egui::Context, settings: &Settings) {
        self.mini = !self.mini;
        self.restore = true;
        ctx.send_viewport_cmd(ViewportCommand::Resizable(true));
        if self.mini {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        ctx.send_viewport_cmd(ViewportCommand::Decorations(!self.mini));
        if self.mini {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(mini::SIZE));
            ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(mini::SIZE));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(mini::SIZE));
            ctx.send_viewport_cmd(ViewportCommand::Resizable(false));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::MaxInnerSize(Vec2::INFINITY));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(MIN_NORMAL));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(normal_size(
                self.normal.as_ref(),
            )));
        }
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level(self.mini, settings)));
    }

    pub fn update(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(window) = frame.winit_window() else {
            return;
        };
        if window.is_minimized() == Some(true) {
            return;
        }
        let Ok(position) = window.outer_position() else {
            return;
        };
        let scale = window.scale_factor() as f32 * ctx.zoom_factor();
        let outer = window.outer_size();
        let inner = window.inner_size();
        let width = inner.width as f32 / scale;
        let height = inner.height as f32 / scale;
        if std::mem::take(&mut self.restore) {
            corners(frame, self.mini);
            let normal = self.normal.as_ref().map(|rect| WindowPosition {
                x: rect.x,
                y: rect.y,
            });
            let saved = if self.mini {
                self.mini_position.or(normal)
            } else {
                normal
            };
            if let Some(saved) = saved.filter(|p| p.x.is_finite() && p.y.is_finite()) {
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
                    let target_scale = monitor.scale_factor() as f32 * ctx.zoom_factor();
                    let size = if self.mini {
                        mini::SIZE
                    } else {
                        normal_size(self.normal.as_ref())
                    };
                    let border = vec2(
                        outer.width.saturating_sub(inner.width) as f32,
                        outer.height.saturating_sub(inner.height) as f32,
                    ) / scale;
                    let extent = (size + border) * target_scale;
                    if !self.mini {
                        let limit =
                            vec2(screen.width as f32, screen.height as f32) / target_scale - border;
                        if size.x > limit.x || size.y > limit.y {
                            ctx.send_viewport_cmd(ViewportCommand::InnerSize(
                                size.min(limit).max(MIN_NORMAL),
                            ));
                        }
                    }
                    let mut x = saved.x;
                    if self.mini && self.mini_position.is_none() {
                        let normal_width = self
                            .normal_outer_width
                            .unwrap_or(normal_size(self.normal.as_ref()).x * target_scale);
                        x += normal_width - extent.x;
                    }
                    let x = x.clamp(
                        origin.x as f32,
                        origin.x as f32 + (screen.width as f32 - extent.x).max(0.0),
                    );
                    let y = saved.y.clamp(
                        origin.y as f32,
                        origin.y as f32 + (screen.height as f32 - extent.y).max(0.0),
                    );
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(Pos2::new(
                        x / scale,
                        y / scale,
                    )));
                }
            }
            if !self.mini && self.normal_maximized {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            // コマンド適用後の位置を読み取るため、もう一度呼んでもらう。
            ctx.request_repaint();
        } else if self.mini {
            if (width - mini::SIZE.x).abs() <= 1.0 && (height - mini::SIZE.y).abs() <= 1.0 {
                self.mini_position = Some(WindowPosition {
                    x: position.x as f32,
                    y: position.y as f32,
                });
            }
        } else {
            self.normal_maximized = window.is_maximized();
            self.normal_outer_width = Some(outer.width as f32);
            if !self.normal_maximized && height >= MIN_NORMAL.y - 1.0 && width >= MIN_NORMAL.x - 1.0
            {
                self.normal = Some(WindowRect {
                    x: position.x as f32,
                    y: position.y as f32,
                    width,
                    height,
                });
            }
        }
    }
}

fn normal_size(window: Option<&WindowRect>) -> Vec2 {
    let size = window.map_or(vec2(360.0, 540.0), |window| {
        vec2(window.width, window.height)
    });
    vec2(
        if size.x.is_finite() { size.x } else { 360.0 },
        if size.y.is_finite() { size.y } else { 540.0 },
    )
    .max(MIN_NORMAL)
}

fn corners(frame: &eframe::Frame, mini: bool) {
    use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DEFAULT, DWMWCP_ROUND, DwmSetWindowAttribute,
        },
    };

    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let preference = if mini { DWMWCP_ROUND } else { DWMWCP_DEFAULT };
    // eframe が所有する HWND と、呼び出しの間だけ有効な設定値を渡す。
    let _ = unsafe {
        DwmSetWindowAttribute(
            HWND(handle.hwnd.get() as *mut _),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const preference).cast(),
            std::mem::size_of_val(&preference) as u32,
        )
    };
}
