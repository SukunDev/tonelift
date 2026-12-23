# Changelog

All notable changes to Tonelift. Versions follow [Semantic Versioning](https://semver.org/).

## Unreleased

### Changed

- The project is named **Tonelift**; the command is `tlift`. Crates are `tonelift-*`, the
  service is `tonelift.service`, and files live in `tonelift/` folders (config, state,
  runtime). Environment variables start with `TONELIFT_`. Settings and presets in the old
  `~/.config/fxr/` move to `~/.config/tonelift/` the first time Tonelift runs.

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

### After rc1

- Routing validated on a real default output (`tools/release-checks/routing.sh`).
- Start-up waits for the output device on PipeWire's device events (up to 10 s) instead
  of falling back to `auto_null`; `auto_null` is only a last resort and left as soon as a
  real device exists; device following reacts to events instead of polling every 2 s.
  Moves Tonelift makes on its own no longer change the default output while power is off (a
  sink rebuild used to).
- Audit log (`~/.local/state/tonelift/audit.log`): every state change with old and new values
  and the sender's pid, executable and command line from the kernel; slider drags logged
  once settled; refused changes logged; written off the main loop.
- Tests no longer leave records in WirePlumber's state: null sinks have fixed names and
  `state.restore-props=false` (earlier runs added four records per run to
  `~/.local/state/wireplumber/stream-properties`).

### Known limitations

See [docs/RELEASE.md](docs/RELEASE.md#known-risks-and-untested-areas).
