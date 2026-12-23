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
        std::fs::set_permissions(self.path("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(
            self.path("config/wireplumber/wireplumber.conf.d/90-test.conf"),
            "wireplumber.profiles = { tonelift-test = { inherits = [ policy, mixin.systemwide-session ] } }\n",
        )
        .unwrap();
        let spawn = |s: &Stack, program: &str, args: &[&str]| {
            s.cmd(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
        };
        let pw = spawn(self, "pipewire", &[]);
        self.procs.push(pw);
        wait_until("pipewire", || self.path("run/pipewire-0").exists());
        let wp = spawn(self, "wireplumber", &["--profile", "tonelift-test"]);
        self.procs.push(wp);
        let pulse = spawn(self, "pipewire-pulse", &[]);
        self.procs.push(pulse);
        wait_until("pipewire-pulse", || self.run("pactl", &["info"]).status.success());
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
            .args(["-p", "--raw", "--format", "f32", "--rate", "48000", "--channels", "2", "-P", "node.name=test-app", "/dev/zero"])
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

#[test]
fn tonelift_as_a_smart_filter() {
    if !["pipewire", "wireplumber", "pipewire-pulse", "pactl", "pw-metadata", "pw-cat"].iter().all(|p| have(p)) {
        eprintln!("skipped: PipeWire, WirePlumber or their tools are missing");
        return;
    }
    let mut s = Stack { dir: tempfile::tempdir().unwrap(), procs: Vec::new(), daemon: None, app: None, modules: Vec::new() };
    s.start();
    s.add_sink("dev_hdmi", 673, "front-left,front-right");
    s.add_sink("dev_hp", 1009, "front-left,front-right");
    s.ok("pactl", &["set-default-sink", "dev_hp"]);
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
    let node = s.sinks()["tonelift_sink"].1;
    assert!(s.filter_metadata().contains(&format!("id:{node} key:'filter.smart.disabled' value:'false'")), "{}", s.filter_metadata());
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
    let new_node = s.sinks()["tonelift_sink"].1;
    assert_ne!(new_node, node);
    let meta = s.filter_metadata();
    assert!(meta.contains(&format!("id:{new_node} key:'filter.smart.disabled' value:'false'")), "{meta}");
    assert!(!meta.contains(&format!("id:{node} ")), "the old sink's entry is gone: {meta}");

    // ---- stop: nothing left behind, the default untouched -----------------------------------
    s.tlift(&["stop"]);
    wait_until("the app straight to the device", || s.stream_on("test-app").as_deref() == Some("dev_51"));
    assert_eq!(s.default_sink(), "dev_51");
    assert!(!s.sinks().contains_key("tonelift_sink"));
    assert!(!s.filter_metadata().contains("filter.smart.disabled"), "{}", s.filter_metadata());
    assert!(!s.path("tl.sock").exists());
}
