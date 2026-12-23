// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Channel layouts of Tonelift's virtual sink. The engine wants channels in FxSound's order,
// FL FR FC LFE BL BR SL SR (quad: FL FR BL BR). The sink advertises PipeWire positions in
// that same order, picking the surround pair's names to match the output device (5.1
// devices use either rear-* or side-*), so PipeWire passes channels straight through
// instead of remixing them.

use pipewire::spa::sys as spa;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    FL,
    FR,
    FC,
    LFE,
    RL,
    RR,
    SL,
    SR,
}

impl Position {
    pub fn name(self) -> &'static str {
        match self {
            Position::FL => "FL",
            Position::FR => "FR",
            Position::FC => "FC",
            Position::LFE => "LFE",
            Position::RL => "RL",
            Position::RR => "RR",
            Position::SL => "SL",
            Position::SR => "SR",
        }
    }

    pub fn spa(self) -> u32 {
        match self {
            Position::FL => spa::SPA_AUDIO_CHANNEL_FL,
            Position::FR => spa::SPA_AUDIO_CHANNEL_FR,
            Position::FC => spa::SPA_AUDIO_CHANNEL_FC,
            Position::LFE => spa::SPA_AUDIO_CHANNEL_LFE,
            Position::RL => spa::SPA_AUDIO_CHANNEL_RL,
            Position::RR => spa::SPA_AUDIO_CHANNEL_RR,
            Position::SL => spa::SPA_AUDIO_CHANNEL_SL,
            Position::SR => spa::SPA_AUDIO_CHANNEL_SR,
        }
    }

    /// Short label for meters.
    pub fn label(self) -> &'static str {
        match self {
            Position::FL => "L",
            Position::FR => "R",
            Position::FC => "C",
            Position::LFE => "Sub",
            Position::RL => "RL",
            Position::RR => "RR",
            Position::SL => "SL",
            Position::SR => "SR",
        }
    }
}

/// Channels of the virtual sink, in the engine's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelLayout {
    positions: Vec<Position>,
}

/// Channel counts Tonelift's sink can take.
pub const SINK_CHANNEL_COUNTS: [usize; 4] = [2, 4, 6, 8];

impl ChannelLayout {
    pub fn stereo() -> Self {
        ChannelLayout { positions: vec![Position::FL, Position::FR] }
    }

    /// The layout for `channels` (2, 4, 6 or 8), naming the surround pair after the
    /// device's `channel_map` (pactl's form: "front-left,front-right,...").
    pub fn with_channels(channels: usize, channel_map: &str) -> Option<Self> {
        use Position::*;
        let has = |n: &str| channel_map.split(',').any(|c| c.trim() == n);
        // 5.1 and quad devices name their one surround pair either rear-* or side-*.
        let pair = if has("side-left") && !has("rear-left") { [SL, SR] } else { [RL, RR] };
        let positions = match channels {
            2 => vec![FL, FR],
            4 => vec![FL, FR, pair[0], pair[1]],
            6 => vec![FL, FR, FC, LFE, pair[0], pair[1]],
            8 => vec![FL, FR, FC, LFE, RL, RR, SL, SR],
            _ => return None,
        };
        Some(ChannelLayout { positions })
    }

    /// The largest layout the device can play without a downmix.
    pub fn for_device(channel_map: &str) -> Self {
        let names: Vec<&str> = channel_map.split(',').map(str::trim).collect();
        let has = |n: &str| names.contains(&n);
        let surround_pairs = [has("rear-left") && has("rear-right"), has("side-left") && has("side-right")]
            .iter()
            .filter(|b| **b)
            .count();
        let front = has("front-left") && has("front-right");
        let center_lfe = has("front-center") && has("lfe");
        let channels = if front && center_lfe && surround_pairs == 2 {
            8
        } else if front && center_lfe && surround_pairs >= 1 {
            6
        } else if front && surround_pairs >= 1 {
            4
        } else {
            2
        };
        Self::with_channels(channels, channel_map).unwrap_or_else(Self::stereo)
    }

    pub fn channels(&self) -> usize {
        self.positions.len()
    }

    pub fn positions(&self) -> &[Position] {
        &self.positions
    }

    /// For the audio.position property: "FL,FR,FC,LFE,RL,RR".
    pub fn property(&self) -> String {
        self.positions.iter().map(|p| p.name()).collect::<Vec<_>>().join(",")
    }

    /// "stereo", "quad", "5.1" or "7.1".
    pub fn name(&self) -> &'static str {
        match self.channels() {
            2 => "stereo",
            4 => "quad",
            6 => "5.1",
            8 => "7.1",
            _ => "custom",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_layouts() {
        let l = ChannelLayout::for_device("front-left,front-right");
        assert_eq!(l.name(), "stereo");
        let l = ChannelLayout::for_device("front-left,front-right,front-center,lfe,rear-left,rear-right");
        assert_eq!(l.property(), "FL,FR,FC,LFE,RL,RR");
        let l = ChannelLayout::for_device("front-left,front-right,front-center,lfe,side-left,side-right");
        assert_eq!(l.property(), "FL,FR,FC,LFE,SL,SR");
        let l = ChannelLayout::for_device(
            "front-left,front-right,front-center,lfe,rear-left,rear-right,side-left,side-right",
        );
        assert_eq!((l.name(), l.property().as_str()), ("7.1", "FL,FR,FC,LFE,RL,RR,SL,SR"));
        let l = ChannelLayout::for_device("front-left,front-right,rear-left,rear-right");
        assert_eq!(l.name(), "quad");
    }
}
