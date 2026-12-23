// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.

//! Real-time audio for Tonelift: a PipeWire virtual sink whose audio runs through
//! [`tonelift_dsp::Engine`] and on to a real output device.

mod backend;
pub mod devices;
mod layout;

pub use backend::{Backend, Config, SPECTRUM_CAPACITY, Stats};
pub use layout::{ChannelLayout, Position, SINK_CHANNEL_COUNTS};
