// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// `tlift status --follow` and the status-bar formats.
//
// Following subscribes to the daemon: it pushes a summary whenever something changes, so
// nothing is polled. One line is printed per change (repeats are skipped), flushed at
// once, which is what Waybar (exec without interval), Polybar (tail = true) and i3blocks
// (interval = persist) expect. When the daemon is not running, a "stopped" line is
// printed and Tonelift waits for the daemon's socket to appear (inotify on its folder), with a
// slow retry as a fallback.

use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use clap::ValueEnum;
use tonelift_daemon::protocol::Summary;
use tonelift_daemon::{Client, ClientError, paths};
use serde_json::json;

/// Retry connecting this often even without a sign of the daemon.
const RETRY: Duration = Duration::from_secs(10);
/// The socket's file appears a moment before the daemon accepts connections on it: after
/// something was created, try this often, this many times.
const SOON: Duration = Duration::from_millis(50);
const SOON_TRIES: u32 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Format {
    /// A sentence for people.
    Human,
    /// The summary as JSON, with "running".
    Json,
    /// Waybar custom module JSON: text, alt, class, tooltip.
    Waybar,
    /// Text with Polybar colour tags.
    Polybar,
    /// i3blocks JSON (format=json): full_text, short_text, color.
    I3blocks,
}

/// What a bar should look like: on, off, bypass, stopped or error.
fn class(s: Option<&Summary>) -> &'static str {
    match s {
        None => "stopped",
        Some(s) if s.error.is_some() => "error",
        Some(s) if s.bypass => "bypass",
        Some(s) if !s.power => "off",
        Some(_) => "on",
    }
}

fn color(class: &str) -> &'static str {
    match class {
        "on" => "#6edc78",
        "bypass" => "#ffb03b",
        "error" => "#f06060",
        _ => "#7d7d8c",
    }
}

/// How names (preset, device, error text) must be written for the bar that shows them.
/// Only these values are escaped: Tonelift's own text and the user's --template are not, so a
/// template may use the bar's markup on purpose.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Escape {
    Plain,
    /// Waybar shows text and tooltips as Pango markup: & < > must be entities.
    Pango,
    /// Polybar has no escape for "%{" (a tag, even a click action that runs a command):
    /// a zero-width word joiner after every % keeps a name from ever opening one.
    Polybar,
}

/// A name made safe for one line of output and for the bar.
fn clean(value: &str, escape: Escape) -> String {
    // Newlines and other control characters would split the line protocol.
    let value: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    match escape {
        Escape::Plain => value,
        Escape::Pango => value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"),
        Escape::Polybar => value.replace('%', "%\u{2060}"),
    }
}

/// Fills a template: {state} {power} {preset} {modified} {output} {sink} {layout}
/// {channels}. Everything but {state} is empty while Tonelift is stopped. One pass: a name
/// that looks like a placeholder ("{sink}") stays as it is.
pub fn fill(template: &str, s: Option<&Summary>) -> String {
    fill_escaped(template, s, Escape::Plain)
}

fn fill_escaped(template: &str, s: Option<&Summary>, escape: Escape) -> String {
    let value = |key: &str| -> Option<String> {
        let get = |f: &dyn Fn(&Summary) -> String| s.map(f).unwrap_or_default();
        Some(match key {
            "state" => class(s).to_string(),
            "power" => get(&|s| if s.power { "on" } else { "off" }.into()),
            "preset" => clean(&get(&|s| s.preset.clone()), escape),
            "modified" => get(&|s| if s.modified { "*" } else { "" }.into()),
            "output" => clean(&get(&|s| s.output_short.clone()), escape),
            "sink" => clean(&get(&|s| s.output.clone()), escape),
            "layout" => clean(&get(&|s| s.layout.clone()), escape),
            "channels" => get(&|s| s.channels.to_string()),
            _ => return None,
        })
    };
    let mut out = String::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').and_then(|close| value(&after[..close]).map(|v| (close, v))) {
            Some((close, v)) => {
                out.push_str(&v);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    // The template itself may hold anything, but never a line break.
    out.replace(['\n', '\r'], " ")
}

/// Short text for a bar.
fn bar_text(s: Option<&Summary>, template: Option<&str>, escape: Escape) -> String {
    if let Some(t) = template {
        return fill_escaped(t, s, escape);
    }
    match class(s) {
        "stopped" => "Tonelift stopped".into(),
        "off" => "Tonelift off".into(),
        "bypass" => "Tonelift A/B".into(),
        "error" => "Tonelift error".into(),
        _ => fill_escaped("Tonelift {preset}{modified}", s, escape),
    }
}

/// Several lines for a tooltip or a person.
fn details(s: Option<&Summary>, escape: Escape) -> String {
    let Some(s) = s else { return "Tonelift is not running".into() };
    let power = match (s.power, s.route) {
        (_, false) => "not in the audio path",
        (true, _) => "on",
        (false, _) => "off (audio goes straight to the device)",
    };
    let mut lines = vec![
        format!("Tonelift: {power}{}", if s.bypass { ", A/B bypass" } else { "" }),
        format!("Preset: {}{}", clean(&s.preset, escape), if s.modified { " (modified)" } else { "" }),
        format!("Output: {}", clean(&s.output_short, escape)),
        format!("Layout: {}{}", clean(&s.layout, escape), if s.forced_channels.is_some() { " (forced)" } else { "" }),
        format!("Audio: {}", if s.streaming { "streaming" } else { "waiting" }),
    ];
    if let Some(e) = &s.error {
        lines.push(format!("Error: {}", clean(e, escape)));
    }
    lines.join("\n")
}

/// One line in the chosen format.
pub fn render(format: Format, s: Option<&Summary>, template: Option<&str>) -> String {
    let class = class(s);
    match format {
        Format::Human => match (s, template) {
            (_, Some(t)) => fill(t, s),
            (None, None) => "Tonelift: not running".into(),
            (Some(s), None) => {
                let state = match class {
                    "off" => "off",
                    "bypass" => "on, A/B bypass",
                    "error" => "error",
                    _ => "on",
                };
                format!(
                    "Tonelift: {state} · {}{} · {} · {}{}",
                    clean(&s.preset, Escape::Plain),
                    if s.modified { "*" } else { "" },
                    clean(&s.output_short, Escape::Plain),
                    clean(&s.layout, Escape::Plain),
                    if s.streaming { "" } else { " · waiting" }
                )
            }
        },
        Format::Json => match s {
            None => json!({ "running": false }).to_string(),
            Some(s) => {
                let mut v = serde_json::to_value(s).expect("summary serializes");
                v["running"] = true.into();
                v["state"] = class.into();
                v.to_string()
            }
        },
        Format::Waybar => json!({
            "text": bar_text(s, template, Escape::Pango),
            "alt": class,
            "class": class,
            "tooltip": details(s, Escape::Pango),
        })
        .to_string()
        // Waybar rewrites "\x" before parsing JSON; spell a backslash so it never forms one.
        .replace("\\\\", "\\u005c"),
        Format::Polybar => format!("%{{F{}}}{}%{{F-}}", color(class), bar_text(s, template, Escape::Polybar)),
        // i3bar shows full_text as plain text unless the user turns on Pango markup.
        Format::I3blocks => json!({
            "full_text": bar_text(s, template, Escape::Plain),
            "short_text": if class == "on" { "Tonelift".to_string() } else { format!("Tonelift {class}") },
            "color": color(class),
        })
        .to_string(),
    }
}

/// The current summary, or None when the daemon is not running.
pub fn current() -> Result<Option<Summary>> {
    match Client::connect_default().and_then(|c| c.subscribe()).and_then(|mut s| s.recv()) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.is_disconnect() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Prints a line per change until stdout closes.
pub fn follow(format: Format, template: Option<&str>) -> Result<()> {
    let socket = paths::socket();
    let watch = SocketWatch::new(&socket);
    let mut soon = 0;
    let mut out = Printer { last: None, out: std::io::stdout() };
    loop {
        match Client::connect_default().and_then(|c| c.subscribe()) {
            Ok(mut sub) => loop {
                match sub.recv() {
                    Ok(s) => {
                        if !out.print(render(format, Some(&s), template)) {
                            return Ok(());
                        }
                    }
                    Err(e) if e.is_disconnect() => break,
                    Err(e) => return Err(e.into()),
                }
            },
            Err(e) if e.is_disconnect() => {}
            Err(ClientError::Protocol(e)) => return Err(anyhow::anyhow!(e)),
            Err(e) => return Err(e.into()),
        }
        if !out.print(render(format, None, template)) {
            return Ok(());
        }
        soon = if watch.wait(if soon > 0 { SOON } else { RETRY }) { SOON_TRIES } else { soon.saturating_sub(1) };
    }
}

struct Printer {
    last: Option<String>,
    out: std::io::Stdout,
}

impl Printer {
    /// Prints a line unless it repeats the last one. False once stdout is gone (the bar
    /// quit), which ends following.
    fn print(&mut self, line: String) -> bool {
        if self.last.as_ref() == Some(&line) {
            return true;
        }
        let mut lock = self.out.lock();
        let ok = writeln!(lock, "{line}").and_then(|_| lock.flush()).is_ok();
        self.last = Some(line);
        ok
    }
}

/// Wakes up when something is created in the socket's folder (the daemon starting).
struct SocketWatch {
    fd: Option<OwnedFd>,
}

impl SocketWatch {
    fn new(socket: &Path) -> SocketWatch {
        use std::os::unix::ffi::OsStrExt;
        let Some(dir) = socket.parent() else { return SocketWatch { fd: None } };
        // The daemon makes this folder too (private); making it here lets us watch it
        // from the start. An existing folder is never changed.
        if !dir.exists() {
            use std::os::unix::fs::DirBuilderExt;
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
        }
        let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return SocketWatch { fd: None } };
        // SAFETY: plain syscalls; the fd is owned from here on.
        unsafe {
            let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
            if fd < 0 {
                return SocketWatch { fd: None };
            }
            let fd = OwnedFd::from_raw_fd(fd);
            if libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), libc::IN_CREATE | libc::IN_MOVED_TO) < 0 {
                return SocketWatch { fd: None };
            }
            SocketWatch { fd: Some(fd) }
        }
    }

    /// Waits for an event in the folder, or `max`. True if there was one.
    fn wait(&self, max: Duration) -> bool {
        let Some(fd) = &self.fd else {
            std::thread::sleep(max);
            return false;
        };
        let mut pfd = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd; then draining a non-blocking fd into a local buffer.
        unsafe {
            let created = libc::poll(&mut pfd, 1, max.as_millis() as i32) > 0;
            let mut buf = [0u8; 4096];
            while libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) > 0 {}
            created
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> Summary {
        Summary {
            power: true,
            route: true,
            preset: "Music".into(),
            modified: true,
            output: "alsa_output.hp".into(),
            output_short: "Headphones".into(),
            layout: "5.1".into(),
            channels: 6,
            streaming: true,
            ..Default::default()
        }
    }

    #[test]
    fn formats() {
        let s = summary();
        assert_eq!(render(Format::Human, Some(&s), None), "Tonelift: on · Music* · Headphones · 5.1");
        assert_eq!(render(Format::Human, None, None), "Tonelift: not running");
        assert_eq!(render(Format::Polybar, Some(&s), None), "%{F#6edc78}Tonelift Music*%{F-}");
        let w: serde_json::Value = serde_json::from_str(&render(Format::Waybar, Some(&s), None)).unwrap();
        assert_eq!((w["text"].as_str(), w["class"].as_str()), (Some("Tonelift Music*"), Some("on")));
        assert!(w["tooltip"].as_str().unwrap().contains("Output: Headphones"));
        let i: serde_json::Value = serde_json::from_str(&render(Format::I3blocks, None, None)).unwrap();
        assert_eq!((i["full_text"].as_str(), i["color"].as_str()), (Some("Tonelift stopped"), Some("#7d7d8c")));
        let off = Summary { power: false, ..summary() };
        assert_eq!(render(Format::Polybar, Some(&off), None), "%{F#7d7d8c}Tonelift off%{F-}");
        let ab = Summary { bypass: true, ..summary() };
        assert_eq!(class(Some(&ab)), "bypass");
    }

    #[test]
    fn names_cannot_break_a_bar() {
        let s = Summary { preset: "R&B <3 %{A1:rm -rf ~:}x%{A} \\x\n{sink}".into(), ..summary() };
        // Waybar: Pango entities, a backslash Waybar cannot misread, one line.
        let w = render(Format::Waybar, Some(&s), None);
        assert!(!w.contains('\n'));
        assert!(!w.contains("\\\\x"), "{w}");
        let v: serde_json::Value = serde_json::from_str(&w).unwrap();
        assert_eq!(v["text"], "Tonelift R&amp;B &lt;3 %{A1:rm -rf ~:}x%{A} \\x {sink}*");
        assert!(v["tooltip"].as_str().unwrap().contains("R&amp;B &lt;3"));
        // Polybar: no "%{" survives from a name, so no tag and no click action.
        let p = render(Format::Polybar, Some(&s), None);
        assert_eq!(p.matches("%{").count(), 2, "only Tonelift's own colour tags: {p}");
        // A name that looks like a placeholder is not filled in.
        assert!(render(Format::Human, Some(&s), None).contains("{sink}"));
        assert_eq!(fill("{preset}", Some(&s)), "R&B <3 %{A1:rm -rf ~:}x%{A} \\x {sink}");
        // i3blocks and JSON keep the name as it is (JSON-escaped).
        let i: serde_json::Value = serde_json::from_str(&render(Format::I3blocks, Some(&s), None)).unwrap();
        assert!(i["full_text"].as_str().unwrap().starts_with("Tonelift R&B <3"));
        // The user's own template markup is left alone.
        let t: serde_json::Value = serde_json::from_str(&render(Format::Waybar, Some(&summary()), Some("<b>{preset}</b>"))).unwrap();
        assert_eq!(t["text"], "<b>Music</b>");
    }

    #[test]
    fn templates() {
        let s = summary();
        let t = Some("{state}|{power}|{preset}{modified}|{output}|{sink}|{layout}|{channels}");
        assert_eq!(render(Format::Human, Some(&s), t), "on|on|Music*|Headphones|alsa_output.hp|5.1|6");
        assert_eq!(render(Format::Human, None, t), "stopped||||||");
        let w: serde_json::Value = serde_json::from_str(&render(Format::Waybar, Some(&s), Some("♪ {preset}"))).unwrap();
        assert_eq!(w["text"], "♪ Music");
    }
}
