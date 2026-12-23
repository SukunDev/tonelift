// Copyright (C) 2026  fxr contributors. AGPL-3.0-or-later.
//
// The real audio side of the daemon: a `Session` (PipeWire sink -> engine -> device),
// and the daemon's entry point.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use fxr_audio::devices::{self, Sink};
use fxr_dsp::Settings;

use crate::protocol::Device;
use crate::server::{self, Audio, AudioInfo, Startup, log};
use crate::session::{Session, layout_for_map};
use crate::store::Store;
use crate::paths;

pub struct PipeWireAudio {
    session: Session,
    spectrum: Option<rtrb::Consumer<f32>>,
    description: String,
    short_name: String,
}

impl PipeWireAudio {
    pub fn start(output: String, channels: Option<usize>, engine: Settings, route: bool, power: bool) -> Result<Self> {
        let mut session = Session::start(output, channels, engine, route, power)?;
        let spectrum = session.take_spectrum();
        let mut a = PipeWireAudio { session, spectrum, description: String::new(), short_name: String::new() };
        a.refresh_description(&devices::list_sinks().unwrap_or_default());
        Ok(a)
    }

    fn refresh_description(&mut self, sinks: &[Sink]) {
        let short = devices::short_names(sinks);
        let i = sinks.iter().position(|s| s.name == self.session.output());
        self.description = i.map_or_else(|| self.session.output().to_string(), |i| sinks[i].description.clone());
        self.short_name = i.map_or_else(|| self.description.clone(), |i| short[i].clone());
    }

    fn switch(&mut self, sink: &str) -> Result<()> {
        if self.session.set_output(sink)? {
            self.spectrum = self.session.take_spectrum();
        }
        self.refresh_description(&devices::list_sinks().unwrap_or_default());
        Ok(())
    }
}

impl Audio for PipeWireAudio {
    fn set_settings(&mut self, engine: &Settings) {
        self.session.set_settings(engine.clone());
    }

    fn set_routing(&mut self, through_fxr: bool) -> Result<()> {
        self.session.set_routing(through_fxr)
    }

    fn set_output(&mut self, sink: &str) -> Result<()> {
        self.switch(sink)
    }

    fn set_channels(&mut self, forced: Option<usize>) -> Result<()> {
        if self.session.set_channels(forced)? {
            self.spectrum = self.session.take_spectrum();
        }
        Ok(())
    }

    fn info(&self) -> AudioInfo {
        let layout = self.session.layout();
        let stats = self.session.backend().stats();
        AudioInfo {
            output: self.session.output().to_string(),
            output_description: self.description.clone(),
            output_short: self.short_name.clone(),
            route: self.session.route(),
            layout: layout.name().to_string(),
            labels: layout.positions().iter().map(|p| p.label().to_string()).collect(),
            forced_channels: self.session.forced_channels(),
            rate: 48000,
            quantum: stats.quantum.load(Ordering::Relaxed),
            streaming: stats.streaming.load(Ordering::Relaxed),
            peaks: stats.peaks(layout.channels()),
            leveling_gain: stats.leveling_gain(),
            boost_gain: stats.boost_gain(),
            underruns: stats.underruns.load(Ordering::Relaxed),
            overruns: stats.overruns.load(Ordering::Relaxed),
            error: stats.error(),
        }
    }

    fn devices(&self) -> Result<Vec<Device>> {
        let sinks = devices::list_sinks()?;
        let short = devices::short_names(&sinks);
        let forced = self.session.forced_channels();
        Ok(sinks
            .into_iter()
            .zip(short)
            .map(|(s, short_name)| Device {
                layout: layout_for_map(&s.channel_map, forced).map(|l| l.name().to_string()).unwrap_or_default(),
                name: s.name,
                description: s.description,
                short_name,
            })
            .collect())
    }

    fn lost(&self) -> Option<String> {
        self.session.lost()
    }

    fn drain_spectrum(&mut self, sink: &mut dyn FnMut(f32)) {
        if let Some(rx) = self.spectrum.as_mut() {
            while let Ok(s) = rx.pop() {
                sink(s);
            }
        }
    }

    /// Follows devices coming and going: when the output disappears (headphones
    /// unplugged), play on another; when the chosen one comes back, return to it.
    fn poll(&mut self, preferred: &str) -> Option<String> {
        let sinks = devices::list_sinks().ok()?;
        self.refresh_description(&sinks); // device names can change as devices come and go
        let current = self.session.output().to_string();
        let names: Vec<&str> = sinks.iter().map(|s| s.name.as_str()).collect();
        let target = follow_devices(&names, &current, preferred)?;
        Some(match self.switch(&target) {
            Ok(()) => format!("output {current} -> {target}"),
            Err(e) => format!("cannot move to {target}: {e:#}"),
        })
    }
}

/// Where to play when devices change: back on the preferred device as soon as it is
/// there, or on the first device when the current one has gone. None: stay.
fn follow_devices(devices: &[&str], current: &str, preferred: &str) -> Option<String> {
    let has = |n: &str| devices.contains(&n);
    if !preferred.is_empty() && preferred != current && has(preferred) {
        Some(preferred.to_string())
    } else if !has(current) {
        devices.first().map(|d| d.to_string())
    } else {
        None
    }
}

pub struct DaemonOptions {
    /// Output device; None uses the saved one, else the system default.
    pub output: Option<String>,
    /// Forced channel count (saved); None keeps the saved choice.
    pub channels: Option<usize>,
    /// Follow the device's layout, dropping a saved forced channel count.
    pub auto_channels: bool,
    /// Manage the system default output (off for testing).
    pub route: bool,
}

/// Runs the daemon in the foreground until it is stopped (`fxr stop`, SIGTERM, SIGINT).
pub fn run(opts: DaemonOptions) -> Result<()> {
    let socket = paths::socket();
    let bound = server::bind(&socket)?;
    let store = Store::new(paths::config_dir());
    let (mut saved, problem) = store.load();
    if let Some(p) = problem {
        log(&p);
    }
    if opts.auto_channels {
        saved.channels = None;
    }
    if let Some(n) = opts.channels {
        if !fxr_audio::SINK_CHANNEL_COUNTS.contains(&n) {
            bail!("--channels must be one of {:?}", fxr_audio::SINK_CHANNEL_COUNTS);
        }
        saved.channels = Some(n);
    }

    let sinks = devices::list_sinks()?;
    let has = |n: &str| sinks.iter().any(|s| s.name == n);
    if let Some(o) = &opts.output
        && !has(o)
    {
        bail!("no output device named {o:?} (see `fxr devices`)");
    }
    let preferred = opts.output.or(saved.output.clone()).unwrap_or_default();
    let output = if has(&preferred) { preferred.clone() } else { devices::pick_output(&sinks)? };
    let preferred = if preferred.is_empty() { output.clone() } else { preferred };

    let mut engine = saved.sound.to_settings().map_err(anyhow::Error::msg)?;
    engine.power = true;
    engine.eq = true;
    let audio = PipeWireAudio::start(output, saved.channels, engine, opts.route, saved.power)
        .context("cannot start the audio pipeline")?;
    {
        let info = audio.info();
        log(&format!(
            "{} sink {} ({}) -> {}{}",
            fxr_audio::devices::sink_name(),
            info.layout,
            info.labels.join(" "),
            info.output,
            if !opts.route { " (not routing)" } else if saved.power { " (default output)" } else { " (power off)" },
        ));
    }

    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT, signal_hook::consts::SIGHUP] {
        signal_hook::flag::register(sig, stop.clone()).context("cannot install signal handlers")?;
    }
    server::serve(bound, audio, store, Startup { saved, preferred_output: preferred }, stop)
}

#[cfg(test)]
mod tests {
    use super::follow_devices;

    #[test]
    fn follows_devices_coming_and_going() {
        // Headphones (preferred) unplugged: move to what is left.
        assert_eq!(follow_devices(&["hdmi", "usb"], "hp", "hp").as_deref(), Some("hdmi"));
        // Still gone: stay on the fallback.
        assert_eq!(follow_devices(&["hdmi", "usb"], "hdmi", "hp"), None);
        // Plugged back in: return to them.
        assert_eq!(follow_devices(&["hdmi", "hp"], "hdmi", "hp").as_deref(), Some("hp"));
        // Nothing changed.
        assert_eq!(follow_devices(&["hdmi", "hp"], "hp", "hp"), None);
        // No devices at all: nothing to do.
        assert_eq!(follow_devices(&[], "hp", "hp"), None);
    }
}
