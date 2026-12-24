// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// The interactive terminal UI: keyboard and mouse, ~30 frames per second.
//
// The UI is a client of the Tonelift daemon, which owns the audio. Opening the UI starts the
// daemon if it is not running; closing the UI (q) leaves it running, Q stops it. If the
// daemon goes away (stopped, restarted) the UI keeps going and reconnects by itself.

mod app;
mod ui;

use std::time::{Duration, Instant};

use anyhow::Result;
use tonelift_daemon::launch::{self, LaunchArgs, Started};
use tonelift_daemon::protocol::{Request, Sound};
use tonelift_daemon::{Client, ClientError};
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use ratatui::crossterm::execute;

use app::{Action, App};
use ui::Status;

const FRAME: Duration = Duration::from_millis(33);
const DEVICE_REFRESH: Duration = Duration::from_secs(5);
const RECONNECT_EVERY: Duration = Duration::from_secs(1);

pub struct Options {
    pub output: Option<String>,
    /// Sink channel count; None follows the output device.
    pub channels: Option<usize>,
    pub route: bool,
}

impl Options {
    fn launch_args(&self) -> LaunchArgs {
        LaunchArgs { output: self.output.clone(), channels: self.channels, auto_channels: false, no_route: !self.route }
    }
}

pub fn run(opts: Options) -> Result<()> {
    let started = launch::start(&opts.launch_args())?;
    let mut client = Client::connect_default()?;
    if matches!(started, Started::Already(_)) {
        // The daemon was already running: carry out what was asked on the command line.
        if let Some(o) = &opts.output {
            client.change(&Request::Output { sink: o.clone() })?;
        }
        if let Some(n) = opts.channels {
            client.change(&Request::Channels { channels: Some(n) })?;
        }
    }
    let state = client.state()?;
    let mut app = App::new(Vec::new(), client.devices()?, &state.output);
    app.set_presets(client.presets()?);
    app.sync(&state);
    app.notify(match started {
        Started::New(_) => "Started · q closes, audio keeps going · Q stops",
        Started::Already(_) => "Connected · q closes, audio keeps going · Q stops",
    });

    let mut link = Link { client: Some(client), revision: state.revision, last_attempt: Instant::now(), opts };
    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let result = event_loop(&mut terminal, &mut app, &mut link);
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// The connection to the daemon, re-established whenever it drops.
struct Link {
    client: Option<Client>,
    /// The daemon state revision the UI shows.
    revision: u64,
    last_attempt: Instant,
    opts: Options,
}

impl Link {
    /// Connects if needed, and brings the UI up to date with the daemon.
    fn ensure(&mut self, app: &mut App) {
        if self.client.is_some() || self.last_attempt.elapsed() < RECONNECT_EVERY {
            return;
        }
        self.last_attempt = Instant::now();
        let Ok(mut c) = Client::connect_default() else { return };
        let fresh = (|| -> Result<_, ClientError> { Ok((c.devices()?, c.presets()?, c.state()?)) })();
        if let Ok((devices, presets, state)) = fresh {
            app.set_sinks(devices);
            app.set_presets(presets);
            app.sync(&state);
            self.revision = state.revision;
            self.client = Some(c);
            app.notify("Reconnected to the Tonelift daemon");
        }
    }

    /// Runs `f` on the connection; a broken connection is dropped (and retried later),
    /// a refusal is shown to the user.
    fn call<T>(&mut self, app: &mut App, f: impl FnOnce(&mut Client) -> Result<T, ClientError>) -> Option<T> {
        let c = self.client.as_mut()?;
        match f(c) {
            Ok(v) => Some(v),
            Err(e) => {
                if e.is_disconnect() {
                    self.client = None;
                    self.last_attempt = Instant::now();
                } else {
                    app.notify(e.to_string());
                }
                None
            }
        }
    }

    /// Records the revision our own change produced. If someone else changed something
    /// in between, the revision jumps by more than one and the next poll resyncs.
    fn changed(&mut self, revision: Option<u64>) {
        if revision == Some(self.revision + 1) {
            self.revision += 1;
        }
    }

    fn resync(&mut self, app: &mut App) {
        if let Some(state) = self.call(app, |c| c.state()) {
            app.sync(&state);
            self.revision = state.revision;
        }
    }
}

fn event_loop(terminal: &mut ratatui::DefaultTerminal, app: &mut App, link: &mut Link) -> Result<()> {
    let mut last_refresh = Instant::now();
    let mut spectrum = Vec::new();
    let mut status = Status::default();
    loop {
        link.ensure(app);
        status.connected = false;
        if let Some(s) = link.call(app, |c| c.status()) {
            if s.revision != link.revision {
                link.resync(app); // another client changed something
            }
            status = Status {
                connected: true,
                streaming: s.streaming,
                rate: s.rate,
                quantum: s.quantum,
                layout: s.layout,
                peaks: s.peaks,
                labels: s.labels,
                leveling_gain: s.leveling_gain,
                boost_gain: s.boost_gain,
                underruns: s.underruns,
                error: s.error,
            };
            let bands = app.spectrum_bands;
            spectrum = link.call(app, |c| c.spectrum(bands)).unwrap_or_default();
        }
        if !status.connected {
            spectrum.clear();
        }
        terminal.draw(|f| ui::draw(f, app, &status, &spectrum))?;

        let deadline = Instant::now() + FRAME;
        while let Some(timeout) = deadline.checked_duration_since(Instant::now()) {
            if !event::poll(timeout)? {
                break;
            }
            match event::read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => app.on_key(k),
                Event::Mouse(m) => app.on_mouse(m),
                _ => {}
            }
        }

        // Coalesce: only the newest settings matter.
        let actions = std::mem::take(&mut app.actions);
        if let Some(Action::Apply(s)) = actions.iter().rev().find(|a| matches!(a, Action::Apply(_))) {
            let sound = Sound::from(&**s);
            let preset = app.presets.get(app.preset).map(|p| p.name.clone());
            let rev = link.call(app, |c| c.change(&Request::Set { sound, preset }));
            link.changed(rev);
        }
        for a in actions {
            let connected = link.client.is_some();
            match a {
                Action::Apply(_) => {}
                Action::Quit => return Ok(()),
                Action::StopDaemon => {
                    if connected {
                        launch::stop()?;
                    }
                    return Ok(());
                }
                Action::StartDaemon => {
                    if connected {
                        app.notify("Tonelift is already running");
                        continue;
                    }
                    match launch::start(&link.opts.launch_args()) {
                        Ok(_) => {
                            link.last_attempt = Instant::now() - RECONNECT_EVERY;
                            link.ensure(app);
                        }
                        Err(e) => app.notify(format!("could not start Tonelift: {e:#}")),
                    }
                }
                _ if !connected => app.notify("Not connected to the Tonelift daemon (S starts it)"),
                Action::Route(on) => {
                    let rev = link.call(app, |c| c.change(&Request::Power { on }));
                    link.changed(rev);
                }
                Action::Bypass(on) => {
                    let rev = link.call(app, |c| c.change(&Request::Bypass { on }));
                    link.changed(rev);
                }
                Action::SetOutput(sink) => {
                    let rev = link.call(app, |c| c.change(&Request::Output { sink }));
                    link.changed(rev);
                    if rev.is_some()
                        && let Some(s) = link.call(app, |c| c.status())
                    {
                        app.notify(format!("Output: {} (Tonelift is now {})", app.output_name(), s.layout));
                    } else {
                        link.resync(app); // back to the device the daemon is really on
                    }
                }
                Action::SavePreset { name, overwrite } => {
                    let rev = link.call(app, |c| c.change(&Request::SavePreset { name: name.clone(), overwrite }));
                    if rev.is_some() {
                        if let Some(p) = link.call(app, |c| c.presets()) {
                            app.set_presets(p);
                        }
                        link.resync(app);
                        app.notify(format!("Saved preset {name:?}"));
                    }
                }
            }
        }

        if last_refresh.elapsed() > DEVICE_REFRESH {
            last_refresh = Instant::now();
            if let Some(devices) = link.call(app, |c| c.devices())
                && devices != app.sinks
            {
                app.set_sinks(devices);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::app::{Action, App, Control, Hit, View};
    use super::ui::{self, Status};
    use tonelift_daemon::protocol::{Device, State};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    fn app() -> App {
        let device = |name: &str, short: &str| Device {
            name: name.into(),
            description: format!("Built-in Audio {short}"),
            short_name: short.into(),
            layout: "stereo".into(),
        };
        App::new(tonelift_dsp::preset::builtin(), vec![device("a", "Headphones"), device("b", "HDMI 1")], "a")
    }

    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let status = Status {
            connected: true,
            streaming: true,
            rate: 48000,
            quantum: 512,
            layout: "stereo".into(),
            peaks: vec![0.4, 0.35],
            labels: vec!["L".into(), "R".into()],
            boost_gain: 1.7,
            leveling_gain: 1.0,
            ..Default::default()
        };
        // Two frames: the first tells the app how many spectrum bands fit.
        term.draw(|f| ui::draw(f, app, &status, &[])).unwrap();
        let levels: Vec<f32> = (0..app.spectrum_bands).map(|i| [0.8, 0.3, 0.55, 0.1][i % 4]).collect();
        term.draw(|f| ui::draw(f, app, &status, &levels)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }
    }

    fn slider_track(app: &App, c: Control) -> ratatui::layout::Rect {
        app.hits.iter().find_map(|(_, h)| match h { Hit::Slider(x, t) if *x == c => Some(*t), _ => None }).unwrap()
    }

    #[test]
    fn snapshots() {
        let mut a = app();
        let pro = render(&mut a, 100, 34);
        let mut b = app();
        let lite = render(&mut b, 80, 20);
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::write(dir.join("tui-pro.txt"), &pro).unwrap();
        std::fs::write(dir.join("tui-lite.txt"), &lite).unwrap();
        assert!(pro.contains("Equalizer") && pro.contains("General"));
        assert!(!lite.contains("Equalizer"));
    }

    #[test]
    fn lite_gives_the_spectrum_the_full_width() {
        let mut a = app();
        a.view = Some(super::app::View::Lite);
        for (w, h) in [(60, 14), (60, 17), (80, 20), (80, 24), (140, 40), (240, 60)] {
            let snap = render(&mut a, w, h);
            for c in (0..5).map(Control::Effect) {
                assert!(slider_track(&a, c).width >= 4, "{w}x{h}");
            }
            assert!(snap.contains("Bass Boost"), "{w}x{h}:\n{snap}");
            // From 17 rows up the two are stacked, and the sliders get the width as well.
            let stacked = slider_track(&a, Control::Effect(0)).width > w / 2;
            assert_eq!(stacked, h >= 17, "{w}x{h}:\n{snap}");
            assert!(snap.contains("Spectrum") && a.spectrum_bands > 0);
            assert!(a.spectrum_bands <= 32);
        }
    }

    #[test]
    fn peaks_hold_then_fall_to_the_bar() {
        use std::time::{Duration, Instant};
        let (mut p, t) = (super::app::Peaks::default(), Instant::now());
        let mut at = |level: f32, ms: u64| p.update(&[level], t + Duration::from_millis(ms)).next().unwrap();
        assert_eq!(at(0.8, 0), 0.8);
        assert_eq!(at(0.2, 300), 0.8);
        let falling = at(0.2, 600);
        assert!(falling < 0.8 && falling > 0.2);
        assert_eq!(at(0.2, 5000), 0.2);
        assert_eq!(at(0.9, 5020), 0.9);
    }

    #[test]
    fn click_and_drag_slider() {
        let mut a = app();
        render(&mut a, 100, 34);
        let t = slider_track(&a, Control::Effect(4));
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), t.right() - 1, t.y));
        assert_eq!(a.settings.bass, 10.0);
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), t.x, t.y + 3)); // drifting off the row still drags
        assert_eq!(a.settings.bass, 0.0);
        a.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), t.x, t.y));
        a.on_mouse(mouse(MouseEventKind::ScrollUp, t.x + 2, t.y));
        assert_eq!(a.settings.bass, 0.1);
        assert_eq!(a.focus, Control::Effect(4));
        assert!(matches!(a.actions.last(), Some(Action::Apply(s)) if s.bass == 0.1));
    }

    #[test]
    fn a_stray_click_in_the_equalizer_changes_nothing() {
        let mut a = app();
        a.set_value(Control::Band(3), 5.3);
        a.actions.clear();
        render(&mut a, 100, 34);
        let before = a.settings.gains;
        let (area, columns) = a.hits.iter().find_map(|(_, h)| match h { Hit::Eq { area, columns, .. } => Some((*area, *columns)), _ => None }).unwrap();
        for (b, column) in columns.iter().enumerate().take(10) {
            for row in area.y..area.bottom() {
                a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), column.0 + 1, row));
                a.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), column.0 + 1, row));
                assert_eq!(a.focus, Control::Band(b), "a click selects the band");
            }
        }
        assert_eq!(a.settings.gains, before);
        assert!(a.actions.is_empty());
    }

    #[test]
    fn dragging_moves_one_band_from_its_gain() {
        let mut a = app();
        a.set_value(Control::Band(3), 5.3);
        render(&mut a, 100, 34);
        let (area, columns) = a.hits.iter().find_map(|(_, h)| match h { Hit::Eq { area, columns, .. } => Some((*area, *columns)), _ => None }).unwrap();
        let before = a.settings.gains;
        // Picked up away from its tip: it does not jump there.
        let row = area.bottom() - 3;
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), columns[3].0 + 1, row));
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), columns[3].0 + 1, row - 1));
        assert_eq!(a.settings.gains[3], 5.4, "0.1 a row");
        // Drifting over the other bands leaves them alone; going back restores the gain.
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), columns[7].0 + 1, row - 1));
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), columns[7].0 + 1, row));
        assert_eq!(a.settings.gains, before);
        // With Ctrl, 1 dB a row, up to the limit.
        let ctrl = |row| MouseEvent { modifiers: KeyModifiers::CONTROL, ..mouse(MouseEventKind::Drag(MouseButton::Left), columns[3].0 + 1, row) };
        a.on_mouse(ctrl(row - 2));
        assert_eq!(a.settings.gains[3], 7.3);
        a.on_mouse(ctrl(0));
        assert_eq!((a.settings.gains[3], a.focus), (12.0, Control::Band(3)));
        a.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), columns[3].0 + 1, 0));
        assert!(a.modified());
    }

    #[test]
    fn header_buttons() {
        let mut a = app();
        render(&mut a, 100, 34);
        let find = |a: &App, want: Hit| a.hits.iter().find(|(_, h)| *h == want).unwrap().0;
        let p = find(&a, Hit::PresetNext);
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), p.x, p.y));
        assert_eq!(a.preset_name(), "Music");
        let pw = find(&a, Hit::Power);
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), pw.x, pw.y));
        assert!(!a.power);
        assert!(a.actions.contains(&Action::Route(false)));
        let o = find(&a, Hit::OutputNext);
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), o.x, o.y));
        assert!(a.actions.contains(&Action::SetOutput("b".into())));
        let lite = find(&a, Hit::View(View::Lite));
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), lite.x, lite.y));
        assert_eq!(a.view(), View::Lite);
    }

    #[test]
    fn band_count_switch() {
        let mut a = app();
        render(&mut a, 120, 40);
        let more = a.hits.iter().find(|(_, h)| *h == Hit::Bands(1)).unwrap().0;
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), more.x, more.y));
        assert_eq!(a.settings.num_bands, 15);
        a.on_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        a.on_key(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE));
        assert_eq!(a.settings.num_bands, 31);
        let snap = render(&mut a, 120, 40);
        std::fs::write(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tui-31.txt"), &snap).unwrap();
        let eq = a.hits.iter().find_map(|(_, h)| match h { Hit::Eq { bands, .. } => Some(*bands), _ => None });
        assert_eq!(eq, Some(31));
        // Filter Q puts the bands back on their default frequencies, as in FxSound.
        a.settings.freqs[0] = 30.0;
        a.set_value(Control::Advanced(2), 2.0);
        assert_eq!(a.settings.freqs[0], 20.0);
    }

    #[test]
    fn keyboard() {
        let mut a = app();
        let key = |a: &mut App, c: KeyCode| a.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        assert_eq!(a.focus, Control::Effect(0));
        let start = a.settings.fidelity; // 3.94 from the General preset
        key(&mut a, KeyCode::Left);
        assert_eq!(a.settings.fidelity, 3.8, "steps from the 3.9 that is shown");
        key(&mut a, KeyCode::Right);
        key(&mut a, KeyCode::Right);
        assert_eq!(a.settings.fidelity, 4.0);
        key(&mut a, KeyCode::Char('r'));
        assert_eq!(a.settings.fidelity, start);
        key(&mut a, KeyCode::Tab); // to the EQ
        assert_eq!(a.focus, Control::Band(0));
        key(&mut a, KeyCode::Up);
        key(&mut a, KeyCode::Right);
        key(&mut a, KeyCode::Down);
        assert_eq!((a.settings.gains[0], a.focus), (0.1, Control::Band(1)));
        key(&mut a, KeyCode::Char('b'));
        assert_eq!(a.actions.last(), Some(&Action::Bypass(true)));
        key(&mut a, KeyCode::Char('q'));
        assert_eq!(a.actions.last(), Some(&Action::Quit));
        key(&mut a, KeyCode::Char('Q'));
        assert_eq!(a.actions.last(), Some(&Action::StopDaemon));
    }

    #[test]
    fn fine_and_coarse_steps_on_every_control() {
        let controls = (0..5).map(Control::Effect).chain([Control::Band(3)]).chain((0..4).map(Control::Advanced));
        for c in controls {
            let mut a = app();
            let (min, max, coarse, _) = c.range().unwrap();
            assert!(coarse == 1.0 || coarse == 0.5);
            let press = |a: &mut App, code, m| a.on_key(KeyEvent::new(code, m));
            let (up, down) = if matches!(c, Control::Band(_)) { (KeyCode::Up, KeyCode::Down) } else { (KeyCode::Right, KeyCode::Left) };
            a.focus = c;
            a.set_value(c, min);
            for i in 1..=7 {
                press(&mut a, up, KeyModifiers::NONE);
                // Exactly the decimal number, with no 0.30000000000000004 in the settings file.
                assert_eq!(c.get(&a.settings), ((min * 10.0) as i32 + i) as f64 / 10.0, "{c:?}");
            }
            press(&mut a, down, KeyModifiers::NONE);
            assert_eq!(c.get(&a.settings), ((min * 10.0) as i32 + 6) as f64 / 10.0);
            // Coarse: to the next coarse step, then on by whole ones.
            press(&mut a, up, KeyModifiers::SHIFT);
            let next = min + 1.0; // from 0.6, the next step of 1 and of 0.5 alike
            assert_eq!(c.get(&a.settings), next, "{c:?}");
            press(&mut a, KeyCode::PageUp, KeyModifiers::NONE);
            assert_eq!(c.get(&a.settings), next + coarse);
            press(&mut a, KeyCode::PageDown, KeyModifiers::NONE);
            assert_eq!(c.get(&a.settings), next);
            a.set_value(c, max);
            press(&mut a, up, KeyModifiers::NONE);
            assert_eq!(c.get(&a.settings), max);
        }
    }

    #[test]
    fn typing_an_exact_value() {
        let mut a = app();
        let key = |a: &mut App, c: KeyCode| a.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        let enter = |a: &mut App, text: &str| {
            for c in text.chars() {
                key(a, KeyCode::Char(c));
            }
            key(a, KeyCode::Enter);
        };
        a.focus = Control::Band(2);
        key(&mut a, KeyCode::Enter);
        for c in "-3,q7".chars() {
            key(&mut a, KeyCode::Char(c)); // a decimal comma; 'q' neither types nor quits
        }
        let snap = render(&mut a, 100, 34);
        assert!(snap.contains("Band 3 (-12 to 12): -3.7█"), "{snap}");
        key(&mut a, KeyCode::Enter);
        assert_eq!(a.settings.gains[2], -3.7);
        assert!(a.entry.is_none());
        assert!(matches!(a.actions.as_slice(), [Action::Apply(s)] if s.gains[2] == -3.7));
        assert!(render(&mut a, 100, 34).contains("-3.7"));

        // Out of range or not a number: nothing changes, and it can be corrected.
        key(&mut a, KeyCode::Enter);
        enter(&mut a, "13");
        assert_eq!(a.settings.gains[2], -3.7);
        assert!(a.message().unwrap().contains("from -12 to 12"));
        key(&mut a, KeyCode::Backspace);
        enter(&mut a, ".5");
        assert_eq!(a.settings.gains[2], 1.5);
        key(&mut a, KeyCode::Enter);
        enter(&mut a, "--");
        assert!(a.entry.is_some());
        key(&mut a, KeyCode::Esc);
        assert_eq!((a.settings.gains[2], a.entry.is_none(), a.actions.len()), (1.5, true, 2));

        // Clicking a number types a new one, rather than jumping to the end of the slider.
        for c in [Control::Effect(1), Control::Band(5), Control::Advanced(0)] {
            render(&mut a, 100, 34);
            let r = a.hits.iter().find(|(_, h)| *h == Hit::Value(c)).unwrap().0;
            let before = c.get(&a.settings);
            a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), r.right() - 1, r.y));
            assert_eq!(c.get(&a.settings), before);
            assert_eq!(a.focus, c);
            enter(&mut a, "2.3");
            assert_eq!(c.get(&a.settings), 2.3);
        }
    }

    #[test]
    fn mouse_keeps_and_tunes_exact_values() {
        let mut a = app();
        a.set_value(Control::Effect(4), 4.6);
        render(&mut a, 100, 34);
        // Pressing the knob takes hold of it without changing the value.
        let t = slider_track(&a, Control::Effect(4));
        let knob = t.x + super::app::fader_half(0.46, t.width) / 2;
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), knob, t.y));
        assert_eq!((a.settings.bass, a.focus), (4.6, Control::Effect(4)));
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), knob + 1, t.y));
        assert!(a.settings.bass > 4.6 && a.settings.bass < 5.5, "{}", a.settings.bass);
        a.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), knob + 1, t.y));

        // The wheel: 0.1, or a coarse step with a modifier; over the label as well.
        a.set_value(Control::Effect(4), 4.6);
        a.on_mouse(mouse(MouseEventKind::ScrollDown, t.x, t.y));
        assert_eq!(a.settings.bass, 4.5);
        a.on_mouse(mouse(MouseEventKind::ScrollUp, t.x - 14, t.y));
        assert_eq!(a.settings.bass, 4.6);
        a.on_mouse(MouseEvent { modifiers: KeyModifiers::CONTROL, ..mouse(MouseEventKind::ScrollUp, t.x, t.y) });
        assert_eq!(a.settings.bass, 5.0);
    }

    #[test]
    fn a_click_lands_where_the_value_is_drawn() {
        let mut a = app();
        for (w, h) in [(60, 30), (80, 34), (100, 34), (140, 50), (200, 60)] {
            render(&mut a, w, h);
            for c in (0..5).map(Control::Effect).chain((0..4).map(Control::Advanced)) {
                // (On the narrowest terminal some have only their number.)
                let Some(t) = a.hits.iter().find_map(|(_, h)| match h { Hit::Slider(x, t) if *x == c => Some(*t), _ => None }) else { continue };
                let (min, max, ..) = c.range().unwrap();
                for col in t.x..t.right() {
                    let v = min + (col - t.x) as f64 / (t.width - 1) as f64 * (max - min);
                    assert_eq!(t.x + super::app::fader_half((v - min) / (max - min), t.width) / 2, col);
                }
            }
            let area = a.hits.iter().find_map(|(_, h)| match h { Hit::Eq { area, .. } => Some(*area), _ => None }).unwrap();
            assert_eq!(area.height % 2, 1, "0 dB has a row of its own at {w}x{h}");
        }
    }

    #[test]
    fn values_stay_readable_at_every_size() {
        // The widest gains, with the most bands: the focused one is always there in full.
        let mut a = app();
        for bands in [5, 10, 15, 20, 31] {
            a.settings.set_num_bands(bands);
            a.settings.gains = [-11.9; tonelift_dsp::MAX_BANDS];
            for b in 0..bands {
                a.focus = Control::Band(b);
                a.settings.gains[b] = -10.7;
                for w in [60, 80, 100, 140] {
                    let snap = render(&mut a, w, 40);
                    assert!(snap.contains("-10.7"), "{bands} bands, band {b}, width {w}:\n{snap}");
                    assert!(!snap.contains("-11.9-") && !snap.contains("-10.7-"), "{bands} bands, width {w}:\n{snap}");
                    assert!(snap.contains("Master Gain") && snap.contains("0.0 dB"), "width {w}:\n{snap}");
                }
                a.settings.gains[b] = -11.9;
            }
        }
    }

    #[test]
    fn equalizer_labels_stay_put_and_whole() {
        let mut a = app();
        for bands in [5, 10, 15, 20, 31] {
            a.settings.set_num_bands(bands);
            for (w, h) in [(60, 30), (80, 32), (100, 34), (110, 38), (140, 50), (190, 48), (240, 60)] {
                let labels = |a: &App| -> Vec<_> {
                    let mut v: Vec<_> = a.hits.iter().filter_map(|(r, h)| match h { Hit::Value(Control::Band(b)) => Some((*b, *r)), _ => None }).collect();
                    v.remove(0); // the selected band's, in the title
                    v
                };
                a.settings.gains = [-11.9; tonelift_dsp::MAX_BANDS];
                a.focus = Control::Band(0);
                render(&mut a, w, h);
                let first = labels(&a);
                // Every band has its gain on a terminal of ordinary width.
                if w >= 110 {
                    assert_eq!(first.len(), bands, "{bands} bands at {w}x{h}");
                }
                for (i, (_, r)) in first.iter().enumerate() {
                    assert_eq!(r.width, 5, "{bands} bands at {w}x{h}: cut off");
                    // A space between any two on one row.
                    assert!(first[i + 1..].iter().all(|(_, o)| o.y != r.y || o.x > r.right()), "{bands} bands at {w}x{h}");
                }
                for b in 0..bands {
                    a.focus = Control::Band(b);
                    render(&mut a, w, h);
                    assert_eq!(labels(&a), first, "{bands} bands at {w}x{h}, band {b} selected");
                }
            }
        }
    }

    #[test]
    fn small_gain_changes_show_in_the_bars() {
        let mut a = app();
        for (w, h) in [(80, 32), (110, 38), (140, 50)] {
            for bands in [10, 31] {
                a.settings.set_num_bands(bands);
                let mut bars = |v: f64| {
                    a.settings.gains = [0.0; tonelift_dsp::MAX_BANDS];
                    a.settings.gains[3] = v;
                    let snap = render(&mut a, w, h);
                    let area = a.hits.iter().find_map(|(_, h)| match h { Hit::Eq { area, .. } => Some(*area), _ => None }).unwrap();
                    let rows: Vec<_> = snap.lines().skip(area.y as usize).take(area.height as usize).map(str::to_string).collect();
                    (rows, area.height)
                };
                let height = bars(0.0).1;
                // An eighth of a row, and never more than half a decibel.
                let step = 12.0 / ((height - 1) / 2 * 8) as f64;
                assert!(step <= 0.5, "{step} dB at {w}x{h}");
                for sign in [1.0, -1.0] {
                    let steps = (12.0 / step).round() as usize;
                    for i in 0..steps {
                        let (v, next) = (i as f64 * step * sign, (i + 1) as f64 * step * sign);
                        assert_ne!(bars(v).0, bars(next).0, "{v} and {next} at {w}x{h}");
                    }
                }
                assert_ne!(bars(0.0).0, bars(0.1).0);
                assert_ne!(bars(0.1).0, bars(-0.1).0);
            }
        }
    }

    #[test]
    fn save_preset_prompt() {
        let mut a = app();
        let key = |a: &mut App, c: KeyCode| a.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        key(&mut a, KeyCode::Char('s'));
        assert_eq!(a.prompt.as_deref(), Some(""), "a built-in preset is not offered for overwriting");
        for c in "Night q".chars() {
            key(&mut a, KeyCode::Char(c)); // 'q' is text here, not quit
        }
        key(&mut a, KeyCode::Backspace);
        key(&mut a, KeyCode::Backspace);
        let snap = render(&mut a, 100, 34);
        assert!(snap.contains("Save preset as: Night█"), "{snap}");
        key(&mut a, KeyCode::Enter);
        assert_eq!(a.actions, vec![Action::SavePreset { name: "Night".into(), overwrite: false }]);
        assert!(a.prompt.is_none());
        key(&mut a, KeyCode::Char('s'));
        key(&mut a, KeyCode::Esc);
        assert!(a.prompt.is_none() && a.actions.len() == 1, "Esc cancels");
    }

    #[test]
    fn replacing_another_preset_needs_a_second_enter() {
        let mut a = app();
        let mut infos: Vec<tonelift_daemon::protocol::PresetInfo> = tonelift_dsp::preset::builtin()
            .into_iter()
            .map(|p| tonelift_daemon::protocol::PresetInfo { name: p.name, builtin: true, sound: tonelift_daemon::Sound::from(&p.settings) })
            .collect();
        infos.push(tonelift_daemon::protocol::PresetInfo { name: "Night".into(), builtin: false, sound: tonelift_daemon::Sound::default() });
        a.set_presets(infos);
        a.preset = 0; // General is loaded, not Night
        let key = |a: &mut App, c: KeyCode| a.on_key(KeyEvent::new(c, KeyModifiers::NONE));
        key(&mut a, KeyCode::Char('s'));
        for c in "night".chars() {
            key(&mut a, KeyCode::Char(c));
        }
        key(&mut a, KeyCode::Enter);
        assert!(a.actions.is_empty(), "not saved yet");
        assert_eq!(a.prompt.as_deref(), Some("night"), "asks again");
        assert!(a.message().unwrap().contains("already exists"));
        key(&mut a, KeyCode::Enter);
        assert_eq!(a.actions, vec![Action::SavePreset { name: "night".into(), overwrite: true }]);

        // Esc at the question keeps the old preset.
        a.actions.clear();
        key(&mut a, KeyCode::Char('s'));
        for c in "Night".chars() {
            key(&mut a, KeyCode::Char(c));
        }
        key(&mut a, KeyCode::Enter);
        key(&mut a, KeyCode::Esc);
        assert!(a.actions.is_empty() && a.prompt.is_none() && a.confirm_overwrite.is_none());
    }

    #[test]
    fn follows_the_daemon_state() {
        let mut a = app();
        let mut sound = tonelift_daemon::Sound::from(&tonelift_dsp::preset::builtin()[1].settings);
        sound.effects.bass = 8.0;
        sound.eq = tonelift_daemon::Sound::from(&{
            let mut s = tonelift_dsp::Settings::default();
            s.set_num_bands(5);
            s
        })
        .eq;
        a.focus = super::app::Control::Band(9);
        a.sync(&State { revision: 9, sound, preset: "Music".into(), power: false, bypass: true, output: "b".into(), channels: None });
        assert_eq!((a.preset_name(), a.power, a.bypass, a.output_name()), ("Music", false, true, "HDMI 1"));
        assert_eq!((a.settings.bass, a.settings.num_bands), (8.0, 5));
        assert_eq!(a.focus, super::app::Control::Band(4), "focus stays on a band that exists");
        assert!(a.modified());
        let snap = render(&mut a, 100, 34);
        assert!(snap.contains("OFF") && snap.contains("Music*"), "{snap}");
    }

    #[test]
    fn shows_a_lost_daemon() {
        let mut a = app();
        let mut term = Terminal::new(TestBackend::new(100, 34)).unwrap();
        term.draw(|f| ui::draw(f, &mut a, &Status::default(), &[])).unwrap();
        let buf = term.backend().buffer().clone();
        let text: String = (0..34).flat_map(|y| (0..100).map(move |x| (x, y))).map(|p| buf[p].symbol().to_string()).collect();
        assert!(text.contains("not connected to the Tonelift daemon"));
    }
}
