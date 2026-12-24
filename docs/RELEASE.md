# Releases

## 0.1.0-rc4

A **release candidate**. Since rc3: the redesigned UI, and fixes for what a review before 1.0
found. The routing itself is the one of rc3. Changes: [CHANGELOG.md](../CHANGELOG.md).

### What was verified

On 2026-12-25, on CachyOS (PipeWire 1.6.12, WirePlumber 0.5.21) and in containers.

| Area | How | Result |
|---|---|---|
| Whole test suite and clippy | on CachyOS | pass, no warnings |
| Whole test suite on Debian 13 | container, umask 002; includes the smart filter tests in their private stack; the tests that need a session's PipeWire skip themselves | pass |
| Realtime = offline | `tools/release-checks/realtime.sh` | stereo, 5.1, 7.1: 100% identical |
| systemd behaviour | `tools/release-checks/systemd.sh` | ALL PASS |
| Routing on a real device | `tools/release-checks/routing.sh` with the portable binary, on a Bluetooth headset | ALL PASS; the default output never changed, no metadata left |
| The release archive on Debian 13, Fedora 43 and Ubuntu 26.04 | containers with null sinks: `install.sh`, start, an app playing, power off, stop | the app goes through Tonelift with power on, straight to the device with power off |
| The release binary on Ubuntu 24.04 (WirePlumber 0.4) | same | starts, and says that effects are not applied and why |

### Not tested

- The other distributions with real devices and a desktop session: containers only.
- Everything listed under rc3 as not tested still is.
- 12 underruns were counted in 7 minutes on a Bluetooth headset while the machine was compiling
  and running tests. None on null sinks, also under load. The cause is unknown.

## 0.1.0-rc3

A **release candidate**. Since rc2, Tonelift is a WirePlumber smart filter instead of the
default output, so its routing was validated again. Everything below the rc3 section was
measured with the **old routing** (rc1 and rc2, where Tonelift's sink was the default) and
is kept as a record: what it says about the DSP, the daemon and the installer still holds,
what it says about the default output does not. Changes: [CHANGELOG.md](../CHANGELOG.md).

### What was verified

On 2026-12-25, code of commit `676b928` (later commits before the tag change only the
version and the documentation), on CachyOS, kernel 7.3.9, PipeWire 1.6.12, WirePlumber
0.5.21, systemd 262.

| Area | How | Result |
|---|---|---|
| Whole test suite and clippy | `cargo test --release`, `cargo clippy --all-targets`; includes the 69 golden scenarios | pass, no warnings |
| Realtime = offline | `tools/release-checks/realtime.sh` | stereo, 5.1, 7.1: 100% identical |
| systemd behaviour | `tools/release-checks/systemd.sh` | ALL PASS |
| Routing on a real device | `tools/release-checks/routing.sh` on a Bluetooth headset (A2DP, SBC), during a voice call: power on, off and on, stop, SIGKILL with power on, starting again with power off and on, `tlift restart` | ALL PASS; the default output never changed, no metadata left |
| PipeWire crashing (`SIGKILL`) and restarting (`SIGTERM`) | `crates/tonelift-cli/tests/smart_filter.rs`, private stack | the daemon stops with an error; started again, it is back in the path, with one sink and one metadata entry |
| Tonelift crashing | same | apps go straight to the device; the next start keeps the saved power, on or off |
| WirePlumber restarting alone, after power was changed | same | **found a bug, fixed**: see below |
| Changing the output, a device going away, a 5.1 device | same, with null sinks | pass |

The smart filter tests ran 39 times in a row without a failure (6 tests each time).

**The bug.** WirePlumber keeps the filter's power in its `filters` metadata, which is empty
after WirePlumber restarts. Tonelift's sink survives that, and WirePlumber then uses the
power the sink was created with. Observed: power turned off, WirePlumber restarted, and the
app played through Tonelift again while `tlift status` said power off. The daemon now checks
the metadata on device events and states its power again. For a moment after such a restart
the app may still take the wrong path.

**Reading the metadata.** On a busy system `pw-metadata` sometimes printed nothing (8 of 2400
reads, never twice in a row), so Tonelift only believes an empty answer the second time.
Of 1200 writes, none was lost.

### Observed in everyday use, not tested

The audit log of 23 and 24 December, on a desktop with the smart filter, has 13 output
changes between USB, S/PDIF, HDMI and Bluetooth devices, all chosen by hand in the UI, and
one session of 3 h 43 min. No errors were logged. Nobody measured the audio.

### Not tested with the smart filter

- **Unplugging and replugging real devices** (headphones, USB, Bluetooth dropping out).
  Passed with the old routing, and with null sinks in the private stack.
- PipeWire or WirePlumber restarting on a real session, and whether apps reconnect.
- The installed service across a reboot.
- Real 5.1 or 7.1 hardware, long runs (days), distributions other than CachyOS.
- Several devices changing at once, and lingering users.

### Known limitations

- While power is off, `tlift status` keeps showing the last device if the system default
  changes; it is right again once power is on.
- A daemon started by hand does not come back after PipeWire restarts; the service does.

## 0.1.0-rc1 (old routing)

A **release candidate**: feature-complete for 0.1.0 and hardened, but tested on one
machine. It is for people willing to try it and report problems, not yet a release to
rely on. What was verified, and how, is listed below, and so is everything that was not.
Changes: [CHANGELOG.md](../CHANGELOG.md).

### What was verified, and how

| Area | How | Result |
|---|---|---|
| DSP is bit-exact with FxSound | 69 golden scenarios against FxSound's own C/C++ engine built on Linux (`cargo test`) | all identical |
| Realtime = offline | `tools/release-checks/realtime.sh`: tones through a separate daemon into a null sink, recorded, compared per sample with `tlift render` | stereo, 5.1, 7.1: 100% identical |
| Daemon protocol and lifecycle | in-process server with a stand-in for audio (`crates/tonelift-daemon/tests`): requests, refusals, persistence, shutdown order, single instance, stale sockets, thread and descriptor leaks, subscriptions, lost pipeline, socket permissions | pass |
| Routing on the real default output | `tools/release-checks/routing.sh` on the default device (Headphones), with a −80 dBFS tone as the app stream: power on, power off, on again, `tlift stop`, SIGKILL with power on, next start with power off and with power on, `tlift restart`; default and WirePlumber's remembered default recorded at every step; audio measured on the device's monitor | all pass; no orphan sink; PipeWire, WirePlumber and pipewire-pulse never restarted; WirePlumber's saved defaults byte-identical afterwards |
| The installed service, a reboot and login | `tonelift.service` enabled from `install.sh` on the test machine: enable/start, power off/on, `tlift restart` and `tlift start` through systemd, a manual second daemon refused (73), `tlift stop` not restarted; then a reboot: the service started by itself at login with one daemon and one sink, routed as saved, audio reached the device; on shutdown it stopped (SIGTERM path) before pipewire-pulse, WirePlumber and PipeWire; afterwards the service was disabled and WirePlumber's saved defaults were byte-identical to before | pass (findings below) |
| Real daemon on PipeWire | `crates/tonelift-cli/tests/lifecycle.rs` with null sinks: start, status, set, restart, stop, SIGTERM, SIGKILL recovery, two simultaneous starts, a second daemon on another socket, every layout, 100 clients without leaks, `--follow` | pass |
| PipeWire going away | `crates/tonelift-audio/tests/pipewire_loss.rs`: a private PipeWire (no session manager, no devices) is killed under a running pipeline | detected; daemon stops |
| systemd behaviour | `tools/release-checks/systemd.sh`: transient units with the service's settings: crash restart (one sink after), exit 73 without a restart loop, `tlift stop` not restarted, `systemctl stop` clean, `UMask` | pass |
| Installer | `crates/tonelift-cli/tests/packaging.rs` in a temporary home with a recording `systemctl`: install, upgrade, uninstall, purge, staged install, tampered manifest, non-interactive purge, bad options | pass; no enable/start/reload calls |
| Status bars | i3blocks built and run headless with the real `tlift`; Polybar's own tag parser compiled and fed Tonelift's output; Waybar's custom module read in source and names run through Pango | compatible after the escaping fixes in this release |
| TUI | snapshot and interaction tests; the real binary driven in a pseudo-terminal (start, save preset, close/reopen, daemon stopped and restarted, CLI change shown, `Q`) | pass |

Every test above was also checked against a deliberately broken build (a leak, a missing
listener, a removed guard) to make sure it fails when it should.

### Known risks and untested areas

As of rc1; the rc3 list is above. These had **not** been exercised.

**Routing, what is still open.** Power on/off, stop, crash and restart were validated on
one device (see above). Not yet: switching the output device while routed (the sink is
rebuilt when the layout differs), several devices, and apps that pick their own device.

**After a crash with power on** (no longer applies since rc3), WirePlumber still remembered
Tonelift's sink as the chosen default until the next start. Tonelift is not the default any more.

**Level through Tonelift.** With every effect at 0 and a flat EQ, audio through Tonelift measured
0.3 dB lower than direct. That is the engine (bit-exact with FxSound), not routing.

**Logging out does not always stop Tonelift (observed).** On the test machine a logout left
the session "abandoned": a leftover desktop process (`udevadm monitor`, from a brightness
widget) kept it open, and Arch's default `KillUserProcesses=no` lets that happen. The
systemd user manager, PipeWire and `tonelift.service` then simply keep running into the next
login. Nothing broke, but on such systems a logout is not a restart of Tonelift. Only a reboot
exercised the start at login.

**Fixed after rc1: `auto_null` for 2 seconds after login (was observed).** The service had
started before the sound card's devices existed and played to PipeWire's placeholder until
a 2-second check moved it. The daemon now waits up to 10 seconds for its device, on
PipeWire's device events (`pactl subscribe`), treats `auto_null` as a last resort it leaves
as soon as a real device exists, and follows devices on events instead of a 2-second poll.
Tested on PipeWire with null sinks (a late device, a device that never comes, one unplugged
and plugged back: moves within 60-320 ms), and across a real reboot with the service
enabled (binary built from e9ab102, SHA-256 f4d8eb6c…f164): the service started before the
headphones existed, waited, and started on them 0.6 s later, without auto_null; one daemon,
one sink, no restarts or errors; audio from an app reached the headphones through Tonelift; the
shutdown before the reboot was clean and is in the audit log. Afterwards WirePlumber's
state and Tonelift's settings were byte-identical to before.

**Fixed after rc1: unattributed changes (was observed).** State changes are now in an audit
log with the sender's pid, uid, executable and command line taken from the kernel
(`SO_PEERCRED` and `/proc` when it connects), written by a separate thread so a slow disk
never holds the daemon up. Limits: several connections from one process look the same; a
client process can rewrite its own command line (not its pid or executable); a client that
exits right after connecting may leave the executable empty.

**Tonelift's own stream when its device disappears** (settled since): WirePlumber places it on
the default device, and Tonelift follows.

**Logout, still as observed.** A logout that leaves a leftover process behind does not stop
the user's services, Tonelift included (see above). Documented, not changed: it is how the
system manages sessions, not something Tonelift controls.

**The systemd unit, still untested parts.** `PartOf=pipewire.service` (a PipeWire
restart under the running service) and the start limits (PipeWire failing at login) were
not exercised; lingering users were not tried.

**PipeWire restarts with a session manager.** Only a bare private PipeWire was killed.
How WirePlumber re-links and re-selects the default when PipeWire restarts under a
running Tonelift service was not observed.

**Hardware.** Tested with null sinks and one laptop's stereo devices. Not tested: real
5.1/7.1 hardware or HDMI receivers, Bluetooth (codec and profile switches change the
device), USB devices plugged in and out (the device-following logic is unit-tested only),
devices running at 44.1 kHz (Tonelift's streams run at 48 kHz; PipeWire converts).

**Bars on screen.** Waybar and Polybar were not run; how Polybar's fonts draw the
invisible U+2060 used for escaping, and what Waybar shows when markup fails, are unknown.

**Security edges.** Refusing a client of another user, and a socket folder owned by
another user, need a second account or root and were not tested; refusing a symlinked or
world-writable folder was.

**Installs elsewhere.** Only Arch-based CachyOS with PipeWire 1.x. A system-wide install
was only tested staged (`--destdir`); uninstalling as root was not tested. Not built for
anything but x86_64. Parsing of `pactl` and `pw-metadata` output assumes current formats.

**Time.** No soak test: memory, CPU and glitches over hours or days are unmeasured.

**Downgrades.** Going back to an older Tonelift drops settings it does not know about.

### Release checklist

Run from a clean checkout of the commit to tag:

1. `cargo clippy --all-targets` is clean and `cargo test --release` passes (it includes
   the golden tests; the PipeWire tests skip themselves without PipeWire).
2. `cargo build --release && tools/release-checks/realtime.sh` prints `ALL PASS`.
   With the user's agreement (it routes system audio through Tonelift for about a minute):
   `tools/release-checks/routing.sh` prints `ALL PASS`.
3. `tools/release-checks/systemd.sh` prints `ALL PASS` (needs a systemd user session).
4. The version in `Cargo.toml`, `CHANGELOG.md` and this file agree.
5. `git tag -a v<version> -m "Tonelift <version>"`.
6. `packaging/dist.sh --portable` (needs Docker) writes `target/dist/tonelift-<version>-<arch>-linux.tar.gz` and its
   `.sha256`. Unpack it somewhere and run its `install.sh --prefix <tmp>`, then
   `<tmp>/bin/tlift --version`.
7. Publish the archive, the checksum, and the release notes above.

## Reliability validation after rc1 (old routing): PipeWire restart, device loss, WirePlumber

Done on 2026-12-23. **Result: 2 PASS, 1 FAIL at `e9ab102`. The FAIL (F1) was fixed in
`7a04854` and passed a re-test on the real device (below).** Tonelift is not production-ready.

### What was tested

| | |
|---|---|
| Code | commit `e9ab102` (no implementation changes since; later commits are tests and docs) |
| Binary | `~/.local/bin/tlift`, SHA-256 `f4d8eb6cff2e7061fa0fdc0e2cd35060cfed14841fca612ddab88ed016eef164`, built from a clean worktree of `e9ab102` (a build of HEAD gives the same hash) |
| System | CachyOS, kernel 7.3.6, PipeWire 1.6.12, WirePlumber 0.5.19, systemd 262 |
| Device | laptop sound card `sof-hda-dsp`: Headphones (jack), Speaker, HDMI1-3. Headphones and Speaker are two **profiles** of the card; a jack change switches the profile, and the card's four sinks are removed and created again |

The installed `tonelift.service` stayed disabled. Tonelift ran as a transient unit `tonelift-rtest`
with the same properties as `tonelift.service` (`After=` PipeWire, pipewire-pulse and
WirePlumber, `PartOf=pipewire.service`, `Restart=on-failure`, `RestartSec=3`,
`RestartPreventExitStatus=73`, the start limits), power on, a copy of the user's settings,
and its own socket and audit log. The user's settings and audit log were not used.

A tone at -80 dBFS played as the "app". A sampler recorded about every 100 ms:
- the default sink and WirePlumber's remembered default;
- where the app's stream and Tonelift's output stream were linked;
- the Tonelift sinks;
- Tonelift's pid.

### Phase A: isolated stack (null sinks, not counted as PASS)

A private PipeWire, WirePlumber (profile `policy`, no hardware monitors) and
pipewire-pulse ran in their own runtime, config and state folders. None of them opened
`/dev/snd`. The devices were null sinks with the real priorities (HDMI 673-705,
Headphones 1009) and a "Speaker" (900) standing in for the profile switch.

- **A1, PipeWire killed.** Tonelift saw the lost connection within 6 ms and exited with status 1.
  `Restart=on-failure` started it again 3.06 s later: one sink, routed again, back on the
  headphones, `NRestarts=1`, no loop.
- **A2, device gone while routed.** Tonelift moved its output to **HDMI3** (first in the list,
  lowest priority), not to the higher-priority Speaker. It moved back when the headphones
  returned.
- **A3, Tonelift frozen (SIGSTOP), so only WirePlumber acted.** WirePlumber moved Tonelift's output
  stream to HDMI1, then to the Speaker as soon as it appeared, then back to the headphones
  when they returned (they are still its `target.object`). WirePlumber never changed the
  default. Once Tonelift ran again, its own move overrode WirePlumber's better choice.

### Phase B: the real system

| Scenario | Result | Recovery |
|---|---|---|
| B1: `systemctl --user restart pipewire.service` | **PASS** | one `tonelift_sink` again 0.65 s after the command |
| B2: `kill -9` of the real PipeWire | **PASS** | one `tonelift_sink` again 0.63 s after the kill |
| B3: headphones unplugged and plugged back (by hand, twice) | **FAIL** | while unplugged, Tonelift played to HDMI3, which has nothing connected; back on the headphones 147 ms after replugging |

**B1.**
- `PartOf` worked as designed: systemd stopped Tonelift first (SIGTERM, which handed the default
  back), then pipewire-pulse, WirePlumber and PipeWire, started them all again, then Tonelift.
- Tonelift waited 0.4 s for the headphones. `auto_null` existed for a moment but was not used.
- One daemon, one sink, default `tonelift_sink` again, no restart loop.
- pids before and after:

  | | PipeWire | WirePlumber | pulse | Tonelift |
  |---|---|---|---|---|
  | before | 1016 | 1017 | 1018 | 68140 |
  | after | 68472 | 68475 | 68477 | 68479 |

- The audit log has the stop (`stopped (signal)`).

**B2.**
- systemd restarted PipeWire at once (`Restart=on-failure`), and that restart reached Tonelift
  through `PartOf`.
- Tonelift had also noticed the loss itself ("audio pipeline lost", exit status 1), within the
  same 7 ms.
- So Tonelift was brought back by `PartOf`, not by its own `Restart=` (`NRestarts=0`, no 3-second
  pause).
- One daemon, one sink, default `tonelift_sink`, no loop.
- pids after: PipeWire 82016, WirePlumber 82017, pulse 82018, Tonelift 82019.
- **The audit log has nothing for this:** losing PipeWire is only in the journal.

**B3.**
- Every jack change removed and recreated all four of the card's sinks. For 70-150 ms
  Tonelift's output stream was not linked to any sink.
- On unplugging, Tonelift moved its output to HDMI3 about 73 ms after the sinks were recreated.
  The audit log records this as `source: daemon`. HDMI3's port is "not available", so
  sound through Tonelift was silent until the headphones came back.
- On replugging, Tonelift moved back to the headphones. Apps stayed on `tonelift_sink` throughout,
  the default was never changed, and there were no duplicate sinks or daemons.
- The run started with the headphones already unplugged. Tonelift waited its 10 s for them,
  then started on the Speaker (the system default), which is correct.

Journal, unplugging (B3):
```
16:34:08.802259 tonelift-daemon[87421]: output …HiFi__Headphones__sink -> …HiFi__HDMI3__sink
16:34:22.748017 tonelift-daemon[87421]: output …HiFi__HDMI3__sink -> …HiFi__Headphones__sink
```
Journal, crash (B2):
```
16:31:39.133684 systemd: pipewire.service: Main process exited, code=killed, status=9/KILL
16:31:39.147755 tonelift-daemon[81746]: audio pipeline lost: lost the connection to PipeWire: connection error
16:31:39.153376 systemd: pipewire.service: Scheduled restart job immediately …, restart counter is at 1.
16:31:39.154816 systemd: tonelift-rtest.service: Main process exited, code=exited, status=1/FAILURE
16:31:39.160346 systemd: Started [systemd-run] …/tlift daemon.
16:31:39.586026 tonelift-daemon[82019]: …HiFi__Headphones__sink appeared after 0.4s
```

### Scenario 3: WirePlumber versus Tonelift

- **Apps' streams stayed on `tonelift_sink` in every case.** The default stays `tonelift_sink` while
  power is on, so nothing moves them.
- **WirePlumber does move Tonelift's output stream by itself** when its device goes away: to the
  highest-priority device left. It moves it back when the device returns. Observed in
  isolation with Tonelift frozen (A3). On the real system Tonelift moves first (within about 100 ms),
  so WirePlumber's own move could not be seen there.
- **WirePlumber did not change the default** in any scenario. Tonelift changed it only where it
  should: handing it back on stop, and taking it again on start.
- **Tonelift's own move is not needed, and today it is harmful.** It picks a worse device than
  WirePlumber would (finding F1).
- **No stream was duplicated, and none was left behind.**

### Changes and rollback

- Every Phase B run ended with a rollback: the test unit was stopped and the default set
  back to the headphones.
- Afterwards the default and remembered default were the headphones again, and the card's
  profile was the headphones profile again.
- These were byte-identical to the backups taken before: WirePlumber's `default-nodes`,
  `default-routes` and `stream-properties`, the user's tlift settings, and the user's audit
  log (26 lines).
- WirePlumber wrote no `default-profile`: profile switches from the jack are not saved as
  a user choice.
- The private stack and every test unit were removed.
- PipeWire runs with new pids since B2.

### Findings

**F1 (the FAIL): Tonelift's fallback device is chosen badly.**
- *Root cause.* `follow_devices` -> `choose_output` uses the system default only if it is
  a real device. While routed, the default is `tonelift_sink`, so the fallback is the first
  sink in `pactl`'s list. Here that is HDMI3: present, but with nothing connected.
- *Ignored information.* Port availability and `priority.session`, which WirePlumber uses.
- *Effect.* While the headphones are unplugged, audio through Tonelift is silent instead of
  coming from the speaker.
- *Proposed fix, not made: stop moving the output stream when the chosen device goes
  away.* Let WirePlumber relocate it, as observed in A3, and keep only the move back to the
  chosen device and the move off `auto_null`.
- *Alternative.* Choose by port availability, then `priority.session`.
- *Either way.* Test it with a real unplug, as here.

**F2: losing PipeWire is not in the audit log.**
- The exit ("pipeline lost") and the start that follows are only in the journal.
- Proposed: an audit entry when the daemon stops because the pipeline was lost, and one
  when it starts.

**F3: apps must reconnect themselves after PipeWire restarts.**
- The test app (`pw-cat`) lost its stream in B1 and B2 and did not come back on its own.
- Tonelift was ready again within 0.65 s, but whether sound resumes depends on each app.
- Browsers and Discord were not tried.

**F4: a jack change briefly disconnects Tonelift's output.**
- The card recreates all its sinks, so Tonelift's output stream is unlinked for 70-150 ms.
- Audio in that window is lost: about the same gap as any app on this card has.

**F5: a daemon started by hand does not come back.**
- Only the systemd unit restarts after PipeWire goes away (unchanged, documented).

### Re-test after the fix (`7a04854`)

| | |
|---|---|
| Code | commit `7a04854` |
| Binary | SHA-256 `64a49136506a7aba83060cfeda92d88ffd848f73dca87961b96b3931733e8be1`, built from a clean worktree of `7a04854`; a build of HEAD gives the same hash |

**The fix.**
- F1: when the output device goes away, Tonelift no longer picks a replacement itself.
  WirePlumber moves Tonelift's output stream, and Tonelift follows it. The audit log records that
  move with `source: "session-manager"`, so it is not mistaken for Tonelift's own.
- Tonelift places the stream itself only if it is still unlinked after 1.5 s. It then ranks
  devices by port availability and priority, not by list order.
- Moving back to the chosen device and leaving `auto_null` are unchanged.
- F2: the audit log now records the daemon's start, and a stop caused by losing the
  audio pipeline.

**Isolated stack (A2 again).**
- When the headphones went away, Tonelift's output went to the Speaker. That was WirePlumber's
  choice; Tonelift followed and the audit log says `session-manager`.
- It went back to the headphones when they returned.
- Before the fix, Tonelift overrode this with HDMI3.

**Real device (B3 again): PASS.** Unplugged and plugged twice. While unplugged:

| | |
|---|---|
| Where Tonelift played | the Speaker |
| When | 0.10-0.14 s after the card recreated its sinks |
| Who moved it | WirePlumber; Tonelift followed (`session-manager`) |

On replugging:

| | |
|---|---|
| Where Tonelift played | the headphones again |
| When | about 0.13 s after the profile switch |
| Who moved it | Tonelift (`daemon`) |

Apps stayed on `tonelift_sink`, the default was never changed, and there were no duplicate
sinks or daemons. Afterwards everything was byte-identical to the baseline taken just
before the run: the default, the card profile, WirePlumber's three state files, the
user's tlift settings and audit log.

Audit log of the re-test:
```
09:46:15.298 start   -> Headphones                    by daemon
09:46:27.143 output  Headphones -> Speaker            by session-manager
09:46:38.302 output  Speaker -> Headphones            by daemon
09:46:48.209 output  Headphones -> Speaker            by session-manager
09:46:59.020 output  Speaker -> Headphones            by daemon
```

**Not re-run with `7a04854`.**
- B1 and B2: that code was not changed.
- A reboot.

**Test footprint found and fixed.** `tools/release-checks/realtime.sh` and the lifecycle
test played with `pw-play` without `state.restore-props=false`. WirePlumber therefore
rewrote its existing `pw-play` record in `stream-properties`: same values, field order
changed. Both now pass the property.

### Re-test as Tonelift (`a8b33b1`)

After the rename, the three real-system scenarios were run again with `tlift`.

| | |
|---|---|
| Binary | built from a clean tree at `a8b33b1`, SHA-256 `afa35e43653aea6844b0e770e19278b47d65ba16b5036131b1ea0b83400ea957`, installed in `~/.local` |
| Unit | transient `tonelift-rtest` with `tonelift.service`'s properties |
| Starting point | the user's own Tonelift daemon stopped; the headphones unplugged, so the default was the Speaker |

| Scenario | Result |
|---|---|
| B1: `systemctl --user restart pipewire.service` | **PASS** |
| B2: `kill -9` of PipeWire | **PASS** |
| B3: headphones plugged in and out | **PASS** |

**B1.** systemd stopped Tonelift first, then restarted PipeWire. The saved device (the
headphones) was absent, so the new daemon waited its 10 s and started on the Speaker.
During those 10 s, apps that reconnected played straight to the Speaker. Their audio was
unprocessed but not silent. When Tonelift started, it took the default back. One sink, no
`auto_null`, no HDMI, no restart loop.

**B2.** Same recovery as B1, through `PartOf`. The audit log now has the loss:
`stop: "stopped (audio pipeline lost: lost the connection to PipeWire: connection error)"`,
followed by `start` (the F2 fix).

**B3.**

| Jack | Output | Time | Moved by |
|---|---|---|---|
| unplugged | Speaker | 0.10 s | WirePlumber; Tonelift followed (`session-manager`) |
| plugged | Headphones | 0.10 s | Tonelift (`daemon`) |
| unplugged | Speaker | — | WirePlumber; Tonelift followed (`session-manager`) |

**Rollback.** After each run the default, the card profile, WirePlumber's three state
files, the user's settings and the user's audit log were byte-identical to the baseline.
The user's daemon was then started again from the installed binary.

**A harness bug, found and fixed.** In the earlier B3 runs the event recorder
(`pactl subscribe`) was not stopped: only its subshell was killed. The recorder ran on,
idle, until PipeWire restarted in B1. It touched no audio. It now runs in its own process
group and is stopped with it, and no recorder was left after this B3.

### Still open

- F3 above (apps reconnecting after a PipeWire restart).
- Other cards: USB, Bluetooth, and real 5.1/7.1 devices.
- Real apps reconnecting after a PipeWire restart.
- Several devices changing at once.
- Long runs: hours or days.
- Lingering users.
