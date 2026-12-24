# Troubleshooting Tonelift

First look: `tlift status` says what the daemon is doing. Its log is
`~/.local/state/tonelift/daemon.log` when started with `tlift start` or the UI, and
`journalctl --user -u tonelift` when it runs as the systemd service.

## No sound, or sound without effects

- **Is power on?** Apps should play to "Tonelift Audio Enhancer" (`pavucontrol`, Playback).
  If not, turn power on (`space` in the UI, or `tlift set --power 1`). Your device stays the
  default output either way: Tonelift is a WirePlumber smart filter in front of it.
- **Does `tlift status` show an error about WirePlumber?** Tonelift needs WirePlumber 0.5 or newer
  (`wireplumber --version`). With an older one, or without WirePlumber, apps play straight to
  the device, without effects. If it says WirePlumber is not running:
  `systemctl --user status wireplumber`.
- **Is the right device chosen?** Tonelift plays to the system default device. `tlift status`
  shows it. Change it with `o` in the UI, `tlift set --output "headphones"`, or your desktop's
  sound settings: all of them set the system default, and Tonelift follows.
- **A/B bypass on?** The UI shows A/B highlighted; `tlift set --bypass 0`.
- **An app that picks its own device** (some browsers, games, DAWs) plays past Tonelift.
  Choose "Tonelift Audio Enhancer" as its output device.
- **Too quiet or too loud when Tonelift turns on:** the system volume works on your device as
  usual. Tonelift's own sink and stream are set to 100% at start; if something else changed
  them later, `pavucontrol` shows both ("Tonelift Audio Enhancer" under Output Devices,
  "Tonelift" under Playback).

## The default output is "Tonelift Audio Enhancer"

Tonelift 0.1.0-rc2 and older made their sink the default output. If one of them was killed,
the system may still remember it. Starting a newer Tonelift hands the default back to your
device; so does `pactl set-default-sink <your device>` (`tlift devices` lists them).

## "the Tonelift daemon is not running"

Start it: `tlift start` (or `systemctl --user start tonelift` if you use the service). If it
does not start, run it in the foreground to see why: `tlift daemon`.

Common reasons:

- `cannot run pactl`: install pipewire-pulse.
- `no output device named ...`: the device saved in `~/.config/tonelift/settings.toml` or
  passed with `--output` is gone. Tonelift falls back to another device by itself unless you
  name one on the command line; `tlift devices` lists what exists.
- `a Tonelift daemon is already running`: there is one. `tlift status` shows its pid. With the
  service, `systemctl --user status tonelift` may show exit status 73: the service found a daemon
  started by hand; `tlift stop`, then `systemctl --user start tonelift`. systemd does not retry
  on this status.
- `another Tonelift is already running on this PipeWire`: a daemon is running that your shell
  cannot reach, usually because one of them was started without `XDG_RUNTIME_DIR` (so it
  uses `/tmp/tonelift-<uid>/`). Find it with `pgrep -a tlift` and stop it (`kill <pid>` stops it
  cleanly).
- `others can write to ...` or `belongs to uid ...`: the socket folder is not private.
  Tonelift refuses to use it, because someone else could replace the socket. Remove the folder
  (it holds nothing else) or point `TONELIFT_SOCKET` at a folder only you can write to.

## Who changed something?

Every change to Tonelift's state is in the audit log, `~/.local/state/tonelift/audit.log`, one JSON
object per line: when, what (power, bypass, output, channels, the sound, presets,
stopping the daemon), the old and new values, and who asked:

```sh
tail -n 20 ~/.local/state/tonelift/audit.log | jq -c '{ts, change, old, new, by: .client.source, pid: .client.pid, cmd: .client.cmd}'
```

`source` is `tui` (Tonelift's UI), `cli` (an `tlift` command), `ipc` (any other program on the
socket, a status bar script for instance) or `daemon` (Tonelift itself, e.g. following a device
that was unplugged). The pid, program and command line come from the kernel when the client
connects, so a program cannot pass itself off as another. A refused change is logged with
its `error`. Moving a slider is logged once it has stood still for a second, from where it
started to where it ended; a slider moved and put back is not logged. The same lines, in
words, are in the daemon's own log. The audit log is private (`0600`) and rotates at 1 MB;
`TONELIFT_AUDIT_LOG` puts it elsewhere.

## No sound for a moment after logging in

At login the sound card's devices can appear a moment after tlift starts. Tonelift waits up to 10
seconds for the device it should play to, reacting as soon as PipeWire reports it (the
daemon log says "waiting up to 10s for ..." and "... appeared after 1.2s"). If it does not
appear in time, Tonelift plays on another device, never on PipeWire's placeholder `auto_null`
while a real device exists. Once Tonelift runs, it plays to whatever the session manager makes
the default device.

## Tonelift stopped by itself

If PipeWire stops or restarts (or your session ends), Tonelift's audio pipeline is gone and the
daemon exits with "the audio pipeline was lost". The service is restarted by systemd once
PipeWire is back (it is also tied to `pipewire.service`). A daemon started by hand is not:
start it again with `tlift start` or `S` in the UI.

## Audio went through Tonelift although power was off

Power off disables Tonelift's smart filter (WirePlumber's `filters` metadata,
`pw-metadata -n filters`), and WirePlumber moves the apps to the device. If an app stays on
Tonelift, `tlift set --power 0` again or move the app in `pavucontrol`, and please report it.

## The UI says "not connected to the Tonelift daemon"

The daemon stopped or is restarting. The UI reconnects on its own as soon as it is back;
press `S` to start it from the UI.

## The status bar shows "Tonelift stopped"

Same as above: nothing is listening on the socket. The bar updates by itself when Tonelift
starts. If it never does, check that the bar runs Tonelift with the same environment as your
terminal: the socket is in `$XDG_RUNTIME_DIR/tonelift/`, and a bar started without
`XDG_RUNTIME_DIR` looks in `/tmp/tonelift-<uid>/` instead.

## "socket path ... allow at most 107"

Unix sockets have a short path limit. Set `TONELIFT_SOCKET` to a shorter path, the same for
every Tonelift command.

## Settings were reset

Tonelift could not read `~/.config/tonelift/settings.toml` (edited by hand, disk trouble) and set it
aside as `settings.toml.bad`. The log says why. Fix the file and move it back, or keep the
defaults. A preset file Tonelift cannot read is skipped; `tlift preset list` names it.

## Crackles or dropouts

`tlift status` shows underruns and overruns. They usually mean the system was briefly too
busy (Tonelift asks PipeWire for 512-frame buffers, about 10.7 ms). If the counters keep
climbing on an idle system, please report it with the details below.

## 5.1 or 7.1 content plays as stereo

Tonelift's sink takes the output device's layout. If the device says stereo (`tlift devices`,
`pactl list sinks`), so does Tonelift. Pick a surround profile for the card in pavucontrol, or
force a layout with `tlift set --channels 6` (PipeWire then downmixes to the device).

## Upgrading did not change anything

A running daemon keeps its old version: `tlift restart` (or
`systemctl --user restart tonelift`). `tlift --version` shows the installed one.

## Reporting a problem

Include `tlift --version`, `tlift status --format json`, `pactl info | head -5`, and the log.
