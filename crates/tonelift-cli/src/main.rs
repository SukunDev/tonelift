// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.

/// Like the standard `println!`, but a reader that went away (`tlift status | head -1`) is not
/// an error. The command still finishes: `tlift restart` must not stop halfway.
macro_rules! println {
    ($($arg:tt)*) => {
        crate::print_line(format_args!($($arg)*))
    };
}

mod args;
mod control;
mod statusbar;
mod tui;

use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use tonelift_dsp::{Engine, REFERENCE_BUFFER_FRAMES};

use args::ControlArgs;
use control::{DaemonArgs, PresetCommand, SetArgs};

#[derive(Parser)]
#[command(name = "tlift", version, about = "Audio enhancer for Linux, ported from FxSound")]
struct Cli {
    /// Without a command, Tonelift opens the interactive UI.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the interactive UI (the default). Starts the daemon if it is not running;
    /// closing the UI leaves the audio running.
    Tui {
        /// Output device (sink name). Default: the saved one, else the system default.
        #[arg(long)]
        output: Option<String>,
        /// Sink channels: 2, 4, 6 (5.1) or 8 (7.1). Default: follow the output device.
        #[arg(long)]
        channels: Option<usize>,
        /// Stay out of the system's audio path (for testing).
        #[arg(long = "no_route")]
        no_route: bool,
    },
    /// Run the audio daemon in the foreground (what `tlift start` and systemd run).
    Daemon(DaemonArgs),
    /// Start the audio daemon in the background.
    Start(DaemonArgs),
    /// Stop the audio daemon: audio goes straight to the device again.
    Stop,
    /// Stop and start the daemon, keeping its settings.
    Restart(DaemonArgs),
    /// Show what the daemon is doing. Exit status 3 when it is not running (human and
    /// JSON formats without --follow).
    Status {
        /// Keep running and print a line each time something changes (for status bars).
        #[arg(long)]
        follow: bool,
        /// Output format.
        #[arg(long, value_enum)]
        format: Option<statusbar::Format>,
        /// Same as --format json.
        #[arg(long, conflicts_with = "format")]
        json: bool,
        /// Text for bars, with {state} {power} {preset} {modified} {output} {sink} {layout}
        /// {channels}, e.g. "Tonelift {preset}{modified}".
        #[arg(long)]
        template: Option<String>,
    },
    /// Change the running daemon's settings.
    Set(SetArgs),
    /// List, load, save, delete or import presets.
    Preset {
        #[command(subcommand)]
        command: PresetCommand,
    },
    /// Process a WAV file offline through the engine.
    Render {
        /// Input WAV: 1, 2, 4, 6 or 8 channels (FL FR C LFE BL BR SL SR), any sample format.
        input: std::path::PathBuf,
        /// Output WAV (32-bit float, same channels and rate).
        output: std::path::PathBuf,
        #[command(flatten)]
        controls: ControlArgs,
        /// Frames per processing buffer. Volume Leveling adapts once per buffer.
        #[arg(long = "buffer_frames", default_value_t = REFERENCE_BUFFER_FRAMES)]
        buffer_frames: usize,
    },
    /// Run the audio pipeline in this process, without the daemon, printing status once a
    /// second (for testing).
    Run {
        /// Output device (sink name). Default: the current system default.
        #[arg(long)]
        output: Option<String>,
        /// Built-in preset to start from, e.g. "Music".
        #[arg(long)]
        preset: Option<String>,
        #[command(flatten)]
        controls: ControlArgs,
        /// Sink channels: 2, 4, 6 (5.1) or 8 (7.1). Default: follow the output device.
        #[arg(long)]
        channels: Option<usize>,
        /// Stay out of the system's audio path (tonelift_sink must be targeted explicitly).
        #[arg(long = "no_route")]
        no_route: bool,
        /// Stop after this many seconds.
        #[arg(long)]
        seconds: Option<u64>,
        /// Testing aid: switch to this output after 2 seconds.
        #[arg(long = "then_output", hide = true)]
        then_output: Option<String>,
    },
    /// List output devices.
    Devices,
}

fn print_line(line: std::fmt::Arguments) {
    use std::io::Write;
    if let Err(e) = writeln!(std::io::stdout(), "{line}")
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        eprintln!("cannot write to standard output: {e}");
        std::process::exit(1);
    }
}

fn main() -> Result<()> {
    let command = Cli::parse().command.unwrap_or(Command::Tui { output: None, channels: None, no_route: false });
    match command {
        Command::Tui { output, channels, no_route } => tui::run(tui::Options { output, channels, route: !no_route }),
        Command::Daemon(args) => control::daemon(args),
        Command::Start(args) => control::start(&args),
        Command::Stop => control::stop(),
        Command::Restart(args) => control::restart(&args),
        Command::Status { follow, format, json, template } => {
            let format = if json { Some(statusbar::Format::Json) } else { format };
            control::status(follow, format, template.as_deref())
        }
        Command::Set(args) => control::set(&args),
        Command::Preset { command } => control::preset(command),
        Command::Render { input, output, controls, buffer_frames } => {
            render(&input, &output, &controls, buffer_frames)
        }
        Command::Run { output, preset, controls, channels, no_route, seconds, then_output } => {
            run(output, preset, &controls, channels, !no_route, seconds, then_output)
        }
        Command::Devices => {
            let sinks = tonelift_audio::devices::list_sinks()?;
            let default = tonelift_audio::devices::default_sink().unwrap_or_default();
            for (s, short) in sinks.iter().zip(tonelift_audio::devices::short_names(&sinks)) {
                let mark = if s.name == default { "*" } else { " " };
                println!("{mark} {short:<40} {}", s.name);
            }
            Ok(())
        }
    }
}

fn run(
    output: Option<String>,
    preset: Option<String>,
    controls: &ControlArgs,
    channels: Option<usize>,
    route: bool,
    seconds: Option<u64>,
    mut then_output: Option<String>,
) -> Result<()> {
    use std::sync::atomic::Ordering;
    if let Some(pid) = tonelift_daemon::launch::running()
        && std::env::var_os("TONELIFT_INSTANCE").is_none()
    {
        bail!("the Tonelift daemon is running (pid {pid}); stop it first (`tlift stop`), or set TONELIFT_INSTANCE");
    }
    let sinks = tonelift_audio::devices::list_sinks()?;
    let output = match output {
        Some(o) => o,
        None => tonelift_audio::devices::pick_output(&sinks)?,
    };
    let base = match preset {
        Some(name) => tonelift_dsp::preset::builtin()
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(&name))
            .with_context(|| format!("no built-in preset named {name:?}"))?
            .settings,
        None => tonelift_dsp::Settings::default(),
    };
    let settings = controls.apply(base)?;
    let mut session = tonelift_daemon::session::Session::start(output, channels, settings, route, true)?;
    let mut layout = session.layout().clone();
    eprintln!(
        "Tonelift running: tonelift_sink ({}, {}) -> {}{}",
        layout.name(),
        layout.property(),
        session.output(),
        if route { " (in the audio path as a smart filter)" } else { "" }
    );

    let mut stats = session.backend().stats().clone();
    let start = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        if start.elapsed().as_secs() >= 2
            && let Some(next) = then_output.take()
        {
            let rebuilt = session.set_output(&next, true)?;
            layout = session.layout().clone();
            stats = session.backend().stats().clone();
            eprintln!("switched to {next}: {} ({})", layout.name(), if rebuilt { "sink rebuilt" } else { "stream moved" });
        }
        let db = |v: f32| 20.0 * v.max(1e-6).log10();
        let peaks: Vec<String> = layout
            .positions()
            .iter()
            .zip(stats.peaks(layout.channels()))
            .map(|(p, v)| format!("{} {:.1}", p.label(), db(v)))
            .collect();
        eprintln!(
            "[{:>4}s] {} peak dBFS {} | quantum {} queued {} | underruns {} overruns {}{}",
            start.elapsed().as_secs(),
            if stats.streaming.load(Ordering::Relaxed) { "streaming" } else { "idle     " },
            peaks.join(" "),
            stats.quantum.load(Ordering::Relaxed),
            stats.queued.load(Ordering::Relaxed),
            stats.underruns.load(Ordering::Relaxed),
            stats.overruns.load(Ordering::Relaxed),
            stats.error().map(|e| format!(" | {e}")).unwrap_or_default(),
        );
        if seconds.is_some_and(|s| start.elapsed().as_secs() >= s) {
            return Ok(());
        }
    }
}

fn render(input: &Path, output: &Path, controls: &ControlArgs, buffer_frames: usize) -> Result<()> {
    if buffer_frames == 0 {
        bail!("--buffer_frames must be at least 1");
    }
    let (spec, mut samples) = read_wav(input)?;
    let channels = spec.channels as usize;
    let settings = controls.to_settings()?;
    let mut engine = Engine::with_channels(spec.sample_rate as f64, channels, settings);
    for chunk in samples.chunks_mut(buffer_frames * channels) {
        engine.process(chunk);
    }

    let out_spec = hound::WavSpec {
        channels: spec.channels,
        sample_rate: spec.sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(output, out_spec)
        .with_context(|| format!("cannot create {}", output.display()))?;
    for s in &samples {
        writer.write_sample(*s)?;
    }
    writer.finalize()?;

    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    eprintln!(
        "{} -> {}: {} frames, {} ch at {} Hz, output peak {:.2} dBFS",
        input.display(),
        output.display(),
        samples.len() / channels,
        channels,
        spec.sample_rate,
        20.0 * peak.max(1e-12).log10()
    );
    Ok(())
}

/// Reads a WAV file as interleaved f32 in -1..1.
fn read_wav(path: &Path) -> Result<(hound::WavSpec, Vec<f32>)> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect::<Result<_, _>>()?
        }
    };
    if !(1..=tonelift_dsp::MAX_CHANNELS as u16).contains(&spec.channels) {
        bail!("{} has {} channels; at most {} are supported", path.display(), spec.channels, tonelift_dsp::MAX_CHANNELS);
    }
    Ok((spec, samples))
}
