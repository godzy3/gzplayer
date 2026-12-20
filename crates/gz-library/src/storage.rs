//! ユーザーデータの保存・復元ユーティリティ。
//!
//! `%APPDATA%\gzplayer\` に JSON で保存するための基本処理。
//! 壊れたファイルは起動を止めないよう `.broken` に改名して既定値で続行する。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Serialize, de::DeserializeOwned};
use thiserror::Error;

/// 保存・読み込みで発生するエラー
#[derive(Debug, Error)]
pub enum StorageError {
    /// ファイル操作に失敗した
    #[error("ファイル操作に失敗しました: {0}")]
    Io(#[from] io::Error),
    /// JSON の変換に失敗した
    #[error("JSON の変換に失敗しました: {0}")]
    Json(#[from] serde_json::Error),
}

/// `%APPDATA%\gzplayer`。取得できなければ `None`
pub fn app_data_dir() -> Option<PathBuf> {
    // 動作確認で普段の設定を汚さないよう、保存先を変えられる
    if let Some(dir) = std::env::var_os("GZPLAYER_DATA_DIR").filter(|dir| !dir.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    dirs::config_dir().map(|d| d.join("gzplayer"))
}

/// パスの末尾に拡張子を足す（例: `state.json` → `state.json.broken`）
fn path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// 読み込みを試す。ほかのプログラムが掴んでいる間の失敗で既定値に戻ると、次の保存で
/// 元のデータを失うので、ファイルが無いとき以外は少し待って読み直す。
fn read_with_retry(path: &Path) -> Option<String> {
    for _ in 0..10 {
        match fs::read_to_string(path) {
            Ok(text) => return Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
            // UTF-8 でない中身は壊れたファイルとして扱う（JSON として読めず .broken になる）
            Err(e) if e.kind() == io::ErrorKind::InvalidData => return Some(String::new()),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
    None
}

/// JSON を読む。
///
/// - ファイルが無ければ既定値を返す
/// - JSON が壊れていたら `<名前>.broken` に改名して既定値を返す（改名に失敗しても既定値）
/// - I/O の一時的な失敗（共有違反など、ファイルが無い以外の読み取りエラー）では
///   改名せずに既定値を返す
pub fn load_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Some(text) = read_with_retry(path) else {
        return T::default();
    };
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(_) => {
            // 壊れている: .broken に改名（失敗しても既定値で続行）
            let broken = path_with_suffix(path, ".broken");
            let _ = fs::rename(path, &broken);
            T::default()
        }
    }
}

/// 親フォルダを作り、同じフォルダの一時ファイル（`<名前>.tmp`）に書いて
/// flush・sync してから rename で置き換える
pub fn save_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), StorageError> {
    // 親フォルダを作成
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    // 一時ファイルに書き込む
    let tmp = path_with_suffix(path, ".tmp");
    let json = serde_json::to_string_pretty(value)?;
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
    }
    // rename で置き換える
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// テスト用の最小構造体
    #[derive(Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
    #[serde(default)]
    struct TestData {
        value: u32,
        name: String,
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("test.json");
        let result: TestData = load_or_default(&path);
        assert_eq!(result, TestData::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("test.json");
        let data = TestData {
            value: 42,
            name: "hello".into(),
        };
        save_atomic(&path, &data).expect("保存できる");
        let loaded: TestData = load_or_default(&path);
        assert_eq!(loaded, data);
    }

    #[test]
    fn corrupted_json_is_renamed_and_default_returned() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("test.json");
        fs::write(&path, "{invalid json!").expect("壊れたファイルを書く");
        let result: TestData = load_or_default(&path);
        assert_eq!(result, TestData::default());
        // .broken に改名されている
        assert!(path_with_suffix(&path, ".broken").exists());
        // 元のファイルは消えている
        assert!(!path.exists());
    }

    #[test]
    fn overwrite_existing_file() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("test.json");
        let data1 = TestData {
            value: 1,
            name: "a".into(),
        };
        let data2 = TestData {
            value: 2,
            name: "b".into(),
        };
        save_atomic(&path, &data1).expect("1 回目の保存");
        save_atomic(&path, &data2).expect("2 回目の保存");
        let loaded: TestData = load_or_default(&path);
        assert_eq!(loaded, data2);
    }

    #[test]
    fn load_with_missing_fields_uses_defaults() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("test.json");
        // name がない JSON → Default が使われる
        fs::write(&path, r#"{"value": 5}"#).expect("ファイルを書く");
        let loaded: TestData = load_or_default(&path);
        assert_eq!(loaded.value, 5);
        assert_eq!(loaded.name, String::new());
    }

    #[test]
    fn load_with_extra_fields_is_ignored() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("test.json");
        fs::write(
            &path,
            r#"{"value": 5, "name": "x", "extra": true, "another": 42}"#,
        )
        .expect("ファイルを書く");
        let loaded: TestData = load_or_default(&path);
        assert_eq!(loaded.value, 5);
        assert_eq!(loaded.name, "x");
    }

    #[test]
    fn save_creates_parent_directory() {
        let dir = tempfile::TempDir::new().expect("一時ディレクトリ");
        let path = dir.path().join("sub").join("deep").join("test.json");
        let data = TestData {
            value: 7,
            name: "deep".into(),
        };
        save_atomic(&path, &data).expect("ディレクトリを作れる");
        let loaded: TestData = load_or_default(&path);
        assert_eq!(loaded, data);
    }

    #[test]
    fn app_data_dir_returns_valid_path() {
        if let Some(dir) = app_data_dir() {
            assert!(dir.ends_with("gzplayer"));
        }
    }
}
