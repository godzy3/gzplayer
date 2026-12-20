//! ミニプレイヤーの操作と液晶表示。

mod paint;
mod spectrum;

use std::time::Duration;

use eframe::egui::{
    self, Color32, FontId, PointerButton, Pos2, Rect, Response, Role, Sense, Ui, Vec2,
    ViewportCommand, WidgetInfo, pos2, vec2,
};
use egui_phosphor::regular as icon;
use gz_audio::{ItemId, PlayState, RepeatMode, SPECTRUM_SAMPLES};

use super::{theme, top_bar};
use crate::player::Player;

pub const SIZE: Vec2 = vec2(340.0, 94.0);
const FRAME_TIME: f64 = 1.0 / 30.0;

pub enum Action {
    Normal,
    Pin,
}

#[derive(Default)]
pub struct Mini {
    seek: Option<(ItemId, Duration)>,
    track: Option<ItemId>,
    title: String,
    marquee_time: f64,
    fft: spectrum::Fft,
    bars: spectrum::Bars,
    last_tick: Option<f64>,
}

impl Mini {
    pub fn show(&mut self, ui: &mut Ui, player: &mut Player, pinned: bool) -> Option<Action> {
        let (rect, background) = ui.allocate_exact_size(SIZE, Sense::drag());
        let origin = rect.min;
        let area = |x, y, w, h| Rect::from_min_size(origin + vec2(x, y), vec2(w, h));
        let center = |x, y, w, h| Rect::from_center_size(origin + vec2(x, y), vec2(w, h));
        let lcd = area(8.0, 8.0, 306.0, 46.0);
        let lcd_response =
            ui.interact(lcd, ui.scope_id().with("mini-lcd"), Sense::click_and_drag());
        let transport = player.transport_ready();
        let [
            close,
            normal,
            pin,
            prev,
            play,
            next,
            shuffle,
            repeat,
            speaker,
        ] = [
            ("close", area(319.0, 8.0, 14.0, 14.0), true),
            ("normal", area(319.0, 24.0, 14.0, 14.0), true),
            ("pin", area(319.0, 40.0, 14.0, 14.0), true),
            ("prev", center(21.0, 74.0, 24.0, 24.0), transport),
            ("play", center(52.0, 74.0, 32.0, 32.0), transport),
            ("next", center(83.0, 74.0, 24.0, 24.0), transport),
            ("shuffle", center(243.0, 74.0, 20.0, 20.0), true),
            ("repeat", center(266.0, 74.0, 20.0, 20.0), true),
            ("speaker", center(285.0, 74.0, 14.0, 20.0), true),
        ]
        .map(|(id, rect, enabled)| {
            ui.interact(
                rect,
                ui.scope_id().with(("mini", id)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            )
        });
        let seek_track = center(166.0, 74.0, 120.0, 6.0);
        let volume_track = center(316.0, 74.0, 32.0, 6.0);
        let seek_hit = seek_track.expand2(vec2(5.0, 8.0));
        let volume_hit = volume_track.expand2(vec2(4.0, 8.0));

        let blank_drag = background.drag_started_by(PointerButton::Primary)
            && ui
                .input(|input| input.pointer.press_origin())
                .is_some_and(|pos| {
                    ![lcd, seek_hit, volume_hit]
                        .into_iter()
                        .any(|rect| rect.contains(pos))
                        && ![
                            &close, &normal, &pin, &prev, &play, &next, &shuffle, &repeat, &speaker,
                        ]
                        .into_iter()
                        .any(|response| response.rect.contains(pos))
                });
        if lcd_response.drag_started_by(PointerButton::Primary) || blank_drag {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if close.clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
        if prev.clicked() {
            player.previous();
        }
        if play.clicked() {
            player.toggle_play();
        }
        if next.clicked() {
            player.next();
        }
        if shuffle.clicked() {
            player.toggle_shuffle();
        }
        if repeat.clicked() {
            player.cycle_repeat();
        }
        if speaker.clicked() {
            player.toggle_mute();
        }

        paint::body(ui.painter(), rect);
        paint::screen(ui.painter(), lcd);
        let mut hint = None;
        let playing = player.state() == PlayState::Playing;
        let (play_icon, play_label) = if playing {
            (icon::PAUSE, "一時停止")
        } else {
            (icon::PLAY, "再生")
        };
        let shuffling = player.queue().shuffle();
        let (repeat_icon, repeat_label) = match player.queue().repeat() {
            RepeatMode::Off => (icon::REPEAT, "リピート: オフ"),
            RepeatMode::All => (icon::REPEAT, "リピート: 全曲"),
            RepeatMode::One => (icon::REPEAT_ONCE, "リピート: 1 曲"),
        };
        for (response, symbol, label, font, face, enabled) in [
            (&close, icon::X, "閉じる", 10.0, Some((3.0, false)), true),
            (
                &normal,
                icon::CORNERS_OUT,
                "通常表示に戻る",
                10.0,
                Some((3.0, false)),
                true,
            ),
            (
                &pin,
                icon::PUSH_PIN,
                if pinned {
                    "常に最前面: オン"
                } else {
                    "常に最前面: オフ"
                },
                10.0,
                Some((3.0, pinned)),
                true,
            ),
            (
                &prev,
                icon::SKIP_BACK,
                "前へ",
                14.0,
                Some((12.0, false)),
                transport,
            ),
            (
                &play,
                play_icon,
                play_label,
                19.0,
                Some((16.0, playing)),
                transport,
            ),
            (
                &next,
                icon::SKIP_FORWARD,
                "次へ",
                14.0,
                Some((12.0, false)),
                transport,
            ),
            (
                &shuffle,
                icon::SHUFFLE,
                if shuffling {
                    "シャッフル: オン"
                } else {
                    "シャッフル: オフ"
                },
                13.0,
                Some((4.0, false)),
                true,
            ),
            (
                &repeat,
                repeat_icon,
                repeat_label,
                13.0,
                Some((4.0, false)),
                true,
            ),
            (
                &speaker,
                if player.volume() == 0.0 {
                    icon::SPEAKER_X
                } else {
                    icon::SPEAKER_HIGH
                },
                "ミュート切り替え",
                12.0,
                None,
                true,
            ),
        ] {
            response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
            if response.hovered() {
                hint = Some(label.to_owned());
            }
            if let Some((radius, lit)) = face {
                paint::button(
                    ui.painter(),
                    response.rect,
                    radius,
                    lit,
                    response.hovered(),
                    response.is_pointer_button_down_on(),
                );
            }
            if !paint::transport(ui.painter(), response.rect.center(), symbol, enabled) {
                glyph(ui, response.rect.center(), symbol, font, enabled);
            }
        }
        paint::lamp(ui.painter(), origin + vec2(243.0, 88.0), shuffling);
        paint::lamp(
            ui.painter(),
            origin + vec2(266.0, 88.0),
            player.queue().repeat() != RepeatMode::Off,
        );
        let (position, seek_hint) = self.seek(ui, player, seek_track, seek_hit);
        let volume_hint = volume(ui, player, volume_track, volume_hit, &speaker);
        let hint = seek_hint.or(volume_hint).or(hint);

        let track = player.current_display();
        let title = track.as_ref().map_or("曲が選ばれていません", |track| {
            track.title.as_str()
        });
        self.tick(ui, player, title);
        paint::clock(
            ui.painter(),
            area(12.0, 8.0, 56.0, 46.0),
            &theme::clock(top_bar::ms(position)),
        );
        self.marquee(ui, area(74.0, 13.0, 168.0, 19.0), title);
        let detail = hint.or_else(|| {
            track.map(|track| {
                format!(
                    "{} — {}",
                    track.artist.as_deref().unwrap_or("アーティスト不明"),
                    track.album.as_deref().unwrap_or("アルバム不明")
                )
            })
        });
        if let Some(detail) = detail {
            theme::paint_text(
                ui,
                area(74.0, 32.0, 168.0, 16.0),
                &detail,
                FontId::proportional(11.0),
                paint::LCD_DIM,
                false,
            );
        }
        paint::spectrum(ui.painter(), origin + vec2(248.0, 47.0), &self.bars);

        if normal.clicked() || lcd_response.double_clicked() {
            Some(Action::Normal)
        } else if pin.clicked() {
            Some(Action::Pin)
        } else {
            None
        }
    }

    fn seek(
        &mut self,
        ui: &Ui,
        player: &mut Player,
        track: Rect,
        hit: Rect,
    ) -> (Duration, Option<String>) {
        let active = player
            .active_id()
            .zip(player.duration().filter(|duration| !duration.is_zero()));
        if self.seek.map(|(id, _)| id) != player.active_id() {
            self.seek = None;
        }
        let response = ui.interact(
            hit,
            ui.scope_id().with("mini-seek"),
            if active.is_some() {
                Sense::click_and_drag()
            } else {
                Sense::hover()
            },
        );
        let pointer = response
            .interact_pointer_pos()
            .or_else(|| ui.input(|input| input.pointer.hover_pos()));
        let target = active
            .zip(pointer)
            .map(|((id, duration), pos)| (id, duration.mul_f64(f64::from(fraction(track, pos)))));
        if response.clicked() || response.drag_stopped() {
            if let Some((_, time)) = target.or(self.seek) {
                player.seek(time);
            }
            self.seek = None;
        } else if response.is_pointer_button_down_on() {
            self.seek = target;
        } else {
            self.seek = None;
        }
        let position = self
            .seek
            .map_or_else(|| player.position(), |(_, time)| time);
        let progress = player
            .duration()
            .filter(|duration| !duration.is_zero())
            .map_or(0.0, |duration| {
                (position.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0) as f32
            });
        paint::slider(
            ui.painter(),
            track,
            vec2(10.0, 14.0),
            progress,
            response.hovered(),
            self.seek.is_some(),
        );
        let hint = if response.hovered() || self.seek.is_some() {
            Some(target.map_or_else(
                || "再生位置".to_owned(),
                |(_, time)| format!("{} へ移動", theme::clock(top_bar::ms(time))),
            ))
        } else {
            None
        };
        (position, hint)
    }

    fn tick(&mut self, ui: &Ui, player: &Player, title: &str) {
        let (now, minimized) =
            ui.input(|input| (input.time, input.viewport().minimized == Some(true)));
        let playing = player.state() == PlayState::Playing;
        if self.track != player.active_id() || self.title != title {
            self.track = player.active_id();
            if self.title != title {
                self.title.clear();
                self.title.push_str(title);
            }
            self.bars = spectrum::Bars::default();
            self.marquee_time = 0.0;
        }
        if minimized || player.state() == PlayState::Stopped || (!playing && !self.bars.moving()) {
            self.last_tick = None;
            if player.state() == PlayState::Stopped {
                self.bars = spectrum::Bars::default();
                self.marquee_time = 0.0;
            }
            return;
        }
        let elapsed = self.last_tick.map_or(FRAME_TIME, |last| now - last);
        if elapsed >= FRAME_TIME - 0.000_001 {
            let dt = elapsed.min(0.1);
            self.last_tick = Some(now);
            let mut targets = [0.0; spectrum::BANDS];
            if playing {
                let mut samples = [0.0; SPECTRUM_SAMPLES];
                if let Some(rate) = player.spectrum(&mut samples) {
                    targets = self.fft.levels(&samples, rate);
                }
                self.marquee_time += dt;
            }
            self.bars.update(targets, dt as f32);
        }
        if (playing || self.bars.moving())
            && let Some(last) = self.last_tick
        {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64((last + FRAME_TIME - now).max(0.0)));
        }
    }

    fn marquee(&self, ui: &Ui, rect: Rect, title: &str) {
        let job = egui::text::LayoutJob::simple_singleline(
            title.to_owned(),
            FontId::proportional(13.0),
            paint::LCD,
        );
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        let width = galley.size().x;
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let y = rect.center().y - galley.size().y / 2.0;
        if width <= rect.width() {
            painter.galley(pos2(rect.left(), y), galley, paint::LCD);
        } else {
            let period = (width + 40.0) / 30.0;
            let scroll =
                (self.marquee_time % (2.0 + f64::from(period)) - 2.0).max(0.0) as f32 * 30.0;
            let x = rect.left() - scroll;
            painter.galley(pos2(x, y), galley.clone(), paint::LCD);
            painter.galley(pos2(x + width + 40.0, y), galley, paint::LCD);
        }
    }
}

fn glyph(ui: &Ui, center: Pos2, symbol: &str, size: f32, enabled: bool) {
    let color = if enabled {
        paint::INK
    } else {
        paint::INK.gamma_multiply(0.38)
    };
    let galley = ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(
            symbol.to_owned(),
            FontId::proportional(size),
            Color32::PLACEHOLDER,
        )
    });
    let origin = center - galley.mesh_bounds.center().to_vec2();
    ui.painter().galley(
        origin + vec2(0.0, 1.0),
        galley.clone(),
        Color32::from_black_alpha(200),
    );
    ui.painter().galley(origin, galley, color);
}

fn fraction(track: Rect, position: Pos2) -> f32 {
    ((position.x - track.left()) / track.width()).clamp(0.0, 1.0)
}

fn volume(
    ui: &Ui,
    player: &mut Player,
    track: Rect,
    hit: Rect,
    speaker: &Response,
) -> Option<String> {
    let response = ui.interact(
        hit,
        ui.scope_id().with("mini-volume"),
        Sense::click_and_drag(),
    );
    if (response.is_pointer_button_down_on() || response.clicked() || response.drag_stopped())
        && let Some(pos) = response.interact_pointer_pos()
    {
        player.set_volume(fraction(track, pos));
    }
    let hovered = response.hovered() || speaker.hovered();
    if hovered {
        let scroll = ui.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => {
                        Some(delta.y.signum())
                    }
                    _ => None,
                })
                .sum::<f32>()
        });
        if scroll != 0.0 {
            player.set_volume(player.volume() + scroll * 0.02);
        }
    }
    paint::slider(
        ui.painter(),
        track,
        vec2(8.0, 12.0),
        player.volume(),
        response.hovered(),
        response.is_pointer_button_down_on(),
    );
    (hovered || response.dragged()).then(|| format!("音量 {:.0}%", player.volume() * 100.0))
}
