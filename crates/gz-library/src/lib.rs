//! iTunes ライブラリの読み込み、アルバム同定、索引、自作プレイリストの保存。

pub mod album;
pub mod itunes_xml;
pub mod model;
pub mod storage;
pub mod user_playlists;
pub mod watcher;

pub use album::{Album, AlbumOverrides, group_albums};
pub use model::*;
