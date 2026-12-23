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
    /// Tells when devices come and go; None if `pactl subscribe` cannot run.
    events: Option<devices::SinkEvents>,
    last_check: std::time::Instant,
}

/// Without device events, how often to look at the devices anyway.
const CHECK_WITHOUT_EVENTS: std::time::Duration = std::time::Duration::from_secs(2);
/// With events, a slow check in case one was missed.
const CHECK_WITH_EVENTS: std::time::Duration = std::time::Duration::from_secs(30);
/// How long the daemon waits at start-up for the device it should play to.
const DEVICE_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

impl PipeWireAudio {
    pub fn start(
        output: String,
        channels: Option<usize>,
        engine: Settings,
        route: bool,
        power: bool,
        events: Option<devices::SinkEvents>,
    ) -> Result<Self> {
        let mut session = Session::start(output, channels, engine, route, power)?;
        let spectrum = session.take_spectrum();
        let mut a = PipeWireAudio {
            session,
            spectrum,
            description: String::new(),
            short_name: String::new(),
            events,
            last_check: std::time::Instant::now(),
        };
        a.refresh_description(&devices::list_sinks().unwrap_or_default());
        Ok(a)
    }

    fn refresh_description(&mut self, sinks: &[Sink]) {
        let short = devices::short_names(sinks);
        let i = sinks.iter().position(|s| s.name == self.session.output());
        self.description = i.map_or_else(|| self.session.output().to_string(), |i| sinks[i].description.clone());
        self.short_name = i.map_or_else(|| self.description.clone(), |i| short[i].clone());
    }

    fn switch(&mut self, sink: &str, user_choice: bool) -> Result<()> {
        if self.session.set_output(sink, user_choice)? {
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
        self.switch(sink, true)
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
        // Cheap unless a device event came in (or the slow fallback check is due).
        let due = match &self.events {
            Some(ev) => ev.take() || self.last_check.elapsed() >= CHECK_WITH_EVENTS,
            None => self.last_check.elapsed() >= CHECK_WITHOUT_EVENTS,
        };
        if !due {
            return None;
        }
        self.last_check = std::time::Instant::now();
        let sinks = devices::list_sinks().ok()?;
        self.refresh_description(&sinks); // device names can change as devices come and go
        let current = self.session.output().to_string();
        let names: Vec<&str> = sinks.iter().map(|s| s.name.as_str()).collect();
        let default = devices::default_sink().unwrap_or_default();
        let target = follow_devices(&names, &current, preferred, &default)?;
        // fxr's own move: the system default is left alone while power is off.
        Some(match self.switch(&target, false) {
            Ok(()) => format!("output {current} -> {target}"),
            Err(e) => format!("cannot move to {target}: {e:#}"),
        })
    }
}

/// Where to play when devices change: back on the preferred device as soon as it is
/// there; off a device that has gone, or off the placeholder (auto_null) as soon as a
/// real device exists. None: stay.
fn follow_devices(devices: &[&str], current: &str, preferred: &str, system_default: &str) -> Option<String> {
    let has = |n: &str| devices.contains(&n);
    if !preferred.is_empty() && preferred != current && has(preferred) {
        return Some(preferred.to_string());
    }
    if !has(current) || devices::is_placeholder(current) {
        return devices::choose_output(devices, system_default).filter(|t| t != current);
    }
    None
}

/// Waits (on device events, up to `wait`) until the device to play to exists: `preferred`
/// if there is one, else any real device. Returns the sinks then, and whether it waited
/// in vain. No events available: looks again every half second instead.
fn wait_for_device(
    preferred: &str,
    wait: std::time::Duration,
    events: Option<&devices::SinkEvents>,
) -> Result<(Vec<Sink>, bool)> {
    let deadline = std::time::Instant::now() + wait;
    let mut announced = false;
    loop {
        let sinks = devices::list_sinks()?;
        let ready = if preferred.is_empty() {
            sinks.iter().any(|s| !devices::is_placeholder(&s.name))
        } else {
            sinks.iter().any(|s| s.name == preferred)
        };
        if ready {
            return Ok((sinks, false));
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok((sinks, true));
        }
        if !announced {
            announced = true;
            let what = if preferred.is_empty() { "an output device".to_string() } else { preferred.to_string() };
            log(&format!("waiting up to {}s for {what} to appear", wait.as_secs_f32()));
        }
        match events {
            Some(ev) => {
                ev.wait(left);
            }
            None => std::thread::sleep(left.min(std::time::Duration::from_millis(500))),
        }
    }
}

/// How long to wait for the device at start-up (FXR_DEVICE_WAIT_MS overrides, for tests).
fn device_wait() -> std::time::Duration {
    std::env::var("FXR_DEVICE_WAIT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(DEVICE_WAIT, std::time::Duration::from_millis)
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

    // At login the sound card's devices can appear after fxr starts: wait for the device
    // fxr should play to, on device events, for a while.
    let events = devices::SinkEvents::start().map_err(|e| log(&format!("no device events ({e:#}); checking every 2s"))).ok();
    let explicit = opts.output.is_some();
    let preferred = opts.output.or(saved.output.clone()).unwrap_or_default();
    let since = std::time::Instant::now();
    let (sinks, timed_out) = wait_for_device(&preferred, device_wait(), events.as_ref())?;
    let has = |n: &str| sinks.iter().any(|s| s.name == n);
    if explicit && !has(&preferred) {
        bail!("no output device named {preferred:?} (see `fxr devices`)");
    }
    let output = if has(&preferred) { preferred.clone() } else { devices::pick_output(&sinks)? };
    if timed_out {
        log(&format!(
            "{} did not appear within {}s; playing on {output} until it does",
            if preferred.is_empty() { "no output device" } else { preferred.as_str() },
            device_wait().as_secs_f32()
        ));
    } else if since.elapsed() > std::time::Duration::from_millis(100) {
        log(&format!("{output} appeared after {:.1}s", since.elapsed().as_secs_f32()));
    }
    // An empty preference is only filled with a real device, never the placeholder.
    let preferred = if preferred.is_empty() && !devices::is_placeholder(&output) { output.clone() } else { preferred };

    let mut engine = saved.sound.to_settings().map_err(anyhow::Error::msg)?;
    engine.power = true;
    engine.eq = true;
    let audio = PipeWireAudio::start(output, saved.channels, engine, opts.route, saved.power, events)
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
    server::serve(bound, audio, store, Startup { saved, preferred_output: preferred, audit_log: Some(paths::audit_log()) }, stop)
}

#[cfg(test)]
mod tests {
    use super::follow_devices;

    #[test]
    fn follows_devices_coming_and_going() {
        let f = |d: &[&str], cur: &str, pref: &str| follow_devices(d, cur, pref, "");
        // Headphones (preferred) unplugged: move to what is left.
        assert_eq!(f(&["hdmi", "usb"], "hp", "hp").as_deref(), Some("hdmi"));
        // ...preferring the system default among what is left.
        assert_eq!(follow_devices(&["hdmi", "usb"], "hp", "hp", "usb").as_deref(), Some("usb"));
        // Still gone: stay on the fallback.
        assert_eq!(f(&["hdmi", "usb"], "hdmi", "hp"), None);
        // Plugged back in: return to them.
        assert_eq!(f(&["hdmi", "hp"], "hdmi", "hp").as_deref(), Some("hp"));
        // Nothing changed.
        assert_eq!(f(&["hdmi", "hp"], "hp", "hp"), None);
        // No devices at all: nothing to do.
        assert_eq!(f(&[], "hp", "hp"), None);
    }

    #[test]
    fn the_placeholder_is_left_as_soon_as_a_device_exists() {
        let f = |d: &[&str], cur: &str, pref: &str| follow_devices(d, cur, pref, "auto_null");
        // At login: on auto_null, the saved device appears.
        assert_eq!(f(&["auto_null", "hp"], "auto_null", "hp").as_deref(), Some("hp"));
        // The saved device is not there, but another real one is: leave auto_null anyway.
        assert_eq!(f(&["auto_null", "hdmi"], "auto_null", "hp").as_deref(), Some("hdmi"));
        // Only auto_null: stay on it (nothing better), and keep waiting for "hp".
        assert_eq!(f(&["auto_null"], "auto_null", "hp"), None);
        // auto_null disappearing while on it, with nothing else: nothing to move to.
        assert_eq!(f(&[], "auto_null", "hp"), None);
    }
}
