// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// A running Tonelift: the audio backend plus the system-default routing FxSound does.
// Power on makes Tonelift's virtual sink the default output, so every app plays through it.
// Power off makes the real device the default again: a perfect bypass.
//
// The sink takes the output device's channel layout (stereo, quad, 5.1 or 7.1) unless a
// channel count is forced. Switching to a device with another layout rebuilds the sink.

use anyhow::{Context, Result, bail};
use tonelift_audio::{Backend, ChannelLayout, Config, SINK_CHANNEL_COUNTS, devices};
use tonelift_dsp::Settings;

pub struct Session {
    /// Always Some, except briefly while the sink is rebuilt.
    backend: Option<Backend>,
    /// Real device Tonelift plays to.
    output: String,
    layout: ChannelLayout,
    /// Forced channel count; None follows the device.
    forced_channels: Option<usize>,
    settings: Settings,
    /// Whether Tonelift manages the system default output (off for tests).
    route: bool,
    routed: bool,
}

/// The sink layout for a device, or for a forced channel count.
pub fn layout_for(sink: &str, forced_channels: Option<usize>) -> Result<ChannelLayout> {
    let map = devices::list_sinks()?
        .into_iter()
        .find(|s| s.name == sink)
        .map(|s| s.channel_map)
        .unwrap_or_else(|| "front-left,front-right".into());
    layout_for_map(&map, forced_channels)
}

pub fn layout_for_map(channel_map: &str, forced_channels: Option<usize>) -> Result<ChannelLayout> {
    match forced_channels {
        None => Ok(ChannelLayout::for_device(channel_map)),
        Some(n) => ChannelLayout::with_channels(n, channel_map)
            .with_context(|| format!("channels must be one of {SINK_CHANNEL_COUNTS:?}")),
    }
}

impl Session {
    /// Starts the pipeline. With `route`, Tonelift manages the system default output, and
    /// `through_tonelift` says whether audio starts out going through it (power on).
    pub fn start(
        output: String,
        forced_channels: Option<usize>,
        settings: Settings,
        route: bool,
        through_tonelift: bool,
    ) -> Result<Self> {
        if let Some(n) = forced_channels
            && !SINK_CHANNEL_COUNTS.contains(&n)
        {
            bail!("channels must be one of {SINK_CHANNEL_COUNTS:?}");
        }
        let layout = layout_for(&output, forced_channels)?;
        wait_for_no_sink()?;
        // Read before our sink appears: WirePlumber re-selects its remembered default.
        let stale_default = route && devices::configured_default_sink().as_deref() == Some(devices::sink_name());
        let backend = Backend::start(Config::new(output.clone(), layout.clone()), settings.clone())?;
        devices::reset_volumes()?;
        let mut s = Session { backend: Some(backend), output, layout, forced_channels, settings, route, routed: false };
        if through_tonelift {
            s.set_routing(true)?;
        } else if stale_default {
            // Tonelift was the default when it last went away without handing it back (a crash).
            // Power is off, so audio must not go through Tonelift: hand the default to the device.
            devices::set_default_sink(&s.output)?;
        }
        Ok(s)
    }

    /// The pipeline died (PipeWire went away); the reason, if so.
    pub fn lost(&self) -> Option<String> {
        let b = self.backend.as_ref()?;
        b.is_lost().then(|| b.stats().error().unwrap_or_else(|| "the audio thread stopped".into()))
    }

    pub fn backend(&self) -> &Backend {
        self.backend.as_ref().expect("backend is running")
    }

    pub fn output(&self) -> &str {
        &self.output
    }

    pub fn layout(&self) -> &ChannelLayout {
        &self.layout
    }

    pub fn forced_channels(&self) -> Option<usize> {
        self.forced_channels
    }

    pub fn route(&self) -> bool {
        self.route
    }

    /// Hands over the processed-audio stream for a spectrum display (once per sink).
    pub fn take_spectrum(&mut self) -> Option<rtrb::Consumer<f32>> {
        self.backend.as_mut()?.take_spectrum()
    }

    pub fn set_settings(&mut self, settings: Settings) {
        if let Some(b) = &self.backend {
            b.set_settings(settings.clone());
        }
        self.settings = settings;
    }

    /// Points system audio at Tonelift (true) or straight at the real device (false).
    pub fn set_routing(&mut self, through_tonelift: bool) -> Result<()> {
        if !self.route {
            return Ok(());
        }
        let target = if through_tonelift { devices::sink_name() } else { self.output.as_str() };
        devices::set_default_sink(target)?;
        self.routed = through_tonelift;
        Ok(())
    }

    /// Plays Tonelift's output on another device. Returns true if the sink was rebuilt for a
    /// different channel layout (the spectrum stream must then be taken again).
    ///
    /// `user_choice`: the user picked this device. With power off, the device then also
    /// becomes the system default (Tonelift's power-off means "straight to the chosen device").
    /// Tonelift following devices on its own (one unplugged, one appearing late) passes false,
    /// and then never touches the system default while power is off.
    pub fn set_output(&mut self, sink: &str, user_choice: bool) -> Result<bool> {
        let layout = layout_for(sink, self.forced_channels)?;
        if layout == self.layout {
            devices::move_output_stream(sink)?;
            self.output = sink.to_string();
            if self.route && !self.routed && user_choice {
                devices::set_default_sink(sink)?;
            }
            return Ok(false);
        }
        self.rebuild(sink, layout, user_choice)?;
        Ok(true)
    }

    /// The session manager moved Tonelift's output stream to `sink` (its device went away, or
    /// came back): take that as Tonelift's output. The stream is already there; the sink is
    /// only rebuilt if the new device needs another channel layout. Never touches the
    /// system default. Returns true if the sink was rebuilt.
    pub fn adopt_output(&mut self, sink: &str) -> Result<bool> {
        let layout = layout_for(sink, self.forced_channels)?;
        if layout == self.layout {
            self.output = sink.to_string();
            return Ok(false);
        }
        self.rebuild(sink, layout, false)?;
        Ok(true)
    }

    /// Forces a channel count (None follows the device). Returns true if the sink was
    /// rebuilt.
    pub fn set_channels(&mut self, forced: Option<usize>) -> Result<bool> {
        let layout = layout_for(&self.output, forced)?;
        self.forced_channels = forced;
        if layout == self.layout {
            return Ok(false);
        }
        let output = self.output.clone();
        self.rebuild(&output, layout, false)?;
        Ok(true)
    }

    fn rebuild(&mut self, sink: &str, layout: ChannelLayout, user_choice: bool) -> Result<()> {
        // While routed, hand audio to the device during the rebuild, then route back.
        // Not routed (power off), the default is left alone unless the user chose the device.
        let was_routed = self.routed;
        if self.route && (was_routed || user_choice) {
            devices::set_default_sink(sink)?;
            self.routed = false;
        }
        // Only one Tonelift sink may exist: stop the old one before starting the new one.
        drop(self.backend.take());
        let config = Config::new(sink.to_string(), layout.clone());
        self.output = sink.to_string();
        match Backend::start(config, self.settings.clone()) {
            Ok(b) => self.backend = Some(b),
            Err(e) => {
                // Bring the old layout back so the daemon keeps a working sink.
                let old = Config::new(sink.to_string(), self.layout.clone());
                self.backend = Some(Backend::start(old, self.settings.clone()).context("cannot restore the sink")?);
                devices::reset_volumes()?;
                if was_routed {
                    self.set_routing(true)?;
                }
                return Err(e);
            }
        }
        devices::reset_volumes()?;
        self.layout = layout;
        if was_routed {
            self.set_routing(true)?;
        }
        Ok(())
    }
}

/// Refuses to start a second Tonelift on the same PipeWire. The daemon's lock file already
/// prevents two daemons on one socket; this also covers two daemons whose clients see
/// different sockets (say, one started without XDG_RUNTIME_DIR). A sink left by a Tonelift
/// that just exited disappears within moments, so that is waited for.
fn wait_for_no_sink() -> Result<()> {
    let name = devices::sink_name();
    for _ in 0..40 {
        if !devices::sink_exists(name)? {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    bail!("another Tonelift is already running on this PipeWire ({name} exists); `tlift status` or `pactl list short sinks` shows it")
}

impl Drop for Session {
    fn drop(&mut self) {
        // Hand system audio back to the real device before the virtual sink disappears.
        if self.routed {
            let _ = devices::set_default_sink(&self.output);
        }
    }
}
