// Copyright (C) 2026  fxr contributors. AGPL-3.0-or-later.

//! Real-time audio for fxr: a PipeWire virtual sink whose audio runs through
//! [`fxr_dsp::Engine`] and on to a real output device.

mod backend;
pub mod devices;
mod layout;

pub use backend::{Backend, Config, SPECTRUM_CAPACITY, Stats};
pub use layout::{ChannelLayout, Position, SINK_CHANNEL_COUNTS};
