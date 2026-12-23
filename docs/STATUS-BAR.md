# Tonelift in a status bar

`tlift status --follow` prints one line now and one more each time something changes: power,
A/B bypass, preset (and whether it is modified), output device, channel layout, whether
audio is streaming, or the daemon stopping and starting. It does not poll: the daemon
pushes changes over its socket, and while Tonelift is stopped it waits for the socket to
reappear. Changes made in the UI, with `tlift set`, or by Tonelift itself (headphones unplugged)
all show up. When the bar closes, `tlift status --follow` exits.

| Format | Output |
|---|---|
| `--format human` (default) | `Tonelift: on · Music* · Headphones · 5.1` |
| `--format json` | the summary as JSON, plus `"running"` and `"state"` |
| `--format waybar` | `{"text":"Tonelift Music*","alt":"on","class":"on","tooltip":"..."}` |
| `--format polybar` | `%{F#6edc78}Tonelift Music*%{F-}` |
| `--format i3blocks` | `{"full_text":"Tonelift Music*","short_text":"Tonelift","color":"#6edc78"}` |

The state (also the Waybar class) is one of `on`, `off` (power off: audio goes straight
to the device), `bypass` (A/B), `stopped` (no daemon) or `error`. `*` after the preset
means it has been changed.

`--template` sets the text, with `{state}` `{power}` `{preset}` `{modified}` `{output}`
(short device name) `{sink}` (device's sink name) `{layout}` `{channels}`:

```sh
tlift status --follow --format waybar --template '♪ {preset}{modified} {layout}'
```

Names (preset, device, error text) are escaped for the bar they go to; the fixed text
and your `--template` are not, so a template can use the bar's own markup on purpose:

- **Waybar** reads text and tooltip as Pango markup, so `&`, `<` and `>` in names are
  sent as `&amp;`, `&lt;`, `&gt;`. Leave Waybar's `"escape"` option off, or names show
  up escaped twice.
- **Polybar** has no way to escape its `%{...}` tags, and a tag can be a click action
  that runs a shell command. Tonelift puts an invisible word joiner (U+2060) after every `%`
  in a name, so a preset name can never form a tag. Do not set `label-maxlen` on the
  module: it cuts the line, colour tags included.
- **i3blocks** shows `full_text` as plain text unless you set `markup=pango` on the block;
  then use `--format waybar`-style care yourself (or keep markup off).
- Control characters in names (a hand-edited settings file) become spaces, so a line
  never splits.

Without `--follow`, `tlift status --format waybar` (or polybar, i3blocks) prints one line
and exits 0 even when Tonelift is stopped, which suits bars that run a command on a timer.

## Waybar

```jsonc
"custom/tonelift": {
    "exec": "tlift status --follow --format waybar",
    "return-type": "json",
    "restart-interval": 5,
    "on-click": "tlift set --toggle_power",
    "on-click-right": "tlift set --toggle_bypass",
    "on-click-middle": "foot -e tlift"
}
```

```css
#custom-tonelift.off, #custom-tonelift.stopped { color: #7d7d8c; }
#custom-tonelift.bypass { color: #ffb03b; }
#custom-tonelift.error  { color: #f06060; }
```

## Polybar

```ini
[module/tonelift]
type = custom/script
exec = tlift status --follow --format polybar
tail = true
click-left = tlift set --toggle_power
click-right = tlift set --toggle_bypass
click-middle = alacritty -e tlift
```

## i3blocks

```ini
[tonelift]
command=tlift status --follow --format i3blocks
interval=persist
format=json
```

For toggling, bind `tlift set --toggle_power` and `tlift set --toggle_bypass` to keys in
your i3 config.

## Scripts

`--format json` gives everything a script needs:

```sh
tlift status --follow --format json | while read -r line; do
    echo "$line" | jq -r '"\(.state) \(.preset // "")"'
done
```

The same stream is available on the socket directly: send `{"cmd":"subscribe"}` and read
lines (see `crates/tonelift-daemon/src/protocol.rs`).
