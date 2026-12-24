// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Output-device housekeeping through `pactl` (pipewire-pulse), which every PipeWire
// desktop ships. Kept out of the audio thread: these calls spawn processes.

use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// Node name of Tonelift's virtual sink.
pub const SINK_NAME: &str = "tonelift_sink";
/// Node name of Tonelift's playback stream (the one that feeds the real device).
pub const OUTPUT_STREAM_NAME: &str = "tonelift_output";

/// Set TONELIFT_INSTANCE=name to run a separate Tonelift whose nodes are tonelift_sink_name and
/// tonelift_output_name (tests use it so they never touch the user's own Tonelift).
fn instance() -> Option<&'static str> {
    static INSTANCE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    INSTANCE
        .get_or_init(|| std::env::var("TONELIFT_INSTANCE").ok().filter(|s| !s.is_empty()))
        .as_deref()
}

/// The virtual sink's node name for this process.
pub fn sink_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| instance().map_or(SINK_NAME.into(), |i| format!("{SINK_NAME}_{i}")))
}

/// The playback stream's node name for this process.
pub fn output_stream_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| instance().map_or(OUTPUT_STREAM_NAME.into(), |i| format!("{OUTPUT_STREAM_NAME}_{i}")))
}

/// Any Tonelift's virtual sink, this instance's or another's.
pub fn is_tonelift_sink(name: &str) -> bool {
    name == SINK_NAME || name.starts_with("tonelift_sink_")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    pub name: String,
    pub description: String,
    /// pactl's channel map, e.g. "front-left,front-right".
    pub channel_map: String,
    /// The session manager's priority for it (priority.session; higher is preferred).
    pub priority: i64,
    /// Its active port can play: false for, say, an HDMI output with nothing connected.
    pub available: bool,
}

fn pactl(args: &[&str]) -> Result<String> {
    let out = Command::new("pactl")
        .args(args)
        .output()
        .context("cannot run pactl (install pipewire-pulse / libpulse)")?;
    if !out.status.success() {
        bail!("pactl {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every real output device, i.e. all sinks except Tonelift's own.
pub fn list_sinks() -> Result<Vec<Sink>> {
    let json: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "sinks"])?)
        .context("unexpected `pactl list sinks` output")?;
    Ok(json
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = s["name"].as_str()?;
            let description = s["description"].as_str().unwrap_or(name);
            let channel_map = s["channel_map"].as_str().unwrap_or("front-left,front-right");
            let priority = s["properties"]["priority.session"]
                .as_str()
                .and_then(|p| p.parse().ok())
                .or_else(|| s["properties"]["priority.session"].as_i64())
                .unwrap_or(0);
            // A sink without ports (a virtual one) counts as available.
            let active = s["active_port"].as_str();
            let available = s["ports"]
                .as_array()
                .and_then(|ports| ports.iter().find(|p| p["name"].as_str() == active))
                .is_none_or(|p| p["availability"].as_str() != Some("not available"));
            (!is_tonelift_sink(name) && visible(name)).then(|| Sink {
                name: name.to_string(),
                description: description.to_string(),
                channel_map: channel_map.to_string(),
                priority,
                available,
            })
        })
        .collect())
}

/// PipeWire's stand-in sink, present while no real device exists (early at login).
pub const PLACEHOLDER_SINK: &str = "auto_null";

/// A sink that is only there until a real device appears.
pub fn is_placeholder(name: &str) -> bool {
    name == PLACEHOLDER_SINK
}

/// TONELIFT_DEVICE_PREFIX limits the devices Tonelift sees to sinks named with that prefix. Tests
/// set it so Tonelift only ever plays to their own null sinks, never to a real device.
fn visible(name: &str) -> bool {
    static PREFIX: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    match PREFIX.get_or_init(|| std::env::var("TONELIFT_DEVICE_PREFIX").ok().filter(|p| !p.is_empty())) {
        Some(p) => name.starts_with(p.as_str()),
        None => true,
    }
}

pub fn default_sink() -> Result<String> {
    Ok(pactl(&["get-default-sink"])?.trim().to_string())
}

pub fn set_default_sink(name: &str) -> Result<()> {
    pactl(&["set-default-sink", name]).map(drop)
}

/// The real device to play to: the current default, unless that is Tonelift itself (left over
/// from a crash), in which case the first other sink.
pub fn pick_output(sinks: &[Sink]) -> Result<String> {
    let current = default_sink().unwrap_or_default();
    if sinks.iter().any(|s| s.name == current && s.available && !is_placeholder(&s.name)) {
        return Ok(current);
    }
    let ranked = rank_outputs(sinks);
    let names: Vec<&str> = sinks.iter().map(|s| s.name.as_str()).collect();
    ranked.first().map(|s| s.to_string()).or_else(|| choose_output(&names, "")).context("no audio output device found")
}

/// Real devices, best first, the way the session manager ranks them: those that can play
/// (their port is available) before those that cannot, then by priority. The placeholder
/// is not included.
pub fn rank_outputs(sinks: &[Sink]) -> Vec<&str> {
    let mut real: Vec<&Sink> = sinks.iter().filter(|s| !is_placeholder(&s.name) && !is_tonelift_sink(&s.name)).collect();
    real.sort_by_key(|s| (std::cmp::Reverse(s.available), std::cmp::Reverse(s.priority)));
    real.into_iter().map(|s| s.name.as_str()).collect()
}

/// The sink Tonelift's output stream is linked to right now, whoever put it there (Tonelift or the
/// session manager). None if the stream is not linked to any sink that exists.
pub fn output_stream_sink() -> Result<Option<String>> {
    let inputs: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "sink-inputs"])?)
        .context("unexpected `pactl list sink-inputs` output")?;
    let Some(index) = inputs
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["properties"]["node.name"].as_str() == Some(output_stream_name()))
        .and_then(|i| i["sink"].as_u64())
    else {
        return Ok(None);
    };
    Ok(list_sinks_raw()?
        .iter()
        .find(|s| s["index"].as_u64() == Some(index))
        .and_then(|s| s["name"].as_str())
        .map(String::from))
}

/// The device to play to among `devices`: the system default if it is a real device,
/// else the first real device, else the placeholder (PipeWire's auto_null) as a last
/// resort until a real one appears.
pub fn choose_output(devices: &[&str], system_default: &str) -> Option<String> {
    let real = |n: &&&str| !is_placeholder(n) && !is_tonelift_sink(n);
    if devices.contains(&system_default) && real(&&system_default) {
        return Some(system_default.to_string());
    }
    devices.iter().find(real).or(devices.first()).map(|d| d.to_string())
}

/// Tells when PipeWire's set of sinks (or the default) may have changed, from
/// `pactl subscribe`'s event stream, so Tonelift can react at once without polling.
pub struct SinkEvents {
    child: std::process::Child,
    flag: std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
}

impl SinkEvents {
    pub fn start() -> Result<SinkEvents> {
        use std::io::BufRead;
        let mut child = Command::new("pactl")
            .arg("subscribe")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("cannot run `pactl subscribe`")?;
        let out = child.stdout.take().context("no output from `pactl subscribe`")?;
        let flag = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let f = flag.clone();
        std::thread::Builder::new().name("tonelift-sink-events".into()).spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                // "Event 'new' on sink #57", "Event 'remove' on sink #57",
                // "Event 'change' on server #-1" (the default changed)
                if line.contains(" on sink #") || line.contains(" on server") {
                    let (m, cv) = &*f;
                    if let Ok(mut g) = m.lock() {
                        *g = true;
                        cv.notify_all();
                    }
                }
            }
        })?;
        Ok(SinkEvents { child, flag })
    }

    /// Whether anything happened since the last call (clears it).
    pub fn take(&self) -> bool {
        self.flag.0.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or(false)
    }

    /// Waits until something happens or `timeout` passes; true if something happened.
    pub fn wait(&self, timeout: std::time::Duration) -> bool {
        let (m, cv) = &*self.flag;
        let Ok(g) = m.lock() else { return false };
        match cv.wait_timeout_while(g, timeout, |happened| !*happened) {
            Ok((mut g, _)) => std::mem::take(&mut *g),
            Err(_) => false,
        }
    }
}

impl Drop for SinkEvents {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Moves Tonelift's playback stream to another device.
pub fn move_output_stream(sink: &str) -> Result<()> {
    let json: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "sink-inputs"])?)
        .context("unexpected `pactl list sink-inputs` output")?;
    let index = json
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["properties"]["node.name"].as_str() == Some(output_stream_name()))
        .and_then(|i| i["index"].as_u64())
        .context("Tonelift's output stream is not running")?;
    pactl(&["move-sink-input", &index.to_string(), sink]).map(drop)
}

/// Shortens device descriptions for display by dropping the prefix they all share
/// ("Alder Lake PCH-P High Definition Audio Controller HDMI 1" -> "HDMI 1").
pub fn short_names(sinks: &[Sink]) -> Vec<String> {
    if sinks.len() < 2 {
        return sinks.iter().map(|s| s.description.clone()).collect();
    }
    let first = &sinks[0].description;
    let mut prefix = first.len();
    for s in &sinks[1..] {
        prefix = prefix.min(
            first.char_indices().zip(s.description.chars()).take_while(|((_, a), b)| a == b).count(),
        );
    }
    // Cut at a word boundary so "Headphones" is not shown as "eadphones".
    let cut = first.char_indices().nth(prefix).map_or(first.len(), |(i, _)| i);
    let cut = first[..cut].rfind(' ').map_or(0, |i| i + 1);
    sinks
        .iter()
        .map(|s| {
            let short = s.description.get(cut..).unwrap_or(&s.description).trim();
            if short.is_empty() { s.description.clone() } else { short.to_string() }
        })
        .collect()
}

/// Sets Tonelift's sink and output stream to 100% on every channel, so routing audio through
/// Tonelift does not change how loud it is. The streams appear in pipewire-pulse shortly after
/// they connect, so this waits for them (up to about a second).
pub fn reset_volumes() -> Result<()> {
    for _ in 0..20 {
        let inputs: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "sink-inputs"])?)?;
        let output = inputs
            .as_array()
            .into_iter()
            .flatten()
            .find(|i| i["properties"]["node.name"].as_str() == Some(output_stream_name()))
            .and_then(|i| i["index"].as_u64());
        let sink_ready = list_sinks_raw()?.iter().any(|s| s["name"].as_str() == Some(sink_name()));
        if let (Some(index), true) = (output, sink_ready) {
            pactl(&["set-sink-volume", sink_name(), "100%"])?;
            pactl(&["set-sink-input-volume", &index.to_string(), "100%"])?;
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    bail!("Tonelift's sink did not appear in pipewire-pulse")
}

/// The PipeWire node id of a sink (not pactl's index), for metadata keyed by node.
pub fn sink_node_id(name: &str) -> Result<Option<u32>> {
    Ok(list_sinks_raw()?
        .iter()
        .find(|s| s["name"].as_str() == Some(name))
        .and_then(|s| s["properties"]["object.id"].as_str().and_then(|v| v.parse().ok())))
}

/// Whether the session manager can put a smart filter between the apps and the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterSupport {
    Yes,
    /// It runs, but has no smart filters: WirePlumber before 0.5, or another session manager.
    No,
    /// No session manager is running (yet).
    NoSessionManager,
}

/// Looks for the "filters" metadata, which WirePlumber has since smart filters exist (0.5).
/// Every session manager has the "default" one. While WirePlumber starts, `No` can be
/// reported for a moment.
pub fn filter_support() -> Result<FilterSupport> {
    if metadata_exists("filters")? {
        Ok(FilterSupport::Yes)
    } else if metadata_exists("default")? {
        Ok(FilterSupport::No)
    } else {
        Ok(FilterSupport::NoSessionManager)
    }
}

fn metadata_exists(name: &str) -> Result<bool> {
    let out = Command::new("pw-metadata").args(["-n", name]).output().context("cannot run pw-metadata")?;
    Ok(String::from_utf8_lossy(&out.stdout).contains(&format!("Found \"{name}\" metadata")))
}

/// Turns a smart filter on or off through WirePlumber's "filters" metadata, which the
/// session manager watches: apps' streams are moved into the filter or out of it.
pub fn set_filter_disabled(node: u32, disabled: bool) -> Result<()> {
    pw_metadata(&["-n", "filters", &node.to_string(), "filter.smart.disabled", if disabled { "true" } else { "false" }])
}

/// What the "filters" metadata says about `node`: whether the filter is disabled, or None if
/// it says nothing (or there is no such metadata, while WirePlumber is not running).
pub fn filter_disabled(node: u32) -> Result<Option<bool>> {
    // On a busy system pw-metadata now and then exits before the entries reach it (seen in
    // 8 of 2400 reads, never twice in a row), so "nothing" is only believed the second time.
    for _ in 0..2 {
        let out = Command::new("pw-metadata")
            .args(["-n", "filters", &node.to_string(), "filter.smart.disabled"])
            .output()
            .context("cannot run pw-metadata")?;
        if let Some(disabled) = parse_filter_disabled(&String::from_utf8_lossy(&out.stdout), node) {
            return Ok(Some(disabled));
        }
    }
    Ok(None)
}

fn parse_filter_disabled(text: &str, node: u32) -> Option<bool> {
    let entry = format!("id:{node} key:'filter.smart.disabled' value:'");
    text.lines().find_map(|l| l.split_once(&entry))?.1.split_once('\'')?.0.parse().ok()
}

/// Removes what Tonelift put in the "filters" metadata for `node`, so nothing is left for a
/// later node that gets the same id.
pub fn clear_filter_metadata(node: u32) -> Result<()> {
    pw_metadata(&["-n", "filters", "-d", &node.to_string(), "filter.smart.disabled"])
}

/// Removes "filter.smart.disabled" entries left for nodes that no longer exist (a Tonelift
/// that crashed could not remove its own), so a later filter that gets the same id is not
/// switched off by them.
pub fn clear_stale_filter_metadata() -> Result<()> {
    let meta = Command::new("pw-metadata").args(["-n", "filters"]).output().context("cannot run pw-metadata")?;
    let ids: Vec<u32> = String::from_utf8_lossy(&meta.stdout)
        .lines()
        .filter(|l| l.contains("key:'filter.smart.disabled'"))
        .filter_map(|l| l.split("id:").nth(1)?.split_whitespace().next()?.parse().ok())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let nodes = Command::new("pw-cli").args(["ls", "Node"]).output().context("cannot run pw-cli")?;
    let alive: Vec<u32> = String::from_utf8_lossy(&nodes.stdout)
        .lines()
        .filter_map(|l| l.trim().strip_prefix("id ")?.split(',').next()?.parse().ok())
        .collect();
    for id in ids.into_iter().filter(|i| !alive.contains(i)) {
        clear_filter_metadata(id)?;
    }
    Ok(())
}

fn pw_metadata(args: &[&str]) -> Result<()> {
    let out = Command::new("pw-metadata").args(args).output().context("cannot run pw-metadata")?;
    if !out.status.success() {
        bail!("pw-metadata {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// A sink with this name exists (Tonelift's own included).
pub fn sink_exists(name: &str) -> Result<bool> {
    Ok(list_sinks_raw()?.iter().any(|s| s["name"].as_str() == Some(name)))
}

/// The output the session manager falls back to by name: WirePlumber remembers the last
/// default the user (or Tonelift) chose, and makes that sink the default again whenever it
/// appears. None if it cannot be read (no pw-metadata) or is not set.
pub fn configured_default_sink() -> Option<String> {
    let out = Command::new("pw-metadata").args(["-n", "default", "0", "default.configured.audio.sink"]).output().ok()?;
    parse_configured_default(&String::from_utf8_lossy(&out.stdout))
}

fn parse_configured_default(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.contains("key:'default.configured.audio.sink'"))?;
    let value = line.split_once("value:'")?.1.rsplit_once("' type:")?.0;
    let json: Value = serde_json::from_str(value).ok()?;
    json["name"].as_str().map(String::from)
}

fn list_sinks_raw() -> Result<Vec<Value>> {
    let json: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "sinks"])?)?;
    Ok(json.as_array().cloned().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_configured_default() {
        let out = "Found \"default\" metadata 0\nupdate: id:0 key:'default.configured.audio.sink' value:'{ \"name\": \"tonelift_sink\" }' type:'Spa:String:JSON'\n";
        assert_eq!(super::parse_configured_default(out).as_deref(), Some("tonelift_sink"));
        assert_eq!(super::parse_configured_default("Found \"default\" metadata 0\n"), None);
    }

    #[test]
    fn reads_a_filters_power() {
        let out = "Found \"filters\" metadata 44\nupdate: id:160 key:'filter.smart.disabled' value:'false' type:'(null)'\nupdate: id:60 key:'filter.smart.disabled' value:'true' type:'(null)'\n";
        assert_eq!(super::parse_filter_disabled(out, 60), Some(true));
        assert_eq!(super::parse_filter_disabled(out, 160), Some(false));
        assert_eq!(super::parse_filter_disabled(out, 6), None);
        assert_eq!(super::parse_filter_disabled("Found \"filters\" metadata 44\n", 60), None);
    }

    #[test]
    fn devices_are_ranked_like_the_session_manager_does() {
        let sink = |n: &str, priority: i64, available: bool| super::Sink {
            name: n.into(),
            description: n.into(),
            channel_map: String::new(),
            priority,
            available,
        };
        // This laptop with the headphones unplugged: the HDMI outputs are listed first,
        // but nothing is connected to them.
        let sinks = [
            sink("hdmi3", 673, false),
            sink("hdmi2", 689, false),
            sink("hdmi1", 705, false),
            sink("speaker", 900, true),
            sink("auto_null", 2000, true),
        ];
        assert_eq!(super::rank_outputs(&sinks), ["speaker", "hdmi1", "hdmi2", "hdmi3"]);
        // Among available ones, priority decides.
        let sinks = [sink("a", 100, true), sink("b", 300, true), sink("c", 200, true)];
        assert_eq!(super::rank_outputs(&sinks), ["b", "c", "a"]);
    }

    #[test]
    fn the_placeholder_is_a_last_resort() {
        use super::choose_output as c;
        assert_eq!(c(&["auto_null", "hp", "hdmi"], "hdmi").as_deref(), Some("hdmi"));
        assert_eq!(c(&["auto_null", "hp"], "auto_null").as_deref(), Some("hp"), "not the placeholder while a device exists");
        assert_eq!(c(&["auto_null", "hp"], "tonelift_sink").as_deref(), Some("hp"));
        assert_eq!(c(&["auto_null"], "auto_null").as_deref(), Some("auto_null"));
        assert_eq!(c(&[], ""), None);
    }
}
