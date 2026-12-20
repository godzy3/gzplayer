//! iTunes の `iTunes Music Library.xml`（plist）を読み込むパーサ。
//!
//! plist は Apple の XML 形式で、`Tracks`・`Playlists`・`Music Folder` を持つ。
//! 想定外の型があっても壊れず、その項目だけ `None` / 既定値にして読み進める。

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::model::{Library, Playlist, Track, TrackId};

/// ライブラリ読み込みの失敗。
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    /// ファイルを開けない・読めない。
    #[error("ファイルを読み込めませんでした: {0}")]
    Io(#[from] std::io::Error),
    /// plist を解釈できない。
    #[error("plist を解釈できませんでした: {0}")]
    Plist(#[from] plist::Error),
    /// ライブラリとして必要な構造がない。
    #[error("ライブラリの形式が正しくありません: {0}")]
    Format(String),
}

/// 既定のライブラリのパス（`%USERPROFILE%\Music\iTunes\iTunes Music Library.xml`）。
///
/// ディレクトリが特定できなければ `None`。
pub fn default_library_path() -> Option<PathBuf> {
    dirs::audio_dir().map(|dir| dir.join("iTunes").join("iTunes Music Library.xml"))
}

/// `Location` の URL をローカルパスに変換する。
///
/// - `file://localhost/D:/Music/a%20b.m4a` / `file:///D:/Music/a%20b.m4a` → `D:\Music\a b.m4a`
/// - `file://server/share/x.mp3` → `\\server\share\x.mp3`
/// - それ以外は `None`。`%` は UTF-8 でデコード（UTF-8 として不正なら `None`）。
pub fn location_to_path(url: &str) -> Option<PathBuf> {
    let (host, path) = url.strip_prefix("file://")?.split_once('/')?;
    let path = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?
        .replace('/', "\\");
    if path.is_empty() {
        return None;
    }
    Some(
        if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
            PathBuf::from(path)
        } else {
            PathBuf::from(format!(r"\\{host}\{path}"))
        },
    )
}

/// `plist::Value` を型に沿って安全に取り出すヘルパ。
#[derive(Clone, Copy)]
struct Dict<'a>(&'a plist::Dictionary);

impl<'a> Dict<'a> {
    fn get(&self, key: &str) -> Option<&'a plist::Value> {
        self.0.get(key)
    }

    /// 文字列を取る。型が違うなら `None`。
    fn string(&self, key: &str) -> Option<&'a str> {
        self.get(key).and_then(plist::Value::as_string)
    }

    /// 必須の文字列（無ければ空文字）。`Name` 用。
    fn string_or_empty(&self, key: &str) -> String {
        self.string(key).unwrap_or_default().to_owned()
    }

    /// 整数を取る。型が違うなら `None`。
    fn uint(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(plist::Value::as_unsigned_integer)
    }

    /// 真偽値を取る。型が違うなら `None`。
    fn boolean(&self, key: &str) -> Option<bool> {
        self.get(key).and_then(plist::Value::as_boolean)
    }

    /// 辞書を取る。型が違うなら `None`。
    fn dict(&self, key: &str) -> Option<&'a plist::Dictionary> {
        self.get(key).and_then(plist::Value::as_dictionary)
    }

    /// 配列を取る。型が違うなら `None`。
    fn array(&self, key: &str) -> Option<&'a [plist::Value]> {
        self.get(key)
            .and_then(plist::Value::as_array)
            .map(Vec::as_slice)
    }

    /// 日時を取る。型が違うなら `None`。
    fn date(&self, key: &str) -> Option<SystemTime> {
        self.get(key)
            .and_then(plist::Value::as_date)
            .map(SystemTime::from)
    }
}

/// `Tracks` の 1 要素を `Track` に読む。`None` はその要素を捨てる。
fn read_track(id: TrackId, dict: &plist::Dictionary) -> Option<Track> {
    let d = Dict(dict);

    let name = d.string_or_empty("Name");
    let persistent_id = d.string("Persistent ID").unwrap_or_default().to_owned();
    let artist = d.string("Artist").map(ToOwned::to_owned);
    let album_artist = d.string("Album Artist").map(ToOwned::to_owned);
    let album = d.string("Album").map(ToOwned::to_owned);
    let genre = d.string("Genre").map(ToOwned::to_owned);
    let composer = d.string("Composer").map(ToOwned::to_owned);
    let sort_name = d.string("Sort Name").map(ToOwned::to_owned);
    let sort_artist = d.string("Sort Artist").map(ToOwned::to_owned);
    let sort_album_artist = d.string("Sort Album Artist").map(ToOwned::to_owned);
    let sort_album = d.string("Sort Album").map(ToOwned::to_owned);

    let year = d.uint("Year").and_then(|v| u32::try_from(v).ok());
    let disc_number = d.uint("Disc Number").and_then(|v| u32::try_from(v).ok());
    let disc_count = d.uint("Disc Count").and_then(|v| u32::try_from(v).ok());
    let track_number = d.uint("Track Number").and_then(|v| u32::try_from(v).ok());
    let track_count = d.uint("Track Count").and_then(|v| u32::try_from(v).ok());
    let duration_ms = d.uint("Total Time");

    let compilation = d.boolean("Compilation").unwrap_or(false);
    let date_added = d.date("Date Added");
    let kind = d.string("Kind").map(ToOwned::to_owned);

    let location = d.string("Location").and_then(location_to_path);

    // 動画系のフラグがどれか true なら、この曲はライブラリに含めない。
    const VIDEO_FLAGS: [&str; 6] = [
        "Movie",
        "TV Show",
        "Music Video",
        "Has Video",
        "Podcast",
        "iTunesU",
    ];
    if VIDEO_FLAGS.iter().any(|key| d.boolean(key) == Some(true)) {
        return None;
    }

    let playable = is_playable(&d, location.as_ref());

    // `Track ID` は呼び出し側で確認済み。
    Some(Track {
        id,
        persistent_id,
        name,
        artist,
        album_artist,
        album,
        genre,
        composer,
        sort_name,
        sort_artist,
        sort_album_artist,
        sort_album,
        year,
        disc_number,
        disc_count,
        track_number,
        track_count,
        duration_ms,
        compilation,
        date_added,
        kind,
        location,
        playable,
        xml_order: 0,
    })
}

/// 再生できる曲かどうかを判定する。
fn is_playable(d: &Dict, location: Option<&PathBuf>) -> bool {
    if d.boolean("Protected") == Some(true) {
        return false;
    }
    if let Some(track_type) = d.string("Track Type")
        && (track_type == "URL" || track_type == "Remote")
    {
        return false;
    }
    let Some(location) = location else {
        return false;
    };
    let Some(ext) = location.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "m4a" | "mp3" | "wav" | "flac"
    )
}

/// `Playlists` の 1 要素を `Playlist` に読む。`None` は組み込みプレイリストなので捨てる。
fn read_playlist(
    dict: &plist::Dictionary,
    valid_ids: &std::collections::HashSet<TrackId>,
) -> Option<Playlist> {
    let d = Dict(dict);

    // 組み込みプレイリストの条件（どれか当てはまれば捨てる）。
    if d.boolean("Master") == Some(true) {
        return None;
    }
    if d.get("Distinguished Kind").is_some() {
        return None;
    }
    if d.boolean("Visible") == Some(false) {
        return None;
    }

    let id = d.uint("Playlist ID").and_then(|v| u32::try_from(v).ok())?;
    let persistent_id = d
        .string("Playlist Persistent ID")
        .unwrap_or_default()
        .to_owned();
    let parent_persistent_id = d.string("Parent Persistent ID").map(ToOwned::to_owned);
    let name = d.string_or_empty("Name");
    let smart = d.get("Smart Info").is_some();
    let folder = d.boolean("Folder").unwrap_or(false);

    let track_ids = d
        .array("Playlist Items")
        .map(|items| {
            items
                .iter()
                .filter_map(plist::Value::as_dictionary)
                .filter_map(|item| Dict(item).uint("Track ID"))
                .filter_map(|v| u32::try_from(v).ok())
                .filter(|id| valid_ids.contains(id))
                .collect()
        })
        .unwrap_or_default();

    Some(Playlist {
        id,
        persistent_id,
        parent_persistent_id,
        name,
        smart,
        folder,
        track_ids,
    })
}

/// `Music Folder` を読む。末尾の `\` は残ってよい。
fn read_music_folder(root: &plist::Dictionary) -> Option<PathBuf> {
    Dict(root).string("Music Folder").and_then(location_to_path)
}

/// ライブラリ全体を読み込む。ファイルを開いて `parse_library` に渡す。
pub fn load_library(path: &Path) -> Result<Library, LibraryError> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    parse_library(reader)
}

/// 既に開いたリーダーからライブラリ全体を読み込む。
pub fn parse_library<R: Read + Seek>(reader: R) -> Result<Library, LibraryError> {
    let root = plist::Value::from_reader(reader)?;

    let root = root
        .as_dictionary()
        .ok_or_else(|| LibraryError::Format("ルートが辞書ではありません".to_owned()))?;
    let root = Dict(root);

    let tracks_dict = root
        .dict("Tracks")
        .ok_or_else(|| LibraryError::Format("`Tracks` がありません".to_owned()))?;

    let mut tracks = Vec::new();
    for (xml_order, value) in tracks_dict.values().enumerate() {
        let Some(dict) = value.as_dictionary() else {
            continue;
        };
        let d = Dict(dict);
        let Some(id) = d.uint("Track ID").and_then(|v| u32::try_from(v).ok()) else {
            continue;
        };
        let Some(mut track) = read_track(id, dict) else {
            continue;
        };
        track.xml_order = xml_order;
        tracks.push(track);
    }

    let valid_ids: std::collections::HashSet<TrackId> = tracks.iter().map(|t| t.id).collect();

    let playlists = root
        .array("Playlists")
        .map(|items| {
            items
                .iter()
                .filter_map(plist::Value::as_dictionary)
                .filter_map(|dict| read_playlist(dict, &valid_ids))
                .collect()
        })
        .unwrap_or_default();

    let music_folder = read_music_folder(root.0);

    Ok(Library {
        tracks,
        playlists,
        music_folder,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// プロパティの値を 1 つの `<key>…</key><value 形式…>` に組み立て直すヘルパ。
    fn plist_xml(body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>{body}</dict>
</plist>"#
        )
    }

    fn make_track(id: u32, props: &str) -> String {
        format!(
            r#"<key>{id}</key>
<dict>
<key>Track ID</key><integer>{id}</integer>
{props}
</dict>"#
        )
    }

    fn minimal_track(id: u32, name: &str) -> String {
        make_track(id, &format!(r#"<key>Name</key><string>{name}</string>"#))
    }

    fn str_tag(key: &str, value: &str) -> String {
        format!(r#"<key>{key}</key><string>{value}</string>"#)
    }

    fn int_tag(key: &str, value: u64) -> String {
        format!(r#"<key>{key}</key><integer>{value}</integer>"#)
    }

    fn true_tag(key: &str) -> String {
        format!(r#"<key>{key}</key><true/>"#)
    }

    fn date_tag(key: &str, value: &str) -> String {
        format!(r#"<key>{key}</key><date>{value}</date>"#)
    }

    fn playlist(id: u32, body: &str) -> String {
        format!(
            r#"<dict>
<key>Playlist ID</key><integer>{id}</integer>
{body}
</dict>"#
        )
    }

    fn playlist_items(ids: &[u32]) -> String {
        let items: String = ids
            .iter()
            .map(|id| format!(r#"<dict><key>Track ID</key><integer>{id}</integer></dict>"#))
            .collect();
        format!(r#"<key>Playlist Items</key><array>{items}</array>"#)
    }

    fn parse(xml_body: &str) -> Library {
        let xml = plist_xml(xml_body);
        parse_library(std::io::Cursor::new(xml)).expect("テスト XML は解釈できるはず")
    }

    #[test]
    fn reads_all_fields() {
        let body = format!(
            r#"
<key>Music Folder</key><string>file://localhost/D:/Music/</string>
<key>Tracks</key>
<dict>
{track}
</dict>
<key>Playlists</key>
<array>{pl}</array>
"#,
            track = make_track(
                1,
                &[
                    str_tag("Persistent ID", "ABCD1234EF567890"),
                    str_tag("Name", "架空の曲名"),
                    str_tag("Artist", "架空の歌手"),
                    str_tag("Album Artist", "架空のアルバム歌手"),
                    str_tag("Album", "架空のアルバム"),
                    str_tag("Genre", "Rock"),
                    str_tag("Composer", "架空の作曲家"),
                    str_tag("Sort Name", "かそうのきょくめい"),
                    str_tag("Sort Artist", "かそうのかしゅ"),
                    str_tag("Sort Album Artist", "かそうのアルバムかしゅ"),
                    str_tag("Sort Album", "かそうのアルバム"),
                    int_tag("Year", 2024),
                    int_tag("Disc Number", 2),
                    int_tag("Disc Count", 3),
                    int_tag("Track Number", 5),
                    int_tag("Track Count", 12),
                    int_tag("Total Time", 250000),
                    true_tag("Compilation"),
                    date_tag("Date Added", "2024-01-02T03:04:05Z"),
                    str_tag("Kind", "MPEG audio file"),
                    str_tag("Location", "file://localhost/D:/Music/a%20b.m4a"),
                ]
                .join("\n")
            ),
            pl = playlist(
                10,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000001"),
                    str_tag("Name", "架空のプレイリスト"),
                    playlist_items(&[1]),
                ]
                .join("\n")
            )
        );

        let lib = parse(&body);
        assert_eq!(lib.tracks.len(), 1);
        let t = &lib.tracks[0];
        assert_eq!(t.id, 1);
        assert_eq!(t.persistent_id, "ABCD1234EF567890");
        assert_eq!(t.name, "架空の曲名");
        assert_eq!(t.artist.as_deref(), Some("架空の歌手"));
        assert_eq!(t.album_artist.as_deref(), Some("架空のアルバム歌手"));
        assert_eq!(t.album.as_deref(), Some("架空のアルバム"));
        assert_eq!(t.genre.as_deref(), Some("Rock"));
        assert_eq!(t.composer.as_deref(), Some("架空の作曲家"));
        assert_eq!(t.sort_name.as_deref(), Some("かそうのきょくめい"));
        assert_eq!(t.sort_artist.as_deref(), Some("かそうのかしゅ"));
        assert_eq!(
            t.sort_album_artist.as_deref(),
            Some("かそうのアルバムかしゅ")
        );
        assert_eq!(t.sort_album.as_deref(), Some("かそうのアルバム"));
        assert_eq!(t.year, Some(2024));
        assert_eq!(t.disc_number, Some(2));
        assert_eq!(t.disc_count, Some(3));
        assert_eq!(t.track_number, Some(5));
        assert_eq!(t.track_count, Some(12));
        assert_eq!(t.duration_ms, Some(250000));
        assert!(t.compilation);
        assert!(t.date_added.is_some());
        assert_eq!(t.kind.as_deref(), Some("MPEG audio file"));
        assert_eq!(t.location, Some(PathBuf::from(r"D:\Music\a b.m4a")));
        assert!(t.playable);
        assert_eq!(t.xml_order, 0);

        assert_eq!(lib.playlists.len(), 1);
        let p = &lib.playlists[0];
        assert_eq!(p.id, 10);
        assert_eq!(p.persistent_id, "PLST000000000001");
        assert_eq!(p.name, "架空のプレイリスト");
        assert!(!p.smart);
        assert!(!p.folder);
        assert_eq!(p.track_ids, vec![1]);
        assert_eq!(lib.music_folder, Some(PathBuf::from(r"D:\Music\")));
    }

    #[test]
    fn keeps_xml_order() {
        let body = format!(
            r#"
<key>Tracks</key>
<dict>
{a}
{b}
{c}
</dict>
"#,
            a = make_track(
                1,
                &[
                    str_tag("Name", "一番目"),
                    str_tag("Location", "file://localhost/D:/Music/1.mp3"),
                ]
                .join("\n")
            ),
            b = make_track(
                2,
                &[
                    str_tag("Name", "二番目"),
                    str_tag("Location", "file://localhost/D:/Music/2.mp3"),
                ]
                .join("\n")
            ),
            c = make_track(
                3,
                &[
                    str_tag("Name", "三番目"),
                    str_tag("Location", "file://localhost/D:/Music/3.mp3"),
                ]
                .join("\n")
            ),
        );

        let lib = parse(&body);
        assert_eq!(lib.tracks.len(), 3);
        assert_eq!(lib.tracks[0].id, 1);
        assert_eq!(lib.tracks[0].xml_order, 0);
        assert_eq!(lib.tracks[1].id, 2);
        assert_eq!(lib.tracks[1].xml_order, 1);
        assert_eq!(lib.tracks[2].id, 3);
        assert_eq!(lib.tracks[2].xml_order, 2);
    }

    #[test]
    fn videos_are_excluded_from_library_and_playlists() {
        let flags = [
            "Movie",
            "TV Show",
            "Music Video",
            "Has Video",
            "Podcast",
            "iTunesU",
        ];
        let tracks: String = (1..)
            .zip(flags)
            .map(|(id, flag)| make_track(id, &true_tag(flag)))
            .chain([minimal_track(7, "曲")])
            .collect();
        let items = playlist(10, &playlist_items(&[1, 2, 3, 4, 5, 6, 7, 8]));
        let lib = parse(&format!(
            "<key>Tracks</key><dict>{tracks}</dict><key>Playlists</key><array>{items}</array>"
        ));
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.tracks[0].xml_order, 6);
        assert_eq!(lib.playlists[0].track_ids, vec![7]);
    }

    #[test]
    fn detects_unplayable_tracks() {
        let body = format!(
            r#"
<key>Tracks</key>
<dict>
{a}
{b}
{c}
{d}
</dict>
"#,
            a = make_track(
                1,
                &[
                    str_tag("Name", "保護"),
                    true_tag("Protected"),
                    str_tag("Location", "file://localhost/D:/Music/1.m4a"),
                ]
                .join("\n")
            ),
            b = make_track(
                2,
                &[
                    str_tag("Name", "URL"),
                    str_tag("Track Type", "URL"),
                    str_tag("Location", "file://localhost/D:/Music/2.m4a"),
                ]
                .join("\n")
            ),
            c = make_track(
                3,
                &[
                    str_tag("Name", "Remote"),
                    str_tag("Track Type", "Remote"),
                    str_tag("Location", "file://localhost/D:/Music/3.m4a"),
                ]
                .join("\n")
            ),
            d = make_track(
                4,
                &[
                    str_tag("Name", "m4p"),
                    str_tag("Location", "file://localhost/D:/Music/4.m4p"),
                ]
                .join("\n")
            ),
        );

        let lib = parse(&body);
        assert_eq!(lib.tracks.len(), 4);
        assert!(!lib.tracks[0].playable, "Protected は再生不可");
        assert!(!lib.tracks[1].playable, "URL は再生不可");
        assert!(!lib.tracks[2].playable, "Remote は再生不可");
        assert!(!lib.tracks[3].playable, "m4p は再生不可");

        // 逆に、ローカルファイルで対応拡張子なら再生できる。
        let body = format!(
            r#"
<key>Tracks</key>
<dict>
{a}
</dict>
"#,
            a = make_track(
                1,
                &[
                    str_tag("Name", "再生可"),
                    str_tag("Location", "file://localhost/D:/Music/1.M4A"),
                ]
                .join("\n")
            ),
        );
        let lib = parse(&body);
        assert!(lib.tracks[0].playable, "大文字拡張子でも再生可");
    }

    #[test]
    fn reads_playlist_kinds_without_builtins() {
        let body = format!(
            r#"
<key>Tracks</key>
<dict>{t}</dict>
<key>Playlists</key>
<array>
{p1}
{p2}
{p3}
{p4}
{p5}
{p6}
</array>
"#,
            t = minimal_track(1, "曲"),
            // 通常のプレイリスト（残る）
            p1 = playlist(
                10,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000001"),
                    str_tag("Name", "通常"),
                    playlist_items(&[1]),
                ]
                .join("\n")
            ),
            // Master は組み込みなので除く
            p2 = playlist(
                11,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000002"),
                    str_tag("Name", "ライブラリ"),
                    true_tag("Master"),
                    playlist_items(&[1]),
                ]
                .join("\n")
            ),
            // Distinguished Kind があるものは組み込みなので除く
            p3 = playlist(
                12,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000003"),
                    str_tag("Name", "ミュージック"),
                    int_tag("Distinguished Kind", 4),
                    playlist_items(&[1]),
                ]
                .join("\n")
            ),
            // Visible が false なものは除く
            p4 = playlist(
                13,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000004"),
                    str_tag("Name", "隠し"),
                    r#"<key>Visible</key><false/>"#.to_owned(),
                    playlist_items(&[1]),
                ]
                .join("\n")
            ),
            // スマート（Smart Info がある）
            p5 = playlist(
                14,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000005"),
                    str_tag("Name", "スマート"),
                    r#"<key>Smart Info</key><data>AAAA</data>"#.to_owned(),
                    playlist_items(&[1]),
                ]
                .join("\n")
            ),
            // フォルダ（Folder が true）で親を持つ
            p6 = playlist(
                15,
                &[
                    str_tag("Playlist Persistent ID", "PLST000000000006"),
                    str_tag("Parent Persistent ID", "PLST000000000001"),
                    str_tag("Name", "フォルダ"),
                    true_tag("Folder"),
                ]
                .join("\n")
            ),
        );

        let lib = parse(&body);
        assert_eq!(lib.playlists.len(), 3, "残るのは通常・スマート・フォルダ");
        let names: Vec<&str> = lib.playlists.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["通常", "スマート", "フォルダ"]);
        let smart = &lib.playlists[1];
        assert!(smart.smart);
        let folder = &lib.playlists[2];
        assert!(folder.folder);
        assert_eq!(
            folder.parent_persistent_id.as_deref(),
            Some("PLST000000000001")
        );
    }

    #[test]
    fn tolerates_unexpected_types() {
        // Name が integer、Track ID が string など、型が混ざっていても壊れない。
        let body = format!(
            r#"
<key>Tracks</key>
<dict>
{t1}
{t2}
</dict>
<key>Playlists</key>
<array>
{p}
</array>
"#,
            t1 = r#"<key>1</key>
<dict>
<key>Track ID</key><string>1</string>
<key>Name</key><integer>42</integer>
<key>Year</key><string>not-a-year</string>
<key>Total Time</key><string>not-a-time</string>
<key>Compilation</key><integer>1</integer>
<key>Artist</key><string>架空の歌手</string>
</dict>"#,
            t2 = r#"<key>2</key>
<dict>
<key>Track ID</key><integer>2</integer>
<key>Name</key><string>正しい曲</string>
</dict>"#,
            p = r#"<dict>
<key>Playlist ID</key><string>10</string>
<key>Name</key><string>型違い</string>
</dict>"#,
        );

        let lib = parse(&body);
        // t1 の Track ID が string なのでこの曲は除かれる。
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.tracks[0].name, "正しい曲");
        // プレイリストの Playlist ID が string なので除かれる。
        assert!(lib.playlists.is_empty());
    }

    #[test]
    fn non_dictionary_root_is_format_error() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<array/>
</plist>"#;
        let err = parse_library(std::io::Cursor::new(xml)).unwrap_err();
        assert!(matches!(err, LibraryError::Format(_)), "ルートが辞書でない");
    }

    #[test]
    fn missing_tracks_is_format_error() {
        let xml = plist_xml(r#"<key>Name</key><string>x</string>"#);
        let err = parse_library(std::io::Cursor::new(xml)).unwrap_err();
        assert!(matches!(err, LibraryError::Format(_)), "Tracks がない");
    }

    #[test]
    fn converts_locations() {
        assert_eq!(
            location_to_path("file://localhost/D:/Music/a%20b.m4a"),
            Some(PathBuf::from(r"D:\Music\a b.m4a")),
            "localhost の URL"
        );
        assert_eq!(
            location_to_path("file:///D:/Music/a%20b.m4a"),
            Some(PathBuf::from(r"D:\Music\a b.m4a")),
            "ホストが空の URL"
        );
        assert_eq!(
            location_to_path("file://server/share/x.mp3"),
            Some(PathBuf::from(r"\\server\share\x.mp3")),
            "UNC パス"
        );
        assert_eq!(
            location_to_path("file://localhost/D:/Music/日本語%20曲.m4a"),
            Some(PathBuf::from(r"D:\Music\日本語 曲.m4a")),
            "日本語のパーセントエンコード"
        );
        assert_eq!(
            location_to_path("file://localhost/D:/Music/%E6%97%A5%E6%9C%AC%E8%AA%9E.mp3"),
            Some(PathBuf::from(r"D:\Music\日本語.mp3")),
            "日本語全体のパーセントエンコード"
        );
        assert_eq!(
            location_to_path("http://example.com/a.mp3"),
            None,
            "file:// 以外"
        );
        assert_eq!(location_to_path("file://"), None, "パスが空");
        assert_eq!(location_to_path("not-a-url"), None, "URL でない");
        assert_eq!(
            location_to_path("file://localhost/D:/Music/%FF.mp3"),
            None,
            "UTF-8 として不正"
        );
    }
}
