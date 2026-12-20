//! 起動中の iTunes、CD-Text、MusicBrainz、iTunes ライブラリから盤と曲の情報を探す。

mod itunes;
mod musicbrainz;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gz_library::storage::{StorageError, load_or_default, save_atomic};
use gz_library::{Album, Track, TrackId};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::{CdText, Toc, TocTrack, toc::SESSION_GAP};

const CACHE_FILE: &str = "cd_cache.json";
static CACHE_LOCK: Mutex<()> = Mutex::new(());
/// ほかで見つからないとき、iTunes が曲名を調べ終えるのを待つ長さ。
const ITUNES_WAIT: Duration = Duration::from_secs(20);
type Cache = BTreeMap<String, Vec<DiscMetadata>>;

/// メタデータの取得元。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MetadataSource {
    CdText,
    MusicBrainz,
    /// 起動中の iTunes が表示している曲名。
    ITunes,
    ITunesLibrary,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscMetadata {
    pub source: MetadataSource,
    pub album: Option<String>,
    pub artist: Option<String>,
    pub year: Option<u32>,
    /// TOC の音声トラックごとに 1 件。
    pub tracks: Vec<DiscTrack>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscTrack {
    pub number: u8,
    pub title: Option<String>,
    pub artist: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookupResult {
    /// 先頭が既定の候補。情報が得られなかった場合も 1 件返す。
    pub candidates: Vec<DiscMetadata>,
    pub warnings: Vec<String>,
}

/// MusicBrainz の Disc ID（28 文字）。
pub fn disc_id(toc: &Toc) -> String {
    let mut last = toc.last_track;
    let mut leadout = toc.leadout_lba;
    if let Some(index) = toc.tracks.iter().rposition(|track| track.is_audio)
        && let Some(data) = toc.tracks.get(index + 1)
    {
        last = toc.tracks[index].number;
        leadout = data.start_lba.saturating_sub(SESSION_GAP);
    }

    let mut offsets = [0; 99];
    for track in &toc.tracks {
        if (1..=last.min(99)).contains(&track.number) {
            offsets[usize::from(track.number - 1)] = u64::from(track.start_lba) + 150;
        }
    }
    let mut input = format!(
        "{:02X}{last:02X}{:08X}",
        toc.first_track,
        u64::from(leadout) + 150
    );
    for offset in offsets {
        let _ = write!(input, "{offset:08X}");
    }
    STANDARD
        .encode(Sha1::digest(input.as_bytes()))
        .replace('+', ".")
        .replace('/', "_")
        .replace('=', "-")
}

/// 呼び出し側のワーカースレッドで実行する。ディスク I/O と通信を行う。
pub fn lookup(
    toc: &Toc,
    cd_text: Option<&CdText>,
    library: Option<(&[Album], &HashMap<TrackId, &Track>)>,
    cache_dir: &Path,
) -> LookupResult {
    lookup_sources(
        toc,
        cd_text,
        library,
        cache_dir,
        |audio, wait| itunes::lookup(toc, audio, wait),
        musicbrainz::fetch,
    )
}

/// この PC の iTunes に触れずに照会する。
#[cfg(test)]
fn lookup_with(
    toc: &Toc,
    cd_text: Option<&CdText>,
    library: Option<(&[Album], &HashMap<TrackId, &Track>)>,
    cache_dir: &Path,
    fetch: impl FnOnce(&str) -> Result<Option<Vec<u8>>, musicbrainz::Error>,
) -> LookupResult {
    lookup_sources(toc, cd_text, library, cache_dir, |_, _| None, fetch)
}

fn lookup_sources(
    toc: &Toc,
    cd_text: Option<&CdText>,
    library: Option<(&[Album], &HashMap<TrackId, &Track>)>,
    cache_dir: &Path,
    mut itunes: impl FnMut(&[&TocTrack], Duration) -> Option<DiscMetadata>,
    fetch: impl FnOnce(&str) -> Result<Option<Vec<u8>>, musicbrainz::Error>,
) -> LookupResult {
    let mut warnings = Vec::new();
    let audio: Vec<_> = toc.tracks.iter().filter(|track| track.is_audio).collect();
    if audio.is_empty() {
        return LookupResult {
            candidates: vec![empty_metadata(&audio)],
            warnings,
        };
    }

    let id = disc_id(toc);
    let path = cache_dir.join(CACHE_FILE);
    let cached = {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        load_or_default::<Cache>(&path).remove(&id)
    };
    if let Some(candidates) = cached.filter(|candidates| !candidates.is_empty()) {
        return LookupResult {
            candidates,
            warnings,
        };
    }

    // 利用者が見ている名前と揃うので、iTunes の表示を最優先にする。
    let mut candidates = if let Some(found) = itunes(&audio, Duration::ZERO) {
        vec![found]
    } else if let Some(text) = cd_text.and_then(|text| from_cd_text(text, &audio)) {
        vec![text]
    } else {
        let online = fetch(&id).and_then(|body| match body {
            Some(body) => musicbrainz::candidates(&body, &id, &audio).map_err(Into::into),
            None => Ok(Vec::new()),
        });
        let candidates = match online {
            Ok(candidates) => candidates,
            Err(error) => {
                warnings.push(format!("MusicBrainz の照会に失敗しました: {error}"));
                Vec::new()
            }
        };
        if candidates.is_empty() {
            library.map_or_else(Vec::new, |(albums, tracks)| {
                match_lengths(toc, &audio, albums, tracks)
            })
        } else {
            candidates
        }
    };

    if candidates.is_empty() {
        candidates.extend(itunes(&audio, ITUNES_WAIT));
    }
    if candidates.is_empty() {
        return LookupResult {
            candidates: vec![empty_metadata(&audio)],
            warnings,
        };
    }

    if warnings.is_empty() || candidates[0].source == MetadataSource::ITunes {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let mut cache: Cache = load_or_default(&path);
        if let Some(existing) = cache.get(&id).filter(|candidates| !candidates.is_empty()) {
            return LookupResult {
                candidates: existing.clone(),
                warnings,
            };
        }
        cache.insert(id, candidates.clone());
        if let Err(error) = save_atomic(&path, &cache) {
            warnings.push(format!(
                "CD メタデータのキャッシュを保存できませんでした: {error}"
            ));
        }
    }
    LookupResult {
        candidates,
        warnings,
    }
}

/// 保存済みの候補を先頭に移す。キャッシュにない候補は追加しない。
pub fn remember_choice(
    toc: &Toc,
    choice: &DiscMetadata,
    cache_dir: &Path,
) -> Result<(), StorageError> {
    let path = cache_dir.join(CACHE_FILE);
    let _guard = CACHE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let mut cache: Cache = load_or_default(&path);
    if let Some(candidates) = cache.get_mut(&disc_id(toc))
        && let Some(index) = candidates.iter().position(|candidate| candidate == choice)
        && index != 0
    {
        let choice = candidates.remove(index);
        candidates.insert(0, choice);
        save_atomic(&path, &cache)?;
    }
    Ok(())
}

fn empty_metadata(audio: &[&TocTrack]) -> DiscMetadata {
    DiscMetadata {
        source: MetadataSource::None,
        album: None,
        artist: None,
        year: None,
        tracks: audio
            .iter()
            .map(|track| DiscTrack {
                number: track.number,
                title: None,
                artist: None,
            })
            .collect(),
    }
}

fn nonblank(value: Option<&str>) -> Option<String> {
    value
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn from_cd_text(text: &CdText, audio: &[&TocTrack]) -> Option<DiscMetadata> {
    let album = nonblank(text.album.as_deref())?;
    let tracks: Vec<_> = audio
        .iter()
        .map(|track| {
            let entry = usize::from(track.number)
                .checked_sub(1)
                .and_then(|index| text.tracks.get(index));
            DiscTrack {
                number: track.number,
                title: nonblank(entry.and_then(|entry| entry.title.as_deref())),
                artist: nonblank(entry.and_then(|entry| entry.artist.as_deref())),
            }
        })
        .collect();
    if tracks.iter().filter(|track| track.title.is_some()).count() < audio.len().div_ceil(2) {
        return None;
    }
    Some(DiscMetadata {
        source: MetadataSource::CdText,
        album: Some(album),
        artist: nonblank(text.album_artist.as_deref()),
        year: None,
        tracks,
    })
}

fn match_lengths(
    toc: &Toc,
    audio: &[&TocTrack],
    albums: &[Album],
    tracks: &HashMap<TrackId, &Track>,
) -> Vec<DiscMetadata> {
    // ミリ秒とセクタを 1/75000 秒単位に揃え、丸めずに比較する。
    let Some(lengths) = audio
        .iter()
        .map(|track| {
            toc.audio_sectors(track.number)
                .map(|sectors| u128::from(sectors) * 1000)
        })
        .collect::<Option<Vec<_>>>()
    else {
        return Vec::new();
    };

    let mut matches = Vec::new();
    for album in albums {
        let Some(album_tracks) = album
            .track_ids
            .iter()
            .map(|id| tracks.get(id).copied())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let mut discs: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for track in album_tracks {
            discs
                .entry(track.disc_number.unwrap_or(1).max(1))
                .or_default()
                .push(track);
        }
        for disc in discs.into_values().filter(|disc| disc.len() == audio.len()) {
            let Some(score) = disc
                .iter()
                .zip(&lengths)
                .try_fold(0, |score, (track, &length)| {
                    let delta = (u128::from(track.duration_ms?) * 75).abs_diff(length);
                    (delta <= 2000 * 75).then_some(score + delta)
                })
            else {
                continue;
            };
            matches.push((
                score,
                DiscMetadata {
                    source: MetadataSource::ITunesLibrary,
                    album: nonblank(Some(&album.name)),
                    artist: nonblank(Some(&album.artist)),
                    year: album.year,
                    tracks: audio
                        .iter()
                        .zip(disc)
                        .map(|(audio, track)| DiscTrack {
                            number: audio.number,
                            title: nonblank(Some(&track.name)),
                            artist: nonblank(track.artist.as_deref()),
                        })
                        .collect(),
                },
            ));
        }
    }
    matches.sort_by_key(|(score, _)| *score);
    matches
        .into_iter()
        .map(|(_, candidate)| candidate)
        .collect()
}

#[cfg(test)]
mod tests;
