//! iTunes ライブラリから読み込んだ曲とプレイリストの型。

use std::path::PathBuf;
use std::time::SystemTime;

/// iTunes の `Track ID`。同じ XML の中でだけ一意。
pub type TrackId = u32;

/// 1 曲。iTunes XML の `Tracks` の 1 要素に対応する。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Track {
    pub id: TrackId,
    /// iTunes の `Persistent ID`（16 桁の 16 進）。XML を書き出し直しても変わらない。
    pub persistent_id: String,
    pub name: String,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub composer: Option<String>,
    /// 並べ替え用の読み（`Sort Name` など）。無ければ `None`。
    pub sort_name: Option<String>,
    pub sort_artist: Option<String>,
    pub sort_album_artist: Option<String>,
    pub sort_album: Option<String>,
    pub year: Option<u32>,
    pub disc_number: Option<u32>,
    pub disc_count: Option<u32>,
    pub track_number: Option<u32>,
    pub track_count: Option<u32>,
    pub duration_ms: Option<u64>,
    /// `Compilation` が true の曲。
    pub compilation: bool,
    pub date_added: Option<SystemTime>,
    pub kind: Option<String>,
    /// ローカルファイルのパス。ストリームなどファイルでない曲は `None`。
    pub location: Option<PathBuf>,
    /// gzplayer で再生できるか（保護 AAC・ストリーム・ファイル無しは false）。
    pub playable: bool,
    /// XML 内で何番目に現れたか（0 始まり）。曲順の最後の手がかりに使う。
    pub xml_order: usize,
}

/// iTunes のプレイリスト（読み取り専用）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Playlist {
    pub id: u32,
    pub persistent_id: String,
    /// フォルダの中にあるときの親フォルダの `Persistent ID`。
    pub parent_persistent_id: Option<String>,
    pub name: String,
    pub smart: bool,
    pub folder: bool,
    pub track_ids: Vec<TrackId>,
}

/// 読み込んだライブラリ全体。
#[derive(Debug, Clone, Default)]
pub struct Library {
    /// XML に現れた順。
    pub tracks: Vec<Track>,
    /// XML に現れた順。組み込みプレイリスト（ライブラリ全体・ミュージックなど）は含まない。
    pub playlists: Vec<Playlist>,
    pub music_folder: Option<PathBuf>,
}
