// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The audit log: who changed what, from the kernel's view of the client; slider drags
// as one entry; refused changes; and that a slow or broken log never holds up the daemon.

mod common;

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use common::{Daemon, audit_changes as audit_entries, audit_entries as all_entries};
use tonelift_daemon::protocol::Request;
use serde_json::{Value, json};

#[test]
fn a_change_names_its_sender_from_kernel_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let log = dir.path().join("audit.log");
    d.client().change(&Request::Power { on: false }).unwrap();
    let e = &audit_entries(&log, 1)[0];
    assert_eq!((e["change"].as_str(), &e["old"], &e["new"]), (Some("power"), &json!(true), &json!(false)));
    let me = std::env::current_exe().unwrap();
    assert_eq!(e["client"]["pid"], std::process::id());
    assert_eq!(e["client"]["uid"], unsafe { libc_getuid() });
    assert_eq!(e["client"]["exe"], me.display().to_string());
    assert_eq!(e["client"]["source"], "ipc", "a test binary is not Tonelift");
    assert!(e["client"]["cmd"].as_str().unwrap().contains(me.file_name().unwrap().to_str().unwrap()));
    let ts = e["ts"].as_str().unwrap();
    assert!(ts.len() == 24 && ts.ends_with('Z') && ts.as_bytes()[10] == b'T', "{ts}");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o600, "the log is private");
}

#[test]
fn a_client_cannot_claim_to_be_someone_else() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut raw = UnixStream::connect(&d.socket).unwrap();
    raw.write_all(b"{\"cmd\":\"bypass\",\"on\":true,\"client\":{\"pid\":1,\"exe\":\"/usr/bin/tlift\",\"source\":\"tui\"},\"pid\":1}\n").unwrap();
    let mut reply = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(&raw), &mut reply).unwrap();
    assert!(reply.contains("\"done\""), "{reply}");
    let e = &audit_entries(&dir.path().join("audit.log"), 1)[0];
    assert_eq!(e["change"], "bypass");
    assert_eq!(e["client"]["pid"], std::process::id(), "pid from the kernel, not the request");
    assert_eq!(e["client"]["source"], "ipc");
    assert_ne!(e["client"]["exe"], "/usr/bin/tlift");
}

#[test]
fn only_real_changes_are_logged_and_refusals_are() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let log = dir.path().join("audit.log");
    let mut c = d.client();
    c.change(&Request::Power { on: true }).unwrap(); // already on: no change
    c.status().unwrap();
    c.presets().unwrap();
    let _ = c.change(&Request::Channels { channels: Some(3) });
    let _ = c.change(&Request::Output { sink: "nope".into() });
    let _ = c.change(&Request::LoadPreset { name: "nope".into() });
    let mut raw = UnixStream::connect(&d.socket).unwrap();
    raw.write_all(b"{this is not json}\n{\"cmd\":\"explode\"}\n").unwrap();
    c.change(&Request::Output { sink: "av".into() }).unwrap();
    c.change(&Request::Channels { channels: Some(8) }).unwrap();
    c.change(&Request::LoadPreset { name: "music".into() }).unwrap();
    let e = audit_entries(&log, 6);
    assert_eq!(e.len(), 6, "{e:#?}");
    let refused: Vec<&str> = e.iter().filter(|e| e.get("error").is_some()).map(|e| e["change"].as_str().unwrap()).collect();
    assert_eq!(refused, ["channels", "output", "load_preset"]);
    assert!(e[0]["error"].as_str().unwrap().contains("channels"));
    let ok: Vec<(String, Value, Value)> = e[3..].iter().map(|e| (e["change"].as_str().unwrap().into(), e["old"].clone(), e["new"].clone())).collect();
    assert_eq!(ok[0], ("output".into(), json!("hp"), json!("av")));
    assert_eq!(ok[1], ("channels".into(), Value::Null, json!(8)));
    assert_eq!(ok[2], ("load_preset".into(), json!("General"), json!("Music")), "the preset's real name");
}

#[test]
fn a_slider_drag_is_one_entry_and_a_drag_back_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let log = dir.path().join("audit.log");
    let mut c = d.client();
    let start = c.state().unwrap().sound;
    let original = start.effects.bass;
    for step in 0..=40 {
        let mut s = start.clone();
        s.effects.bass = step as f64 / 4.0; // 0 .. 10
        c.change(&Request::Set { sound: s, preset: None }).unwrap();
    }
    let e = audit_entries(&log, 1);
    assert_eq!(e.len(), 1, "{e:#?}");
    assert_eq!((e[0]["change"].as_str(), &e[0]["old"]["bass"], &e[0]["new"]["bass"]), (Some("sound"), &json!(original), &json!(10.0)));
    assert_eq!(e[0]["old"].as_object().unwrap().len(), 1, "only what changed");

    // Dragged away and back: nothing changed, nothing logged.
    for v in [3.0, 6.0, 10.0] {
        let mut s = start.clone();
        s.effects.bass = v;
        c.change(&Request::Set { sound: s, preset: None }).unwrap();
    }
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(audit_entries(&log, 1).len(), 1);
}

#[test]
fn changes_survive_a_client_vanishing() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    let log = dir.path().join("audit.log");
    // Sends a change and disconnects without reading the answer.
    let mut raw = UnixStream::connect(&d.socket).unwrap();
    raw.write_all(b"{\"cmd\":\"power\",\"on\":false}\n").unwrap();
    drop(raw);
    // Disconnects in the middle of a request: nothing happens.
    let mut raw = UnixStream::connect(&d.socket).unwrap();
    raw.write_all(b"{\"cmd\":\"bypass\",\"on\":tr").unwrap();
    drop(raw);
    // A drag interrupted by the client going away is still written once it settles.
    let mut c = d.client();
    let mut s = c.state().unwrap().sound;
    s.effects.ambience = 7.0;
    c.change(&Request::Set { sound: s, preset: None }).unwrap();
    drop(c);
    let e = audit_entries(&log, 2);
    let names: Vec<&str> = e.iter().map(|e| e["change"].as_str().unwrap()).collect();
    assert_eq!(names, ["power", "sound"]);
    // Stopping is logged too, with who asked.
    d.client().request(&Request::Stop).unwrap();
    d.join();
    let e = audit_entries(&log, 3);
    assert_eq!(e[2]["change"], "stop");
    assert_eq!(e[2]["client"]["pid"], std::process::id());
}

#[test]
fn a_broken_audit_log_never_stops_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    // The log's folder is a file: every write fails.
    let blocker = dir.path().join("not-a-folder");
    std::fs::write(&blocker, "").unwrap();
    let mut d = Daemon::start_with_audit(dir.path(), Some(blocker.join("audit.log")));
    let mut c = d.client();
    for i in 0..50 {
        c.change(&Request::Power { on: i % 2 == 1 }).unwrap();
    }
    assert!(c.status().is_ok());
    c.request(&Request::Stop).unwrap();
    d.join();
}

#[test]
fn a_stuck_audit_log_never_holds_up_requests_or_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    // A named pipe nobody reads: opening it for writing blocks forever.
    let fifo = dir.path().join("audit.fifo");
    let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc_mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let mut d = Daemon::start_with_audit(dir.path(), Some(fifo));
    let mut c = d.client();
    let since = Instant::now();
    for i in 0..3000 {
        c.change(&Request::Bypass { on: i % 2 == 0 }).unwrap(); // far more than the queue holds
    }
    assert!(since.elapsed() < Duration::from_secs(10), "requests waited for the log: {:?}", since.elapsed());
    let since = Instant::now();
    c.request(&Request::Stop).unwrap();
    d.join();
    assert!(since.elapsed() < Duration::from_secs(3), "shutdown waited for the log: {:?}", since.elapsed());
}

unsafe extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
    #[link_name = "mkfifo"]
    fn libc_mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
}

#[test]
fn the_daemon_records_its_own_start() {
    let dir = tempfile::tempdir().unwrap();
    let _d = Daemon::start(dir.path());
    let e = &all_entries(&dir.path().join("audit.log"), 1)[0];
    assert_eq!((e["change"].as_str(), e["old"].as_str()), (Some("start"), Some("stopped")));
    assert_eq!((e["new"]["output"].as_str(), e["new"]["power"].as_bool()), (Some("hp"), Some(true)));
    assert_eq!(e["client"]["source"], "daemon");
}

#[test]
fn losing_the_audio_pipeline_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    d.client().status().unwrap();
    d.fake.lock().unwrap().lost = Some("PipeWire went away".into());
    assert!(d.join_result().is_err());
    let e = audit_entries(&dir.path().join("audit.log"), 1);
    let stop = e.iter().find(|e| e["change"] == "stop").expect("a stop entry");
    assert!(stop["new"].as_str().unwrap().contains("audio pipeline lost: PipeWire went away"), "{stop}");
    assert_eq!(stop["client"]["source"], "daemon");
}
