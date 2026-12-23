// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// PipeWire backend, built like PipeWire's own module-loopback:
//
//   apps -> [tonelift_sink]  capture stream with media.class=Audio/Sink (a virtual device)
//                |  Engine::process, in place
//                v
//             queue      a few ms of processed audio
//                |
//           [tonelift_output]  playback stream targeting the real device
//
// Both streams share node.group (so one driver clocks them: no drift) and node.link-group
// (so the session manager never links tonelift_output back into tonelift_sink).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{Context, Result, anyhow, bail};
use tonelift_dsp::{Engine, Settings};
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use spa::pod::Pod;

use crate::devices::{output_stream_name, sink_name};
use crate::layout::ChannelLayout;

/// Most audio we hold between the two streams before dropping the oldest (about 85 ms).
const MAX_QUEUE_FRAMES: usize = 4096;
/// Samples of post-processing mono audio buffered for the spectrum display.
pub const SPECTRUM_CAPACITY: usize = 1 << 15;
const MAX_CHANNELS: usize = tonelift_dsp::MAX_CHANNELS;

#[derive(Clone, Debug)]
pub struct Config {
    /// Name of the real output device (a sink name from [`crate::devices::list_sinks`]).
    pub output: String,
    pub sample_rate: u32,
    /// Requested quantum in frames (node.latency).
    pub latency_frames: u32,
    /// Channels of the virtual sink and of the processing.
    pub layout: ChannelLayout,
    /// Run as a WirePlumber smart filter: the session manager puts Tonelift between apps
    /// and the default device, which stays the default (so volume controls keep working
    /// on it), and the output follows the default device. Otherwise the output plays to
    /// `output` and the sink is an ordinary virtual device (used without routing).
    pub smart_filter: bool,
    /// For a smart filter: whether it starts enabled (power on).
    pub filter_enabled: bool,
}

impl Config {
    pub fn new(output: String, layout: ChannelLayout) -> Self {
        Config { output, sample_rate: 48000, latency_frames: 512, layout, smart_filter: false, filter_enabled: true }
    }
}

/// Counters the UI can read at any time without locking.
#[derive(Default)]
pub struct Stats {
    /// Both streams are connected and streaming.
    pub streaming: AtomicBool,
    /// Times the output ran dry after audio had been flowing.
    pub underruns: AtomicU64,
    /// Times processed audio had to be dropped because the queue was full.
    pub overruns: AtomicU64,
    /// Frames in the most recent capture buffer.
    pub quantum: AtomicU32,
    /// Frames waiting between the streams after the most recent playback buffer.
    pub queued: AtomicU32,
    /// The connection to PipeWire is gone (PipeWire stopped or restarted). The pipeline
    /// is dead and must be built again on a new connection.
    pub lost: AtomicBool,
    peaks: [AtomicU32; MAX_CHANNELS],
    leveling_gain: AtomicU32,
    boost_gain: AtomicU32,
    error: Mutex<Option<String>>,
}

fn store(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed);
}
fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

impl Stats {
    /// Output peak level of the last buffer, per channel in the sink's order (linear).
    pub fn peaks(&self, channels: usize) -> Vec<f32> {
        self.peaks[..channels.min(MAX_CHANNELS)].iter().map(load).collect()
    }
    pub fn leveling_gain(&self) -> f32 {
        load(&self.leveling_gain)
    }
    pub fn boost_gain(&self) -> f32 {
        load(&self.boost_gain)
    }
    pub fn error(&self) -> Option<String> {
        self.error.lock().ok()?.clone()
    }
    fn set_error(&self, e: impl Into<String>) {
        if let Ok(mut g) = self.error.lock() {
            *g = Some(e.into());
        }
    }
}

enum Cmd {
    Settings(Box<Settings>),
    Quit,
}

/// A running audio pipeline. Dropping it tears the streams down.
pub struct Backend {
    tx: pw::channel::Sender<Cmd>,
    thread: Option<JoinHandle<()>>,
    stats: Arc<Stats>,
    spectrum: Option<rtrb::Consumer<f32>>,
}

impl Backend {
    /// Creates the virtual sink and the output stream, and starts processing.
    pub fn start(config: Config, settings: Settings) -> Result<Self> {
        let (tx, rx) = pw::channel::channel::<Cmd>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let stats = Arc::new(Stats::default());
        let (spec_tx, spec_rx) = rtrb::RingBuffer::new(SPECTRUM_CAPACITY);
        let thread_stats = stats.clone();
        let thread = std::thread::Builder::new()
            .name("tonelift-pipewire".into())
            .spawn(move || {
                if let Err(e) = run(config, settings, rx, thread_stats, spec_tx, &ready_tx) {
                    let _ = ready_tx.send(Err(format!("{e:#}")));
                }
            })
            .context("cannot start the audio thread")?;
        match ready_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = thread.join();
                bail!(e);
            }
            Err(_) => bail!("the audio thread exited during start-up"),
        }
        Ok(Backend { tx, thread: Some(thread), stats, spectrum: Some(spec_rx) })
    }

    pub fn set_settings(&self, settings: Settings) {
        let _ = self.tx.send(Cmd::Settings(Box::new(settings)));
    }

    pub fn stats(&self) -> &Arc<Stats> {
        &self.stats
    }

    /// The pipeline has stopped for good: PipeWire went away, or the audio thread ended.
    pub fn is_lost(&self) -> bool {
        self.stats.lost.load(Ordering::Relaxed) || self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    /// Hands over the stream of processed mono samples for a spectrum display (once).
    pub fn take_spectrum(&mut self) -> Option<rtrb::Consumer<f32>> {
        self.spectrum.take()
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Everything the two process callbacks share.
struct State {
    engine: Engine,
    queue: VecDeque<f32>,
    scratch: Vec<f32>,
    spectrum: rtrb::Producer<f32>,
    /// Output is playing queued audio (false until the queue first holds a full buffer).
    primed: bool,
}

fn format_param(rate: u32, layout: &ChannelLayout) -> Result<Vec<u8>> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(rate);
    info.set_channels(layout.channels() as u32);
    let mut position = [0u32; spa::sys::SPA_AUDIO_MAX_CHANNELS as usize];
    for (slot, p) in position.iter_mut().zip(layout.positions()) {
        *slot = p.spa();
    }
    info.set_position(position);
    let obj = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: info.into(),
    };
    Ok(spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(obj),
    )
    .map_err(|e| anyhow!("cannot build the audio format: {e:?}"))?
    .0
    .into_inner())
}

fn run(
    config: Config,
    settings: Settings,
    rx: pw::channel::Receiver<Cmd>,
    stats: Arc<Stats>,
    spectrum: rtrb::Producer<f32>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) -> Result<()> {
    pw::init();
    let channels = config.layout.channels();
    let stride = channels * std::mem::size_of::<f32>();
    let positions = config.layout.property();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("PipeWire main loop")?;
    let context = pw::context::ContextRc::new(&mainloop, None).context("PipeWire context")?;
    let core = context.connect_rc(None).context("cannot connect to PipeWire; is it running?")?;
    // PipeWire going away (stopped, restarted, the session ending) arrives as an error on
    // the core. Without this the loop would keep running with dead streams.
    let _core_listener = core
        .add_listener_local()
        .error({
            let stats = stats.clone();
            let quit = mainloop.clone();
            move |id, _seq, res, message| {
                if id == pw::core::PW_ID_CORE && res == -EPIPE {
                    stats.streaming.store(false, Ordering::Relaxed);
                    stats.lost.store(true, Ordering::Relaxed);
                    stats.set_error(format!("lost the connection to PipeWire: {message}"));
                    quit.quit();
                }
            }
        })
        .register();

    let state = Arc::new(Mutex::new(State {
        engine: Engine::with_channels(config.sample_rate as f64, channels, settings),
        queue: VecDeque::with_capacity((MAX_QUEUE_FRAMES + 8192) * channels),
        scratch: Vec::with_capacity(8192 * channels),
        spectrum,
        primed: false,
    }));
    let latency = format!("{}/{}", config.latency_frames, config.sample_rate);
    let group = format!("tonelift-{}", std::process::id());

    // ---- Virtual sink: apps play into this --------------------------------------------
    let mut capture_props = properties! {
            "media.type" => "Audio",
            "media.class" => "Audio/Sink",
            "node.name" => sink_name(),
            "node.description" => "Tonelift Audio Enhancer",
            "node.latency" => latency.as_str(),
            "node.group" => group.as_str(),
            "node.link-group" => group.as_str(),
            "audio.channels" => channels.to_string().as_str(),
            "audio.position" => positions.as_str(),
            "application.name" => "Tonelift",
            // WirePlumber would otherwise restore volumes saved for an earlier layout.
            "state.restore-props" => "false",
    };
    if config.smart_filter {
        capture_props.insert("filter.smart", "true");
        capture_props.insert("filter.smart.name", sink_name());
        capture_props.insert("filter.smart.disabled", if config.filter_enabled { "false" } else { "true" });
    }
    let capture = pw::stream::StreamRc::new(core.clone(), "tonelift-sink", capture_props)?;
    let cap_state = state.clone();
    let cap_stats = stats.clone();
    let _capture_listener = capture
        .add_local_listener_with_user_data(())
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let (offset, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
            let Some(bytes) = data.data() else { return };
            let end = (offset + size).min(bytes.len());
            let bytes = &bytes[offset.min(end)..end];
            let Ok(mut guard) = cap_state.lock() else { return };
            let State { engine, queue, scratch, spectrum, .. } = &mut *guard;

            scratch.clear();
            scratch.extend(
                bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
            );
            scratch.truncate(scratch.len() / channels * channels);
            engine.process(scratch);
            let frames = scratch.len() / channels;

            let mut peaks = [0.0f32; MAX_CHANNELS];
            for f in scratch.chunks_exact(channels) {
                for (p, v) in peaks.iter_mut().zip(f) {
                    *p = p.max(v.abs());
                }
                // The spectrum follows the front pair.
                let _ = spectrum.push((f[0] + f[1]) * 0.5);
            }
            let excess = (queue.len() / channels + frames).saturating_sub(MAX_QUEUE_FRAMES);
            if excess > 0 {
                queue.drain(..(excess * channels).min(queue.len()));
                cap_stats.overruns.fetch_add(1, Ordering::Relaxed);
            }
            queue.extend(scratch.iter().copied());

            let m = engine.meters();
            for (a, p) in cap_stats.peaks.iter().zip(peaks) {
                store(a, p);
            }
            store(&cap_stats.leveling_gain, m.leveling_gain);
            store(&cap_stats.boost_gain, m.boost_gain);
            cap_stats.quantum.store(frames as u32, Ordering::Relaxed);
        })
        .register()?;

    // ---- Output stream: plays processed audio on the real device ----------------------
    let mut playback_props = properties! {
            "media.type" => "Audio",
            "media.category" => "Playback",
            "node.name" => output_stream_name(),
            "node.description" => "Tonelift output",
            "node.latency" => latency.as_str(),
            "node.group" => group.as_str(),
            "node.link-group" => group.as_str(),
            "audio.channels" => channels.to_string().as_str(),
            "audio.position" => positions.as_str(),
            "stream.dont-remix" => "true",
            "state.restore-props" => "false",
            "state.restore-target" => "false",
            "application.name" => "Tonelift",
    };
    // A smart filter's output follows the default device (the session manager links it);
    // otherwise it plays to the configured device.
    if !config.smart_filter {
        playback_props.insert("target.object", config.output.as_str());
    }
    let playback = pw::stream::StreamRc::new(core.clone(), "tonelift-output", playback_props)?;
    let play_state = state.clone();
    let play_stats = stats.clone();
    let _playback_listener = playback
        .add_local_listener_with_user_data(())
        .process(move |stream, _| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let requested = buffer.requested() as usize;
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let frames = match data.data() {
                None => 0,
                Some(out) => {
                    let capacity = out.len() / stride;
                    let Ok(mut s) = play_state.lock() else { return };
                    let quantum = (s.scratch.len() / channels).max(1);
                    let frames = if requested > 0 { requested } else { quantum }.min(capacity);
                    let available = s.queue.len() / channels;
                    if !s.primed && available >= frames {
                        s.primed = true;
                    }
                    let out = &mut out[..frames * stride];
                    if s.primed && available >= frames {
                        for (dst, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(s.queue.drain(..frames * channels)) {
                            dst.copy_from_slice(&v.to_le_bytes());
                        }
                    } else {
                        out.fill(0);
                        if s.primed {
                            s.primed = false;
                            play_stats.underruns.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    play_stats.queued.store((s.queue.len() / channels) as u32, Ordering::Relaxed);
                    frames
                }
            };
            let chunk = data.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = stride as i32;
            *chunk.size_mut() = (frames * stride) as u32;
        })
        .state_changed({
            let stats = stats.clone();
            move |_, _, _old, new| match new {
                pw::stream::StreamState::Streaming => stats.streaming.store(true, Ordering::Relaxed),
                pw::stream::StreamState::Error(e) => {
                    stats.streaming.store(false, Ordering::Relaxed);
                    stats.set_error(format!("output stream: {e}"));
                }
                _ => stats.streaming.store(false, Ordering::Relaxed),
            }
        })
        .register()?;

    let format = format_param(config.sample_rate, &config.layout)?;
    let flags = pw::stream::StreamFlags::AUTOCONNECT
        | pw::stream::StreamFlags::MAP_BUFFERS
        | pw::stream::StreamFlags::RT_PROCESS;
    capture
        .connect(
            spa::utils::Direction::Input,
            None,
            flags,
            &mut [Pod::from_bytes(&format).context("format pod")?],
        )
        .context("cannot create the virtual sink")?;
    playback
        .connect(
            spa::utils::Direction::Output,
            None,
            flags,
            &mut [Pod::from_bytes(&format).context("format pod")?],
        )
        .context("cannot create the output stream")?;

    let cmd_state = state.clone();
    let quit_loop = mainloop.clone();
    let _receiver = rx.attach(mainloop.loop_(), move |cmd| match cmd {
        Cmd::Settings(s) => {
            if let Ok(mut st) = cmd_state.lock() {
                st.engine.set_settings(*s);
            }
        }
        Cmd::Quit => quit_loop.quit(),
    });

    let _ = ready.send(Ok(()));
    mainloop.run();

    let _ = capture.disconnect();
    let _ = playback.disconnect();
    Ok(())
}

/// EPIPE (Linux): how PipeWire reports a broken connection on the core.
const EPIPE: i32 = 32;
