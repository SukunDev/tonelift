#!/bin/bash
# Real systemd behaviour with TRANSIENT units (nothing enabled, nothing left behind), a
# separate Tonelift instance, --no_route and a null sink: the default output is never touched.
# The units carry the same service settings as packaging/tonelift.service.in (RestartSec is
# shorter to keep it quick).
#
#   tools/release-checks/systemd.sh
set -u
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd); BIN=${TONELIFT_BIN:-$root/target/release/tlift}
S=$(mktemp -d /tmp/tonelift-sd.XXXXXX)
U=tonelift-rc-test
export TONELIFT_INSTANCE=rcsd TONELIFT_SOCKET=$S/s.sock TONELIFT_CONFIG_DIR=$S/rcsd/config TONELIFT_AUDIT_LOG=$S/audit.log
mkdir -p $S/rcsd/config
MOD=$(pactl load-module module-null-sink sink_name=tonelift_test_sd sink_properties=state.restore-props=false)
U73=tonelift-rc-test73
failures=0
cleanup() {
    for u in $U $U73; do systemctl --user stop $u 2>/dev/null; systemctl --user reset-failed $u 2>/dev/null; done
    $BIN stop >/dev/null 2>&1; pactl unload-module $MOD; rm -rf "$S"
}
trap cleanup EXIT
run_unit() {
  systemd-run --user --unit=$U --collect -q \
    -p Restart=on-failure -p RestartSec=1 -p RestartPreventExitStatus=73 -p NoNewPrivileges=yes -p UMask=0077 -p TimeoutStopSec=10 \
    -E TONELIFT_SYSTEMD=1 -E TONELIFT_INSTANCE=$TONELIFT_INSTANCE -E TONELIFT_SOCKET=$TONELIFT_SOCKET -E TONELIFT_CONFIG_DIR=$TONELIFT_CONFIG_DIR -E TONELIFT_AUDIT_LOG=$TONELIFT_AUDIT_LOG \
    $BIN daemon --output tonelift_test_sd --no_route
}
pid() { $BIN status --json 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("pid",""), d.get("systemd",""))'; }
waitpid() { for i in $(seq 1 100); do p=$(pid | cut -d' ' -f1); [ -n "$p" ] && [ "$p" != "$1" ] && { echo $p; return; }; sleep 0.1; done; echo none; }
sinks() { pactl list short sinks | grep -c "tonelift_sink_rcsd"; }
ok() { echo "PASS $*"; } ; bad() { echo "FAIL $*"; failures=$((failures + 1)); }

run_unit; P1=$(waitpid x); echo "started under systemd: pid $P1, $(pid)"
[ "$(pid | cut -d' ' -f2)" = "True" ] && ok "status reports systemd=true" || bad "systemd flag"
[ "$(stat -c %a $TONELIFT_CONFIG_DIR 2>/dev/null)" ] ; $BIN set --set_effect bass:3 >/dev/null; sleep 0.8
m=$(stat -c %a $TONELIFT_CONFIG_DIR/settings.toml); [ "$m" = 600 ] && ok "settings.toml written 0600 under UMask=0077" || bad "settings mode $m"

# 1. crash -> systemd restarts it, exactly one sink afterwards
kill -9 $P1; P2=$(waitpid $P1)
[ "$P2" != none ] && ok "SIGKILL: systemd restarted it (pid $P2)" || bad "no restart after SIGKILL"
sleep 0.5; [ "$(sinks)" = 1 ] && ok "one sink after the crash restart" || bad "sinks: $(sinks)"
[ "$(systemctl --user show -p NRestarts --value $U)" = 1 ] && ok "NRestarts=1" || bad "NRestarts $(systemctl --user show -p NRestarts --value $U)"

# 2. a second daemon by hand on the same socket -> refused with 73, unit untouched
$BIN daemon --output tonelift_test_sd --no_route >/dev/null 2>&1; rc=$?
[ $rc = 73 ] && ok "manual daemon refused (exit 73)" || bad "manual daemon exit $rc"
# 3. a second daemon on ANOTHER socket -> refused by the PipeWire guard
TONELIFT_SOCKET=$S/s2.sock timeout 10 $BIN daemon --output tonelift_test_sd --no_route > $S/rcsd/second.log 2>&1; rc=$?
grep -q "another Tonelift is already running" $S/rcsd/second.log && ok "different socket refused by PipeWire guard (exit $rc)" || { bad "second daemon: rc=$rc"; cat $S/rcsd/second.log; }
[ "$(sinks)" = 1 ] && ok "still one sink" || bad "sinks: $(sinks)"
# 4. tlift restart goes through systemd? (only for tonelift.service; this unit has another name)
# 5. tlift stop -> exits 0 -> systemd does not restart it
$BIN stop >/dev/null; sleep 2.5
st=$(systemctl --user is-active $U 2>&1); [ "$st" != active ] && ok "tlift stop: unit not restarted ($st)" || bad "unit active again after tlift stop"
[ "$(sinks)" = 0 ] && ok "no sink after stop" || bad "sinks: $(sinks)"

# 6. systemctl stop -> SIGTERM -> clean shutdown
run_unit; P3=$(waitpid x); systemctl --user stop $U
[ ! -e $TONELIFT_SOCKET ] && ok "systemctl stop: socket removed" || bad "socket left"
[ "$(sinks)" = 0 ] && ok "systemctl stop: sink removed" || bad "sinks: $(sinks)"
journalctl --user -u $U --since "-2min" -o cat 2>/dev/null | grep -q "signal received" && ok "journal shows the clean SIGTERM path" || echo "INFO journal line not found (journal may be unavailable)"

# 7. a daemon started by hand first, then the unit -> unit fails with 73, no restart loop
$BIN start --output tonelift_test_sd --no_route >/dev/null; PM=$(pid | cut -d' ' -f1)
systemd-run --user --unit=$U73 -q -p Restart=on-failure -p RestartSec=1 -p RestartPreventExitStatus=73 \
    -E TONELIFT_SYSTEMD=1 -E TONELIFT_INSTANCE=$TONELIFT_INSTANCE -E TONELIFT_SOCKET=$TONELIFT_SOCKET -E TONELIFT_CONFIG_DIR=$TONELIFT_CONFIG_DIR -E TONELIFT_AUDIT_LOG=$TONELIFT_AUDIT_LOG \
    $BIN daemon --output tonelift_test_sd --no_route
sleep 4
show() { systemctl --user show -p "$1" --value $U73; }
[ "$(show ExecMainStatus)" = 73 ] && [ "$(show Result)" = exit-code ] && [ "$(show NRestarts)" = 0 ] \
    && ok "unit vs running daemon: exit 73, Result=exit-code, NRestarts=0 (no loop)" \
    || bad "unit vs running daemon: status=$(show ExecMainStatus) result=$(show Result) restarts=$(show NRestarts)"
[ "$(pid | cut -d' ' -f1)" = "$PM" ] && ok "the hand-started daemon kept running" || bad "daemon changed"
$BIN stop >/dev/null
[ $failures = 0 ] && echo "ALL PASS" || { echo "$failures FAILED"; exit 1; }
