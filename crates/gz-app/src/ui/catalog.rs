//! 画面に対応する一覧と、その集計を検索条件が変わったときに作る。

use std::collections::{HashMap, HashSet};

use gz_library::{AlbumIdx, AlbumSort, LibraryIndex, TrackId, TrackSort};

use gz_library::user_playlists::UserPlaylists;

use super::browser::playlists::{NameEdit, PlaylistRef};
use super::track_list::{Row, Rows, TrackSubtitle};
use crate::settings::Tab;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Location {
    #[default]
    Root,
    Artist(String),
    Album(String),
    UserPlaylist(u64),
    Playlist {
        pid: String,
        id: u32,
    },
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Sorts {
    pub album: AlbumSort,
    pub track: TrackSort,
    pub artist_count: bool,
    pub playlist_name: bool,
}

pub struct Catalog {
    pub rows: Rows,
    pub summary: (usize, u64),
    pub album: Option<AlbumIdx>,
    pub title: Option<String>,
}

impl Catalog {
    pub fn build(
        index: &LibraryIndex,
        tab: Tab,
        location: &Location,
        query: &str,
        sort: Sorts,
        user: &UserPlaylists,
        edit: Option<&NameEdit>,
    ) -> Self {
        let mut album_id = None;
        let mut title = None;
        let rows = match location {
            Location::Root => match tab {
                Tab::Albums => index
                    .find_albums(query, sort.album)
                    .into_iter()
                    .map(Row::Album)
                    .collect(),
                Tab::Artists => {
                    let mut artists = index.find_artists(query);
                    if sort.artist_count {
                        artists
                            .sort_by_key(|&id| std::cmp::Reverse(index.artists()[id].albums.len()));
                    }
                    artists.into_iter().map(Row::Artist).collect()
                }
                Tab::Songs => tracks(
                    index.find_tracks(query, sort.track),
                    false,
                    TrackSubtitle::ArtistAlbum,
                ),
                Tab::Playlists => {
                    let mut rows = user_playlists(user, query, sort.playlist_name, edit);
                    rows.extend(playlists(index, query, sort.playlist_name));
                    rows
                }
                Tab::Cd => Vec::new(),
            },
            Location::Artist(name) => {
                title = Some(name.clone());
                let albums: HashSet<_> = index
                    .artists()
                    .iter()
                    .find(|artist| &artist.name == name)
                    .into_iter()
                    .flat_map(|artist| artist.albums.iter().copied())
                    .collect();
                index
                    .find_albums(query, sort.album)
                    .into_iter()
                    .filter(|id| albums.contains(id))
                    .map(Row::Album)
                    .collect()
            }
            Location::Album(key) => {
                album_id = index.albums().iter().position(|album| &album.key == key);
                album_id.map_or_else(Vec::new, |id| album_rows(index, id, query))
            }
            Location::UserPlaylist(id) => user.get(*id).map_or_else(Vec::new, |playlist| {
                title = Some(playlist.name.clone());
                user_tracks(index, &playlist.tracks, query)
            }),
            Location::Playlist { .. } => {
                if let Some(PlaylistRef::ITunes(i)) = PlaylistRef::from_location(index, location) {
                    let playlist = &index.playlists()[i];
                    title = Some(playlist.name.clone());
                    tracks(
                        index.filter_tracks(&playlist.track_ids, query),
                        false,
                        TrackSubtitle::ArtistAlbum,
                    )
                } else {
                    Vec::new()
                }
            }
        };
        let summary = summarize(index, &rows, user);
        Self {
            rows: Rows::new(rows),
            summary,
            album: album_id,
            title,
        }
    }
}

fn tracks(ids: Vec<TrackId>, numbered: bool, subtitle: TrackSubtitle) -> Vec<Row> {
    ids.into_iter()
        .map(|id| Row::Track {
            id,
            numbered,
            subtitle,
            position: None,
        })
        .collect()
}

fn album_rows(index: &LibraryIndex, id: AlbumIdx, query: &str) -> Vec<Row> {
    let album = &index.albums()[id];
    let mut disc = None;
    let mut rows = Vec::new();
    for id in index.filter_tracks(&album.track_ids, query) {
        let Some(track) = index.track(id) else {
            continue;
        };
        let number = track.disc_number.unwrap_or(1).max(1);
        if album.disc_count > 1 && disc != Some(number) {
            rows.push(Row::Heading(format!("ディスク {number}")));
            disc = Some(number);
        }
        let subtitle = if track
            .artist
            .as_deref()
            .is_some_and(|artist| artist != album.artist)
        {
            TrackSubtitle::Artist
        } else {
            TrackSubtitle::None
        };
        rows.push(Row::Track {
            id,
            numbered: true,
            subtitle,
            position: None,
        });
    }
    rows
}

fn user_playlists(
    user: &UserPlaylists,
    query: &str,
    by_name: bool,
    edit: Option<&NameEdit>,
) -> Vec<Row> {
    let mut rows = vec![Row::UserHeading];
    if edit.is_some_and(|edit| edit.target.is_none()) {
        rows.push(Row::NewPlaylist);
    }
    let query = query.to_lowercase();
    let mut lists: Vec<_> = user
        .list()
        .iter()
        .filter_map(|list| {
            let name = list.name.to_lowercase();
            (edit.is_some_and(|edit| edit.target == Some(list.id))
                || query.split_whitespace().all(|word| name.contains(word)))
            .then_some((name, list.id))
        })
        .collect();
    if by_name {
        lists.sort_by(|a, b| a.0.cmp(&b.0));
    }
    rows.extend(lists.into_iter().map(|(_, id)| Row::UserPlaylist(id)));
    rows
}

fn user_tracks(index: &LibraryIndex, persistent_ids: &[String], query: &str) -> Vec<Row> {
    let ids: Vec<_> = persistent_ids
        .iter()
        .map(|pid| index.track_by_pid(pid).map(|track| track.id))
        .collect();
    let matches = (!query.trim().is_empty()).then(|| {
        let known: Vec<_> = ids.iter().flatten().copied().collect();
        index
            .filter_tracks(&known, query)
            .into_iter()
            .collect::<HashSet<_>>()
    });
    ids.into_iter()
        .enumerate()
        .filter_map(|(position, id)| match id {
            Some(id) if matches.as_ref().is_none_or(|matches| matches.contains(&id)) => {
                Some(Row::Track {
                    id,
                    numbered: false,
                    subtitle: TrackSubtitle::ArtistAlbum,
                    position: Some(position),
                })
            }
            None if matches.is_none() || "見つからない曲".contains(query.trim()) => {
                Some(Row::MissingTrack(position))
            }
            _ => None,
        })
        .collect()
}

fn playlists(index: &LibraryIndex, query: &str, by_name: bool) -> Vec<Row> {
    let lists = index.playlists();
    let root = lists.len();
    let folders: HashMap<_, _> = lists
        .iter()
        .enumerate()
        .filter(|(_, playlist)| playlist.folder && !playlist.persistent_id.is_empty())
        .map(|(i, playlist)| (playlist.persistent_id.as_str(), i))
        .collect();
    let mut children = vec![Vec::new(); root + 1];
    let names: Vec<_> = lists
        .iter()
        .map(|playlist| playlist.name.to_lowercase())
        .collect();
    for (i, playlist) in lists.iter().enumerate() {
        let parent = playlist
            .parent_persistent_id
            .as_deref()
            .and_then(|pid| folders.get(pid))
            .copied()
            .unwrap_or(root);
        children[parent].push(i);
    }
    if by_name {
        for siblings in &mut children {
            siblings.sort_by(|&a, &b| names[a].cmp(&names[b]));
        }
    }

    let query = query.trim().to_lowercase();
    let mut seen = vec![false; root];
    let mut visible = vec![false; root + 1];
    let mut order = Vec::with_capacity(root);
    let mut stack = Vec::new();
    for start in std::iter::once(root).chain(0..root) {
        // 親が壊れて循環していても、各プレイリストを一度だけ表示する。
        if start == root {
            stack.extend(children[root].iter().rev().map(|&i| (i, root, 0, false)));
        } else if !seen[start] {
            stack.push((start, root, 0, false));
        }
        while let Some((i, parent, depth, inherited_match)) = stack.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let matches =
                inherited_match || query.split_whitespace().all(|word| names[i].contains(word));
            visible[i] = matches;
            order.push((i, parent, depth));
            stack.extend(
                children[i]
                    .iter()
                    .rev()
                    .map(|&child| (child, i, depth + 1, matches)),
            );
        }
    }
    // フォルダ自体が検索語に合わなくても、該当する子がいれば見出しとして残す。
    for &(i, parent, _) in order.iter().rev() {
        visible[parent] |= visible[i];
    }
    let mut rows = vec![Row::Heading("iTunes".into())];
    rows.extend(
        order
            .into_iter()
            .filter(|&(i, _, _)| visible[i])
            .map(|(i, _, depth)| Row::Playlist {
                index: i,
                depth,
                folder: lists[i].folder,
            }),
    );
    rows
}

fn summarize(index: &LibraryIndex, rows: &[Row], user: &UserPlaylists) -> (usize, u64) {
    if rows
        .iter()
        .any(|row| matches!(row, Row::Track { .. } | Row::MissingTrack(_)))
    {
        return rows.iter().fold((0, 0_u64), |(count, ms), row| match row {
            Row::Track { id, .. } => {
                let duration = index
                    .track(*id)
                    .and_then(|track| track.duration_ms)
                    .unwrap_or(0);
                (count + 1, ms.saturating_add(duration))
            }
            Row::MissingTrack(_) => (count + 1, ms),
            _ => (count, ms),
        });
    }

    let mut ids = HashSet::new();
    for row in rows {
        match *row {
            Row::Album(id) => ids.extend(index.albums()[id].track_ids.iter().copied()),
            Row::Artist(id) => {
                for &album in &index.artists()[id].albums {
                    ids.extend(index.albums()[album].track_ids.iter().copied());
                }
            }
            Row::Playlist {
                index: i,
                folder: false,
                ..
            } => ids.extend(index.playlists()[i].track_ids.iter().copied()),
            Row::UserPlaylist(id) => ids.extend(PlaylistRef::User(id).track_ids(index, user)),
            _ => {}
        }
    }
    ids.into_iter()
        .filter_map(|id| index.track(id))
        .fold((0, 0_u64), |(count, ms), track| {
            (count + 1, ms.saturating_add(track.duration_ms.unwrap_or(0)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_search_keeps_the_folder_heading_and_loads_lists_without_persistent_id() {
        use gz_library::{AlbumOverrides, Library, Playlist, Track};

        let index = LibraryIndex::build(
            Library {
                tracks: vec![Track {
                    id: 1,
                    name: "曲".into(),
                    duration_ms: Some(7_000),
                    ..Track::default()
                }],
                playlists: vec![
                    Playlist {
                        id: 1,
                        name: "同名の一覧".into(),
                        ..Playlist::default()
                    },
                    Playlist {
                        id: 2,
                        persistent_id: "folder".into(),
                        name: "フォルダ".into(),
                        folder: true,
                        ..Playlist::default()
                    },
                    Playlist {
                        id: 3,
                        name: "電車".into(),
                        parent_persistent_id: Some("folder".into()),
                        track_ids: vec![1, 1],
                        ..Playlist::default()
                    },
                ],
                ..Library::default()
            },
            &AlbumOverrides::default(),
        );

        let mut user = UserPlaylists::default();
        let last = user.create("B 電車");
        user.create("バス");
        let first = user.create("A 電車");
        let root = Catalog::build(
            &index,
            Tab::Playlists,
            &Location::Root,
            "電車",
            Sorts {
                playlist_name: true,
                ..Sorts::default()
            },
            &user,
            None,
        );
        assert!(matches!(
            root.rows.entries.as_slice(),
            [
                Row::UserHeading,
                Row::UserPlaylist(a),
                Row::UserPlaylist(b),
                Row::Heading(_),
                Row::Playlist {
                    index: 1,
                    depth: 0,
                    folder: true
                },
                Row::Playlist {
                    index: 2,
                    depth: 1,
                    folder: false
                },
            ] if *a == first && *b == last
        ));
        let detail = Catalog::build(
            &index,
            Tab::Playlists,
            &Location::Playlist {
                pid: String::new(),
                id: 3,
            },
            "",
            Sorts::default(),
            &UserPlaylists::default(),
            None,
        );
        assert_eq!(detail.title.as_deref(), Some("電車"));
        assert_eq!(detail.summary, (2, 14_000));
    }
}
