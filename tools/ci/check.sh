#!/usr/bin/env bash
# What GitHub runs on every push (.github/workflows/ci.yml): clippy and every test, in a Debian 13
# container with its own PipeWire and WirePlumber. Needs Docker; does not touch your audio.
#
#   tools/ci/check.sh
#
# Build output is kept in target/ci. RUST_VERSION picks the toolchain (default: stable).
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$root"
rust=${RUST_VERSION:-stable}
docker build -q -t "tonelift-release:$rust" --build-arg "RUST_VERSION=$rust" -f packaging/release.Dockerfile packaging
docker build -q -t "tonelift-ci:$rust" --build-arg "BASE=tonelift-release:$rust" -f tools/ci/Dockerfile tools/ci
mkdir -p target/ci/cargo target/ci/target
# The source is read-only; the UI tests write their snapshots to target/.
docker run --rm --init --user "$(id -u):$(id -g)" \
    -v "$root:/src:ro" -v "$root/target/ci:/build" -v "$root/target/ci/target:/src/target" -w /src \
    -e CARGO_HOME=/build/cargo -e CARGO_TARGET_DIR=/build/target -e CARGO_TERM_COLOR=always \
    "tonelift-ci:$rust" bash tools/ci/in-container.sh
