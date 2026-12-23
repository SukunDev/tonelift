// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The real daemon on the real PipeWire, driven through the `tlift` binary: start, status,
// set, restart, stop, signals, device layouts, and that nothing is left behind.
//
// It is silent and leaves the user's audio alone: Tonelift plays to null sinks made for the
// test, never manages the default output (--no_route), and runs as a separate instance
// (TONELIFT_INSTANCE) with its own socket and config, so it cannot meet a real Tonelift.
// Without PipeWire (no `pactl`), the test is skipped.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use tonelift_daemon::store::Store;
use serde_json::Value;

struct Env {
    dir: tempfile::TempDir,
    instance: String,
    modules: Vec<String>,
}

impl Env {
    fn socket(&self) -> PathBuf {
        self.dir.path().join("run/daemon.sock")
    }
    fn config(&self) -> PathBuf {
        self.dir.path().join("config")
    }
    fn sink(&self) -> String {
        format!("tonelift_sink_{}", self.instance)
    }
    fn stream(&self) -> String {
        format!("tonelift_output_{}", self.instance)
    }
    fn null(&self, kind: &str) -> String {
        // Fixed names: WirePlumber keeps a record per sink name, so names that change
        // every run would pile up in ~/.local/state/wireplumber.
        format!("tonelift_test_lc_{kind}")
    }

    fn tlift(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tlift"))
            .args(args)
            .env("TONELIFT_SOCKET", self.socket())
            .env("TONELIFT_CONFIG_DIR", self.config())
            .env("TONELIFT_LOG", self.dir.path().join("daemon.log"))
            .env("TONELIFT_INSTANCE", &self.instance)
            .output()
            .unwrap()
    }

    /// Runs Tonelift and expects success; returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.tlift(args);
        assert!(
            out.status.success(),
            "Tonelift {args:?} failed ({}):\n{}{}\nlog:\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
            std::fs::read_to_string(self.dir.path().join("daemon.log")).unwrap_or_default()
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.ok(&["status", "--json"])).unwrap()
    }

    fn add_null_sink(&mut self, kind: &str, channel_map: &str) {
        let channels = channel_map.split(',').count();
        let name = self.null(kind);
        let out = pactl(&[
            "load-module",
            "module-null-sink",
            &format!("sink_name={name}"),
            &format!("channels={channels}"),
            &format!("channel_map={channel_map}"),
            "rate=48000",
            // ...and this asks it not to keep one at all.
            "sink_properties=state.restore-props=false",
        ]);
        self.modules.push(out.trim().to_string());
        wait_until(&format!("{name} to appear"), || sinks().iter().any(|s| s == &name));
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.tlift(&["stop"]);
        for m in &self.modules {
            let _ = Command::new("pactl").args(["unload-module", m]).output();
        }
    }
}

fn pactl(args: &[&str]) -> String {
    let out = Command::new("pactl").args(args).output().unwrap();
    assert!(out.status.success(), "pactl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn names(kind: &str) -> Vec<String> {
    let json: Value = serde_json::from_str(&pactl(&["-f", "json", "list", kind])).unwrap();
    json.as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v["name"].as_str().or(v["properties"]["node.name"].as_str()).map(String::from))
        .collect()
}

fn sinks() -> Vec<String> {
    names("sinks")
}

fn sink_inputs() -> Vec<String> {
    names("sink-inputs")
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let since = Instant::now();
    while !cond() {
        assert!(since.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn count(dir: &str) -> usize {
    std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0)
}

fn alive(pid: u64) -> bool {
    tonelift_daemon::launch::process_alive(pid as u32)
}

/// A 3-second tone on every channel, to play into Tonelift.
fn tone(path: &Path, channels: u16) {
    let spec = hound::WavSpec { channels, sample_rate: 48000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..48000 * 3 {
        let v = ((i as f32 * std::f32::consts::TAU * 440.0 / 48000.0).sin() * 8000.0) as i16;
        for _ in 0..channels {
            w.write_sample(v).unwrap();
        }
    }
    w.finalize().unwrap();
}

#[test]
fn daemon_lifecycle_on_pipewire() {
    if Command::new("pactl").arg("info").output().map(|o| !o.status.success()).unwrap_or(true) {
        eprintln!("skipped: PipeWire (pactl) is not available");
        return;
    }
    let default_before = pactl(&["get-default-sink"]);
    let mut env = Env { dir: tempfile::tempdir().unwrap(), instance: "lifecycle".into(), modules: Vec::new() };
    // Every daemon this test starts (directly or through `tlift start`) inherits this, so
    // none of them writes to the user's own audit log.
    // SAFETY: the only test in this binary; set before any thread is started.
    unsafe { std::env::set_var("TONELIFT_AUDIT_LOG", env.dir.path().join("audit.log")) };
    env.add_null_sink("stereo", "front-left,front-right");
    env.add_null_sink("rear51", "front-left,front-right,front-center,lfe,rear-left,rear-right");
    env.add_null_sink("side51", "front-left,front-right,front-center,lfe,side-left,side-right");
    env.add_null_sink("71", "front-left,front-right,front-center,lfe,rear-left,rear-right,side-left,side-right");

    // Not running yet.
    let out = env.tlift(&["status"]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(env.tlift(&["status", "--json"]).stdout, b"{\"running\":false}\n");

    // ---- start -------------------------------------------------------------------------
    let stereo = env.null("stereo");
    assert!(env.ok(&["start", "--output", &stereo, "--no_route"]).contains("Tonelift started"));
    let st = env.status();
    let pid = st["pid"].as_u64().unwrap();
    assert_eq!((st["running"].as_bool(), st["route"].as_bool()), (Some(true), Some(false)));
    assert_eq!((st["output"].as_str().unwrap(), st["layout"].as_str().unwrap()), (stereo.as_str(), "stereo"));
    assert!(sinks().contains(&env.sink()));
    assert!(sink_inputs().contains(&env.stream()));
    assert!(env.ok(&["start", "--no_route"]).contains(&format!("already running (pid {pid})")));
    assert!(env.ok(&["status"]).contains("Tonelift is running"));

    // ---- status --follow on the real daemon ---------------------------------------------
    {
        use std::io::BufRead;
        let mut follow = Command::new(env!("CARGO_BIN_EXE_tlift"))
            .args(["status", "--follow", "--format", "json"])
            .env("TONELIFT_SOCKET", env.socket())
            .env("TONELIFT_CONFIG_DIR", env.config())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufReader::new(follow.stdout.take().unwrap()).lines();
        let mut next = || -> Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
        let first = next();
        assert_eq!((first["running"].as_bool(), first["layout"].as_str()), (Some(true), Some("stereo")));
        assert_eq!(first["output"].as_str(), Some(stereo.as_str()));
        env.ok(&["set", "--output", &env.null("71")]);
        // The rebuild may pass through intermediate states; the last word is 7.1.
        let mut s = next();
        while s["layout"] != "7.1" {
            s = next();
        }
        assert_eq!(s["channels"].as_u64(), Some(8));
        env.ok(&["set", "--output", &stereo]);
        let _ = follow.kill();
        let _ = follow.wait();
    }

    // ---- automatic channel detection, and forcing a layout ------------------------------
    let layout_on = |kind: &str| {
        env.ok(&["set", "--output", &env.null(kind)]);
        let st = env.status();
        let labels: Vec<&str> = st["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        (st["layout"].as_str().unwrap().to_string(), labels.join(" "))
    };
    assert_eq!(layout_on("rear51"), ("5.1".into(), "L R C Sub RL RR".into()));
    assert_eq!(layout_on("side51"), ("5.1".into(), "L R C Sub SL SR".into()));
    assert_eq!(layout_on("71"), ("7.1".into(), "L R C Sub RL RR SL SR".into()));
    assert_eq!(layout_on("stereo"), ("stereo".into(), "L R".into()));
    env.ok(&["set", "--channels", "6"]);
    assert_eq!(env.status()["layout"], "5.1");
    env.ok(&["set", "--channels", "auto"]);
    assert_eq!(env.status()["layout"], "stereo");
    assert_eq!(sinks().iter().filter(|s| **s == env.sink()).count(), 1, "rebuilding never leaves two sinks");
    assert_eq!(env.status()["pid"].as_u64(), Some(pid), "layout changes happen inside the daemon");

    // ---- audio flows with no client attached --------------------------------------------
    env.ok(&["set", "--output", &env.null("rear51")]);
    let wav = env.dir.path().join("tone.wav");
    tone(&wav, 6);
    let player = Command::new("pw-play").args(["-P", "state.restore-props=false", "--target"]).arg(env.sink()).arg(&wav).spawn();
    if let Ok(mut player) = player {
        let mut heard = false;
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(2500) && !heard {
            let st = env.status();
            let peaks: Vec<f64> = st["peaks"].as_array().unwrap().iter().map(|p| p.as_f64().unwrap()).collect();
            heard = st["streaming"] == true && peaks.len() == 6 && peaks.iter().all(|p| *p > 0.05);
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = player.wait();
        assert!(heard, "audio played into Tonelift's sink came out on all six channels: {}", env.status());
    } else {
        eprintln!("pw-play not found: skipping the audio check");
    }

    // ---- settings: changed by the CLI, saved, kept across a restart --------------------
    env.ok(&["set", "--preset", "Music", "--set_effect", "bass:7", "--num_bands", "15"]);
    env.ok(&["preset", "save", "Test Night"]);
    let st = env.status();
    assert_eq!((st["preset"].as_str(), st["modified"].as_bool()), (Some("Test Night"), Some(false)));
    env.ok(&["preset", "load", "General"]);
    assert!(env.ok(&["preset", "list"]).contains("Test Night  (yours)"));

    let fds = count(&format!("/proc/{pid}/fd"));
    let threads = count(&format!("/proc/{pid}/task"));
    for _ in 0..100 {
        let mut c = tonelift_daemon::Client::connect(&env.socket()).unwrap();
        c.status().unwrap();
    }
    wait_until("client threads to finish", || count(&format!("/proc/{pid}/task")) <= threads);
    assert_eq!(count(&format!("/proc/{pid}/fd")), fds, "no file descriptors leak per client");

    env.ok(&["preset", "load", "test night"]);
    let restarted = env.ok(&["restart"]);
    assert!(restarted.contains("Tonelift restarted"), "{restarted}");
    assert!(!alive(pid), "the old daemon is gone");
    let st = env.status();
    let pid2 = st["pid"].as_u64().unwrap();
    assert_ne!(pid2, pid);
    assert_eq!(st["route"], false, "restart keeps --no_route");
    assert_eq!(st["output"].as_str(), Some(env.null("rear51").as_str()), "output remembered");
    assert_eq!(st["layout"], "5.1");
    assert_eq!((st["preset"].as_str(), st["modified"].as_bool()), (Some("Test Night"), Some(false)));
    let (saved, problem) = Store::new(env.config()).load();
    assert_eq!(problem, None);
    assert_eq!((saved.sound.effects.bass, saved.sound.eq.bands), (7.0, 15));

    // ---- stop: everything goes away ----------------------------------------------------
    assert!(env.ok(&["stop"]).contains(&format!("Tonelift stopped (pid {pid2})")));
    assert!(!alive(pid2));
    assert!(!env.socket().exists());
    assert!(!sinks().contains(&env.sink()), "sink removed");
    assert!(!sink_inputs().contains(&env.stream()), "output stream removed");
    assert_eq!(env.tlift(&["status"]).status.code(), Some(3));
    assert!(env.ok(&["stop"]).contains("not running"));

    // ---- repeated start/stop, and SIGTERM -----------------------------------------------
    for _ in 0..3 {
        env.ok(&["start", "--no_route"]);
        env.ok(&["stop"]);
        assert!(!sinks().contains(&env.sink()));
    }
    env.ok(&["start", "--no_route"]);
    let pid3 = env.status()["pid"].as_u64().unwrap();
    // SAFETY: plain kill(2) on a pid we started.
    unsafe { libc_kill(pid3 as i32, 15) };
    wait_until("SIGTERM to stop the daemon", || !alive(pid3) && !env.socket().exists());
    assert!(!sinks().contains(&env.sink()), "SIGTERM cleans up too");
    assert!(std::fs::read_to_string(env.dir.path().join("daemon.log")).unwrap().contains("signal received"));

    // ---- two starts at the same moment: one daemon ----------------------------------------
    let racers: Vec<_> = (0..2)
        .map(|_| {
            Command::new(env!("CARGO_BIN_EXE_tlift"))
                .args(["start", "--output", &stereo, "--no_route"])
                .env("TONELIFT_SOCKET", env.socket())
                .env("TONELIFT_CONFIG_DIR", env.config())
                .env("TONELIFT_LOG", env.dir.path().join("daemon.log"))
                .env("TONELIFT_INSTANCE", &env.instance)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect::<Vec<_>>();
    // Both run at once; the lock lets one daemon win, and both commands succeed.
    let racers: Vec<_> = racers.into_iter().map(|c| c.wait_with_output().unwrap()).collect();
    for r in &racers {
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    }
    let pid4 = env.status()["pid"].as_u64().unwrap();
    assert_eq!(sinks().iter().filter(|s| **s == env.sink()).count(), 1);

    // ---- a second daemon that sees another socket is refused by the PipeWire guard --------
    let other = env.dir.path().join("other/daemon.sock");
    let out = Command::new(env!("CARGO_BIN_EXE_tlift"))
        .args(["daemon", "--output", &stereo, "--no_route"])
        .env("TONELIFT_SOCKET", &other)
        .env("TONELIFT_CONFIG_DIR", env.config())
        .env("TONELIFT_INSTANCE", &env.instance)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("another Tonelift is already running"));
    assert!(!other.exists(), "the refused daemon left no socket");
    assert_eq!(env.status()["pid"].as_u64(), Some(pid4), "the running one is unaffected");

    // ---- crash: SIGKILL leaves a stale socket; the next start recovers -------------------
    unsafe { libc_kill(pid4 as i32, 9) };
    wait_until("the killed daemon to go", || !alive(pid4));
    assert!(env.socket().exists(), "a killed daemon cannot remove its socket");
    wait_until("PipeWire to drop the dead daemon's sink", || !sinks().contains(&env.sink()));
    assert_eq!(env.tlift(&["status"]).status.code(), Some(3), "a stale socket reads as not running");
    assert!(env.ok(&["start", "--no_route"]).contains("Tonelift started"));
    let st = env.status();
    assert_eq!(st["output"].as_str(), Some(stereo.as_str()), "settings survived the crash");
    env.ok(&["stop"]);
    assert!(!sinks().contains(&env.sink()));

    // ---- preset files outside the daemon -------------------------------------------------
    let fac = env.dir.path().join("x.fac");
    std::fs::write(&fac, include_str!("../../../presets/08-Bass_Boost.fac")).unwrap();
    assert!(env.ok(&["preset", "import", fac.to_str().unwrap(), "--name", "My Bass"]).contains("imported"));
    assert!(env.ok(&["preset", "list"]).contains("My Bass  (yours)"));
    env.ok(&["preset", "delete", "My Bass"]);

    assert_eq!(pactl(&["get-default-sink"]), default_before, "the default output was never touched");
}

unsafe extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
