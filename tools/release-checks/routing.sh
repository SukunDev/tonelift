#!/usr/bin/env bash
# Routing check: Tonelift on the REAL default output. Unlike the other checks this one puts
# Tonelift in the system's audio path (as a WirePlumber smart filter in front of the default
# device), so whatever is playing goes through Tonelift for a while. The default output itself
# must never change. It uses neutral settings (no effects, flat EQ), a 1 kHz tone at
# -80 dBFS (practically inaudible) as the test signal, a throwaway config and socket, and
# Tonelift's production sink name. It never restarts PipeWire or WirePlumber.
#
#   tools/release-checks/routing.sh [--yes]
#
# Checked: power on/off, tlift stop, a crash (SIGKILL) with power on, the next start with
# power off and with power on, tlift restart; that the default and WirePlumber's remembered
# default stay the device throughout; that no "filters" metadata is left after a stop; that WirePlumber's saved defaults end unchanged.
# Any unexpected result stops the run and rolls back: tlift stop (or kill), then the
# default goes back to the device that was the default before, and that is verified.
set -u
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
TLIFT=${TONELIFT_BIN:-$root/target/release/tlift}
[ -x "$TLIFT" ] || { echo "build first: cargo build --release" >&2; exit 1; }
H=$(pactl get-default-sink)
case "$H" in tonelift_sink*) echo "the default output is Tonelift's sink; stop Tonelift first (tlift stop)" >&2; exit 1 ;; esac
pgrep -x tlift >/dev/null && { echo "a Tonelift is running; stop it first (tlift stop)" >&2; exit 1; }
R=$(mktemp -d /tmp/tonelift-route.XXXXXX)
# Production node names (tonelift_sink), but a throwaway config and socket.
unset TONELIFT_INSTANCE
export TONELIFT_SOCKET=$R/s.sock TONELIFT_AUDIT_LOG=$R/audit.log TONELIFT_CONFIG_DIR=$R/config TONELIFT_LOG=$R/daemon.log

current_default() { pactl get-default-sink; }
configured_default() {
    pw-metadata -n default 0 default.configured.audio.sink 2>/dev/null |
        sed -n "s/.*value:'\(.*\)' type.*/\1/p" | python3 -c 'import json,sys; t=sys.stdin.read().strip(); print(json.loads(t)["name"] if t else "-")'
}
tonelift_sinks() { pactl list short sinks | awk '{print $2}' | grep -c '^tonelift_sink' || true; }
# Sink a stream (by node.name or process id) is attached to.
stream_sink() {
    pactl -f json list sink-inputs | python3 -c '
import json,sys
want=sys.argv[1]
ins=json.load(open("/dev/stdin"))
import subprocess
sinks={s["index"]:s["name"] for s in json.loads(subprocess.check_output(["pactl","-f","json","list","sinks"]))}
for i in ins:
    p=i["properties"]
    if p.get("node.name")==want or p.get("application.process.id")==want:
        print(sinks.get(i["sink"],"?")); break
else: print("-")' "$1"
}
tonelift_field() { "$TLIFT" status --json 2>/dev/null | python3 -c "import json,sys; d=json.load(sys.stdin); print(d.get('$1','-'))" 2>/dev/null || echo "-"; }
tonelift_peak() { "$TLIFT" status --json 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print(max(d.get("peaks") or [0]))' 2>/dev/null || echo 0; }
# RMS of what reaches the headphones (their monitor), over about a second.
hp_rms() {
    rm -f "$R/mon.wav"
    timeout 1.5 parecord --property=state.restore-props=false --latency-msec=20 -d "$H.monitor" --format=float32le --rate=48000 --channels=2 --file-format=wav "$R/mon.wav" 2>/dev/null
    python3 -c '
import struct,sys,math
b=open(sys.argv[1],"rb").read(); i=b.find(b"data"); b=b[i+8:] if i>=0 else b""
n=len(b)//4; v=struct.unpack(f"<{n}f",b[:n*4])[9600:] or [0]
print(f"{math.sqrt(sum(x*x for x in v)/len(v)):.2e}")' "$R/mon.wav"
}
snap() {
    echo "  [$1] default=$(short "$(current_default)") configured=$(short "$(configured_default)") tonelift_sinks=$(tonelift_sinks) tone->$(short "$(stream_sink "$TONE_PID")") tonelift_output->$(short "$(stream_sink tonelift_output)") power=$(tonelift_field power) tonelift_peak=$(tonelift_peak) hp_rms=$(hp_rms)"
}
short() { case "$1" in "$H") echo device ;; *) echo "$1" ;; esac; }
start_tone() {
    # 1 kHz at -80 dBFS: practically inaudible, but measurable. Follows the default sink.
    ( python3 -c '
import math,struct,sys
a=1e-4; f=1000; r=48000; i=0
out=sys.stdout.buffer
while True:
    buf=bytearray()
    for _ in range(4800):
        s=a*math.sin(2*math.pi*f*i/r); i+=1
        buf+=struct.pack("<ff",s,s)
    out.write(buf); out.flush()
' | pw-cat -p -P state.restore-props=false --raw --format f32 --rate 48000 --channels 2 - ) &
    TONE_GROUP=$!
    sleep 1
    TONE_PID=pw-cat   # the tone stream's node.name (no other pw-cat runs during the tests)
}
stop_tone() { [ -n "${TONE_GROUP:-}" ] && { pkill -P "$TONE_GROUP" 2>/dev/null; kill "$TONE_GROUP" 2>/dev/null; pkill -x -f "pw-cat -p -P state.restore-props=false --raw --format f32 --rate 48000 --channels 2 -" 2>/dev/null; }; true; }

# Universal rollback: stop Tonelift however it can be stopped, hand the default back, verify.
rollback() {
    echo "  ROLLBACK"
    "$TLIFT" stop >/dev/null 2>&1
    for sig in TERM KILL; do
        for p in $(pgrep -f "$TLIFT daemon"); do kill -$sig "$p" 2>/dev/null; done
        sleep 1
    done
    pactl set-default-sink "$H"
    sleep 0.5
    echo "  after rollback: default=$(short "$(current_default)") configured=$(short "$(configured_default)") tonelift_sinks=$(tonelift_sinks)"
}
FAILED=0
expect() { # description, actual, wanted
    if [ "$2" = "$3" ]; then echo "  ok   $1 ($2)"; else echo "  FAIL $1: got '$2', want '$3'"; FAILED=1; fi
}

if [ "${1:-}" != --yes ]; then
    printf 'This routes system audio through Tonelift for about a minute (default output: %s). Continue? [y/N] ' "$H"
    read -r a || a=""
    case "$a" in y|Y|yes) ;; *) rmdir "$R"; echo "cancelled"; exit 0 ;; esac
fi
WP=${XDG_STATE_HOME:-$HOME/.local/state}/wireplumber/default-nodes
WP_BEFORE=$(sha256sum < "$WP" 2>/dev/null)
trap 'stop_tone; rm -rf "$R"' EXIT
rm -rf "$R/config" && mkdir -p "$R/config"
# Neutral sound: the user's audio is not coloured while it passes through Tonelift.
cat > "$R/config/settings.toml" <<T
preset = "Routing test"
power = true
[sound.effects]
clarity = 0.0
ambience = 0.0
surround = 0.0
dynamic_boost = 0.0
bass = 0.0
[sound.eq]
bands = 10
T
start_tone
echo "T0 baseline"; snap before
expect "default before" "$(short "$(current_default)")" device

echo "T1 power ON (tlift start)"
"$TLIFT" start --output "$H" | sed 's/^/  /'
sleep 1.5
snap after
expect "default stays device" "$(short "$(current_default)")" device
expect "configured stays device" "$(short "$(configured_default)")" device
expect "app stream goes into Tonelift" "$(stream_sink "$TONE_PID")" tonelift_sink
expect "Tonelift plays to device" "$(short "$(stream_sink tonelift_output)")" device
expect "one Tonelift sink" "$(tonelift_sinks)" 1
python3 -c "import sys; sys.exit(0 if float('$(tonelift_peak)')>5e-5 else 1)" && echo "  ok   audio flows through Tonelift" || { echo "  FAIL no audio through Tonelift"; FAILED=1; }
[ $FAILED = 0 ] || { rollback; exit 1; }

echo "T2 power OFF"
"$TLIFT" set --power 0
sleep 1.5
snap after
expect "default stays device" "$(short "$(current_default)")" device
expect "configured stays device" "$(short "$(configured_default)")" device
expect "app stream straight to device" "$(short "$(stream_sink "$TONE_PID")")" device
expect "Tonelift sink still there (daemon running)" "$(tonelift_sinks)" 1
python3 -c "import sys; sys.exit(0 if float('$(hp_rms)')>1e-6 else 1)" && echo "  ok   audio reaches device" || { echo "  FAIL no audio on device"; FAILED=1; }
[ $FAILED = 0 ] || { rollback; exit 1; }

echo "T2b power ON again (toggle)"
"$TLIFT" set --toggle_power
sleep 1.5
snap after
expect "default stays device" "$(short "$(current_default)")" device
expect "app stream back into Tonelift" "$(stream_sink "$TONE_PID")" tonelift_sink
[ $FAILED = 0 ] || { rollback; exit 1; }

echo "T3 tlift stop (power was ON)"
"$TLIFT" stop | sed 's/^/  /'
sleep 1.5
snap after
expect "default restored" "$(short "$(current_default)")" device
expect "configured restored" "$(short "$(configured_default)")" device
expect "no Tonelift sink left" "$(tonelift_sinks)" 0
expect "app stream on device" "$(short "$(stream_sink "$TONE_PID")")" device
python3 -c "import sys; sys.exit(0 if float('$(hp_rms)')>1e-6 else 1)" && echo "  ok   audio reaches device" || { echo "  FAIL no audio on device"; FAILED=1; }
[ $FAILED = 0 ] || { rollback; exit 1; }

set_power() { sed -i "s/^power = .*/power = $1/" "$R/config/settings.toml"; }
daemon_pid() { "$TLIFT" status --json 2>/dev/null | python3 -c 'import json,sys; print(json.load(sys.stdin)["pid"])' 2>/dev/null; }
flows_through_tonelift() { python3 -c "import sys; sys.exit(0 if float('$(tonelift_peak)')>5e-5 else 1)" && echo "  ok   audio flows through Tonelift" || { echo "  FAIL no audio through Tonelift"; FAILED=1; }; }
reaches_hp() { python3 -c "import sys; sys.exit(0 if float('$(hp_rms)')>1e-6 else 1)" && echo "  ok   audio reaches device" || { echo "  FAIL no audio on device"; FAILED=1; }; }
PW_BEFORE="$(pgrep -x pipewire) $(pgrep -x wireplumber) $(pgrep -x pipewire-pulse)"
set_power true
echo "T4 crash with power ON"
"$TLIFT" start --output "$H" | sed 's/^/  /'
sleep 1.5
snap running
expect "default stays device" "$(short "$(current_default)")" device
P=$(daemon_pid)
kill -9 "$P"
sleep 2
snap "after SIGKILL"
expect "no orphan Tonelift sink" "$(tonelift_sinks)" 0
expect "default stays device" "$(short "$(current_default)")" device
expect "app stream moved to device" "$(short "$(stream_sink "$TONE_PID")")" device
expect "configured stays device after the crash" "$(short "$(configured_default)")" device
reaches_hp
[ $FAILED = 0 ] || { rollback; exit 1; }

echo "T4b tlift starts again with power OFF after the crash"
set_power false
"$TLIFT" start --output "$H" | sed 's/^/  /'
sleep 1.5
snap after
expect "default stays device" "$(short "$(current_default)")" device
expect "configured stays device" "$(short "$(configured_default)")" device
expect "app stream not captured by Tonelift" "$(short "$(stream_sink "$TONE_PID")")" device
reaches_hp
[ $FAILED = 0 ] || { rollback; exit 1; }
"$TLIFT" stop >/dev/null; sleep 1
expect "default after stop" "$(short "$(current_default)")" device

echo "T4c crash with power ON, then recovery with power ON"
set_power true
"$TLIFT" start --output "$H" >/dev/null; sleep 1.5
kill -9 "$(daemon_pid)"; sleep 2
expect "no orphan Tonelift sink" "$(tonelift_sinks)" 0
"$TLIFT" start --output "$H" | sed 's/^/  /'
sleep 1.5
snap recovered
expect "default stays device" "$(short "$(current_default)")" device
expect "app stream back into Tonelift" "$(stream_sink "$TONE_PID")" tonelift_sink
flows_through_tonelift
[ $FAILED = 0 ] || { rollback; exit 1; }

echo "T5 tlift restart (power ON)"
P1=$(daemon_pid)
"$TLIFT" restart | sed 's/^/  /'
sleep 1.5
snap restarted
P2=$(daemon_pid)
[ "$P1" != "$P2" ] && echo "  ok   new daemon ($P1 -> $P2)" || { echo "  FAIL same pid"; FAILED=1; }
expect "default stays device" "$(short "$(current_default)")" device
expect "one Tonelift sink" "$(tonelift_sinks)" 1
expect "app stream into the new Tonelift" "$(stream_sink "$TONE_PID")" tonelift_sink
expect "Tonelift plays to device" "$(short "$(stream_sink tonelift_output)")" device
flows_through_tonelift
reaches_hp
PW_AFTER="$(pgrep -x pipewire) $(pgrep -x wireplumber) $(pgrep -x pipewire-pulse)"
expect "PipeWire, WirePlumber, pipewire-pulse never restarted" "$PW_AFTER" "$PW_BEFORE"
[ $FAILED = 0 ] || { rollback; exit 1; }

echo "Final: tlift stop"
"$TLIFT" stop | sed 's/^/  /'; sleep 1.5
snap final
expect "default restored" "$(short "$(current_default)")" device
expect "configured restored" "$(short "$(configured_default)")" device
expect "no Tonelift sink" "$(tonelift_sinks)" 0
expect "no filters metadata left" "$(pw-metadata -n filters 2>/dev/null | grep -c "filter.smart" || true)" 0
[ $FAILED = 0 ] || { rollback; exit 1; }


echo "T6 WirePlumber"
expect "saved defaults unchanged ($WP)" "$(sha256sum < "$WP" 2>/dev/null)" "$WP_BEFORE"
[ $FAILED = 0 ] || { rollback; exit 1; }
echo "ALL PASS"
