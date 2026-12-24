# Tonelift

> The command is `tlift`. **0.1.0-rc4 is a release candidate:** see
> [docs/RELEASE.md](https://github.com/SukunDev/tonelift/blob/development/docs/RELEASE.md) for what was verified and what was not yet.

An audio enhancer for Linux, ported to Rust from [FxSound](https://github.com/fxsound2/fxsound-app).
The goal is a PipeWire daemon with an interactive terminal UI (mouse and keyboard). This is
an independent port and is not affiliated with or endorsed by FxSound LLC.

## Preview

![Tonelift's terminal UI in the Pro view: effects, live spectrum, 10-band equalizer and advanced controls](assets/screenshots/tlift-pro.png)

The Pro view, above, shows the effects, the spectrum of what Tonelift plays, the
equalizer and the advanced controls. On a short terminal, or with `v`, the Lite view shows
the spectrum across the full width, over the effects:

![Tonelift's terminal UI in the Lite view](assets/screenshots/tlift-lite.png)

Everything can be clicked, dragged and scrolled, or driven from the keyboard. The
screenshots are of `tlift` running for real (the Music preset, a test tune playing), rendered
from the terminal.

## Status

| Milestone | State |
|---|---|
| Engine: complete port of FxSound's DSP, bit-exact against FxSound's own engine | done |
| Prototype: PipeWire virtual sink, interactive TUI, built-in presets, spectrum, device switching | done |
| Multichannel sink: stereo, quad, 5.1, 7.1, following the output device | done |
| Daemon: audio keeps running without the UI; IPC over a Unix socket; start/stop/status/restart | done |
| Settings remembered between runs; user presets (TOML); import of FxSound .fac presets | done |
| Status bars: `tlift status --follow` pushed over the socket (Waybar, Polybar, i3blocks, JSON) | done |
| Packaging: release archive, install/upgrade/uninstall scripts, systemd user service | done |
| Release candidates: hardening, release checks ([CHANGELOG](CHANGELOG.md)) | done |
| Smart filter: the device stays the default output (0.1.0-rc3) | done |

## Layout

```
crates/tonelift-dsp   engine: pure DSP, no I/O, allocation-free per buffer; .fac preset reader
tools/fxsound-ref  builds FxSound's own C/C++ engine on Linux, as the test reference
crates/tonelift-audio PipeWire backend: virtual sink -> engine -> output device
crates/tonelift-daemon the daemon: owns the audio, serves clients over a Unix socket; settings
                  and presets on disk; the client library the TUI and CLI use
crates/tonelift-cli   `tlift` binary: TUI (default), daemon control, `render`, `devices`
packaging/       install.sh, uninstall.sh, dist.sh (release archive; --portable for releases), systemd unit
docs/            INSTALL, STATUS-BAR, TROUBLESHOOTING, RELEASE
tools/release-checks  realtime-vs-offline and systemd checks run before a release
presets/         FxSound's 12 built-in presets
assets/          screenshots used in this README
```

## The engine

`tonelift-dsp` ports FxSound's engine (`dsp/` in the FxSound repository), starting from the
JavaScript port in `web/dsp-tutorial/js/dsp/` and completed from the C sources:

```
EQ stage: 5/10/15/20/31 bands -> master gain x balance -> normalization -> volume leveling
Effects:  clarity -> ambience -> surround -> bass boost -> dynamic boost (always on)
```

Covered, as the engine does it:

- **Channels:** mono, stereo, quad, 5.1 and 7.1. The EQ stage runs on every channel (the
  LFE only gets the two lowest bands); the effects chain runs per channel group (front,
  centre, LFE, rear, side), each with the effects FxSound enables for it, and a group
  that is entirely silent is skipped.
- **Sample rates:** 16 to 192 kHz. Above 48 kHz the effects run at half or a quarter of
  the rate, as FxSound does. Other rates, and other channel counts, pass through.
- **Buffers:** any size; above 16384 frames they are processed in 16384-frame pieces.
- **EQ details:** FxSound's band layouts and Q, custom band frequencies (10..21000 Hz),
  band-count changes that carry the curve over, Filter Q resetting band frequencies, and
  presets applied onto a different band count.

The binaural headphone mode in the engine is not ported: the FxSound app has no control
for it. The engine's own spectrum analyzer is not ported either; the UI has its own.

### Golden tests

`cargo test` runs 69 scenarios (FxSound's own list, every sample rate, every channel
layout, every band count, custom frequencies, odd buffer sizes) through the Rust engine
and compares SHA-256 hashes of the output with what **FxSound's own C/C++ engine** produces.
Every scenario matches bit for bit.

The reference is FxSound's engine compiled natively on Linux with a small Win32 shim
(`tools/fxsound-ref`). It reproduces FxSound's own published golden outputs exactly. To
regenerate the reference (needs clang and 32-bit glibc/libstdc++):

```sh
git clone https://github.com/fxsound2/fxsound-app /tmp/fxsound-app
tools/fxsound-ref/build.sh /tmp/fxsound-app
cargo run --release -p tonelift-dsp --example golden
```

## Install

```sh
packaging/install.sh             # builds and installs into ~/.local; no root, nothing enabled
```

[docs/INSTALL.md](https://github.com/SukunDev/tonelift/blob/development/docs/INSTALL.md) covers release archives, system-wide installs,
upgrading, the systemd service and uninstalling; your settings and presets are never
touched by any of them. [docs/TROUBLESHOOTING.md](https://github.com/SukunDev/tonelift/blob/development/docs/TROUBLESHOOTING.md) helps when
something does not work.

## Try it

Requirements: PipeWire with pipewire-pulse (`pactl`), WirePlumber 0.5 or newer (Debian 13,
Fedora 43 and Ubuntu 26.04 have it; Ubuntu 24.04 has 0.4, which is too old), and `clang` to build.

```sh
cargo run --release
```

The UI opens, starts Tonelift's daemon, and Tonelift steps into the system's audio path, so
everything you play goes through it. Your output device stays the system default (Tonelift is a
WirePlumber smart filter in front of it), so your volume keys and sliders keep working as
usual. The audio runs in the daemon, not in the UI:
closing the UI (`q`) leaves Tonelift running, and opening it again reconnects. `Q` stops Tonelift
and hands audio back to your device. If the daemon is stopped or restarted while the UI
is open, the UI says so and reconnects by itself.

```sh
tlift start                       # run Tonelift in the background (no UI)
tlift status                      # what it is doing; exit status 3 when it is not running
tlift status --json               # everything, as JSON
tlift status --follow             # a line per change; --format waybar|polybar|i3blocks|json
tlift stop                        # stop it: audio goes straight to the device again
tlift restart                     # stop and start, keeping everything
tlift set --preset Music --set_effect bass:7 --master_gain -2
tlift set --output "hdmi 1"       # sink name, or part of the device description
tlift set --channels 6            # force 5.1; --channels auto follows the device again
tlift set --bypass 1              # A/B: hear the original
tlift set --power 0               # route audio around Tonelift (it keeps running)
```

To start Tonelift with your session, enable the user service that `install.sh` puts in place:
`systemctl --user enable --now tonelift`. `tlift daemon` runs the daemon in the foreground.

### Status bars

`tlift status --follow` prints a line now and another whenever power, A/B, the preset, the
device, the layout or the daemon itself changes, whoever changed it. The daemon pushes the
changes over its socket (`{"cmd":"subscribe"}`), so nothing polls, and while Tonelift is
stopped the command waits for it to come back. Formats: `human`, `json`, `waybar`,
`polybar`, `i3blocks`; `--template` sets the text. Bar configs are in
[docs/STATUS-BAR.md](https://github.com/SukunDev/tonelift/blob/development/docs/STATUS-BAR.md); `tlift set --toggle_power` and
`--toggle_bypass` suit click actions.

### Settings and presets

Tonelift remembers its state between runs in `~/.config/tonelift/settings.toml`: the effects and
EQ, the preset, power, the output device you chose and a forced channel count. Changes
are written half a second after the last one, and on exit. If the chosen device is
missing (headphones unplugged), Tonelift plays on another and goes back when it returns.

Your own presets are TOML files in `~/.config/tonelift/presets/`. Like FxSound's presets they
hold the effects and the equalizer; loading one keeps master gain, balance and volume
leveling.

```sh
tlift preset list                 # * marks the current one
tlift preset save "Late Night"    # or press s in the UI
tlift preset load "late night"
tlift preset delete "Late Night"
tlift preset import MyPreset.fac  # an FxSound preset file
```

### How the pieces talk

The daemon listens on `$XDG_RUNTIME_DIR/tonelift/daemon.sock` (owner-only). The protocol is one
line of JSON per request and per answer, so it is easy to script:

```sh
echo '{"cmd":"status"}' | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/tonelift/daemon.sock
echo '{"cmd":"power","on":false}' | socat - UNIX-CONNECT:$XDG_RUNTIME_DIR/tonelift/daemon.sock
```

The requests are listed in `crates/tonelift-daemon/src/protocol.rs`. Only one daemon runs per
socket (a lock file guarantees it, and a socket left by a crash is replaced). On
`tlift stop`, SIGTERM or SIGINT it closes every connection, saves, takes Tonelift out of the
audio path, removes the sink and only then the socket.

Tonelift's sink takes the output device's channel layout: stereo, quad, 5.1 or 7.1 (`--channels`
forces one). Its channel positions copy the device's (5.1 devices name the surround pair
either rear or side), so PipeWire passes the channels straight through. Switching to a
device with a different layout rebuilds the sink. The sink and Tonelift's output stream start
at 100% volume, so turning Tonelift on does not change how loud things are.

| Mouse | Keys |
|---|---|
| Click or drag a slider | `↑↓` move, `←→` adjust by 0.1, `0` reset |
| Scroll over any control: 0.1 a notch, with `Ctrl` a coarse step | `Shift` with the arrows, or `PgUp` `PgDn`: a coarse step (1, or 0.5 for Filter Q and Volume Leveling) |
| Click a number to type an exact value | `Enter` types an exact value, such as `-3.7` |
| Click an equalizer band to select it; drag up or down to change its gain by 0.1 a row, with `Ctrl` by 1 | `Tab` to the EQ, then `←→` band, `↑↓` gain by 0.1 |
| | `[` `]` preset, `r` revert to preset |
| Click ● ON, ‹ ›, Lite/Pro, A/B | `space` power, `o` output, `b` A/B, `v` view |
| | `s` save as preset, `q` close (Tonelift keeps running), `Q` stop Tonelift |
| Click ‹ › next to "10 bands" | `e` / `E` more / fewer EQ bands |

Other commands:

```sh
tlift devices                                   # list output devices
tlift run --preset Music                        # without the daemon, prints status each second
tlift render in.wav out.wav --set_effect="bass:6,clarity:4"
tlift render movie51.wav out.wav --num_bands=31 --set_band_gain="0:6,30:-3"
```

The control flags (`--set_effect`, `--set_band_gain`, `--master_gain`, ...) follow
FxSound's command-line options.

### Testing without touching your speakers

```sh
pactl load-module module-null-sink sink_name=tonelift_test       # a silent device
export TONELIFT_INSTANCE=dev TONELIFT_SOCKET=/tmp/tonelift-dev.sock TONELIFT_CONFIG_DIR=/tmp/tonelift-dev
tlift start --output tonelift_test --no_route                       # a separate Tonelift: tonelift_sink_dev
pw-play --target tonelift_sink_dev some.wav                       # play into it directly
parecord -d tonelift_test.monitor out.wav                         # record what it produced
```

`TONELIFT_INSTANCE` gives the sink and stream their own names, so a test Tonelift never meets the
one you listen through. `cargo test` does the same: `crates/tonelift-daemon/tests` covers the
protocol and the daemon's lifecycle with a stand-in for the audio, and
`crates/tonelift-cli/tests/lifecycle.rs` runs the real daemon on PipeWire with null sinks
(start, status, set, restart, stop, SIGTERM, every layout, leaks). It is skipped without
PipeWire.

`tools/ci/check.sh` runs clippy and every test in a Debian 13 container with its own PipeWire
(needs Docker), which is also what GitHub does on every push.

## License

AGPL-3.0-or-later, the same as FxSound. The DSP code is a derivative of FxSound's engine,
Copyright (C) FxSound LLC.
