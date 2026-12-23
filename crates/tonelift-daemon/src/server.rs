// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The daemon's server. One thread owns the audio pipeline and the state; clients talk to
// it over the Unix socket:
//
//   accept thread ──> one thread per connection ──(request, reply channel)──> main loop
//                                                                          owns Audio + state
//
// Connection threads parse requests, answer spectrum requests themselves (each with its
// own analyzer, so FFTs stay off the main loop) and pass everything else to the main loop.
// A client can come and go at any time; the audio never depends on one being connected.
//
// Shutdown (a Stop request, or SIGTERM/SIGINT/SIGHUP in the real daemon) stops accepting,
// closes every connection and joins every thread, saves the state, and only then drops the
// audio pipeline, which hands system audio back to the device and removes the sink. The
// socket file goes last, so "socket gone" means "fully stopped".

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tonelift_dsp::Settings;
use tonelift_dsp::preset::Preset;

use serde_json::{Value, json};

use crate::audit::{Audit, ClientInfo, sound_diff};
use crate::protocol::{Device, PROTOCOL_VERSION, Reply, Request, Response, Sound, State, Status, Summary, same_sound};
use crate::spectrum::{Analyzer, History};
use crate::store::{Saved, Store};

/// Longest request line accepted (a Set request is about 1 kB).
const MAX_REQUEST_BYTES: u64 = 64 * 1024;
/// Most spectrum bands a client may ask for.
const MAX_SPECTRUM_BANDS: usize = 512;
/// How long the main loop sleeps when idle; also how often it collects spectrum samples.
const TICK: Duration = Duration::from_millis(20);
/// Changes are written to disk this long after the last one.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// Sound changes (slider drags) are written to the audit log once they have been still
/// this long, as one entry from the first old value to the last new one.
const SOUND_SETTLE: Duration = Duration::from_secs(1);

/// Live readings of the audio pipeline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioInfo {
    pub output: String,
    pub output_description: String,
    pub output_short: String,
    pub route: bool,
    pub layout: String,
    pub labels: Vec<String>,
    pub forced_channels: Option<usize>,
    pub rate: u32,
    pub quantum: u32,
    pub streaming: bool,
    pub peaks: Vec<f32>,
    pub leveling_gain: f32,
    pub boost_gain: f32,
    pub underruns: u64,
    pub overruns: u64,
    pub error: Option<String>,
}

/// The audio side of the daemon: the PipeWire pipeline, or a stand-in for tests.
pub trait Audio {
    /// Settings exactly as the engine should run them.
    fn set_settings(&mut self, engine: &Settings);
    /// Routes system audio through Tonelift (true) or to the device (false).
    fn set_routing(&mut self, through_tonelift: bool) -> Result<()>;
    fn set_output(&mut self, sink: &str) -> Result<()>;
    fn set_channels(&mut self, forced: Option<usize>) -> Result<()>;
    fn info(&self) -> AudioInfo;
    fn devices(&self) -> Result<Vec<Device>>;
    /// Hands every processed sample (front-pair mono) since the last call to `sink`.
    fn drain_spectrum(&mut self, sink: &mut dyn FnMut(f32));
    /// Called on every turn of the daemon's loop (about 50 times a second) to look after
    /// devices; it must return at once when nothing happened. `preferred` is the output
    /// the user chose. Returns what happened when the output changed.
    fn poll(&mut self, preferred: &str) -> Option<OutputEvent> {
        let _ = preferred;
        None
    }
    /// The pipeline is dead for good (PipeWire went away); the reason, if so. The daemon
    /// then stops with an error, so systemd can start it again on the new PipeWire and
    /// a daemon started by hand does not sit on its socket without audio.
    fn lost(&self) -> Option<String> {
        None
    }
}

/// The output changed without anyone asking through Tonelift.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputEvent {
    /// A line for the daemon's log.
    pub log: String,
    /// Who moved it: Tonelift itself, or the session manager (WirePlumber), which Tonelift followed.
    pub by: Mover,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mover {
    Daemon,
    SessionManager,
}

/// The daemon's socket, held for its whole life. Only one daemon can hold it: a lock
/// file next to the socket guarantees that, so a socket file left by a crash is
/// recognised as stale and replaced.
pub struct Bound {
    listener: UnixListener,
    path: PathBuf,
    _lock: std::fs::File,
}

#[derive(Debug)]
pub struct AlreadyRunning;

impl std::fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a Tonelift daemon is already running")
    }
}

impl std::error::Error for AlreadyRunning {}

/// Binds the daemon's socket. Fails with [`AlreadyRunning`] if another daemon holds it.
pub fn bind(path: &Path) -> Result<Bound> {
    check_socket_path(path)?;
    let dir = path.parent().context("socket path has no folder")?;
    if !dir.exists() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
    }
    check_private_dir(dir)?;
    let lock_path = path.with_extension("lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("cannot open {}", lock_path.display()))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Err(AlreadyRunning.into()),
        Err(std::fs::TryLockError::Error(e)) => return Err(e).context("cannot lock the daemon's lock file"),
    }
    // We hold the lock, so any socket file here is left over from a daemon that died.
    if path.exists() {
        std::fs::remove_file(path).with_context(|| format!("cannot remove stale {}", path.display()))?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("cannot listen on {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Bound { listener, path: path.to_path_buf(), _lock: lock })
}

/// The socket's folder must be ours, and nobody else may write to it: in a shared place
/// such as /tmp, someone else could otherwise have made it first, or replace the socket.
/// Tonelift makes its own folder 0700; an existing folder is checked, never changed.
pub fn check_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(dir).with_context(|| format!("cannot inspect {}", dir.display()))?;
    if !meta.is_dir() {
        bail!("{} is not a folder (a symlink?); refusing to put Tonelift's socket there", dir.display());
    }
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if meta.uid() != uid {
        bail!("{} belongs to uid {}, not to you; refusing to put Tonelift's socket there", dir.display(), meta.uid());
    }
    if meta.mode() & 0o022 != 0 {
        bail!("others can write to {} (mode {:o}); refusing to put Tonelift's socket there", dir.display(), meta.mode() & 0o777);
    }
    Ok(())
}

/// Unix socket paths are limited to 107 bytes (sun_path).
pub fn check_socket_path(path: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let len = path.as_os_str().as_bytes().len();
    if len > 107 {
        bail!("socket path {} is {len} bytes; Unix sockets allow at most 107 (set TONELIFT_SOCKET to a shorter one)", path.display());
    }
    Ok(())
}

impl Bound {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The user's state, and the audio it drives.
struct Core<A: Audio> {
    audio: A,
    store: Store,
    sound: Settings,
    preset: String,
    power: bool,
    bypass: bool,
    channels: Option<usize>,
    /// The output the user chose; the audio may be on another while it is missing.
    preferred_output: String,
    revision: u64,
    unsaved_since: Option<Instant>,
    started: Instant,
    /// `modified` for a revision: working it out reads the preset files.
    modified_cache: std::cell::Cell<Option<(u64, bool)>>,
    audit: Audit,
    /// A sound change still settling (a slider being dragged): who, and how it sounded
    /// before the first move.
    pending_sound: Option<PendingSound>,
}

struct PendingSound {
    client: Arc<ClientInfo>,
    before: Sound,
    preset_before: String,
    last: Instant,
}

impl<A: Audio> Core<A> {
    /// Settings as the engine runs them: A/B bypass turns everything off, and otherwise
    /// the EQ is always on, as in the FxSound app.
    fn engine_settings(&self) -> Settings {
        let mut s = self.sound.clone();
        s.power = !self.bypass;
        s.eq = !self.bypass;
        s
    }

    fn changed(&mut self) -> Reply {
        self.revision += 1;
        self.unsaved_since.get_or_insert_with(Instant::now);
        Reply::Done { revision: self.revision }
    }

    fn apply_sound(&mut self) {
        let s = self.engine_settings();
        self.audio.set_settings(&s);
    }

    fn saved(&self) -> Saved {
        Saved {
            version: 1,
            preset: self.preset.clone(),
            power: self.power,
            output: Some(self.preferred_output.clone()).filter(|o| !o.is_empty()),
            channels: self.channels,
            sound: Sound::from(&self.sound),
        }
    }

    fn save(&mut self) {
        if self.unsaved_since.take().is_some()
            && let Err(e) = self.store.save(&self.saved())
        {
            log(&format!("cannot save settings: {e:#}"));
        }
    }

    fn modified(&self) -> bool {
        if let Some((rev, m)) = self.modified_cache.get()
            && rev == self.revision
        {
            return m;
        }
        let m = match self.store.find_preset(&self.preset) {
            Some(p) => !same_sound(&p.apply(&self.sound), &self.sound),
            None => true,
        };
        self.modified_cache.set(Some((self.revision, m)));
        m
    }

    fn state(&self) -> State {
        State {
            revision: self.revision,
            sound: Sound::from(&self.sound),
            preset: self.preset.clone(),
            power: self.power,
            bypass: self.bypass,
            output: self.audio.info().output,
            channels: self.channels,
        }
    }

    fn status(&self) -> Status {
        let a = self.audio.info();
        Status {
            pid: std::process::id(),
            uptime_secs: self.started.elapsed().as_secs(),
            revision: self.revision,
            power: self.power,
            bypass: self.bypass,
            preset: self.preset.clone(),
            modified: self.modified(),
            output: a.output,
            output_description: a.output_description,
            output_short: a.output_short,
            route: a.route,
            layout: a.layout,
            labels: a.labels,
            forced_channels: self.channels,
            rate: a.rate,
            quantum: a.quantum,
            streaming: a.streaming,
            peaks: a.peaks,
            leveling_gain: a.leveling_gain,
            boost_gain: a.boost_gain,
            underruns: a.underruns,
            overruns: a.overruns,
            error: a.error,
            systemd: under_systemd(),
        }
    }

    fn summary(&self) -> Summary {
        let a = self.audio.info();
        Summary {
            pid: std::process::id(),
            power: self.power,
            bypass: self.bypass,
            route: a.route,
            preset: self.preset.clone(),
            modified: self.modified(),
            output: a.output,
            output_description: a.output_description,
            output_short: a.output_short,
            channels: a.labels.len(),
            layout: a.layout,
            forced_channels: self.channels,
            streaming: a.streaming,
            error: a.error,
            systemd: under_systemd(),
        }
    }

    /// Writes a settled sound change to the audit log (all of it, with `now`).
    fn flush_sound(&mut self, now: bool) {
        let settled = self.pending_sound.as_ref().is_some_and(|p| now || p.last.elapsed() >= SOUND_SETTLE);
        if !settled {
            return;
        }
        let p = self.pending_sound.take().expect("checked");
        let after = Sound::from(&self.sound);
        let mut diff = sound_diff(&p.before, &after);
        if p.preset_before != self.preset {
            diff.insert("preset".into(), json!([p.preset_before, self.preset]));
        }
        if diff.is_empty() {
            return; // moved and put back: nothing changed
        }
        let old: serde_json::Map<String, Value> = diff.iter().map(|(k, v)| (k.clone(), v[0].clone())).collect();
        let new: serde_json::Map<String, Value> = diff.iter().map(|(k, v)| (k.clone(), v[1].clone())).collect();
        self.audit.record(&p.client, "sound", Value::Object(old), Value::Object(new), None);
    }

    /// Handles a request from `client`, writing changes (and refused changes) to the
    /// audit log.
    fn handle_from(&mut self, req: Request, client: &Arc<ClientInfo>) -> Result<Reply> {
        // (change, old value, requested value) for requests that change something.
        let change: Option<(&str, Value, Value)> = match &req {
            Request::Power { on } => Some(("power", json!(self.power), json!(on))),
            Request::Bypass { on } => Some(("bypass", json!(self.bypass), json!(on))),
            Request::Output { sink } => Some(("output", json!(self.audio.info().output), json!(sink))),
            Request::Channels { channels } => Some(("channels", json!(self.channels), json!(channels))),
            Request::LoadPreset { name } => Some(("load_preset", json!(self.preset), json!(name))),
            Request::SavePreset { name, overwrite } => {
                Some(("save_preset", Value::Null, json!({ "name": name.trim(), "overwrite": overwrite })))
            }
            Request::DeletePreset { name } => Some(("delete_preset", json!(name), Value::Null)),
            _ => None,
        };
        if let Request::Set { .. } = &req {
            // Another client's drag in progress is written out first, as its own entry.
            if self.pending_sound.as_ref().is_some_and(|p| p.client != *client) {
                self.flush_sound(true);
            }
            let before = Sound::from(&self.sound);
            let preset_before = self.preset.clone();
            let result = self.handle(req);
            match &result {
                Ok(_) => {
                    let p = self.pending_sound.get_or_insert_with(|| PendingSound {
                        client: client.clone(),
                        before,
                        preset_before,
                        last: Instant::now(),
                    });
                    p.last = Instant::now();
                }
                Err(e) => self.audit.record(client, "sound", Value::Null, Value::Null, Some(format!("{e:#}"))),
            }
            return result;
        }
        let result = self.handle(req);
        if let Some((what, old, requested)) = change {
            match &result {
                Err(e) => self.audit.record(client, what, old, requested, Some(format!("{e:#}"))),
                Ok(_) => {
                    let new = match what {
                        "load_preset" => json!(self.preset),
                        _ => requested,
                    };
                    if old != new || what.ends_with("_preset") {
                        self.audit.record(client, what, old, new, None);
                    }
                }
            }
        }
        result
    }

    fn handle(&mut self, req: Request) -> Result<Reply> {
        Ok(match req {
            Request::Hello => Reply::Hello { version: PROTOCOL_VERSION, pid: std::process::id() },
            Request::Status => Reply::Status(self.status()),
            Request::Get => Reply::State(self.state()),
            Request::Set { sound, preset } => {
                self.sound = sound.to_settings().map_err(anyhow::Error::msg)?;
                if let Some(p) = preset {
                    self.preset = p;
                }
                self.apply_sound();
                self.changed()
            }
            Request::Power { on } => {
                self.audio.set_routing(on)?;
                self.power = on;
                self.changed()
            }
            Request::Bypass { on } => {
                self.bypass = on;
                self.apply_sound();
                // A/B is a momentary comparison: it is not saved.
                self.revision += 1;
                Reply::Done { revision: self.revision }
            }
            Request::Output { sink } => {
                if !self.audio.devices()?.iter().any(|d| d.name == sink) {
                    bail!("no output device named {sink:?}");
                }
                self.audio.set_output(&sink)?;
                self.preferred_output = sink;
                self.changed()
            }
            Request::Channels { channels } => {
                if let Some(n) = channels
                    && !tonelift_audio::SINK_CHANNEL_COUNTS.contains(&n)
                {
                    bail!("channels must be one of {:?}", tonelift_audio::SINK_CHANNEL_COUNTS);
                }
                self.audio.set_channels(channels)?;
                self.channels = channels;
                self.changed()
            }
            Request::Devices => Reply::Devices { devices: self.audio.devices()? },
            Request::Presets => Reply::Presets { presets: self.store.preset_infos() },
            Request::LoadPreset { name } => {
                let p: Preset = self.store.find_preset(&name).with_context(|| format!("no preset named {name:?}"))?;
                self.sound = p.apply(&self.sound);
                self.preset = p.name;
                self.apply_sound();
                self.changed()
            }
            Request::SavePreset { name, overwrite } => {
                let updating_current = name.trim().eq_ignore_ascii_case(&self.preset);
                if !overwrite && !updating_current && self.store.user_preset_exists(&name) {
                    bail!("a preset named {:?} already exists; replace it explicitly", name.trim());
                }
                self.store.save_preset(&name, &self.sound)?;
                self.preset = name.trim().to_string();
                self.changed()
            }
            Request::DeletePreset { name } => {
                self.store.delete_preset(&name)?;
                self.changed()
            }
            Request::Spectrum { .. } | Request::Stop | Request::Subscribe => bail!("handled elsewhere"),
        })
    }
}

/// What a daemon starts from.
pub struct Startup {
    pub saved: Saved,
    /// The output the user prefers (the audio may already be on a fallback).
    pub preferred_output: String,
    /// Where the audit log goes; None keeps no audit log.
    pub audit_log: Option<PathBuf>,
}

struct Job {
    request: Request,
    reply: mpsc::Sender<Response>,
    client: Arc<ClientInfo>,
}

/// Connections that are open, so shutdown can close them and wait for their threads.
#[derive(Default)]
struct Connections {
    open: Vec<(u64, UnixStream)>,
    threads: Vec<JoinHandle<()>>,
    next_id: u64,
}

/// Runs the daemon until a Stop request arrives or `stop` is set. `audio` must already be
/// running with the settings in `startup`.
pub fn serve<A: Audio>(bound: Bound, audio: A, store: Store, startup: Startup, stop: Arc<AtomicBool>) -> Result<()> {
    let saved = startup.saved;
    let sound = saved.sound.to_settings().map_err(anyhow::Error::msg)?;
    let mut core = Core {
        audio,
        store,
        sound,
        preset: saved.preset,
        power: saved.power,
        bypass: false,
        channels: saved.channels,
        preferred_output: startup.preferred_output,
        revision: 1,
        unsaved_since: None,
        started: Instant::now(),
        modified_cache: Default::default(),
        audit: Audit::start(startup.audit_log),
        pending_sound: None,
    };
    core.apply_sound();

    let (tx, rx) = mpsc::channel::<Job>();
    let history = Arc::new(Mutex::new(History::default()));
    let connections = Arc::new(Mutex::new(Connections::default()));
    let accept = {
        let listener = bound.listener.try_clone()?;
        let (stop, history, connections) = (stop.clone(), history.clone(), connections.clone());
        std::thread::Builder::new()
            .name("tonelift-accept".into())
            .spawn(move || accept_loop(listener, tx, history, connections, stop))?
    };

    log(&format!("listening on {}", bound.path().display()));
    let daemon = Arc::new(ClientInfo::daemon());
    let session_manager = Arc::new(ClientInfo::session_manager());
    {
        let a = core.audio.info();
        core.audit.record(
            &daemon,
            "start",
            json!("stopped"),
            json!({ "output": a.output, "layout": a.layout, "power": core.power }),
            None,
        );
    }
    // Status subscribers, and the summary they were last sent.
    let mut subscribers: Vec<mpsc::Sender<Response>> = Vec::new();
    let mut failure: Option<String> = None;
    let mut last_summary: Option<Summary> = None;
    loop {
        match rx.recv_timeout(TICK) {
            Ok(Job { request: Request::Stop, client, .. }) => {
                log(&format!("stop requested by {}", client.describe()));
                core.audit.record(&client, "stop", json!("running"), json!("stopped"), None);
                break;
            }
            Ok(Job { request: Request::Subscribe, reply, .. }) => {
                let s = core.summary();
                if reply.send(Response::Ok(Reply::Summary(s.clone()))).is_ok() {
                    subscribers.push(reply);
                }
                last_summary = Some(s);
            }
            Ok(job) => {
                let response = match core.handle_from(job.request, &job.client) {
                    Ok(r) => Response::Ok(r),
                    Err(e) => Response::Error(format!("{e:#}")),
                };
                let _ = job.reply.send(response);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if stop.load(Ordering::Relaxed) {
            log("signal received");
            core.audit.record(&daemon, "stop", json!("running"), json!("stopped (signal)"), None);
            break;
        }
        if let Some(why) = core.audio.lost() {
            log(&format!("audio pipeline lost: {why}"));
            core.audit.record(&daemon, "stop", json!("running"), json!(format!("stopped (audio pipeline lost: {why})")), None);
            failure = Some(why);
            break;
        }
        if let Ok(mut h) = history.lock() {
            core.audio.drain_spectrum(&mut |s| h.push(s));
        }
        let before = core.audio.info().output;
        if let Some(event) = core.audio.poll(&core.preferred_output) {
            log(&event.log);
            let after = core.audio.info().output;
            if after != before {
                let who = match event.by {
                    Mover::Daemon => &daemon,
                    Mover::SessionManager => &session_manager,
                };
                core.audit.record(who, "output", json!(before), json!(after), None);
            }
            core.revision += 1;
        }
        core.flush_sound(false);
        if core.unsaved_since.is_some_and(|t| t.elapsed() >= SAVE_DELAY) {
            core.save();
        }
        // Push a new summary to subscribers only when it differs from the last one.
        if !subscribers.is_empty() {
            let s = core.summary();
            if last_summary.as_ref() != Some(&s) {
                subscribers.retain(|tx| tx.send(Response::Ok(Reply::Summary(s.clone()))).is_ok());
                last_summary = Some(s);
            }
        }
    }
    // Subscriber connections end when their channel closes.
    drop(subscribers);

    // Shutdown: stop accepting, close every connection, wait for every thread.
    stop.store(true, Ordering::Relaxed);
    let _ = UnixStream::connect(bound.path()); // wakes the accept thread
    let _ = accept.join();
    drop(rx); // pending requests fail instead of waiting
    let threads = {
        let mut c = connections.lock().unwrap_or_else(|e| e.into_inner());
        for (_, s) in &c.open {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        std::mem::take(&mut c.threads)
    };
    for t in threads {
        let _ = t.join();
    }
    core.flush_sound(true);
    core.save();
    core.audit.close(Duration::from_millis(500));
    drop(core); // tears the audio down: system audio goes back to the device
    drop(bound); // removes the socket
    match failure {
        None => {
            log("stopped");
            Ok(())
        }
        Some(why) => {
            log("stopped because the audio pipeline was lost");
            Err(anyhow::anyhow!("the audio pipeline was lost: {why}"))
        }
    }
}

fn accept_loop(
    listener: UnixListener,
    tx: mpsc::Sender<Job>,
    history: Arc<Mutex<History>>,
    connections: Arc<Mutex<Connections>>,
    stop: Arc<AtomicBool>,
) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = stream else { continue };
        // Who is on the other end, from the kernel. The folder already keeps other users
        // out; refusing them here is a second lock on the door.
        let Some(client) = ClientInfo::of(&stream) else { continue };
        // SAFETY: getuid has no preconditions.
        if client.uid != unsafe { libc::getuid() } {
            continue;
        }
        let client = Arc::new(client);
        let Ok(clone) = stream.try_clone() else { continue };
        let mut c = connections.lock().unwrap_or_else(|e| e.into_inner());
        // Forget threads that have finished, so a long-lived daemon does not pile them up.
        let (done, running): (Vec<_>, Vec<_>) = std::mem::take(&mut c.threads).into_iter().partition(|t| t.is_finished());
        c.threads = running;
        for t in done {
            let _ = t.join();
        }
        let id = c.next_id;
        c.next_id += 1;
        c.open.push((id, clone));
        let (tx, history, conns) = (tx.clone(), history.clone(), connections.clone());
        let spawned = std::thread::Builder::new().name("tonelift-client".into()).spawn(move || {
            connection(stream, tx, history, client);
            conns.lock().unwrap_or_else(|e| e.into_inner()).open.retain(|(i, _)| *i != id);
        });
        match spawned {
            Ok(t) => c.threads.push(t),
            Err(_) => c.open.retain(|(i, _)| *i != id),
        }
    }
}

/// Serves one client until it disconnects.
fn connection(stream: UnixStream, tx: mpsc::Sender<Job>, history: Arc<Mutex<History>>, client: Arc<ClientInfo>) {
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    let mut analyzer: Option<Analyzer> = None;
    let mut line = String::new();
    loop {
        line.clear();
        match (&mut reader).take(MAX_REQUEST_BYTES).read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if !line.ends_with('\n') {
            let _ = send(&mut writer, &Response::Error("request too long".into()));
            return;
        }
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Err(e) => Response::Error(format!("bad request: {e}")),
            Ok(Request::Spectrum { bands }) => {
                let samples = history.lock().map(|h| h.ordered()).unwrap_or_default();
                let a = analyzer.get_or_insert_with(|| Analyzer::new(48000.0));
                a.load(&samples);
                Response::Ok(Reply::Spectrum { levels: a.bands(bands.min(MAX_SPECTRUM_BANDS)).to_vec() })
            }
            Ok(Request::Stop) => {
                // Answer first: the main loop closes every connection as it stops.
                let _ = send(&mut writer, &Response::Ok(Reply::Done { revision: 0 }));
                let (reply, _) = mpsc::channel();
                let _ = tx.send(Job { request: Request::Stop, reply, client });
                return;
            }
            Ok(Request::Subscribe) => {
                let (reply, updates) = mpsc::channel();
                if tx.send(Job { request: Request::Subscribe, reply, client }).is_ok() {
                    stream_updates(&mut writer, &updates);
                }
                return;
            }
            Ok(request) => {
                let (reply, wait) = mpsc::channel();
                if tx.send(Job { request, reply, client: client.clone() }).is_err() {
                    return;
                }
                match wait.recv() {
                    Ok(r) => r,
                    Err(_) => return, // shutting down
                }
            }
        };
        if send(&mut writer, &response).is_err() {
            return;
        }
    }
}

/// Forwards summaries to a subscriber until either side goes away. A subscriber that
/// disconnects is noticed within a second, even when nothing changes.
fn stream_updates(writer: &mut UnixStream, updates: &mpsc::Receiver<Response>) {
    loop {
        match updates.recv_timeout(Duration::from_secs(1)) {
            Ok(r) => {
                if send(writer, &r).is_err() {
                    return;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if peer_closed(writer) {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return, // the daemon is stopping
        }
    }
}

/// The client closed its end (checked without blocking and without consuming data).
fn peer_closed(stream: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut byte = 0u8;
    // SAFETY: a one-byte peek into a valid buffer on an open socket.
    let n = unsafe {
        libc::recv(stream.as_raw_fd(), (&mut byte as *mut u8).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT)
    };
    if n == 0 {
        return true; // orderly shutdown
    }
    if n < 0 {
        let e = std::io::Error::last_os_error();
        return !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted);
    }
    // A subscriber sent something; requests are not taken in this mode, so drop it.
    // SAFETY: as above, without MSG_PEEK.
    unsafe { libc::recv(stream.as_raw_fd(), (&mut byte as *mut u8).cast(), 1, libc::MSG_DONTWAIT) };
    false
}

/// The daemon was started by its systemd unit (which sets TONELIFT_SYSTEMD=1).
pub fn under_systemd() -> bool {
    std::env::var_os("TONELIFT_SYSTEMD").is_some_and(|v| v == "1")
}

fn send(w: &mut UnixStream, r: &Response) -> std::io::Result<()> {
    let mut text = serde_json::to_string(r).map_err(std::io::Error::other)?;
    text.push('\n');
    w.write_all(text.as_bytes())
}

/// The daemon logs to stderr: the journal under systemd, the log file under `tlift start`.
pub fn log(msg: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    eprintln!("{h:02}:{m:02}:{s:02} UTC tonelift-daemon[{}]: {msg}", std::process::id());
}
