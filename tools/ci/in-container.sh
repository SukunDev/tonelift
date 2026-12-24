#!/usr/bin/env bash
# Runs inside the container that tools/ci/check.sh starts.
set -euo pipefail
umask 002 # the usual one on Debian and Fedora
export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run
mkdir -p "$HOME/.config/wireplumber/wireplumber.conf.d"
mkdir -m 700 "$XDG_RUNTIME_DIR"

cargo clippy --workspace --all-targets --release --locked -- -D warnings
cargo test --workspace --release --locked --no-run

# A sound server without hardware, for the tests that use the session's PipeWire.
echo 'wireplumber.profiles = { ci = { inherits = [ policy, mixin.systemwide-session ] } }' \
    > "$HOME/.config/wireplumber/wireplumber.conf.d/90-ci.conf"
wait_for() {
    for _ in $(seq 100); do "$@" >/dev/null 2>&1 && return; sleep 0.1; done
    echo "error: gave up waiting for: $*" >&2
    exit 1
}
pipewire &
wait_for test -S "$XDG_RUNTIME_DIR/pipewire-0"
wireplumber --profile ci &
pipewire-pulse &
# (Not pactl yet: it can make the socket's folder just before the server does, which then fails.)
wait_for test -S "$XDG_RUNTIME_DIR/pulse/native"
wait_for pactl info
wait_for sh -c 'pw-metadata -n filters | grep -q Found'
# A device, as every machine has one: without, the tests' own sinks become the default output.
pactl load-module module-null-sink sink_name=ci_device >/dev/null
pactl set-default-sink ci_device
# WirePlumber saves this a moment later; a test checks that its saved state does not change.
wait_for grep -q ci_device "$HOME/.local/state/wireplumber/default-nodes"
wait_for grep -q ci_device "$HOME/.local/state/wireplumber/stream-properties"

log=/tmp/tests.log
cargo test --workspace --release --locked --no-fail-fast -- --show-output 2>&1 | tee "$log"
# Tests skip themselves when PipeWire is missing. Here that would hide a broken setup.
if grep "skipped:" "$log"; then
    echo "error: tests were skipped" >&2
    exit 1
fi
