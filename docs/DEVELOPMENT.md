# Developing Tonelift

How Tonelift is built and tested. To build it you need Rust, `clang` and the PipeWire headers; see
[INSTALL.md](INSTALL.md). `cargo run --release` builds and opens the UI.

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
| Release candidates: hardening, release checks ([CHANGELOG](../CHANGELOG.md)) | done |
| Smart filter: the device stays the default output (0.1.0-rc3) | done |

The download commands in `README.md` and `site/index.html` name the version: update both with each
release.

## Code layout

```
crates/tonelift-dsp   engine: pure DSP, no I/O, allocation-free per buffer; .fac preset reader
tools/fxsound-ref  builds FxSound's own C/C++ engine on Linux, as the test reference
crates/tonelift-audio PipeWire backend: virtual sink -> engine -> output device
crates/tonelift-daemon the daemon: owns the audio, serves clients over a Unix socket; settings
                  and presets on disk; the client library the TUI and CLI use
crates/tonelift-cli   `tlift` binary: TUI (default), daemon control, `render`, `devices`
packaging/       install.sh, uninstall.sh, dist.sh (release archive; --portable for releases), systemd unit
docs/            USAGE, INSTALL, STATUS-BAR, TROUBLESHOOTING, DEVELOPMENT, RELEASE (development branch only)
tools/release-checks  realtime-vs-offline and systemd checks run before a release
presets/         FxSound's 12 built-in presets
site/            the website, published by .github/workflows/pages.yml
assets/          screenshots used in the README and on the website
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

## How the pieces talk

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

## Testing without touching your speakers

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
