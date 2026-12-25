# Changelog

All notable changes to Tonelift. Versions follow [Semantic Versioning](https://semver.org/).

## Unreleased

### Fixed

- Status bars (`tlift status --follow`) could show "stopped" for up to 10 seconds after Tonelift
  started, if they tried to connect just before it was ready.
- **A preset could show as modified (`*`) after closing and reopening the UI**, though nothing
  had been changed. Numbers sent to the daemon could come back different in the last digit.
  They now arrive exactly, and settings saved with such a difference count as unchanged.

## 0.1.0-rc4 — 2026-12-25

### Fixed

- **The release binary runs on more distributions.** The rc3 one needed glibc 2.43 and did not
  start on Debian 13, Fedora 43 or Ubuntu 24.04. Releases are now built in a Debian 13
  container (`packaging/dist.sh --portable`) and need glibc 2.39.
- **Saving a preset could silently replace another one** whose name differs only in punctuation
  or spacing: "Late Night!" overwrote "Late Night", because both were kept in
  `late-night.toml`. Each preset now gets its own file, and a file Tonelift cannot read is not
  overwritten either.
- **Tonelift says so when it cannot work.** It needs WirePlumber 0.5; with an older one (Ubuntu
  24.04 has 0.4) apps play past it, while `tlift status` said "system audio goes through
  Tonelift". `tlift start`, `tlift status`, the UI and the status bars now show the reason,
  also when WirePlumber is not running.
- `tlift status | head -1` no longer ends in a panic when the reader goes away first.
- A preset name of 64 characters outside the Latin alphabet could be too long for a file name.

### Changed

- **A new look for the UI.** Panels are surfaces instead of boxes, and the spectrum is coloured by
  frequency. Sliders are drawn more finely, so small changes show. The colours fade while
  power is off or A/B plays the original. The UI now paints its own background, so it looks
  the same in a light terminal (and is not see-through in a transparent one).
- **The Lite view is a visualizer**: the spectrum has the full width, with a frequency scale,
  over the effects. In both views, markers above the bars show the recent peaks.
- **The UI sets every value to 0.1**: the effects, the equalizer, Master Gain, Balance, Filter
  Q and Volume Leveling. Before, the steps were 1 (0.5 for the last two), and the equalizer
  and the gains were shown without decimals. The arrows and the wheel move by 0.1; `Shift`
  with the arrows, `PgUp`/`PgDn` and `Ctrl` with the wheel move by the old, coarse step.
- **Type an exact value** with `Enter`, or by clicking the number. Clicking the number used to
  set the slider to its maximum.
- **A click in the equalizer only selects the band**, so a stray one changes nothing. Dragging
  up or down moves that band's gain from where it was, by 0.1 a row, or by 1 with `Ctrl`;
  dragging sideways no longer changes the other bands.
- **Equalizer bars show small changes.** They end on an eighth of a row instead of a whole one:
  about 0.3 dB on an ordinary terminal, less on a taller one, instead of over 2 dB.
- **Equalizer labels stay put.** With many bands, half had no gain or frequency, and selecting
  one hid its neighbours' labels. They now take turns on two rows, so from about 100 columns
  every band has its own, and the selected band is written out next to the title. Frequencies
  are no longer cut short (12.5k was shown as 12k).
- Pressing a slider's knob takes hold of it without changing the value.

## 0.1.0-rc3 — 2026-12-25

### Changed

- **Tonelift is a WirePlumber smart filter instead of the default output.** Your device
  stays the system default, and WirePlumber puts Tonelift between the apps and it. Before,
  the system volume controlled Tonelift's own sink (kept at 100%), and the device's volume,
  left wherever it was, capped everything: with the device at 30%, a 100% system volume
  still sounded like 30%. Now the system volume works on the device as usual.
- **Power on and off** enable and disable the filter (WirePlumber's `filters` metadata);
  the default output is never changed. A crash can no longer leave Tonelift's sink as the
  default.
- **The output device is the system default device.** Choosing one in Tonelift (`o`,
  `tlift set --output`, `tlift start --output`) makes it the default, and choosing one in
  your desktop's sound settings moves Tonelift there too. The saved device is only used
  with `--no_route`.
- With `--no_route`, Tonelift is not a smart filter and plays to a chosen device, as before.

### Fixed

- Starting Tonelift hands the default back to the device if an older Tonelift left its sink
  as the remembered default, and removes `filters` metadata left by a crashed one.
- **WirePlumber restarting on its own.** Its `filters` metadata, which holds Tonelift's
  power, starts empty again, and the filter fell back to the power Tonelift was started
  with: with power off, apps could play through Tonelift again. Tonelift now notices and
  states its power again.
- `tools/release-checks/routing.sh` refuses to run while a Tonelift is running, as it was
  meant to (it looked for the wrong process name).
- The links to the documentation in the README and here work from the main branch.

### Tests

- PipeWire crashing and restarting, Tonelift crashing, and WirePlumber restarting are tested
  with the smart filter, each in a private audio stack.

### Known limitations

- While power is off, `tlift status` keeps showing the last device if the system default
  changes. It is right again once power is on.
- Unplugging and replugging devices has not been tested on real hardware since the change
  to a smart filter. See
  [docs/RELEASE.md](https://github.com/SukunDev/tonelift/blob/development/docs/RELEASE.md).

## 0.1.0-rc2 — 2026-12-23

### Changed

- The project is named **Tonelift**; the command is `tlift`. Crates are `tonelift-*`, the
  service is `tonelift.service`, and files live in `tonelift/` folders (config, state,
  runtime). Environment variables start with `TONELIFT_`. Settings and presets in the old
  `~/.config/fxr/` move to `~/.config/tonelift/` the first time Tonelift runs.

### Fixed

- **An output device going away.** When the device Tonelift plays to disappears (say,
  headphones are unplugged), Tonelift now follows WirePlumber's choice of replacement,
  which goes by port availability and priority. Before, Tonelift picked the first sink in
  the list and overrode WirePlumber; on the test laptop that was an HDMI output with
  nothing connected, so audio went silent until the headphones came back. Tonelift places
  the stream itself only if it stays unlinked for 1.5 s, and then also ranks by
  availability and priority.
- **Start-up waits for the output device.** It waits on PipeWire's device events, for up
  to 10 s, instead of playing to `auto_null`. `auto_null` is only a last resort, left as
  soon as a real device exists.
- **Device following** reacts to events instead of polling every 2 s.
- **The default output while power is off.** Moves Tonelift makes on its own no longer
  change it. A sink rebuild used to.

### Added

- **Audit log** (`~/.local/state/tonelift/audit.log`). Every state change is recorded with
  its old and new values and the sender's pid, executable and command line, taken from the
  kernel.
  - Moves made by WirePlumber are recorded as `session-manager`.
  - The daemon's start, and a stop caused by losing PipeWire, are recorded.
  - Slider drags are logged once they settle.
  - Refused changes are logged.
  - Entries are written off the main loop.

### Tests and release checks

- Routing was validated on a real default output (`tools/release-checks/routing.sh`).
- PipeWire restart, PipeWire crash and headphones unplugged were validated on real
  hardware: all PASS (see `docs/RELEASE.md` on the development branch).
- Tests no longer leave records in WirePlumber's state or entries in the user's audit log.

## 0.1.0-rc1 — 2026-12-23

First release candidate. Everything below is new.

### Engine

- Complete port of FxSound's audio engine: 5/10/15/20/31-band equalizer with master
  gain, balance, normalization and volume leveling; Clarity, Ambience, Surround, Bass
  Boost and Dynamic Boost.
- Bit-exact with FxSound's own C/C++ engine on 69 test scenarios (every sample rate
  from 16 to 192 kHz, mono to 7.1, every band count, custom frequencies, odd buffer
  sizes), built natively on Linux as the reference (`tools/fxsound-ref`).
- FxSound's 12 built-in presets; FxSound `.fac` preset files can be imported.

### Audio

- PipeWire virtual sink that becomes the default output while power is on, and hands
  the default back to the device when power is off or tlift stops.
- The sink follows the output device's layout: stereo, quad, 5.1 (rear or side), 7.1;
  or a forced layout. Switching to a device with another layout rebuilds the sink.
- Realtime output is sample-for-sample identical to offline rendering (`tlift render`).
- Follows devices: when the chosen output disappears, plays on another and returns
  when it comes back.

### Daemon and clients

- `tlift daemon` owns the audio; it keeps running without the UI. `tlift start`, `stop`,
  `restart`, `status`, `set`, `preset`.
- IPC: newline-delimited JSON over a Unix socket (`$XDG_RUNTIME_DIR/tonelift/daemon.sock`).
- Interactive terminal UI (keyboard and mouse) as a client; it starts the daemon when
  needed and reconnects by itself.
- Settings remembered in `~/.config/tonelift/settings.toml`; user presets as TOML files.
- `tlift status --follow`: pushed updates for status bars, with Waybar, Polybar, i3blocks,
  JSON and human formats and templates; `tlift set --toggle_power` / `--toggle_bypass`.

### Packaging

- `packaging/install.sh` / `uninstall.sh` (user or system-wide, `--destdir` for
  distribution packages), `packaging/dist.sh` for release archives, a systemd user unit
  (installed, never enabled without being asked).

### Release hardening (since the feature work)

- The daemon now notices PipeWire going away (session end, PipeWire restart) and stops
  with an error instead of keeping its socket without audio; the systemd unit is tied to
  `pipewire.service` and retries while PipeWire comes up.
- A second daemon is refused even when it uses another socket (it would have created a
  second `tonelift_sink`): the daemon checks PipeWire before creating its sink.
- Two clients starting the daemon at the same moment no longer report an error; the one
  that loses the race reports the running daemon.
- After a crash with power on, the session manager could route audio through Tonelift again
  when it restarted with power off; Tonelift now hands the default back in that case.
- The socket folder must be yours and not writable by others (Tonelift refuses a hijackable
  folder in `/tmp`); folders Tonelift makes are `0700`, and existing folders are never
  `chmod`ed. The daemon checks each client's uid.
- Status bars: names are escaped for Waybar (Pango) and Polybar (where a preset name
  could otherwise form a click action that runs a shell command); placeholders are filled
  in one pass; control characters cannot split a line.
- Data safety: saving a preset over another of your presets asks first (`--force` in the
  CLI); a broken settings file is set aside without overwriting an earlier one, and never
  overwritten if it cannot be moved; file permissions you set are kept; the installer
  and uninstaller only delete files inside the installation, whatever the manifest says;
  `uninstall.sh --purge` without a terminal keeps everything.
- systemd unit: `PartOf=pipewire.service`, start limits, `NoNewPrivileges=yes`,
  `UMask=0077`, `RestartPreventExitStatus=73` (another daemon already runs).
- The daemon log rotates at 1 MB.

### Known limitations

See [docs/RELEASE.md](https://github.com/SukunDev/tonelift/blob/development/docs/RELEASE.md#known-risks-and-untested-areas).
