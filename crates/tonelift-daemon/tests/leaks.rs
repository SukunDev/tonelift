// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Connections must not leak threads. This counts the process's threads, so it lives in
// its own test binary where nothing else runs alongside it.

mod common;

use std::io::Write;
use std::os::unix::net::UnixStream;

use common::{Daemon, audit_entries, tasks, wait_until};

#[test]
fn clients_come_and_go_without_leaking_or_disturbing_audio() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let mut keeper = d.client();
    let start_rev = keeper.status().unwrap().revision;
    let engine_before = d.fake.lock().unwrap().engine.clone();
    // The audit log is opened with its first entry, and stays open.
    audit_entries(&dir.path().join("audit.log"), 1);
    let baseline = tasks();
    let fds = open_fds();

    for i in 0..200 {
        let mut c = d.client();
        c.status().unwrap();
        if i % 3 == 0 {
            // Some vanish mid-request.
            let mut raw = UnixStream::connect(&d.socket).unwrap();
            raw.write_all(b"{\"cmd\":\"sta").unwrap();
        }
    }
    // A client that reconnects picks up exactly where things were.
    let mut again = d.client();
    assert_eq!(again.status().unwrap().revision, start_rev);
    assert_eq!(d.fake.lock().unwrap().engine, engine_before, "audio untouched");
    drop(again);
    wait_until("client threads and descriptors to go", || tasks() <= baseline && open_fds() == fds);
    assert!(keeper.status().is_ok());

    // Status-bar subscribers that come and go (a bar restarting) are noticed and
    // cleaned up even though nothing changes for them to be sent.
    for _ in 0..30 {
        let mut sub = d.client().subscribe().unwrap();
        sub.recv().unwrap();
    }
    let mut raw = UnixStream::connect(&d.socket).unwrap();
    raw.write_all(b"{\"cmd\":\"subscribe\"}\n").unwrap();
    drop(raw);
    wait_until("subscriber threads and descriptors to go", || tasks() <= baseline && open_fds() == fds);
}


fn open_fds() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}
