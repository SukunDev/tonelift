// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Devices that are late, missing or come and go, on the real PipeWire: the daemon waits
// for its device at start-up (on device events, with a time limit), plays elsewhere
// meanwhile, and moves back by itself as soon as the device is there. Every move is in the
// audit log with who made it.
//
// When the device goes away, the session manager places Tonelift's output stream first. With
// TONELIFT_DEVICE_PREFIX hiding the real devices from Tonelift, the session manager may put the
// (silent) test stream on the real default device for up to 1.5 s, until Tonelift moves it to
// a test sink.
//
// Isolated like the other PipeWire tests: a separate Tonelift instance, --no_route (the default
// output is never touched), and TONELIFT_DEVICE_PREFIX so Tonelift only ever sees the test's own
// null sinks, never a real device. Skipped without PipeWire.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::Value;

const PREFIX: &str = "tonelift_test_dev_";

struct Env {
    dir: tempfile::TempDir,
    modules: Vec<(String, String)>,
}

impl Env {
    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }

    fn tlift(&self, args: &[&str], wait_ms: u64) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tlift"))
            .args(args)
            .env("TONELIFT_INSTANCE", "devtest")
            .env("TONELIFT_SOCKET", self.path("run/s.sock"))
            .env("TONELIFT_CONFIG_DIR", self.path("config"))
            .env("TONELIFT_LOG", self.path("daemon.log"))
            .env("TONELIFT_AUDIT_LOG", self.path("audit.log"))
            .env("TONELIFT_DEVICE_PREFIX", PREFIX)
            .env("TONELIFT_DEVICE_WAIT_MS", wait_ms.to_string())
            .output()
            .unwrap()
    }

    fn status(&self) -> Value {
        serde_json::from_slice(&self.tlift(&["status", "--json"], 0).stdout).unwrap_or(Value::Null)
    }

    fn output(&self) -> String {
        self.status()["output"].as_str().unwrap_or("-").to_string()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.path("daemon.log")).unwrap_or_default()
    }

    fn save_output(&self, name: &str) {
        std::fs::create_dir_all(self.path("config")).unwrap();
        std::fs::write(self.path("config/settings.toml"), format!("output = \"{PREFIX}{name}\"\n")).unwrap();
    }

    fn add(&mut self, name: &str) {
        let full = format!("{PREFIX}{name}");
        let out = pactl(&["load-module", "module-null-sink", &format!("sink_name={full}"), "sink_properties=state.restore-props=false"]);
        self.modules.push((full, out.trim().to_string()));
    }

    fn remove(&mut self, name: &str) {
        let full = format!("{PREFIX}{name}");
        if let Some(i) = self.modules.iter().position(|(n, _)| *n == full) {
            let (_, m) = self.modules.remove(i);
            pactl(&["unload-module", &m]);
        }
    }

    fn audit(&self) -> Vec<Value> {
        std::fs::read_to_string(self.path("audit.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = self.tlift(&["stop"], 0);
        for (_, m) in &self.modules {
            let _ = Command::new("pactl").args(["unload-module", m]).output();
        }
    }
}

fn pactl(args: &[&str]) -> String {
    let out = Command::new("pactl").args(args).output().unwrap();
    assert!(out.status.success(), "pactl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn wait_for(what: &str, limit: Duration, mut cond: impl FnMut() -> bool) -> Duration {
    let since = Instant::now();
    while !cond() {
        assert!(since.elapsed() < limit, "timed out after {limit:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
    since.elapsed()
}

/// What WirePlumber saved, line by line. It may write the fields of a value in another order when
/// it saves again, so values are compared as JSON where they are.
fn wp_state() -> Vec<(String, Value)> {
    let home = std::env::var("HOME").unwrap();
    let mut state: Vec<(String, Value)> = ["default-nodes", "stream-properties"]
        .iter()
        .map(|f| std::fs::read_to_string(Path::new(&home).join(".local/state/wireplumber").join(f)).unwrap_or_default())
        .flat_map(|text| text.lines().map(str::to_string).collect::<Vec<_>>())
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap_or((&line, ""));
            (key.to_string(), serde_json::from_str(value).unwrap_or_else(|_| value.into()))
        })
        .collect();
    state.sort_by(|a, b| a.0.cmp(&b.0));
    state
}

fn have_pipewire() -> bool {
    Command::new("pactl").arg("info").output().map(|o| o.status.success()).unwrap_or(false)
}

#[test]
fn late_missing_and_returning_devices() {
    if !have_pipewire() {
        eprintln!("skipped: PipeWire (pactl) is not available");
        return;
    }
    let default_before = pactl(&["get-default-sink"]);
    let wp_before = wp_state();
    let mut env = Env { dir: tempfile::tempdir().unwrap(), modules: Vec::new() };
    let full = |n: &str| format!("{PREFIX}{n}");

    // ---- A device that appears after the daemon starts: it waits for it --------------
    env.save_output("late");
    let starter = {
        let dir = env.dir.path().to_path_buf();
        std::thread::spawn(move || {
            let since = Instant::now();
            let out = Command::new(env!("CARGO_BIN_EXE_tlift"))
                .args(["start", "--no_route"])
                .env("TONELIFT_INSTANCE", "devtest")
                .env("TONELIFT_SOCKET", dir.join("run/s.sock"))
                .env("TONELIFT_CONFIG_DIR", dir.join("config"))
                .env("TONELIFT_LOG", dir.join("daemon.log"))
                .env("TONELIFT_AUDIT_LOG", dir.join("audit.log"))
                .env("TONELIFT_DEVICE_PREFIX", PREFIX)
                .env("TONELIFT_DEVICE_WAIT_MS", "8000")
                .output()
                .unwrap();
            (out, since.elapsed())
        })
    };
    std::thread::sleep(Duration::from_millis(1500));
    assert!(env.log().contains("waiting up to 8s"), "{}", env.log());
    env.add("late");
    let (out, took) = starter.join().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(took >= Duration::from_millis(1400) && took < Duration::from_secs(6), "start took {took:?}");
    assert_eq!(env.output(), full("late"), "started on the late device, not a fallback");
    assert!(env.log().contains("appeared after"), "{}", env.log());
    env.tlift(&["stop"], 0);
    env.remove("late");

    // ---- A device that does not appear in time: play elsewhere, move back later --------
    env.add("spare");
    env.save_output("main");
    let since = Instant::now();
    let out = env.tlift(&["start", "--no_route"], 1500);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let took = since.elapsed();
    assert!(took >= Duration::from_millis(1400) && took < Duration::from_secs(6), "start took {took:?}");
    assert_eq!(env.output(), full("spare"));
    assert!(env.log().contains(&format!("{} did not appear within 1.5s", full("main"))), "{}", env.log());

    // It appears: Tonelift moves to it on the device event (the fallback check is 30 s away).
    env.add("main");
    let t = wait_for("the move to main", Duration::from_secs(5), || env.output() == full("main"));
    eprintln!("moved to main after {t:?}");

    // ---- Unplugged and plugged back in ----------------------------------------------------
    env.remove("main");
    let t = wait_for("the move to spare", Duration::from_secs(5), || env.output() == full("spare"));
    eprintln!("moved to spare after {t:?}");
    env.add("main");
    let t = wait_for("the move back to main", Duration::from_secs(5), || env.output() == full("main"));
    eprintln!("moved back to main after {t:?}");
    assert_eq!(env.status()["route"], false);

    // Every move is in the audit log, with who made it: Tonelift ("daemon"), or the session
    // manager when Tonelift only followed it ("session-manager"). Losing a device is left to the
    // session manager first; Tonelift only places the stream itself if that does not happen.
    let moves: Vec<(String, String)> = env
        .audit()
        .iter()
        .filter(|e| e["change"] == "output")
        .map(|e| {
            let by = e["client"]["source"].as_str().unwrap();
            assert!(by == "daemon" || by == "session-manager", "{e}");
            (e["old"].as_str().unwrap().to_string(), e["new"].as_str().unwrap().to_string())
        })
        .collect();
    assert_eq!(
        moves,
        [(full("spare"), full("main")), (full("main"), full("spare")), (full("spare"), full("main"))],
        "{:#?}",
        env.audit()
    );
    // The settings still name the device the user chose, not where Tonelift went meanwhile.
    env.tlift(&["stop"], 0);
    let saved = std::fs::read_to_string(env.path("config/settings.toml")).unwrap();
    assert!(saved.contains(&format!("output = \"{}\"", full("main"))), "{saved}");

    // ---- A device named on the command line that never appears: refuse --------------------
    let out = env.tlift(&["start", "--no_route", "--output", &full("nothere")], 1000);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("no output device named"), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(env.status(), serde_json::json!({ "running": false }));

    drop(env);
    assert_eq!(pactl(&["get-default-sink"]), default_before, "the default output was never touched");
    assert_eq!(wp_state(), wp_before, "WirePlumber's state was not touched");
}
