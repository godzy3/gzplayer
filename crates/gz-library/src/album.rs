//! アルバム名と収録位置から曲をまとめる。判定例は docs/album-grouping.md を参照。

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::{Track, TrackId};

const VARIOUS: &str = "Various Artists";
const UNTITLED: &str = "(アルバム名なし)";

/// ライブラリ内のアルバム。再生できない曲も曲順に含める。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Album {
    /// 収録曲のうち辞書順で最小の Persistent ID。
    pub key: String,
    pub name: String,
    pub artist: String,
    pub compilation: bool,
    pub year: Option<u32>,
    pub disc_count: u32,
    /// 長さが分かる曲の合計（ミリ秒）。
    pub duration_ms: u64,
    pub track_ids: Vec<TrackId>,
}

/// Persistent ID で自動判定を上書きする。JSON ではどちらの項目も省略できる。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlbumOverrides {
    /// 各リストを独立した 1 枚にする。複数に指定された曲は先のリストを優先する。
    pub merge: Vec<Vec<String>>,
    /// 各曲を 1 曲だけのアルバムにする。merge より優先する。
    pub separate: Vec<String>,
}

#[derive(PartialEq, Eq, Hash)]
enum Bucket {
    Named(String),
    Untitled(String),
    Manual(usize),
}

/// 全曲を一度ずつ収録し、表示名、キーの順で返す。
pub fn group_albums(tracks: &[Track], overrides: &AlbumOverrides) -> Vec<Album> {
    let mut manual = HashMap::new();
    for (index, ids) in overrides.merge.iter().enumerate() {
        for id in ids.iter().filter(|id| !id.is_empty()) {
            manual.entry(id.to_ascii_uppercase()).or_insert(index);
        }
    }
    let separate: HashSet<_> = overrides
        .separate
        .iter()
        .map(|id| id.to_ascii_uppercase())
        .collect();
    let mut buckets: HashMap<Bucket, Vec<&Track>> = HashMap::new();
    let mut albums = Vec::new();
    for track in tracks {
        let id = track.persistent_id.to_ascii_uppercase();
        if !id.is_empty() && separate.contains(&id) {
            albums.push(album(vec![track]));
            continue;
        }
        let bucket = if let Some(&index) = manual.get(&id) {
            Bucket::Manual(index)
        } else if let Some(name) = text(&track.album) {
            Bucket::Named(normalize(name))
        } else {
            Bucket::Untitled(normalize(text(&track.artist).unwrap_or_default()))
        };
        buckets.entry(bucket).or_default().push(track);
    }
    for (bucket, tracks) in buckets {
        if matches!(bucket, Bucket::Named(_)) {
            albums.extend(split_collisions(tracks).into_iter().map(album));
        } else {
            albums.push(album(tracks));
        }
    }
    albums.sort_by(|a, b| (&a.name, &a.key).cmp(&(&b.name, &b.key)));
    albums
}

fn text(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

pub(crate) fn normalize(value: &str) -> String {
    let mut folded = String::new();
    for c in value.nfkc() {
        // 大文字を経由して語末の ς や ß も展開する。Unicode の既定の
        // casefold で大文字に揃うチェロキー文字と、往復で変わる文字は別扱い。
        match c {
            '〜' => folded.push('~'),
            'ı' => folded.push(c),
            'ẞ' => folded.push_str("ss"),
            '\u{13a0}'..='\u{13ff}' | '\u{ab70}'..='\u{abbf}' => folded.extend(c.to_uppercase()),
            _ => folded.extend(c.to_uppercase().flat_map(char::to_lowercase)),
        }
    }
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn disc(track: &Track) -> u32 {
    track.disc_number.unwrap_or(1).max(1)
}

fn number(track: &Track) -> Option<u32> {
    track.track_number.filter(|&n| n > 0)
}

/// 同じ位置にある曲の最大数だけ盤を作る。曲番がない曲は重複とみなさない。
fn split_collisions(tracks: Vec<&Track>) -> Vec<Vec<&Track>> {
    let mut positions: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for &track in &tracks {
        if let Some(n) = number(track) {
            positions.entry((disc(track), n)).or_default().push(track);
        }
    }
    let Some((&pivot, _)) = positions
        .iter()
        .filter(|(_, group)| group.len() > 1)
        .max_by_key(|(pos, group)| (group.len(), Reverse(*pos)))
    else {
        return vec![tracks];
    };

    // 同点でも XML の並びや Track ID の振り直しに左右されないようにする。
    let mut seeds = positions.remove(&pivot).unwrap_or_default();
    seeds.sort_by_key(|t| (&t.persistent_id, t.id));
    let mut groups: Vec<_> = seeds.iter().map(|&t| vec![t]).collect();
    for mut slot in positions.into_values() {
        slot.sort_by_key(|t| (&t.persistent_id, t.id));
        // 同じ位置では一致の強い組から決め、同じ盤を二度選ばない。
        let mut pairs = Vec::new();
        for (i, &track) in slot.iter().enumerate() {
            for (j, &seed) in seeds.iter().enumerate() {
                pairs.push((Reverse(affinity(track, seed)), i, j));
            }
        }
        pairs.sort_unstable();
        let mut assigned = vec![false; slot.len()];
        let mut used = vec![false; seeds.len()];
        for (_, i, j) in pairs {
            if !assigned[i] && !used[j] {
                groups[j].push(slot[i]);
                assigned[i] = true;
                used[j] = true;
            }
        }
    }
    for track in tracks.into_iter().filter(|t| number(t).is_none()) {
        let index = seeds
            .iter()
            .enumerate()
            .max_by_key(|&(i, seed)| (affinity(track, seed), Reverse(i)))
            .map_or(0, |(i, _)| i);
        groups[index].push(track);
    }
    groups
}

/// 一致、未記入、不一致の順に優先する。
fn agreement<T: Eq>(a: Option<T>, b: Option<T>) -> i8 {
    match (a, b) {
        (Some(a), Some(b)) if a == b => 1,
        (Some(_), Some(_)) => -1,
        _ => 0,
    }
}

fn affinity(a: &Track, b: &Track) -> (i8, i8, i8, i8, bool) {
    // 複数枚組ではディスクごとに総曲数が違ってよい。
    let count = if disc(a) == disc(b) {
        agreement(
            a.track_count.filter(|&n| n > 0),
            b.track_count.filter(|&n| n > 0),
        )
    } else {
        0
    };
    (
        count,
        agreement(
            text(&a.album_artist).map(normalize),
            text(&b.album_artist).map(normalize),
        ),
        agreement(
            text(&a.artist).map(normalize),
            text(&b.artist).map(normalize),
        ),
        agreement(a.year.filter(|&n| n > 0), b.year.filter(|&n| n > 0)),
        text(&a.album) == text(&b.album),
    )
}

/// 最頻値。同数なら小さい方を選ぶ。
fn mode<T: Ord>(values: impl Iterator<Item = T>) -> Option<T> {
    let mut counts = BTreeMap::new();
    for value in values {
        *counts.entry(value).or_insert(0usize) += 1;
    }
    counts
        .into_iter()
        .rev()
        .max_by_key(|&(_, n)| n)
        .map(|(value, _)| value)
}

fn display_artist<'a>(tracks: &[&'a Track]) -> &'a str {
    let key = text(&tracks[0].artist).map(normalize);
    let same_artist = key.is_some() && tracks.iter().all(|t| text(&t.artist).map(normalize) == key);
    // 曲ごとにアーティストが違うとき、ごく一部の曲にだけ記入されたアルバムアーティストは
    // 全体の名前にしない。
    let named = tracks.iter().filter_map(|t| text(&t.album_artist));
    if (same_artist || named.clone().count() * 2 >= tracks.len())
        && let Some(name) = mode(named)
    {
        return name;
    }
    if same_artist {
        return mode(tracks.iter().filter_map(|t| text(&t.artist))).unwrap_or(VARIOUS);
    }
    VARIOUS
}

fn album(mut tracks: Vec<&Track>) -> Album {
    tracks.sort_by_key(|t| (disc(t), number(t).is_none(), number(t), t.xml_order));
    let key = tracks
        .iter()
        .filter(|t| !t.persistent_id.is_empty())
        .map(|t| t.persistent_id.to_ascii_uppercase())
        .min()
        .unwrap_or_else(|| {
            format!(
                "track:{}",
                tracks.iter().map(|t| t.id).min().unwrap_or_default()
            )
        });
    let artist = display_artist(&tracks);
    Album {
        key,
        name: mode(tracks.iter().filter_map(|t| text(&t.album)))
            .unwrap_or(UNTITLED)
            .to_owned(),
        artist: artist.to_owned(),
        compilation: tracks.iter().any(|t| t.compilation)
            || tracks
                .iter()
                .any(|t| text(&t.album_artist).is_some_and(|s| normalize(s) == "various artists")),
        year: mode(tracks.iter().filter_map(|t| t.year.filter(|&n| n > 0))),
        disc_count: tracks
            .iter()
            .map(|t| disc(t).max(t.disc_count.unwrap_or_default()))
            .max()
            .unwrap_or(1),
        duration_ms: tracks
            .iter()
            .filter_map(|t| t.duration_ms)
            .fold(0, u64::saturating_add),
        track_ids: tracks.iter().map(|t| t.id).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_album_artist_does_not_name_the_whole_album() {
        let mut tracks: Vec<Track> = (1..=4)
            .map(|n| Track {
                id: n,
                artist: Some(format!("Artist {n}")),
                album: Some("Shade".into()),
                track_number: Some(n),
                ..Track::default()
            })
            .collect();
        tracks[2].album_artist = Some("Artist 3".into());
        let name = |tracks: &[Track]| {
            group_albums(tracks, &AlbumOverrides::default())[0]
                .artist
                .clone()
        };
        assert_eq!(name(&tracks), VARIOUS);
        tracks[0].album_artist = Some("Artist 3".into());
        assert_eq!(name(&tracks), "Artist 3");
    }
}
