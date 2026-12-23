// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Spectrum of Tonelift's output: a windowed FFT of the latest samples, grouped into
// log-spaced bands, with fast attack and slow release so the bars move smoothly.
//
// The daemon keeps the latest samples in a `History`; each client connection has its own
// `Analyzer`, so the smoothing follows what that client has seen.

use std::sync::Arc;

use rustfft::{Fft, FftPlanner, num_complex::Complex};

/// Samples per analysis.
pub const SIZE: usize = 4096;
const MIN_HZ: f32 = 30.0;
const MAX_HZ: f32 = 18000.0;
const FLOOR_DB: f32 = -72.0;
const RELEASE: f32 = 0.82;

pub struct Analyzer {
    rate: f32,
    history: Vec<f32>,
    write: usize,
    window: Vec<f32>,
    fft: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    magnitudes: Vec<f32>,
    levels: Vec<f32>,
}

impl Analyzer {
    pub fn new(rate: f32) -> Self {
        let window = (0..SIZE)
            .map(|i| {
                let x = std::f32::consts::TAU * i as f32 / (SIZE - 1) as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect();
        Analyzer {
            rate,
            history: vec![0.0; SIZE],
            write: 0,
            window,
            fft: FftPlanner::new().plan_fft_forward(SIZE),
            scratch: vec![Complex::default(); SIZE],
            magnitudes: vec![0.0; SIZE / 2],
            levels: Vec::new(),
        }
    }

    /// Replaces the samples analysed with `samples` (oldest first; the last SIZE count).
    pub fn load(&mut self, samples: &[f32]) {
        let tail = &samples[samples.len().saturating_sub(SIZE)..];
        self.history.fill(0.0);
        self.history[SIZE - tail.len()..].copy_from_slice(tail);
        self.write = 0;
    }

    pub fn push(&mut self, sample: f32) {
        self.history[self.write] = sample;
        self.write = (self.write + 1) % SIZE;
    }

    /// Recomputes and returns `n` band levels in 0..1.
    pub fn bands(&mut self, n: usize) -> &[f32] {
        if self.levels.len() != n {
            self.levels = vec![0.0; n];
        }
        if n == 0 {
            return &self.levels;
        }
        for i in 0..SIZE {
            let s = self.history[(self.write + i) % SIZE];
            self.scratch[i] = Complex::new(s * self.window[i], 0.0);
        }
        self.fft.process(&mut self.scratch);
        // A full-scale sine reads 0 dB: Hann window gain is 1/2, one-sided spectrum x2.
        let norm = 4.0 / SIZE as f32;
        for (m, c) in self.magnitudes.iter_mut().zip(&self.scratch) {
            *m = c.norm() * norm;
        }

        let bin_hz = self.rate / SIZE as f32;
        let ratio = (MAX_HZ / MIN_HZ).powf(1.0 / n as f32);
        for (b, level) in self.levels.iter_mut().enumerate() {
            let lo = MIN_HZ * ratio.powi(b as i32);
            let hi = lo * ratio;
            let (a, z) = ((lo / bin_hz) as usize, ((hi / bin_hz).ceil() as usize).max((lo / bin_hz) as usize + 1));
            let peak = self.magnitudes[a.min(SIZE / 2 - 1)..z.min(SIZE / 2)].iter().copied().fold(0.0f32, f32::max);
            let db = 20.0 * peak.max(1e-9).log10();
            let target = ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0);
            *level = if target > *level { target } else { *level * RELEASE + target * (1.0 - RELEASE) };
        }
        &self.levels
    }
}

/// The latest SIZE samples of Tonelift's output.
pub struct History {
    buf: Vec<f32>,
    write: usize,
}

impl Default for History {
    fn default() -> Self {
        History { buf: vec![0.0; SIZE], write: 0 }
    }
}

impl History {
    pub fn push(&mut self, sample: f32) {
        self.buf[self.write] = sample;
        self.write = (self.write + 1) % SIZE;
    }

    /// Forgets everything (silence), e.g. while the sink is rebuilt.
    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// The samples, oldest first.
    pub fn ordered(&self) -> Vec<f32> {
        let mut v = Vec::with_capacity(SIZE);
        v.extend_from_slice(&self.buf[self.write..]);
        v.extend_from_slice(&self.buf[..self.write]);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lights_its_band() {
        let mut h = History::default();
        for i in 0..SIZE * 2 {
            h.push((i as f32 * std::f32::consts::TAU * 1000.0 / 48000.0).sin());
        }
        let mut a = Analyzer::new(48000.0);
        a.load(&h.ordered());
        let levels = a.bands(20).to_vec();
        let loudest = levels.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        // 1 kHz sits in band 10 of 20 log bands from 30 Hz to 18 kHz.
        assert_eq!(loudest, ((1000f32 / 30.0).ln() / (18000f32 / 30.0).ln() * 20.0) as usize);
        assert!(levels[loudest] > 0.9);
    }
}
