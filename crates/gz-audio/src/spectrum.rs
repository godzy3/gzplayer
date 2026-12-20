//! 現在曲の音量調整前のサンプルを表示側へ渡す。

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::*};

use crate::ItemId;

pub const SPECTRUM_SAMPLES: usize = 1024;
const CAPACITY: usize = 2048;

#[derive(Default)]
pub(crate) struct Capture {
    ring: Arc<Ring>,
    written: u64,
}

impl Capture {
    pub(crate) fn reader(&self) -> Arc<Ring> {
        Arc::clone(&self.ring)
    }

    pub(crate) fn reset(&self, id: ItemId, rate: u32) {
        // 世代が奇数の間は、曲 ID と範囲を読み取らせない。
        self.ring.generation.fetch_add(1, SeqCst);
        self.ring.id.store(id, SeqCst);
        self.ring.rate.store(rate, SeqCst);
        self.ring.start.store(self.written, SeqCst);
        self.ring.generation.fetch_add(1, SeqCst);
    }

    pub(crate) fn push(&mut self, sample: f32) {
        // 周回して上書きされたスロットを区別できるよう、連番も同じ値に入れる。
        let slot = ((self.written as u32 as u64) << 32) | u64::from(sample.to_bits());
        self.ring.slots[self.written as usize % CAPACITY].store(slot, Relaxed);
        self.written += 1;
        self.ring.end.store(self.written, Release);
    }
}

pub(crate) struct Ring {
    slots: [AtomicU64; CAPACITY],
    generation: AtomicU64,
    id: AtomicU64,
    rate: AtomicU32,
    start: AtomicU64,
    end: AtomicU64,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            generation: AtomicU64::new(0),
            id: AtomicU64::new(0),
            rate: AtomicU32::new(0),
            start: AtomicU64::new(0),
            end: AtomicU64::new(0),
        }
    }
}

impl Ring {
    pub(crate) fn read(&self, id: ItemId, samples: &mut [f32; SPECTRUM_SAMPLES]) -> Option<u32> {
        let generation = self.generation.load(SeqCst);
        if !generation.is_multiple_of(2) || self.id.load(SeqCst) != id {
            return None;
        }
        let rate = self.rate.load(SeqCst);
        let start = self.start.load(SeqCst);
        let end = self.end.load(Acquire);
        let first = end.checked_sub(SPECTRUM_SAMPLES as u64)?;
        if rate == 0 || first < start {
            return None;
        }
        for (sample, position) in samples.iter_mut().zip(first..end) {
            let slot = self.slots[position as usize % CAPACITY].load(Relaxed);
            if (slot >> 32) as u32 != position as u32 {
                return None;
            }
            *sample = f32::from_bits(slot as u32);
        }
        (self.generation.load(SeqCst) == generation).then_some(rate)
    }
}
