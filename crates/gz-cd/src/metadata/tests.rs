use super::*;
use crate::CdTextTrack;
use serde_json::{Value, json};

fn toc(starts: &[u32], leadout_lba: u32) -> Toc {
    Toc {
        first_track: 1,
        last_track: starts.len() as u8,
        tracks: starts
            .iter()
            .enumerate()
            .map(|(index, &start_lba)| TocTrack {
                number: index as u8 + 1,
                start_lba,
                is_audio: true,
            })
            .collect(),
        leadout_lba,
    }
}

#[test]
fn disc_id_matches_musicbrainz_example() {
    let toc = toc(&[0, 15_213, 32_164, 46_442, 63_264, 80_339], 95_312);
    assert_eq!(disc_id(&toc), "49HHV7Eb8UKF3aQiNmu1GR8vKTY-");
}

#[test]
fn enhanced_disc_uses_audio_leadout() {
    let audio = toc(&[0, 3000, 7000], 12_000);
    let mut enhanced = audio.clone();
    enhanced.last_track = 4;
    enhanced.leadout_lba = 50_000;
    enhanced.tracks.push(TocTrack {
        number: 4,
        start_lba: 12_000 + SESSION_GAP,
        is_audio: false,
    });
    assert_eq!(disc_id(&audio), disc_id(&enhanced));
}

#[test]
fn leading_data_track_keeps_toc_numbering() {
    let mut toc = toc(&[0, 750, 1500], 2250);
    toc.tracks[0].is_audio = false;
    let mut input = String::from("010300000960000000960000038400000672");
    input.push_str(&"00000000".repeat(96));
    assert_eq!(
        disc_id(&toc),
        STANDARD
            .encode(Sha1::digest(input))
            .replace('+', ".")
            .replace('/', "_")
            .replace('=', "-")
    );
    let audio: Vec<_> = toc.tracks.iter().filter(|track| track.is_audio).collect();
    let candidates =
        musicbrainz::candidates(&response(&disc_id(&toc)), &disc_id(&toc), &audio).unwrap();
    assert_eq!(candidates[0].tracks[0].number, 2);
    assert_eq!(candidates[0].tracks[0].title.as_deref(), Some("First song"));
    assert_eq!(candidates[0].tracks[1].number, 3);
}

fn release(id: &str, title: &str, country: &str, date: &str) -> Value {
    json!({
        "title": title, "country": country, "date": date,
        "artist-credit": [{"name": "Amber", "joinphrase": " & "}, {"name": "Blue"}],
        "media": [
            {"discs": [{"id": "different"}], "tracks": [{"title": "Other disc"}]},
            {"discs": [{"id": id}], "tracks": [
                {"position": 2, "recording": {"title": "Second song", "artist-credit": [{"name": "Blue"}]}},
                {"position": 1, "title": "First song", "artist-credit": [{"name": "Amber", "joinphrase": " feat. "}, {"name": "Blue"}]}
            ]}
        ]
    })
}

fn response(id: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"releases": [
        release(id, "Overseas", "GB", "1980"),
        release(id, "New edition", "JP", "2003-02"),
        release("different", "Wrong disc", "JP", "1971"),
        release(id, "Original", "JP", "1997-12"),
        release(id, "Original", "JP", "1997-10"),
        release(id, "Undated", "JP", "")
    ]}))
    .unwrap()
}

#[test]
fn selects_matching_medium_and_sorts_unique_releases() {
    let toc = toc(&[0, 750], 1500);
    let audio: Vec<_> = toc.tracks.iter().collect();
    let candidates = musicbrainz::candidates(&response("correct"), "correct", &audio).unwrap();
    let names: Vec<_> = candidates
        .iter()
        .filter_map(|candidate| candidate.album.as_deref())
        .collect();
    assert_eq!(names, ["Original", "New edition", "Undated", "Overseas"]);
    let first = &candidates[0];
    assert_eq!(first.artist.as_deref(), Some("Amber & Blue"));
    assert_eq!(first.year, Some(1997));
    assert_eq!(first.tracks[0].title.as_deref(), Some("First song"));
    assert_eq!(first.tracks[0].artist.as_deref(), Some("Amber feat. Blue"));
    assert_eq!(first.tracks[1].title.as_deref(), Some("Second song"));
    assert_eq!(first.tracks[1].artist.as_deref(), Some("Blue"));
}

fn library_track(
    id: TrackId,
    disc_number: Option<u32>,
    duration_ms: Option<u64>,
    name: &str,
) -> Track {
    Track {
        id,
        disc_number,
        duration_ms,
        name: name.into(),
        ..Track::default()
    }
}

fn album(name: &str, track_ids: Vec<TrackId>) -> Album {
    Album {
        key: name.into(),
        name: name.into(),
        artist: "Artist".into(),
        compilation: false,
        year: Some(2000),
        disc_count: 2,
        duration_ms: 0,
        track_ids,
    }
}

#[test]
fn length_matching_uses_disc_groups_and_exact_two_second_boundary() {
    let toc = toc(&[0, 751], 1501);
    let tracks = [
        library_track(1, None, Some(12_013), "Within"),
        library_track(2, Some(0), Some(8000), "Exactly two seconds"),
        library_track(3, Some(2), Some(10_013), "Second disc first"),
        library_track(4, Some(2), Some(10_001), "Second disc second"),
        library_track(5, None, Some(12_014), "Outside"),
        library_track(6, None, None, "Unknown length"),
    ];
    let index = tracks.iter().map(|track| (track.id, track)).collect();
    let albums = [
        album("Double", vec![1, 2, 3, 4]),
        album("Outside", vec![5, 2]),
        album("Unknown", vec![1, 6]),
    ];
    let audio: Vec<_> = toc.tracks.iter().collect();
    let matches = match_lengths(&toc, &audio, &albums, &index);
    assert_eq!(matches.len(), 2);
    assert_eq!(
        matches[0].tracks[0].title.as_deref(),
        Some("Second disc first")
    );
    assert_eq!(matches[1].tracks[0].title.as_deref(), Some("Within"));
}

#[test]
fn sufficient_cd_text_skips_http_and_cache_takes_precedence() {
    let toc = toc(&[0, 750], 1500);
    let dir = tempfile::tempdir().unwrap();
    let text = CdText {
        album: Some("CD-Text album".into()),
        tracks: vec![CdTextTrack {
            title: Some("Only one title".into()),
            artist: None,
        }],
        ..CdText::default()
    };
    let result = lookup_with(&toc, Some(&text), None, dir.path(), |_| panic!("通信不要"));
    assert_eq!(result.candidates[0].source, MetadataSource::CdText);
    assert_eq!(result.candidates[0].artist, None);
    assert_eq!(result.candidates[0].tracks[1].title, None);
    assert!(result.warnings.is_empty());
    let new_text = CdText {
        album: Some("Different".into()),
        ..text
    };
    assert_eq!(
        lookup_with(&toc, Some(&new_text), None, dir.path(), |_| panic!(
            "キャッシュを使う"
        )),
        result
    );
}

#[test]
fn retries_online_on_next_lookup_after_failure_and_remembers_choice() {
    let toc = toc(&[0, 750], 1500);
    let tracks = [
        library_track(1, None, Some(10_000), "One"),
        library_track(2, None, Some(10_000), "Two"),
    ];
    let index = tracks.iter().map(|track| (track.id, track)).collect();
    let albums = [album("Local", vec![1, 2])];
    let library = Some((albums.as_slice(), &index));
    let dir = tempfile::tempdir().unwrap();
    let text = CdText {
        album: Some("No titles".into()),
        ..CdText::default()
    };
    let local = lookup_with(&toc, Some(&text), library, dir.path(), |_| {
        Err(musicbrainz::Error::Timeout)
    });
    assert_eq!(local.candidates[0].source, MetadataSource::ITunesLibrary);
    assert_eq!(local.warnings.len(), 1);
    remember_choice(&toc, &local.candidates[0], dir.path()).unwrap();
    assert!(!dir.path().join(CACHE_FILE).exists());

    let online = lookup_with(&toc, Some(&text), library, dir.path(), |id| {
        Ok(Some(response(id)))
    });
    assert_eq!(online.candidates[0].source, MetadataSource::MusicBrainz);
    assert_eq!(online.candidates.len(), 4);
    assert!(online.warnings.is_empty());
    remember_choice(&toc, &online.candidates[2], dir.path()).unwrap();
    let cached = lookup_with(&toc, None, None, dir.path(), |_| panic!("キャッシュを使う"));
    let mut expected = online.candidates;
    expected[..=2].rotate_right(1);
    assert_eq!(cached.candidates, expected);
}

#[test]
fn not_found_caches_only_a_successful_library_match() {
    let toc = toc(&[0, 750], 1500);
    let dir = tempfile::tempdir().unwrap();
    // HTTP 404 は取得層で警告なしの None になる。
    let empty = lookup_with(&toc, None, None, dir.path(), |_| Ok(None));
    assert_eq!(
        empty.candidates,
        [empty_metadata(&toc.tracks.iter().collect::<Vec<_>>())]
    );
    assert!(empty.warnings.is_empty());
    assert!(!dir.path().join(CACHE_FILE).exists());
    let tracks = [
        library_track(1, None, Some(10_000), "One"),
        library_track(2, None, Some(10_000), "Two"),
    ];
    let index = tracks.iter().map(|track| (track.id, track)).collect();
    let albums = [album("Local", vec![1, 2])];
    let local = lookup_with(&toc, None, Some((&albums, &index)), dir.path(), |_| {
        Ok(None)
    });
    assert_eq!(local.candidates[0].source, MetadataSource::ITunesLibrary);
    assert!(local.warnings.is_empty());
    assert_eq!(
        lookup_with(&toc, None, None, dir.path(), |_| panic!("キャッシュを使う")),
        local
    );
}
