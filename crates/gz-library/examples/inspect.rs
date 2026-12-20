//! ライブラリを読み、索引の構築時間と検索結果を表示する確認用ツール。
//! `cargo run --release -p gz-library --example inspect -- [検索語...]`

use std::time::Instant;

use gz_library::{AlbumOverrides, AlbumSort, LibraryIndex, TrackSort, itunes_xml};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let path = itunes_xml::default_library_path().ok_or("ライブラリが見つかりません")?;
    let started = Instant::now();
    let library = itunes_xml::load_library(&path)?;
    let loaded = started.elapsed();
    let track_count = library.tracks.len();
    let unplayable = library.tracks.iter().filter(|t| !t.playable).count();
    let missing = library
        .tracks
        .iter()
        .filter(|t| t.playable && !t.location.as_ref().is_some_and(|p| p.is_file()))
        .count();
    let started = Instant::now();
    let index = LibraryIndex::build(library, &AlbumOverrides::default());
    let indexed = started.elapsed();
    println!(
        "曲 {track_count} / 再生不可 {unplayable} / ファイルなし {missing} / アルバム {} / プレイリスト {}（読み込み {loaded:?}、索引構築 {indexed:?}）",
        index.albums().len(),
        index.playlists().len(),
    );
    if args.is_empty() {
        return Ok(());
    }
    let query = args.join(" ");
    let started = Instant::now();
    let tracks = index.find_tracks(&query, TrackSort::default());
    let track_time = started.elapsed();
    let started = Instant::now();
    let albums = index.find_albums(&query, AlbumSort::default());
    let album_time = started.elapsed();
    println!("曲検索 {} 件（{track_time:?}）", tracks.len());
    println!("アルバム検索 {} 件（{album_time:?}）", albums.len());
    for idx in albums {
        let album = &index.albums()[idx];
        println!("\n{} / {} ({:?})", album.name, album.artist, album.year);
        for t in index.album_tracks(idx) {
            println!(
                "  {}-{:02} {} / {}",
                t.disc_number.unwrap_or(1),
                t.track_number.unwrap_or(0),
                t.name,
                t.artist.as_deref().unwrap_or("-"),
            );
        }
    }
    Ok(())
}
