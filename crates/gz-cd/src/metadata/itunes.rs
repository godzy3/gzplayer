//! 起動中の iTunes が表示している CD の曲名を、COM で読む（読み取り専用）。

use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromProgID, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPPARAMS, IDispatch,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, GUID, PCWSTR, w};

use super::{DiscMetadata, DiscTrack, MetadataSource, nonblank};
use crate::{Toc, TocTrack};

const AUDIO_CD: i32 = 3;
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// iTunes に入っている CD を、読んだままの形で持つ。
#[derive(Debug, Default)]
struct Disc {
    album: String,
    artist: String,
    year: i32,
    compilation: bool,
    tracks: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    title: String,
    artist: String,
    seconds: i32,
}

/// iTunes が動いていなければすぐに戻る。曲名をまだ調べている間は `wait` まで待つ。
pub(super) fn lookup(toc: &Toc, audio: &[&TocTrack], wait: Duration) -> Option<DiscMetadata> {
    let deadline = Instant::now() + wait;
    loop {
        // CoCreateInstance は止まっている iTunes を起動してしまうので、先に確かめる。
        if !is_running() {
            return None;
        }
        let discs = read_discs().unwrap_or_default();
        if let Some(found) = discs.iter().find_map(|disc| convert(disc, toc, audio)) {
            return Some(found);
        }
        if Instant::now() + RETRY_INTERVAL > deadline {
            return None;
        }
        thread::sleep(RETRY_INTERVAL);
    }
}

fn convert(disc: &Disc, toc: &Toc, audio: &[&TocTrack]) -> Option<DiscMetadata> {
    let same = disc.tracks.len() == audio.len()
        && disc.tracks.iter().zip(audio).all(|(entry, track)| {
            toc.audio_sectors(track.number)
                .is_some_and(|sectors| entry.seconds.abs_diff((sectors / 75) as i32) <= 2)
        });
    // 曲名が分からない間、iTunes は「トラック 01」のような仮の名前を返す。
    if !same || disc.tracks.iter().all(|entry| is_placeholder(&entry.title)) {
        return None;
    }
    let artist = nonblank(Some(&disc.artist)).or_else(|| {
        let first = &disc.tracks.first()?.artist;
        if disc.tracks.iter().all(|entry| entry.artist == *first) {
            nonblank(Some(first))
        } else {
            disc.compilation.then(|| "Various Artists".to_owned())
        }
    });
    Some(DiscMetadata {
        source: MetadataSource::ITunes,
        album: nonblank(Some(&disc.album)),
        artist,
        year: u32::try_from(disc.year).ok().filter(|&year| year > 0),
        tracks: disc
            .tracks
            .iter()
            .zip(audio)
            .map(|(entry, track)| DiscTrack {
                number: track.number,
                title: nonblank(Some(&entry.title)),
                artist: nonblank(Some(&entry.artist)),
            })
            .collect(),
    })
}

fn is_placeholder(title: &str) -> bool {
    ["トラック", "Track"].iter().any(|prefix| {
        title.strip_prefix(prefix).is_some_and(|rest| {
            let rest = rest.trim();
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
        })
    }) || title.trim().is_empty()
}

fn is_running() -> bool {
    // SAFETY: スナップショットのハンドルは最後に閉じ、構造体は大きさを設定して渡す。
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Process32FirstW(snapshot, &mut entry);
        let mut found = false;
        while next.is_ok() && !found {
            let length = entry.szExeFile.iter().position(|&c| c == 0);
            let name = &entry.szExeFile[..length.unwrap_or(entry.szExeFile.len())];
            found = String::from_utf16_lossy(name).eq_ignore_ascii_case("iTunes.exe");
            next = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: CoInitializeEx が成功したスレッドでだけ作る。
        unsafe { CoUninitialize() };
    }
}

fn read_discs() -> windows::core::Result<Vec<Disc>> {
    // SAFETY: 初期化に成功したときだけ Apartment が後始末する。COM の参照はそれより先に解放される。
    let (_apartment, app) = unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let apartment = Apartment;
        let class = CLSIDFromProgID(w!("iTunes.Application"))?;
        let app: IDispatch = CoCreateInstance(&class, None, CLSCTX_LOCAL_SERVER)?;
        (apartment, app)
    };
    let mut discs = Vec::new();
    for source in items(&object(&app, w!("Sources"))?)? {
        if number(&source, w!("Kind"))? != AUDIO_CD {
            continue;
        }
        for playlist in items(&object(&source, w!("Playlists"))?)? {
            let tracks = items(&object(&playlist, w!("Tracks"))?)?
                .iter()
                .map(|track| {
                    Ok(Entry {
                        title: text(track, w!("Name"))?,
                        artist: text(track, w!("Artist"))?,
                        seconds: number(track, w!("Duration"))?,
                    })
                })
                .collect::<windows::core::Result<_>>()?;
            discs.push(Disc {
                album: text(&playlist, w!("Name"))?,
                artist: text(&playlist, w!("Artist")).unwrap_or_default(),
                year: number(&playlist, w!("Year")).unwrap_or_default(),
                compilation: get(&playlist, w!("Compilation"), None)
                    .and_then(|value| bool::try_from(&value))
                    .unwrap_or_default(),
                tracks,
            });
        }
    }
    Ok(discs)
}

/// 1 から始まる iTunes のコレクションを順に読む。
fn items(collection: &IDispatch) -> windows::core::Result<Vec<IDispatch>> {
    (1..=number(collection, w!("Count"))?)
        .map(|i| IDispatch::try_from(&get(collection, w!("Item"), Some(i))?))
        .collect()
}

fn object(target: &IDispatch, name: PCWSTR) -> windows::core::Result<IDispatch> {
    IDispatch::try_from(&get(target, name, None)?)
}

fn number(target: &IDispatch, name: PCWSTR) -> windows::core::Result<i32> {
    i32::try_from(&get(target, name, None)?)
}

fn text(target: &IDispatch, name: PCWSTR) -> windows::core::Result<String> {
    // 空欄は文字列でない値で返ることがある。
    Ok(BSTR::try_from(&get(target, name, None)?)
        .map(|value| value.display().to_string())
        .unwrap_or_default())
}

fn get(target: &IDispatch, name: PCWSTR, index: Option<i32>) -> windows::core::Result<VARIANT> {
    let mut argument = index.map(VARIANT::from);
    let parameters = DISPPARAMS {
        rgvarg: argument
            .as_mut()
            .map_or(std::ptr::null_mut(), std::ptr::from_mut),
        cArgs: u32::from(index.is_some()),
        ..Default::default()
    };
    let mut id = 0;
    let mut result = VARIANT::default();
    // SAFETY: 名前は終端 NUL 付き。引数と結果は呼び出しが戻るまで生きている。
    unsafe {
        target.GetIDsOfNames(&GUID::zeroed(), &name, 1, 0, &mut id)?;
        target.Invoke(
            id,
            &GUID::zeroed(),
            0,
            DISPATCH_FLAGS(DISPATCH_PROPERTYGET.0 | DISPATCH_METHOD.0),
            &parameters,
            Some(&mut result),
            None,
            None,
        )?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toc() -> Toc {
        Toc {
            first_track: 1,
            last_track: 2,
            tracks: [(1, 0), (2, 7_500)]
                .map(|(number, start_lba)| TocTrack {
                    number,
                    start_lba,
                    is_audio: true,
                })
                .to_vec(),
            leadout_lba: 22_500,
        }
    }

    fn disc(entries: [(&str, &str, i32); 2]) -> Disc {
        Disc {
            album: "Album".into(),
            year: 2009,
            tracks: entries
                .map(|(title, artist, seconds)| Entry {
                    title: title.into(),
                    artist: artist.into(),
                    seconds,
                })
                .into(),
            ..Disc::default()
        }
    }

    fn check(disc: &Disc) -> Option<DiscMetadata> {
        let toc = toc();
        convert(disc, &toc, &toc.tracks.iter().collect::<Vec<_>>())
    }

    #[test]
    fn uses_names_only_when_every_length_matches() {
        let found = check(&disc([("First", "A", 100), ("Track 2", "A", 199)])).unwrap();
        assert_eq!(found.source, MetadataSource::ITunes);
        assert_eq!(found.artist.as_deref(), Some("A"));
        assert_eq!(found.year, Some(2009));
        assert_eq!(found.tracks[1].title.as_deref(), Some("Track 2"));
        assert!(check(&disc([("First", "A", 100), ("Second", "A", 203)])).is_none());
    }

    #[test]
    fn placeholder_names_are_not_a_result() {
        assert!(check(&disc([("トラック 01", "", 100), ("トラック 02", "", 200)])).is_none());
        assert!(check(&disc([("Track 01", "", 100), ("Track 02", "", 200)])).is_none());
    }
}
