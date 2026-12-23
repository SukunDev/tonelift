// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Test support, used by this crate's tests and the CLI's: the daemon's server on a socket
// in a folder of the test's choosing, with a stand-in for the audio pipeline that records
// what it was told. Not part of Tonelift's interface.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;
use crate::protocol::Device;
use crate::server::{self, Audio, AudioInfo, Startup};
use crate::store::Store;
use crate::Client;
use tonelift_dsp::Settings;

/// What the stand-in audio was told, for the tests to check.
#[derive(Default)]
pub struct Fake {
    pub engine: Option<Settings>,
    pub routed: bool,
    pub output: String,
    pub channels: Option<usize>,
    /// Samples handed to the spectrum on the next drain.
    pub pending: Vec<f32>,
    /// The pipeline was torn down.
    pub dropped: bool,
    /// What `info` reports as streaming.
    pub streaming: bool,
    /// Set to make the pipeline "die".
    pub lost: Option<String>,
    /// The settings file existed when the pipeline was torn down.
    pub saved_before_drop: bool,
    pub settings_file: PathBuf,
}

pub struct FakeAudio(Arc<Mutex<Fake>>);

impl Drop for FakeAudio {
    fn drop(&mut self) {
        let mut f = self.0.lock().unwrap();
        f.dropped = true;
        f.saved_before_drop = f.settings_file.exists();
    }
}

const DEVICES: [(&str, &str); 2] = [("hp", "stereo"), ("av", "5.1")];

impl Audio for FakeAudio {
    fn set_settings(&mut self, engine: &Settings) {
        self.0.lock().unwrap().engine = Some(engine.clone());
    }
    fn set_routing(&mut self, through_tonelift: bool) -> Result<()> {
        self.0.lock().unwrap().routed = through_tonelift;
        Ok(())
    }
    fn set_output(&mut self, sink: &str) -> Result<()> {
        self.0.lock().unwrap().output = sink.into();
        Ok(())
    }
    fn set_channels(&mut self, forced: Option<usize>) -> Result<()> {
        self.0.lock().unwrap().channels = forced;
        Ok(())
    }
    fn info(&self) -> AudioInfo {
        let f = self.0.lock().unwrap();
        let device = DEVICES.iter().find(|d| d.0 == f.output).map_or("stereo", |d| d.1);
        let layout = match f.channels {
            Some(6) => "5.1",
            Some(8) => "7.1",
            Some(4) => "quad",
            Some(_) => "stereo",
            None => device,
        };
        let labels = match layout {
            "5.1" => "L R C Sub RL RR",
            "7.1" => "L R C Sub RL RR SL SR",
            "quad" => "L R RL RR",
            _ => "L R",
        };
        AudioInfo {
            output: f.output.clone(),
            output_description: format!("Test {}", f.output),
            output_short: f.output.clone(),
            layout: layout.into(),
            labels: labels.split(' ').map(String::from).collect(),
            rate: 48000,
            route: true,
            streaming: f.streaming,
            ..Default::default()
        }
    }
    fn devices(&self) -> Result<Vec<Device>> {
        Ok(DEVICES
            .iter()
            .map(|(n, l)| Device { name: n.to_string(), description: n.to_string(), short_name: n.to_string(), layout: l.to_string() })
            .collect())
    }
    fn lost(&self) -> Option<String> {
        self.0.lock().unwrap().lost.clone()
    }
    fn drain_spectrum(&mut self, sink: &mut dyn FnMut(f32)) {
        for s in std::mem::take(&mut self.0.lock().unwrap().pending) {
            sink(s);
        }
    }
}

/// A daemon serving on a socket in its own temporary folder.
pub struct Daemon {
    pub dir: PathBuf,
    pub socket: PathBuf,
    pub stop: Arc<AtomicBool>,
    pub thread: Option<JoinHandle<Result<()>>>,
    pub fake: Arc<Mutex<Fake>>,
}

impl Daemon {
    pub fn start(dir: &Path) -> Daemon {
        Self::start_with_audit(dir, Some(dir.join("audit.log")))
    }

    /// Like `start`, with the audit log somewhere else (or nowhere).
    pub fn start_with_audit(dir: &Path, audit_log: Option<PathBuf>) -> Daemon {
        let socket = dir.join("run/daemon.sock");
        let store = Store::new(dir.join("config"));
        let (saved, problem) = store.load();
        assert_eq!(problem, None);
        let fake = Arc::new(Mutex::new(Fake {
            output: saved.output.clone().unwrap_or_else(|| "hp".into()),
            routed: saved.power,
            channels: saved.channels,
            settings_file: store.settings_path(),
            ..Default::default()
        }));
        let bound = server::bind(&socket).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let audio = FakeAudio(fake.clone());
        let preferred_output = fake.lock().unwrap().output.clone();
        let stop2 = stop.clone();
        let thread = std::thread::spawn(move || server::serve(bound, audio, store, Startup { saved, preferred_output, audit_log }, stop2));
        Daemon { dir: dir.to_path_buf(), socket, stop, thread: Some(thread), fake }
    }

    pub fn client(&self) -> Client {
        Client::connect(&self.socket).unwrap()
    }

    /// Waits for the server to finish (after Stop or the stop flag).
    pub fn join(&mut self) {
        self.thread.take().unwrap().join().unwrap().unwrap();
    }

    /// Waits for the server to finish and returns how it ended.
    pub fn join_result(&mut self) -> Result<()> {
        self.thread.take().unwrap().join().unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(t) = self.thread.take() {
            self.stop.store(true, Ordering::Relaxed);
            let _ = t.join();
        }
    }
}

pub fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let since = Instant::now();
    while !cond() {
        assert!(since.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn tasks() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}


/// The audit log's entries so far, waiting until there are at least `n` (the writer runs
/// on its own thread).
pub fn audit_entries(path: &Path, n: usize) -> Vec<serde_json::Value> {
    let since = Instant::now();
    loop {
        if n == 0 {
            return std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
        }
        let entries: Vec<serde_json::Value> = std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if entries.len() >= n || since.elapsed() > Duration::from_secs(5) {
            return entries;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The audit log's entries other than the daemon's own start, waiting for at least `n`.
pub fn audit_changes(path: &Path, n: usize) -> Vec<serde_json::Value> {
    let since = Instant::now();
    loop {
        let entries: Vec<serde_json::Value> =
            audit_entries(path, 0).into_iter().filter(|e| e["change"] != "start").collect();
        if entries.len() >= n || since.elapsed() > Duration::from_secs(5) {
            return entries;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
