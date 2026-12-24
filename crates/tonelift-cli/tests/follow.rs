// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// `tlift status --follow` and the status-bar formats, run as the real binary against the
// daemon's real server (with a stand-in for the audio, so no PipeWire is needed).

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use tonelift_daemon::protocol::Request;
use tonelift_daemon::testing::Daemon;
use serde_json::Value;

fn tlift(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tlift"));
    c.env("TONELIFT_SOCKET", dir.join("run/daemon.sock")).env("TONELIFT_CONFIG_DIR", dir.join("config"));
    c
}

/// A running `tlift status --follow`, its lines read on a thread.
struct Follow {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Follow {
    fn start(dir: &Path, args: &[&str]) -> Follow {
        let mut child = tlift(dir).args(["status", "--follow"]).args(args).stdout(Stdio::piped()).spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
        Follow { child, lines }
    }

    fn next(&self) -> String {
        self.lines.recv_timeout(Duration::from_secs(5)).expect("a status line")
    }

    fn json(&self) -> Value {
        let line = self.next();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"))
    }

    fn quiet(&self) {
        if let Ok(l) = self.lines.recv_timeout(Duration::from_millis(400)) {
            panic!("unexpected line: {l}");
        }
    }
}

impl Drop for Follow {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn follow_json_through_changes_stops_and_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let f = Follow::start(dir.path(), &["--format", "json"]);
    assert_eq!(f.json(), serde_json::json!({ "running": false }));
    f.quiet();

    // The daemon appears: noticed from the socket being created, not a slow retry.
    let since = Instant::now();
    let mut d = Daemon::start(dir.path());
    let s = f.json();
    assert!(since.elapsed() < Duration::from_secs(3), "took {:?}", since.elapsed());
    assert_eq!(s["running"], true);
    assert_eq!(s["state"], "on");
    assert_eq!((s["preset"].as_str(), s["output"].as_str(), s["layout"].as_str()), (Some("General"), Some("hp"), Some("stereo")));
    assert_eq!(s["pid"].as_u64(), Some(std::process::id() as u64));

    // Changes from other clients (the TUI and the CLI talk to the daemon the same way).
    let mut c = d.client();
    c.change(&Request::Power { on: false }).unwrap();
    let s = f.json();
    assert_eq!((s["power"].as_bool(), s["state"].as_str()), (Some(false), Some("off")));
    c.change(&Request::LoadPreset { name: "Movies".into() }).unwrap();
    assert_eq!(f.json()["preset"], "Movies");
    c.change(&Request::Output { sink: "av".into() }).unwrap();
    let s = f.json();
    assert_eq!((s["layout"].as_str(), s["channels"].as_u64()), (Some("5.1"), Some(6)));
    f.quiet();

    // The daemon stops, then comes back: follow keeps going.
    c.request(&Request::Stop).unwrap();
    d.join();
    assert_eq!(f.json(), serde_json::json!({ "running": false }));
    let since = Instant::now();
    let d2 = Daemon::start(dir.path());
    let s = f.json();
    assert!(since.elapsed() < Duration::from_secs(3), "took {:?}", since.elapsed());
    assert_eq!((s["running"].as_bool(), s["preset"].as_str()), (Some(true), Some("Movies")), "settings were saved");
    drop(d2);
}

#[test]
fn follow_ends_when_the_bar_goes_away() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut child = tlift(dir.path()).args(["status", "--follow", "--format", "waybar"]).stdout(Stdio::piped()).spawn().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut first = String::new();
    out.read_line(&mut first).unwrap();
    assert!(first.contains("\"class\":\"on\""), "{first}");
    // The bar closes its end of the pipe; the next update cannot be written.
    drop(out);
    d.client().change(&Request::Power { on: false }).unwrap();
    let since = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        if since.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            panic!("Tonelift kept running without a reader");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `tlift status | head -1`: the reader leaves first, which is no error.
#[test]
fn output_to_a_closed_pipe_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let _d = Daemon::start(dir.path());
    for args in [&["status"][..], &["status", "--json"], &["preset", "list"], &["preset", "load", "Music"]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = tlift(dir.path()).args(args).stdout(writer).output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{args:?}: {} {}", out.status, String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn bar_formats() {
    let dir = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        let out = tlift(dir.path()).args(args).output().unwrap();
        (out.status.code(), String::from_utf8(out.stdout).unwrap())
    };
    let parse = |s: &str| -> Value { serde_json::from_str(s.trim()).unwrap() };

    // Not running: bars show it and succeed; human and JSON say so with status 3.
    let (code, out) = run(&["status", "--format", "waybar"]);
    assert_eq!((code, parse(&out)["class"].as_str()), (Some(0), Some("stopped")));
    let (code, out) = run(&["status", "--format", "i3blocks"]);
    assert_eq!((code, parse(&out)["full_text"].as_str()), (Some(0), Some("Tonelift stopped")));
    assert_eq!(run(&["status", "--json"]), (Some(3), "{\"running\":false}\n".into()));
    assert_eq!(run(&["status"]).0, Some(3));

    let d = Daemon::start(dir.path());
    let (code, out) = run(&["status", "--format", "waybar"]);
    let w = parse(&out);
    assert_eq!((code, w["text"].as_str(), w["class"].as_str()), (Some(0), Some("Tonelift General"), Some("on")));
    assert!(w["tooltip"].as_str().unwrap().contains("Preset: General"));
    let (_, out) = run(&["status", "--format", "i3blocks"]);
    assert_eq!(parse(&out)["color"], "#6edc78");
    let (_, out) = run(&["status", "--format", "polybar"]);
    assert_eq!(out, "%{F#6edc78}Tonelift General%{F-}\n");
    let (_, out) = run(&["status", "--format", "human", "--template", "{power}:{preset}:{layout}"]);
    assert_eq!(out, "on:General:stereo\n");
    // One-shot --json is the full status, meters included.
    let (code, out) = run(&["status", "--json"]);
    let s = parse(&out);
    assert_eq!((code, s["running"].as_bool()), (Some(0), Some(true)));
    assert!(s["peaks"].is_array() && s["revision"].is_u64());

    // The click actions bars use.
    assert_eq!(run(&["set", "--toggle_bypass"]).0, Some(0));
    let (_, out) = run(&["status", "--format", "polybar"]);
    assert_eq!(out, "%{F#ffb03b}Tonelift A/B%{F-}\n");
    run(&["set", "--toggle_bypass", "--toggle_power"]);
    let mut c = d.client();
    let st = c.status().unwrap();
    assert_eq!((st.power, st.bypass), (false, false));
    run(&["set", "--toggle_power"]);
    assert!(c.status().unwrap().power);
    assert_eq!(run(&["status", "--template", "{power}"]), (Some(0), "on\n".into()));
}

#[test]
fn follow_human_prints_one_line_per_change() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let f = Follow::start(dir.path(), &[]);
    assert_eq!(f.next(), "Tonelift: on · General · hp · stereo · waiting");
    d.fake.lock().unwrap().streaming = true;
    assert_eq!(f.next(), "Tonelift: on · General · hp · stereo");
    let mut c = d.client();
    let mut sound = c.state().unwrap().sound;
    sound.effects.bass = 1.0;
    c.change(&Request::Set { sound, preset: None }).unwrap();
    assert_eq!(f.next(), "Tonelift: on · General* · hp · stereo");
    f.quiet();
}
