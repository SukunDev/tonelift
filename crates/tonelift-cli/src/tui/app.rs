// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// UI state and every interaction, independent of the terminal and of the daemon, so it
// can be tested. Changes the daemon must carry out are queued as `Action`s.

use std::time::{Duration, Instant};

use tonelift_daemon::protocol::{Device, PresetInfo, State, same_sound};
use tonelift_dsp::preset::Preset;
use tonelift_dsp::{BAND_COUNTS, MAX_BANDS, Settings};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};

pub const EFFECTS: [&str; 5] = ["Clarity", "Ambience", "Surround Sound", "Dynamic Boost", "Bass Boost"];
pub const ADVANCED: [&str; 4] = ["Master Gain", "Balance", "Filter Q", "Volume Leveling"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Lite,
    Pro,
}

/// Everything that can hold keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Power,
    Preset,
    Output,
    Effect(usize),
    Band(usize),
    Advanced(usize),
}

/// The fine step of every numeric control, and the precision values are shown with. FxSound's
/// effects have 127 levels over 0..10, so each step changes the sound.
const FINE_PER_UNIT: f64 = 10.0;

/// `v` on the fine grid (divided rather than multiplied, so 0.3 is exactly 0.3).
fn fine(v: f64) -> f64 {
    (v * FINE_PER_UNIT).round() / FINE_PER_UNIT
}

/// Where a slider's cap is drawn, in halves of a cell: `t` (0..1) along `width` cells.
/// Clicking a cell and drawing the value it gives always puts the cap in that cell.
pub fn fader_half(t: f64, width: u16) -> u16 {
    (t.clamp(0.0, 1.0) * (width * 2).saturating_sub(1) as f64).round() as u16
}

/// How far a key press or a turn of the wheel moves a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 0.1.
    Fine,
    /// The control's own coarse step, onto its grid.
    Coarse,
}

impl Control {
    pub fn name(self) -> String {
        match self {
            Control::Power => "Power".into(),
            Control::Preset => "Preset".into(),
            Control::Output => "Output".into(),
            Control::Effect(i) => EFFECTS[i].into(),
            Control::Band(i) => format!("Band {}", i + 1),
            Control::Advanced(i) => ADVANCED[i].into(),
        }
    }

    /// (min, max, coarse step, default) for controls with a numeric value.
    pub fn range(self) -> Option<(f64, f64, f64, f64)> {
        match self {
            Control::Effect(_) => Some((0.0, 10.0, 1.0, 0.0)),
            Control::Band(_) => Some((-12.0, 12.0, 1.0, 0.0)),
            Control::Advanced(0 | 1) => Some((-20.0, 20.0, 1.0, 0.0)),
            Control::Advanced(2) => Some((1.0, 3.0, 0.5, 1.0)),
            Control::Advanced(_) => Some((0.0, 4.0, 0.5, 0.0)),
            _ => None,
        }
    }

    pub fn get(self, s: &Settings) -> f64 {
        match self {
            Control::Effect(0) => s.fidelity,
            Control::Effect(1) => s.ambience,
            Control::Effect(2) => s.surround,
            Control::Effect(3) => s.dynamic_boost,
            Control::Effect(_) => s.bass,
            Control::Band(i) => s.gains[i],
            Control::Advanced(0) => s.master_gain_db,
            Control::Advanced(1) => s.balance_db,
            Control::Advanced(2) => s.q_multiplier,
            Control::Advanced(_) => s.volume_leveling,
            _ => 0.0,
        }
    }

    fn slot(self, s: &mut Settings) -> Option<&mut f64> {
        Some(match self {
            Control::Effect(0) => &mut s.fidelity,
            Control::Effect(1) => &mut s.ambience,
            Control::Effect(2) => &mut s.surround,
            Control::Effect(3) => &mut s.dynamic_boost,
            Control::Effect(_) => &mut s.bass,
            Control::Band(i) => &mut s.gains[i],
            Control::Advanced(0) => &mut s.master_gain_db,
            Control::Advanced(1) => &mut s.balance_db,
            Control::Advanced(2) => &mut s.q_multiplier,
            Control::Advanced(_) => &mut s.volume_leveling,
            _ => return None,
        })
    }
}

/// Clickable screen areas, recorded while drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Power,
    PresetPrev,
    PresetNext,
    OutputPrev,
    OutputNext,
    View(View),
    Bypass,
    /// A control's label: clicking only focuses it.
    Focus(Control),
    /// A control's number: clicking it types a new one.
    Value(Control),
    /// A horizontal slider; the track spans the rect's width.
    Slider(Control, Rect),
    /// The equalizer: one column per band (the first `bands`), +12 dB at `area.y`,
    /// -12 dB at the bottom row.
    Eq { area: Rect, columns: [(u16, u16); MAX_BANDS], bands: usize },
    /// Fewer (-1) or more (+1) equalizer bands.
    Bands(i8),
}

/// The highest recent level of each spectrum bar: held for a moment, then falling.
#[derive(Default)]
pub struct Peaks {
    levels: Vec<(f32, Instant)>,
    updated: Option<Instant>,
}

impl Peaks {
    const HOLD: Duration = Duration::from_millis(350);
    /// Of the full height, per second.
    const FALL: f32 = 0.5;

    pub fn update(&mut self, levels: &[f32], now: Instant) -> impl Iterator<Item = f32> + '_ {
        if self.levels.len() != levels.len() {
            self.levels = vec![(0.0, now); levels.len()];
        }
        let since = self.updated.replace(now).map_or(0.0, |t| (now - t).as_secs_f32());
        for ((peak, at), &level) in self.levels.iter_mut().zip(levels) {
            if level >= *peak {
                (*peak, *at) = (level, now);
            } else if now - *at > Self::HOLD {
                *peak = (*peak - Self::FALL * since).max(level);
            }
        }
        self.levels.iter().map(|(peak, _)| *peak)
    }
}

/// What the mouse is dragging.
#[derive(Clone, Copy, Debug)]
enum Drag {
    Slider(Control, Rect),
    /// One equalizer band, with the row the mouse was last on.
    Band { band: usize, row: u16 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Send these settings to the engine.
    Apply(Box<Settings>),
    /// Route system audio through Tonelift (true) or straight to the device (false).
    Route(bool),
    /// A/B compare: pass audio through untouched (true).
    Bypass(bool),
    /// Play Tonelift's output on this sink.
    SetOutput(String),
    /// Save the current effects and EQ as a user preset; `overwrite` replaces another
    /// user preset of that name (the user confirmed).
    SavePreset { name: String, overwrite: bool },
    /// Start the daemon (after it was stopped).
    StartDaemon,
    /// Stop the daemon, then quit: audio goes back to the device.
    StopDaemon,
    /// Close the UI; the daemon keeps the audio running.
    Quit,
}

pub struct App {
    /// What the user has dialled in (power is the routing switch, not the engine's).
    pub settings: Settings,
    pub power: bool,
    /// A/B compare: the engine passes audio through untouched.
    pub bypass: bool,
    pub presets: Vec<Preset>,
    /// Which presets are FxSound's own (the rest are the user's).
    pub preset_builtin: Vec<bool>,
    /// Index into `presets`; out of range means none ("Custom").
    pub preset: usize,
    pub sinks: Vec<Device>,
    pub sink_names: Vec<String>,
    pub output: usize,
    pub focus: Control,
    pub view: Option<View>,
    pub hits: Vec<(Rect, Hit)>,
    drag: Option<Drag>,
    message: Option<(String, Instant)>,
    pub actions: Vec<Action>,
    /// Terminal height, to pick a view when the user has not chosen one.
    pub height: u16,
    /// Name being typed for "save preset", while the prompt is open.
    pub prompt: Option<String>,
    /// A control's new value being typed, while that prompt is open.
    pub entry: Option<(Control, String)>,
    /// A name the user was warned already belongs to another preset; entering it again
    /// replaces that preset.
    pub confirm_overwrite: Option<String>,
    /// Spectrum bands the last frame had room for.
    pub spectrum_bands: usize,
    pub peaks: Peaks,
}

impl App {
    pub fn new(presets: Vec<Preset>, sinks: Vec<Device>, output: &str) -> Self {
        let sink_names = sinks.iter().map(|s| s.short_name.clone()).collect();
        let output = sinks.iter().position(|s| s.name == output).unwrap_or(0);
        let settings = presets.first().map(|p| p.settings.clone()).unwrap_or_default();
        App {
            settings,
            power: true,
            bypass: false,
            preset_builtin: vec![true; presets.len()],
            presets,
            preset: 0,
            sinks,
            sink_names,
            output,
            focus: Control::Effect(0),
            view: None,
            hits: Vec::new(),
            drag: None,
            message: None,
            actions: Vec::new(),
            height: 40,
            prompt: None,
            entry: None,
            confirm_overwrite: None,
            spectrum_bands: 0,
            peaks: Peaks::default(),
        }
    }

    /// Takes on the daemon's state (on connecting, or after another client changed it).
    pub fn sync(&mut self, state: &State) {
        if let Ok(s) = state.sound.to_settings() {
            self.settings = s;
        }
        self.power = state.power;
        self.bypass = state.bypass;
        self.preset = self.presets.iter().position(|p| p.name == state.preset).unwrap_or(usize::MAX);
        if let Some(i) = self.sinks.iter().position(|s| s.name == state.output) {
            self.output = i;
        }
        if let Control::Band(b) = self.focus {
            self.focus = Control::Band(b.min(self.settings.num_bands - 1));
        }
        if matches!(self.entry, Some((Control::Band(b), _)) if b >= self.settings.num_bands) {
            self.entry = None;
        }
    }

    pub fn set_presets(&mut self, infos: Vec<PresetInfo>) {
        let current = self.presets.get(self.preset).map(|p| p.name.clone());
        self.presets.clear();
        self.preset_builtin.clear();
        for info in infos {
            if let Ok(settings) = info.sound.to_settings() {
                self.presets.push(Preset { name: info.name, settings });
                self.preset_builtin.push(info.builtin);
            }
        }
        self.preset = current.and_then(|c| self.presets.iter().position(|p| p.name == c)).unwrap_or(usize::MAX);
    }

    pub fn open_save_prompt(&mut self) {
        // Saving over a user preset is the common case; a built-in one needs a new name.
        let user = self.presets.get(self.preset).filter(|_| !self.preset_builtin[self.preset]);
        self.prompt = Some(user.map(|p| p.name.clone()).unwrap_or_default());
    }

    fn on_prompt_key(&mut self, key: KeyEvent) {
        let Some(text) = self.prompt.as_mut() else { return };
        match key.code {
            KeyCode::Esc => {
                self.prompt = None;
                self.confirm_overwrite = None;
            }
            KeyCode::Enter => {
                let name = text.trim().to_string();
                self.prompt = None;
                if name.is_empty() {
                    self.notify("Not saved: a preset needs a name");
                    return;
                }
                let lower = name.to_lowercase();
                let other = self.presets.iter().enumerate().find(|(i, p)| {
                    p.name.to_lowercase() == lower && !self.preset_builtin[*i] && *i != self.preset
                });
                let confirmed = self.confirm_overwrite.take().is_some_and(|c| c.to_lowercase() == lower);
                if other.is_some() && !confirmed {
                    // Ask before replacing another of the user's presets.
                    self.confirm_overwrite = Some(name.clone());
                    self.prompt = Some(name.clone());
                    self.notify(format!("{name:?} already exists: Enter replaces it, Esc keeps it"));
                    return;
                }
                self.actions.push(Action::SavePreset { name, overwrite: other.is_some() });
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => self.prompt = None,
            KeyCode::Char(c) if text.chars().count() < tonelift_daemon::store::MAX_PRESET_NAME => text.push(c),
            _ => {}
        }
    }

    /// Starts typing an exact value for `c`.
    pub fn open_entry(&mut self, c: Control) {
        if c.range().is_some() {
            self.focus = c;
            self.entry = Some((c, String::new()));
        }
    }

    fn on_entry_key(&mut self, key: KeyEvent) {
        let Some((c, text)) = self.entry.as_mut() else { return };
        let c = *c;
        match key.code {
            KeyCode::Esc => self.entry = None,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => self.entry = None,
            KeyCode::Enter => {
                let Some((min, max, ..)) = c.range() else { return };
                if text.is_empty() {
                    self.entry = None;
                    return;
                }
                match text.parse::<f64>() {
                    Ok(v) if (min..=max).contains(&v) => {
                        self.entry = None;
                        self.set_value(c, v);
                    }
                    // The prompt stays open, to correct it.
                    _ => self.notify(format!("{} takes a number from {min} to {max}", c.name())),
                }
            }
            KeyCode::Backspace => {
                text.pop();
            }
            // A decimal comma is as good as a point.
            KeyCode::Char(',') if text.len() < 6 => text.push('.'),
            KeyCode::Char(ch) if (ch.is_ascii_digit() || "+-.".contains(ch)) && text.len() < 6 => text.push(ch),
            _ => {}
        }
    }

    pub fn view(&self) -> View {
        self.view.unwrap_or(if self.height >= 30 { View::Pro } else { View::Lite })
    }

    pub fn preset_name(&self) -> &str {
        self.presets.get(self.preset).map_or("Custom", |p| p.name.as_str())
    }

    /// The current effects/EQ differ from what the selected preset would give.
    pub fn modified(&self) -> bool {
        let Some(p) = self.presets.get(self.preset) else { return true };
        !same_sound(&p.apply(&self.settings), &self.settings)
    }

    /// Steps the band count through 5, 10, 15, 20 and 31, carrying the curve over.
    pub fn change_bands(&mut self, dir: isize) {
        let i = BAND_COUNTS.iter().position(|n| *n == self.settings.num_bands).unwrap_or(1) as isize;
        let next = BAND_COUNTS[(i + dir).clamp(0, BAND_COUNTS.len() as isize - 1) as usize];
        if next == self.settings.num_bands {
            return;
        }
        self.settings.set_num_bands(next);
        if let Control::Band(b) = self.focus {
            self.focus = Control::Band(b.min(next - 1));
        }
        self.changed();
        self.notify(format!("Equalizer: {next} bands"));
    }

    pub fn output_name(&self) -> &str {
        self.sink_names.get(self.output).map_or("(none)", String::as_str)
    }

    pub fn message(&self) -> Option<&str> {
        self.message
            .as_ref()
            .filter(|(_, at)| at.elapsed() < Duration::from_secs(4))
            .map(|(m, _)| m.as_str())
    }

    pub fn notify(&mut self, m: impl Into<String>) {
        self.message = Some((m.into(), Instant::now()));
    }

    pub fn set_sinks(&mut self, sinks: Vec<Device>) {
        let current = self.sinks.get(self.output).map(|s| s.name.clone());
        self.sink_names = sinks.iter().map(|s| s.short_name.clone()).collect();
        self.output = current.and_then(|c| sinks.iter().position(|s| s.name == c)).unwrap_or(0);
        self.sinks = sinks;
    }

    /// Focus order for the current view.
    fn focus_order(&self) -> Vec<Control> {
        let mut v = vec![Control::Power, Control::Preset, Control::Output];
        v.extend((0..EFFECTS.len()).map(Control::Effect));
        if self.view() == View::Pro {
            v.extend((0..self.settings.num_bands).map(Control::Band));
            v.extend((0..ADVANCED.len()).map(Control::Advanced));
        }
        v
    }

    fn move_focus(&mut self, delta: isize) {
        let order = self.focus_order();
        let i = order.iter().position(|c| *c == self.focus).unwrap_or(0) as isize;
        let n = order.len() as isize;
        self.focus = order[((i + delta) % n + n) as usize % order.len()];
    }

    /// Jumps to the next/previous group (header, effects, EQ, advanced) for Tab.
    fn move_group(&mut self, forward: bool) {
        let group = |c: Control| match c {
            Control::Power | Control::Preset | Control::Output => 0,
            Control::Effect(_) => 1,
            Control::Band(_) => 2,
            Control::Advanced(_) => 3,
        };
        let order = self.focus_order();
        let starts: Vec<Control> =
            order.iter().enumerate().filter(|(i, c)| *i == 0 || group(order[i - 1]) != group(**c)).map(|(_, c)| *c).collect();
        let g = starts.iter().position(|c| group(*c) == group(self.focus)).unwrap_or(0);
        let n = starts.len();
        self.focus = starts[if forward { (g + 1) % n } else { (g + n - 1) % n }];
    }

    fn changed(&mut self) {
        self.actions.push(Action::Apply(Box::new(self.settings.clone())));
    }

    pub fn set_value(&mut self, c: Control, v: f64) {
        let Some((min, max, ..)) = c.range() else { return };
        let v = fine(v).clamp(min, max);
        if c == Control::Advanced(2) {
            // FxSound's Filter Q also returns every band to its default frequency.
            if self.settings.q_multiplier != v {
                self.settings.set_filter_q(v);
                self.changed();
            }
            return;
        }
        let Some(slot) = c.slot(&mut self.settings) else { return };
        if *slot != v {
            *slot = v;
            self.changed();
        }
    }

    /// Steps a value, starting from what is shown (a preset's 3.94 shows as 3.9). A coarse
    /// step from between two of its steps goes to the next one.
    pub fn nudge(&mut self, c: Control, dir: f64, by: Step) {
        let Some((_, _, step, _)) = c.range() else { return };
        let v = fine(c.get(&self.settings));
        if by == Step::Fine {
            return self.set_value(c, v + dir / FINE_PER_UNIT);
        }
        let snapped = (v / step).round() * step;
        let target = if (snapped - v).abs() > 1e-9 && (snapped - v).signum() == dir.signum() {
            snapped
        } else {
            snapped + dir * step
        };
        self.set_value(c, target);
    }

    pub fn toggle_power(&mut self) {
        self.power = !self.power;
        self.actions.push(Action::Route(self.power));
        self.notify(if self.power { "Power on: system audio goes through Tonelift" } else { "Power off: audio goes straight to the device" });
    }

    pub fn toggle_bypass(&mut self) {
        self.bypass = !self.bypass;
        self.actions.push(Action::Bypass(self.bypass));
        self.notify(if self.bypass { "A/B: bypass (original sound)" } else { "A/B: effects on" });
    }

    pub fn select_preset(&mut self, delta: isize) {
        if self.presets.is_empty() {
            return;
        }
        let n = self.presets.len() as isize;
        self.preset = ((self.preset as isize + delta) % n + n) as usize % self.presets.len();
        self.load_preset();
    }

    /// Loads the selected preset's effects and EQ, keeping the global controls.
    pub fn load_preset(&mut self) {
        let Some(p) = self.presets.get(self.preset) else { return };
        self.settings = p.apply(&self.settings);
        let name = p.name.clone();
        self.changed();
        self.notify(format!("Preset: {name}"));
    }

    pub fn select_output(&mut self, delta: isize) {
        if self.sinks.is_empty() {
            return;
        }
        let n = self.sinks.len() as isize;
        self.output = ((self.output as isize + delta) % n + n) as usize % self.sinks.len();
        self.actions.push(Action::SetOutput(self.sinks[self.output].name.clone()));
        self.notify(format!("Output: {}", self.output_name()));
    }

    pub fn reset_focused(&mut self) {
        if let Some((_, _, _, default)) = self.focus.range() {
            self.set_value(self.focus, default);
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if self.prompt.is_some() {
            return self.on_prompt_key(key);
        }
        if self.entry.is_some() {
            return self.on_entry_key(key);
        }
        let step = if key.modifiers.contains(KeyModifiers::SHIFT) { Step::Coarse } else { Step::Fine };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let vertical = matches!(self.focus, Control::Band(_));
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.actions.push(Action::Quit),
            KeyCode::Char('c') if ctrl => self.actions.push(Action::Quit),
            KeyCode::Char('Q') => self.actions.push(Action::StopDaemon),
            KeyCode::Char('S') => self.actions.push(Action::StartDaemon),
            KeyCode::Char('s') => self.open_save_prompt(),
            KeyCode::Char(' ') => self.toggle_power(),
            KeyCode::Char('b') => self.toggle_bypass(),
            KeyCode::Char('[') | KeyCode::Char('p') => self.select_preset(-1),
            KeyCode::Char(']') | KeyCode::Char('n') => self.select_preset(1),
            KeyCode::Char('o') => self.select_output(1),
            KeyCode::Char('O') => self.select_output(-1),
            KeyCode::Char('r') => self.load_preset(),
            KeyCode::Char('e') => self.change_bands(1),
            KeyCode::Char('E') => self.change_bands(-1),
            KeyCode::Char('0') | KeyCode::Backspace | KeyCode::Delete => self.reset_focused(),
            KeyCode::Char('v') => {
                self.view = Some(if self.view() == View::Pro { View::Lite } else { View::Pro });
                if self.view() == View::Lite && matches!(self.focus, Control::Band(_) | Control::Advanced(_)) {
                    self.focus = Control::Effect(0);
                }
            }
            KeyCode::Tab => self.move_group(true),
            KeyCode::BackTab => self.move_group(false),
            KeyCode::Up | KeyCode::Char('k') if vertical => self.nudge(self.focus, 1.0, step),
            KeyCode::Down | KeyCode::Char('j') if vertical => self.nudge(self.focus, -1.0, step),
            KeyCode::Left | KeyCode::Char('h') if vertical => self.move_focus(-1),
            KeyCode::Right | KeyCode::Char('l') if vertical => self.move_focus(1),
            KeyCode::PageUp => self.nudge(self.focus, 1.0, Step::Coarse),
            KeyCode::PageDown => self.nudge(self.focus, -1.0, Step::Coarse),
            KeyCode::Up | KeyCode::Char('k') => self.move_focus(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_focus(1),
            KeyCode::Left | KeyCode::Char('h') => self.adjust_focused(-1, step),
            KeyCode::Right | KeyCode::Char('l') => self.adjust_focused(1, step),
            KeyCode::Enter => match self.focus {
                Control::Power => self.toggle_power(),
                Control::Preset => self.select_preset(1),
                Control::Output => self.select_output(1),
                c => self.open_entry(c),
            },
            _ => {}
        }
    }

    fn adjust_focused(&mut self, dir: isize, step: Step) {
        match self.focus {
            Control::Power => self.toggle_power(),
            Control::Preset => self.select_preset(dir),
            Control::Output => self.select_output(dir),
            c => self.nudge(c, dir as f64, step),
        }
    }

    fn hit_at(&self, col: u16, row: u16) -> Option<Hit> {
        let p = Position::new(col, row);
        self.hits.iter().rev().find(|(r, _)| r.contains(p)).map(|(_, h)| *h)
    }

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        if self.prompt.is_some() || self.entry.is_some() {
            return;
        }
        let (col, row) = (ev.column, ev.row);
        match ev.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(hit) = self.hit_at(col, row) else { return };
                match hit {
                    Hit::Power => {
                        self.focus = Control::Power;
                        self.toggle_power();
                    }
                    Hit::PresetPrev | Hit::PresetNext => {
                        self.focus = Control::Preset;
                        self.select_preset(if hit == Hit::PresetPrev { -1 } else { 1 });
                    }
                    Hit::OutputPrev | Hit::OutputNext => {
                        self.focus = Control::Output;
                        self.select_output(if hit == Hit::OutputPrev { -1 } else { 1 });
                    }
                    Hit::View(v) => self.view = Some(v),
                    Hit::Bypass => self.toggle_bypass(),
                    Hit::Focus(c) => self.focus = c,
                    Hit::Value(c) => self.open_entry(c),
                    Hit::Bands(d) => self.change_bands(d as isize),
                    // A click in the equalizer only selects the band, so a stray one changes
                    // nothing; dragging up or down from there moves its gain.
                    Hit::Eq { columns, bands, .. } => {
                        if let Some(b) = band_at(&columns[..bands], col) {
                            self.focus = Control::Band(b);
                            self.drag = Some(Drag::Band { band: b, row });
                        }
                    }
                    Hit::Slider(c, track) => {
                        self.drag = Some(Drag::Slider(c, track));
                        // Pressing the knob takes hold of it: a cell covers several values,
                        // so setting the cell's own would lose the exact one.
                        if !self.grab_knob(c, track, col) {
                            self.drag_to(Drag::Slider(c, track), col, row, Step::Fine);
                        }
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(drag) = self.drag {
                    let by = if ev.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) { Step::Coarse } else { Step::Fine };
                    self.drag_to(drag, col, row, by);
                }
            }
            MouseEventKind::Up(_) => self.drag = None,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let dir = if ev.kind == MouseEventKind::ScrollUp { 1 } else { -1 };
                // Many terminals keep Shift+wheel for themselves, so Ctrl and Alt work too.
                let step = if ev.modifiers.is_empty() { Step::Fine } else { Step::Coarse };
                match self.hit_at(col, row) {
                    Some(Hit::Slider(c, _) | Hit::Value(c) | Hit::Focus(c)) => {
                        self.focus = c;
                        self.nudge(c, dir as f64, step);
                    }
                    Some(Hit::Eq { columns, bands, .. }) => {
                        if let Some(b) = band_at(&columns[..bands], col) {
                            self.focus = Control::Band(b);
                            self.nudge(Control::Band(b), dir as f64, step);
                        }
                    }
                    Some(Hit::PresetPrev | Hit::PresetNext) => self.select_preset(-dir),
                    Some(Hit::OutputPrev | Hit::OutputNext) => self.select_output(-dir),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Whether `col` is where the slider's cap is drawn now; focuses it if so. Not at the
    /// ends of the track, where a click means the minimum or maximum.
    fn grab_knob(&mut self, c: Control, track: Rect, col: u16) -> bool {
        let Some((min, max, ..)) = c.range() else { return false };
        let cell = col.saturating_sub(track.x);
        let knob = fader_half((c.get(&self.settings) - min) / (max - min), track.width) / 2;
        if cell == 0 || cell >= track.width.saturating_sub(1) || knob != cell {
            return false;
        }
        self.focus = c;
        true
    }

    fn drag_to(&mut self, drag: Drag, col: u16, row: u16, by: Step) {
        match drag {
            Drag::Slider(c, track) => {
                let Some((min, max, ..)) = c.range() else { return };
                let span = track.width.saturating_sub(1).max(1) as f64;
                let t = (col.saturating_sub(track.x) as f64 / span).clamp(0.0, 1.0);
                self.focus = c;
                self.set_value(c, min + t * (max - min));
            }
            // Only the band that was picked up moves, however far sideways the mouse goes. A
            // row is worth a step, not its share of the scale: that would be 1 to 3 dB, as the
            // terminal reports the mouse by whole rows.
            Drag::Band { band, row: last } => {
                let rows = last as f64 - row as f64;
                if rows != 0.0 {
                    let per_row = if by == Step::Fine { 1.0 / FINE_PER_UNIT } else { 1.0 };
                    self.set_value(Control::Band(band), fine(self.settings.gains[band]) + rows * per_row);
                    self.drag = Some(Drag::Band { band, row });
                }
            }
        }
    }
}

/// The band whose column contains `col`.
fn band_at(columns: &[(u16, u16)], col: u16) -> Option<usize> {
    columns.iter().position(|&(a, b)| col >= a && col < b)
}
