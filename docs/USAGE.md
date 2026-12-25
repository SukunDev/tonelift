# Using Tonelift

Every key, command and setting. New to Tonelift? The [README](https://github.com/SukunDev/tonelift#readme) is a shorter start.

The UI opens, starts Tonelift's daemon, and Tonelift steps into the system's audio path, so
everything you play goes through it. Your output device stays the system default (Tonelift is a
WirePlumber smart filter in front of it), so your volume keys and sliders keep working as
usual. The audio runs in the daemon, not in the UI:
closing the UI (`q`) leaves Tonelift running, and opening it again reconnects. `Q` stops Tonelift
and hands audio back to your device. If the daemon is stopped or restarted while the UI
is open, the UI says so and reconnects by itself.

## Mouse and keys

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

## Commands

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

Other commands:

```sh
tlift devices                                   # list output devices
tlift run --preset Music                        # without the daemon, prints status each second
tlift render in.wav out.wav --set_effect="bass:6,clarity:4"
tlift render movie51.wav out.wav --num_bands=31 --set_band_gain="0:6,30:-3"
```

The control flags (`--set_effect`, `--set_band_gain`, `--master_gain`, ...) follow
FxSound's command-line options.

## Status bars

`tlift status --follow` prints a line now and another whenever power, A/B, the preset, the
device, the layout or the daemon itself changes, whoever changed it. The daemon pushes the
changes over its socket (`{"cmd":"subscribe"}`), so nothing polls, and while Tonelift is
stopped the command waits for it to come back. Formats: `human`, `json`, `waybar`,
`polybar`, `i3blocks`; `--template` sets the text. Bar configs are in
[STATUS-BAR.md](STATUS-BAR.md); `tlift set --toggle_power` and
`--toggle_bypass` suit click actions.

## Settings and presets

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

## Surround sound

Tonelift's sink takes the output device's channel layout: stereo, quad, 5.1 or 7.1 (`--channels`
forces one). Its channel positions copy the device's (5.1 devices name the surround pair
either rear or side), so PipeWire passes the channels straight through. Switching to a
device with a different layout rebuilds the sink. The sink and Tonelift's output stream start
at 100% volume, so turning Tonelift on does not change how loud things are.
