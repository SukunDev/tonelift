// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Drawing. Every interactive element records its screen rect in `app.hits` as it is
// drawn, so mouse handling always matches what is on screen.
//
// The look: panels are lighter surfaces on a dark page, with no boxes around them. In the
// spectrum colour means frequency: red for the bass through to blue for the treble, as with
// light. The equalizer has one colour for boost and one for cut. Everything else is neutral,
// plus one accent for what is on. When nothing is being processed (power off, A/B), the colours fade.

use std::time::Instant;

use tonelift_dsp::MAX_BANDS;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Paragraph;

use super::app::{ADVANCED, App, Control, EFFECTS, Hit, View, fader_half};

type Rgb = (u8, u8, u8);

const PAGE: Rgb = (17, 19, 27);
const SURFACE: Rgb = (27, 30, 42);
const RAISED: Rgb = (43, 48, 66);
const TRACK: Rgb = (66, 72, 96);
const MUTED: Rgb = (142, 149, 174);
const TEXT: Rgb = (229, 232, 243);
const ACCENT: Rgb = (92, 219, 187);
const WARN: Rgb = (255, 121, 121);

/// Equalizer gains above and below 0 dB.
const BOOST: Rgb = (255, 184, 82);
const CUT: Rgb = (118, 156, 255);

/// The frequency scale: bass, low mids, high mids, treble.
const LOW_TO_HIGH: [Rgb; 4] = [(255, 122, 102), (245, 200, 94), (96, 214, 170), (98, 172, 255)];

fn rgb(c: Rgb) -> Color {
    Color::Rgb(c.0, c.1, c.2)
}

/// `a` with `t` (0..1) of `b` mixed in.
fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let ch = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t.clamp(0.0, 1.0)).round() as u8;
    (ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

/// The colour of a frequency, 30 Hz to 18 kHz (the range of the spectrum) on a log scale.
fn freq_color(hz: f64) -> Rgb {
    let t = ((hz / 30.0).ln() / (18000.0f64 / 30.0).ln()).clamp(0.0, 1.0) * (LOW_TO_HIGH.len() - 1) as f64;
    let i = (t as usize).min(LOW_TO_HIGH.len() - 2);
    mix(LOW_TO_HIGH[i], LOW_TO_HIGH[i + 1], t - i as f64)
}

fn fg(c: Rgb) -> Style {
    Style::new().fg(rgb(c))
}

fn bold(c: Rgb) -> Style {
    fg(c).add_modifier(Modifier::BOLD)
}

/// Audio status shown in the footer.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Talking to the daemon; when false the rest is stale.
    pub connected: bool,
    pub streaming: bool,
    pub rate: u32,
    pub quantum: u32,
    /// "stereo", "5.1", ...
    pub layout: String,
    /// Output peaks per channel, with their labels.
    pub peaks: Vec<f32>,
    pub labels: Vec<String>,
    pub leveling_gain: f32,
    pub boost_gain: f32,
    pub underruns: u64,
    pub error: Option<String>,
}

/// Writes `text` at (x, y) clipped to `limit`, returning its rect.
fn put(buf: &mut Buffer, x: u16, y: u16, text: &str, style: Style, limit: u16) -> Rect {
    if x >= limit {
        return Rect::new(x, y, 0, 0);
    }
    let (end, _) = buf.set_stringn(x, y, text, (limit - x) as usize, style);
    Rect::new(x, y, end - x, 1)
}

/// A panel with its title on the first row. The last row is half surface, half page: the
/// panel's bottom padding and the gap below it. Returns the area for the content.
fn panel(buf: &mut Buffer, area: Rect, title: &str) -> Rect {
    let body = Rect { height: area.height.saturating_sub(1), ..area };
    buf.set_style(body, Style::new().bg(rgb(SURFACE)));
    for x in area.x..area.right() {
        buf.set_string(x, body.bottom(), "▀", fg(SURFACE).bg(rgb(PAGE)));
    }
    put(buf, area.x + 2, area.y, title, bold(MUTED), area.right());
    Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(2), area.height.saturating_sub(2))
}

/// The sound is being processed: power on, and not listening to the original.
fn live(app: &App) -> bool {
    app.power && !app.bypass
}

pub fn draw(f: &mut Frame, app: &mut App, status: &Status, spectrum: &[f32]) {
    let full = f.area();
    app.height = full.height;
    app.hits.clear();
    f.buffer_mut().set_style(full, fg(TEXT).bg(rgb(PAGE)));
    if full.width < 60 || full.height < 14 {
        let msg = Paragraph::new("Terminal too small: Tonelift needs at least 60x14.").style(fg(ACCENT));
        f.render_widget(msg, full);
        return;
    }

    const ADVANCED_ROWS: u16 = 4;
    const FOOTER: u16 = 2;
    let view = app.view();
    // With room to spare, the header's two rows stand apart.
    let header_h = if full.height >= if view == View::Pro { 36 } else { 18 } { 4 } else { 3 };
    let (eq_h, advanced_h) = if view == View::Pro {
        // The equalizer grows to 15 rows first, then the effects until they can spread out,
        // then the equalizer again. Odd, so that 0 dB has a row of its own.
        let free = full.height.saturating_sub(header_h + ADVANCED_ROWS + FOOTER);
        let h = free.saturating_sub(7).min(15).max(free.saturating_sub(12)).clamp(9, 27);
        (if h.is_multiple_of(2) { h - 1 } else { h }, ADVANCED_ROWS)
    } else {
        (0, 0)
    };
    let page = Rect { x: full.x + 1, width: full.width - 2, ..full };
    let [header, middle, eq, advanced, footer] = Layout::vertical([
        Constraint::Length(header_h),
        Constraint::Min(7),
        Constraint::Length(eq_h),
        Constraint::Length(advanced_h),
        Constraint::Length(FOOTER),
    ])
    .areas(page);

    let buf = f.buffer_mut();
    draw_header(buf, app, header);
    // The Lite view is a visualizer: the spectrum has the full width, over the effects. The
    // Pro view and very short terminals have them side by side.
    let [spec, effects] = if view == View::Lite && middle.height >= 12 {
        let effects_h = match middle.height {
            ..18 => 7,
            18..28 => 8,
            _ => 12,
        };
        Layout::vertical([Constraint::Min(5), Constraint::Length(effects_h)]).areas(middle)
    } else {
        let [effects, spec] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).spacing(1).areas(middle);
        [spec, effects]
    };
    draw_effects(buf, app, effects);
    draw_spectrum(buf, app, spec, spectrum, status.connected);
    if view == View::Pro {
        draw_eq(buf, app, eq);
        draw_advanced(buf, app, advanced);
    }
    draw_footer(buf, app, status, footer);
}

fn draw_header(buf: &mut Buffer, app: &mut App, area: Rect) {
    let limit = area.right();
    let y = area.y;

    // First row: the name, power, and on the right A/B and the view tabs.
    let x = put(buf, area.x + 1, y, "Tonelift", bold(TEXT), limit).right() + 2;
    let (text, style) = if app.power {
        (" ● ON ", bold(PAGE).bg(rgb(ACCENT)))
    } else {
        (" ○ OFF ", bold(WARN).bg(rgb(RAISED)))
    };
    let style = if app.focus == Control::Power { style.add_modifier(Modifier::UNDERLINED) } else { style };
    let r = put(buf, x, y, text, style, limit);
    app.hits.push((r, Hit::Power));

    let tabs = [(" Lite ", View::Lite), (" Pro ", View::Pro)];
    let mut x = limit - tabs.iter().map(|(t, _)| t.len() as u16).sum::<u16>();
    let ab = if app.bypass { " A/B: BYPASS " } else { " A/B " };
    let style = if app.bypass { bold(PAGE).bg(rgb(BOOST)) } else { fg(MUTED).bg(rgb(SURFACE)) };
    let r = put(buf, x - ab.len() as u16 - 2, y, ab, style, limit);
    app.hits.push((r, Hit::Bypass));
    for (text, view) in tabs {
        let style = if app.view() == view { bold(TEXT).bg(rgb(RAISED)) } else { fg(MUTED).bg(rgb(SURFACE)) };
        let r = put(buf, x, y, text, style, limit);
        app.hits.push((r, Hit::View(view)));
        x = r.right();
    }

    // Below it: what is chosen. The last row is empty.
    let y = area.bottom() - 2;
    let name = format!("{}{}", app.preset_name(), if app.modified() { "*" } else { "" });
    let x = chooser(buf, app, area.x + 1, y, Control::Preset, &format!("{name:<14}"), limit) + 3;
    // "Output " and the arrows take 13 columns.
    let room = limit.saturating_sub(x + 13).min(32) as usize;
    let out: String = app.output_name().chars().take(room).collect();
    chooser(buf, app, x, y, Control::Output, &out, limit);
}

/// A label and a value with arrows to step through the choices; returns its right edge.
fn chooser(buf: &mut Buffer, app: &mut App, x: u16, y: u16, c: Control, value: &str, limit: u16) -> u16 {
    let (prev, next) = if c == Control::Preset { (Hit::PresetPrev, Hit::PresetNext) } else { (Hit::OutputPrev, Hit::OutputNext) };
    let focused = app.focus == c;
    let bg = rgb(if focused { RAISED } else { SURFACE });
    let label = put(buf, x, y, &c.name(), if focused { bold(ACCENT) } else { fg(MUTED) }, limit);
    let left = put(buf, label.right() + 1, y, " ‹ ", bold(ACCENT).bg(bg), limit);
    let value = put(buf, left.right(), y, value, bold(TEXT).bg(bg), limit);
    let right = put(buf, value.right(), y, " › ", bold(ACCENT).bg(bg), limit);
    let half = value.width / 2;
    app.hits.push((Rect { width: left.width + half, ..left }, prev));
    app.hits.push((Rect { x: value.x + half, width: value.width - half + right.width, ..value }, next));
    right.right()
}

/// Where a slider row goes: its left edge, row, total width and label column width.
struct Row {
    x: u16,
    y: u16,
    width: u16,
    label_w: u16,
}

/// One horizontal slider row: label, track with a fader cap, value. Records its hits.
fn slider_row(buf: &mut Buffer, app: &mut App, c: Control, label: &str, value_text: &str, row: Row) {
    let Row { x, y, width, label_w } = row;
    let focused = app.focus == c;
    let limit = x + width;
    if focused {
        buf.set_style(Rect::new(x, y, width, 1), Style::new().bg(rgb(RAISED)));
        put(buf, x, y, "▎", fg(ACCENT), limit);
    }
    let lr = put(buf, x + 2, y, label, if focused { bold(TEXT) } else { fg(TEXT) }, limit);
    app.hits.push((Rect { width: label_w, ..lr }, Hit::Focus(c)));

    let vs = if focused { bold(TEXT) } else { fg(MUTED) };
    let value_w = value_text.chars().count() as u16 + 1;
    let track_x = x + 2 + label_w;
    let track_w = width.saturating_sub(2 + label_w + value_w + 1);
    if track_w < 4 {
        // No room for a track: the number alone still shows and takes the value.
        let vr = put(buf, track_x, y, value_text, vs, limit);
        app.hits.push((vr, Hit::Value(c)));
        return;
    }
    let Some((min, max, ..)) = c.range() else { return };
    let v = c.get(&app.settings);
    let cap = fader_half((v - min) / (max - min), track_w);
    // Bipolar controls (gain, balance) fill from the centre.
    let origin = if min < 0.0 { fader_half(0.5, track_w) } else { 0 };
    let (lo, hi) = (origin.min(cap) / 2, origin.max(cap) / 2);
    let fill = if live(app) { ACCENT } else { MUTED };
    for i in 0..track_w {
        let (ch, style) = if i == cap / 2 {
            (if cap.is_multiple_of(2) { "▌" } else { "▐" }, fg(if focused { TEXT } else { mix(TEXT, MUTED, 0.3) }))
        } else if i >= lo && i <= hi {
            ("━", fg(fill))
        } else {
            ("─", fg(TRACK))
        };
        buf.set_string(track_x + i, y, ch, style);
    }
    let track = Rect::new(track_x, y, track_w, 1);
    app.hits.push((track, Hit::Slider(c, track)));
    let vr = put(buf, track_x + track_w + 1, y, value_text, vs, limit);
    app.hits.push((vr, Hit::Value(c)));
}

fn draw_effects(buf: &mut Buffer, app: &mut App, area: Rect) {
    let inner = panel(buf, area, "Effects");
    let rows = inner.height as usize;
    // When the panel is taller than five rows, spread them out.
    let gap = if rows >= EFFECTS.len() * 2 - 1 { 2 } else { 1 };
    let top = inner.y + ((rows.saturating_sub(EFFECTS.len() * gap - (gap - 1))).div_ceil(2)) as u16;
    for (i, name) in EFFECTS.iter().enumerate() {
        let c = Control::Effect(i);
        let y = top + (i * gap) as u16;
        if y >= inner.bottom() {
            break;
        }
        let v = c.get(&app.settings);
        slider_row(buf, app, c, name, &format!("{v:>4.1}"), Row { x: inner.x, y, width: inner.width, label_w: 16 });
    }
}

const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// The spectrum's range, as the daemon analyses it.
const SPECTRUM_HZ: (f64, f64) = (30.0, 18000.0);
/// More bars than this say nothing new; wider terminals get wider bars instead.
const MAX_BARS: u16 = 32;

fn draw_spectrum(buf: &mut Buffer, app: &mut App, area: Rect, spectrum: &[f32], connected: bool) {
    let inner = panel(buf, area, "Spectrum");
    if inner.width < 4 || inner.height < 2 {
        return;
    }
    let pitch = (inner.width + 1).div_ceil(MAX_BARS).max(3);
    let bar_w = pitch - 1;
    let n = (inner.width + 1) / pitch;
    // The daemon answers for the width of the previous frame; after a resize, wait a frame.
    app.spectrum_bands = n as usize;
    let on = connected && live(app);
    let levels = if spectrum.len() == n as usize && app.power { spectrum.to_vec() } else { vec![0.0; n as usize] };
    let peaks: Vec<f32> = app.peaks.update(&levels, Instant::now()).collect();
    let width = n * pitch - 1;
    let x0 = inner.x + (inner.width - width) / 2;
    let (lo, hi) = SPECTRUM_HZ;

    // The full-width spectrum has a frequency scale under it.
    let scale = inner.width >= 56 && inner.height >= 5 && app.view() == View::Lite;
    let h = inner.height - scale as u16;
    let floor = inner.y + h - 1;
    if scale {
        for hz in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0] {
            let label = if hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") };
            let at = (hz / lo).ln() / (hi / lo).ln() * width as f64;
            let x = x0 + (at as u16).saturating_sub(label.len() as u16 / 2);
            put(buf, x, floor + 1, &label, fg(MUTED), inner.right());
        }
    }

    for (b, (level, peak)) in levels.iter().zip(peaks).enumerate() {
        let x = x0 + b as u16 * pitch;
        let color = freq_color(lo * (hi / lo).powf((b as f64 + 0.5) / n as f64));
        // At least a sliver, so the scale can be seen in silence.
        let total = ((level * h as f32 * 8.0).round() as i32).max(1);
        for row in 0..h {
            let filled = total - row as i32 * 8;
            if filled <= 0 {
                break;
            }
            // Fading towards the floor makes the tops stand out.
            let shade = 0.45 * (1.0 - (row + 1) as f64 * 8.0 / (total as f64 + 7.0));
            let c = if on { mix(color, SURFACE, shade) } else { TRACK };
            buf.set_string(x, floor - row, EIGHTHS[filled.min(8) as usize].repeat(bar_w as usize), fg(c));
        }
        // The recent peak floats above the bar, in half-row steps.
        let peak = ((peak * h as f32 * 2.0) as u16).min(h * 2 - 1);
        if on && peak as i32 / 2 * 8 >= total {
            let ch = if peak.is_multiple_of(2) { "▁" } else { "━" };
            buf.set_string(x, floor - peak / 2, ch.repeat(bar_w as usize), fg(mix(color, TEXT, 0.35)));
        }
    }
    let msg = if !app.power {
        "Power is off: audio bypasses Tonelift"
    } else if app.bypass {
        "A/B: listening to the original"
    } else {
        return;
    };
    let msg_x = inner.x + inner.width.saturating_sub(msg.len() as u16) / 2;
    put(buf, msg_x, inner.y + inner.height / 2, msg, fg(MUTED).bg(rgb(SURFACE)), inner.right());
}

/// At most five characters: "62", "1.25k", "12.5k".
fn freq_label(hz: f64) -> String {
    if hz < 1000.0 {
        return format!("{hz:.0}");
    }
    let k = if hz < 10000.0 { format!("{:.2}", hz / 1000.0) } else { format!("{:.1}", hz / 1000.0) };
    format!("{}k", k.trim_end_matches('0').trim_end_matches('.'))
}

/// Columns an equalizer label needs: "-12.0" and a space.
const GAIN_W: usize = 6;

/// A gain with its sign, to 0.1 dB; never "-0.0".
fn signed(v: f64) -> String {
    let v = (v * 10.0).round() / 10.0;
    if v == 0.0 { "0.0".into() } else { format!("{v:+.1}") }
}

fn draw_eq(buf: &mut Buffer, app: &mut App, area: Rect) {
    let n = app.settings.num_bands;
    let inner = panel(buf, area, "Equalizer");
    if inner.height < 5 {
        return;
    }
    // Band count switch after the title.
    let r = put(buf, area.x + 13, area.y, " ‹", bold(ACCENT), area.right());
    app.hits.push((r, Hit::Bands(-1)));
    let label = put(buf, r.right(), area.y, &format!(" {n} bands "), fg(MUTED), area.right());
    app.hits.push((Rect { width: label.width / 2, ..label }, Hit::Bands(-1)));
    app.hits.push((Rect { x: label.x + label.width / 2, width: label.width - label.width / 2, ..label }, Hit::Bands(1)));
    let r = put(buf, label.right(), area.y, "› ", bold(ACCENT), area.right());
    app.hits.push((r, Hit::Bands(1)));
    // The selected band in full, always in the same place, whatever fits over the bars.
    if let Control::Band(b) = app.focus {
        let x = put(buf, r.right() + 2, area.y, &format!("{} Hz ", freq_label(app.settings.freqs[b])), fg(MUTED), area.right()).right();
        let v = put(buf, x, area.y, &format!("{} dB", signed(app.settings.gains[b])), bold(TEXT), area.right());
        app.hits.push((v, Hit::Value(app.focus)));
    }

    let axis_w = 5u16;
    let cw = ((inner.width - axis_w) / n as u16).max(1);
    // Where the labels of neighbours would collide, they take turns on two rows. Which bands
    // have one depends only on the size, so labels stay put while the selection moves.
    let lines = if (cw as usize) < GAIN_W && inner.height >= 11 { 2 } else { 1 };
    let every = GAIN_W.div_ceil(cw as usize * lines);
    let lines = lines as u16;
    let room = Rect::new(inner.x + axis_w, inner.y + lines, inner.width - axis_w, inner.height - 2 * lines);
    // Columns of one width, centred in what is there.
    let width = (cw * n as u16).min(room.width);
    let bars = Rect { x: room.x + (room.width - width) / 2, width, ..room };
    let bar_w = cw.saturating_sub(if cw >= 4 { 2 } else { 1 }).clamp(1, 4);
    let zero = bars.y + bars.height / 2;

    put(buf, inner.x, bars.y, " +12", fg(MUTED), room.x);
    put(buf, inner.x, zero, "   0", fg(MUTED), room.x);
    put(buf, inner.x, bars.bottom() - 1, " -12", fg(MUTED), room.x);

    for x in bars.x..bars.right() {
        buf.set_string(x, zero, "┈", fg(TRACK));
    }
    let is_live = live(app);
    let mut columns = [(0u16, 0u16); MAX_BANDS];
    for (b, column) in columns.iter_mut().enumerate().take(n) {
        let c = Control::Band(b);
        let focused = app.focus == c;
        let col_x = bars.x + b as u16 * cw;
        *column = (col_x, col_x + cw);
        let v = app.settings.gains[b];
        let bx = col_x + (cw - bar_w) / 2;
        let color = if !is_live { MUTED } else if v > 0.0 { BOOST } else { CUT };
        let bar = |ch: &str| ch.repeat(bar_w as usize);
        // The bar starts at the middle of the 0 dB row and ends on an eighth of a row. The
        // selected band is the bright one.
        if signed(v) == "0.0" {
            buf.set_string(bx, zero, bar("━"), fg(if focused { TEXT } else { MUTED }));
        } else {
            let color = if focused { color } else { mix(color, SURFACE, 0.3) };
            buf.set_string(bx, zero, bar(if v > 0.0 { "▀" } else { "▄" }), fg(color));
            let rows = (bars.height - 1) / 2;
            let eighths = ((v.abs() / 12.0 * rows as f64 * 8.0).round() as u16).min(rows * 8);
            for i in 0..eighths.div_ceil(8) {
                let part = (eighths - i * 8).min(8) as usize;
                if v > 0.0 {
                    buf.set_string(bx, zero - 1 - i, bar(EIGHTHS[part]), fg(color));
                } else if part == 8 {
                    buf.set_string(bx, zero + 1 + i, bar("█"), fg(color));
                } else {
                    // Blocks only grow from the bottom: draw what is left of the row instead.
                    buf.set_string(bx, zero + 1 + i, bar(EIGHTHS[8 - part]), fg(SURFACE).bg(rgb(color)));
                }
            }
        }
        if b % every != 0 {
            continue;
        }
        let line = (b / every) as u16 % lines;
        let mid = col_x + cw / 2;
        // Centred on the band, but inside the panel at the edge.
        let at = |text: &str| {
            let w = text.len() as u16;
            mid.saturating_sub(w / 2).min(inner.right() - w)
        };
        let vt = signed(v);
        let vs = if focused { bold(TEXT) } else { fg(if vt == "0.0" { MUTED } else { TEXT }) };
        let r = put(buf, at(&vt), inner.y + line, &vt, vs, inner.right());
        app.hits.push((r, Hit::Value(c)));
        let ft = freq_label(app.settings.freqs[b]);
        put(buf, at(&ft), bars.bottom() + line, &ft, if focused { bold(TEXT) } else { fg(MUTED) }, inner.right());
    }
    app.hits.push((bars, Hit::Eq { area: bars, columns, bands: n }));
}

fn draw_advanced(buf: &mut Buffer, app: &mut App, area: Rect) {
    let inner = panel(buf, area, "Advanced");
    let half = inner.width / 2;
    for (i, name) in ADVANCED.iter().enumerate() {
        let c = Control::Advanced(i);
        let v = c.get(&app.settings);
        let text = match i {
            0 | 1 => format!("{:>5} dB", signed(v)),
            2 => format!(" ×{v:.1}   "),
            _ => format!("{v:>5.1}   "),
        };
        let x = inner.x + (i as u16 % 2) * half;
        let y = inner.y + i as u16 / 2;
        slider_row(buf, app, c, name, &text, Row { x, y, width: half - 1, label_w: 16 });
    }
}

fn draw_footer(buf: &mut Buffer, app: &App, status: &Status, area: Rect) {
    let limit = area.right();
    draw_status(buf, app, status, area.y, area.x + 1, limit);

    let y = area.y + 1;
    // What is being typed, and what Enter does with it.
    let typing = if let Some(text) = &app.prompt {
        Some(("Save preset as: ".to_string(), text, "save"))
    } else if let Some((c, text)) = &app.entry {
        let (min, max, ..) = c.range().unwrap_or_default();
        Some((format!("{} ({min} to {max}): ", c.name()), text, "set"))
    } else {
        None
    };
    let Some((question, text, enter)) = typing else {
        return draw_hints(buf, app, y, area.x + 1, limit);
    };
    buf.set_style(Rect { y, height: 1, ..area }, Style::new().bg(rgb(RAISED)));
    let x = put(buf, area.x + 1, y, &question, bold(ACCENT), limit).right();
    let x = put(buf, x, y, text, bold(TEXT), limit).right();
    let x = put(buf, x, y, "█", fg(ACCENT), limit).right() + 2;
    let x = put(buf, x, y, "⏎", bold(TEXT), limit).right() + 1;
    let x = put(buf, x, y, enter, fg(MUTED), limit).right() + 2;
    let x = put(buf, x, y, "Esc", bold(TEXT), limit).right() + 1;
    put(buf, x, y, "cancel", fg(MUTED), limit);
}

fn draw_hints(buf: &mut Buffer, app: &App, y: u16, mut x: u16, limit: u16) {
    let coarse = app.focus.range().map_or(String::new(), |(_, _, step, _)| format!("±{step}"));
    let context: &[(&str, &str)] = match app.focus {
        Control::Band(_) => {
            &[("←→", "band"), ("↑↓", "±0.1"), ("⇧↑↓", &coarse), ("⏎", "type"), ("0", "reset"), ("e/E", "bands"), ("Tab", "section")]
        }
        Control::Power => &[("↑↓", "move"), ("←→/⏎", "toggle")],
        Control::Preset => &[("↑↓", "move"), ("←→", "preset")],
        Control::Output => &[("↑↓", "move"), ("←→", "device")],
        _ => &[("↑↓", "move"), ("←→", "±0.1"), ("⇧←→", &coarse), ("⏎", "type"), ("0", "reset"), ("Tab", "section")],
    };
    let common = [
        ("space", "power"),
        ("b", "A/B"),
        ("[ ]", "preset"),
        ("s", "save"),
        ("o", "output"),
        ("r", "revert"),
        ("v", "view"),
        ("q", "close"),
        ("Q", "stop Tonelift"),
    ];
    for (k, d) in context.iter().chain(common.iter()) {
        let w = (k.chars().count() + 1 + d.chars().count()) as u16;
        if x + w > limit {
            continue; // skip what does not fit rather than cutting it in half
        }
        x = put(buf, x, y, k, bold(TEXT), limit).right();
        x = put(buf, x + 1, y, d, fg(MUTED), limit).right() + 2;
    }
}

fn draw_status(buf: &mut Buffer, app: &App, status: &Status, y: u16, mut x: u16, limit: u16) {
    if !status.connected {
        let x = put(buf, x, y, "○ not connected to the Tonelift daemon, retrying", fg(WARN), limit).right() + 2;
        let x = put(buf, x, y, "S", bold(TEXT), limit).right();
        put(buf, x + 1, y, "starts it", fg(MUTED), limit);
        return;
    }
    if let Some(e) = &status.error {
        put(buf, x, y, &format!("error: {e}"), fg(WARN), limit);
        return;
    }
    // Output meters: -60 to 0 dBFS. Wide for stereo, compact when there are more channels.
    let mw = if status.peaks.len() <= 2 { 8u16 } else { 3 };
    for (ch, &v) in status.labels.iter().zip(&status.peaks) {
        x = put(buf, x, y, ch, fg(MUTED), limit).right() + 1;
        let db = 20.0 * v.max(1e-6).log10();
        let filled = (((db + 60.0) / 60.0).clamp(0.0, 1.0) * mw as f32).round() as u16;
        for i in 0..mw {
            let c = if i >= filled { TRACK } else if v > 0.9 && i == mw - 1 { WARN } else { ACCENT };
            put(buf, x + i, y, "━", fg(c), limit);
        }
        x += mw + if mw > 3 { 2 } else { 1 };
    }
    let (dot, color, state) = if status.streaming { ("●", ACCENT, "Streaming") } else { ("○", MUTED, "Waiting for audio") };
    x = put(buf, x, y, dot, fg(color), limit).right() + 1;
    if let Some(m) = app.message() {
        let room = limit.saturating_sub(x) as usize;
        let short: String = if m.chars().count() > room { m.chars().take(room.saturating_sub(1)).chain(['…']).collect() } else { m.into() };
        put(buf, x, y, &short, fg(TEXT), limit);
        return;
    }
    let ms = status.quantum as f32 * 1000.0 / status.rate.max(1) as f32;
    let db = |g: f32| 20.0 * g.max(1e-6).log10();
    let mut info = format!("{state} · {} · {} kHz · {ms:.1} ms", status.layout, status.rate / 1000);
    info.push_str(&format!(" · boost {:+.1} dB", db(status.boost_gain)));
    if app.settings.volume_leveling > 0.0 {
        info.push_str(&format!(" · leveling {:+.1} dB", db(status.leveling_gain)));
    }
    if status.underruns > 0 {
        info.push_str(&format!(" · underruns {}", status.underruns));
    }
    put(buf, x, y, &info, fg(MUTED), limit);
}
