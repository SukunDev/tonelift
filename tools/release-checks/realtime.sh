#!/usr/bin/env bash
# Realtime vs offline: plays a test tone per channel through a separate tlift daemon into a
# silent null sink, records it, and compares it sample by sample with `tlift render`.
# Every channel must be 100% identical.
#
#   tools/release-checks/realtime.sh            # stereo, 5.1 and 7.1
#
# Silent and safe: its own Tonelift instance (TONELIFT_INSTANCE), --no_route (the default output is
# never touched), a null sink it removes afterwards. Needs ffmpeg, pw-play, parecord.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
tlift=${TONELIFT_BIN:-$root/target/release/tlift}
[ -x "$tlift" ] || { echo "build first: cargo build --release" >&2; exit 1; }
work=$(mktemp -d /tmp/tonelift-rt.XXXXXX)
export TONELIFT_INSTANCE=rtcheck TONELIFT_SOCKET=$work/s.sock TONELIFT_CONFIG_DIR=$work/config TONELIFT_LOG=$work/daemon.log TONELIFT_AUDIT_LOG=$work/audit.log
fail=0

check() { # channels channel_map ffmpeg_layout labels freqs...
    local ch=$1 map=$2 lay=$3 labels=$4; shift 4
    local inputs=() join=""
    for i in $(seq 0 $((ch - 1))); do inputs+=(-f lavfi -i "sine=f=$1:d=4:r=48000"); join+="[$i]"; shift; done
    ffmpeg -loglevel error -y "${inputs[@]}" -filter_complex "${join}join=inputs=$ch:channel_layout=$lay,volume=0.5" -c:a pcm_f32le "$work/in.wav"
    "$tlift" render "$work/in.wav" "$work/offline.wav" --set_effect="clarity:5,ambience:4,surround:6,bass:5,dynamic_boost:3" \
        --set_band_gain="0:4,5:-3" --buffer_frames=512 2>/dev/null
    rm -rf "$work/config"; mkdir -p "$work/config"
    cat > "$work/config/settings.toml" <<T
preset = "Release check"
[sound.effects]
clarity = 5.0
ambience = 4.0
surround = 6.0
dynamic_boost = 3.0
bass = 5.0
[sound.eq]
bands = 10
gains = [4.0, 0.0, 0.0, 0.0, 0.0, -3.0]
T
    local mod
    mod=$(pactl load-module module-null-sink sink_name=tonelift_rtcheck channels="$ch" channel_map="$map" \
        sink_properties=state.restore-props=false)
    "$tlift" start --output tonelift_rtcheck --no_route >/dev/null
    timeout 6 parecord -d tonelift_rtcheck.monitor --format=float32le --rate=48000 --channels="$ch" --channel-map="$map" \
        --file-format=wav "$work/rec.wav" 2>/dev/null &
    sleep 0.5
    pw-play -P state.restore-props=false --target tonelift_sink_rtcheck "$work/in.wav"
    sleep 1.5
    wait || true
    "$tlift" stop >/dev/null
    pactl unload-module "$mod"
    echo "== $lay"
    python3 "$root/tools/release-checks/compare.py" "$work/offline.wav" "$work/rec.wav" "$labels" | tee "$work/result"
    grep -q '^PASS' "$work/result" || fail=1
}

trap '"$tlift" stop >/dev/null 2>&1 || true; pactl list short modules | awk "/sink_name=tonelift_rtcheck/{print \$1}" | xargs -r -n1 pactl unload-module; rm -rf "$work"' EXIT
check 2 front-left,front-right stereo L,R 440 1000
check 6 front-left,front-right,front-center,lfe,rear-left,rear-right 5.1 L,R,C,LFE,RL,RR 440 550 660 50 880 990
check 8 front-left,front-right,front-center,lfe,rear-left,rear-right,side-left,side-right 7.1 L,R,C,LFE,RL,RR,SL,SR \
    440 550 660 50 880 990 1100 1210
[ $fail = 0 ] && echo "ALL PASS" || { echo "FAILED"; exit 1; }
