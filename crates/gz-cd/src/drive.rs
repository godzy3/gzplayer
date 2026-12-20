//! ドライブへの同期 I/O。ハンドルの寿命は File で管理する。

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};

use windows::Win32::{
    Devices::Cdrom::{
        CDDA, CDROM_READ_TOC_EX, CDROM_READ_TOC_EX_FORMAT_CDTEXT, CDROM_READ_TOC_EX_FORMAT_TOC,
        CDROM_TOC, IOCTL_CDROM_RAW_READ, IOCTL_CDROM_READ_TOC_EX, RAW_READ_INFO,
    },
    Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, HANDLE},
    Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives},
    System::{
        IO::DeviceIoControl, Ioctl::IOCTL_STORAGE_CHECK_VERIFY2, WindowsProgramming::DRIVE_CDROM,
    },
};
use windows::core::PCWSTR;

use crate::audio::SECTOR_BYTES;
use crate::{CdError, CdText, Toc, parse_cd_text, parse_toc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CdDrive {
    pub letter: char,
}

/// 光学ドライブをドライブ文字順に列挙する。空のドライブも含む。
pub fn list_drives() -> Vec<CdDrive> {
    // SAFETY: 引数なし。失敗時の 0 は空の一覧になる。
    let mask = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .filter(|&(_, letter)| {
            let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
            // SAFETY: 呼び出し中は終端 NUL 付きのルートパスが有効。
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_CDROM }
        })
        .map(|(_, letter)| CdDrive { letter })
        .collect()
}

pub(crate) fn open(drive: char, read: bool) -> Result<File, CdError> {
    if !drive.is_ascii_alphabetic() {
        return Err(CdError::InvalidDrive(drive));
    }
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0);
    if !read {
        options.access_mode(0);
    }
    Ok(options.open(format!(r"\\.\{}:", drive.to_ascii_uppercase()))?)
}

fn ioctl<T>(file: &File, code: u32, input: &T, output: &mut [u8]) -> io::Result<usize> {
    let mut returned = 0;
    let input_ptr = (size_of::<T>() != 0).then_some(std::ptr::from_ref(input).cast());
    let output_ptr = (!output.is_empty()).then_some(output.as_mut_ptr().cast());
    // SAFETY: 同期呼び出しが戻るまで File と両バッファを保持する。
    // 入力は初期化済みの CDROM_READ_TOC_EX、RAW_READ_INFO または入力なしの ()。
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            code,
            input_ptr,
            size_of::<T>() as u32,
            output_ptr,
            output.len() as u32,
            Some(&mut returned),
            None,
        )?;
    }
    let n = returned as usize;
    if n > output.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "応答がバッファ長を超えています",
        ));
    }
    Ok(n)
}

/// ディスクが挿入され、読み取り可能なら true。確認に失敗したときも false。
pub fn media_present(drive: char) -> bool {
    open(drive, false)
        .is_ok_and(|file| ioctl(&file, IOCTL_STORAGE_CHECK_VERIFY2, &(), &mut []).is_ok())
}

fn read_toc_ex(file: &File, format: u32, output: &mut [u8]) -> io::Result<usize> {
    // 下位 4 ビットが Format。MSF と SessionTrack は 0 で全トラックを要求する。
    let request = CDROM_READ_TOC_EX {
        _bitfield: format as u8,
        ..Default::default()
    };
    ioctl(file, IOCTL_CDROM_READ_TOC_EX, &request, output)
}

pub fn read_toc(drive: char) -> Result<Toc, CdError> {
    let mut bytes = [0; size_of::<CDROM_TOC>()];
    let n = read_toc_ex(
        &open(drive, true)?,
        CDROM_READ_TOC_EX_FORMAT_TOC,
        &mut bytes,
    )?;
    parse_toc(&bytes[..n])
}

/// CD-Text のない盤や、コマンド非対応のドライブでは None を返す。
pub fn read_cd_text(drive: char) -> Result<Option<CdText>, CdError> {
    // 8 ブロック、各ブロックのシーケンス番号は 0..=255。
    let mut bytes = vec![0; 4 + 8 * 256 * 18];
    match read_toc_ex(
        &open(drive, true)?,
        CDROM_READ_TOC_EX_FORMAT_CDTEXT,
        &mut bytes,
    ) {
        Ok(n) => parse_cd_text(&bytes[..n]),
        Err(e)
            if e.raw_os_error().is_some_and(|n| {
                [ERROR_INVALID_FUNCTION.0, ERROR_NOT_SUPPORTED.0].contains(&(n as u32))
            }) =>
        {
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

fn raw_request(lba: u32, sectors: u32) -> RAW_READ_INFO {
    // RAW_READ_INFO の DiskOffset は論理セクタ (2048 バイト) 単位で換算する。
    // CDDA の出力は同じセクタ数でも 1 セクタ 2352 バイト。
    RAW_READ_INFO {
        DiskOffset: i64::from(lba) * 2048,
        SectorCount: sectors,
        TrackMode: CDDA,
    }
}

pub(crate) fn read_audio(file: &File, lba: u32, output: &mut [u8]) -> io::Result<usize> {
    let request = raw_request(lba, (output.len() / SECTOR_BYTES) as u32);
    ioctl(file, IOCTL_CDROM_RAW_READ, &request, output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_offset_uses_logical_sector_size_and_wide_arithmetic() {
        let request = raw_request(2_100_000, 25);
        assert_eq!(request.DiskOffset, 4_300_800_000);
        assert_eq!(request.SectorCount, 25);
        assert_eq!(request.TrackMode, CDDA);
        assert_eq!(size_of::<RAW_READ_INFO>(), 16);
        assert_eq!(size_of::<CDROM_READ_TOC_EX>(), 4);
        assert_eq!(size_of::<CDROM_TOC>(), 804);
    }
}
