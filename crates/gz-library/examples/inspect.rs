//! ライブラリを読み、アルバムのまとめ結果を表示する確認用ツール。
//! `cargo run --release -p gz-library --example inspect -- [アルバム名の一部]`

use std::collections::HashMap;
use std::time::Instant;

use gz_library::{AlbumOverrides, group_albums, itunes_xml};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = std::env::args().nth(1).map(|s| s.to_lowercase());
    let path = itunes_xml::default_library_path().ok_or("ライブラリが見つかりません")?;
    let started = Instant::now();
    let library = itunes_xml::load_library(&path)?;
    let loaded = started.elapsed();
    let albums = group_albums(&library.tracks, &AlbumOverrides::default());
    let grouped = started.elapsed() - loaded;
    println!(
        "曲 {} / 再生不可 {} / ファイルなし {} / アルバム {} / プレイリスト {}（読み込み {loaded:?}、まとめ {grouped:?}）",
        library.tracks.len(),
        library.tracks.iter().filter(|t| !t.playable).count(),
        library
            .tracks
            .iter()
            .filter(|t| t.playable && !t.location.as_ref().is_some_and(|p| p.is_file()))
            .count(),
        albums.len(),
        library.playlists.len(),
    );
    let Some(filter) = filter else { return Ok(()) };
    let tracks: HashMap<_, _> = library.tracks.iter().map(|t| (t.id, t)).collect();
    for album in albums
        .iter()
        .filter(|a| a.name.to_lowercase().contains(&filter))
    {
        println!("\n{} / {} ({:?})", album.name, album.artist, album.year);
        for id in &album.track_ids {
            let t = tracks[id];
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
