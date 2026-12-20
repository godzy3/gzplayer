//! 設定とアプリの状態の保存・復元。
//!
//! `%APPDATA%\gzplayer\` に `settings.json`（設定）と `state.json`（状態）を置く。
//! 壊れたファイルは `storage::load_or_default` が `.broken` に改名して既定値に戻す。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::player::PlayItem;
use gz_audio::PlayQueue;
use gz_library::storage::{self, StorageError};

/// アプリの設定（`settings.json`）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// ライブラリ（iTunes Music Library.xml）のパス
    pub library_path: Option<PathBuf>,
    /// 常に手前に表示するか
    pub always_on_top: bool,
    /// ミニプレイヤーを常に手前に表示するか
    pub mini_always_on_top: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            library_path: None,
            always_on_top: false,
            mini_always_on_top: true,
        }
    }
}

/// ウィンドウの物理画面上の位置と、論理ポイントでの幅・通常表示の高さ。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// ミニプレイヤーの物理画面上の位置。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub x: f32,
    pub y: f32,
}

/// 選択中のタブ
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Tab {
    /// アルバム一覧
    #[default]
    Albums,
    /// アーティスト一覧
    Artists,
    /// 曲一覧
    Songs,
    /// プレイリスト一覧
    Playlists,
    /// CD 一覧
    Cd,
}

/// アプリの状態（`state.json`）
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// 音量（0.0..=1.0）
    pub volume: f32,
    /// 再生キュー（曲の Persistent ID）
    pub queue: PlayQueue<PlayItem>,
    /// 再生位置（ミリ秒）
    pub position_ms: u64,
    /// ウィンドウの物理画面上の位置と、論理ポイントでの幅・通常表示の高さ。
    pub window: Option<WindowRect>,
    pub mini_position: Option<WindowPosition>,
    /// 選択中のタブ
    pub tab: Tab,
    /// ミニモードかどうか
    pub mini_mode: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            volume: 0.8,
            queue: PlayQueue::new(),
            position_ms: 0,
            window: None,
            mini_position: None,
            tab: Tab::Albums,
            mini_mode: false,
        }
    }
}

impl Settings {
    /// `dir/settings.json` から読む。無ければ既定値
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("settings.json");
        storage::load_or_default(&path)
    }

    /// `dir/settings.json` に原子的に保存する
    pub fn save(&self, dir: &Path) -> Result<(), StorageError> {
        let path = dir.join("settings.json");
        storage::save_atomic(&path, self)
    }
}

impl AppState {
    /// `dir/state.json` から読む。無ければ既定値。
    ///
    /// 音量を 0.0..=1.0 に収め、NaN は既定値にする。
    /// キューが不整合なら空のキューに置き換える。
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("state.json");
        let mut state: Self = storage::load_or_default(&path);
        state.sanitize();
        state
    }

    /// `dir/state.json` に原子的に保存する
    pub fn save(&self, dir: &Path) -> Result<(), StorageError> {
        let path = dir.join("state.json");
        storage::save_atomic(&path, self)
    }

    /// 復元した値を正規化する
    fn sanitize(&mut self) {
        // 音量: NaN は既定値、範囲外はクランプ
        if self.volume.is_nan() {
            self.volume = 0.8;
        } else {
            self.volume = self.volume.clamp(0.0, 1.0);
        }
        // キューの不変条件を検証
        if !self.queue.is_consistent() {
            self.queue = PlayQueue::new();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一時ディレクトリに JSON を書く
    fn write_json(dir: &Path, filename: &str, json: &str) {
        std::fs::write(dir.join(filename), json).expect("書き込み");
    }

    // ---- Settings ----

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let settings = Settings {
            library_path: Some(PathBuf::from(r"D:\Music\iTunes")),
            always_on_top: true,
            mini_always_on_top: false,
        };
        settings.save(dir.path()).expect("保存できる");
        let loaded = Settings::load(dir.path());
        assert_eq!(loaded, settings);
    }

    #[test]
    fn settings_load_missing_file_returns_default() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let loaded = Settings::load(dir.path());
        assert_eq!(loaded, Settings::default());
    }

    #[test]
    fn settings_corrupted_json_returns_default() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "settings.json", "{broken");
        let loaded = Settings::load(dir.path());
        assert_eq!(loaded, Settings::default());
        assert!(dir.path().join("settings.json.broken").exists());
    }

    #[test]
    fn settings_load_missing_fields() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "settings.json", r#"{"always_on_top": true}"#);
        let loaded = Settings::load(dir.path());
        assert!(loaded.always_on_top);
        assert!(loaded.library_path.is_none());
        assert!(loaded.mini_always_on_top);
    }

    #[test]
    fn settings_load_extra_fields() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "settings.json",
            r#"{"always_on_top": true, "old_field": "gone"}"#,
        );
        let loaded = Settings::load(dir.path());
        assert!(loaded.always_on_top);
    }

    #[test]
    fn settings_overwrite() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let s1 = Settings::default();
        let s2 = Settings {
            library_path: Some(PathBuf::from("x")),
            always_on_top: true,
            ..Settings::default()
        };
        s1.save(dir.path()).expect("1 回目");
        s2.save(dir.path()).expect("2 回目");
        assert_eq!(Settings::load(dir.path()), s2);
    }

    // ---- AppState ----

    #[test]
    fn state_round_trip() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let state = AppState {
            volume: 0.5,
            queue: {
                let mut q = PlayQueue::new();
                q.push_back(PlayItem::Library("id1".into()));
                q.push_back(PlayItem::Library("id2".into()));
                q
            },
            position_ms: 12345,
            window: Some(WindowRect {
                x: 10.0,
                y: 20.0,
                width: 800.0,
                height: 600.0,
            }),
            mini_position: Some(WindowPosition { x: 450.0, y: 20.0 }),
            tab: Tab::Songs,
            mini_mode: true,
        };
        state.save(dir.path()).expect("保存できる");
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 0.5);
        assert_eq!(loaded.position_ms, 12345);
        assert_eq!(loaded.tab, Tab::Songs);
        assert!(loaded.mini_mode);
        assert_eq!(loaded.mini_position, state.mini_position);
        assert_eq!(
            loaded.window,
            Some(WindowRect {
                x: 10.0,
                y: 20.0,
                width: 800.0,
                height: 600.0,
            })
        );
        assert_eq!(loaded.queue.len(), 2);
        assert_eq!(
            loaded.queue.current(),
            Some(&PlayItem::Library("id1".into()))
        );
    }

    #[test]
    fn state_load_missing_file_returns_default() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded, AppState::default());
    }

    #[test]
    fn state_corrupted_json_returns_default() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "state.json", "{oops");
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded, AppState::default());
        assert!(dir.path().join("state.json.broken").exists());
    }

    #[test]
    fn state_load_missing_fields() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "state.json", r#"{"volume": 0.5}"#);
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 0.5);
        assert!(loaded.queue.is_empty());
        assert_eq!(loaded.position_ms, 0);
        assert_eq!(loaded.tab, Tab::Albums);
        assert!(!loaded.mini_mode);
        assert!(loaded.window.is_none());
    }

    #[test]
    fn state_from_before_the_mini_player_keeps_its_values() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "state.json",
            r#"{"volume": 0.3, "mini_mode": true, "tab": "Songs",
                "window": {"x": 10.0, "y": 20.0, "width": 400.0, "height": 500.0}}"#,
        );
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 0.3);
        assert!(loaded.mini_mode);
        assert_eq!(loaded.tab, Tab::Songs);
        assert_eq!(loaded.window.map(|window| window.width), Some(400.0));
        assert!(loaded.mini_position.is_none());
    }

    #[test]
    fn state_load_extra_fields() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "state.json",
            r#"{"volume": 0.3, "old_removed": true}"#,
        );
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 0.3);
    }

    #[test]
    fn state_overwrite() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let s1 = AppState::default();
        let s2 = AppState {
            volume: 1.0,
            ..AppState::default()
        };
        s1.save(dir.path()).expect("1 回目");
        s2.save(dir.path()).expect("2 回目");
        assert_eq!(AppState::load(dir.path()), s2);
    }

    // ---- 音量の正規化 ----

    #[test]
    fn volume_clamped_above_1() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "state.json", r#"{"volume": 2.5}"#);
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 1.0);
    }

    #[test]
    fn volume_clamped_below_0() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "state.json", r#"{"volume": -0.5}"#);
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 0.0);
    }

    #[test]
    fn volume_nan_uses_default() {
        let mut state = AppState {
            volume: f32::NAN,
            ..AppState::default()
        };
        state.sanitize();
        assert_eq!(state.volume, 0.8);
    }

    #[test]
    fn volume_in_range_kept() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(dir.path(), "state.json", r#"{"volume": 0.5}"#);
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.volume, 0.5);
    }

    // ---- 不整合なキュー ----

    #[test]
    fn inconsistent_queue_shuffled_order_when_shuffle_off() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "state.json",
            r#"{
                "queue": {
                    "items": ["a", "b", "c"],
                    "order": [2, 1, 0],
                    "cursor": 0,
                    "shuffle": false,
                    "repeat": "Off"
                }
            }"#,
        );
        let loaded = AppState::load(dir.path());
        assert!(loaded.queue.is_empty());
    }

    #[test]
    fn inconsistent_queue_duplicate_order() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "state.json",
            r#"{
                "queue": {
                    "items": ["a", "b"],
                    "order": [0, 0],
                    "cursor": 0,
                    "shuffle": true,
                    "repeat": "Off"
                }
            }"#,
        );
        let loaded = AppState::load(dir.path());
        assert!(loaded.queue.is_empty());
    }

    #[test]
    fn inconsistent_queue_cursor_out_of_range() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "state.json",
            r#"{
                "queue": {
                    "items": ["a", "b"],
                    "order": [0, 1],
                    "cursor": 5,
                    "shuffle": false,
                    "repeat": "Off"
                }
            }"#,
        );
        let loaded = AppState::load(dir.path());
        assert!(loaded.queue.is_empty());
    }

    #[test]
    fn consistent_queue_is_kept() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        write_json(
            dir.path(),
            "state.json",
            r#"{
                "queue": {
                    "items": ["a", "b", "c"],
                    "order": [0, 1, 2],
                    "cursor": 1,
                    "shuffle": false,
                    "repeat": "Off"
                }
            }"#,
        );
        let loaded = AppState::load(dir.path());
        assert_eq!(loaded.queue.len(), 3);
        assert_eq!(loaded.queue.current(), Some(&PlayItem::Library("b".into())));
    }
}
