//! タブと検索条件、一覧から詳細への移動を管理する。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, FontId, Id, Sense, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use gz_audio::PlayState;
use gz_library::user_playlists::{UserPlaylists, to_m3u8};
use gz_library::{Album, AlbumSort, LibraryIndex, TrackId, TrackSort};

#[path = "playlist_ui.rs"]
pub(super) mod playlists;
use playlists::{NameEdit, PlaylistCommand, PlaylistRef};

use super::catalog::{Catalog, Location, Sorts};
use super::cd::CdTab;
use super::keys::Keys;
use super::theme::{self, BODY, SECONDARY, SMALL, TEXT, TITLE};
use super::track_list::{self, ListAction, Row, Selection};
use crate::player::{PlayItem, Player};
use crate::settings::Tab;

const TABS: [(Tab, &str); 5] = [
    (Tab::Albums, "アルバム"),
    (Tab::Artists, "アーティスト"),
    (Tab::Songs, "曲"),
    (Tab::Playlists, "プレイリスト"),
    (Tab::Cd, "CD"),
];

#[derive(Default)]
struct Page {
    location: Location,
    query: String,
    selection: Selection,
    catalog: Option<Catalog>,
}

impl Page {
    fn refresh(&mut self) {
        self.catalog = None;
        self.selection.reset();
    }

    fn replace_index(&mut self) {
        self.catalog = None;
        self.selection.clear_selection();
        self.selection.restore();
    }
}

#[derive(Clone, Copy)]
pub enum LoadState {
    Loading,
    Missing,
    Failed,
}

pub enum BrowserAction {
    PickLibrary,
    Reveal(PathBuf),
    SavePlaylists(Option<String>),
    ExportPlaylist { name: String, contents: String },
    Notice(&'static str),
}

pub struct Browser {
    tab: usize,
    page: Page,
    roots: [Page; TABS.len()],
    history: Vec<Page>,
    sorts: [Sorts; TABS.len()],
    pending_album: Option<(Instant, usize)>,
    pub(super) playlists: UserPlaylists,
    name_edit: Option<NameEdit>,
}

impl Browser {
    pub fn new(tab: Tab, playlists: UserPlaylists) -> Self {
        let tab = TABS.iter().position(|&(item, _)| item == tab).unwrap_or(0);
        Self {
            tab,
            page: Page::default(),
            roots: std::array::from_fn(|_| Page::default()),
            history: Vec::new(),
            sorts: [Sorts::default(); TABS.len()],
            pending_album: None,
            playlists,
            name_edit: None,
        }
    }

    pub fn tab(&self) -> Tab {
        TABS[self.tab].0
    }

    pub fn editing_name(&self) -> bool {
        self.name_edit.is_some()
    }

    pub fn search_id() -> Id {
        Id::unique("library-search")
    }

    pub fn replace_index(&mut self, index: &LibraryIndex) {
        self.pending_album = None;
        for page in self
            .roots
            .iter_mut()
            .chain(self.history.iter_mut())
            .chain(std::iter::once(&mut self.page))
        {
            page.replace_index();
        }
        if let Location::Album(key) = &self.page.location
            && !index.albums().iter().any(|album| album.key == *key)
        {
            self.back();
        }
    }

    pub fn open_album(&mut self, index: &LibraryIndex, id: TrackId) {
        if let Some(album) = index.album_of(id) {
            self.hide_cd();
            self.open(Location::Album(index.albums()[album].key.clone()));
        }
    }

    #[cfg(test)]
    pub fn at_root(&self) -> bool {
        self.history.is_empty()
    }

    pub fn summary(&self) -> (usize, u64) {
        self.page
            .catalog
            .as_ref()
            .map_or((0, 0), |catalog| catalog.summary)
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        index: Option<&LibraryIndex>,
        load_state: LoadState,
        keys: Keys,
        player: &mut Player,
        cd: &mut CdTab,
    ) -> Option<BrowserAction> {
        if keys.back {
            self.cancel_name_edit();
            self.back();
            ui.memory_mut(|memory| memory.surrender_focus(Self::search_id()));
        }
        if keys.escape {
            self.pending_album = None;
            if self.editing_name() {
                self.cancel_name_edit();
            } else if self.page.query.is_empty() {
                self.back();
                ui.memory_mut(|memory| memory.surrender_focus(Self::search_id()));
            } else {
                self.page.query.clear();
                self.page.refresh();
            }
        }

        let compact = !self.history.is_empty() && ui.available_height() < 105.0;
        if !compact {
            self.tabs(ui, cd.available());
        }
        if self.tab() == Tab::Cd {
            cd.show(ui, keys, player);
            return None;
        }
        let index = if let Some(index) = index {
            index
        } else if self.tab() == Tab::Playlists {
            static EMPTY: std::sync::OnceLock<LibraryIndex> = std::sync::OnceLock::new();
            EMPTY.get_or_init(|| LibraryIndex::build(Default::default(), &Default::default()))
        } else {
            ui.add_space(8.0);
            if matches!(load_state, LoadState::Loading) {
                theme::label(ui, "ライブラリを読み込んでいます…", BODY, SECONDARY);
            } else {
                let message = match load_state {
                    LoadState::Failed => "iTunes のライブラリを読み込めませんでした",
                    _ => "iTunes のライブラリが見つかりません",
                };
                theme::label(ui, message, BODY, TEXT);
                if ui
                    .button("場所を選ぶ")
                    .on_hover_text("iTunes のライブラリ XML を選ぶ")
                    .clicked()
                {
                    return Some(BrowserAction::PickLibrary);
                }
            }
            return None;
        };

        let show_search = !compact
            || keys.search
            || !self.page.query.is_empty()
            || ui.memory(|memory| memory.has_focus(Self::search_id()));
        if show_search {
            if keys.search {
                self.cancel_name_edit();
            }
            self.search(ui, keys.search);
        }
        self.ensure_catalog(index);
        let (back, header_action) = self.header(ui, index, player, !show_search);
        if let Some(action) = header_action {
            return self.action(ui, index, player, action);
        }
        if back {
            self.cancel_name_edit();
            self.back();
            self.ensure_catalog(index);
        }
        let catalog = self.page.catalog.as_ref()?;
        if let Some(edit) = &self.name_edit
            && edit.focus
            && let Some(row) = catalog.rows.entries.iter().position(|row| match row {
                Row::NewPlaylist => edit.target.is_none(),
                Row::UserPlaylist(id) => edit.target == Some(*id),
                _ => false,
            })
        {
            self.page.selection.reveal(row);
        }
        if let Some((down, shift)) = keys.move_row {
            self.pending_album = None;
            self.page.selection.move_focus(&catalog.rows, down, shift);
        }

        let playing = if player.state() == PlayState::Playing {
            player.queue().current()
        } else {
            None
        };
        let clicked = ui
            .scope_builder(
                egui::UiBuilder::new().id_salt((self.tab, &self.page.location)),
                |ui| {
                    track_list::show(
                        ui,
                        index,
                        &catalog.rows,
                        &mut self.page.selection,
                        playing,
                        track_list::PlaylistRows {
                            lists: &self.playlists,
                            edit: self.name_edit.as_mut(),
                            reorder: self.page.query.trim().is_empty(),
                        },
                    )
                },
            )
            .inner;
        let action = clicked.or_else(|| {
            let focused = self.page.selection.focused?;
            if keys.delete && matches!(self.page.location, Location::UserPlaylist(_)) {
                Some(ListAction::RemoveTracks(focused))
            } else {
                keys.enter.then_some(ListAction::Play(focused))
            }
        });
        if let Some(action) = action {
            return self.action(ui, index, player, action);
        }
        if let Some((deadline, row)) = self.pending_album {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.pending_album = None;
                if let Some(Row::Album(id)) = catalog.rows.entries.get(row) {
                    self.open(Location::Album(index.albums()[*id].key.clone()));
                    ui.ctx().request_repaint();
                }
            } else {
                ui.ctx().request_repaint_after(remaining);
            }
        }
        None
    }

    pub fn hide_cd(&mut self) {
        if self.tab() == Tab::Cd {
            self.switch_tab(0);
        }
    }

    fn tabs(&mut self, ui: &mut Ui, cd_available: bool) {
        let tabs = &TABS[..TABS.len() - usize::from(!cd_available)];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let labels: Vec<_> = tabs
                .iter()
                .enumerate()
                .map(|(i, &(_, name))| {
                    let color = if self.tab == i { TEXT } else { SECONDARY };
                    ui.fonts_mut(|fonts| {
                        fonts.layout_no_wrap(name.into(), FontId::proportional(BODY), color)
                    })
                })
                .collect();
            let text_width: f32 = labels.iter().map(|label| label.size().x).sum();
            let extra = ((ui.available_width() - text_width) / tabs.len() as f32).max(0.0);
            for (i, (label, &(_, name))) in labels.into_iter().zip(tabs).enumerate() {
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(label.size().x + extra, 26.0), Sense::click());
                if response.hovered() {
                    ui.painter().rect_filled(rect, theme::RADIUS, theme::HOVER);
                }
                ui.painter()
                    .galley(rect.center() - label.size() * 0.5, label, TEXT);
                if i == self.tab {
                    ui.painter().line_segment(
                        [rect.left_bottom(), rect.right_bottom()],
                        Stroke::new(2.0, TEXT),
                    );
                }
                if response.on_hover_text(format!("{name}を表示")).clicked() && i != self.tab {
                    self.switch_tab(i);
                    ui.memory_mut(|memory| memory.surrender_focus(Self::search_id()));
                }
            }
        });
    }

    fn switch_tab(&mut self, i: usize) {
        if i != self.tab {
            self.cancel_name_edit();
            let root = if self.history.is_empty() {
                std::mem::take(&mut self.page)
            } else {
                self.history.remove(0)
            };
            self.roots[self.tab] = root;
            self.history.clear();
            self.page = std::mem::take(&mut self.roots[i]);
            self.page.selection.restore();
            self.pending_album = None;
            self.tab = i;
        }
    }

    fn search(&mut self, ui: &mut Ui, focus: bool) {
        if focus {
            self.pending_album = None;
            ui.memory_mut(|memory| memory.request_focus(Self::search_id()));
        }
        let tab = self.tab();
        let before = self.sorts[self.tab];
        let mut changed = false;
        ui.horizontal(|ui| {
            let has_sort = matches!(self.page.location, Location::Root | Location::Artist(_));
            let width = if has_sort {
                (ui.available_width() - 119.0).max(80.0)
            } else {
                ui.available_width()
            };
            let search = egui::TextEdit::singleline(&mut self.page.query)
                .id(Self::search_id())
                .hint_text("検索")
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(width);
            let response = ui.add_sized([width, 24.0], search);
            if response.gained_focus() {
                self.pending_album = None;
            }
            changed |= response.changed();
            if has_sort {
                let prefs = &mut self.sorts[self.tab];
                let artist_albums = matches!(self.page.location, Location::Artist(_));
                changed |= if artist_albums {
                    order(ui, &mut prefs.album, ALBUM_SORTS)
                } else {
                    match tab {
                        Tab::Albums => order(ui, &mut prefs.album, ALBUM_SORTS),
                        Tab::Artists => order(
                            ui,
                            &mut prefs.artist_count,
                            &[(false, "名前"), (true, "アルバム数")],
                        ),
                        Tab::Songs => order(
                            ui,
                            &mut prefs.track,
                            &[
                                (TrackSort::Name, "曲名"),
                                (TrackSort::Artist, "アーティスト"),
                                (TrackSort::Album, "アルバム"),
                                (TrackSort::RecentlyAdded, "追加が新しい順"),
                            ],
                        ),
                        Tab::Playlists => order(
                            ui,
                            &mut prefs.playlist_name,
                            &[(false, "元の順"), (true, "名前")],
                        ),
                        Tab::Cd => false,
                    }
                };
            }
        });
        if changed {
            self.pending_album = None;
            self.page.refresh();
        }
        if before != self.sorts[self.tab] {
            for page in &mut self.history {
                page.refresh();
            }
        }
    }

    fn ensure_catalog(&mut self, index: &LibraryIndex) {
        let tab = self.tab();
        self.page.catalog.get_or_insert_with(|| {
            Catalog::build(
                index,
                tab,
                &self.page.location,
                &self.page.query,
                self.sorts[self.tab],
                &self.playlists,
                self.name_edit.as_ref(),
            )
        });
    }

    fn header(
        &mut self,
        ui: &mut Ui,
        index: &LibraryIndex,
        player: &mut Player,
        search_button: bool,
    ) -> (bool, Option<ListAction>) {
        if self.history.is_empty() {
            return (false, None);
        }
        let Some(catalog) = &self.page.catalog else {
            return (false, None);
        };
        let mut back = false;
        let mut action = None;
        ui.horizontal(|ui| {
            back =
                theme::icon_button(ui, icon::ARROW_LEFT, "前の一覧に戻る", 15.0, false).clicked();
            if search_button
                && theme::icon_button(ui, icon::MAGNIFYING_GLASS, "検索欄を開く", 15.0, false)
                    .clicked()
            {
                ui.memory_mut(|memory| memory.request_focus(Self::search_id()));
                ui.ctx().request_repaint();
            }
            if let Some(id) = catalog.album {
                let album = &index.albums()[id];
                ui.allocate_ui_with_layout(
                    Vec2::new((ui.available_width() - 58.0).max(0.0), 35.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(ui.available_width());
                        theme::label(ui, &album.name, TITLE, TEXT);
                        theme::label(ui, album_info(album), SMALL, SECONDARY);
                    },
                );
                for (symbol, tip, shuffle) in [
                    (icon::PLAY, "アルバムを再生", false),
                    (icon::SHUFFLE, "アルバムをシャッフル再生", true),
                ] {
                    if theme::icon_button(ui, symbol, tip, 15.0, false).clicked() {
                        play_ids(
                            player,
                            index,
                            album.track_ids.iter().copied(),
                            shuffle,
                            shuffle,
                        );
                    }
                }
            } else if let Some(list) = PlaylistRef::from_location(index, &self.page.location) {
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new((ui.available_width() - 34.0).max(0.0), 26.0),
                    Sense::hover(),
                );
                if let Some(edit) = &mut self.name_edit
                    && edit.target.map(PlaylistRef::User) == Some(list)
                {
                    action = edit.show(ui, rect).map(ListAction::SaveName);
                } else {
                    theme::paint_text(
                        ui,
                        rect,
                        catalog.title.as_deref().unwrap_or("一覧"),
                        FontId::proportional(TITLE),
                        TEXT,
                        false,
                    );
                }
                let button =
                    theme::icon_button(ui, icon::DOTS_THREE, "プレイリストの操作", 15.0, false);
                button.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::accesskit::Role::Button,
                        true,
                        "プレイリストの操作",
                    )
                });
                if let Some(command) = playlists::menu(&button, list, false) {
                    action = Some(ListAction::Playlist(list, command));
                }
            } else {
                theme::label(ui, catalog.title.as_deref().unwrap_or("一覧"), TITLE, TEXT);
            }
        });
        (back, action)
    }

    fn open(&mut self, location: Location) {
        self.cancel_name_edit();
        self.pending_album = None;
        if location != self.page.location {
            let mut page = Page {
                location,
                ..Page::default()
            };
            page.selection.reset();
            self.history.push(std::mem::replace(&mut self.page, page));
        }
    }

    fn back(&mut self) {
        self.pending_album = None;
        if let Some(mut page) = self.history.pop() {
            page.selection.restore();
            self.page = page;
        }
    }

    fn action(
        &mut self,
        ui: &Ui,
        index: &LibraryIndex,
        player: &mut Player,
        action: ListAction,
    ) -> Option<BrowserAction> {
        self.pending_album = None;
        let catalog = self.page.catalog.as_ref()?;
        let rows = &catalog.rows.entries;
        match action {
            ListAction::Open(row) | ListAction::Play(row) => match rows.get(row)? {
                Row::Album(_) if matches!(action, ListAction::Open(_)) => {
                    // 二度目のクリックを待ってから詳細を開く。
                    let timeout = ui
                        .ctx()
                        .options(|options| options.input_options.max_double_click_delay);
                    let delay = Duration::from_secs_f64(timeout) + Duration::from_millis(10);
                    self.pending_album = Some((Instant::now() + delay, row));
                    ui.ctx().request_repaint_after(delay);
                }
                Row::Album(id) => play_ids(
                    player,
                    index,
                    index.albums()[*id].track_ids.iter().copied(),
                    player.queue().shuffle(),
                    false,
                ),
                Row::Artist(id) => self.open(Location::Artist(index.artists()[*id].name.clone())),
                Row::Playlist {
                    index: id,
                    folder: false,
                    ..
                } => {
                    let playlist = &index.playlists()[*id];
                    if matches!(action, ListAction::Open(_)) {
                        self.open(Location::Playlist {
                            pid: playlist.persistent_id.clone(),
                            id: playlist.id,
                        });
                    } else {
                        play_ids(
                            player,
                            index,
                            playlist.track_ids.iter().copied(),
                            player.queue().shuffle(),
                            false,
                        );
                    }
                }
                Row::UserPlaylist(id) => {
                    let id = *id;
                    if matches!(action, ListAction::Open(_)) {
                        self.open(Location::UserPlaylist(id));
                    } else {
                        return self.playlist_command(
                            ui,
                            index,
                            player,
                            PlaylistRef::User(id),
                            PlaylistCommand::Play,
                        );
                    }
                }
                Row::Track { id, .. }
                    if index
                        .track(*id)
                        .is_some_and(|track| PlayItem::can_queue(index, track)) =>
                {
                    let mut start = 0;
                    let mut items = Vec::new();
                    for (i, entry) in rows.iter().enumerate() {
                        if i == row {
                            start = items.len();
                        }
                        if let Row::Track { id, .. } = entry
                            && let Some(item) = as_item(index, *id)
                        {
                            items.push(item);
                        }
                    }
                    player.play(items, start, player.queue().shuffle());
                }
                _ => {}
            },
            ListAction::Append { row, next } => {
                let items = self
                    .page
                    .selection
                    .targets(row)
                    .into_iter()
                    .filter_map(|i| match rows.get(i)? {
                        Row::Track { id, .. } => as_item(index, *id),
                        _ => None,
                    })
                    .collect();
                player.append(items, next);
            }
            ListAction::OpenAlbum(id) => self.open_album(index, id),
            ListAction::OpenArtist(id) => {
                let name = index.track(id)?.artist.as_deref()?;
                let belongs_to = index.album_of(id);
                let artist = index
                    .artists()
                    .iter()
                    .find(|artist| artist.name == name)
                    .or_else(|| {
                        index
                            .find_artists(name)
                            .into_iter()
                            .map(|i| &index.artists()[i])
                            .find(|artist| {
                                belongs_to.is_some_and(|album| artist.albums.contains(&album))
                            })
                    });
                if let Some(artist) = artist {
                    self.open(Location::Artist(artist.name.clone()));
                }
            }
            ListAction::Reveal(path) => return Some(BrowserAction::Reveal(path)),
            ListAction::CreatePlaylist => self.begin_name_edit(None, ""),
            ListAction::SaveName(name) => {
                let edit = self.name_edit.take()?;
                self.page.replace_index();
                if !name.is_empty() {
                    if let Some(id) = edit.target {
                        self.playlists.rename(id, &name);
                    } else {
                        self.playlists.create(&name);
                    }
                    return self.playlists_changed(ui, None);
                }
            }
            ListAction::Playlist(list, command) => {
                return self.playlist_command(ui, index, player, list, command);
            }
            ListAction::AddToPlaylist { row, target } => {
                let ids = self
                    .page
                    .selection
                    .targets(row)
                    .into_iter()
                    .filter_map(|i| {
                        let Row::Track { id, .. } = rows.get(i)? else {
                            return None;
                        };
                        let track = index.track(*id)?;
                        (!track.persistent_id.is_empty()).then(|| track.persistent_id.clone())
                    })
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    return Some(BrowserAction::Notice("曲を識別できないため追加できません"));
                }
                let count = ids.len();
                let id = if let Some(id) = target {
                    if !self.playlists.add_tracks(id, &ids) {
                        return Some(BrowserAction::Notice(
                            "追加先のプレイリストが見つかりません",
                        ));
                    }
                    id
                } else {
                    let id = self.playlists.create_from("新しいプレイリスト", ids);
                    let name = self.playlists.get(id)?.name.clone();
                    if let Some(tab) = TABS.iter().position(|&(tab, _)| tab == Tab::Playlists) {
                        self.switch_tab(tab);
                    }
                    while !self.history.is_empty() {
                        self.back();
                    }
                    self.begin_name_edit(Some(id), &name);
                    id
                };
                let name = &self.playlists.get(id)?.name;
                return self
                    .playlists_changed(ui, Some(format!("{name} に {count} 曲を追加しました")));
            }
            ListAction::RemoveTracks(row) => {
                if let Location::UserPlaylist(id) = self.page.location {
                    let positions = self
                        .page
                        .selection
                        .targets(row)
                        .into_iter()
                        .filter_map(|i| rows.get(i)?.position())
                        .collect::<Vec<_>>();
                    if !positions.is_empty() && self.playlists.remove_at(id, &positions) {
                        return self.playlists_changed(ui, None);
                    }
                }
            }
            ListAction::MoveTrack { from, to } => {
                if let Location::UserPlaylist(id) = self.page.location
                    && self.page.query.trim().is_empty()
                    && self.playlists.move_track(id, from, to)
                {
                    return self.playlists_changed(ui, None);
                }
            }
        }
        ui.ctx().request_repaint();
        None
    }
    fn begin_name_edit(&mut self, target: Option<u64>, name: &str) {
        self.name_edit = Some(NameEdit::new(target, name));
        self.page.replace_index();
    }

    fn cancel_name_edit(&mut self) {
        if self.name_edit.take().is_some() {
            self.page.replace_index();
        }
    }

    fn playlists_changed(&mut self, ui: &Ui, notice: Option<String>) -> Option<BrowserAction> {
        let playlist_tab = self.tab() == Tab::Playlists;
        for (i, root) in self.roots.iter_mut().enumerate() {
            if TABS[i].0 == Tab::Playlists {
                root.replace_index();
            }
        }
        for page in self
            .history
            .iter_mut()
            .chain(std::iter::once(&mut self.page))
        {
            if matches!(page.location, Location::UserPlaylist(_))
                || playlist_tab && page.location == Location::Root
            {
                page.replace_index();
            }
        }
        ui.ctx().request_repaint();
        Some(BrowserAction::SavePlaylists(notice))
    }

    fn playlist_command(
        &mut self,
        ui: &Ui,
        index: &LibraryIndex,
        player: &mut Player,
        list: PlaylistRef,
        command: PlaylistCommand,
    ) -> Option<BrowserAction> {
        let name = match list {
            PlaylistRef::User(id) => &self.playlists.get(id)?.name,
            PlaylistRef::ITunes(i) => &index.playlists().get(i)?.name,
        };
        match command {
            PlaylistCommand::Play => play_ids(
                player,
                index,
                list.track_ids(index, &self.playlists).into_iter(),
                player.queue().shuffle(),
                false,
            ),
            PlaylistCommand::Rename => {
                if let PlaylistRef::User(id) = list {
                    let name = name.clone();
                    self.begin_name_edit(Some(id), &name);
                }
            }
            PlaylistCommand::Duplicate => {
                let pids = list
                    .track_ids(index, &self.playlists)
                    .into_iter()
                    .filter_map(|id| index.track(id))
                    .filter(|track| !track.persistent_id.is_empty())
                    .map(|track| track.persistent_id.clone())
                    .collect();
                let name = name.clone();
                self.playlists.create_from(&name, pids);
                return self.playlists_changed(ui, None);
            }
            PlaylistCommand::Export => {
                let tracks = list.track_ids(index, &self.playlists);
                return Some(BrowserAction::ExportPlaylist {
                    name: name.clone(),
                    contents: to_m3u8(tracks.into_iter().filter_map(|id| index.track(id))),
                });
            }
            PlaylistCommand::Delete => {
                if let PlaylistRef::User(id) = list
                    && self.playlists.delete(id)
                {
                    self.cancel_name_edit();
                    if self.page.location == Location::UserPlaylist(id) {
                        self.back();
                    }
                    return self.playlists_changed(ui, None);
                }
            }
        }
        ui.ctx().request_repaint();
        None
    }
}

const ALBUM_SORTS: &[(AlbumSort, &str)] = &[
    (AlbumSort::Name, "アルバム名"),
    (AlbumSort::Artist, "アーティスト"),
    (AlbumSort::YearNewest, "年が新しい順"),
    (AlbumSort::RecentlyAdded, "追加が新しい順"),
];

fn order<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, choices: &[(T, &str)]) -> bool {
    let selected = choices
        .iter()
        .find(|(item, _)| item == value)
        .map_or("", |(_, label)| label);
    let before = *value;
    egui::ComboBox::from_id_salt("library-sort")
        .width(108.0)
        .selected_text(selected)
        .truncate()
        .show_ui(ui, |ui| {
            for &(item, label) in choices {
                ui.selectable_value(value, item, label).on_hover_text(label);
            }
        })
        .response
        .on_hover_text("並べ替え");
    before != *value
}

fn album_info(album: &Album) -> String {
    let year = album
        .year
        .map_or_else(String::new, |year| format!("・{year}"));
    format!(
        "{}{year}・{} 曲・{}",
        album.artist,
        album.track_ids.len(),
        theme::clock(album.duration_ms)
    )
}

fn as_item(index: &LibraryIndex, id: TrackId) -> Option<PlayItem> {
    let track = index.track(id)?;
    PlayItem::can_queue(index, track).then(|| PlayItem::Library(track.persistent_id.clone()))
}

fn play_ids(
    player: &mut Player,
    index: &LibraryIndex,
    ids: impl Iterator<Item = TrackId>,
    shuffle: bool,
    random_start: bool,
) {
    let items: Vec<_> = ids.filter_map(|id| as_item(index, id)).collect();
    let start = if random_start {
        crate::player::random_track(items.len())
    } else {
        0
    };
    player.play(items, start, shuffle);
}
