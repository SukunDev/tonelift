// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// When PipeWire goes away (the session ends, PipeWire restarts) the backend must notice,
// so the daemon can stop instead of holding its socket with a dead pipeline.
//
// This starts a private PipeWire: its own runtime folder and an empty config folder (so
// the user's configuration is not loaded), no session manager, no devices. The user's
// own PipeWire is never touched. Skipped if the `pipewire` binary is missing.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tonelift_audio::{Backend, ChannelLayout, Config};

#[test]
fn backend_notices_pipewire_going_away() {
    if Command::new("pipewire").arg("--version").output().is_err() {
        eprintln!("skipped: no pipewire binary");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let runtime = dir.path().join("run");
    let config = dir.path().join("config");
    std::fs::create_dir_all(&runtime).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let mut pw = Command::new("pipewire")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("PIPEWIRE_RUNTIME_DIR", &runtime)
        .env("XDG_CONFIG_HOME", &config)
        .env_remove("PIPEWIRE_REMOTE")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let socket = runtime.join("pipewire-0");
    let since = Instant::now();
    while !socket.exists() {
        assert!(since.elapsed() < Duration::from_secs(5), "private PipeWire did not start");
        std::thread::sleep(Duration::from_millis(20));
    }

    // SAFETY: this test binary runs nothing else; the variables are set before any thread
    // reads them.
    unsafe {
        std::env::set_var("PIPEWIRE_RUNTIME_DIR", &runtime);
        std::env::set_var("PIPEWIRE_REMOTE", "pipewire-0");
    }
    let backend = Backend::start(Config::new("nowhere".into(), ChannelLayout::stereo()), tonelift_dsp::Settings::default())
        .expect("backend starts on the private PipeWire");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!backend.is_lost(), "alive while PipeWire runs");

    pw.kill().unwrap();
    pw.wait().unwrap();
    let since = Instant::now();
    while !backend.is_lost() {
        assert!(since.elapsed() < Duration::from_secs(5), "the backend never noticed PipeWire was gone");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(backend.stats().error().unwrap_or_default().contains("lost the connection"));
    let since = Instant::now();
    drop(backend); // must not hang on a dead connection
    assert!(since.elapsed() < Duration::from_secs(2));
}
