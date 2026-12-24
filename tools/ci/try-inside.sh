#!/usr/bin/env bash
# Runs inside the containers that tools/ci/try-archive.sh starts: as root, then as a user.
set -euo pipefail

if [ "$(id -u)" = 0 ]; then
    if command -v dnf >/dev/null; then
        dnf install -y -q pipewire pipewire-pulseaudio pipewire-utils wireplumber pulseaudio-utils \
            util-linux tar gzip >/tmp/packages.log 2>&1 || { cat /tmp/packages.log; exit 1; }
    else
        export DEBIAN_FRONTEND=noninteractive
        { apt-get update && apt-get install -y --no-install-recommends pipewire pipewire-bin pipewire-pulse \
            wireplumber pulseaudio-utils; } >/tmp/packages.log 2>&1 || { cat /tmp/packages.log; exit 1; }
    fi
    useradd -m user
    install -d -m 700 -o user /run/tonelift-user
    exec runuser -u user -- env HOME=/home/user XDG_RUNTIME_DIR=/run/tonelift-user bash "$0" "$1"
fi

umask 002
wait_for() {
    for _ in $(seq 100); do "$@" >/dev/null 2>&1 && return; sleep 0.1; done
    echo "error: gave up waiting for: $*" >&2
    pw-link -l >&2 || true
    exit 1
}
mkdir -p ~/unpacked ~/.config/wireplumber/wireplumber.conf.d
tar -C ~/unpacked -xzf "$1"
~/unpacked/*/install.sh >/dev/null
tlift=~/.local/bin/tlift
"$tlift" --version

# Without hardware: the routing policy only, and a null sink as the device.
echo 'wireplumber.profiles = { ci = { inherits = [ policy, mixin.systemwide-session ] } }' \
    > ~/.config/wireplumber/wireplumber.conf.d/90-ci.conf
pipewire 2>/dev/null &
wait_for test -S "$XDG_RUNTIME_DIR/pipewire-0"
wireplumber --profile ci 2>/dev/null &
pipewire-pulse 2>/dev/null &
# (Not pactl yet: it can make the socket's folder just before the server does, which then fails.)
wait_for test -S "$XDG_RUNTIME_DIR/pulse/native"
wait_for pactl info
wait_for sh -c 'pw-metadata -n filters | grep -q Found'
pactl load-module module-null-sink sink_name=device >/dev/null
pactl set-default-sink device

plays_to() { pw-link -l | grep -A1 '^pw-cat:output_FL' | grep -q -- "|-> $1:"; }
"$tlift" start
pw-cat -p --raw --format f32 --rate 48000 --channels 2 - </dev/zero &
wait_for plays_to tonelift_sink
"$tlift" status | grep "goes through Tonelift"
"$tlift" set --power 0
wait_for plays_to device
"$tlift" set --power 1
wait_for plays_to tonelift_sink
"$tlift" stop
wait_for plays_to device
[ "$(pactl get-default-sink)" = device ]
echo "PASS"
