//! UI から参照する読み取り専用のライブラリ索引。

use std::collections::{BTreeMap, HashMap};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::album::normalize;
use crate::{Album, AlbumOverrides, Library, Playlist, Track, TrackId, group_albums};

const UNKNOWN_ARTIST: &str = "(アーティスト不明)";

/// [LibraryIndex::albums] の添字。
pub type AlbumIdx = usize;

#[derive(Debug, PartialEq, Eq)]
pub struct ArtistEntry {
    pub name: String,
    pub albums: Vec<AlbumIdx>,
    /// 曲のアーティスト欄でこのアーティストに該当する曲数。
    pub track_count: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GenreEntry {
    pub name: String,
    pub tracks: Vec<TrackId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AlbumSort {
    #[default]
    Name,
    Artist,
    YearNewest,
    RecentlyAdded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TrackSort {
    #[default]
    Name,
    Artist,
    Album,
    /// 曲の追加日が新しい順。同じ追加日で同じアルバムの曲は収録順。
    RecentlyAdded,
}

/// ワーカースレッドで構築し、`Arc<LibraryIndex>` で UI に渡せる。
pub struct LibraryIndex {
    tracks: Vec<Track>,
    playlists: Vec<Playlist>,
    by_id: HashMap<TrackId, usize>,
    by_pid: HashMap<String, usize>,
    albums: Vec<Album>,
    album_members: Vec<Vec<usize>>,
    track_albums: Vec<AlbumIdx>,
    artists: Vec<ArtistEntry>,
    genres: Vec<GenreEntry>,
    track_search: Vec<String>,
    album_search: Vec<String>,
    artist_search: Vec<String>,
    track_orders: [Vec<usize>; 4],
    album_orders: [Vec<AlbumIdx>; 4],
}

impl LibraryIndex {
    pub fn build(library: Library, overrides: &AlbumOverrides) -> Self {
        let Library {
            tracks, playlists, ..
        } = library;
        let albums = group_albums(&tracks, overrides);
        let mut by_id = HashMap::with_capacity(tracks.len());
        let mut by_pid = HashMap::with_capacity(tracks.len());
        for (pos, track) in tracks.iter().enumerate() {
            by_id.insert(track.id, pos);
            if !track.persistent_id.is_empty() {
                by_pid
                    .entry(track.persistent_id.to_ascii_uppercase())
                    .or_insert(pos);
            }
        }

        let mut track_albums = vec![0; tracks.len()];
        let mut track_ranks = vec![0; tracks.len()];
        let mut album_members = Vec::with_capacity(albums.len());
        let mut album_keys = Vec::with_capacity(albums.len());
        for (idx, album) in albums.iter().enumerate() {
            let members: Vec<_> = album.track_ids.iter().map(|id| by_id[id]).collect();
            for (rank, &pos) in members.iter().enumerate() {
                track_albums[pos] = idx;
                track_ranks[pos] = rank;
            }
            album_keys.push(AlbumKeys::new(
                album,
                members.iter().map(|&pos| &tracks[pos]),
            ));
            album_members.push(members);
        }

        let (artists, artist_search) = build_artists(&tracks, &albums, &track_albums, &album_keys);
        let genres = build_genres(&tracks);
        let track_orders = track_orders(&tracks, &track_albums, &track_ranks, &album_keys);
        let album_orders = album_orders(&album_keys);
        let track_search = tracks.iter().map(track_search_text).collect();
        let album_search = albums
            .iter()
            .map(|album| search_text([album.name.as_str(), album.artist.as_str()]))
            .collect();

        Self {
            tracks,
            playlists,
            by_id,
            by_pid,
            albums,
            album_members,
            track_albums,
            artists,
            genres,
            track_search,
            album_search,
            artist_search,
            track_orders,
            album_orders,
        }
    }

    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.by_id.get(&id).map(|&pos| &self.tracks[pos])
    }

    pub fn track_by_pid(&self, persistent_id: &str) -> Option<&Track> {
        self.by_pid
            .get(&persistent_id.to_ascii_uppercase())
            .map(|&pos| &self.tracks[pos])
    }

    pub fn albums(&self) -> &[Album] {
        &self.albums
    }

    pub fn album_of(&self, id: TrackId) -> Option<AlbumIdx> {
        self.by_id.get(&id).map(|&pos| self.track_albums[pos])
    }

    /// アルバムの全曲を収録順に返す。
    pub fn album_tracks(&self, album: AlbumIdx) -> impl Iterator<Item = &Track> {
        self.album_members
            .get(album)
            .into_iter()
            .flatten()
            .map(|&pos| &self.tracks[pos])
    }

    pub fn artists(&self) -> &[ArtistEntry] {
        &self.artists
    }

    pub fn genres(&self) -> &[GenreEntry] {
        &self.genres
    }

    pub fn playlists(&self) -> &[Playlist] {
        &self.playlists
    }

    pub fn find_albums(&self, query: &str, sort: AlbumSort) -> Vec<AlbumIdx> {
        let query = normalize_index_text(query);
        let order = &self.album_orders[sort as usize];
        if query.is_empty() {
            return order.clone();
        }
        let words: Vec<_> = query.split_whitespace().collect();
        order
            .iter()
            .copied()
            .filter(|&idx| {
                matches_words(&self.album_search[idx], &words)
                    || self.album_members[idx]
                        .iter()
                        .any(|&pos| matches_words(&self.track_search[pos], &words))
            })
            .collect()
    }

    pub fn find_artists(&self, query: &str) -> Vec<usize> {
        let query = normalize_index_text(query);
        let words: Vec<_> = query.split_whitespace().collect();
        self.artist_search
            .iter()
            .enumerate()
            .filter(|(_, name)| matches_words(name, &words))
            .map(|(idx, _)| idx)
            .collect()
    }

    pub fn find_tracks(&self, query: &str, sort: TrackSort) -> Vec<TrackId> {
        let query = normalize_index_text(query);
        let words: Vec<_> = query.split_whitespace().collect();
        self.track_orders[sort as usize]
            .iter()
            .copied()
            .filter(|&pos| matches_words(&self.track_search[pos], &words))
            .map(|pos| self.tracks[pos].id)
            .collect()
    }

    /// 入力の順序と同じ曲の繰り返しを保つ。ライブラリにない曲 ID は除く。
    pub fn filter_tracks(&self, ids: &[TrackId], query: &str) -> Vec<TrackId> {
        let query = normalize_index_text(query);
        let words: Vec<_> = query.split_whitespace().collect();
        ids.iter()
            .copied()
            .filter(|id| {
                self.by_id
                    .get(id)
                    .is_some_and(|&pos| matches_words(&self.track_search[pos], &words))
            })
            .collect()
    }
}

fn normalize_index_text(value: &str) -> String {
    let normalized = normalize(value);
    let mut folded = String::with_capacity(normalized.len());
    for c in normalized.chars() {
        match c {
            'ァ'..='ヶ' | 'ヽ'..='ヾ' => {
                folded.push(char::from_u32(c as u32 - 0x60).unwrap_or(c))
            }
            'ヷ' => folded.push_str("わ\u{3099}"),
            'ヸ' => folded.push_str("ゐ\u{3099}"),
            'ヹ' => folded.push_str("ゑ\u{3099}"),
            'ヺ' => folded.push_str("を\u{3099}"),
            _ => folded.push(c),
        }
    }
    folded
}

fn search_text<'a>(fields: impl IntoIterator<Item = &'a str>) -> String {
    fields
        .into_iter()
        .map(normalize_index_text)
        .collect::<Vec<_>>()
        .join("\0")
}

fn track_search_text(track: &Track) -> String {
    search_text(
        [
            Some(track.name.as_str()),
            track.artist.as_deref(),
            track.album_artist.as_deref(),
            track.album.as_deref(),
            track.composer.as_deref(),
            track.sort_name.as_deref(),
            track.sort_artist.as_deref(),
            track.sort_album_artist.as_deref(),
            track.sort_album.as_deref(),
        ]
        .into_iter()
        .flatten(),
    )
}

fn matches_words(text: &str, words: &[&str]) -> bool {
    words.iter().all(|word| text.contains(word))
}

fn nonblank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn artist_name(track: &Track) -> &str {
    nonblank(track.artist.as_deref()).unwrap_or(UNKNOWN_ARTIST)
}

fn sort_key(reading: Option<&str>, name: &str) -> String {
    let key = normalize_index_text(nonblank(reading).unwrap_or(name));
    match key.strip_prefix("the ") {
        Some(key) => key.to_owned(),
        None => key,
    }
}

#[derive(Default)]
struct Spellings<'a>(BTreeMap<&'a str, usize>);

impl<'a> Spellings<'a> {
    fn add(&mut self, value: &'a str) {
        *self.0.entry(value).or_default() += 1;
    }

    /// 最頻の表記を返す。同数なら文字列順で先のものを選ぶ。
    fn most_common(&self) -> Option<&'a str> {
        self.0
            .iter()
            .rev()
            .max_by_key(|(_, count)| *count)
            .map(|(&name, _)| name)
    }
}

struct AlbumKeys {
    name: String,
    artist: String,
    year: Option<u32>,
    added: Option<SystemTime>,
}

impl AlbumKeys {
    fn new<'a>(album: &Album, tracks: impl Iterator<Item = &'a Track>) -> Self {
        let display_artist = normalize_index_text(&album.artist);
        let mut names = Spellings::default();
        let mut artists = Spellings::default();
        let mut added = None;
        for track in tracks {
            if let Some(reading) = nonblank(track.sort_album.as_deref()) {
                names.add(reading);
            }
            if let Some(reading) = album_artist_reading(track, &display_artist) {
                artists.add(reading);
            }
            added = added.max(track.date_added);
        }
        Self {
            name: sort_key(names.most_common(), &album.name),
            artist: sort_key(artists.most_common(), &album.artist),
            year: album.year,
            added,
        }
    }
}

fn album_artist_reading<'a>(track: &'a Track, display_artist: &str) -> Option<&'a str> {
    [
        (
            track.album_artist.as_deref(),
            track.sort_album_artist.as_deref(),
        ),
        (track.artist.as_deref(), track.sort_artist.as_deref()),
    ]
    .into_iter()
    .find_map(|(name, reading)| {
        let reading = nonblank(reading)?;
        let name = nonblank(name)?;
        (normalize_index_text(name) == display_artist).then_some(reading)
    })
}

#[derive(Default)]
struct ArtistGroup<'a> {
    track_names: Spellings<'a>,
    album_names: Spellings<'a>,
    track_readings: Spellings<'a>,
    album_readings: Spellings<'a>,
    albums: Vec<AlbumIdx>,
    track_count: usize,
}

fn build_artists(
    tracks: &[Track],
    albums: &[Album],
    track_albums: &[AlbumIdx],
    album_keys: &[AlbumKeys],
) -> (Vec<ArtistEntry>, Vec<String>) {
    let mut groups: HashMap<_, ArtistGroup<'_>> = HashMap::new();
    for (idx, album) in albums.iter().enumerate() {
        let group = groups
            .entry(normalize_index_text(&album.artist))
            .or_default();
        group.album_names.add(&album.artist);
        group.albums.push(idx);
    }
    for (track, &idx) in tracks.iter().zip(track_albums) {
        let name = artist_name(track);
        let group = groups.entry(normalize_index_text(name)).or_default();
        group.track_names.add(name);
        group.track_count += 1;
        group.albums.push(idx);
        if let Some(reading) = nonblank(track.sort_artist.as_deref()) {
            group.track_readings.add(reading);
        }
    }
    for track in tracks {
        if let Some(name) = nonblank(track.album_artist.as_deref())
            && let Some(reading) = nonblank(track.sort_album_artist.as_deref())
            && let Some(group) = groups.get_mut(&normalize_index_text(name))
        {
            group.album_readings.add(reading);
        }
    }

    let mut entries: Vec<_> = groups
        .into_iter()
        .map(|(search, mut group)| {
            group.albums.sort_unstable_by_key(|&idx| {
                let album = &album_keys[idx];
                (oldest_first(album.year), &album.name, idx)
            });
            group.albums.dedup();
            let name = group
                .track_names
                .most_common()
                .or_else(|| group.album_names.most_common())
                .unwrap_or(UNKNOWN_ARTIST);
            let reading = group
                .track_readings
                .most_common()
                .or_else(|| group.album_readings.most_common());
            let key = sort_key(reading, name);
            let entry = ArtistEntry {
                name: name.to_owned(),
                albums: group.albums,
                track_count: group.track_count,
            };
            (key, search, entry)
        })
        .collect();
    entries.sort_unstable_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    entries
        .into_iter()
        .map(|(_, search, entry)| (entry, search))
        .unzip()
}

fn build_genres(tracks: &[Track]) -> Vec<GenreEntry> {
    let mut groups = BTreeMap::<_, (Spellings<'_>, Vec<TrackId>)>::new();
    for track in tracks {
        if let Some(name) = nonblank(track.genre.as_deref()) {
            let (names, ids) = groups.entry(normalize_index_text(name)).or_default();
            names.add(name);
            ids.push(track.id);
        }
    }
    groups
        .into_values()
        .filter_map(|(names, tracks)| {
            names.most_common().map(|name| GenreEntry {
                name: name.to_owned(),
                tracks,
            })
        })
        .collect()
}

fn oldest_first(year: Option<u32>) -> (bool, Option<u32>) {
    (year.is_none(), year)
}

fn album_orders(albums: &[AlbumKeys]) -> [Vec<AlbumIdx>; 4] {
    [
        AlbumSort::Name,
        AlbumSort::Artist,
        AlbumSort::YearNewest,
        AlbumSort::RecentlyAdded,
    ]
    .map(|sort| {
        let mut order: Vec<_> = (0..albums.len()).collect();
        order.sort_unstable_by(|&a, &b| {
            let (left, right) = (&albums[a], &albums[b]);
            let primary = match sort {
                AlbumSort::Name => left.name.cmp(&right.name),
                AlbumSort::Artist => left.artist.cmp(&right.artist),
                AlbumSort::YearNewest => right.year.cmp(&left.year),
                AlbumSort::RecentlyAdded => right.added.cmp(&left.added),
            };
            primary
                .then_with(|| (&left.artist, &left.name, a).cmp(&(&right.artist, &right.name, b)))
        });
        order
    })
}

fn track_orders(
    tracks: &[Track],
    track_albums: &[AlbumIdx],
    track_ranks: &[usize],
    albums: &[AlbumKeys],
) -> [Vec<usize>; 4] {
    let names: Vec<_> = tracks
        .iter()
        .map(|t| sort_key(t.sort_name.as_deref(), &t.name))
        .collect();
    let artists: Vec<_> = tracks
        .iter()
        .map(|t| sort_key(t.sort_artist.as_deref(), artist_name(t)))
        .collect();
    [
        TrackSort::Name,
        TrackSort::Artist,
        TrackSort::Album,
        TrackSort::RecentlyAdded,
    ]
    .map(|sort| {
        let mut order: Vec<_> = (0..tracks.len()).collect();
        order.sort_unstable_by(|&a, &b| {
            let (album_a, album_b) = (track_albums[a], track_albums[b]);
            let (left, right) = (&albums[album_a], &albums[album_b]);
            let compare_album =
                || (&left.name, &left.artist, album_a).cmp(&(&right.name, &right.artist, album_b));
            let compare_artist = || artists[a].cmp(&artists[b]);
            let primary = match sort {
                TrackSort::Name => names[a]
                    .cmp(&names[b])
                    .then_with(compare_artist)
                    .then_with(compare_album),
                TrackSort::Artist => compare_artist()
                    .then_with(|| oldest_first(left.year).cmp(&oldest_first(right.year)))
                    .then_with(compare_album),
                TrackSort::Album => compare_album(),
                TrackSort::RecentlyAdded => tracks[b]
                    .date_added
                    .cmp(&tracks[a].date_added)
                    .then_with(|| {
                        (&left.artist, &left.name, album_a).cmp(&(
                            &right.artist,
                            &right.name,
                            album_b,
                        ))
                    }),
            };
            primary.then_with(|| track_ranks[a].cmp(&track_ranks[b]))
        });
        order
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    fn track(id: TrackId, name: &str, artist: &str, album: &str, number: u32) -> Track {
        Track {
            id,
            persistent_id: format!("{id:016X}"),
            name: name.into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            track_number: Some(number),
            xml_order: id as usize,
            ..Track::default()
        }
    }

    fn build(tracks: Vec<Track>) -> LibraryIndex {
        LibraryIndex::build(
            Library {
                tracks,
                ..Library::default()
            },
            &AlbumOverrides::default(),
        )
    }

    fn ids(index: &LibraryIndex, album: AlbumIdx) -> Vec<TrackId> {
        index.album_tracks(album).map(|track| track.id).collect()
    }

    #[test]
    fn compilation_opens_in_full_from_each_artist() {
        let mut second = track(11, "雲針二号", "Ｍｏｏｎｗｉｒｅ", "雲針標本集", 2);
        second.genre = Some("ＳＹＮＴＨ".into());
        let mut first = track(10, "雲針一号", "Moonwire", "雲針標本集", 1);
        first.genre = Some("Synth".into());
        let library = Library {
            tracks: vec![
                second,
                first,
                track(12, "雲針三号", "Spindle Fog", "雲針標本集", 3),
                track(13, "雲針四号", "Moonwire", "雲針標本集", 4),
                track(14, "雲針五号", "", "雲針標本集", 5),
            ],
            playlists: vec![Playlist {
                name: "雲針抜粋".into(),
                track_ids: vec![13, 10],
                ..Playlist::default()
            }],
            ..Library::default()
        };
        let index = std::thread::spawn(move || {
            Arc::new(LibraryIndex::build(library, &AlbumOverrides::default()))
        })
        .join()
        .unwrap();
        let album = index.album_of(10).unwrap();
        assert_eq!(index.albums()[album].artist, "Various Artists");
        for (query, name, count) in [
            ("ＭＯＯＮＷＩＲＥ", "Moonwire", 3),
            ("spindle", "Spindle Fog", 1),
            ("various", "Various Artists", 0),
            ("不明", UNKNOWN_ARTIST, 1),
        ] {
            let found = index.find_artists(query);
            assert_eq!(found.len(), 1);
            let entry = &index.artists()[found[0]];
            assert_eq!(entry.name, name);
            assert_eq!(entry.track_count, count);
            assert_eq!(entry.albums, [album]);
            assert_eq!(ids(&index, entry.albums[0]), [10, 11, 12, 13, 14]);
        }
        assert_eq!(index.track_by_pid("000000000000000a"), index.track(10));
        assert_eq!(
            index.genres(),
            &[GenreEntry {
                name: "Synth".into(),
                tracks: vec![11, 10]
            }]
        );
        assert_eq!(index.playlists()[0].track_ids, [13, 10]);
        assert!(index.track(999).is_none());
        assert!(index.track_by_pid("").is_none());
        assert_eq!(index.album_of(999), None);
        assert!(ids(&index, 999).is_empty());
    }

    #[test]
    fn search_requires_all_words_within_one_album_description_or_one_track() {
        let mut first = track(1, "カナリヤーＡＢ", "霧のねじ", "薄明装置", 1);
        first.album_artist = Some("針金工房".into());
        first.composer = Some("作曲ねこ".into());
        first.sort_name = Some("ﾐｽﾞｸｷﾞ".into());
        first.sort_artist = Some("ｷﾘﾉﾈｼﾞ".into());
        first.sort_album_artist = Some("ﾊﾘｶﾞﾈｺｳﾎﾞｳ".into());
        first.sort_album = Some("ﾊｸﾒｲｿｳﾁ".into());
        let mut second = track(2, "斜光ループ", "硝子のばね", "薄明装置", 2);
        second.album_artist = first.album_artist.clone();
        let index = build(vec![first, second]);
        let album = index.album_of(1).unwrap();

        for query in [
            "ｶﾅﾘﾔｰab　作曲ネコ",
            "みずくぎ ＡＢ　キリノネジ",
            "はりがねこうぼう　はくめいそうち",
        ] {
            assert_eq!(index.find_tracks(query, TrackSort::Name), [1]);
            assert_eq!(index.find_albums(query, AlbumSort::Name), [album]);
        }
        assert_eq!(index.find_albums("薄明　針金", AlbumSort::Name), [album]);
        assert!(
            index
                .find_albums("カナリヤー 斜光", AlbumSort::Name)
                .is_empty()
        );
        assert!(index.find_tracks("ab霧", TrackSort::Name).is_empty());
        assert!(index.find_artists("きりのねじ").is_empty());
        assert_eq!(index.find_artists("針金").len(), 1);
        assert_eq!(index.filter_tracks(&[2, 1, 2, 999], "針金"), [2, 1, 2]);
        assert_eq!(index.filter_tracks(&[2, 1, 2], "　"), [2, 1, 2]);
        assert_eq!(index.find_tracks("　", TrackSort::Album), [1, 2]);
        assert_eq!(index.find_albums("", AlbumSort::Name), [album]);
    }

    #[test]
    fn all_sort_orders_use_readings_and_album_order() {
        let mut old_second = track(1, "雲釘の弧", "Zed Hinge", "Zulu Loom", 1);
        old_second.disc_number = Some(2);
        old_second.year = Some(2022);
        old_second.sort_name = Some("The Knot".into());
        old_second.sort_album = Some("The Aster".into());
        old_second.date_added = Some(UNIX_EPOCH + Duration::from_secs(5));
        let mut old_first = old_second.clone();
        old_first.id = 2;
        old_first.persistent_id = format!("{:016X}", 2);
        old_first.disc_number = Some(1);
        old_first.sort_name = Some("Knot".into());
        old_first.date_added = None;
        let mut new = track(3, "Aperture Shard", "Zed Hinge", "The Beacon", 1);
        new.year = Some(2042);
        new.date_added = Some(UNIX_EPOCH + Duration::from_secs(8));
        let mut other = track(4, "Zenith Dust", "Beta Coil", "Cinder", 1);
        other.year = Some(2032);
        other.album_artist = Some("Beta Coil".into());
        other.sort_album_artist = Some("The Able".into());
        other.sort_artist = Some("The Able".into());
        other.date_added = new.date_added;
        let undated = track(5, "Knot", "Zed Hinge", "The Ember", 1);
        let index = build(vec![old_second, old_first, new, other, undated]);

        for (sort, expected) in [
            (AlbumSort::Name, [1, 3, 4, 5]),
            (AlbumSort::Artist, [4, 1, 3, 5]),
            (AlbumSort::YearNewest, [3, 4, 1, 5]),
            (AlbumSort::RecentlyAdded, [4, 3, 1, 5]),
        ] {
            assert_eq!(
                index.find_albums("", sort),
                expected.map(|id| index.album_of(id).unwrap())
            );
        }
        for (sort, expected) in [
            (TrackSort::Name, [3, 2, 1, 5, 4]),
            (TrackSort::Artist, [4, 2, 1, 3, 5]),
            (TrackSort::Album, [2, 1, 3, 4, 5]),
            (TrackSort::RecentlyAdded, [4, 3, 1, 2, 5]),
        ] {
            assert_eq!(index.find_tracks("", sort), expected);
        }
        let artist = &index.artists()[index.find_artists("zed")[0]];
        assert_eq!(
            artist.albums,
            [1, 3, 5].map(|id| index.album_of(id).unwrap())
        );
        assert_eq!(index.find_tracks("zed", TrackSort::Artist), [2, 1, 3, 5]);
    }

    #[test]
    fn tracks_from_same_named_albums_stay_together() {
        let tracks = vec![
            track(1, "折り紙式電位計", "擬似クロム", "合成観測録", 1),
            track(2, "折り紙式電位計", "擬似クロム", "合成観測録", 1),
            track(3, "折り紙式電位計", "擬似クロム", "合成観測録", 2),
            track(4, "折り紙式電位計", "擬似クロム", "合成観測録", 2),
        ];
        let index = build(tracks);
        assert_eq!(index.albums().len(), 2);
        assert_eq!(index.album_of(1), index.album_of(3));
        assert_eq!(index.album_of(2), index.album_of(4));
        assert_ne!(index.album_of(1), index.album_of(2));
        for sort in [
            TrackSort::Name,
            TrackSort::Artist,
            TrackSort::Album,
            TrackSort::RecentlyAdded,
        ] {
            assert_eq!(index.find_tracks("折り紙", sort), [1, 3, 2, 4]);
        }
    }
}
