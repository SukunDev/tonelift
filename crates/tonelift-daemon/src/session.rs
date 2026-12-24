// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// A running Tonelift: the audio backend, and how system audio reaches it.
//
// With routing (the normal case) Tonelift is a WirePlumber *smart filter*: the session
// manager puts it between the apps and the default output device. The device stays the
// system default, so volume keys and sliders keep controlling the device itself, and
// Tonelift's output follows the default device wherever it goes. Power on and off enable
// and disable the filter through WirePlumber's "filters" metadata; the default output is
// never changed.
//
// Without routing (tests, isolated instances) the sink is an ordinary virtual device that
// nothing is sent to unless asked, and the output plays to a chosen device.
//
// The sink takes the output device's channel layout (stereo, quad, 5.1 or 7.1) unless a
// channel count is forced. A device with another layout rebuilds the sink.

use anyhow::{Context, Result, bail};
use tonelift_audio::{Backend, ChannelLayout, Config, SINK_CHANNEL_COUNTS, devices};
use tonelift_dsp::Settings;

pub struct Session {
    /// Always Some, except briefly while the sink is rebuilt.
    backend: Option<Backend>,
    /// The device Tonelift plays to (with routing: where the session manager linked it).
    output: String,
    layout: ChannelLayout,
    /// Forced channel count; None follows the device.
    forced_channels: Option<usize>,
    settings: Settings,
    /// Tonelift is a smart filter in the system's audio path (off for tests).
    route: bool,
    /// The filter is enabled: apps play through Tonelift (power on).
    routed: bool,
    /// The sink's PipeWire node id, for the "filters" metadata (with routing).
    sink_node: Option<u32>,
}

/// What [`Session::check_power`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerCheck {
    Fine,
    /// It was missing or different, and is right again.
    Restated,
    /// It cannot be stated now: WirePlumber is not running (yet). Try again.
    NoSessionManager,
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
    /// Starts the pipeline. With `route`, Tonelift is a smart filter in front of the default
    /// device, enabled if `through_tonelift` (power on). `output` is the device to play to:
    /// with routing, the current default device.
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
        if route && devices::configured_default_sink().as_deref() == Some(devices::sink_name()) {
            // An older Tonelift made its sink the default and could not hand it back (it
            // crashed or was killed). The default belongs to the device now: give it back.
            devices::set_default_sink(&output)?;
        }
        if route {
            devices::clear_stale_filter_metadata()?;
        }
        let mut s = Session {
            backend: None,
            output,
            layout,
            forced_channels,
            settings,
            route,
            routed: route && through_tonelift,
            sink_node: None,
        };
        s.backend = Some(Backend::start(s.config(s.layout.clone()), s.settings.clone())?);
        devices::reset_volumes()?;
        s.register_filter()?;
        Ok(s)
    }

    fn config(&self, layout: ChannelLayout) -> Config {
        let mut c = Config::new(self.output.clone(), layout);
        c.smart_filter = self.route;
        c.filter_enabled = self.routed;
        c
    }

    /// Records the new sink's node id and states its power in the "filters" metadata, which
    /// overrides anything left there for that id by an earlier node.
    fn register_filter(&mut self) -> Result<()> {
        if !self.route {
            return Ok(());
        }
        let id = devices::sink_node_id(devices::sink_name())?.context("Tonelift's sink has no node id")?;
        devices::set_filter_disabled(id, !self.routed)?;
        self.sink_node = Some(id);
        Ok(())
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

    /// Puts Tonelift in system audio's path (true) or takes it out (false). The default
    /// output is not touched: the session manager moves the apps' streams.
    pub fn set_routing(&mut self, through_tonelift: bool) -> Result<()> {
        if !self.route {
            return Ok(());
        }
        let id = self.sink_node.context("Tonelift's sink is not registered")?;
        devices::set_filter_disabled(id, !through_tonelift)?;
        self.routed = through_tonelift;
        Ok(())
    }

    /// States the power again if the "filters" metadata lost it: the metadata belongs to
    /// WirePlumber and starts empty when WirePlumber restarts, and the filter then falls back
    /// to the power Tonelift's sink was created with.
    pub fn check_power(&self) -> Result<PowerCheck> {
        let Some(id) = self.sink_node.filter(|_| self.route) else {
            return Ok(PowerCheck::Fine);
        };
        let stated = Some(!self.routed);
        if devices::filter_disabled(id)? == stated {
            return Ok(PowerCheck::Fine);
        }
        devices::set_filter_disabled(id, !self.routed)?;
        // Without the metadata, setting it does nothing and reports no error.
        Ok(if devices::filter_disabled(id)? == stated { PowerCheck::Restated } else { PowerCheck::NoSessionManager })
    }

    /// Plays on another device. Returns true if the sink was rebuilt for a different
    /// channel layout (the spectrum stream must then be taken again).
    ///
    /// With routing, the user choosing a device (`user_choice`) makes it the system default,
    /// and Tonelift follows it there. Without routing, the output stream is moved to it.
    pub fn set_output(&mut self, sink: &str, user_choice: bool) -> Result<bool> {
        if self.route {
            if user_choice {
                devices::set_default_sink(sink)?;
            }
            return self.adopt_output(sink);
        }
        let layout = layout_for(sink, self.forced_channels)?;
        if layout == self.layout {
            devices::move_output_stream(sink)?;
            self.output = sink.to_string();
            return Ok(false);
        }
        self.rebuild(sink, layout)?;
        Ok(true)
    }

    /// The output stream is now on `sink` (the session manager linked it there): take that as
    /// Tonelift's output. The sink is only rebuilt if the device needs another channel layout.
    /// Returns true if it was.
    pub fn adopt_output(&mut self, sink: &str) -> Result<bool> {
        let layout = layout_for(sink, self.forced_channels)?;
        if layout == self.layout {
            self.output = sink.to_string();
            return Ok(false);
        }
        self.rebuild(sink, layout)?;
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
        self.rebuild(&output, layout)?;
        Ok(true)
    }

    /// A new sink for another layout. With routing nothing else changes: while there is no
    /// filter, the session manager plays apps straight to the device, and moves them into
    /// the new filter once it is there.
    fn rebuild(&mut self, sink: &str, layout: ChannelLayout) -> Result<()> {
        // Only one Tonelift sink may exist: stop the old one before starting the new one.
        self.unregister_filter();
        drop(self.backend.take());
        self.output = sink.to_string();
        match Backend::start(self.config(layout.clone()), self.settings.clone()) {
            Ok(b) => self.backend = Some(b),
            Err(e) => {
                // Bring the old layout back so the daemon keeps a working sink.
                let old = self.config(self.layout.clone());
                self.backend = Some(Backend::start(old, self.settings.clone()).context("cannot restore the sink")?);
                devices::reset_volumes()?;
                self.register_filter()?;
                return Err(e);
            }
        }
        devices::reset_volumes()?;
        self.layout = layout;
        self.register_filter()?;
        Ok(())
    }

    fn unregister_filter(&mut self) {
        if let Some(id) = self.sink_node.take() {
            let _ = devices::clear_filter_metadata(id);
        }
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
        // Nothing to hand back: the default output was never changed. Just leave no
        // metadata behind for a later node with the same id.
        self.unregister_filter();
    }
}
