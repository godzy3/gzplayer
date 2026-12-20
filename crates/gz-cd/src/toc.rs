use std::ops::Range;

use crate::{CdError, response};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toc {
    pub first_track: u8,
    pub last_track: u8,
    pub tracks: Vec<TocTrack>,
    pub leadout_lba: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocTrack {
    pub number: u8,
    pub start_lba: u32,
    pub is_audio: bool,
}

/// 音声の後ろにデータのセッションが続く盤（エンハンスド CD）で、セッションの境目にある
/// リードアウト・リードイン・プリギャップのセクタ数（6750 + 4500 + 150）。音声としては読めない。
pub(crate) const SESSION_GAP: u32 = 11_400;

impl Toc {
    /// `tracks[index]` の終わり（次の曲の始まり）の LBA。セッションの境目の空白は含めない。
    fn track_end(&self, index: usize) -> u32 {
        let track = &self.tracks[index];
        match self.tracks.get(index + 1) {
            Some(next) if track.is_audio && !next.is_audio => next
                .start_lba
                .checked_sub(SESSION_GAP)
                .filter(|&end| end > track.start_lba)
                .unwrap_or(next.start_lba),
            Some(next) => next.start_lba,
            None => self.leadout_lba,
        }
    }

    /// 曲の長さ（セクタ数。75 セクタで 1 秒）。データトラックや、無い番号では `None`。
    pub fn audio_sectors(&self, number: u8) -> Option<u32> {
        self.audio_range(number).ok().map(|r| r.end - r.start)
    }

    pub(crate) fn audio_range(&self, number: u8) -> Result<Range<u32>, CdError> {
        let index = self
            .tracks
            .iter()
            .position(|t| t.number == number)
            .ok_or(CdError::TrackNotFound(number))?;
        let track = &self.tracks[index];
        if !track.is_audio {
            return Err(CdError::DataTrack(number));
        }
        let end = self.track_end(index);
        if track.start_lba >= end || end > self.leadout_lba {
            return Err(CdError::InvalidToc("トラックの範囲が不正"));
        }
        Ok(track.start_lba..end)
    }
}

/// FORMAT_TOC、MSF=0 の CDROM_TOC を解析する。LBA にプリギャップは加算しない。
pub fn parse_toc(bytes: &[u8]) -> Result<Toc, CdError> {
    let data = response(bytes)
        .filter(|d| d.len() >= 4)
        .ok_or(CdError::InvalidToc("ヘッダーまたは本体が不足"))?;
    let (first_track, last_track) = (data[2], data[3]);
    if first_track == 0 || first_track > last_track || last_track > 99 {
        return Err(CdError::InvalidToc("トラック番号の範囲が不正"));
    }
    let count = usize::from(last_track - first_track + 1);
    let (entries, rest) = data[4..].as_chunks::<8>();
    if !rest.is_empty() || entries.len() != count + 1 || entries[count][2] != 0xaa {
        return Err(CdError::InvalidToc("記述子数またはリードアウトが不正"));
    }
    let lba = |d: &[u8; 8]| u32::from_be_bytes([d[4], d[5], d[6], d[7]]);
    let mut tracks = Vec::with_capacity(count);
    for (number, pair) in (first_track..=last_track).zip(entries.windows(2)) {
        let start_lba = lba(&pair[0]);
        if pair[0][2] != number || start_lba >= lba(&pair[1]) {
            return Err(CdError::InvalidToc("トラック番号または LBA が昇順でない"));
        }
        // TRACK_DATA の第 2 バイトは上位が ADR、下位が Control。
        tracks.push(TocTrack {
            number,
            start_lba,
            is_audio: pair[0][1] & 4 == 0,
        });
    }
    Ok(Toc {
        first_track,
        last_track,
        tracks,
        leadout_lba: lba(&entries[count]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enhanced_cd() -> Vec<u8> {
        let mut bytes = vec![0, 42, 1, 4];
        for (number, lba) in [(1, 0u32), (2, 12000), (3, 24000), (4, 47000), (0xaa, 90000)] {
            bytes.extend([0, if number == 4 { 0x14 } else { 0x10 }, number, 0]);
            bytes.extend(lba.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn enhanced_disc_preserves_data_track_and_leadout() {
        let mut bytes = enhanced_cd();
        bytes.resize(804, 0);
        let toc = parse_toc(&bytes).unwrap();
        assert_eq!(
            (toc.first_track, toc.last_track, toc.leadout_lba),
            (1, 4, 90000)
        );
        assert_eq!(
            toc.tracks
                .iter()
                .map(|t| (t.number, t.start_lba, t.is_audio))
                .collect::<Vec<_>>(),
            [
                (1, 0, true),
                (2, 12000, true),
                (3, 24000, true),
                (4, 47000, false)
            ]
        );
        assert_eq!(toc.audio_range(3).unwrap(), 24000..35600);
        assert!(matches!(
            crate::open_track_source('?', &toc, 4),
            Err(CdError::DataTrack(4))
        ));
        assert!(matches!(toc.audio_range(5), Err(CdError::TrackNotFound(5))));
    }

    #[test]
    fn rejects_truncated_or_inconsistent_toc() {
        let bytes = enhanced_cd();
        for n in 0..bytes.len() {
            assert!(parse_toc(&bytes[..n]).is_err());
        }
        for (index, value) in [(1, 41), (2, 0), (3, 2), (14, 1), (38, 5), (8, 1)] {
            let mut bad = bytes.clone();
            bad[index] = value;
            assert!(parse_toc(&bad).is_err());
        }
    }

    #[test]
    fn session_gap_before_data_track_is_not_audio() {
        let track = |number, start_lba, is_audio| TocTrack {
            number,
            start_lba,
            is_audio,
        };
        let mut toc = Toc {
            first_track: 1,
            last_track: 3,
            tracks: vec![
                track(1, 0, true),
                track(2, 15_000, true),
                track(3, 50_000, false),
            ],
            leadout_lba: 60_000,
        };
        assert_eq!(toc.audio_range(1).unwrap(), 0..15_000);
        assert_eq!(toc.audio_range(2).unwrap(), 15_000..38_600);
        assert_eq!(toc.audio_sectors(2), Some(23_600));
        assert_eq!(toc.audio_sectors(3), None);
        // 空白を引くと長さが残らない盤では、引かずにそのまま読む。
        toc.tracks[2].start_lba = 20_000;
        assert_eq!(toc.audio_range(2).unwrap(), 15_000..20_000);
    }
}
