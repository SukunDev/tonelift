// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Starting and stopping the daemon from a client (`tlift start`, `tlift stop`, the TUI).
//
// `start` runs `tlift daemon` in its own session (so closing the terminal does not stop
// it), with output going to the log file, and returns once it answers on the socket.
// `stop` asks it to stop and waits until it has: audio back on the device, sink gone,
// process exited.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::client::{Client, ClientError};
use crate::paths;
use crate::protocol::Request;

const START_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Flags for `tlift daemon`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchArgs {
    pub output: Option<String>,
    pub channels: Option<usize>,
    pub auto_channels: bool,
    pub no_route: bool,
}

impl LaunchArgs {
    pub fn to_args(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(o) = &self.output {
            v.extend(["--output".to_string(), o.clone()]);
        }
        if let Some(c) = self.channels {
            v.extend(["--channels".to_string(), c.to_string()]);
        }
        if self.auto_channels {
            v.push("--auto_channels".into());
        }
        if self.no_route {
            v.push("--no_route".into());
        }
        v
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Started {
    /// A daemon was already running, with this pid.
    Already(u32),
    /// A new daemon is running, with this pid.
    New(u32),
}

/// The pid of the running daemon, if there is one.
pub fn running() -> Option<u32> {
    Client::connect_default().ok()?.hello().ok().map(|(_, pid)| pid)
}

/// Exit status of `tlift daemon` when another daemon already runs (the systemd unit does
/// not restart on it).
pub const EXIT_ALREADY_RUNNING: i32 = 73;

/// Name of the systemd user unit.
pub const UNIT: &str = "tonelift.service";

/// The user has enabled Tonelift's systemd user service, so the daemon belongs to systemd.
/// Never for a separate instance (TONELIFT_SOCKET / TONELIFT_INSTANCE), which the unit would not
/// match.
pub fn service_enabled() -> bool {
    if ["TONELIFT_SOCKET", "TONELIFT_INSTANCE"].iter().any(|v| std::env::var_os(v).is_some_and(|x| !x.is_empty())) {
        return false;
    }
    Command::new("systemctl")
        .args(["--user", "is-enabled", "--quiet", UNIT])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Runs `systemctl --user <verb> tonelift.service`.
pub fn systemctl(verb: &str) -> Result<()> {
    let out = Command::new("systemctl").args(["--user", verb, UNIT]).output().context("cannot run systemctl")?;
    if !out.status.success() {
        bail!("systemctl --user {verb} {UNIT}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// Waits until a daemon other than `old` answers; returns its pid.
pub fn wait_for_daemon(old: Option<u32>) -> Result<u32> {
    let since = Instant::now();
    loop {
        if let Some(pid) = running().filter(|p| Some(*p) != old) {
            return Ok(pid);
        }
        if since.elapsed() > START_TIMEOUT {
            bail!("the Tonelift daemon did not come up within {}s (journalctl --user -u tonelift)", START_TIMEOUT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Starts the daemon in the background unless one is running: through systemd when the
/// user enabled the service, otherwise as a process of its own.
pub fn start(args: &LaunchArgs) -> Result<Started> {
    if let Some(pid) = running() {
        return Ok(Started::Already(pid));
    }
    if service_enabled() {
        systemctl("start")?;
        let pid = wait_for_daemon(None)?;
        // The unit's command line is fixed; carry out the rest as requests.
        let mut c = Client::connect_default()?;
        if let Some(o) = &args.output {
            c.change(&Request::Output { sink: o.clone() })?;
        }
        if args.channels.is_some() || args.auto_channels {
            c.change(&Request::Channels { channels: args.channels })?;
        }
        return Ok(Started::New(pid));
    }
    let exe = daemon_exe()?;
    let log = paths::log_file();
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    rotate_log(&log);
    let log_start = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .with_context(|| format!("cannot open {}", log.display()))?;
    let mut cmd = Command::new(&exe);
    cmd.arg("daemon").args(args.to_args()).stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out);
    cmd.env_remove("TONELIFT_SYSTEMD"); // this one is not the systemd service
    // SAFETY: setsid is async-signal-safe and touches nothing but the new process.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().with_context(|| format!("cannot run {}", exe.display()))?;

    let since = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.code() == Some(EXIT_ALREADY_RUNNING) {
                // Another client started one at the same moment and won the lock.
                return Ok(Started::Already(wait_for_daemon(None)?));
            }
            let tail = log_since(&log, log_start);
            bail!("the Tonelift daemon exited ({status}):\n{}", tail.trim_end());
        }
        if let Ok(mut c) = Client::connect_default()
            && let Ok((_, pid)) = c.hello()
        {
            // Another client may have started one at the same moment; ours then exits.
            let ours = pid == child.id();
            // Reap the daemon when it eventually exits, so it never lingers as a zombie
            // of a long-running client such as the TUI.
            std::thread::spawn(move || child.wait());
            return Ok(if ours { Started::New(pid) } else { Started::Already(pid) });
        }
        if since.elapsed() > START_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            bail!("the Tonelift daemon did not start within {}s; see {}", START_TIMEOUT.as_secs(), log.display());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Stops the running daemon and waits until it is gone. Returns its pid, or None if no
/// daemon was running.
pub fn stop() -> Result<Option<u32>> {
    let mut client = match Client::connect_default() {
        Ok(c) => c,
        Err(ClientError::NotRunning) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let (_, pid) = client.hello()?;
    client.request(&Request::Stop)?;
    let socket = paths::socket();
    let since = Instant::now();
    while socket.exists() || process_alive(pid) {
        if since.elapsed() > STOP_TIMEOUT {
            bail!("the Tonelift daemon (pid {pid}) did not stop within {}s", STOP_TIMEOUT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(Some(pid))
}

/// The process exists and has not exited (a zombie counts as exited).
pub fn process_alive(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().next()) != Some("Z"),
        Err(_) => false,
    }
}

/// The Tonelift binary to run as the daemon: this one (TONELIFT_DAEMON_EXE overrides, for tests).
fn daemon_exe() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("TONELIFT_DAEMON_EXE").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    std::env::current_exe().context("cannot find the Tonelift executable")
}

/// Keeps the log small: past 1 MB it becomes daemon.log.1 (replacing the older one).
fn rotate_log(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
}

fn log_since(path: &Path, offset: u64) -> String {
    let text = std::fs::read(path).unwrap_or_default();
    String::from_utf8_lossy(text.get(offset as usize..).unwrap_or_default()).into_owned()
}
