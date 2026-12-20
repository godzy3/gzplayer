use std::{
    collections::VecDeque,
    io,
    ops::Range,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};

use crate::{CdError, Toc, drive};

pub(crate) const SECTOR_BYTES: usize = 2352;
const SAMPLES_PER_SECTOR: u64 = (SECTOR_BYTES / 2) as u64;
const SECTORS_PER_SECOND: u32 = 75;
const BATCH_SECTORS: u32 = 25;
const CAPACITY: usize = 12; // 25 セクタ × 12 回 = 4 秒
const ATTEMPTS: usize = 4;
const WAIT: Duration = Duration::from_millis(2);
const RATE: SampleRate = SampleRate::new(44_100).unwrap();
const CHANNELS: ChannelCount = ChannelCount::new(2).unwrap();

/// 1 回のオープンからの累計。音源を再生エンジンに渡した後も参照できる。
#[derive(Clone, Default)]
pub struct ReadStats(Arc<Counters>);

#[derive(Default)]
struct Counters {
    errors: AtomicU64,
    silent_sectors: AtomicU64,
    underruns: AtomicU64,
}

impl ReadStats {
    /// 短い読み出しを含む失敗回数。再試行して成功した場合も数える。
    pub fn read_errors(&self) -> u64 {
        self.0.errors.load(Ordering::Relaxed)
    }

    /// 再試行しても読めず無音に置き換えたセクタ数。
    pub fn silent_sectors(&self) -> u64 {
        self.0.silent_sectors.load(Ordering::Relaxed)
    }

    /// 先読みが間に合わず、一時的に無音を挿入した回数。
    pub fn underruns(&self) -> u64 {
        self.0.underruns.load(Ordering::Relaxed)
    }
}

/// 1 曲分の 44.1 kHz ステレオ音源を開く。
pub fn open_track_source(
    drive: char,
    toc: &Toc,
    track_number: u8,
) -> Result<Box<dyn Source + Send>, CdError> {
    open_track_source_with_stats(drive, toc, track_number).map(|(source, _)| source)
}

/// 音源と、読み取りエラーを後から確認するためのハンドルを返す。
pub fn open_track_source_with_stats(
    drive: char,
    toc: &Toc,
    track_number: u8,
) -> Result<(Box<dyn Source + Send>, ReadStats), CdError> {
    let range = toc.audio_range(track_number)?;
    let file = drive::open(drive, true)?;
    let source = TrackSource::start(range, move |lba, bytes| {
        drive::read_audio(&file, lba, bytes)
    })?;
    let stats = source.stats.clone();
    Ok((Box::new(source), stats))
}

#[derive(Default)]
struct Ring {
    batches: VecDeque<Vec<u8>>,
    seek: Option<u32>,
    stopped: bool,
}

impl Ring {
    fn reset(&mut self, lba: u32) {
        self.batches.clear();
        self.seek = Some(lba);
    }

    fn interrupted(&self) -> bool {
        self.stopped || self.seek.is_some()
    }
}

#[derive(Default)]
struct Shared {
    ring: Mutex<Ring>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pop(&self, timeout: Duration) -> Option<Vec<u8>> {
        let (mut ring, _) = self
            .changed
            .wait_timeout_while(self.lock(), timeout, |r| r.batches.is_empty())
            .unwrap_or_else(PoisonError::into_inner);
        let batch = ring.batches.pop_front()?;
        self.changed.notify_one();
        Some(batch)
    }

    fn prefetch(
        &self,
        range: Range<u32>,
        stats: &ReadStats,
        mut read: impl FnMut(u32, &mut [u8]) -> io::Result<usize>,
    ) {
        let mut lba = range.start;
        loop {
            // 曲末でもシークに備えて待機する。I/O 中はロックを保持しない。
            let mut ring = self
                .changed
                .wait_while(self.lock(), |r| {
                    !r.interrupted() && (lba == range.end || r.batches.len() == CAPACITY)
                })
                .unwrap_or_else(PoisonError::into_inner);
            if ring.stopped {
                return;
            }
            if let Some(target) = ring.seek.take() {
                lba = target;
                if lba == range.end {
                    continue;
                }
            }
            drop(ring);

            let sectors = BATCH_SECTORS.min(range.end - lba);
            let mut bytes = vec![0; sectors as usize * SECTOR_BYTES];
            for attempt in 1..=ATTEMPTS {
                if read(lba, &mut bytes).is_ok_and(|n| n == bytes.len()) {
                    break;
                }
                stats.0.errors.fetch_add(1, Ordering::Relaxed);
                if self.lock().interrupted() {
                    break;
                }
                if attempt == ATTEMPTS {
                    bytes.fill(0);
                    stats
                        .0
                        .silent_sectors
                        .fetch_add(u64::from(sectors), Ordering::Relaxed);
                }
            }

            let mut ring = self.lock();
            // 読み出し中にシークされた場合は古い位置の結果を捨てる。
            if !ring.interrupted() {
                ring.batches.push_back(bytes);
                lba += sectors;
                self.changed.notify_one();
            }
        }
    }
}

struct TrackSource {
    shared: Arc<Shared>,
    stats: ReadStats,
    range: Range<u32>,
    position: u64,
    batch: Vec<u8>,
    offset: usize,
    silence_left: usize,
}

impl TrackSource {
    fn new(range: Range<u32>) -> Self {
        Self {
            shared: Arc::default(),
            stats: ReadStats::default(),
            range,
            position: 0,
            batch: Vec::new(),
            offset: 0,
            silence_left: 0,
        }
    }

    fn start(
        range: Range<u32>,
        read: impl FnMut(u32, &mut [u8]) -> io::Result<usize> + Send + 'static,
    ) -> io::Result<Self> {
        let source = Self::new(range.clone());
        let shared = source.shared.clone();
        let stats = source.stats.clone();
        thread::Builder::new()
            .name("gz-cd".into())
            .spawn(move || shared.prefetch(range, &stats, read))?;
        Ok(source)
    }

    fn samples(&self) -> u64 {
        u64::from(self.range.end - self.range.start) * SAMPLES_PER_SECTOR
    }
}

impl Drop for TrackSource {
    fn drop(&mut self) {
        // 再生スレッドでドライブの応答を待たない。実行中の同期 I/O が
        // 戻り次第、先読みスレッドは再試行せず終了して File を閉じる。
        self.shared.lock().stopped = true;
        self.shared.changed.notify_one();
    }
}

impl Iterator for TrackSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.position >= self.samples() {
            return None;
        }
        if self.silence_left > 0 {
            self.silence_left -= 1;
            return Some(0.0);
        }
        if self.offset >= self.batch.len() {
            let Some(batch) = self.shared.pop(WAIT) else {
                // スピンアップなどの待ち時間は曲頭を削らず 10 ms ずつ無音を
                // 挿入する。サンプルごとに待つと再生スレッドを塞いでしまう。
                self.stats.0.underruns.fetch_add(1, Ordering::Relaxed);
                self.silence_left = (RATE.get() / 100) as usize * 2 - 1;
                return Some(0.0);
            };
            self.batch = batch;
            // シーク時はセクタ内の指定フレームまで読み飛ばす。
            self.offset = (self.position % SAMPLES_PER_SECTOR) as usize * 2;
        }
        let i = self.offset;
        self.offset += 2;
        self.position += 1;
        Some(f32::from(i16::from_le_bytes([self.batch[i], self.batch[i + 1]])) / 32768.0)
    }
}

impl Source for TrackSource {
    fn channels(&self) -> ChannelCount {
        CHANNELS
    }
    fn sample_rate(&self) -> SampleRate {
        RATE
    }

    fn current_span_len(&self) -> Option<usize> {
        (self.position >= self.samples()).then_some(0)
    }

    fn total_duration(&self) -> Option<Duration> {
        let sectors = u64::from(self.range.end - self.range.start);
        Some(Duration::from_nanos(
            sectors * 1_000_000_000 / u64::from(SECTORS_PER_SECOND),
        ))
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        // 最も近いフレームに丸め、左右の読み出し順を維持する。
        let frames = (pos.as_nanos() * u128::from(RATE.get()) + 500_000_000) / 1_000_000_000;
        self.position =
            (frames * 2 + u128::from(self.position % 2)).min(u128::from(self.samples())) as u64;
        let lba = self.range.start + (self.position / SAMPLES_PER_SECTOR) as u32;
        self.batch.clear();
        self.offset = 0;
        self.silence_left = 0;
        self.shared.lock().reset(lba);
        self.shared.changed.notify_one();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const TIMEOUT: Duration = Duration::from_secs(5);

    // 実時間のスケジューリングに依存せず、必要な先読みが済んでから検証する。
    fn wait_for(source: &TrackSource, count: usize) {
        let (ring, _) = source
            .shared
            .changed
            .wait_timeout_while(source.shared.lock(), TIMEOUT, |r| r.batches.len() < count)
            .unwrap();
        assert!(ring.batches.len() >= count);
    }

    #[test]
    fn stereo_pcm_batch_boundary_and_end() {
        let mut source = TrackSource::new(50..52);
        assert_eq!(source.channels().get(), 2);
        assert_eq!(source.sample_rate().get(), 44100);
        assert_eq!(
            source.total_duration(),
            Some(Duration::from_nanos(26_666_666))
        );
        let mut first = vec![0; SECTOR_BYTES];
        first[..4].copy_from_slice(&[0, 0x80, 0xff, 0x7f]);
        first[SECTOR_BYTES - 2..].copy_from_slice(&[0, 0xc0]);
        let mut last = vec![0; SECTOR_BYTES];
        last[..2].copy_from_slice(&[0, 0x40]);
        source.shared.lock().batches.extend([first, last]);
        assert_eq!(source.next(), Some(-1.0));
        assert_eq!(source.next(), Some(32767.0 / 32768.0));
        assert_eq!(source.nth(SAMPLES_PER_SECTOR as usize - 3), Some(-0.5));
        assert_eq!(source.next(), Some(0.5));
        assert_eq!(source.by_ref().count(), SAMPLES_PER_SECTOR as usize - 1);
        assert_eq!(source.current_span_len(), Some(0));
        assert_eq!(source.next(), None);
    }

    #[test]
    fn underrun_inserts_one_pause_without_losing_music() {
        let mut source = TrackSource::new(0..1);
        assert_eq!(source.next(), Some(0.0));
        source
            .shared
            .lock()
            .batches
            .push_back(vec![0x40; SECTOR_BYTES]);
        assert!(source.by_ref().take(881).all(|s| s == 0.0));
        assert_eq!(source.stats.underruns(), 1);
        assert_eq!(source.stats.silent_sectors(), 0);
        assert_eq!(source.position, 0);
        assert_eq!(source.next(), Some(0x4040 as f32 / 32768.0));
    }

    #[test]
    fn seek_clears_current_and_queued_audio_and_preserves_channel() {
        let mut source = TrackSource::new(100..250);
        source
            .shared
            .lock()
            .batches
            .extend([vec![0; SECTOR_BYTES], vec![1; SECTOR_BYTES]]);
        assert_eq!(source.next(), Some(0.0));
        source.try_seek(Duration::from_millis(1010)).unwrap();
        let mut batch = vec![0; SECTOR_BYTES];
        // 1 秒 + 10 ms は 75 セクタ + 441 フレーム。次は右チャンネル。
        batch[441 * 4 + 2..441 * 4 + 4].copy_from_slice(&[0, 0x20]);
        {
            let mut ring = source.shared.lock();
            assert_eq!(ring.seek.take(), Some(175));
            assert!(ring.batches.is_empty());
            ring.batches.push_back(batch);
        }
        assert_eq!(source.next(), Some(0.25));
        source.try_seek(Duration::MAX).unwrap();
        assert_eq!(source.next(), None);
        assert_eq!(source.shared.lock().seek, Some(250));
        source.try_seek(Duration::ZERO).unwrap();
        assert_eq!(source.shared.lock().seek, Some(100));
        assert!(!source.is_exhausted());
    }

    #[test]
    fn seek_discards_in_flight_io_and_restarts_after_eof() {
        let (started, ready) = mpsc::channel();
        let (resume, pause) = mpsc::channel();
        let mut first = true;
        let mut source = TrackSource::start(10..86, move |lba, bytes| {
            if first {
                first = false;
                started.send(()).unwrap();
                pause.recv_timeout(TIMEOUT).unwrap();
            }
            bytes[..2].copy_from_slice(&(lba as i16).to_le_bytes());
            Ok(bytes.len())
        })
        .unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        source.try_seek(Duration::from_secs(1)).unwrap();
        resume.send(()).unwrap();
        wait_for(&source, 1);
        assert_eq!(source.next(), Some(85.0 / 32768.0));
        assert_eq!(source.by_ref().count(), SAMPLES_PER_SECTOR as usize - 1);
        source.try_seek(Duration::ZERO).unwrap();
        wait_for(&source, 1);
        assert_eq!(source.next(), Some(10.0 / 32768.0));
    }

    #[test]
    fn retries_short_reads_and_silences_only_failed_batch() {
        let (tx, rx) = mpsc::channel();
        let mut short = true;
        let mut source = TrackSource::start(7..33, move |lba, bytes| {
            tx.send((lba, bytes.len())).unwrap();
            bytes.fill(0x20);
            if lba == 7 {
                Err(io::Error::other("読み取り失敗"))
            } else if short {
                short = false;
                Ok(bytes.len() - 2)
            } else {
                Ok(bytes.len())
            }
        })
        .unwrap();
        wait_for(&source, 2);
        let stats = source.stats.clone();
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            [
                (7, 25 * SECTOR_BYTES),
                (7, 25 * SECTOR_BYTES),
                (7, 25 * SECTOR_BYTES),
                (7, 25 * SECTOR_BYTES),
                (32, SECTOR_BYTES),
                (32, SECTOR_BYTES),
            ]
        );
        assert!(
            source
                .by_ref()
                .take(25 * SAMPLES_PER_SECTOR as usize)
                .all(|s| s == 0.0)
        );
        assert_eq!(source.next(), Some(0x2020 as f32 / 32768.0));
        assert_eq!(source.count(), SAMPLES_PER_SECTOR as usize - 1);
        assert_eq!(stats.read_errors(), 5);
        assert_eq!(stats.silent_sectors(), 25);
        assert_eq!(stats.underruns(), 0);
    }

    #[test]
    fn full_ring_resumes_in_order_and_drop_releases_reader() {
        let (tx, rx) = mpsc::channel();
        let source = TrackSource::start(0..1000, move |lba, bytes| {
            tx.send(lba).unwrap();
            bytes[..4].copy_from_slice(&lba.to_le_bytes());
            Ok(bytes.len())
        })
        .unwrap();
        wait_for(&source, CAPACITY);
        for i in 0..CAPACITY {
            assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), i as u32 * 25);
        }
        for i in 0..CAPACITY + 2 {
            let bytes = source.shared.pop(TIMEOUT).unwrap();
            assert_eq!(bytes[..4], (i as u32 * 25).to_le_bytes());
            wait_for(&source, CAPACITY);
            assert_eq!(
                rx.recv_timeout(TIMEOUT).unwrap(),
                (i + CAPACITY) as u32 * 25
            );
        }
        drop(source);
        assert_eq!(
            rx.recv_timeout(TIMEOUT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
