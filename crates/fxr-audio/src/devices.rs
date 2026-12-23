// Copyright (C) 2026  fxr contributors. AGPL-3.0-or-later.
//
// Output-device housekeeping through `pactl` (pipewire-pulse), which every PipeWire
// desktop ships. Kept out of the audio thread: these calls spawn processes.

use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// Node name of fxr's virtual sink.
pub const SINK_NAME: &str = "fxr_sink";
/// Node name of fxr's playback stream (the one that feeds the real device).
pub const OUTPUT_STREAM_NAME: &str = "fxr_output";

/// Set FXR_INSTANCE=name to run a separate fxr whose nodes are fxr_sink_name and
/// fxr_output_name (tests use it so they never touch the user's own fxr).
fn instance() -> Option<&'static str> {
    static INSTANCE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    INSTANCE
        .get_or_init(|| std::env::var("FXR_INSTANCE").ok().filter(|s| !s.is_empty()))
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

/// Any fxr's virtual sink, this instance's or another's.
pub fn is_fxr_sink(name: &str) -> bool {
    name == SINK_NAME || name.starts_with("fxr_sink_")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sink {
    pub name: String,
    pub description: String,
    /// pactl's channel map, e.g. "front-left,front-right".
    pub channel_map: String,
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

/// Every real output device, i.e. all sinks except fxr's own.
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
            (!is_fxr_sink(name)).then(|| Sink {
                name: name.to_string(),
                description: description.to_string(),
                channel_map: channel_map.to_string(),
            })
        })
        .collect())
}

pub fn default_sink() -> Result<String> {
    Ok(pactl(&["get-default-sink"])?.trim().to_string())
}

pub fn set_default_sink(name: &str) -> Result<()> {
    pactl(&["set-default-sink", name]).map(drop)
}

/// The real device to play to: the current default, unless that is fxr itself (left over
/// from a crash), in which case the first other sink.
pub fn pick_output(sinks: &[Sink]) -> Result<String> {
    let current = default_sink().unwrap_or_default();
    if !current.is_empty() && !is_fxr_sink(&current) && sinks.iter().any(|s| s.name == current) {
        return Ok(current);
    }
    sinks.first().map(|s| s.name.clone()).context("no audio output device found")
}

/// Moves fxr's playback stream to another device.
pub fn move_output_stream(sink: &str) -> Result<()> {
    let json: Value = serde_json::from_str(&pactl(&["-f", "json", "list", "sink-inputs"])?)
        .context("unexpected `pactl list sink-inputs` output")?;
    let index = json
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["properties"]["node.name"].as_str() == Some(output_stream_name()))
        .and_then(|i| i["index"].as_u64())
        .context("fxr's output stream is not running")?;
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

/// Sets fxr's sink and output stream to 100% on every channel, so routing audio through
/// fxr does not change how loud it is. The streams appear in pipewire-pulse shortly after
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
    bail!("fxr's sink did not appear in pipewire-pulse")
}

/// A sink with this name exists (fxr's own included).
pub fn sink_exists(name: &str) -> Result<bool> {
    Ok(list_sinks_raw()?.iter().any(|s| s["name"].as_str() == Some(name)))
}

/// The output the session manager falls back to by name: WirePlumber remembers the last
/// default the user (or fxr) chose, and makes that sink the default again whenever it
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
        let out = "Found \"default\" metadata 0\nupdate: id:0 key:'default.configured.audio.sink' value:'{ \"name\": \"fxr_sink\" }' type:'Spa:String:JSON'\n";
        assert_eq!(super::parse_configured_default(out).as_deref(), Some("fxr_sink"));
        assert_eq!(super::parse_configured_default("Found \"default\" metadata 0\n"), None);
    }
}
