//! 現在曲、シークと再生操作を上段にまとめる。

use std::time::Duration;

use eframe::egui::{self, FontId, Pos2, Rect, Sense, Ui, Vec2};
use egui_phosphor::regular as icon;
use gz_audio::{ItemId, PlayState, RepeatMode};
use gz_library::TrackId;

use super::theme::{self, ACCENT, SECONDARY, SMALL, SURFACE, TEXT, TITLE};
use crate::player::{Player, TrackDisplay};

pub const HEIGHT: f32 = 92.0;

pub enum TopAction {
    OpenAlbum(TrackId),
    PickLibrary,
    Reload,
    ToggleAlwaysOnTop,
    ToggleMini,
}

#[derive(Default)]
pub struct TopBar {
    drag: Option<(ItemId, Duration)>,
}

impl TopBar {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        player: &mut Player,
        mini: bool,
        always_on_top: bool,
    ) -> Option<TopAction> {
        let track = player.current_display();
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), HEIGHT), Sense::hover());
        let action = metadata(
            ui,
            band(rect, 0.0, 36.0),
            track.as_ref(),
            mini,
            always_on_top,
        );
        self.seek(ui, band(rect, 37.0, 19.0), player);
        let mut controls_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("transport-buttons")
                .max_rect(band(rect, 61.0, 31.0)),
        );
        controls_ui.horizontal_centered(|ui| controls(ui, player));
        action
    }

    fn seek(&mut self, ui: &mut Ui, rect: Rect, player: &mut Player) {
        let active = player.active_id();
        let duration = player.duration();
        if self.drag.is_some_and(|(id, _)| Some(id) != active) {
            self.drag = None;
        }
        let bar = Rect::from_min_max(
            rect.min + Vec2::new(47.0, 0.0),
            rect.max - Vec2::new(52.0, 0.0),
        );
        let enabled = active.is_some() && duration.is_some_and(|duration| !duration.is_zero());
        let response = ui.interact(
            bar,
            ui.scope_id().with("seek"),
            if enabled {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            },
        );
        if let (Some(id), Some(duration), Some(pos)) =
            (active, duration, response.interact_pointer_pos())
            && enabled
        {
            let part = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
            let position = duration.mul_f64(f64::from(part));
            if response.clicked() || response.drag_stopped() {
                self.drag = None;
                player.seek(position);
            } else if response.is_pointer_button_down_on() {
                self.drag = Some((id, position));
            }
        }
        if response.drag_stopped()
            && let Some((_, position)) = self.drag.take()
        {
            player.seek(position);
        }
        if !response.is_pointer_button_down_on() && !response.drag_stopped() {
            self.drag = None;
        }
        let position = self
            .drag
            .map_or_else(|| player.position(), |(_, position)| position);
        let fraction = duration.filter(|d| !d.is_zero()).map_or(0.0, |duration| {
            (position.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0) as f32
        });
        let thickness = if enabled && (response.hovered() || self.drag.is_some()) {
            7.0
        } else {
            4.0
        };
        let line = Rect::from_center_size(bar.center(), Vec2::new(bar.width(), thickness));
        ui.painter().rect_filled(line, 2.0, SURFACE);
        if fraction > 0.0 {
            ui.painter().rect_filled(
                Rect::from_min_size(line.min, Vec2::new(line.width() * fraction, thickness)),
                2.0,
                ACCENT,
            );
        }
        let elapsed = theme::clock(ms(position));
        let left = Rect::from_min_max(rect.min, Pos2::new(bar.left() - 5.0, rect.bottom()));
        theme::paint_text(
            ui,
            left,
            &elapsed,
            FontId::monospace(SMALL),
            SECONDARY,
            true,
        );
        let remaining = duration.map_or_else(
            || "—".into(),
            |duration| format!("−{}", theme::clock(ms(duration.saturating_sub(position)))),
        );
        let right = Rect::from_min_max(Pos2::new(bar.right() + 5.0, rect.top()), rect.max);
        theme::paint_text(
            ui,
            right,
            &remaining,
            FontId::monospace(SMALL),
            SECONDARY,
            true,
        );
        if enabled {
            response.on_hover_text("再生位置を移動");
        }
    }
}

fn metadata(
    ui: &mut Ui,
    rect: Rect,
    track: Option<&TrackDisplay>,
    mini: bool,
    always_on_top: bool,
) -> Option<TopAction> {
    let text_area = Rect::from_min_max(rect.min, rect.max - Vec2::new(62.0, 0.0));
    let title = band(text_area, 0.0, 19.0);
    let subtitle = band(text_area, 19.0, 17.0);
    let name = track.map_or("曲が選ばれていません", |track| {
        track.title.as_str()
    });
    if theme::paint_text(ui, title, name, FontId::proportional(TITLE), TEXT, false) {
        ui.interact(title, ui.scope_id().with("title"), Sense::hover())
            .on_hover_text(name);
    }
    let mut action = None;
    if let Some(track) = track {
        let details = format!(
            "{} — {}",
            track.artist.as_deref().unwrap_or("アーティスト不明"),
            track.album.as_deref().unwrap_or("アルバム不明")
        );
        let response = ui.interact(
            subtitle,
            ui.scope_id().with("current-album"),
            if track.library_id.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let clipped = theme::paint_text(
            ui,
            subtitle,
            &details,
            FontId::proportional(SMALL),
            if response.hovered() { TEXT } else { SECONDARY },
            false,
        );
        if let Some(id) = track.library_id {
            if response.clicked() {
                action = Some(TopAction::OpenAlbum(id));
            }
            response.on_hover_text(if clipped {
                format!("{details}\nアルバムを開く")
            } else {
                "アルバムを開く".into()
            });
        } else if clipped {
            response.on_hover_text(details);
        }
    }

    let button_rect = Rect::from_min_max(Pos2::new(text_area.right() + 4.0, rect.top()), rect.max);
    let mut buttons = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("window-buttons")
            .max_rect(button_rect),
    );
    buttons.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 1.0;
        let (symbol, tip) = if mini {
            (icon::CORNERS_OUT, "通常表示に戻る")
        } else {
            (icon::CORNERS_IN, "ミニモード")
        };
        if theme::icon_button(ui, symbol, tip, 15.0, mini).clicked() {
            action = Some(TopAction::ToggleMini);
        }
        let response = theme::icon_button(ui, icon::DOTS_THREE, "メニュー", 16.0, false);
        egui::Popup::menu(&response).show(|ui| {
            for (label, command) in [
                ("ライブラリの場所…", TopAction::PickLibrary),
                ("読み直す", TopAction::Reload),
                (
                    if always_on_top {
                        "✓ 常に最前面"
                    } else {
                        "常に最前面"
                    },
                    TopAction::ToggleAlwaysOnTop,
                ),
                (
                    if mini {
                        "✓ ミニモード"
                    } else {
                        "ミニモード"
                    },
                    TopAction::ToggleMini,
                ),
            ] {
                if ui.button(label).on_hover_text(label).clicked() {
                    action = Some(command);
                    ui.close();
                }
            }
        });
    });
    action
}

fn controls(ui: &mut Ui, player: &mut Player) {
    let playing = player.state() == PlayState::Playing;
    let enabled = player.transport_ready();
    ui.spacing_mut().item_spacing.x = 2.0;
    if theme::icon_button(
        ui,
        icon::SHUFFLE,
        "シャッフル",
        15.0,
        player.queue().shuffle(),
    )
    .clicked()
    {
        player.toggle_shuffle();
    }
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_centered(|ui| {
            if theme::icon_button(ui, icon::SKIP_BACK, "前へ", 15.0, false).clicked() {
                player.previous();
            }
            let (symbol, text) = if playing {
                (icon::PAUSE, "一時停止")
            } else {
                (icon::PLAY, "再生")
            };
            if theme::icon_button(ui, symbol, text, 21.0, playing).clicked() {
                player.toggle_play();
            }
            if theme::icon_button(ui, icon::SKIP_FORWARD, "次へ", 15.0, false).clicked() {
                player.next();
            }
        });
    });
    let (symbol, tip) = match player.queue().repeat() {
        RepeatMode::Off => (icon::REPEAT, "リピートなし"),
        RepeatMode::All => (icon::REPEAT, "全体をリピート"),
        RepeatMode::One => (icon::REPEAT_ONCE, "1 曲をリピート"),
    };
    if theme::icon_button(
        ui,
        symbol,
        tip,
        15.0,
        player.queue().repeat() != RepeatMode::Off,
    )
    .clicked()
    {
        player.cycle_repeat();
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let mut volume = player.volume();
        let slider = ui.add(egui::Slider::new(&mut volume, 0.0..=1.0).show_value(false));
        let muted = volume == 0.0;
        let speaker = theme::icon_button(
            ui,
            if muted {
                icon::SPEAKER_X
            } else {
                icon::SPEAKER_HIGH
            },
            if muted {
                "ミュート解除"
            } else {
                "ミュート"
            },
            15.0,
            muted,
        );
        if slider.hovered() || speaker.hovered() {
            let steps: f32 = ui.input(|input| {
                input
                    .events
                    .iter()
                    .filter_map(|event| match event {
                        egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => {
                            Some(delta.y.signum())
                        }
                        _ => None,
                    })
                    .sum()
            });
            volume = (volume + steps * 0.02).clamp(0.0, 1.0);
        }
        player.set_volume(volume);
        slider.on_hover_text(format!("音量 {:.0}%", volume * 100.0));
        if speaker.clicked() {
            player.toggle_mute();
        }
    });
}

fn band(rect: Rect, top: f32, height: f32) -> Rect {
    Rect::from_min_size(
        rect.min + Vec2::new(0.0, top),
        Vec2::new(rect.width(), height),
    )
}

pub fn ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
