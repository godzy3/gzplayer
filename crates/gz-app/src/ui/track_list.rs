//! 異なる高さの行を仮想化し、一覧の選択と曲の操作を扱う。

use std::collections::BTreeSet;
use std::path::PathBuf;

use eframe::egui::{self, Modifiers, Rect, Sense, Ui, Vec2};
use gz_library::{AlbumIdx, LibraryIndex, TrackId};

use gz_library::user_playlists::UserPlaylists;

use super::browser::playlists::{NameEdit, PlaylistCommand, PlaylistRef};
use super::theme::{self, HOVER, ROW, SELECTED, TWO_LINES};
use crate::player::PlayItem;

mod row;
use row::paint_row;
pub(super) use row::text_lines;

#[derive(Clone, Copy)]
pub enum TrackSubtitle {
    None,
    Artist,
    ArtistAlbum,
}

pub enum Row {
    UserHeading,
    NewPlaylist,
    UserPlaylist(u64),
    MissingTrack(usize),
    Album(AlbumIdx),
    Artist(usize),
    Playlist {
        index: usize,
        depth: usize,
        folder: bool,
    },
    Track {
        id: TrackId,
        numbered: bool,
        subtitle: TrackSubtitle,
        position: Option<usize>,
    },
    Heading(String),
    Cd {
        two_lines: bool,
    },
}

impl Row {
    fn height(&self) -> f32 {
        match self {
            Self::Album(_)
            | Self::Cd { two_lines: true }
            | Self::Track {
                subtitle: TrackSubtitle::Artist | TrackSubtitle::ArtistAlbum,
                ..
            } => TWO_LINES,
            _ => ROW,
        }
    }

    pub fn position(&self) -> Option<usize> {
        match self {
            Self::Track { position, .. } => *position,
            Self::MissingTrack(position) => Some(*position),
            _ => None,
        }
    }

    fn selectable(&self) -> bool {
        !matches!(
            self,
            Self::Heading(_)
                | Self::UserHeading
                | Self::NewPlaylist
                | Self::Playlist { folder: true, .. }
        )
    }
}

pub struct Rows {
    pub entries: Vec<Row>,
    ends: Vec<f32>,
}

impl Default for Rows {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl Rows {
    pub fn new(entries: Vec<Row>) -> Self {
        let mut end = 0.0;
        let ends = entries
            .iter()
            .map(|row| {
                end += row.height();
                end
            })
            .collect();
        Self { entries, ends }
    }

    fn top(&self, row: usize) -> f32 {
        row.checked_sub(1).map_or(0.0, |i| self.ends[i])
    }
}

#[derive(Default)]
pub struct Selection {
    pub focused: Option<usize>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    offset: f32,
    restore_offset: bool,
    reveal_focus: bool,
}

impl Selection {
    pub fn reset(&mut self) {
        *self = Self {
            restore_offset: true,
            ..Self::default()
        };
    }

    pub fn restore(&mut self) {
        self.restore_offset = true;
    }

    pub fn restore_focus(&mut self) {
        self.reveal_focus = true;
    }

    pub fn clear_selection(&mut self) {
        self.focused = None;
        self.anchor = None;
        self.selected.clear();
    }

    pub fn targets(&self, clicked: usize) -> Vec<usize> {
        if self.selected.contains(&clicked) {
            self.selected.iter().copied().collect()
        } else {
            vec![clicked]
        }
    }

    fn select(&mut self, row: usize, modifiers: Modifiers, rows: &[Row]) {
        if modifiers.shift {
            let anchor = *self.anchor.get_or_insert(self.focused.unwrap_or(row));
            if !modifiers.ctrl {
                self.selected.clear();
            }
            self.selected
                .extend((anchor.min(row)..=anchor.max(row)).filter(|&i| rows[i].selectable()));
        } else {
            self.anchor = Some(row);
            if modifiers.ctrl {
                if !self.selected.remove(&row) {
                    self.selected.insert(row);
                }
            } else {
                self.selected.clear();
                self.selected.insert(row);
            }
        }
        self.focused = Some(row);
    }

    pub fn reveal(&mut self, row: usize) {
        self.focused = Some(row);
        self.reveal_focus = true;
    }

    pub fn move_focus(&mut self, rows: &Rows, down: bool, shift: bool) {
        let entries = &rows.entries;
        let next = if down {
            let start = self.focused.map_or(0, |i| i.saturating_add(1));
            (start..entries.len()).find(|&i| entries[i].selectable())
        } else {
            (0..self.focused.unwrap_or(entries.len()))
                .rev()
                .find(|&i| entries[i].selectable())
        };
        if let Some(next) = next {
            self.select(
                next,
                Modifiers {
                    shift,
                    ..Modifiers::NONE
                },
                entries,
            );
            self.reveal_focus = true;
        }
    }
}

pub enum ListAction {
    Open(usize),
    Play(usize),
    Append { row: usize, next: bool },
    OpenAlbum(TrackId),
    OpenArtist(TrackId),
    Reveal(PathBuf),
    CreatePlaylist,
    SaveName(String),
    Playlist(PlaylistRef, PlaylistCommand),
    AddToPlaylist { row: usize, target: Option<u64> },
    RemoveTracks(usize),
    MoveTrack { from: usize, to: usize },
}

pub struct PlaylistRows<'a> {
    pub lists: &'a UserPlaylists,
    pub edit: Option<&'a mut NameEdit>,
    pub reorder: bool,
}

pub fn show(
    ui: &mut Ui,
    index: &LibraryIndex,
    rows: &Rows,
    selection: &mut Selection,
    playing: Option<&PlayItem>,
    playlists: PlaylistRows<'_>,
) -> Option<ListAction> {
    let playing = playing
        .and_then(|item| item.track(index))
        .map(|track| track.id);
    let PlaylistRows {
        lists,
        edit,
        reorder,
    } = playlists;
    show_rows(
        ui,
        rows,
        selection,
        edit,
        reorder,
        |ui, row, response, i| paint_row(ui, index, row, response, i, playing, lists),
    )
}

pub fn show_rows(
    ui: &mut Ui,
    rows: &Rows,
    selection: &mut Selection,
    mut edit: Option<&mut NameEdit>,
    reorder: bool,
    paint: impl Fn(&mut Ui, &Row, egui::Response, usize) -> Option<ListAction>,
) -> Option<ListAction> {
    let height = ui.available_height().max(0.0);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt("library-rows")
        .max_height(height)
        .auto_shrink([false, false]);
    if std::mem::take(&mut selection.reveal_focus)
        && let Some(focused) = selection.focused
    {
        let top = rows.top(focused);
        let min_offset = (rows.ends[focused] - height).clamp(0.0, top);
        selection.offset = selection.offset.clamp(min_offset, top);
        selection.restore_offset = true;
    }
    if std::mem::take(&mut selection.restore_offset) {
        scroll = scroll.vertical_scroll_offset(selection.offset);
    }

    let output = scroll.show_viewport(ui, |ui, viewport| {
        ui.set_min_height(rows.ends.last().copied().unwrap_or(0.0));
        let min = ui.max_rect().min;
        let width = ui.available_width();
        let first = rows.ends.partition_point(|&end| end <= viewport.min.y);
        let mut action = None;
        let mut insertion_line = None;
        for i in first..rows.entries.len() {
            let start = rows.top(i);
            if start >= viewport.max.y {
                break;
            }
            let row = &rows.entries[i];
            let rect =
                Rect::from_min_size(min + Vec2::new(0.0, start), Vec2::new(width, row.height()));
            if let Some(edit) = edit.as_deref_mut()
                && match row {
                    Row::UserPlaylist(id) => edit.target == Some(*id),
                    Row::NewPlaylist => edit.target.is_none(),
                    _ => false,
                }
            {
                if let Some(name) = edit.show(ui, rect.shrink2(Vec2::new(6.0, 1.0))) {
                    action = Some(ListAction::SaveName(name));
                }
                continue;
            }
            let position = row.position().filter(|_| reorder);
            let response = ui.interact(
                rect,
                ui.scope_id().with(i),
                if position.is_some() {
                    Sense::click_and_drag()
                } else if row.selectable() {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let modifiers = ui.input(|input| input.modifiers);
            if response.clicked() || response.double_clicked() {
                selection.select(i, modifiers, &rows.entries);
                if response.double_clicked() {
                    action = Some(ListAction::Play(i));
                } else if !modifiers.ctrl
                    && !modifiers.shift
                    && !matches!(
                        row,
                        Row::Track { .. } | Row::MissingTrack(_) | Row::Cd { .. }
                    )
                {
                    action = Some(ListAction::Open(i));
                }
            }
            if response.secondary_clicked() && !selection.selected.contains(&i) {
                selection.select(i, Modifiers::NONE, &rows.entries);
            }
            if selection.selected.contains(&i) || response.hovered() && row.selectable() {
                let fill = if selection.selected.contains(&i) {
                    SELECTED
                } else {
                    HOVER
                };
                ui.painter().rect_filled(rect, theme::RADIUS, fill);
            }
            if let Some(position) = position {
                if response.drag_started_by(egui::PointerButton::Primary) {
                    egui::DragAndDrop::set_payload(ui.ctx(), position);
                }
                if let Some(pointer) = ui.input(|input| input.pointer.interact_pos())
                    && response.dnd_hover_payload::<usize>().is_some()
                {
                    let before = pointer.y < rect.center().y;
                    let boundary = position + usize::from(!before);
                    let y = if before { rect.top() } else { rect.bottom() };
                    insertion_line = Some((rect.x_range(), y));
                    if let Some(from) = response.dnd_release_payload::<usize>() {
                        let to = boundary - usize::from(*from < boundary);
                        if *from != to {
                            action = Some(ListAction::MoveTrack { from: *from, to });
                        }
                    }
                }
            }
            if let Some(next) = paint(ui, row, response, i) {
                action = Some(next);
            }
        }
        if let Some((range, y)) = insertion_line {
            ui.painter()
                .hline(range, y, egui::Stroke::new(2.0, theme::ACCENT));
        }
        action
    });
    selection.offset = output.state.clamped_offset().y;
    output.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_range_skips_headings_and_ctrl_toggles_selection() {
        let rows = Rows::new(vec![
            Row::Album(0),
            Row::Heading("見出し".into()),
            Row::Album(1),
            Row::Album(2),
        ]);
        let mut selection = Selection::default();
        selection.select(0, Modifiers::NONE, &rows.entries);
        selection.move_focus(&rows, true, true);
        assert_eq!(selection.focused, Some(2));
        assert_eq!(selection.targets(2), vec![0, 2]);
        selection.select(0, Modifiers::CTRL, &rows.entries);
        assert_eq!(selection.targets(2), vec![2]);
        selection.reset();
        assert_eq!(selection.focused, None);
        assert_eq!(selection.offset, 0.0);
    }
}
