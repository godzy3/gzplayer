//! 1,024 点 FFT、対数帯域への集約、表示値の減衰。

use std::f32::consts::TAU;

use gz_audio::SPECTRUM_SAMPLES as N;

pub const BANDS: usize = 16;
const MIN_HZ: f32 = 60.0;
const MAX_HZ: f32 = 14_000.0;

pub struct Fft {
    window: [f32; N],
    twiddle: [(f32, f32); N / 2],
    edges: [f32; BANDS + 1],
}

impl Default for Fft {
    fn default() -> Self {
        Self {
            window: std::array::from_fn(|i| 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos()),
            twiddle: std::array::from_fn(|i| {
                let (sin, cos) = (-TAU * i as f32 / N as f32).sin_cos();
                (cos, sin)
            }),
            edges: std::array::from_fn(|i| {
                MIN_HZ * (MAX_HZ / MIN_HZ).powf(i as f32 / BANDS as f32)
            }),
        }
    }
}

impl Fft {
    pub fn levels(&self, samples: &[f32; N], sample_rate: u32) -> [f32; BANDS] {
        let mean = samples
            .iter()
            .copied()
            .filter(|sample| sample.is_finite())
            .sum::<f32>()
            / N as f32;
        let mut bins = [(0.0, 0.0); N];
        for (i, (&sample, &weight)) in samples.iter().zip(&self.window).enumerate() {
            let reversed = i.reverse_bits() >> (usize::BITS - N.ilog2());
            bins[reversed].0 = if sample.is_finite() {
                (sample - mean) * weight
            } else {
                0.0
            };
        }
        // 入力をビット反転順に置いたので、短いバタフライから順に合成できる。
        for stage in 1..=N.ilog2() {
            let span = 1 << stage;
            let half = span / 2;
            for chunk in bins.chunks_exact_mut(span) {
                let (left, right) = chunk.split_at_mut(half);
                for (i, (a, b)) in left.iter_mut().zip(right).enumerate() {
                    let (cos, sin) = self.twiddle[i * N / span];
                    let real = b.0 * cos - b.1 * sin;
                    let imag = b.0 * sin + b.1 * cos;
                    *b = (a.0 - real, a.1 - imag);
                    *a = (a.0 + real, a.1 + imag);
                }
            }
        }

        let bin_hz = sample_rate as f32 / N as f32;
        if bin_hz == 0.0 {
            return [0.0; BANDS];
        }
        std::array::from_fn(|band| {
            // 帯域の端とビンの中心が一致しなくても、重なるビンは含める。
            let first = ((self.edges[band] / bin_hz + 0.5) as usize).clamp(1, N / 2 + 1);
            let last = ((self.edges[band + 1] / bin_hz + 0.5) as usize).min(N / 2);
            let power = (first..=last)
                .map(|i| {
                    let (re, im) = bins[i];
                    re * re + im * im
                })
                .fold(0.0_f32, f32::max);
            // 片側スペクトルと Hann 窓の係数を補い、振幅 1 の正弦波を 0 dB にする。
            let scale = 4.0 / N as f32;
            let db = 10.0 * (power * scale * scale).log10();
            ((db + 60.0) / 60.0).clamp(0.0, 1.0)
        })
    }
}

#[derive(Default)]
pub struct Bars {
    pub heights: [f32; BANDS],
    pub peaks: [f32; BANDS],
}

impl Bars {
    pub fn update(&mut self, targets: [f32; BANDS], dt: f32) {
        for ((height, peak), target) in self.heights.iter_mut().zip(&mut self.peaks).zip(targets) {
            *height = (target.min(*height + 18.0 * dt)).max(*height - 2.0 * dt);
            *peak = height.max(*peak - dt);
        }
    }

    pub fn moving(&self) -> bool {
        self.peaks.iter().any(|&peak| peak > 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(bin: usize, amplitude: f32) -> [f32; N] {
        std::array::from_fn(|i| amplitude * (TAU * (bin * i) as f32 / N as f32).sin())
    }

    #[test]
    fn silence_dc_and_out_of_range_tones_are_dark() {
        let fft = Fft::default();
        assert_eq!(fft.levels(&[0.0; N], 48_000), [0.0; BANDS]);
        assert_eq!(fft.levels(&[0.5; N], 48_000), [0.0; BANDS]);
        assert_eq!(fft.levels(&tone(400, 1.0), 48_000), [0.0; BANDS]);
    }

    #[test]
    fn tone_level_is_mapped_in_decibels_to_the_logarithmic_band() {
        let fft = Fft::default();
        // 24 番目のビンは 1,125 Hz。振幅 0.1 は -20 dB。
        for (amplitude, expected) in [(1.0, 1.0), (0.1, 2.0 / 3.0), (0.001, 0.0)] {
            let levels = fft.levels(&tone(24, amplitude), 48_000);
            assert!((levels[8] - expected).abs() < 0.001);
            assert!(levels[0] < 0.001 && levels[15] < 0.001);
        }
    }

    #[test]
    fn bars_rise_quickly_and_peaks_fall_after_the_bars() {
        let mut bars = Bars::default();
        bars.update([1.0; BANDS], 1.0 / 30.0);
        assert!(bars.heights[0] > 0.5);
        bars.update([1.0; BANDS], 1.0 / 30.0);
        assert_eq!(bars.heights[0], 1.0);
        bars.update([0.0; BANDS], 0.5);
        assert_eq!(bars.heights[0], 0.0);
        assert_eq!(bars.peaks[0], 0.5);
        bars.update([0.0; BANDS], 0.5);
        assert!(!bars.moving());
    }
}
