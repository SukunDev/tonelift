// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The real audio side of the daemon: a `Session` (PipeWire sink -> engine -> device),
// and the daemon's entry point.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, bail};
use tonelift_audio::devices::{self, FilterSupport, Sink};
use tonelift_dsp::Settings;

use crate::protocol::Device;
use crate::server::{self, Audio, AudioInfo, Mover, OutputEvent, Startup, log};
use crate::session::{PowerCheck, Session, layout_for_map};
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
    /// Since when Tonelift's output stream has not been linked to a device Tonelift can see.
    unlinked_since: Option<std::time::Instant>,
    /// Since when the filter's power could not be stated (WirePlumber is restarting, or has
    /// no smart filters): try again soon.
    unstated_since: Option<std::time::Instant>,
    /// Why Tonelift is not in the audio path although it should be able to.
    route_problem: Option<&'static str>,
}

/// Without device events, how often to look at the devices anyway.
const CHECK_WITHOUT_EVENTS: std::time::Duration = std::time::Duration::from_secs(2);
/// With events, a slow check in case one was missed.
const CHECK_WITH_EVENTS: std::time::Duration = std::time::Duration::from_secs(30);
/// How long the session manager gets to place Tonelift's output stream after its device went
/// away, before Tonelift places it itself.
const UNLINKED_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);
/// How often to look while waiting for that.
const UNLINKED_RECHECK: std::time::Duration = std::time::Duration::from_millis(200);
/// How often to try stating the filter's power again while WirePlumber is not there.
const POWER_RECHECK: std::time::Duration = std::time::Duration::from_secs(1);
/// The same once it is known that the session manager has no smart filters.
const UNSUPPORTED_RECHECK: std::time::Duration = std::time::Duration::from_secs(10);
/// How long a session manager without smart filters may just be one that is starting.
const SUPPORT_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

const NO_SMART_FILTERS: &str =
    "effects are not applied: Tonelift needs WirePlumber 0.5 or newer, and this session manager has no smart filters";
const NO_SESSION_MANAGER: &str = "effects may not be applied: WirePlumber is not running";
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
            unlinked_since: None,
            unstated_since: None,
            route_problem: None,
        };
        if route && lacks_smart_filters() {
            a.unstated_since = Some(std::time::Instant::now());
            a.set_route_problem(Some(NO_SMART_FILTERS));
        }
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

    fn set_routing(&mut self, through_tonelift: bool) -> Result<()> {
        self.session.set_routing(through_tonelift)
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
            error: stats.error().or(self.route_problem.map(String::from)),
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
    fn poll(&mut self, preferred: &str) -> Option<OutputEvent> {
        // Cheap unless a device event came in, the output stream is waiting to be placed,
        // or the slow fallback check is due.
        let due = match &self.events {
            Some(ev) => ev.take() || self.last_check.elapsed() >= CHECK_WITH_EVENTS,
            None => self.last_check.elapsed() >= CHECK_WITHOUT_EVENTS,
        } || (self.unlinked_since.is_some() && self.last_check.elapsed() >= UNLINKED_RECHECK)
            || (self.unstated_since.is_some() && self.last_check.elapsed() >= self.power_recheck());
        if !due {
            return None;
        }
        self.last_check = std::time::Instant::now();
        self.check_power();
        let sinks = devices::list_sinks().ok()?;
        self.refresh_description(&sinks); // device names can change as devices come and go
        let recorded = self.session.output().to_string();
        let actual = devices::output_stream_sink().ok().flatten();
        if self.session.route() {
            // A smart filter's output is placed by the session manager (on the default
            // device); Tonelift only follows where it went.
            self.unlinked_since = None;
            return match actual {
                Some(a) if a != recorded && !devices::is_tonelift_sink(&a) => self.adopt(&a, &recorded, &sinks),
                _ => None,
            };
        }
        let names: Vec<&str> = sinks.iter().map(|s| s.name.as_str()).collect();
        let ranked = devices::rank_outputs(&sinks);
        let decision = follow_devices(&names, &ranked, &recorded, actual.as_deref(), preferred);
        if decision != Follow::Wait {
            self.unlinked_since = None;
        }
        let (target, by) = match decision {
            Follow::Stay => return None,
            Follow::Move(t) => (t, Mover::Daemon),
            Follow::Adopt(t) => return self.adopt(&t, &recorded, &sinks),
            Follow::Wait => {
                // The device went away and the stream is not linked anywhere yet. The
                // session manager normally places it within a fraction of a second, by
                // its own ranking; only if it does not, Tonelift places it itself.
                let since = *self.unlinked_since.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() < UNLINKED_GRACE {
                    return None;
                }
                self.unlinked_since = None;
                let best = ranked.first()?;
                (best.to_string(), Mover::Daemon)
            }
        };
        // Tonelift's own move: the system default is left alone while power is off.
        Some(OutputEvent {
            log: match self.switch(&target, false) {
                Ok(()) => format!("output {recorded} -> {target}"),
                Err(e) => format!("cannot move to {target}: {e:#}"),
            },
            by,
        })
    }
}

impl PipeWireAudio {
    /// Keeps the filter's power as the user set it when WirePlumber restarts.
    fn check_power(&mut self) {
        let stated = match self.session.check_power() {
            Ok(PowerCheck::Fine) => true,
            Ok(PowerCheck::Restated) => {
                log("WirePlumber had lost Tonelift's power state (it restarted?); stated it again");
                true
            }
            Ok(PowerCheck::NoSessionManager) => {
                if self.unstated_since.is_none() {
                    log("WirePlumber is not there to state Tonelift's power to; trying again");
                }
                false
            }
            Err(e) => {
                if self.unstated_since.is_none() {
                    log(&format!("cannot check Tonelift's power state: {e:#}"));
                }
                false
            }
        };
        if stated {
            self.unstated_since = None;
            self.set_route_problem(None);
            return;
        }
        // A restart of WirePlumber is over in a moment; past that, say what is wrong.
        let since = *self.unstated_since.get_or_insert_with(std::time::Instant::now);
        if since.elapsed() >= SUPPORT_GRACE {
            match devices::filter_support() {
                Ok(FilterSupport::No) => self.set_route_problem(Some(NO_SMART_FILTERS)),
                Ok(FilterSupport::NoSessionManager) => self.set_route_problem(Some(NO_SESSION_MANAGER)),
                Ok(FilterSupport::Yes) | Err(_) => {}
            }
        }
    }

    fn set_route_problem(&mut self, problem: Option<&'static str>) {
        if self.route_problem != problem {
            log(problem.unwrap_or("WirePlumber takes Tonelift as a smart filter again"));
            self.route_problem = problem;
        }
    }

    fn power_recheck(&self) -> std::time::Duration {
        if self.route_problem == Some(NO_SMART_FILTERS) { UNSUPPORTED_RECHECK } else { POWER_RECHECK }
    }

    /// The session manager placed the output stream on `target`; Tonelift takes note (and
    /// rebuilds the sink if the device needs another layout).
    fn adopt(&mut self, target: &str, recorded: &str, sinks: &[Sink]) -> Option<OutputEvent> {
        Some(OutputEvent {
            log: match self.session.adopt_output(target) {
                Ok(rebuilt) => {
                    if rebuilt {
                        self.spectrum = self.session.take_spectrum();
                    }
                    self.refresh_description(sinks);
                    format!("output {recorded} -> {target} (moved by the session manager; Tonelift follows)")
                }
                Err(e) => format!("cannot follow the session manager to {target}: {e:#}"),
            },
            by: Mover::SessionManager,
        })
    }
}

/// The session manager has no smart filters, and is not just starting.
fn lacks_smart_filters() -> bool {
    let since = std::time::Instant::now();
    while matches!(devices::filter_support(), Ok(FilterSupport::No)) {
        if since.elapsed() >= SUPPORT_GRACE {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

/// What to do about Tonelift's output stream after devices changed.
#[derive(Debug, PartialEq, Eq)]
enum Follow {
    Stay,
    /// Tonelift moves the stream there.
    Move(String),
    /// The session manager already moved the stream there; Tonelift takes note.
    Adopt(String),
    /// The stream is not linked to any device Tonelift can see: give the session manager a
    /// moment to place it.
    Wait,
}

/// The policy, given the devices Tonelift can see (`devices`, and the real ones best first in
/// `ranked`), the output Tonelift thinks it has (`recorded`), where the stream really is
/// (`actual`, None if nowhere) and the device the user chose (`preferred`):
///
///  - the chosen device is there and the stream is elsewhere: move back to it;
///  - the stream is on the placeholder (auto_null) and a real device exists: move to the
///    best real device;
///  - the stream is on another device than Tonelift thought (the session manager moved it
///    when the device went away): follow it, do not fight it;
///  - the stream is nowhere Tonelift can see: wait for the session manager.
///
/// Tonelift no longer picks a replacement itself when a device goes away: WirePlumber does,
/// by port availability and priority, and picks better (an HDMI output with nothing
/// connected is not a replacement for headphones).
fn follow_devices(devices: &[&str], ranked: &[&str], recorded: &str, actual: Option<&str>, preferred: &str) -> Follow {
    let has = |n: &str| devices.contains(&n);
    if !preferred.is_empty() && has(preferred) && actual != Some(preferred) {
        return Follow::Move(preferred.to_string());
    }
    match actual {
        Some(a) if devices::is_placeholder(a) => match ranked.first() {
            Some(best) => Follow::Move(best.to_string()),
            None if a != recorded => Follow::Adopt(a.to_string()),
            None => Follow::Stay,
        },
        Some(a) if has(a) => {
            if a == recorded {
                Follow::Stay
            } else {
                Follow::Adopt(a.to_string())
            }
        }
        _ => Follow::Wait,
    }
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

/// How long to wait for the device at start-up (TONELIFT_DEVICE_WAIT_MS overrides, for tests).
fn device_wait() -> std::time::Duration {
    std::env::var("TONELIFT_DEVICE_WAIT_MS")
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
    /// Be a smart filter in the system's audio path (off for testing).
    pub route: bool,
}

/// Runs the daemon in the foreground until it is stopped (`tlift stop`, SIGTERM, SIGINT).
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
        if !tonelift_audio::SINK_CHANNEL_COUNTS.contains(&n) {
            bail!("--channels must be one of {:?}", tonelift_audio::SINK_CHANNEL_COUNTS);
        }
        saved.channels = Some(n);
    }

    // At login the sound card's devices can appear after tlift starts: wait for the device
    // Tonelift should play to, on device events, for a while.
    let events = devices::SinkEvents::start().map_err(|e| log(&format!("no device events ({e:#}); checking every 2s"))).ok();
    let explicit = opts.output.is_some();
    // With routing, Tonelift plays to the system default device (a device named on the
    // command line becomes the default); the saved device only matters without routing.
    let preferred = if opts.route {
        opts.output.clone().unwrap_or_default()
    } else {
        opts.output.or(saved.output.clone()).unwrap_or_default()
    };
    let since = std::time::Instant::now();
    let (sinks, timed_out) = wait_for_device(&preferred, device_wait(), events.as_ref())?;
    let has = |n: &str| sinks.iter().any(|s| s.name == n);
    if explicit && !has(&preferred) {
        bail!("no output device named {preferred:?} (see `tlift devices`)");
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
    if opts.route && explicit {
        devices::set_default_sink(&output)?;
    }

    let mut engine = saved.sound.to_settings().map_err(anyhow::Error::msg)?;
    engine.power = true;
    engine.eq = true;
    let audio = PipeWireAudio::start(output, saved.channels, engine, opts.route, saved.power, events)
        .context("cannot start the audio pipeline")?;
    {
        let info = audio.info();
        log(&format!(
            "{} sink {} ({}) -> {}{}",
            tonelift_audio::devices::sink_name(),
            info.layout,
            info.labels.join(" "),
            info.output,
            if !opts.route { " (not routing)" } else if saved.power { " (smart filter, on)" } else { " (smart filter, power off)" },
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
    use super::{Follow, follow_devices};

    const ALL: [&str; 5] = ["hdmi3", "hdmi2", "hdmi1", "hp", "spk"];

    fn f(devices: &[&str], ranked: &[&str], recorded: &str, actual: Option<&str>, preferred: &str) -> Follow {
        follow_devices(devices, ranked, recorded, actual, preferred)
    }

    #[test]
    fn a_device_going_away_is_left_to_the_session_manager() {
        let now = ["hdmi3", "hdmi2", "hdmi1", "spk"];
        let ranked = ["spk", "hdmi1", "hdmi2", "hdmi3"];
        // The headphones went away; the stream is not linked yet: wait, do not pick.
        assert_eq!(f(&now, &ranked, "hp", None, "hp"), Follow::Wait);
        // The session manager put it on the speaker: follow, do not move it to HDMI.
        assert_eq!(f(&now, &ranked, "hp", Some("spk"), "hp"), Follow::Adopt("spk".into()));
        // Already following: nothing to do.
        assert_eq!(f(&now, &ranked, "spk", Some("spk"), "hp"), Follow::Stay);
        // On a sink Tonelift cannot see (a test limiting devices): wait as well.
        assert_eq!(f(&now, &ranked, "hp", Some("elsewhere"), "hp"), Follow::Wait);
    }

    #[test]
    fn the_chosen_device_coming_back_is_returned_to() {
        let ranked = ["hp", "spk", "hdmi1"];
        assert_eq!(f(&ALL, &ranked, "spk", Some("spk"), "hp"), Follow::Move("hp".into()));
        // The session manager already moved it back: take note only.
        assert_eq!(f(&ALL, &ranked, "spk", Some("hp"), "hp"), Follow::Adopt("hp".into()));
        assert_eq!(f(&ALL, &ranked, "hp", Some("hp"), "hp"), Follow::Stay);
    }

    #[test]
    fn the_placeholder_is_left_for_the_best_real_device() {
        let devices = ["auto_null", "hdmi3", "spk"];
        let ranked = ["spk", "hdmi3"];
        assert_eq!(f(&devices, &ranked, "auto_null", Some("auto_null"), "hp"), Follow::Move("spk".into()));
        // Only the placeholder exists: stay on it.
        assert_eq!(f(&["auto_null"], &[], "auto_null", Some("auto_null"), "hp"), Follow::Stay);
        // No device at all: wait.
        assert_eq!(f(&[], &[], "hp", None, "hp"), Follow::Wait);
    }
}
