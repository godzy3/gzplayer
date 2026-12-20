//! 音楽 CD の TOC・CD-Text・音声の読み出しとメタデータの取得。
//! ドライブ列挙、メディア確認、読み出し、音源のオープンは UI スレッドの外で行う。

mod audio;
mod cd_text;
mod drive;
pub mod metadata;
mod toc;

pub use audio::{ReadStats, open_track_source, open_track_source_with_stats};
pub use cd_text::{CdText, CdTextTrack, parse_cd_text};
pub use drive::{CdDrive, list_drives, media_present, read_cd_text, read_toc};
pub use metadata::{
    DiscMetadata, DiscTrack, LookupResult, MetadataSource, disc_id, lookup, remember_choice,
};
pub use toc::{Toc, TocTrack, parse_toc};

#[derive(Debug, thiserror::Error)]
pub enum CdError {
    #[error("ドライブ文字が不正です: {0}")]
    InvalidDrive(char),
    #[error("CD の入出力に失敗しました: {0}")]
    Io(#[from] std::io::Error),
    #[error("TOC が不正です: {0}")]
    InvalidToc(&'static str),
    #[error("CD-Text の長さが不正です")]
    InvalidCdText,
    #[error("トラック {0} が見つかりません")]
    TrackNotFound(u8),
    #[error("トラック {0} はデータトラックです")]
    DataTrack(u8),
}

// TOC と CD-Text の先頭 2 バイトは、長さフィールド自身を除いたバイト数。
fn response(bytes: &[u8]) -> Option<&[u8]> {
    let len = u16::from_be_bytes(bytes.get(..2)?.try_into().ok()?);
    bytes.get(..usize::from(len) + 2)
}
