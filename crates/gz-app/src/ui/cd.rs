//! CD のドライブ選択、見出しと曲一覧。

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui::{self, FontId, Pos2, Rect, Ui, Vec2};
use egui_phosphor::regular as icon;
use gz_audio::PlayState;
use gz_cd::{DiscMetadata, MetadataSource};
use gz_library::LibraryIndex;

use super::keys::Keys;
use super::theme::{self, ACCENT, BODY, SECONDARY, SMALL, TEXT, TITLE};
use super::top_bar::ms;
use super::track_list::{self, ListAction, Row, Rows, Selection};
use crate::cd_service::{CdService, DriveState, Event};
use crate::player::{PlayItem, Player, random_track};

struct Drive {
    state: DriveState,
    candidates: Vec<DiscMetadata>,
    choice: usize,
    looking_up: bool,
}

#[derive(Default)]
pub struct CdTab {
    pub service: Option<CdService>,
    drives: BTreeMap<char, Drive>,
    selected: Option<char>,
    selection: Selection,
    scanned: bool,
}

impl CdTab {
    pub fn available(&self) -> bool {
        !self.drives.is_empty()
    }

    pub fn absent(&self) -> bool {
        (self.scanned || self.service.is_none()) && !self.available()
    }

    pub fn set_library(&self, index: Arc<LibraryIndex>) {
        if let Some(service) = &self.service {
            service.set_library(index);
        }
    }

    pub fn poll(&mut self, player: &mut Player) -> bool {
        let mut save_failed = false;
        while let Some(event) = self.service.as_ref().and_then(CdService::try_recv) {
            match event {
                Event::Drive(letter, state) => {
                    let disc = match &state {
                        Some(DriveState::Audio(disc)) => Some(Arc::clone(disc)),
                        _ => None,
                    };
                    player.set_disc(letter, disc);
                    if let Some(state) = state {
                        self.drives.insert(
                            letter,
                            Drive {
                                looking_up: matches!(state, DriveState::Audio(_)),
                                state,
                                candidates: Vec::new(),
                                choice: 0,
                            },
                        );
                    } else {
                        self.drives.remove(&letter);
                    }
                    if self.selected == Some(letter) {
                        self.selection.reset();
                    }
                }
                Event::Scanned => self.scanned = true,
                Event::Metadata(letter, disc, candidates) => {
                    if let Some(drive) = self.drives.get_mut(&letter)
                        && matches!(&drive.state, DriveState::Audio(current) if Arc::ptr_eq(current, &disc))
                    {
                        drive.looking_up = false;
                        drive.choice = 0;
                        player.set_disc_metadata(letter, candidates.first().cloned());
                        drive.candidates = candidates;
                        if self.selected == Some(letter) {
                            self.selection.restore_focus();
                        }
                    }
                }
                Event::SaveFailed => save_failed = true,
            }
        }
        if self
            .selected
            .is_none_or(|letter| !self.drives.contains_key(&letter))
        {
            self.selected = self.drives.keys().next().copied();
            self.selection.reset();
        }
        save_failed
    }

    pub fn show(&mut self, ui: &mut Ui, keys: Keys, player: &mut Player) {
        let Some(mut letter) = self.selected else {
            return;
        };
        if self.drives.len() > 1 {
            egui::ComboBox::from_id_salt("cd-drive")
                .selected_text(format!("{letter}:"))
                .show_ui(ui, |ui| {
                    for &drive in self.drives.keys() {
                        ui.selectable_value(&mut letter, drive, format!("{drive}:"));
                    }
                })
                .response
                .on_hover_text("光学ドライブを選ぶ");
            if self.selected != Some(letter) {
                self.selected = Some(letter);
                self.selection.reset();
            }
        }
        let Some(drive) = self.drives.get_mut(&letter) else {
            return;
        };
        let disc = match &drive.state {
            DriveState::Audio(disc) => disc,
            DriveState::Empty => {
                theme::label(ui, "CD が入っていません", BODY, SECONDARY);
                return;
            }
            DriveState::Unreadable => {
                theme::label(ui, "CD を読み取れません", BODY, SECONDARY);
                return;
            }
        };

        if drive.candidates.len() > 1 {
            let mut choice = drive.choice;
            ui.menu_button(format!("候補 {} 件", drive.candidates.len()), |ui| {
                for (i, candidate) in drive.candidates.iter().enumerate() {
                    let name = format!(
                        "{} — {}",
                        album(Some(candidate)),
                        candidate.artist.as_deref().unwrap_or("アーティスト不明")
                    );
                    if ui
                        .selectable_value(&mut choice, i, &name)
                        .on_hover_text(name)
                        .clicked()
                    {
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("CD のメタデータ候補を選ぶ");
            if choice != drive.choice {
                drive.choice = choice;
                let metadata = drive.candidates[choice].clone();
                player.set_disc_metadata(letter, Some(metadata.clone()));
                if let Some(service) = &self.service {
                    service.remember(disc, metadata);
                }
                self.selection.restore_focus();
            }
        }

        let metadata = drive.candidates.get(drive.choice);
        let tracks: Vec<_> = disc
            .toc
            .tracks
            .iter()
            .filter_map(|track| {
                let number = track.number;
                let entry = metadata
                    .and_then(|meta| meta.tracks.iter().find(|entry| entry.number == number));
                let artist = entry
                    .and_then(|entry| entry.artist.as_deref())
                    .filter(|artist| {
                        Some(*artist) != metadata.and_then(|meta| meta.artist.as_deref())
                    });
                Some(CdRow {
                    item: PlayItem::Cd {
                        drive: letter,
                        disc_id: disc.id.clone(),
                        track: number,
                    },
                    number,
                    title: entry
                        .and_then(|entry| entry.title.clone())
                        .unwrap_or_else(|| format!("トラック {number}")),
                    artist,
                    duration_ms: ms(disc.duration(number)?),
                })
            })
            .collect();
        let items = || tracks.iter().map(|track| track.item.clone()).collect();
        let total = tracks.iter().map(|track| track.duration_ms).sum();
        if let Some(shuffle) = header(ui, metadata, tracks.len(), total) {
            let start = if shuffle {
                random_track(tracks.len())
            } else {
                0
            };
            player.play(items(), start, shuffle);
        }
        if drive.looking_up {
            theme::label(ui, "曲名を調べています…", SMALL, SECONDARY);
        } else if metadata.is_none_or(|meta| meta.source == MetadataSource::None)
            && ui
                .button("曲名を調べ直す")
                .on_hover_text("iTunes を開いておくと、iTunes の曲名を使えます")
                .clicked()
            && let Some(service) = &self.service
        {
            service.look_up_again(letter);
            drive.looking_up = true;
        }
        let rows = Rows::new(
            tracks
                .iter()
                .map(|track| Row::Cd {
                    two_lines: track.artist.is_some(),
                })
                .collect(),
        );
        if let Some((down, shift)) = keys.move_row {
            self.selection.move_focus(&rows, down, shift);
        }
        let playing = (player.state() == PlayState::Playing)
            .then(|| player.queue().current())
            .flatten();
        let action = ui
            .push_id(("cd-rows", letter, &disc.id), |ui| {
                track_list::show_rows(
                    ui,
                    &rows,
                    &mut self.selection,
                    None,
                    false,
                    |ui, _, response, i| tracks[i].paint(ui, response, i, playing),
                )
            })
            .inner
            .or_else(|| {
                if keys.enter {
                    self.selection.focused.map(ListAction::Play)
                } else {
                    None
                }
            });
        match action {
            Some(ListAction::Play(i)) => player.play(items(), i, player.queue().shuffle()),
            Some(ListAction::Append { row, next }) => {
                let items = self
                    .selection
                    .targets(row)
                    .into_iter()
                    .map(|i| tracks[i].item.clone())
                    .collect();
                player.append(items, next);
            }
            _ => {}
        }
    }
}

fn album(metadata: Option<&DiscMetadata>) -> &str {
    metadata
        .and_then(|meta| meta.album.as_deref())
        .unwrap_or("オーディオ CD")
}

fn header(ui: &mut Ui, metadata: Option<&DiscMetadata>, count: usize, total: u64) -> Option<bool> {
    let title = album(metadata);
    let mut details = Vec::new();
    if let Some(artist) = metadata.and_then(|meta| meta.artist.as_deref()) {
        details.push(artist.to_owned());
    }
    if let Some(year) = metadata.and_then(|meta| meta.year) {
        details.push(year.to_string());
    }
    details.push(format!("{count} 曲"));
    details.push(theme::clock(total));
    let details = details.join("・");
    let mut play = None;
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new((ui.available_width() - 58.0).max(0.0), 35.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_width(ui.available_width());
                theme::label(ui, title, TITLE, TEXT);
                theme::label(ui, &details, SMALL, SECONDARY);
            },
        );
        for (symbol, tip, shuffle) in [
            (icon::PLAY, "CD を再生", false),
            (icon::SHUFFLE, "CD をシャッフル再生", true),
        ] {
            if theme::icon_button(ui, symbol, tip, 15.0, false).clicked() {
                play = Some(shuffle);
            }
        }
    });
    if let Some(source) = metadata.and_then(|meta| match meta.source {
        MetadataSource::CdText => Some("CD-Text"),
        MetadataSource::MusicBrainz => Some("MusicBrainz"),
        MetadataSource::ITunes => Some("iTunes"),
        MetadataSource::ITunesLibrary => Some("iTunes ライブラリ"),
        MetadataSource::None => None,
    }) {
        theme::label(ui, source, SMALL, SECONDARY);
    }
    play
}

struct CdRow<'a> {
    item: PlayItem,
    number: u8,
    title: String,
    artist: Option<&'a str>,
    duration_ms: u64,
}

impl CdRow<'_> {
    fn paint(
        &self,
        ui: &Ui,
        response: egui::Response,
        row: usize,
        playing: Option<&PlayItem>,
    ) -> Option<ListAction> {
        let rect = response.rect.shrink2(Vec2::new(6.0, 0.0));
        let (number, color) = if playing == Some(&self.item) {
            (icon::PLAY.to_owned(), ACCENT)
        } else {
            (self.number.to_string(), TEXT)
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
        let clipped = track_list::text_lines(
            ui,
            Rect::from_min_max(rect.min + Vec2::new(27.0, 0.0), rect.max),
            &self.title,
            self.artist,
            color,
            SECONDARY,
            &theme::clock(self.duration_ms),
        );
        let mut action = None;
        response.context_menu(|ui| {
            for (label, operation) in [
                ("再生", ListAction::Play(row)),
                ("次に再生", ListAction::Append { row, next: true }),
                (
                    "キューの最後に追加",
                    ListAction::Append { row, next: false },
                ),
            ] {
                if ui.button(label).on_hover_text(label).clicked() {
                    action = Some(operation);
                    ui.close();
                }
            }
        });
        if clipped {
            response.on_hover_text(match self.artist {
                Some(artist) => format!("{}\n{artist}", self.title),
                None => self.title.clone(),
            });
        }
        action
    }
}
