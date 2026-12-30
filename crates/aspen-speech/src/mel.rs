//! Samples to the log-mel spectrogram that the model was trained on: 128
//! bands, one frame for each 10 ms, each band scaled over the recording.

use rustfft::{num_complex::Complex, FftPlanner};

pub const BANDS: usize = 128;
const FFT: usize = 512;
const BINS: usize = FFT / 2 + 1;
const WINDOW: usize = 400;
pub const HOP: usize = 160;

pub struct Mel {
    /// For each band: its first bin, and the weights from there on.
    bands: Vec<(usize, Vec<f32>)>,
    window: Vec<f32>,
}

impl Mel {
    pub fn new() -> Self {
        // The Slaney scale: even steps to 1 kHz, then even ratios.
        const STEP: f64 = 200.0 / 3.0;
        let knee = 1000.0 / STEP;
        let ratio = 6.4f64.ln() / 27.0;
        let top = knee + (8000.0f64 / 1000.0).ln() / ratio;
        let hz = |m: f64| {
            if m < knee {
                m * STEP
            } else {
                1000.0 * (ratio * (m - knee)).exp()
            }
        };
        let edges: Vec<f64> = (0..BANDS + 2)
            .map(|i| hz(top * i as f64 / (BANDS + 1) as f64))
            .collect();
        let bands = edges
            .windows(3)
            .map(|e| {
                let weight = |k: usize| {
                    let f = k as f64 * 16_000.0 / FFT as f64;
                    let up = (f - e[0]) / (e[1] - e[0]);
                    let down = (e[2] - f) / (e[2] - e[1]);
                    (up.min(down).max(0.0) * 2.0 / (e[2] - e[0])) as f32
                };
                let w: Vec<f32> = (0..BINS).map(weight).collect();
                let from = w.iter().position(|v| *v > 0.0).unwrap_or(0);
                let to = w.iter().rposition(|v| *v > 0.0).map_or(from, |k| k + 1);
                (from, w[from..to].to_vec())
            })
            .collect();
        let window = (0..WINDOW)
            .map(|i| {
                let a = 2.0 * std::f64::consts::PI * i as f64 / (WINDOW - 1) as f64;
                (0.5 - 0.5 * a.cos()) as f32
            })
            .collect();
        Self { bands, window }
    }

    /// `(frames, numbers)`, frame after frame.
    pub fn run(&self, samples: &[f32]) -> (usize, Vec<f32>) {
        let samples = dithered(samples);
        let frames = samples.len() / HOP + 1;
        let fft = FftPlanner::new().plan_fft_forward(FFT);
        let mut buf = vec![Complex::default(); FFT];
        let mut out = vec![0.0f32; frames * BANDS];
        // Each sample less most of the one before: the high end counts more.
        let at = |i: isize| -> f32 {
            let s = |i: isize| usize::try_from(i).ok().and_then(|i| samples.get(i));
            match (s(i), s(i - 1)) {
                (Some(a), Some(b)) => a - 0.97 * b,
                (Some(a), None) => *a,
                _ => 0.0,
            }
        };
        for (f, row) in out.as_chunks_mut::<BANDS>().0.iter_mut().enumerate() {
            let from = (f * HOP) as isize - (WINDOW / 2) as isize;
            buf.fill(Complex::default());
            for (i, w) in self.window.iter().enumerate() {
                buf[(FFT - WINDOW) / 2 + i].re = at(from + i as isize) * w;
            }
            fft.process(&mut buf);
            for (v, (first, weights)) in row.iter_mut().zip(&self.bands) {
                let power = buf[*first..].iter().map(|c| c.norm_sqr());
                let sum: f32 = power.zip(weights).map(|(p, w)| p * w).sum();
                *v = (sum + 2f32.powi(-24)).ln();
            }
        }
        // The last frame is past the sound: it counts for nothing.
        let full = (samples.len() / HOP).clamp(1, frames);
        for b in 0..BANDS {
            let band = |f: usize| out[f * BANDS + b] as f64;
            let mean = (0..full).map(band).sum::<f64>() / full as f64;
            let var = (0..full).map(|f| (band(f) - mean).powi(2)).sum::<f64>();
            let std = (var / (full as f64 - 1.0).max(1.0)).sqrt() + 1e-5;
            for f in 0..frames {
                let v = &mut out[f * BANDS + b];
                *v = if f < full {
                    ((*v as f64 - mean) / std) as f32
                } else {
                    0.0
                };
            }
        }
        (frames, out)
    }
}

/// A trace of noise, far below hearing, so that digital silence isn't
/// exactly 0. The same for the same length.
fn dithered(samples: &[f32]) -> Vec<f32> {
    let mut seed = samples.len() as u64 ^ 0x9e37_79b9_7f4a_7c15;
    let mut uniform = || {
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u32 << 24) as f32
    };
    samples
        .iter()
        .map(|s| {
            let (a, b) = (1.0 - uniform(), uniform());
            s + 1e-5 * (-2.0 * a.ln()).sqrt() * (std::f32::consts::TAU * b).cos()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bands_are_the_ones_in_the_model_file() {
        let m = Mel::new();
        for (band, bin, want) in [
            (0, 1, 0.028_320_31),
            (10, 8, 0.029_541_02),
            (64, 55, 0.018_798_83),
            (127, 250, 0.005_218_51),
        ] {
            let (from, w) = &m.bands[band];
            assert!((w[bin - from] - want).abs() < 2e-4, "{band} {bin}");
        }
    }

    #[test]
    fn a_second_is_a_hundred_frames_and_one_past_the_end() {
        let s: Vec<f32> = (0..16_000).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
        let (n, v) = Mel::new().run(&s);
        assert_eq!((n, v.len()), (101, 101 * BANDS));
        assert!(v[100 * BANDS..].iter().all(|v| *v == 0.0));
        let mean = (0..100).map(|f| v[f * BANDS + 5]).sum::<f32>() / 100.0;
        assert!(mean.abs() < 1e-3);
    }
}
