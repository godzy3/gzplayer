use gz_library::{Album, AlbumOverrides, Track, TrackId, group_albums};

fn track(id: TrackId, album: &str, artist: &str, number: u32, count: u32) -> Track {
    Track {
        id,
        persistent_id: format!("{id:016X}"),
        album: Some(album.into()),
        artist: Some(artist.into()),
        track_number: Some(number),
        track_count: Some(count),
        xml_order: id as usize,
        ..Track::default()
    }
}

fn release(start: TrackId, album: &str, artist: &str, count: u32) -> Vec<Track> {
    (1..=count)
        .map(|n| track(start + n - 1, album, artist, n, count))
        .collect()
}

fn group(tracks: &[Track]) -> Vec<Album> {
    group_albums(tracks, &AlbumOverrides::default())
}

fn single(tracks: &[Track]) -> Album {
    let [album] = group(tracks).try_into().unwrap();
    album
}

#[test]
fn ldk_keeps_the_eleventh_track() {
    let title = "L.D.K. Lounge Designers Killer";
    let mut tracks = release(1, title, "capsule", 10);
    for t in &mut tracks {
        t.disc_number = Some(1);
        t.album_artist = Some("capsule".into());
        t.compilation = true;
        t.location = Some("Music/Compilations/LDK".into());
    }
    let mut last = track(11, title, "CAPSULE", 11, 11);
    last.album_artist = Some("CAPSULE".into());
    last.location = Some("Music/CAPSULE/LDK".into());
    last.xml_order = 9108;
    tracks.insert(0, last);
    let album = single(&tracks);
    assert_eq!(album.track_ids, (1..=11).collect::<Vec<_>>());
    assert_eq!(album.artist, "capsule");
    assert!(album.compilation);
}

#[test]
fn overlapping_releases_keep_their_own_tracks_and_stable_keys() {
    for ((a, artist_a, na), (b, artist_b, nb)) in [
        (("LiFE", "ZABADAK", 10), ("Life", "The Cardigans", 11)),
        (("Bloom", "Rose Unlimited", 13), ("BLOOM", "南野陽子", 10)),
        (
            ("Exodus", "Bob Marley", 9),
            ("Exodus", "Bob Marley & The Wailers", 10),
        ),
        (("呼吸", "稲田光穂", 8), ("呼吸", "Lily Chou Chou", 9)),
        (("Grace", "宇井かおり", 7), ("grace", "haruka nakamura", 13)),
    ] {
        let mut tracks = release(1, a, artist_a, na);
        let mut other = release(101, b, artist_b, nb);
        for t in &mut other {
            t.disc_number = Some(1);
        }
        tracks.extend(other);
        tracks.sort_by_key(|t| t.track_number);
        let albums = group(&tracks);
        assert_eq!(albums.len(), 2, "{a}");
        for (artist, ids) in [(artist_a, 1..=na), (artist_b, 101..=100 + nb)] {
            let album = albums.iter().find(|x| x.artist == artist).unwrap();
            assert_eq!(album.track_ids, ids.collect::<Vec<_>>());
        }
        tracks.reverse();
        for (i, t) in tracks.iter_mut().enumerate() {
            t.xml_order = i;
            t.id = 300 + i as u32;
        }
        let keys = |v: Vec<Album>| {
            v.into_iter()
                .map(|x| (x.name, x.artist, x.key))
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(albums), keys(group(&tracks)));
    }
}

#[test]
fn equal_counts_use_album_artist_before_guest_and_keep_unnumbered_tracks() {
    let mut tracks = [
        track(1, "Live", "A", 1, 2),
        track(2, "Live", "B", 1, 2),
        track(3, "Live", "A", 2, 2),
        track(4, "Live", "B", 2, 2),
        track(5, "Live", "B", 0, 2),
    ];
    for (t, credit) in tracks.iter_mut().zip(["A", "B", "Ｂ", "a", "A"]) {
        t.album_artist = Some(credit.into());
    }
    let albums = group(&tracks);
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].track_ids, [1, 4, 5]);
    assert_eq!(albums[1].track_ids, [2, 3]);
}

#[test]
fn inconsistent_credits_without_a_collision_keep_all_tracks() {
    let mut tracks = release(1, "Mix", "Guest", 3);
    tracks[0].album_artist = Some("First".into());
    tracks[1].album_artist = Some("Second".into());
    tracks[2].album_artist = Some("Second".into());
    let album = single(&tracks);
    assert_eq!(album.artist, "Second");
    assert_eq!(album.track_ids, [1, 2, 3]);
}

#[test]
fn incomplete_five_track_import_splits_only_on_collision() {
    let title = "Mamma Mia!";
    let tracks = [
        track(1, title, "Amanda Seyfried", 3, 5),
        track(2, title, "Amanda Seyfried", 1, 17),
        track(3, title, "Meryl Streep", 3, 17),
        track(
            4,
            title,
            "Meryl Streep, Julie Walters & Christine Baranski",
            4,
            17,
        ),
    ];
    let albums = group(&tracks);
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].track_ids, [1]);
    assert_eq!(albums[1].track_ids, [2, 3, 4]);

    let title = "Princess Celebration";
    let artist = "Q;indivi starring Rin Oikawa";
    let mut tracks = release(1, title, artist, 20);
    for t in &mut tracks {
        t.disc_number = Some(1);
    }
    tracks.insert(0, track(21, title, artist, 2, 5));
    let albums = group(&tracks);
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].track_ids, (1..=20).collect::<Vec<_>>());
    assert_eq!(albums[1].track_ids, [21]);

    for (name, artist, n, count, extra) in [
        ("OCEAN", "東方神起", 2, 4, 1),
        ("幸せになるための15のラブソング", "KT Tunstall", 1, 15, 4),
        ("Hairspray", "Nikki Blonsky", 1, 19, 5),
    ] {
        let album = single(&[
            track(1, name, artist, n, count),
            track(2, name, artist, extra, 5),
        ]);
        assert_eq!(album.track_ids, if n < extra { [1, 2] } else { [2, 1] });
    }
}

#[test]
fn partial_album_artist_and_guest_credits_do_not_split_an_album() {
    for (title, artist, credit, count) in [
        ("DOOITS!", "DOOPEES", "Doopees", 4),
        ("girls talk", "Marble", "マーブル", 8),
    ] {
        let mut tracks = release(1, title, artist, count);
        for t in &mut tracks[..3] {
            t.album_artist = Some(credit.into());
        }
        assert_eq!(single(&tracks).artist, credit);
    }

    for (title, artist, guest, count) in [
        ("RED", "ニーハオ!", "ニーハオ! Feat. illreme", 7),
        (
            "The Long Black Veil",
            "The Chieftains",
            "Sting & The Chieftains",
            13,
        ),
        ("Old Teaching vol.2", "Barrington Levy", "Dennis Brown", 22),
        ("喫茶ロック Now", "キリンジ", "くるり", 17),
        ("Me", "Yukari Fresh", "Yukari Fresh", 14),
    ] {
        let mut tracks = release(1, title, artist, count);
        tracks[3].artist = Some(guest.into());
        if title == "Old Teaching vol.2" {
            tracks[18].artist = None;
        }
        for t in &mut tracks {
            t.location = Some(format!("Music/{artist} Vs. {}/{title}", t.id).into());
            if title == "喫茶ロック Now" {
                t.album_artist = Some("VARIOUS ARTISTS".into());
            }
        }
        tracks.reverse();
        let album = single(&tracks);
        assert_eq!(album.track_ids, (1..=count).collect::<Vec<_>>());
        assert_eq!(
            album.artist,
            match title {
                "喫茶ロック Now" => "VARIOUS ARTISTS",
                "Me" => "Yukari Fresh",
                _ => "Various Artists",
            }
        );
        assert_eq!(album.compilation, title == "喫茶ロック Now");
    }
}

#[test]
fn disc_suffix_is_part_of_the_title() {
    let mut tracks = Vec::new();
    for (disc, count) in [(1, 17), (2, 17), (3, 16)] {
        let name = format!("Trojan CALYPSO Box Set (Disc {disc})");
        for mut t in release(100 * disc + 1, &name, "Lord Kitchener", count) {
            t.disc_number = Some(disc);
            t.disc_count = Some(3);
            t.compilation = true;
            tracks.push(t);
        }
    }
    tracks.reverse();
    let albums = group(&tracks);
    assert_eq!(albums.len(), 3);
    for (i, album) in albums.iter().enumerate() {
        assert_eq!(album.disc_count, 3);
        assert_eq!(album.track_ids.len(), [17, 17, 16][i]);
        assert_eq!(album.track_ids[0], (i as u32 + 1) * 100 + 1);
    }
}

#[test]
fn disc_then_number_then_xml_order_and_metadata() {
    let mut tracks = release(1, "Box", "Band", 6);
    tracks[0].disc_number = Some(2);
    tracks[1].track_number = Some(0);
    tracks[1].xml_order = 10;
    tracks[2].track_number = None;
    tracks[3].track_number = Some(1);
    tracks[3].disc_number = Some(0);
    tracks[4].disc_number = Some(2);
    tracks[4].track_number = None;
    tracks[5].track_number = Some(u32::MAX);
    tracks[0].year = Some(1998);
    tracks[1].year = Some(2001);
    tracks[2].year = Some(2001);
    tracks[0].duration_ms = Some(3_000);
    tracks[3].duration_ms = Some(5_100);
    tracks[3].playable = true;
    tracks.reverse();
    let album = single(&tracks);
    assert_eq!(album.track_ids, [4, 6, 3, 2, 1, 5]);
    assert_eq!(album.disc_count, 2);
    assert_eq!(album.duration_ms, 8_100);
    assert_eq!(album.year, Some(2001));
}

#[test]
fn normalization_preserves_most_common_display_spelling() {
    let mut tracks = release(1, "Straße ~ Σς カ", "Doopees", 5);
    tracks[0].album = Some("　ＳＴＲＡＳＳＥ  ～\tσσ ｶ  ".into());
    tracks[1].album = Some("STRAẞE 〜 ΣΣ カ".into());
    tracks[2].artist = Some("DOOPEES".into());
    let album = single(&tracks);
    assert_eq!(album.name, "Straße ~ Σς カ");
    assert_eq!(album.artist, "Doopees");
    assert_eq!(
        group(&[track(1, "I", "", 1, 2), track(2, "ı", "", 2, 2)]).len(),
        2
    );
}

#[test]
fn overrides_are_exclusive_and_never_drop_a_track() {
    let mut tracks = release(10, "First", "A", 4);
    tracks.push(track(14, "Other", "B", 1, 1));
    let overrides = AlbumOverrides {
        merge: vec![
            vec![
                tracks[0].persistent_id.to_lowercase(),
                tracks[4].persistent_id.clone(),
                tracks[1].persistent_id.clone(),
            ],
            vec![tracks[0].persistent_id.clone(), "unknown".into()],
        ],
        separate: vec![tracks[1].persistent_id.clone()],
    };
    let albums = group_albums(&tracks, &overrides);
    assert_eq!(albums.len(), 3);
    assert_eq!(albums[0].track_ids, [10, 14]);
    assert_eq!(albums[1].track_ids, [11]);
    assert_eq!(albums[2].track_ids, [12, 13]);
}

#[test]
fn untitled_tracks_use_artist_even_when_numbers_repeat() {
    assert!(group(&[]).is_empty());
    let mut tracks = [
        track(1, " ", "A", 1, 1),
        track(2, "", "ａ", 1, 1),
        track(3, "", "B", 1, 1),
    ];
    tracks[0].album = None;
    let albums = group(&tracks);
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].name, "(アルバム名なし)");
    assert_eq!(albums[0].track_ids, [1, 2]);
    assert_eq!(albums[1].track_ids, [3]);
}
