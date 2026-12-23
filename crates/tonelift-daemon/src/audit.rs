// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The audit log: every change to what Tonelift does (power, A/B, output, channels, presets,
// the sound itself, stopping the daemon), who asked for it, and the old and new values.
//
// Who asked comes from the kernel, not from the request: the socket's peer credentials
// (SO_PEERCRED) give the client's pid and uid when it connects, and its executable and
// command line are read from /proc at that moment, so a client cannot claim to be someone
// else and a recycled pid cannot be mistaken for the original client.
//
// Writing never holds up the daemon: entries go through a bounded queue to a writer
// thread. If the queue is full (the disk is stuck) entries are dropped and counted; if
// writing fails the daemon logs that once and carries on.
//
// One JSON object per line in $XDG_STATE_HOME/tonelift/audit.log (TONELIFT_AUDIT_LOG overrides),
// mode 0600, rotated to audit.log.1 past 1 MB.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};

use crate::server::log;

/// Entries waiting to be written before new ones are dropped.
const QUEUE: usize = 1024;
const ROTATE_AT: u64 = 1 << 20;
/// Longest command line kept.
const MAX_CMD: usize = 200;

/// Who sent a request, as the kernel reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClientInfo {
    pub pid: u32,
    pub uid: u32,
    /// The client's executable ("" if it could not be read).
    pub exe: String,
    /// "tui", "cli", "ipc" (any other program), "daemon" (Tonelift itself) or
    /// "session-manager" (WirePlumber moved Tonelift's output and Tonelift followed).
    pub source: String,
    /// The client's command line, shortened.
    pub cmd: String,
}

impl ClientInfo {
    /// The peer of a connection, or None if the kernel does not say.
    pub fn of(stream: &UnixStream) -> Option<ClientInfo> {
        use std::os::fd::AsRawFd;
        let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: getsockopt writes at most `len` bytes into `cred`.
        let r = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut cred as *mut libc::ucred).cast(),
                &mut len,
            )
        };
        (r == 0).then(|| ClientInfo::from_pid(cred.pid as u32, cred.uid))
    }

    pub fn from_pid(pid: u32, uid: u32) -> ClientInfo {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.display().to_string()).unwrap_or_default();
        let argv: Vec<String> = std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|b| b.split(|c| *c == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
            .unwrap_or_default();
        let source = classify(&exe, &argv).to_string();
        let mut cmd: String = argv.join(" ").chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        if cmd.chars().count() > MAX_CMD {
            cmd = cmd.chars().take(MAX_CMD).collect::<String>() + "…";
        }
        ClientInfo { pid, uid, exe, source, cmd }
    }

    /// Tonelift itself, for changes it makes on its own (following devices).
    pub fn daemon() -> ClientInfo {
        ClientInfo {
            pid: std::process::id(),
            uid: unsafe { libc::getuid() },
            exe: std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default(),
            source: "daemon".into(),
            cmd: String::new(),
        }
    }

    /// The session manager (WirePlumber), for changes Tonelift observed rather than made: it
    /// moved Tonelift's output stream and Tonelift followed. It is not a client, so no pid.
    pub fn session_manager() -> ClientInfo {
        ClientInfo { pid: 0, uid: 0, exe: String::new(), source: "session-manager".into(), cmd: String::new() }
    }

    /// "cli pid 1234 (tlift set --power 0)"
    pub fn describe(&self) -> String {
        if self.pid == 0 {
            self.source.clone()
        } else if self.cmd.is_empty() {
            format!("{} pid {}", self.source, self.pid)
        } else {
            format!("{} pid {} ({})", self.source, self.pid, self.cmd)
        }
    }
}

/// What kind of client this is: Tonelift's UI, Tonelift's command line, or anything else.
fn classify(exe: &str, argv: &[String]) -> &'static str {
    let name = exe.rsplit('/').next().unwrap_or("").trim_end_matches(" (deleted)");
    if name != "tlift" {
        return "ipc";
    }
    match argv.iter().skip(1).find(|a| !a.starts_with('-')).map(String::as_str) {
        None | Some("tui") => "tui",
        _ => "cli",
    }
}

#[derive(Serialize)]
struct Entry {
    ts: String,
    change: String,
    old: Value,
    new: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    client: ClientInfo,
}

enum Msg {
    Entry(Box<Entry>),
    /// Flush and stop; answer on the channel when done.
    Close(mpsc::Sender<()>),
}

/// The audit log's front end, used by the daemon's main loop. Cheap to call.
pub struct Audit {
    tx: Option<SyncSender<Msg>>,
    dropped: Arc<AtomicU64>,
}

impl Audit {
    /// Starts the writer. With `path` None nothing is written (but `record` still works).
    pub fn start(path: Option<PathBuf>) -> Audit {
        let dropped = Arc::new(AtomicU64::new(0));
        let Some(path) = path else { return Audit { tx: None, dropped } };
        let (tx, rx) = mpsc::sync_channel::<Msg>(QUEUE);
        let spawned = std::thread::Builder::new().name("tonelift-audit".into()).spawn(move || writer(path, rx));
        match spawned {
            Ok(_) => Audit { tx: Some(tx), dropped },
            Err(e) => {
                log(&format!("audit log disabled: cannot start its writer: {e}"));
                Audit { tx: None, dropped }
            }
        }
    }

    /// Records a change. `error` is set for a change that was refused.
    pub fn record(&self, client: &ClientInfo, change: &str, old: Value, new: Value, error: Option<String>) {
        let Some(tx) = &self.tx else { return };
        let entry = Entry { ts: timestamp(SystemTime::now()), change: change.into(), old, new, error, client: client.clone() };
        match tx.try_send(Msg::Entry(Box::new(entry))) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                // Never wait for the disk: drop it, and say how many were dropped.
                if self.dropped.fetch_add(1, Ordering::Relaxed) == 0 {
                    log("audit log is not keeping up; dropping entries");
                }
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }

    /// Entries dropped because the writer could not keep up.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Lets the writer finish what is queued, waiting at most `timeout` (a stuck disk is
    /// left behind rather than holding up shutdown).
    pub fn close(&mut self, timeout: Duration) {
        let Some(tx) = self.tx.take() else { return };
        let (done_tx, done) = mpsc::channel();
        let deadline = std::time::Instant::now() + timeout;
        let mut msg = Msg::Close(done_tx);
        loop {
            match tx.try_send(msg) {
                Ok(()) => break,
                Err(TrySendError::Full(m)) if std::time::Instant::now() < deadline => {
                    msg = m;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => return,
            }
        }
        let _ = done.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()));
    }
}

impl Drop for Audit {
    fn drop(&mut self) {
        self.close(Duration::from_millis(500));
    }
}

fn writer(path: PathBuf, rx: mpsc::Receiver<Msg>) {
    let mut file: Option<std::fs::File> = None;
    let mut failing = false;
    for msg in rx {
        let entry = match msg {
            Msg::Entry(e) => e,
            Msg::Close(done) => {
                let _ = done.send(());
                return;
            }
        };
        let line = match serde_json::to_string(&entry) {
            Ok(l) => l,
            Err(_) => continue,
        };
        // A human-readable copy for the daemon's own log (the journal under systemd).
        let what = match &entry.error {
            None => format!("{}: {} -> {}", entry.change, entry.old, entry.new),
            Some(e) => format!("{} refused ({e}): {} -> {}", entry.change, entry.old, entry.new),
        };
        log(&format!("audit: {what} by {}", entry.client.describe()));
        let written = (|| -> std::io::Result<()> {
            if std::fs::metadata(&path).is_ok_and(|m| m.len() > ROTATE_AT) {
                file = None;
                std::fs::rename(&path, path.with_extension("log.1"))?;
            }
            if file.is_none() {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                file = Some(std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path)?);
            }
            let f = file.as_mut().expect("opened above");
            writeln!(f, "{line}")?;
            f.flush()
        })();
        match written {
            Ok(()) if failing => {
                failing = false;
                log(&format!("audit log {} is writable again", path.display()));
            }
            Ok(()) => {}
            Err(e) => {
                file = None; // reopen next time
                if !failing {
                    failing = true;
                    log(&format!("cannot write the audit log {}: {e} (Tonelift keeps running)", path.display()));
                }
            }
        }
    }
}

/// RFC 3339 in UTC with milliseconds, e.g. 2026-12-23T08:23:00.123Z.
pub fn timestamp(t: SystemTime) -> String {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60,
        d.subsec_millis()
    )
}

/// The differences between two sounds, as {"field": [old, new]}; empty if they sound the
/// same. Small float noise is ignored.
pub fn sound_diff(old: &crate::protocol::Sound, new: &crate::protocol::Sound) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    let mut num = |name: &str, a: f64, b: f64| {
        if (a - b).abs() > 1e-6 {
            out.insert(name.into(), json!([a, b]));
        }
    };
    num("master_gain", old.master_gain, new.master_gain);
    num("balance", old.balance, new.balance);
    num("volume_leveling", old.volume_leveling, new.volume_leveling);
    num("clarity", old.effects.clarity, new.effects.clarity);
    num("ambience", old.effects.ambience, new.effects.ambience);
    num("surround", old.effects.surround, new.effects.surround);
    num("dynamic_boost", old.effects.dynamic_boost, new.effects.dynamic_boost);
    num("bass", old.effects.bass, new.effects.bass);
    num("filter_q", old.eq.filter_q, new.eq.filter_q);
    if old.eq.bands != new.eq.bands {
        out.insert("eq_bands".into(), json!([old.eq.bands, new.eq.bands]));
    } else {
        let changed: Vec<usize> = (0..old.eq.bands)
            .filter(|&i| {
                let g = |s: &crate::protocol::Sound| s.eq.gains.get(i).copied().unwrap_or(0.0);
                let f = |s: &crate::protocol::Sound| s.eq.freqs.get(i).copied().unwrap_or(0.0);
                (g(old) - g(new)).abs() > 1e-6 || (f(old) - f(new)).abs() > 1e-3
            })
            .collect();
        for i in changed {
            let g = |s: &crate::protocol::Sound| s.eq.gains.get(i).copied().unwrap_or(0.0);
            out.insert(format!("eq_gain_{i}"), json!([g(old), g(new)]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        let t = UNIX_EPOCH + Duration::from_millis(1_798_014_180_123); // 2026-12-23 08:23:00.123
        assert_eq!(timestamp(t), "2026-12-23T08:23:00.123Z");
        let leap = UNIX_EPOCH + Duration::from_secs(951_782_400); // 2000-02-29
        assert_eq!(timestamp(leap), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn sources() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(classify("/home/u/.local/bin/tlift", &a(&["tlift"])), "tui");
        assert_eq!(classify("/usr/bin/tlift", &a(&["tlift", "tui", "--no_route"])), "tui");
        assert_eq!(classify("/usr/bin/tlift", &a(&["tlift", "set", "--power", "0"])), "cli");
        assert_eq!(classify("/usr/bin/tlift (deleted)", &a(&["tlift", "status", "--follow"])), "cli");
        assert_eq!(classify("/usr/bin/socat", &a(&["socat", "-", "UNIX:tonelift"])), "ipc");
        // A program merely named like Tonelift in its arguments is still "ipc".
        assert_eq!(classify("/usr/bin/python3", &a(&["tlift", "set"])), "ipc");
    }

    #[test]
    fn sound_diffs_ignore_noise() {
        let a = crate::protocol::Sound::default();
        let mut b = a.clone();
        b.effects.bass = 5.0;
        b.eq.gains = vec![0.0, 0.0, 3.0];
        b.master_gain = 1e-9;
        let d = sound_diff(&a, &b);
        assert_eq!(d.len(), 2, "{d:?}");
        assert_eq!(d["bass"], json!([0.0, 5.0]));
        assert_eq!(d["eq_gain_2"], json!([0.0, 3.0]));
        assert!(sound_diff(&a, &a).is_empty());
    }
}
