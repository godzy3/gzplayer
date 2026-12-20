//! タブと検索条件、一覧から詳細への移動を管理する。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::{self, FontId, Id, Sense, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use gz_audio::PlayState;
use gz_library::{Album, AlbumSort, LibraryIndex, TrackId, TrackSort};

use super::catalog::{Catalog, Location, Sorts};
use super::keys::Keys;
use super::theme::{self, BODY, SECONDARY, SMALL, TEXT, TITLE};
use super::track_list::{self, ListAction, Row, Selection};
use crate::player::{PlayItem, Player};
use crate::settings::Tab;

const TABS: [(Tab, &str); 4] = [
    (Tab::Albums, "アルバム"),
    (Tab::Artists, "アーティスト"),
    (Tab::Songs, "曲"),
    (Tab::Playlists, "プレイリスト"),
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
}

pub struct Browser {
    tab: usize,
    page: Page,
    roots: [Page; TABS.len()],
    history: Vec<Page>,
    sorts: [Sorts; TABS.len()],
    pending_album: Option<(Instant, usize)>,
}

impl Browser {
    pub fn new(tab: Tab) -> Self {
        let tab = TABS.iter().position(|&(item, _)| item == tab).unwrap_or(0);
        Self {
            tab,
            page: Page::default(),
            roots: std::array::from_fn(|_| Page::default()),
            history: Vec::new(),
            sorts: [Sorts::default(); TABS.len()],
            pending_album: None,
        }
    }

    pub fn tab(&self) -> Tab {
        TABS[self.tab].0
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
    ) -> Option<BrowserAction> {
        if keys.back {
            self.back();
            ui.memory_mut(|memory| memory.surrender_focus(Self::search_id()));
        }
        if keys.escape {
            self.pending_album = None;
            if self.page.query.is_empty() {
                self.back();
                ui.memory_mut(|memory| memory.surrender_focus(Self::search_id()));
            } else {
                self.page.query.clear();
                self.page.refresh();
            }
        }

        let compact = !self.history.is_empty() && ui.available_height() < 105.0;
        if !compact {
            self.tabs(ui);
        }
        let Some(index) = index else {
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
            self.search(ui, keys.search);
        }
        self.ensure_catalog(index);
        if self.header(ui, index, player, !show_search) {
            self.back();
            self.ensure_catalog(index);
        }
        let catalog = self.page.catalog.as_ref()?;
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
                |ui| track_list::show(ui, index, &catalog.rows, &mut self.page.selection, playing),
            )
            .inner;
        let action = clicked.or_else(|| {
            keys.enter
                .then_some(self.page.selection.focused)
                .flatten()
                .map(ListAction::Play)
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

    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let labels = std::array::from_fn::<_, { TABS.len() }, _>(|i| {
                let color = if self.tab == i { TEXT } else { SECONDARY };
                ui.fonts_mut(|fonts| {
                    fonts.layout_no_wrap(TABS[i].1.into(), FontId::proportional(BODY), color)
                })
            });
            let text_width: f32 = labels.iter().map(|label| label.size().x).sum();
            let extra = ((ui.available_width() - text_width) / TABS.len() as f32).max(0.0);
            for (i, (label, &(_, name))) in labels.into_iter().zip(&TABS).enumerate() {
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
        });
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
                            &[(false, "iTunes の順"), (true, "名前")],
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
            )
        });
    }

    fn header(
        &self,
        ui: &mut Ui,
        index: &LibraryIndex,
        player: &mut Player,
        search_button: bool,
    ) -> bool {
        if self.history.is_empty() {
            return false;
        }
        let Some(catalog) = &self.page.catalog else {
            return false;
        };
        let mut back = false;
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
            } else {
                theme::label(ui, catalog.title.as_deref().unwrap_or("一覧"), TITLE, TEXT);
            }
        });
        back
    }

    fn open(&mut self, location: Location) {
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
