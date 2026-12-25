// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The daemon's server and protocol, end to end over a real Unix socket, with a stand-in
// for the audio pipeline so the tests run anywhere and can see what the audio side was
// told. The real PipeWire daemon is tested in crates/tonelift-cli/tests/lifecycle.rs.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::{Daemon, wait_until};
use tonelift_daemon::protocol::{Request, Sound};
use tonelift_daemon::server::{self, AlreadyRunning};
use tonelift_daemon::{Client, ClientError, Reply};
use tonelift_dsp::Settings;

#[test]
fn hello_status_and_state() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut c = d.client();
    assert_eq!(c.hello().unwrap(), (tonelift_daemon::protocol::PROTOCOL_VERSION, std::process::id()));
    let st = c.status().unwrap();
    assert_eq!((st.preset.as_str(), st.power, st.bypass, st.modified), ("General", true, false, false));
    assert_eq!((st.output.as_str(), st.layout.as_str()), ("hp", "stereo"));
    let state = c.state().unwrap();
    assert_eq!(state.sound, Sound::from(&tonelift_dsp::preset::builtin()[0].settings));
    // The engine got the General preset, with power and EQ on.
    let engine = d.fake.lock().unwrap().engine.clone().unwrap();
    assert!(engine.power && engine.eq);
    assert_eq!(Sound::from(&engine), state.sound);
}

#[test]
fn changes_reach_the_engine_and_every_client() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let (mut a, mut b) = (d.client(), d.client());
    let before = b.status().unwrap().revision;

    let mut sound = a.state().unwrap().sound;
    sound.effects.bass = 9.0;
    sound.eq.gains[0] = -6.0;
    let rev = a.change(&Request::Set { sound: sound.clone(), preset: None }).unwrap();
    assert!(rev > before);
    let seen = b.state().unwrap();
    assert_eq!((seen.revision, seen.sound.effects.bass, seen.sound.eq.gains[0]), (rev, 9.0, -6.0));
    assert!(b.status().unwrap().modified);
    assert_eq!(d.fake.lock().unwrap().engine.as_ref().unwrap().bass, 9.0);

    // A/B bypass turns the engine off without touching the user's settings.
    b.change(&Request::Bypass { on: true }).unwrap();
    let engine = d.fake.lock().unwrap().engine.clone().unwrap();
    assert!(!engine.power && !engine.eq);
    assert_eq!(engine.bass, 9.0);
    assert!(a.status().unwrap().bypass);

    a.change(&Request::Power { on: false }).unwrap();
    assert!(!d.fake.lock().unwrap().routed);
    a.change(&Request::Output { sink: "av".into() }).unwrap();
    assert_eq!(b.status().unwrap().layout, "5.1");
    a.change(&Request::Channels { channels: Some(8) }).unwrap();
    assert_eq!(b.status().unwrap().layout, "7.1");
    a.change(&Request::Channels { channels: None }).unwrap();
    assert_eq!(b.status().unwrap().layout, "5.1");
}

#[test]
fn bad_requests_are_refused_and_the_connection_survives() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut c = d.client();
    let refused = |r: Result<u64, ClientError>| match r {
        Err(ClientError::Daemon(e)) => e,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let mut sound = Sound::default();
    sound.eq.bands = 7;
    assert!(refused(c.change(&Request::Set { sound, preset: None })).contains("bands"));
    assert!(refused(c.change(&Request::Output { sink: "nope".into() })).contains("nope"));
    assert!(refused(c.change(&Request::Channels { channels: Some(3) })).contains("channels"));
    assert!(refused(c.change(&Request::LoadPreset { name: "nope".into() })).contains("no preset"));
    assert!(refused(c.change(&Request::DeletePreset { name: "Music".into() })).contains("built-in"));
    assert!(c.status().is_ok(), "still usable");

    // Raw garbage, then an unknown command, on one connection.
    let mut raw = UnixStream::connect(&d.socket).unwrap();
    let mut lines = BufReader::new(raw.try_clone().unwrap());
    let mut answer = String::new();
    for bad in ["this is not json\n", "{\"cmd\":\"explode\"}\n", "\n{\"cmd\":\"hello\"}\n"] {
        raw.write_all(bad.as_bytes()).unwrap();
        answer.clear();
        lines.read_line(&mut answer).unwrap();
    }
    assert!(answer.contains("\"hello\""), "blank lines are skipped: {answer}");
    // A request that never ends is cut off, not buffered forever.
    let huge = vec![b'x'; 200 * 1024];
    let _ = raw.write_all(&huge);
    answer.clear();
    lines.read_line(&mut answer).unwrap();
    assert!(answer.contains("too long"), "{answer}");
    let mut rest = Vec::new();
    assert_eq!(lines.read_to_end(&mut rest).unwrap_or(0), 0, "connection closed");
    assert!(c.status().is_ok(), "other clients are unaffected");
}

#[test]
fn presets_can_be_saved_loaded_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut c = d.client();
    let presets = c.presets().unwrap();
    assert_eq!(presets.len(), 12);
    assert!(presets.iter().all(|p| p.builtin));

    c.change(&Request::LoadPreset { name: "music".into() }).unwrap();
    let st = c.status().unwrap();
    assert_eq!((st.preset.as_str(), st.modified), ("Music", false));

    let mut sound = c.state().unwrap().sound;
    sound.effects.ambience = 6.0;
    c.change(&Request::Set { sound, preset: None }).unwrap();
    assert!(c.status().unwrap().modified);
    c.change(&Request::SavePreset { name: "  Night  ".into(), overwrite: false }).unwrap();
    let st = c.status().unwrap();
    assert_eq!((st.preset.as_str(), st.modified), ("Night", false));
    let presets = c.presets().unwrap();
    assert_eq!(presets.len(), 13);
    let night = presets.iter().find(|p| p.name == "Night").unwrap();
    assert!(!night.builtin);
    assert_eq!(night.sound.effects.ambience, 6.0);
    assert!(dir.path().join("config/presets/night.toml").exists());

    c.change(&Request::LoadPreset { name: "General".into() }).unwrap();
    // Night exists and is not the loaded preset: saving over it needs overwrite.
    let refused = c.change(&Request::SavePreset { name: "night".into(), overwrite: false });
    assert!(matches!(refused, Err(tonelift_daemon::ClientError::Daemon(e)) if e.contains("already exists")));
    c.change(&Request::LoadPreset { name: "NIGHT".into() }).unwrap();
    assert_eq!(c.state().unwrap().sound.effects.ambience, 6.0, "untouched by the refused save");
    // The loaded preset can be updated in place.
    c.change(&Request::SavePreset { name: "Night".into(), overwrite: false }).unwrap();
    assert_eq!(c.state().unwrap().sound.effects.ambience, 6.0);
    c.change(&Request::DeletePreset { name: "night".into() }).unwrap();
    assert_eq!(c.presets().unwrap().len(), 12);
}

#[test]
fn settings_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    let mut c = d.client();
    c.change(&Request::LoadPreset { name: "Gaming".into() }).unwrap();
    let mut sound = c.state().unwrap().sound;
    sound.master_gain = -3.0;
    sound.eq = Sound::from(&{
        let mut s = Settings::default();
        s.set_num_bands(15);
        s.gains[14] = 4.0;
        s
    })
    .eq;
    c.change(&Request::Set { sound: sound.clone(), preset: None }).unwrap();
    c.change(&Request::Power { on: false }).unwrap();
    c.change(&Request::Bypass { on: true }).unwrap();
    c.change(&Request::Output { sink: "av".into() }).unwrap();
    c.change(&Request::Channels { channels: Some(8) }).unwrap();
    c.request(&Request::Stop).unwrap();
    d.join();

    let d = Daemon::start(dir.path());
    let mut c = d.client();
    let state = c.state().unwrap();
    assert_eq!(state.sound, sound);
    assert_eq!(state.preset, "Gaming");
    assert!(!state.power);
    assert!(!state.bypass, "A/B is not remembered");
    assert_eq!((state.output.as_str(), state.channels), ("av", Some(8)));
    assert!(!d.fake.lock().unwrap().routed, "starts with power off");
}

#[test]
fn a_preset_nobody_changed_is_not_modified_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let voice = tonelift_dsp::preset::builtin().into_iter().find(|p| p.name == "Voice").unwrap();
    let mut settings = Settings::default();
    settings.set_num_bands(20);
    let sound = Sound::from(&voice.apply(&settings));

    // Chosen in the UI, which works the sound out itself and sends all of it.
    let mut d = Daemon::start(dir.path());
    let mut c = d.client();
    c.change(&Request::Set { sound: sound.clone(), preset: Some("Voice".into()) }).unwrap();
    assert_eq!(c.state().unwrap().sound, sound);
    assert!(!c.status().unwrap().modified);
    c.request(&Request::Stop).unwrap();
    d.join();

    let mut d = Daemon::start(dir.path());
    let mut c = d.client();
    assert_eq!(c.state().unwrap().sound, sound);
    assert!(!c.status().unwrap().modified);
    c.request(&Request::Stop).unwrap();
    d.join();

    // rc4 and earlier could save a number that was off in its last digit.
    let file = dir.path().join("config/settings.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let exact = format!("{:?}", sound.eq.gains[12]);
    let off = format!("{:?}", sound.eq.gains[12].next_down());
    assert!(text.contains(&exact), "{exact} in {text}");
    std::fs::write(&file, text.replace(&exact, &off)).unwrap();
    let d = Daemon::start(dir.path());
    assert!(!d.client().status().unwrap().modified);
}

#[test]
fn stop_closes_everything_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    let mut idle = d.client();
    idle.status().unwrap();
    let mut c = d.client();
    c.change(&Request::Power { on: false }).unwrap(); // something to save
    assert_eq!(c.request(&Request::Stop).unwrap(), Reply::Done { revision: 0 });
    d.join();

    let f = d.fake.lock().unwrap();
    assert!(f.dropped, "audio torn down");
    assert!(f.saved_before_drop, "settings saved before the audio went away");
    drop(f);
    assert!(!d.socket.exists(), "socket removed");
    assert!(matches!(idle.status(), Err(e) if e.is_disconnect()), "idle clients are disconnected");
    assert!(matches!(Client::connect(&d.socket), Err(ClientError::NotRunning)));
    // The folder can host a new daemon straight away.
    let d2 = Daemon::start(&d.dir);
    d2.client().status().unwrap();
}

#[test]
fn the_stop_flag_shuts_down_like_a_signal() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    let mut c = d.client();
    c.status().unwrap();
    d.stop.store(true, Ordering::Relaxed);
    d.join();
    assert!(d.fake.lock().unwrap().dropped);
    assert!(!d.socket.exists());
}

#[test]
fn only_one_daemon_per_socket_and_stale_sockets_are_replaced() {
    let dir = tempfile::tempdir().unwrap();
    // (A umask of 002 leaves it group-writable, which the daemon refuses.)
    std::fs::set_permissions(dir.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let socket = dir.path().join("daemon.sock");
    {
        let _first = server::bind(&socket).unwrap();
        let second = server::bind(&socket);
        assert!(second.err().unwrap().downcast_ref::<AlreadyRunning>().is_some());
    }
    // A crashed daemon leaves its socket file behind; nobody is listening on it.
    let crashed = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    drop(crashed);
    assert!(socket.exists());
    assert!(matches!(Client::connect(&socket), Err(ClientError::NotRunning)));
    let _again = server::bind(&socket).unwrap();
}

#[test]
fn spectrum_follows_the_audio() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut c = d.client();
    assert!(c.spectrum(20).unwrap().iter().all(|l| *l == 0.0), "silence");
    let tone: Vec<f32> = (0..8192).map(|i| (i as f32 * std::f32::consts::TAU * 1000.0 / 48000.0).sin() * 0.5).collect();
    d.fake.lock().unwrap().pending = tone;
    wait_until("samples to be collected", || d.fake.lock().unwrap().pending.is_empty());
    std::thread::sleep(Duration::from_millis(50));
    let levels = c.spectrum(20).unwrap();
    assert_eq!(levels.len(), 20);
    let loudest = levels.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
    assert_eq!(loudest, 10);
    assert_eq!(c.spectrum(100_000).unwrap().len(), 512, "capped");
}

#[test]
fn a_dead_pipeline_stops_the_daemon_with_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Daemon::start(dir.path());
    let mut c = d.client();
    c.change(&Request::Power { on: false }).unwrap();
    d.fake.lock().unwrap().lost = Some("PipeWire went away".into());
    let err = d.join_result().unwrap_err();
    assert!(format!("{err:#}").contains("PipeWire went away"), "{err:#}");
    assert!(!d.socket.exists(), "the socket is released, so a new daemon can start");
    assert!(d.fake.lock().unwrap().dropped);
    assert!(matches!(c.status(), Err(e) if e.is_disconnect()));
    // The change made before is not lost.
    let d2 = Daemon::start(dir.path());
    assert!(!d2.client().state().unwrap().power);
}

#[test]
fn socket_and_folder_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let run = dir.path().join("run");
    std::fs::create_dir(&run).unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
    let socket = run.join("daemon.sock");
    let bound = server::bind(&socket).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&run), 0o755, "an existing folder is left as it is");
    assert_eq!(mode(&socket), 0o600);
    drop(bound);

    // A folder Tonelift makes is private.
    let fresh = dir.path().join("fresh/run");
    drop(server::bind(&fresh.join("daemon.sock")).unwrap());
    assert_eq!(mode(&fresh), 0o700);

    // A folder others can write to is refused.
    let open = dir.path().join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o777)).unwrap();
    let err = server::bind(&open.join("daemon.sock")).err().unwrap();
    assert!(format!("{err:#}").contains("others can write"), "{err:#}");

    // A symlink in place of the folder is refused rather than followed.
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let err = server::bind(&link.join("daemon.sock")).err().unwrap();
    assert!(format!("{err:#}").contains("not a folder"), "{err:#}");
}
