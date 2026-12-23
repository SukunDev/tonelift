// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Drawing. Every interactive element records its screen rect in `app.hits` as it is
// drawn, so mouse handling always matches what is on screen.

use tonelift_dsp::MAX_BANDS;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Paragraph};

use super::app::{ADVANCED, App, Control, EFFECTS, Hit, View};

const ACCENT: Color = Color::Rgb(255, 176, 59);
const TEAL: Color = Color::Rgb(78, 205, 196);
const CUT: Color = Color::Rgb(110, 150, 255);
const HOT: Color = Color::Rgb(240, 96, 96);
const ON: Color = Color::Rgb(110, 220, 120);
const DIM: Color = Color::Rgb(125, 125, 140);
const FAINT: Color = Color::Rgb(62, 62, 74);
const BORDER: Color = Color::Rgb(85, 85, 100);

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

fn block(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(BORDER))
        .title(Line::styled(format!(" {title} "), Style::new().fg(DIM)))
}

/// Writes `text` at (x, y) clipped to `limit`, returning its rect.
fn put(buf: &mut Buffer, x: u16, y: u16, text: &str, style: Style, limit: u16) -> Rect {
    if x >= limit {
        return Rect::new(x, y, 0, 0);
    }
    let (end, _) = buf.set_stringn(x, y, text, (limit - x) as usize, style);
    Rect::new(x, y, end - x, 1)
}

pub fn draw(f: &mut Frame, app: &mut App, status: &Status, spectrum: &[f32]) {
    let area = f.area();
    app.height = area.height;
    app.hits.clear();
    if area.width < 60 || area.height < 14 {
        let msg = Paragraph::new("Terminal too small: Tonelift needs at least 60x14.").style(Style::new().fg(ACCENT));
        f.render_widget(msg, area);
        return;
    }

    let view = app.view();
    let [header, middle, eq, advanced, footer] = if view == View::Pro {
        // The EQ grows up to 15 rows (odd, so 0 dB sits on a row); the rest goes to the top.
        let eq_h = area.height.saturating_sub(3 + 7 + 4 + 2).clamp(8, 15);
        let eq_h = if eq_h.is_multiple_of(2) { eq_h - 1 } else { eq_h };
        Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(7),
            Constraint::Length(eq_h),
            Constraint::Length(4),
            Constraint::Length(2),
        ])
        .areas(area)
    } else {
        Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(7),
            Constraint::Length(0),
            Constraint::Length(0),
            Constraint::Length(2),
        ])
        .areas(area)
    };

    draw_header(f, app, header);
    let [effects, spec] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(middle);
    draw_effects(f, app, effects);
    draw_spectrum(f, app, spec, spectrum, status.connected && app.power && !app.bypass);
    if view == View::Pro {
        draw_eq(f, app, eq);
        draw_advanced(f, app, advanced);
    }
    draw_footer(f, app, status, footer);
}

fn draw_header(f: &mut Frame, app: &mut App, area: Rect) {
    f.render_widget(block("Tonelift · audio enhancer"), area);
    let buf = f.buffer_mut();
    let (y, limit) = (area.y + 1, area.right() - 1);
    let focus = |c: Control| app.focus == c;
    let label = |on: bool| if on { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(DIM) };

    // View tabs on the top border.
    let pro = app.view() == View::Pro;
    let tx = area.right().saturating_sub(15);
    let r = put(buf, tx, area.y, " Lite ", if pro { Style::new().fg(DIM) } else { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) }, limit);
    app.hits.push((r, Hit::View(View::Lite)));
    let r2 = put(buf, r.right(), area.y, "│", Style::new().fg(BORDER), limit);
    let r3 = put(buf, r2.right(), area.y, " Pro ", if pro { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(DIM) }, limit);
    app.hits.push((r3, Hit::View(View::Pro)));

    let mut x = area.x + 2;
    let (dot, word, color) = if app.power { ("●", " ON ", ON) } else { ("○", " OFF", HOT) };
    let mut power_style = Style::new().fg(color).add_modifier(Modifier::BOLD);
    if focus(Control::Power) {
        power_style = power_style.add_modifier(Modifier::REVERSED);
    }
    let r = put(buf, x, y, &format!(" {dot}{word} "), power_style, limit);
    app.hits.push((r, Hit::Power));
    x = r.right() + 3;

    x = put(buf, x, y, "Preset ", label(focus(Control::Preset)), limit).right();
    let r = put(buf, x, y, "◀ ", Style::new().fg(ACCENT), limit);
    app.hits.push((r, Hit::PresetPrev));
    let name = format!("{}{}", app.preset_name(), if app.modified() { "*" } else { "" });
    let r = put(buf, r.right(), y, &format!("{name:<14}"), Style::new().add_modifier(Modifier::BOLD), limit);
    app.hits.push((Rect { width: r.width / 2, ..r }, Hit::PresetPrev));
    app.hits.push((Rect { x: r.x + r.width / 2, width: r.width - r.width / 2, ..r }, Hit::PresetNext));
    let r = put(buf, r.right(), y, " ▶", Style::new().fg(ACCENT), limit);
    app.hits.push((r, Hit::PresetNext));
    x = r.right() + 3;

    x = put(buf, x, y, "Output ", label(focus(Control::Output)), limit).right();
    let r = put(buf, x, y, "◀ ", Style::new().fg(ACCENT), limit);
    app.hits.push((r, Hit::OutputPrev));
    let out: String = app.output_name().chars().take(24).collect();
    let r = put(buf, r.right(), y, &out, Style::new().add_modifier(Modifier::BOLD), limit);
    app.hits.push((r, Hit::OutputNext));
    let r = put(buf, r.right(), y, " ▶", Style::new().fg(ACCENT), limit);
    app.hits.push((r, Hit::OutputNext));

    let ab = if app.bypass { " A/B: BYPASS " } else { " A/B " };
    let style = if app.bypass { Style::new().fg(Color::Black).bg(ACCENT) } else { Style::new().fg(DIM) };
    let bx = limit.saturating_sub(ab.chars().count() as u16 + 1);
    if bx > r.right() + 1 {
        let r = put(buf, bx, y, ab, style, limit);
        app.hits.push((r, Hit::Bypass));
    }
}

/// Where a slider row goes: its left edge, row, total width and label column width.
struct Row {
    x: u16,
    y: u16,
    width: u16,
    label_w: u16,
}

/// One horizontal slider row: label, track, value. Records its hits.
fn slider_row(buf: &mut Buffer, app: &mut App, c: Control, label: &str, value_text: &str, row: Row) {
    let Row { x, y, width, label_w } = row;
    let focused = app.focus == c;
    let limit = x + width;
    let marker = if focused { "▸ " } else { "  " };
    put(buf, x, y, marker, Style::new().fg(ACCENT), limit);
    let ls = if focused { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::default() };
    let lr = put(buf, x + 2, y, label, ls, limit);
    app.hits.push((Rect { width: label_w, ..lr }, Hit::Focus(c)));

    let value_w = value_text.chars().count() as u16 + 1;
    let track_x = x + 2 + label_w;
    let track_w = width.saturating_sub(2 + label_w + value_w + 1);
    if track_w < 4 {
        return;
    }
    let Some((min, max, ..)) = c.range() else { return };
    let v = c.get(&app.settings);
    let t = ((v - min) / (max - min)).clamp(0.0, 1.0);
    let knob = (t * (track_w - 1) as f64).round() as u16;
    // Bipolar controls (gain, balance) fill from the centre.
    let origin = if min < 0.0 { ((0.0 - min) / (max - min) * (track_w - 1) as f64).round() as u16 } else { 0 };
    let (lo, hi) = (origin.min(knob), origin.max(knob));
    let fill = if focused { ACCENT } else { TEAL };
    for i in 0..track_w {
        let (ch, style) = if i == knob {
            ("●", Style::new().fg(if focused { ACCENT } else { Color::White }))
        } else if i >= lo && i <= hi && knob != origin {
            ("━", Style::new().fg(fill))
        } else {
            ("─", Style::new().fg(FAINT))
        };
        buf.set_string(track_x + i, y, ch, style);
    }
    let track = Rect::new(track_x, y, track_w, 1);
    app.hits.push((track, Hit::Slider(c, track)));
    let vs = if focused { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(DIM) };
    let vr = put(buf, track_x + track_w + 1, y, value_text, vs, limit);
    app.hits.push((vr, Hit::Slider(c, track)));
}

fn draw_effects(f: &mut Frame, app: &mut App, area: Rect) {
    f.render_widget(block("Effects"), area);
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    let rows = inner.height as usize;
    // When the panel is taller than five rows, spread them out.
    let gap = if rows >= EFFECTS.len() * 2 { 2 } else { 1 };
    let top = inner.y + ((rows.saturating_sub(EFFECTS.len() * gap - (gap - 1))) / 2) as u16;
    let buf = f.buffer_mut();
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

fn draw_spectrum(f: &mut Frame, app: &mut App, area: Rect, spectrum: &[f32], live: bool) {
    f.render_widget(block("Spectrum · output"), area);
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    if inner.width < 4 || inner.height < 2 {
        return;
    }
    let n = ((inner.width + 1) / 3) as usize;
    // The daemon answers for the width of the previous frame; after a resize, wait a frame.
    app.spectrum_bands = n;
    let levels = if spectrum.len() == n { spectrum.to_vec() } else { vec![0.0; n] };
    let buf = f.buffer_mut();
    let h = inner.height as f32;
    const EIGHTHS: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let x0 = inner.x + (inner.width - (n as u16 * 3 - 1)) / 2;
    for (b, level) in levels.iter().enumerate() {
        let total = (level * h * 8.0).round() as i32;
        for row in 0..inner.height {
            let filled = total - row as i32 * 8;
            if filled <= 0 {
                break;
            }
            let ch = EIGHTHS[filled.min(8) as usize];
            let frac = (row as f32 + 1.0) / h;
            let color = if frac > 0.85 { HOT } else if frac > 0.6 { ACCENT } else { TEAL };
            let y = inner.bottom() - 1 - row;
            let x = x0 + b as u16 * 3;
            buf.set_string(x, y, format!("{ch}{ch}"), Style::new().fg(color));
        }
    }
    if !live && levels.iter().all(|l| *l < 0.02) {
        let msg = if !app.power { "power is off: audio bypasses Tonelift" } else if app.bypass { "A/B: listening to the original" } else { "" };
        let x = inner.x + inner.width.saturating_sub(msg.len() as u16) / 2;
        put(buf, x, inner.y + inner.height / 2, msg, Style::new().fg(DIM), inner.right());
    }
}

fn freq_label(hz: f64) -> String {
    if hz >= 10000.0 {
        format!("{:.0}k", hz / 1000.0)
    } else if hz >= 1000.0 {
        format!("{:.1}k", hz / 1000.0)
    } else {
        format!("{hz:.0}")
    }
}

fn draw_eq(f: &mut Frame, app: &mut App, area: Rect) {
    let n = app.settings.num_bands;
    f.render_widget(block("Equalizer"), area);
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    if inner.height < 5 {
        return;
    }
    let buf = f.buffer_mut();
    // Band count switch on the top border, after the title.
    let tx = area.x + 14;
    let r = put(buf, tx, area.y, " ◀", Style::new().fg(ACCENT), area.right());
    app.hits.push((r, Hit::Bands(-1)));
    let label = put(buf, r.right(), area.y, &format!(" {n} bands "), Style::new().fg(DIM), area.right());
    app.hits.push((Rect { width: label.width / 2, ..label }, Hit::Bands(-1)));
    app.hits.push((Rect { x: label.x + label.width / 2, width: label.width - label.width / 2, ..label }, Hit::Bands(1)));
    let r = put(buf, label.right(), area.y, "▶ ", Style::new().fg(ACCENT), area.right());
    app.hits.push((r, Hit::Bands(1)));

    let axis_w = 5u16;
    let bars = Rect::new(inner.x + axis_w, inner.y + 1, inner.width - axis_w, inner.height - 2);
    let cw = (bars.width / n as u16).max(1);
    let bar_w = cw.saturating_sub(if cw >= 4 { 2 } else { 1 }).clamp(1, 4);
    let row_of = |v: f64| bars.y + ((12.0 - v) / 24.0 * (bars.height - 1) as f64).round() as u16;
    let zero = row_of(0.0);
    // With narrow columns, label every k-th band so the text does not collide.
    let every = 5usize.div_ceil(cw as usize);

    put(buf, inner.x, bars.y, " +12", Style::new().fg(DIM), bars.x);
    put(buf, inner.x, zero, "   0", Style::new().fg(DIM), bars.x);
    put(buf, inner.x, bars.bottom() - 1, " -12", Style::new().fg(DIM), bars.x);
    for x in bars.x..(bars.x + cw * n as u16).min(bars.right()) {
        buf.set_string(x, zero, "┈", Style::new().fg(FAINT));
    }

    let mut columns = [(0u16, 0u16); MAX_BANDS];
    for (b, column) in columns.iter_mut().enumerate().take(n) {
        let c = Control::Band(b);
        let focused = app.focus == c;
        let col_x = bars.x + b as u16 * cw;
        *column = (col_x, col_x + cw);
        let bx = col_x + (cw - bar_w) / 2;
        let v = app.settings.gains[b];
        let vy = row_of(v);
        let color = if v > 0.0 { ACCENT } else { CUT };
        let (lo, hi) = (vy.min(zero), vy.max(zero));
        for y in lo..=hi {
            let ch = if y == vy { "▬" } else { "█" };
            let style = if v == 0.0 {
                Style::new().fg(if focused { ACCENT } else { DIM })
            } else if y == vy {
                Style::new().fg(if focused { Color::White } else { color })
            } else {
                Style::new().fg(color).add_modifier(if focused { Modifier::empty() } else { Modifier::DIM })
            };
            buf.set_string(bx, y, ch.repeat(bar_w as usize), style);
        }
        if !focused && b % every != 0 {
            continue;
        }
        let vs = if focused { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(DIM) };
        let vt = format!("{:+.0}", if v.round() == 0.0 { 0.0 } else { v });
        let lx = (col_x + cw / 2).saturating_sub(vt.len() as u16 / 2);
        put(buf, lx, inner.y, &vt, vs, inner.right());
        let ft = freq_label(app.settings.freqs[b]);
        let fs = if focused { Style::new().fg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::default() };
        let lx = (col_x + cw / 2).saturating_sub(ft.len() as u16 / 2);
        put(buf, lx, inner.bottom() - 1, &ft, fs, inner.right());
    }
    app.hits.push((bars, Hit::Eq { area: bars, columns, bands: n }));
}

fn draw_advanced(f: &mut Frame, app: &mut App, area: Rect) {
    f.render_widget(block("Advanced"), area);
    let inner = area.inner(ratatui::layout::Margin::new(1, 1));
    let half = inner.width / 2;
    let buf = f.buffer_mut();
    for (i, name) in ADVANCED.iter().enumerate() {
        let c = Control::Advanced(i);
        let v = c.get(&app.settings);
        let text = match i {
            0 => format!("{v:+3.0} dB"),
            1 => format!("{v:+3.0} dB"),
            2 => format!("×{v:.1}  "),
            _ => format!("{v:.1}   "),
        };
        let x = inner.x + (i as u16 % 2) * half;
        let y = inner.y + i as u16 / 2;
        slider_row(buf, app, c, name, &text, Row { x, y, width: half - 1, label_w: 16 });
    }
}

fn meter(v: f32, width: usize) -> (String, String) {
    let db = 20.0 * v.max(1e-6).log10();
    let filled = (((db + 60.0) / 60.0).clamp(0.0, 1.0) * width as f32).round() as usize;
    ("▮".repeat(filled), "▯".repeat(width - filled))
}

fn draw_footer(f: &mut Frame, app: &App, status: &Status, area: Rect) {
    let buf = f.buffer_mut();
    let limit = area.right();
    let key = Style::new().fg(ACCENT);
    let txt = Style::new().fg(DIM);
    if let Some(text) = &app.prompt {
        let x = put(buf, area.x + 1, area.y, "Save preset as: ", key, limit).right();
        let x = put(buf, x, area.y, text, Style::new().fg(Color::White).add_modifier(Modifier::BOLD), limit).right();
        let x = put(buf, x, area.y, "█", key, limit).right() + 2;
        put(buf, x, area.y, "Enter save · Esc cancel", txt, limit);
    } else {
        draw_hints(buf, app, area, limit);
    }

    let y = area.y + 1;
    if !status.connected {
        let x = put(buf, area.x + 1, y, "○ not connected to the Tonelift daemon, retrying", Style::new().fg(HOT), limit).right() + 2;
        let x = put(buf, x, y, "S", key, limit).right();
        put(buf, x + 1, y, "starts it", txt, limit);
        return;
    }
    draw_status(buf, app, status, area, limit);
}

fn draw_hints(buf: &mut Buffer, app: &App, area: Rect, limit: u16) {
    let key = Style::new().fg(ACCENT);
    let txt = Style::new().fg(DIM);
    let context: &[(&str, &str)] = match app.focus {
        Control::Band(_) => &[("←→", "band"), ("↑↓", "gain"), ("0", "reset"), ("e/E", "bands"), ("Tab", "section")],
        Control::Power => &[("↑↓", "move"), ("←→/⏎", "toggle")],
        Control::Preset => &[("↑↓", "move"), ("←→", "preset")],
        Control::Output => &[("↑↓", "move"), ("←→", "device")],
        _ => &[("↑↓", "move"), ("←→", "adjust"), ("0", "reset"), ("Tab", "section")],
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
    let mut x = area.x + 1;
    for (k, d) in context.iter().chain(common.iter()) {
        let w = (k.chars().count() + 1 + d.chars().count()) as u16;
        if x + w > limit {
            continue; // skip what does not fit rather than cutting it in half
        }
        x = put(buf, x, area.y, k, key, limit).right();
        x = put(buf, x + 1, area.y, d, txt, limit).right() + 2;
    }
}

fn draw_status(buf: &mut Buffer, app: &App, status: &Status, area: Rect, limit: u16) {
    let txt = Style::new().fg(DIM);
    let y = area.y + 1;
    if let Some(e) = &status.error {
        put(buf, area.x + 1, y, &format!("error: {e}"), Style::new().fg(HOT), limit);
        return;
    }
    let mut x = area.x + 1;
    let (dot, color, state) = if status.streaming { ("●", ON, "streaming") } else { ("○", DIM, "waiting") };
    x = put(buf, x, y, dot, Style::new().fg(color), limit).right() + 1;
    let ms = status.quantum as f32 * 1000.0 / status.rate.max(1) as f32;
    x = put(buf, x, y, &format!("{state} {} · {} kHz · {ms:.1} ms", status.layout, status.rate / 1000), txt, limit).right() + 2;
    // Wide meters for stereo, compact ones when there are more channels.
    let mw = if status.peaks.len() <= 2 { 8 } else { 3 };
    for (ch, &v) in status.labels.iter().zip(&status.peaks) {
        let (on, off) = meter(v, mw);
        x = put(buf, x, y, ch, txt, limit).right() + 1;
        x = put(buf, x, y, &on, Style::new().fg(if v > 0.9 { HOT } else { TEAL }), limit).right();
        x = put(buf, x, y, &off, Style::new().fg(FAINT), limit).right() + if mw > 3 { 2 } else { 1 };
    }
    x += 1;
    if let Some(m) = app.message() {
        put(buf, x, y, m, Style::new().fg(ACCENT), limit);
        return;
    }
    let db = |g: f32| 20.0 * g.max(1e-6).log10();
    let mut info = format!("boost {:+.1} dB", db(status.boost_gain));
    if app.settings.volume_leveling > 0.0 {
        info.push_str(&format!(" · leveling {:+.1} dB", db(status.leveling_gain)));
    }
    if status.underruns > 0 {
        info.push_str(&format!(" · underruns {}", status.underruns));
    }
    put(buf, x, y, &info, txt, limit);
}
