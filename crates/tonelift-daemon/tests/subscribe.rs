// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Status subscriptions: a summary at once, then one per real change, from any client or
// from the audio side, and nothing while nothing changes.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::Daemon;
use tonelift_daemon::protocol::{Request, Summary};
use tonelift_daemon::{Client, ClientError};

/// Reads a subscription on a thread so the test can wait with a deadline.
struct Updates {
    rx: mpsc::Receiver<Result<Summary, ClientError>>,
}

impl Updates {
    fn new(client: Client) -> Updates {
        let mut sub = client.subscribe().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                let r = sub.recv();
                let end = r.is_err();
                if tx.send(r).is_err() || end {
                    return;
                }
            }
        });
        Updates { rx }
    }

    fn next(&self) -> Summary {
        self.rx.recv_timeout(Duration::from_secs(3)).expect("an update").expect("a summary")
    }

    /// Nothing arrives for a while.
    fn quiet(&self) {
        if let Ok(r) = self.rx.recv_timeout(Duration::from_millis(300)) {
            panic!("unexpected update: {r:?}");
        }
    }

    fn ended(&self) -> ClientError {
        match self.rx.recv_timeout(Duration::from_secs(3)) {
            Ok(Err(e)) => e,
            other => panic!("expected the stream to end, got {other:?}"),
        }
    }
}

#[test]
fn first_summary_comes_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let u = Updates::new(d.client());
    let s = u.next();
    assert_eq!(s.pid, std::process::id());
    assert_eq!((s.power, s.bypass, s.preset.as_str(), s.modified), (true, false, "General", false));
    assert_eq!((s.output.as_str(), s.layout.as_str(), s.channels), ("hp", "stereo", 2));
    assert!(!s.systemd);
    u.quiet();
}

#[test]
fn every_change_from_any_client_is_pushed_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let u = Updates::new(d.client());
    u.next();
    let mut cli = d.client();

    cli.change(&Request::Power { on: false }).unwrap();
    assert!(!u.next().power);
    u.quiet();

    cli.change(&Request::LoadPreset { name: "Movies".into() }).unwrap();
    assert_eq!(u.next().preset, "Movies");

    cli.change(&Request::Bypass { on: true }).unwrap();
    assert!(u.next().bypass);

    cli.change(&Request::Output { sink: "av".into() }).unwrap();
    let s = u.next();
    assert_eq!((s.output.as_str(), s.layout.as_str(), s.channels), ("av", "5.1", 6));

    cli.change(&Request::Channels { channels: Some(8) }).unwrap();
    let s = u.next();
    assert_eq!((s.layout.as_str(), s.forced_channels), ("7.1", Some(8)));

    // Moving a slider changes what a status bar shows only when "modified" flips.
    let mut sound = cli.state().unwrap().sound;
    sound.effects.bass = 9.0;
    cli.change(&Request::Set { sound: sound.clone(), preset: None }).unwrap();
    assert!(u.next().modified);
    sound.effects.bass = 8.0;
    cli.change(&Request::Set { sound, preset: None }).unwrap();
    u.quiet();

    // Asking for things changes nothing.
    cli.status().unwrap();
    cli.state().unwrap();
    cli.presets().unwrap();
    u.quiet();
}

#[test]
fn changes_on_the_audio_side_are_pushed_too() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let u = Updates::new(d.client());
    assert!(!u.next().streaming);
    d.fake.lock().unwrap().streaming = true;
    assert!(u.next().streaming);
    // The device moving (headphones unplugged) without any request.
    d.fake.lock().unwrap().output = "av".into();
    assert_eq!(u.next().layout, "5.1");
}

#[test]
fn every_subscriber_gets_every_update() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let subs: Vec<Updates> = (0..5).map(|_| Updates::new(d.client())).collect();
    for u in &subs {
        u.next();
    }
    d.client().change(&Request::LoadPreset { name: "Gaming".into() }).unwrap();
    for u in &subs {
        assert_eq!(u.next().preset, "Gaming");
    }
}

#[test]
fn the_stream_ends_when_the_daemon_stops() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    let u = Updates::new(d.client());
    u.next();
    d.client().request(&Request::Stop).unwrap();
    assert!(u.ended().is_disconnect());
    d.join();

    // A new daemon on the same socket can be subscribed to again.
    let d2 = Daemon::start(dir.path());
    let u2 = Updates::new(d2.client());
    assert_eq!(u2.next().pid, std::process::id());
}

#[test]
fn a_subscriber_that_talks_is_ignored_not_disconnected() {
    use std::io::{BufRead, BufReader, Write};
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut raw = std::os::unix::net::UnixStream::connect(&d.socket).unwrap();
    raw.write_all(b"{\"cmd\":\"subscribe\"}\n").unwrap();
    let mut lines = BufReader::new(raw.try_clone().unwrap());
    let mut line = String::new();
    lines.read_line(&mut line).unwrap();
    assert!(line.starts_with("{\"ok\":{\"type\":\"summary\""), "{line}");
    raw.write_all(b"{\"cmd\":\"status\"}\n").unwrap();
    std::thread::sleep(Duration::from_millis(1300)); // past a liveness check
    d.client().change(&Request::Power { on: false }).unwrap();
    line.clear();
    lines.read_line(&mut line).unwrap();
    assert!(line.contains("\"power\":false"), "{line}");
}
