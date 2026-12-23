// tonelift-dsp: Rust port of the FxSound DSP engine.
// Copyright (C) 2025  FxSound LLC (original C engine and JavaScript port)
// Copyright (C) 2026  Tonelift contributors (Rust port)
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.

//! Port of FxSound's DSP engine, translated from the bit-exact JavaScript port in
//! `web/dsp-tutorial/js/dsp/` of <https://github.com/fxsound2/fxsound-app>.
//!
//! The engine computes in 32-bit float. Where the JavaScript wraps an operation in
//! `Math.fround`, this port uses `f32` arithmetic; where it leaves intermediates in
//! double precision, this port uses `f64` and rounds once at the same point.
//!
//! The chain, per buffer (interleaved stereo):
//!
//! ```text
//! EQ stage: 5-31 bands -> master gain x balance -> normalization -> volume leveling
//! Effects:  clarity -> ambience -> surround -> bass boost -> dynamic boost (always on)
//! ```
//!
//! Mono, stereo, quad, 5.1 and 7.1 at 16-192 kHz are processed as the engine does: the
//! EQ stage on every channel, then the effects chain per channel group, at half or a
//! quarter of the rate above 48 kHz.

// The engine's constants (PI = 6.283185307 / 2, delay lengths such as 6.28 ms, ...) are
// copied verbatim from FxSound. Swapping in std's constants would break bit-exactness.
#![allow(clippy::approx_constant, clippy::excessive_precision)]

mod aural;
mod controls;
mod engine;
mod eq;
mod lex;
mod maximizer;
mod play;
pub mod preset;
mod wide;

pub use controls::{EffectParams, slider_to_midi};
pub use engine::{Engine, MAX_BUFFER_FRAMES, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE, Meters, Settings};
pub use eq::{BAND_COUNTS, BANDS_10, Layout, MAX_BANDS, MAX_CHANNELS, clamp_band_freq, layout};

/// Buffer size the reference tests use (10 ms at 44.1 kHz).
pub const REFERENCE_BUFFER_FRAMES: usize = 441;
