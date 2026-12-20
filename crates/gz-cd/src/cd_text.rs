use crate::{CdError, response};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CdText {
    pub album: Option<String>,
    pub album_artist: Option<String>,
    /// トラック n は添字 n - 1。末尾の情報がない曲は含めない。
    pub tracks: Vec<CdTextTrack>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CdTextTrack {
    pub title: Option<String>,
    pub artist: Option<String>,
}

type Pack = [u8; 18];
const TITLE: u8 = 0x80;
const PERFORMER: u8 = 0x81;
const SIZE_INFO: u8 = 0x8f;

/// CDROM_TOC_CD_TEXT_DATA またはヘッダーを除いたパック列を解析する。
/// 複数言語の場合は読める最初のブロックを採用する。末尾の CRC は使わない。
pub fn parse_cd_text(bytes: &[u8]) -> Result<Option<CdText>, CdError> {
    if bytes.is_empty() || bytes == [0; 4] {
        return Ok(None);
    }
    let body = if bytes[0] >= 0x80 && bytes.len().is_multiple_of(18) {
        bytes
    } else {
        response(bytes)
            .and_then(|d| d.get(4..))
            .ok_or(CdError::InvalidCdText)?
    };
    let (packs, rest) = body.as_chunks::<18>();
    if !rest.is_empty() {
        return Err(CdError::InvalidCdText);
    }

    for block in 0..8 {
        let mut group: Vec<_> = packs.iter().filter(|p| (p[3] >> 4) & 7 == block).collect();
        if group.is_empty() {
            continue;
        }
        group.sort_by_key(|p| p[2]);
        // 0x8F は 3 パックに分かれ、先頭パックの本文 1 バイト目が文字コード。
        let charset = group
            .iter()
            .find(|p| p[0] == SIZE_INFO && p[1] == 0)
            .map_or(0, |p| p[4]);
        if !matches!(charset, 0 | 1 | 0x80) {
            continue;
        }
        let mut text = CdText::default();
        read_fields(&group, TITLE, charset, &mut text);
        read_fields(&group, PERFORMER, charset, &mut text);
        if text != CdText::default() {
            return Ok(Some(text));
        }
    }
    Ok(None)
}

impl CdText {
    fn set(&mut self, kind: u8, number: u8, value: String) {
        let (title, artist) = if number == 0 {
            (&mut self.album, &mut self.album_artist)
        } else {
            let n = usize::from(number);
            if self.tracks.len() < n {
                self.tracks.resize_with(n, CdTextTrack::default);
            }
            let track = &mut self.tracks[n - 1];
            (&mut track.title, &mut track.artist)
        };
        if kind == TITLE {
            *title = Some(value);
        } else {
            *artist = Some(value);
        }
    }
}

fn read_fields(packs: &[&Pack], kind: u8, charset: u8, text: &mut CdText) {
    let mut field = Vec::new();
    let mut number = 0;
    let mut previous = None;
    let mut finish = |number: u8, field: &mut Vec<u8>| {
        let value = match field.as_slice() {
            [] => None,
            [9] | [9, 9] => previous.clone(),
            raw if charset == 0x80 => Some(
                encoding_rs::SHIFT_JIS
                    .decode_without_bom_handling(raw)
                    .0
                    .into_owned(),
            ),
            // ASCII は ISO-8859-1 の部分集合。0x80..=0x9F もそのまま対応させる。
            raw => Some(raw.iter().copied().map(char::from).collect()),
        };
        if let Some(value) = &value {
            text.set(kind, number, value.clone());
        }
        previous = value;
        field.clear();
    };

    for pack in packs.iter().filter(|p| p[0] == kind) {
        let start = pack[1] & 0x7f;
        if number != start {
            if !field.is_empty() {
                finish(number, &mut field);
            }
            number = start;
        }
        // DBCC フラグのある盤では区切りも 2 バイト。文字がパックを
        // またぐことがあるため、文字列が完結するまでデコードしない。
        let double = pack[3] & 0x80 != 0;
        let mut payload = pack[4..16].iter().copied().peekable();
        while let Some(byte) = payload.next() {
            if number > 99 {
                break;
            }
            if byte != 0 {
                field.push(byte);
                continue;
            }
            if double {
                payload.next_if_eq(&0);
            }
            finish(number, &mut field);
            number += 1;
        }
    }
    // パック末尾まで文字が詰まり、最後の NUL が省略された場合。
    if !field.is_empty() {
        finish(number, &mut field);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn pack(kind: u8, track: u8, seq: u8, flags: u8, data: &[u8]) -> Pack {
        assert!(data.len() <= 12);
        let mut p = [0; 18];
        p[..4].copy_from_slice(&[kind, track, seq, flags]);
        p[4..4 + data.len()].copy_from_slice(data);
        p[16..].copy_from_slice(&[0xde, 0xad]);
        p
    }

    fn disc(packs: &[Pack]) -> Vec<u8> {
        let mut bytes = ((2 + packs.len() * 18) as u16).to_be_bytes().to_vec();
        bytes.extend([0, 0]);
        bytes.extend(packs.as_flattened());
        bytes
    }

    #[test]
    fn ascii_continuation_multiple_tracks_and_ignored_crc() {
        let mut bytes = disc(&[
            pack(TITLE, 0, 0, 0, b"Album\0Long t"),
            pack(TITLE, 1, 1, 6, b"itle\0B\0C\0"),
            pack(PERFORMER, 0, 2, 0, b"Band\0A\0\t\0Z\0"),
            pack(SIZE_INFO, 0, 3, 0, &[1, 1, 3]),
        ]);
        let text = parse_cd_text(&bytes).unwrap().unwrap();
        assert_eq!(text.album.as_deref(), Some("Album"));
        assert_eq!(text.album_artist.as_deref(), Some("Band"));
        assert_eq!(text.tracks.len(), 3);
        for (track, (title, artist)) in
            text.tracks
                .iter()
                .zip([("Long title", "A"), ("B", "A"), ("C", "Z")])
        {
            assert_eq!(track.title.as_deref(), Some(title));
            assert_eq!(track.artist.as_deref(), Some(artist));
        }
        bytes[20..22].fill(0);
        assert_eq!(parse_cd_text(&bytes).unwrap(), Some(text));
    }

    #[test]
    fn shift_jis_across_packs_and_double_nul() {
        let (encoded, _, _) = encoding_rs::SHIFT_JIS.encode("01234567890春\0夏\0冬\0");
        let (artist, _, _) = encoding_rs::SHIFT_JIS.encode("東京\0\0山田\0\0");
        let bytes = disc(&[
            pack(TITLE, 0, 0, 0, &encoded[..12]),
            pack(TITLE, 0, 1, 11, &encoded[12..]),
            pack(PERFORMER, 0, 2, 0x80, &artist),
            pack(SIZE_INFO, 0, 3, 0, &[0x80, 1, 2]),
            pack(SIZE_INFO, 1, 4, 0, &[0]),
            pack(TITLE, 0, 0, 0x10, b"Other\0"),
        ]);
        let text = parse_cd_text(&bytes).unwrap().unwrap();
        assert_eq!(text.album.as_deref(), Some("01234567890春"));
        assert_eq!(text.album_artist.as_deref(), Some("東京"));
        assert_eq!(text.tracks.len(), 2);
        assert_eq!(text.tracks[0].artist.as_deref(), Some("山田"));
        assert_eq!(text.tracks[0].title.as_deref(), Some("夏"));
        assert_eq!(text.tracks[1].title.as_deref(), Some("冬"));
    }

    #[test]
    fn latin1_and_missing_tracks() {
        let bytes = pack(TITLE, 3, 0, 0, b"Caf\xe9\0");
        let text = parse_cd_text(&bytes).unwrap().unwrap();
        assert_eq!(text.tracks[0], CdTextTrack::default());
        assert_eq!(text.tracks[2].title.as_deref(), Some("Café"));
    }

    #[test]
    fn uses_first_supported_block_and_keeps_full_last_pack() {
        let bytes = disc(&[
            pack(TITLE, 0, 0, 0, b"ignored"),
            pack(SIZE_INFO, 0, 1, 0, &[0x82]),
            pack(TITLE, 0, 0, 0x10, b"abcdefghijkl"),
            pack(SIZE_INFO, 0, 1, 0x10, &[1]),
        ]);
        let text = parse_cd_text(&bytes).unwrap().unwrap();
        assert_eq!(text.album.as_deref(), Some("abcdefghijkl"));
    }

    #[test]
    fn empty_and_truncated_responses() {
        assert_eq!(parse_cd_text(&disc(&[])).unwrap(), None);
        assert_eq!(
            parse_cd_text(&disc(&[pack(SIZE_INFO, 0, 0, 0, &[1])])).unwrap(),
            None
        );
        assert!(parse_cd_text(&[0, 3, 0, 0, 0]).is_err());
        let bytes = disc(&[pack(TITLE, 0, 0, 0, b"album")]);
        for n in 1..bytes.len() {
            assert!(parse_cd_text(&bytes[..n]).is_err());
        }
    }
}
