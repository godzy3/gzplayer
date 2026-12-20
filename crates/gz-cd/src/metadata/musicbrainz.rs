use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{DiscMetadata, DiscTrack, MetadataSource, TocTrack, nonblank};

const USER_AGENT: &str = concat!(
    "gzplayer/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/godzy3/gzplayer )"
);
const TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_INTERVAL: Duration = Duration::from_secs(1);
const RETRY_DELAY: Duration = Duration::from_secs(2);
static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("通信がタイムアウトしました")]
    Timeout,
    #[error("HTTP {0}")]
    Status(u16),
    #[error("{0}")]
    Http(#[from] ureq::Error),
    #[error("応答の JSON が不正です: {0}")]
    Json(#[from] serde_json::Error),
}

pub(super) fn fetch(id: &str) -> Result<Option<Vec<u8>>, Error> {
    fetch_with(|earliest, deadline| request(id, earliest, deadline))
}

fn fetch_with(
    mut request: impl FnMut(Instant, Instant) -> Result<Vec<u8>, Error>,
) -> Result<Option<Vec<u8>>, Error> {
    let start = Instant::now();
    let deadline = start + TIMEOUT;
    let result = match request(start, deadline) {
        Err(Error::Status(503)) => request(Instant::now() + RETRY_DELAY, deadline),
        result => result,
    };
    match result {
        Ok(body) => Ok(Some(body)),
        Err(Error::Status(404)) => Ok(None),
        Err(error) => Err(error),
    }
}

fn wait_for_request(earliest: Instant, deadline: Instant) -> Result<Duration, Error> {
    loop {
        let delay = {
            let mut last = LAST_REQUEST
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let now = Instant::now();
            let ready = earliest.max(last.map_or(now, |last| last + REQUEST_INTERVAL));
            if now.max(ready) >= deadline {
                return Err(Error::Timeout);
            }
            if ready <= now {
                *last = Some(now);
                return Ok(deadline - now);
            }
            ready - now
        };
        thread::sleep(delay);
    }
}

fn request(id: &str, earliest: Instant, deadline: Instant) -> Result<Vec<u8>, Error> {
    let url =
        format!("https://musicbrainz.org/ws/2/discid/{id}?inc=recordings+artist-credits&fmt=json");
    let agent = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .new_agent();
    let remaining = wait_for_request(earliest, deadline)?;
    let mut response = agent
        .get(url)
        .config()
        .timeout_global(Some(remaining))
        .build()
        .call()?;
    if !response.status().is_success() {
        return Err(Error::Status(response.status().as_u16()));
    }
    Ok(response.body_mut().read_to_vec()?)
}

#[derive(Deserialize)]
struct Response {
    // CD スタブ（未確認の登録）の応答には無い。
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Release {
    title: Option<String>,
    country: Option<String>,
    date: Option<String>,
    #[serde(default)]
    artist_credit: Vec<Credit>,
    #[serde(default)]
    media: Vec<Medium>,
}

#[derive(Deserialize)]
struct Medium {
    #[serde(default)]
    discs: Vec<Disc>,
    #[serde(default)]
    tracks: Vec<Track>,
}

#[derive(Deserialize)]
struct Disc {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Track {
    position: Option<usize>,
    title: Option<String>,
    #[serde(default)]
    artist_credit: Vec<Credit>,
    recording: Option<Recording>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Recording {
    title: Option<String>,
    #[serde(default)]
    artist_credit: Vec<Credit>,
}

#[derive(Deserialize)]
struct Credit {
    name: String,
    #[serde(default)]
    joinphrase: String,
}

fn artist(credits: &[Credit]) -> Option<String> {
    let joined: String = credits
        .iter()
        .flat_map(|credit| [credit.name.as_str(), credit.joinphrase.as_str()])
        .collect();
    nonblank(Some(&joined))
}

pub(super) fn candidates(
    body: &[u8],
    id: &str,
    audio: &[&TocTrack],
) -> Result<Vec<DiscMetadata>, serde_json::Error> {
    let response: Response = serde_json::from_slice(body)?;
    Ok(ranked_candidates(response.releases, id, audio))
}

fn ranked_candidates(
    mut releases: Vec<Release>,
    id: &str,
    audio: &[&TocTrack],
) -> Vec<DiscMetadata> {
    releases.sort_by(|a, b| release_order(a).cmp(&release_order(b)));
    let mut candidates = Vec::new();
    for release in releases {
        let Some(medium) = release.media.iter().find(|medium| {
            !medium.tracks.is_empty() && medium.discs.iter().any(|disc| disc.id == id)
        }) else {
            continue;
        };
        let mut tracks: Vec<_> = audio
            .iter()
            .map(|track| DiscTrack {
                number: track.number,
                title: None,
                artist: None,
            })
            .collect();
        for (index, track) in medium.tracks.iter().enumerate() {
            // MusicBrainz の position は曲順。TOC のトラック番号は別に保持する。
            let position = track.position.unwrap_or(index + 1);
            let Some(target) = position
                .checked_sub(1)
                .and_then(|index| tracks.get_mut(index))
            else {
                continue;
            };
            let recording = track.recording.as_ref();
            target.title = nonblank(track.title.as_deref())
                .or_else(|| nonblank(recording.and_then(|recording| recording.title.as_deref())));
            target.artist = artist(&track.artist_credit)
                .or_else(|| recording.and_then(|recording| artist(&recording.artist_credit)));
        }
        let candidate = DiscMetadata {
            source: MetadataSource::MusicBrainz,
            album: nonblank(release.title.as_deref()),
            artist: artist(&release.artist_credit),
            year: release
                .date
                .as_deref()
                .and_then(|date| date.get(..4))
                .filter(|year| year.bytes().all(|byte| byte.is_ascii_digit()))
                .and_then(|year| year.parse().ok()),
            tracks,
        };
        if !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
}

fn release_order(release: &Release) -> (bool, bool, &str) {
    let date = release.date.as_deref().unwrap_or_default();
    (
        release.country.as_deref() != Some("JP"),
        date.is_empty(),
        date,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_503_once_with_same_deadline_and_delayed_start() {
        let mut calls = Vec::new();
        let result = fetch_with(|earliest, deadline| {
            calls.push((earliest, deadline));
            Err(Error::Status(503))
        });
        assert!(matches!(result, Err(Error::Status(503))));
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, calls[1].1);
        assert!(calls[1].0 >= calls[0].0 + RETRY_DELAY);
    }

    #[test]
    fn maps_404_to_absence_without_retry() {
        let mut calls = 0;
        let result = fetch_with(|_, _| {
            calls += 1;
            Err(Error::Status(404))
        });
        assert!(result.unwrap().is_none());
        assert_eq!(calls, 1);
    }
}
