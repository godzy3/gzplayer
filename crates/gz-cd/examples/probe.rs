//! 入っている CD の目次・CD-Text・曲名の照会結果を表示する。キャッシュは使わない。
//! `cargo run -p gz-cd --example probe`

fn main() {
    for drive in gz_cd::list_drives() {
        let letter = drive.letter;
        println!("{letter}: ディスク {}", gz_cd::media_present(letter));
        let toc = match gz_cd::read_toc(letter) {
            Ok(toc) => toc,
            Err(error) => {
                println!("  目次: {error}");
                continue;
            }
        };
        for track in &toc.tracks {
            let seconds = toc.audio_sectors(track.number).map(|n| f64::from(n) / 75.0);
            println!(
                "  {:2} lba={} 秒={seconds:?}",
                track.number, track.start_lba
            );
        }
        println!(
            "  leadout={} disc_id={}",
            toc.leadout_lba,
            gz_cd::metadata::disc_id(&toc)
        );
        let text = gz_cd::read_cd_text(letter);
        println!("  CD-Text: {text:?}");
        let dir = std::env::temp_dir().join(format!("gz-cd-probe-{}", std::process::id()));
        let result = gz_cd::metadata::lookup(&toc, text.ok().flatten().as_ref(), None, &dir);
        for found in &result.candidates {
            println!(
                "  候補: {:?} {:?} {:?}",
                found.source, found.album, found.artist
            );
            for track in &found.tracks {
                println!("    {:2} {:?}", track.number, track.title);
            }
        }
        println!("  警告: {:?}", result.warnings);
        let _ = std::fs::remove_dir_all(dir);
    }
}
