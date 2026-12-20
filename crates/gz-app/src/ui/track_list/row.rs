//! 一覧の行の描画と曲のコンテキストメニュー。

use eframe::egui::{self, FontId, Pos2, Rect, Ui, Vec2};
use egui_phosphor::regular as icon;
use gz_library::{LibraryIndex, TrackId};

use super::super::theme::{self, ACCENT, BODY, DISABLED, SECONDARY, SMALL, TEXT};
use super::{ListAction, Row, TrackSubtitle};
use crate::player::PlayItem;

pub(super) fn paint_row(
    ui: &Ui,
    index: &LibraryIndex,
    row: &Row,
    response: egui::Response,
    i: usize,
    playing: Option<TrackId>,
) -> Option<ListAction> {
    let rect = response.rect.shrink2(Vec2::new(6.0, 0.0));
    let mut action = None;
    let tooltip = match row {
        Row::Album(id) => {
            let album = &index.albums()[*id];
            let subtitle = album.year.map_or_else(
                || album.artist.clone(),
                |year| format!("{}・{year}", album.artist),
            );
            let count = format!("{} 曲", album.track_ids.len());
            text_lines(
                ui,
                rect,
                &album.name,
                Some(&subtitle),
                TEXT,
                SECONDARY,
                &count,
            )
            .then(|| format!("{}\n{subtitle}", album.name))
        }
        Row::Artist(id) => {
            let artist = &index.artists()[*id];
            let count = format!("{} 枚", artist.albums.len());
            text_lines(ui, rect, &artist.name, None, TEXT, SECONDARY, &count)
                .then(|| artist.name.clone())
        }
        Row::Playlist {
            index: id,
            depth,
            folder,
        } => {
            let playlist = &index.playlists()[*id];
            let indent = (*depth as f32 * 12.0).min(rect.width() * 0.35);
            let rect = Rect::from_min_max(rect.min + Vec2::new(indent, 0.0), rect.max);
            let count = if *folder {
                String::new()
            } else {
                format!("{} 曲", playlist.track_ids.len())
            };
            let color = if *folder { SECONDARY } else { TEXT };
            text_lines(ui, rect, &playlist.name, None, color, SECONDARY, &count)
                .then(|| playlist.name.clone())
        }
        Row::Heading(name) => theme::paint_text(
            ui,
            rect,
            name,
            FontId::proportional(SMALL),
            SECONDARY,
            false,
        )
        .then(|| name.clone()),
        Row::Track {
            id,
            numbered,
            subtitle,
        } => {
            let track = index.track(*id)?;
            let artist = track.artist.as_deref().unwrap_or("アーティスト不明");
            let subtitle = match subtitle {
                TrackSubtitle::None => None,
                TrackSubtitle::Artist => Some(artist.to_owned()),
                TrackSubtitle::ArtistAlbum => Some(format!(
                    "{artist} — {}",
                    track.album.as_deref().unwrap_or("アルバム不明")
                )),
            };
            let is_playing = Some(*id) == playing;
            let queueable = PlayItem::can_queue(index, track);
            let (color, muted) = if !queueable {
                (DISABLED, DISABLED)
            } else if is_playing {
                (ACCENT, SECONDARY)
            } else {
                (TEXT, SECONDARY)
            };
            if *numbered {
                let number = if is_playing {
                    icon::PLAY.to_owned()
                } else {
                    track
                        .track_number
                        .filter(|&n| n > 0)
                        .map_or_else(String::new, |n| n.to_string())
                };
                let number_rect =
                    Rect::from_min_max(rect.min, Pos2::new(rect.left() + 20.0, rect.bottom()));
                theme::paint_text(
                    ui,
                    number_rect,
                    &number,
                    FontId::proportional(SMALL),
                    color,
                    true,
                );
            }
            let indent = if *numbered { 27.0 } else { 0.0 };
            let title_rect = Rect::from_min_max(rect.min + Vec2::new(indent, 0.0), rect.max);
            let time = track
                .duration_ms
                .map_or_else(|| "—".to_owned(), theme::clock);
            let clipped = text_lines(
                ui,
                title_rect,
                &track.name,
                subtitle.as_deref(),
                color,
                muted,
                &time,
            );

            response.context_menu(|ui| {
                for (label, enabled, operation) in [
                    ("再生", queueable, ListAction::Play(i)),
                    (
                        "次に再生",
                        queueable,
                        ListAction::Append { row: i, next: true },
                    ),
                    (
                        "キューの最後に追加",
                        queueable,
                        ListAction::Append {
                            row: i,
                            next: false,
                        },
                    ),
                    (
                        "アルバムを開く",
                        index.album_of(*id).is_some(),
                        ListAction::OpenAlbum(*id),
                    ),
                ] {
                    if ui
                        .add_enabled(enabled, egui::Button::new(label))
                        .on_disabled_hover_text("この操作は使えません")
                        .on_hover_text(label)
                        .clicked()
                    {
                        action = Some(operation);
                        ui.close();
                    }
                }
                if track.artist.is_some()
                    && ui
                        .button("アーティストを開く")
                        .on_hover_text("アーティストのアルバム一覧を表示")
                        .clicked()
                {
                    action = Some(ListAction::OpenArtist(*id));
                    ui.close();
                }
                if let Some(path) = &track.location
                    && ui
                        .button("エクスプローラーで表示")
                        .on_hover_text("この曲のファイルを選択して表示")
                        .clicked()
                {
                    action = Some(ListAction::Reveal(path.clone()));
                    ui.close();
                }
            });

            let mut tip = if clipped {
                format!(
                    "{}\n{}",
                    track.name,
                    subtitle.as_deref().unwrap_or_default()
                )
                .trim_end()
                .to_owned()
            } else {
                String::new()
            };
            if !queueable {
                if !tip.is_empty() {
                    tip.push('\n');
                }
                tip.push_str(if track.playable {
                    "曲を識別できないため再生できません"
                } else {
                    "保護された曲なので再生できません"
                });
            }
            (!tip.is_empty()).then_some(tip)
        }
    };
    if let Some(text) = tooltip {
        response.on_hover_text(text);
    }
    action
}

fn text_lines(
    ui: &Ui,
    rect: Rect,
    title: &str,
    subtitle: Option<&str>,
    color: egui::Color32,
    secondary: egui::Color32,
    right: &str,
) -> bool {
    let font = FontId::proportional(SMALL);
    let right_width = ui.fonts_mut(|fonts| {
        fonts
            .layout_no_wrap(right.to_owned(), font.clone(), secondary)
            .size()
            .x
    });
    let left = Rect::from_min_max(
        rect.min,
        Pos2::new(rect.right() - right_width - 6.0, rect.bottom()),
    );
    let title_rect = if subtitle.is_some() {
        Rect::from_min_max(left.min, Pos2::new(left.right(), left.center().y + 1.0))
    } else {
        left
    };
    let title_elided = theme::paint_text(
        ui,
        title_rect,
        title,
        FontId::proportional(BODY),
        color,
        false,
    );
    let subtitle_elided = subtitle.is_some_and(|text| {
        let rect = Rect::from_min_max(Pos2::new(left.left(), left.center().y), left.max);
        theme::paint_text(
            ui,
            rect,
            text,
            FontId::proportional(SMALL),
            secondary,
            false,
        )
    });
    if !right.is_empty() {
        theme::paint_text(ui, rect, right, font, secondary, true);
    }
    title_elided || subtitle_elided
}
