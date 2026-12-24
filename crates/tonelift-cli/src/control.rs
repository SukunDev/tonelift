// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Commands that run or talk to the daemon: daemon, start, stop, restart, status, set,
// preset.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use tonelift_daemon::launch::{self, LaunchArgs, Started};
use tonelift_daemon::protocol::{Request, Sound, Status};
use tonelift_daemon::store::Store;
use tonelift_daemon::{Client, ClientError, paths};

use crate::args::ControlArgs;
use crate::statusbar::{self, Format};

#[derive(Args, Debug, Default)]
pub struct DaemonArgs {
    /// Output device (sink name). Default: the saved one, else the system default.
    #[arg(long)]
    pub output: Option<String>,
    /// Sink channels: 2, 4, 6 (5.1) or 8 (7.1). Remembered. Default: follow the device.
    #[arg(long, conflicts_with = "auto_channels")]
    pub channels: Option<usize>,
    /// Follow the output device's channel layout again, forgetting --channels.
    #[arg(long = "auto_channels")]
    pub auto_channels: bool,
    /// Stay out of the system's audio path (for testing).
    #[arg(long = "no_route")]
    pub no_route: bool,
}

impl DaemonArgs {
    fn launch(&self) -> LaunchArgs {
        LaunchArgs {
            output: self.output.clone(),
            channels: self.channels,
            auto_channels: self.auto_channels,
            no_route: self.no_route,
        }
    }
}

#[derive(Args, Debug)]
pub struct SetArgs {
    /// Load a preset first (built-in or your own), then apply the other flags.
    #[arg(long)]
    pub preset: Option<String>,
    /// A/B compare: 1 passes audio through untouched, 0 turns the effects back on.
    #[arg(long, value_parser = clap::value_parser!(u8).range(0..=1))]
    pub bypass: Option<u8>,
    /// Play on this device (sink name, or part of its description).
    #[arg(long)]
    pub output: Option<String>,
    /// Sink channels: 2, 4, 6, 8, or "auto" to follow the device.
    #[arg(long)]
    pub channels: Option<String>,
    /// Turn power on if it is off and off if it is on (for a status-bar click).
    #[arg(long = "toggle_power", conflicts_with = "power")]
    pub toggle_power: bool,
    /// Turn A/B bypass on if it is off and off if it is on.
    #[arg(long = "toggle_bypass", conflicts_with = "bypass")]
    pub toggle_bypass: bool,
    /// --power 0 routes audio straight to the device; the others are FxSound's flags.
    #[command(flatten)]
    pub controls: ControlArgs,
}

#[derive(Subcommand, Debug)]
pub enum PresetCommand {
    /// List the presets (* marks the current one).
    List,
    /// Load a preset's effects and EQ.
    Load { name: String },
    /// Save the current effects and EQ as your own preset.
    Save {
        name: String,
        /// Replace one of your presets that already has this name.
        #[arg(long)]
        force: bool,
    },
    /// Delete one of your presets.
    Delete { name: String },
    /// Import an FxSound .fac preset file as your own preset.
    Import {
        file: PathBuf,
        /// Name to save it under. Default: the name in the file.
        #[arg(long)]
        name: Option<String>,
    },
}

fn connect() -> Result<Client> {
    Ok(Client::connect_default()?)
}

pub fn daemon(args: DaemonArgs) -> Result<()> {
    let result = tonelift_daemon::pipewire::run(tonelift_daemon::pipewire::DaemonOptions {
        output: args.output,
        channels: args.channels,
        auto_channels: args.auto_channels,
        route: !args.no_route,
    });
    if let Err(e) = &result
        && e.downcast_ref::<tonelift_daemon::server::AlreadyRunning>().is_some()
    {
        eprintln!("Tonelift daemon: {e}");
        std::process::exit(launch::EXIT_ALREADY_RUNNING);
    }
    result
}

pub fn start(args: &DaemonArgs) -> Result<()> {
    match launch::start(&args.launch())? {
        Started::New(pid) => {
            let st = connect()?.status()?;
            println!("Tonelift started (pid {pid}): {} -> {}", st.layout, st.output_description);
            warn_about(&st);
        }
        Started::Already(pid) => {
            println!("Tonelift is already running (pid {pid})");
            apply_daemon_args(args)?;
        }
    }
    Ok(())
}

/// It runs, but something keeps it from working.
fn warn_about(st: &Status) {
    if let Some(e) = &st.error {
        eprintln!("warning: {e}");
    }
}

/// Carries out start flags on a daemon that is already running.
fn apply_daemon_args(args: &DaemonArgs) -> Result<()> {
    let mut c = connect()?;
    if let Some(o) = &args.output {
        c.change(&Request::Output { sink: o.clone() })?;
    }
    if args.channels.is_some() || args.auto_channels {
        c.change(&Request::Channels { channels: args.channels })?;
    }
    if args.no_route {
        eprintln!("note: --no_route only applies when the daemon starts; use `tlift restart --no_route`");
    }
    Ok(())
}

pub fn stop() -> Result<()> {
    match launch::stop()? {
        Some(pid) => println!("Tonelift stopped (pid {pid}); audio goes straight to the device"),
        None => println!("Tonelift is not running"),
    }
    Ok(())
}

pub fn restart(args: &DaemonArgs) -> Result<()> {
    let mut launch_args = args.launch();
    if let Ok(mut c) = Client::connect_default() {
        // Keep how it was started; output and channels are remembered in its settings.
        let st = c.status()?;
        if st.systemd {
            drop(c);
            launch::systemctl("restart")?;
            let pid = launch::wait_for_daemon(Some(st.pid))?;
            apply_daemon_args(args)?;
            let st = connect()?.status()?;
            println!("Tonelift restarted by systemd (pid {pid}): {} -> {}", st.layout, st.output_description);
            warn_about(&st);
            return Ok(());
        }
        launch_args.no_route |= !st.route;
        drop(c);
        launch::stop()?;
    }
    match launch::start(&launch_args)? {
        Started::New(pid) | Started::Already(pid) => {
            let st = connect()?.status()?;
            println!("Tonelift restarted (pid {pid}): {} -> {}", st.layout, st.output_description);
            warn_about(&st);
        }
    }
    Ok(())
}

pub fn status(follow: bool, format: Option<Format>, template: Option<&str>) -> Result<()> {
    // A template alone means human-readable text.
    let format = format.or(template.map(|_| Format::Human));
    if follow {
        return statusbar::follow(format.unwrap_or(Format::Human), template);
    }
    match format {
        Some(f @ (Format::Waybar | Format::Polybar | Format::I3blocks)) => {
            // Bars show "stopped" rather than treating it as a failure.
            println!("{}", statusbar::render(f, statusbar::current()?.as_ref(), template));
            return Ok(());
        }
        Some(Format::Human) if template.is_some() => {
            let s = statusbar::current()?;
            println!("{}", statusbar::render(Format::Human, s.as_ref(), template));
            if s.is_none() {
                std::process::exit(3);
            }
            return Ok(());
        }
        _ => {}
    }
    let json = format == Some(Format::Json);
    let st = match Client::connect_default().and_then(|mut c| c.status()) {
        Ok(st) => st,
        Err(ClientError::NotRunning) => {
            if json {
                println!("{{\"running\":false}}");
            } else {
                println!("Tonelift is not running");
            }
            std::process::exit(3);
        }
        Err(e) => return Err(e.into()),
    };
    if json {
        let mut v = serde_json::to_value(&st)?;
        v["running"] = true.into();
        println!("{v}");
        return Ok(());
    }
    let up = st.uptime_secs;
    println!("Tonelift is running (pid {}, up {}h {:02}m {:02}s)", st.pid, up / 3600, up / 60 % 60, up % 60);
    let power = match (st.power, st.route) {
        (_, false) => "not in the system's audio path (--no_route)",
        (true, _) if st.error.is_some() => "on, but not working: see the error below",
        (true, _) => "on: system audio goes through Tonelift",
        (false, _) => "off: audio goes straight to the device",
    };
    println!("  power    {power}");
    if st.bypass {
        println!("  A/B      bypass: effects are off for comparison");
    }
    println!("  preset   {}{}", st.preset, if st.modified { " (modified)" } else { "" });
    println!("  output   {} ({})", st.output_description, st.output);
    let forced = if st.forced_channels.is_some() { ", forced" } else { ", following the device" };
    println!(
        "  sink     {} {} ({}{forced}), {} kHz, {}",
        tonelift_audio::devices::sink_name(),
        st.layout,
        st.labels.join(" "),
        st.rate / 1000,
        if st.streaming { "streaming" } else { "waiting for audio" }
    );
    let db = |v: f32| 20.0 * v.max(1e-6).log10();
    let peaks: Vec<String> = st.labels.iter().zip(&st.peaks).map(|(l, p)| format!("{l} {:.1}", db(*p))).collect();
    println!("  peaks    {} dBFS", peaks.join("  "));
    if st.underruns + st.overruns > 0 {
        println!("  glitches {} underruns, {} overruns", st.underruns, st.overruns);
    }
    if let Some(e) = st.error {
        println!("  error    {e}");
    }
    Ok(())
}

pub fn set(args: &SetArgs) -> Result<()> {
    let mut c = connect()?;
    if let Some(p) = &args.preset {
        c.change(&Request::LoadPreset { name: p.clone() })?;
    }
    if let Some(o) = &args.output {
        let sink = resolve_device(&mut c, o)?;
        c.change(&Request::Output { sink })?;
    }
    if let Some(ch) = &args.channels {
        let channels = match ch.as_str() {
            "auto" => None,
            n => Some(n.parse().with_context(|| format!("--channels takes 2, 4, 6, 8 or auto, not {n:?}"))?),
        };
        c.change(&Request::Channels { channels })?;
    }
    if let Some(b) = args.bypass {
        c.change(&Request::Bypass { on: b == 1 })?;
    }
    if let Some(p) = args.controls.power {
        c.change(&Request::Power { on: p == 1 })?;
    }
    if args.toggle_power || args.toggle_bypass {
        let st = c.status()?;
        if args.toggle_power {
            c.change(&Request::Power { on: !st.power })?;
        }
        if args.toggle_bypass {
            c.change(&Request::Bypass { on: !st.bypass })?;
        }
    }
    let ControlArgs { power: _, ref set_effect, num_bands, ref set_band_freq, ref set_band_gain, master_gain, balance, filter_q, volume_leveling } =
        args.controls;
    let any_control = set_effect.is_some()
        || num_bands.is_some()
        || set_band_freq.is_some()
        || set_band_gain.is_some()
        || master_gain.is_some()
        || balance.is_some()
        || filter_q.is_some()
        || volume_leveling.is_some();
    if any_control {
        let state = c.state()?;
        let current = state.sound.to_settings().map_err(anyhow::Error::msg)?;
        let new = args.controls.apply(current)?;
        c.change(&Request::Set { sound: Sound::from(&new), preset: None })?;
    }
    Ok(())
}

/// A device by sink name, or by a unique part of its description ("hdmi 1").
fn resolve_device(c: &mut Client, query: &str) -> Result<String> {
    let devices = c.devices()?;
    if devices.iter().any(|d| d.name == query) {
        return Ok(query.to_string());
    }
    let q = query.to_lowercase();
    let matches: Vec<_> = devices.iter().filter(|d| d.description.to_lowercase().contains(&q)).collect();
    match matches.as_slice() {
        [one] => Ok(one.name.clone()),
        [] => bail!("no output device matches {query:?} (see `tlift devices`)"),
        many => bail!(
            "{query:?} matches several devices: {}",
            many.iter().map(|d| d.short_name.as_str()).collect::<Vec<_>>().join(", ")
        ),
    }
}

pub fn preset(command: PresetCommand) -> Result<()> {
    let store = Store::new(paths::config_dir());
    match command {
        PresetCommand::List => {
            let (presets, current) = match Client::connect_default() {
                Ok(mut c) => (c.presets()?, Some(c.status()?.preset)),
                Err(ClientError::NotRunning) => (store.preset_infos(), None),
                Err(e) => return Err(e.into()),
            };
            for p in presets {
                let mark = if current.as_deref() == Some(p.name.as_str()) { "*" } else { " " };
                println!("{mark} {}{}", p.name, if p.builtin { "" } else { "  (yours)" });
            }
            let (_, problems) = store.user_presets();
            for p in problems {
                eprintln!("skipped {p}");
            }
        }
        PresetCommand::Load { name } => {
            connect()?.change(&Request::LoadPreset { name: name.clone() })?;
            println!("loaded {name}");
        }
        PresetCommand::Save { name, force } => {
            connect()?.change(&Request::SavePreset { name: name.clone(), overwrite: force }).map_err(|e| match e {
                ClientError::Daemon(m) if m.contains("already exists") => anyhow::anyhow!("{m} (use --force)"),
                e => e.into(),
            })?;
            println!("saved {name:?} in {}", store.presets_dir().display());
        }
        PresetCommand::Delete { name } => {
            match Client::connect_default() {
                Ok(mut c) => {
                    c.change(&Request::DeletePreset { name: name.clone() })?;
                }
                Err(ClientError::NotRunning) => store.delete_preset(&name)?,
                Err(e) => return Err(e.into()),
            }
            println!("deleted {name}");
        }
        PresetCommand::Import { file, name } => {
            let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
            let p = tonelift_dsp::preset::parse_fac(&text)?;
            let name = name.unwrap_or(p.name);
            let path = store.save_preset(&name, &p.settings)?;
            println!("imported {name:?} to {}", path.display());
        }
    }
    Ok(())
}
