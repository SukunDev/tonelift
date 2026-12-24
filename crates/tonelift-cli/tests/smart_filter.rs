// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Tonelift as a WirePlumber smart filter (the normal, routing mode), end to end.
//
// This runs in a private audio stack: its own PipeWire, WirePlumber (routing policy only,
// no hardware) and pipewire-pulse, in temporary runtime, config and state folders, with
// null sinks as devices. A routing Tonelift on the user's own session would take the user's
// apps' audio, so it is never run there by tests. Skipped without the PipeWire binaries.

use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

struct Stack {
    dir: tempfile::TempDir,
    procs: Vec<Child>,
    daemon: Option<Child>,
    app: Option<Child>,
    modules: Vec<(String, String)>,
}

impl Stack {
    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }

    /// A command that talks to the private stack, and to its own Tonelift.
    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env("XDG_RUNTIME_DIR", self.path("run"))
            .env("PIPEWIRE_RUNTIME_DIR", self.path("run"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("TONELIFT_SOCKET", self.path("tl.sock"))
            .env("TONELIFT_CONFIG_DIR", self.path("tlconfig"))
            .env("TONELIFT_AUDIT_LOG", self.path("audit.log"))
            .env("TONELIFT_DEVICE_WAIT_MS", "3000")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("PIPEWIRE_REMOTE")
            .env_remove("PULSE_SERVER")
            .env_remove("TONELIFT_INSTANCE")
            .env_remove("TONELIFT_DEVICE_PREFIX");
        c
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        self.cmd(program).args(args).output().unwrap()
    }

    fn ok(&self, program: &str, args: &[&str]) -> String {
        let out = self.run(program, args);
        assert!(out.status.success(), "{program} {args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn tlift(&self, args: &[&str]) -> String {
        self.ok(env!("CARGO_BIN_EXE_tlift"), args)
    }

    fn start(&mut self) {
        for d in ["run", "config/wireplumber/wireplumber.conf.d", "state", "tlconfig"] {
            std::fs::create_dir_all(self.path(d)).unwrap();
        }
        use std::os::unix::fs::PermissionsExt;
        // Tonelift refuses a socket folder that others can write to, which a umask of 002 (usual on
        // Debian and Fedora) makes of the temporary folder.
        for d in [self.path("run"), self.dir.path().to_path_buf()] {
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::write(
            self.path("config/wireplumber/wireplumber.conf.d/90-test.conf"),
            "wireplumber.profiles = { tonelift-test = { inherits = [ policy, mixin.systemwide-session ] } }\n",
        )
        .unwrap();
        self.start_servers();
    }

    fn spawn(&self, program: &str, args: &[&str]) -> Child {
        self.cmd(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
    }

    fn start_servers(&mut self) {
        // Sockets left by a killed server would look like a running one.
        for f in ["run/pipewire-0", "run/pipewire-0-manager", "run/pulse/native"] {
            let _ = std::fs::remove_file(self.path(f));
        }
        self.procs.push(self.spawn("pipewire", &[]));
        wait_until("pipewire", || self.path("run/pipewire-0").exists());
        self.procs.push(self.spawn("wireplumber", &["--profile", "tonelift-test"]));
        self.procs.push(self.spawn("pipewire-pulse", &[]));
        // (Not pactl yet: it can make the socket's folder just before the server does, which then fails.)
        wait_until("pipewire-pulse's socket", || self.path("run/pulse/native").exists());
        wait_until("pipewire-pulse", || self.run("pactl", &["info"]).status.success());
        self.wait_for_wireplumber();
    }

    /// WirePlumber owns the "filters" metadata, so it is there once WirePlumber runs.
    fn wait_for_wireplumber(&self) {
        wait_until("wireplumber", || self.filter_metadata().contains("Found \"filters\""));
    }

    /// Ends PipeWire with `signal`, and then the servers and the app that depended on it.
    fn stop_servers(&mut self, signal: &str) {
        send(signal, &self.procs[0]);
        self.procs[0].wait().unwrap();
        for c in self.procs.iter_mut().skip(1).chain(self.app.as_mut()) {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.procs.clear();
        self.modules.clear();
        self.app = None;
    }

    fn restart_wireplumber(&mut self) {
        send("KILL", &self.procs[1]);
        self.procs[1].wait().unwrap();
        wait_until("the filters metadata to go", || !self.filter_metadata().contains("Found \"filters\""));
        self.procs[1] = self.spawn("wireplumber", &["--profile", "tonelift-test"]);
        self.wait_for_wireplumber();
    }

    fn kill_daemon(&mut self) {
        let mut d = self.daemon.take().unwrap();
        d.kill().unwrap();
        d.wait().unwrap();
    }

    /// Two devices, the headphones being the default, as the user chose it.
    fn add_devices(&mut self) {
        self.add_sink("dev_hdmi", 673, "front-left,front-right");
        self.add_sink("dev_hp", 1009, "front-left,front-right");
    }

    /// Tonelift is in the path (or, with power off, out of it), exactly once, and the
    /// device is the default.
    fn expect_power(&self, on: bool) {
        let want = if on { "tonelift_sink" } else { "dev_hp" };
        wait_until(&format!("the app to play to {want}"), || self.stream_on("test-app").as_deref() == Some(want));
        assert_eq!(self.status()["power"], on);
        assert_eq!(self.default_sink(), "dev_hp");
        // A disabled filter's output is not linked to anything.
        let output = if on { Some("dev_hp") } else { None };
        wait_until(&format!("Tonelift's output to be on {output:?}"), || self.stream_on("tonelift_output").as_deref() == output);
        let sinks: Value = serde_json::from_str(&self.ok("pactl", &["-f", "json", "list", "sinks"])).unwrap();
        assert_eq!(sinks.as_array().unwrap().iter().filter(|s| s["name"] == "tonelift_sink").count(), 1);
        // One entry, for the sink that exists, with the right value: nothing stale.
        let node = self.sinks()["tonelift_sink"].1;
        // (On a busy system pw-metadata now and then exits before the entries reach it.)
        let mut meta = String::new();
        wait_until("the filters metadata", || {
            meta = self.filter_metadata();
            meta.contains("filter.smart.disabled")
        });
        let entries: Vec<&str> = meta.lines().filter(|l| l.contains("filter.smart.disabled")).collect();
        assert_eq!(entries.len(), 1, "{meta}");
        assert!(entries[0].contains(&format!("id:{node} key:'filter.smart.disabled' value:'{}'", !on)), "{meta}");
    }

    fn add_sink(&mut self, name: &str, priority: u32, map: &str) {
        let channels = map.split(',').count();
        let out = self.ok(
            "pactl",
            &[
                "load-module",
                "module-null-sink",
                &format!("sink_name={name}"),
                &format!("channels={channels}"),
                &format!("channel_map={map}"),
                &format!("sink_properties=priority.session={priority} priority.driver={priority} device.description={name}"),
            ],
        );
        self.modules.push((name.into(), out.trim().into()));
        wait_until(name, || self.sinks().contains_key(name));
    }

    fn remove_sink(&mut self, name: &str) {
        let i = self.modules.iter().position(|(n, _)| n == name).unwrap();
        let (_, m) = self.modules.remove(i);
        self.ok("pactl", &["unload-module", &m]);
    }

    /// name -> (pactl index, node id)
    fn sinks(&self) -> std::collections::HashMap<String, (u64, u64)> {
        let v: Value = serde_json::from_str(&self.ok("pactl", &["-f", "json", "list", "sinks"])).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let id = s["properties"]["object.id"].as_str().and_then(|i| i.parse().ok()).unwrap_or(0);
                (s["name"].as_str().unwrap().to_string(), (s["index"].as_u64().unwrap(), id))
            })
            .collect()
    }

    /// Which sink a stream (by node.name) is linked to.
    fn stream_on(&self, node: &str) -> Option<String> {
        let sinks = self.sinks();
        let v: Value = serde_json::from_str(&self.ok("pactl", &["-f", "json", "list", "sink-inputs"])).unwrap();
        let index = v.as_array()?.iter().find(|i| i["properties"]["node.name"] == node)?["sink"].as_u64()?;
        sinks.into_iter().find(|(_, (i, _))| *i == index).map(|(n, _)| n)
    }

    fn default_sink(&self) -> String {
        self.ok("pactl", &["get-default-sink"]).trim().to_string()
    }

    fn filter_metadata(&self) -> String {
        self.ok("pw-metadata", &["-n", "filters"])
    }

    fn status(&self) -> Value {
        serde_json::from_str(&self.tlift(&["status", "--json"])).unwrap()
    }

    fn start_daemon(&mut self) {
        let d = self.cmd(env!("CARGO_BIN_EXE_tlift")).arg("daemon").stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        self.daemon = Some(d);
        wait_until("the daemon", || self.run(env!("CARGO_BIN_EXE_tlift"), &["status", "--json"]).status.success());
    }

    /// An app that plays to whatever the default is, like most apps.
    fn start_app(&mut self) {
        let app = self
            .cmd("pw-cat")
            .args(["-p", "--raw", "--format", "f32", "--rate", "48000", "--channels", "2", "-P", "node.name=test-app", "-"])
            // (Given as a file name, some versions of pw-cat refuse it.)
            .stdin(std::fs::File::open("/dev/zero").unwrap())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.app = Some(app);
        wait_until("the app's stream", || self.stream_on("test-app").is_some());
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        for c in [self.app.as_mut(), self.daemon.as_mut()].into_iter().flatten() {
            let _ = c.kill();
            let _ = c.wait();
        }
        for c in self.procs.iter_mut().rev() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn send(signal: &str, to: &Child) {
    assert!(Command::new("kill").args([&format!("-{signal}"), &to.id().to_string()]).status().unwrap().success());
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let since = Instant::now();
    while !cond() {
        assert!(since.elapsed() < Duration::from_secs(10), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn have(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok()
}

/// A running private stack, or None (skipped) without the programs it needs.
fn stack() -> Option<Stack> {
    if !["pipewire", "wireplumber", "pipewire-pulse", "pactl", "pw-metadata", "pw-cat"].iter().all(|p| have(p)) {
        eprintln!("skipped: PipeWire, WirePlumber or their tools are missing");
        return None;
    }
    let mut s = Stack { dir: tempfile::tempdir().unwrap(), procs: Vec::new(), daemon: None, app: None, modules: Vec::new() };
    s.start();
    s.add_devices();
    s.ok("pactl", &["set-default-sink", "dev_hp"]);
    Some(s)
}

#[test]
fn tonelift_as_a_smart_filter() {
    let Some(mut s) = stack() else { return };
    s.ok("pactl", &["set-sink-volume", "dev_hp", "30%"]);

    // A Tonelift from before smart filters left its sink as WirePlumber's remembered default.
    s.ok("pw-metadata", &["0", "default.configured.audio.sink", r#"{ "name": "tonelift_sink" }"#, "Spa:String:JSON"]);

    // A crashed Tonelift's entry for a node that is gone: removed at start.
    s.ok("pw-metadata", &["-n", "filters", "4242", "filter.smart.disabled", "true"]);

    // ---- start: in the path, and the device stays the default ---------------------------
    s.start_daemon();
    s.start_app();
    wait_until("the app to go through Tonelift", || s.stream_on("test-app").as_deref() == Some("tonelift_sink"));
    assert_eq!(s.default_sink(), "dev_hp", "the default stays the device (volume keys keep working on it)");
    assert!(s.ok("pw-metadata", &["0", "default.configured.audio.sink"]).contains("dev_hp"), "the stale default was handed back");
    assert_eq!(s.stream_on("tonelift_output").as_deref(), Some("dev_hp"));
    assert_eq!(s.status()["output"], "dev_hp");
    assert!(s.ok("pactl", &["get-sink-volume", "dev_hp"]).contains("30%"), "the device's volume is untouched");
    s.expect_power(true);
    assert!(!s.filter_metadata().contains("id:4242 "), "stale entry removed: {}", s.filter_metadata());

    // ---- power off and on: the filter is disabled, the default never changes ---------------
    s.tlift(&["set", "--power", "0"]);
    wait_until("the app to go straight to the device", || s.stream_on("test-app").as_deref() == Some("dev_hp"));
    assert_eq!(s.default_sink(), "dev_hp");
    s.tlift(&["set", "--power", "1"]);
    wait_until("the app to go through Tonelift again", || s.stream_on("test-app").as_deref() == Some("tonelift_sink"));
    assert_eq!(s.default_sink(), "dev_hp");

    // ---- choosing an output makes it the default; Tonelift follows -------------------------
    s.tlift(&["set", "--output", "dev_hdmi"]);
    wait_until("Tonelift to play to HDMI", || s.stream_on("tonelift_output").as_deref() == Some("dev_hdmi"));
    assert_eq!(s.default_sink(), "dev_hdmi");
    assert_eq!(s.stream_on("test-app").as_deref(), Some("tonelift_sink"));
    assert_eq!(s.status()["output"], "dev_hdmi");

    // ---- the device goes away: WirePlumber picks the next default, Tonelift follows --------
    s.remove_sink("dev_hdmi");
    wait_until("Tonelift to follow to the headphones", || s.status()["output"] == "dev_hp");
    assert_eq!(s.stream_on("tonelift_output").as_deref(), Some("dev_hp"));
    assert_eq!(s.stream_on("test-app").as_deref(), Some("tonelift_sink"));
    let audit = std::fs::read_to_string(s.path("audit.log")).unwrap();
    assert!(audit.lines().any(|l| l.contains("\"change\":\"output\"") && l.contains("\"new\":\"dev_hp\"") && l.contains("session-manager")), "{audit}");

    // ---- a 5.1 default: the sink is rebuilt, and is a filter again --------------------------
    s.add_sink("dev_51", 1100, "front-left,front-right,front-center,lfe,rear-left,rear-right");
    s.tlift(&["set", "--output", "dev_51"]);
    wait_until("the 5.1 sink", || s.status()["layout"] == "5.1");
    wait_until("the app through the new sink", || s.stream_on("test-app").as_deref() == Some("tonelift_sink"));
    assert_eq!(s.stream_on("tonelift_output").as_deref(), Some("dev_51"));
    // One entry, the new sink's (PipeWire may give it the old one's id).
    let new_node = s.sinks()["tonelift_sink"].1;
    let mut meta = String::new();
    wait_until("the new sink's entry", || {
        meta = s.filter_metadata();
        meta.contains(&format!("id:{new_node} key:'filter.smart.disabled' value:'false'"))
    });
    assert_eq!(meta.matches("filter.smart.disabled").count(), 1, "the old sink's entry is gone: {meta}");

    // ---- stop: nothing left behind, the default untouched -----------------------------------
    s.tlift(&["stop"]);
    wait_until("the app straight to the device", || s.stream_on("test-app").as_deref() == Some("dev_51"));
    assert_eq!(s.default_sink(), "dev_51");
    assert!(!s.sinks().contains_key("tonelift_sink"));
    assert!(!s.filter_metadata().contains("filter.smart.disabled"), "{}", s.filter_metadata());
    assert!(!s.path("tl.sock").exists());
}

/// PipeWire goes away under a routing Tonelift and comes back, as systemd would bring it and
/// the daemon back: the daemon stops with an error, and the next one is in the path again.
fn pipewire_restarts(signal: &str) {
    let Some(mut s) = stack() else { return };
    s.start_daemon();
    s.start_app();
    s.expect_power(true);
    // WirePlumber writes the chosen default to disk after a moment.
    let state = s.path("state/wireplumber/default-nodes");
    wait_until("the default to be saved", || std::fs::read_to_string(&state).is_ok_and(|t| t.contains("dev_hp")));

    s.stop_servers(signal);
    let mut d = s.daemon.take().unwrap();
    let mut status = None;
    wait_until("the daemon to stop", || {
        status = d.try_wait().unwrap();
        status.is_some()
    });
    assert!(!status.unwrap().success(), "an error status, so that systemd starts it again");
    assert!(!s.path("tl.sock").exists());

    s.start_servers();
    s.add_devices();
    s.start_daemon();
    s.start_app();
    s.expect_power(true);
}

#[test]
fn pipewire_crashes() {
    pipewire_restarts("KILL");
}

#[test]
fn pipewire_is_restarted() {
    pipewire_restarts("TERM");
}

#[test]
fn tonelift_crashes() {
    let Some(mut s) = stack() else { return };
    s.start_daemon();
    s.start_app();
    s.expect_power(true);

    let gone = |s: &Stack| {
        wait_until("the app to go straight to the device", || s.stream_on("test-app").as_deref() == Some("dev_hp"));
        assert_eq!(s.default_sink(), "dev_hp");
        assert!(!s.sinks().contains_key("tonelift_sink"));
    };
    s.kill_daemon();
    gone(&s);
    s.start_daemon();
    s.expect_power(true);

    // The same with power off, which must be remembered.
    s.tlift(&["set", "--power", "0"]);
    s.expect_power(false);
    let settings = s.path("tlconfig/settings.toml");
    wait_until("the settings to be saved", || std::fs::read_to_string(&settings).is_ok_and(|t| t.contains("power = false")));
    s.kill_daemon();
    gone(&s);
    s.start_daemon();
    s.expect_power(false);
    s.tlift(&["set", "--power", "1"]);
    s.expect_power(true);
}

/// A session manager without smart filters, like WirePlumber 0.4: apps play past Tonelift, and it
/// says so instead of claiming to be in the path.
#[test]
fn a_session_manager_without_smart_filters() {
    let Some(mut s) = stack() else { return };
    let conf = s.path("config/wireplumber/wireplumber.conf.d/90-test.conf");
    let with = std::fs::read_to_string(&conf).unwrap();
    let without = with.replace("mixin.systemwide-session ]", "mixin.systemwide-session ], metadata.filters = disabled");
    assert_ne!(with, without);
    std::fs::write(&conf, without).unwrap();
    send("KILL", &s.procs[1]);
    s.procs[1].wait().unwrap();
    s.procs[1] = s.spawn("wireplumber", &["--profile", "tonelift-test"]);
    wait_until("wireplumber", || s.ok("pw-metadata", &["-n", "default"]).contains("Found \"default\""));
    assert!(!s.filter_metadata().contains("Found"));

    s.start_daemon();
    s.start_app();
    wait_until("the app to play to the device", || s.stream_on("test-app").as_deref() == Some("dev_hp"));
    assert!(s.status()["error"].as_str().is_some_and(|e| e.contains("WirePlumber 0.5")), "{}", s.status());
    let text = s.tlift(&["status"]);
    assert!(!text.contains("goes through Tonelift"), "{text}");

    // With smart filters back, the problem is gone and Tonelift is in the path.
    std::fs::write(&conf, with).unwrap();
    send("KILL", &s.procs[1]);
    s.procs[1].wait().unwrap();
    s.procs[1] = s.spawn("wireplumber", &["--profile", "tonelift-test"]);
    s.wait_for_wireplumber();
    let since = Instant::now();
    while !s.status()["error"].is_null() {
        assert!(since.elapsed() < Duration::from_secs(20), "{}", s.status());
        std::thread::sleep(Duration::from_millis(200));
    }
    s.expect_power(true);
}

/// Power lives in metadata that WirePlumber owns and loses when it restarts, while Tonelift's
/// sink keeps running. Tonelift must state it again.
fn wireplumber_restarts(power_at_start: bool) {
    let Some(mut s) = stack() else { return };
    std::fs::write(s.path("tlconfig/settings.toml"), format!("power = {power_at_start}\n")).unwrap();
    s.start_daemon();
    s.start_app();
    s.expect_power(power_at_start);
    s.tlift(&["set", "--power", if power_at_start { "0" } else { "1" }]);
    s.expect_power(!power_at_start);

    s.restart_wireplumber();
    let node = s.sinks()["tonelift_sink"].1;
    let entry = format!("id:{node} key:'filter.smart.disabled' value:'{power_at_start}'");
    wait_until("the power to be stated again", || s.filter_metadata().contains(&entry));
    s.expect_power(!power_at_start);
}

#[test]
fn wireplumber_restarts_after_power_off() {
    wireplumber_restarts(true);
}

#[test]
fn wireplumber_restarts_after_power_on() {
    wireplumber_restarts(false);
}
