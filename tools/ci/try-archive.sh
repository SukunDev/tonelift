#!/usr/bin/env bash
# Installs the archive in target/dist in a fresh container of each image and checks that an
# app's audio goes through Tonelift with power on and past it with power off. Needs Docker.
#
#   tools/ci/try-archive.sh debian:13 fedora:43 ubuntu:26.04
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
archive="tonelift-$version-$(uname -m)-linux.tar.gz"
[ -f "$root/target/dist/$archive" ] || { echo "no target/dist/$archive; run packaging/dist.sh --portable" >&2; exit 1; }

# All at once; most of the time goes into installing packages.
logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT
declare -A pids
for image in "$@"; do
    docker run --rm --init -v "$root/target/dist:/dist:ro" -v "$root/tools/ci/try-inside.sh:/try.sh:ro" \
        "$image" bash /try.sh "/dist/$archive" >"$logs/$image" 2>&1 &
    pids[$image]=$!
done
failed=0
for image in "$@"; do
    result=0
    wait "${pids[$image]}" || result=$?
    echo "== $image"
    cat "$logs/$image"
    [ "$result" = 0 ] || { echo "FAILED on $image"; failed=1; }
done
exit "$failed"
