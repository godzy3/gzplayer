//! 自作プレイリストの保存・管理。`playlists.json` に JSON で永続化する。

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::Track;
use crate::storage::{StorageError, load_or_default, save_atomic};

/// 自作プレイリスト 1 つ。`tracks` は曲の Persistent ID。同じ曲が何度入ってもよい。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserPlaylist {
    pub id: u64,
    pub name: String,
    pub tracks: Vec<String>,
}

/// 自作プレイリストの集まり。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPlaylists {
    next_id: u64,
    playlists: Vec<UserPlaylist>,
}

impl UserPlaylists {
    /// `dir/playlists.json` から読み込む。`next_id` が既存 id 以下なら最大 id + 1 に直す。
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("playlists.json");
        let mut me: Self = load_or_default(&path);
        me.repair_next_id();
        me
    }

    /// 読み込みに失敗したファイルを既定値で上書きしないよう、呼び出し元にエラーを返す。
    pub fn try_load(dir: &Path) -> Result<Self, StorageError> {
        let mut playlists: Self = match std::fs::File::open(dir.join("playlists.json")) {
            Ok(file) => serde_json::from_reader(std::io::BufReader::new(file))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(error.into()),
        };
        playlists.repair_next_id();
        if playlists.next_id == u64::MAX {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "プレイリストの ID が上限に達しています",
            )
            .into());
        }
        Ok(playlists)
    }

    fn repair_next_id(&mut self) {
        if let Some(max_id) = self.playlists.iter().map(|p| p.id).max()
            && self.next_id <= max_id
        {
            self.next_id = max_id.saturating_add(1);
        }
    }

    /// `dir/playlists.json` に保存する。
    pub fn save(&self, dir: &Path) -> Result<(), StorageError> {
        let path = dir.join("playlists.json");
        save_atomic(&path, self)
    }

    /// 全プレイリストを返す。
    pub fn list(&self) -> &[UserPlaylist] {
        &self.playlists
    }

    /// id で 1 つ取得する。
    pub fn get(&self, id: u64) -> Option<&UserPlaylist> {
        self.playlists.iter().find(|p| p.id == id)
    }

    /// 新しいプレイリストを作る。名前の前後の空白を除き、空なら「新規プレイリスト」。
    /// 同名があれば「名前 2」「名前 3」…と番号を付ける。作った id を返す。
    pub fn create(&mut self, name: &str) -> u64 {
        let trimmed = name.trim();
        let base = if trimmed.is_empty() {
            "新規プレイリスト"
        } else {
            trimmed
        };
        let final_name = self.unique_name(base, None);
        let id = self.next_id;
        self.next_id += 1;
        self.playlists.push(UserPlaylist {
            id,
            name: final_name,
            tracks: Vec::new(),
        });
        id
    }

    /// プレイリスト名を変える。空白だけの名前なら変えずに false。
    /// ほかと同名になるときは create と同じ規則で番号を付ける（自分自身とは比べない）。
    pub fn rename(&mut self, id: u64, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(pos) = self.playlists.iter().position(|p| p.id == id) else {
            return false;
        };
        let final_name = self.unique_name(trimmed, Some(id));
        self.playlists[pos].name = final_name;
        true
    }

    /// プレイリストを消す。見つからなければ false。
    pub fn delete(&mut self, id: u64) -> bool {
        let Some(pos) = self.playlists.iter().position(|p| p.id == id) else {
            return false;
        };
        self.playlists.remove(pos);
        true
    }

    /// プレイリストに曲を追加する。同じ曲が何度入ってもよい。プレイリストが無ければ false。
    pub fn add_tracks(&mut self, id: u64, persistent_ids: &[String]) -> bool {
        let Some(p) = self.playlists.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        p.tracks.extend_from_slice(persistent_ids);
        true
    }

    /// 添字の集まりで曲を消す。順不同・重複・範囲外があってもよい。プレイリストが無ければ false。
    pub fn remove_at(&mut self, id: u64, positions: &[usize]) -> bool {
        let Some(p) = self.playlists.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        let mut to_remove: Vec<usize> = positions
            .iter()
            .copied()
            .filter(|&pos| pos < p.tracks.len())
            .collect();
        to_remove.sort_unstable();
        to_remove.dedup();
        for &pos in to_remove.iter().rev() {
            p.tracks.remove(pos);
        }
        true
    }

    /// from の曲を取り出して to の位置に入れる。範囲外なら false。
    pub fn move_track(&mut self, id: u64, from: usize, to: usize) -> bool {
        let Some(p) = self.playlists.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        let len = p.tracks.len();
        if from >= len || to >= len {
            return false;
        }
        let t = p.tracks.remove(from);
        p.tracks.insert(to, t);
        true
    }

    /// iTunes のプレイリストなどを複製して自作にする。
    pub fn create_from(&mut self, name: &str, persistent_ids: Vec<String>) -> u64 {
        let id = self.create(name);
        if let Some(p) = self.playlists.iter_mut().find(|p| p.id == id) {
            p.tracks = persistent_ids;
        }
        id
    }

    /// 空いていない名前を返す。exclude_id は重複判定から除外するプレイリスト。
    fn unique_name(&self, base: &str, exclude_id: Option<u64>) -> String {
        if !self.name_taken(base, exclude_id) {
            return base.to_string();
        }
        let mut n = 2u64;
        loop {
            let c = format!("{base} {n}");
            if !self.name_taken(&c, exclude_id) {
                return c;
            }
            n += 1;
        }
    }

    /// name が使われているかを調べる。
    fn name_taken(&self, name: &str, exclude_id: Option<u64>) -> bool {
        self.playlists
            .iter()
            .any(|p| p.name == name && Some(p.id) != exclude_id)
    }
}

/// M3U8 の文字列を作る。1 行目 `#EXTM3U`、曲ごとに `#EXTINF:<秒>,<表示名>` と絶対パス。
/// location の無い曲は飛ばす。改行は CRLF。曲名などに含まれる改行は空白に変える。
/// アーティストが無ければ曲名だけ。
pub fn to_m3u8<'a>(tracks: impl IntoIterator<Item = &'a Track>) -> String {
    let mut out = String::from("#EXTM3U\r\n");
    for track in tracks {
        let Some(location) = &track.location else {
            continue;
        };
        let secs: i64 = match track.duration_ms {
            Some(ms) => ((ms + 500) / 1000) as i64,
            None => -1,
        };
        let name = track.name.replace(['\r', '\n'], " ");
        let display = match track
            .artist
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(a) => {
                let clean = a.replace(['\r', '\n'], " ");
                format!("{clean} - {name}")
            }
            None => name,
        };
        out.push_str(&format!("#EXTINF:{secs},{display}\r\n"));
        out.push_str(&location.to_string_lossy().replace(['\r', '\n'], " "));
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_track(
        name: &str,
        artist: Option<&str>,
        location: Option<&str>,
        duration_ms: Option<u64>,
    ) -> Track {
        Track {
            name: name.to_string(),
            artist: artist.map(String::from),
            location: location.map(std::path::PathBuf::from),
            duration_ms,
            ..Default::default()
        }
    }

    // --- create ---

    #[test]
    fn create_empty_name_gets_default() {
        let mut up = UserPlaylists::default();
        let id = up.create("");
        assert_eq!(up.get(id).unwrap().name, "新規プレイリスト");
    }

    #[test]
    fn create_whitespace_name_gets_default() {
        let mut up = UserPlaylists::default();
        let id = up.create("   ");
        assert_eq!(up.get(id).unwrap().name, "新規プレイリスト");
    }

    #[test]
    fn create_trims_whitespace() {
        let mut up = UserPlaylists::default();
        let id = up.create("  My List  ");
        assert_eq!(up.get(id).unwrap().name, "My List");
    }

    #[test]
    fn create_duplicate_names_get_numbered() {
        let mut up = UserPlaylists::default();
        let id1 = up.create("A");
        let id2 = up.create("A");
        let id3 = up.create("A");
        assert_eq!(up.get(id1).unwrap().name, "A");
        assert_eq!(up.get(id2).unwrap().name, "A 2");
        assert_eq!(up.get(id3).unwrap().name, "A 3");
    }

    #[test]
    fn create_default_name_duplicate() {
        let mut up = UserPlaylists::default();
        let id1 = up.create("");
        let id2 = up.create("");
        assert_eq!(up.get(id1).unwrap().name, "新規プレイリスト");
        assert_eq!(up.get(id2).unwrap().name, "新規プレイリスト 2");
    }

    // --- rename ---

    #[test]
    fn rename_empty_returns_false() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        assert!(!up.rename(id, ""));
        assert!(!up.rename(id, "   "));
        assert_eq!(up.get(id).unwrap().name, "A");
    }

    #[test]
    fn rename_nonexistent_returns_false() {
        let mut up = UserPlaylists::default();
        assert!(!up.rename(999, "B"));
    }

    #[test]
    fn rename_normal() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        assert!(up.rename(id, "  B  "));
        assert_eq!(up.get(id).unwrap().name, "B");
    }

    #[test]
    fn rename_to_duplicate_gets_numbered() {
        let mut up = UserPlaylists::default();
        let _id1 = up.create("A");
        let id2 = up.create("B");
        assert!(up.rename(id2, "A"));
        assert_eq!(up.get(id2).unwrap().name, "A 2");
    }

    #[test]
    fn rename_to_own_name_no_conflict() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        assert!(up.rename(id, "A"));
        assert_eq!(up.get(id).unwrap().name, "A");
    }

    // --- delete ---

    #[test]
    fn delete_existing() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        assert!(up.delete(id));
        assert!(up.get(id).is_none());
    }

    #[test]
    fn delete_nonexistent() {
        let mut up = UserPlaylists::default();
        assert!(!up.delete(999));
    }

    // --- add_tracks ---

    #[test]
    fn add_tracks_to_existing() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        assert!(up.add_tracks(id, &["pid1".to_string(), "pid2".to_string()]));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec!["pid1".to_string(), "pid2".to_string()]
        );
    }

    #[test]
    fn add_tracks_to_nonexistent() {
        let mut up = UserPlaylists::default();
        assert!(!up.add_tracks(999, &["pid1".to_string()]));
    }

    #[test]
    fn add_tracks_duplicates_allowed() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["pid1".to_string()]);
        up.add_tracks(id, &["pid1".to_string()]);
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec!["pid1".to_string(), "pid1".to_string()]
        );
    }

    #[test]
    fn add_tracks_empty_list() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        assert!(up.add_tracks(id, &[]));
        assert!(up.get(id).unwrap().tracks.is_empty());
    }

    // --- remove_at ---

    #[test]
    fn remove_at_basic() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(up.remove_at(id, &[1, 3]));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec!["a".to_string(), "c".to_string()]
        );
    }

    #[test]
    fn remove_at_unordered_and_duplicates() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(up.remove_at(id, &[3, 1, 1, 2]));
        assert_eq!(up.get(id).unwrap().tracks, vec!["a".to_string()]);
    }

    #[test]
    fn remove_at_out_of_bounds_ignored() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into()]);
        assert!(up.remove_at(id, &[0, 5]));
        assert_eq!(up.get(id).unwrap().tracks, vec!["b".to_string()]);
    }

    #[test]
    fn remove_at_empty_positions() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into()]);
        assert!(up.remove_at(id, &[]));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn remove_at_all_tracks() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into()]);
        assert!(up.remove_at(id, &[0, 1]));
        assert!(up.get(id).unwrap().tracks.is_empty());
    }

    #[test]
    fn remove_at_nonexistent_playlist() {
        let mut up = UserPlaylists::default();
        assert!(!up.remove_at(999, &[0]));
    }

    // --- move_track ---

    #[test]
    fn move_track_forward() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(up.move_track(id, 0, 2));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec![
                "b".to_string(),
                "c".to_string(),
                "a".to_string(),
                "d".to_string()
            ]
        );
    }

    #[test]
    fn move_track_backward() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(up.move_track(id, 3, 0));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec![
                "d".to_string(),
                "a".to_string(),
                "b".to_string(),
                "c".to_string()
            ]
        );
    }

    #[test]
    fn move_track_same_position() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into()]);
        assert!(up.move_track(id, 1, 1));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec!["a".to_string(), "b".to_string()]
        );
    }

    #[test]
    fn move_track_to_end() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into(), "c".into(), "d".into()]);
        assert!(up.move_track(id, 0, 3));
        assert_eq!(
            up.get(id).unwrap().tracks,
            vec![
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
                "a".to_string()
            ]
        );
    }

    #[test]
    fn move_track_out_of_bounds() {
        let mut up = UserPlaylists::default();
        let id = up.create("A");
        up.add_tracks(id, &["a".into(), "b".into()]);
        assert!(!up.move_track(id, 0, 2));
        assert!(!up.move_track(id, 2, 0));
        assert!(!up.move_track(id, 5, 0));
    }

    #[test]
    fn move_track_nonexistent_playlist() {
        let mut up = UserPlaylists::default();
        assert!(!up.move_track(999, 0, 0));
    }

    // --- create_from ---

    #[test]
    fn create_from_copies_tracks() {
        let mut up = UserPlaylists::default();
        let id = up.create_from("From iTunes", vec!["pid1".into(), "pid2".into()]);
        let p = up.get(id).unwrap();
        assert_eq!(p.name, "From iTunes");
        assert_eq!(p.tracks, vec!["pid1".to_string(), "pid2".to_string()]);
    }

    #[test]
    fn create_from_empty_name() {
        let mut up = UserPlaylists::default();
        let id = up.create_from("", vec!["pid1".into()]);
        assert_eq!(up.get(id).unwrap().name, "新規プレイリスト");
    }

    #[test]
    fn create_from_duplicate_name() {
        let mut up = UserPlaylists::default();
        up.create("Test");
        let id = up.create_from("Test", vec!["pid1".into()]);
        assert_eq!(up.get(id).unwrap().name, "Test 2");
    }

    // --- list / get ---

    #[test]
    fn list_returns_all() {
        let mut up = UserPlaylists::default();
        up.create("A");
        up.create("B");
        assert_eq!(up.list().len(), 2);
    }

    #[test]
    fn get_returns_none_for_missing() {
        let up = UserPlaylists::default();
        assert!(up.get(999).is_none());
    }

    // --- to_m3u8 ---

    #[test]
    fn to_m3u8_empty() {
        let empty: Vec<Track> = vec![];
        let s = to_m3u8(empty.iter());
        assert_eq!(s, "#EXTM3U\r\n");
    }

    #[test]
    fn to_m3u8_basic() {
        let tracks = [
            make_track(
                "Song1",
                Some("Artist1"),
                Some("C:\\Music\\song1.mp3"),
                Some(180_500),
            ),
            make_track(
                "Song2",
                Some("Artist2"),
                Some("C:\\Music\\song2.mp3"),
                Some(200_000),
            ),
        ];
        let s = to_m3u8(tracks.iter());
        let lines: Vec<&str> = s.split("\r\n").collect();
        assert_eq!(lines[0], "#EXTM3U");
        assert_eq!(lines[1], "#EXTINF:181,Artist1 - Song1");
        assert_eq!(lines[2], "C:\\Music\\song1.mp3");
        assert_eq!(lines[3], "#EXTINF:200,Artist2 - Song2");
        assert_eq!(lines[4], "C:\\Music\\song2.mp3");
    }

    #[test]
    fn to_m3u8_no_artist() {
        let tracks = [make_track(
            "Song",
            None,
            Some("C:\\song.mp3"),
            Some(100_000),
        )];
        let s = to_m3u8(tracks.iter());
        assert!(s.contains("#EXTINF:100,Song\r\n"));
    }

    #[test]
    fn to_m3u8_empty_artist() {
        let tracks = [make_track(
            "Song",
            Some(""),
            Some("C:\\song.mp3"),
            Some(100_000),
        )];
        let s = to_m3u8(tracks.iter());
        assert!(s.contains("#EXTINF:100,Song\r\n"));
    }

    #[test]
    fn to_m3u8_unknown_duration() {
        let tracks = [make_track("Song", Some("A"), Some("C:\\song.mp3"), None)];
        let s = to_m3u8(tracks.iter());
        assert!(s.contains("#EXTINF:-1,A - Song\r\n"));
    }

    #[test]
    fn to_m3u8_skips_no_location() {
        let tracks = [
            make_track("Song1", Some("A"), Some("C:\\song1.mp3"), Some(100_000)),
            make_track("Song2", Some("B"), None, Some(100_000)),
            make_track("Song3", Some("C"), Some("C:\\song3.mp3"), Some(100_000)),
        ];
        let s = to_m3u8(tracks.iter());
        assert!(!s.contains("Song2"));
        assert!(s.contains("Song1"));
        assert!(s.contains("Song3"));
    }

    #[test]
    fn to_m3u8_replaces_newlines() {
        let tracks = [make_track(
            "Line1\nLine2",
            Some("Art\nist"),
            Some("C:\\song.mp3"),
            Some(100_000),
        )];
        let s = to_m3u8(tracks.iter());
        assert!(s.contains("#EXTINF:100,Art ist - Line1 Line2\r\n"));
    }

    #[test]
    fn to_m3u8_rounds_seconds() {
        let tracks = [
            make_track("A", None, Some("C:\\a.mp3"), Some(500)),
            make_track("B", None, Some("C:\\b.mp3"), Some(499)),
            make_track("C", None, Some("C:\\c.mp3"), Some(1499)),
            make_track("D", None, Some("C:\\d.mp3"), Some(1500)),
        ];
        let s = to_m3u8(tracks.iter());
        assert!(s.contains("#EXTINF:1,A\r\n"));
        assert!(s.contains("#EXTINF:0,B\r\n"));
        assert!(s.contains("#EXTINF:1,C\r\n"));
        assert!(s.contains("#EXTINF:2,D\r\n"));
    }

    // --- JSON 往復 ---

    #[test]
    fn json_roundtrip() {
        let mut up = UserPlaylists::default();
        up.create("A");
        let id2 = up.create("B");
        up.add_tracks(id2, &["pid1".into(), "pid2".into()]);

        let json = serde_json::to_string(&up).unwrap();
        let back: UserPlaylists = serde_json::from_str(&json).unwrap();
        assert_eq!(up, back);
    }

    // --- load / save ---

    #[test]
    fn load_nonexistent_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let up = UserPlaylists::load(dir.path());
        assert!(up.list().is_empty());
    }

    #[test]
    fn load_fixes_next_id_when_too_low() {
        let dir = tempfile::TempDir::new().unwrap();
        let json = r#"{"next_id": 1, "playlists": [{"id": 5, "name": "A", "tracks": []}]}"#;
        std::fs::write(dir.path().join("playlists.json"), json).unwrap();
        let mut up = UserPlaylists::load(dir.path());
        let id = up.create("B");
        assert_eq!(id, 6);
    }

    #[test]
    fn load_next_id_already_correct() {
        let dir = tempfile::TempDir::new().unwrap();
        let json = r#"{"next_id": 10, "playlists": [{"id": 3, "name": "A", "tracks": []}]}"#;
        std::fs::write(dir.path().join("playlists.json"), json).unwrap();
        let mut up = UserPlaylists::load(dir.path());
        let id = up.create("B");
        assert_eq!(id, 10);
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut up = UserPlaylists::default();
        let id = up.create("My List");
        up.add_tracks(id, &["pid1".into(), "pid2".into()]);
        up.save(dir.path()).unwrap();
        let loaded = UserPlaylists::load(dir.path());
        assert_eq!(up, loaded);
    }
}
