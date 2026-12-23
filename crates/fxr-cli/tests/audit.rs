// Copyright (C) 2026  fxr contributors. AGPL-3.0-or-later.
//
// The audit log with real client processes: several `fxr` commands at once and a program
// that is not fxr, each recorded with its own pid, executable and kind, from the kernel.

use std::path::Path;
use std::process::Command;

use fxr_daemon::testing::{Daemon, audit_changes as audit_entries};

fn fxr(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fxr"));
    c.env("FXR_SOCKET", dir.join("run/daemon.sock")).env("FXR_CONFIG_DIR", dir.join("config"));
    c
}

#[test]
fn each_client_process_is_recorded_as_itself() {
    let dir = tempfile::tempdir().unwrap();
    let d = Daemon::start(dir.path());
    let log = dir.path().join("audit.log");

    // Five commands at the same time, each a process of its own.
    let children: Vec<_> = [
        vec!["set", "--toggle_bypass"],
        vec!["set", "--output", "av"],
        vec!["set", "--channels", "8"],
        vec!["preset", "save", "Audit Test"],
        vec!["set", "--power", "0"],
    ]
    .into_iter()
    .map(|args| {
        let child = fxr(dir.path()).args(&args).spawn().unwrap();
        (child.id(), args.join(" "), child)
    })
    .collect();
    let mut expected = Vec::new();
    for (pid, args, mut child) in children {
        assert!(child.wait().unwrap().success(), "fxr {args}");
        expected.push((pid, args));
    }

    // A client that is not fxr, speaking the protocol directly.
    let py = Command::new("python3")
        .arg("-c")
        .arg(
            "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); \
             s.sendall(b'{\"cmd\":\"power\",\"on\":true,\"client\":\"fxr tui\"}\\n'); print(s.recv(200))",
        )
        .arg(dir.path().join("run/daemon.sock"))
        .output();
    let py_ok = py.as_ref().is_ok_and(|o| o.status.success());

    let entries = audit_entries(&log, if py_ok { 6 } else { 5 });
    let fxr_exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_fxr")).unwrap().display().to_string();
    for (pid, args) in &expected {
        let e = entries
            .iter()
            .find(|e| e["client"]["pid"] == *pid)
            .unwrap_or_else(|| panic!("no entry for pid {pid} (fxr {args}): {entries:#?}"));
        assert_eq!(e["client"]["source"], "cli", "{e}");
        assert_eq!(e["client"]["exe"], fxr_exe.as_str(), "{e}");
        assert!(e["client"]["cmd"].as_str().unwrap().ends_with(args.as_str()), "{e}");
    }
    let pids: std::collections::HashSet<_> = entries.iter().map(|e| e["client"]["pid"].as_u64()).collect();
    assert_eq!(pids.len(), entries.len(), "one entry per client process");
    let kinds: Vec<&str> = entries.iter().map(|e| e["change"].as_str().unwrap()).collect();
    for k in ["bypass", "output", "channels", "save_preset", "power"] {
        assert!(kinds.contains(&k), "{k} missing: {kinds:?}");
    }
    if py_ok {
        let e = entries.iter().find(|e| e["client"]["exe"].as_str().unwrap_or("").contains("python")).expect("python's entry");
        assert_eq!(e["client"]["source"], "ipc", "it said it was the TUI; the kernel says otherwise");
        assert_eq!((e["old"].as_bool(), e["new"].as_bool()), (Some(false), Some(true)));
    } else {
        eprintln!("python3 not available: skipped the non-fxr client");
    }
    drop(d);
}
