#!/usr/bin/env bash
# Builds a release archive: target/dist/tonelift-<version>-<arch>-linux.tar.gz (+ .sha256).
# It holds the binary, install.sh, uninstall.sh, the service template and the docs (those
# in docs/, when this branch has them).
#
#   dist.sh             builds here; the binary needs this system's glibc or newer
#   dist.sh --portable  builds in a Debian 13 container (needs Docker), for releases: it runs
#                       on every distribution with glibc 2.39 or newer. RUST_VERSION picks
#                       the toolchain (default: the one installed here)
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
case "${1:-}" in
    "")
        cargo build --release --locked -p tonelift-cli
        bin=target/release/tlift ;;
    --portable)
        rust=${RUST_VERSION:-$(rustc --version | awk '{print $2}')}
        image="tonelift-release:$rust"
        docker build -q -t "$image" --build-arg "RUST_VERSION=$rust" -f packaging/release.Dockerfile packaging
        mkdir -p target/portable/cargo
        docker run --rm --user "$(id -u):$(id -g)" \
            -v "$root:/src:ro" -v "$root/target/portable:/build" -w /src \
            -e CARGO_HOME=/build/cargo -e CARGO_TARGET_DIR=/build/target \
            "$image" cargo build --release --locked -p tonelift-cli
        bin=target/portable/target/release/tlift ;;
    *) echo "usage: packaging/dist.sh [--portable]" >&2; exit 2 ;;
esac
glibc=$(grep -aoE 'GLIBC_[0-9]+\.[0-9]+' "$bin" | sort -Vu | tail -1)
glibc=${glibc#GLIBC_}
if [ "${1:-}" = --portable ] && [ "$(printf '%s\n' 2.39 "$glibc" | sort -V | tail -1)" != 2.39 ]; then
    echo "error: the binary needs glibc $glibc; a portable one must run on 2.39" >&2
    exit 1
fi
# From the source, not the binary: this system may not have the libraries to run it.
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name="tonelift-$version-$(uname -m)-linux"
stage="target/dist/$name"
rm -rf "$stage" && mkdir -p "$stage/bin" "$stage/docs"
install -m 755 "$bin" "$stage/bin/tlift"
install -m 755 packaging/install.sh packaging/uninstall.sh "$stage/"
install -m 644 packaging/tonelift.service.in README.md CHANGELOG.md LICENSE "$stage/"
if compgen -G "docs/*.md" >/dev/null; then
    install -m 644 docs/*.md "$stage/docs/"
else
    rmdir "$stage/docs"
fi
tar -C target/dist -czf "target/dist/$name.tar.gz" "$name"
(cd target/dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "target/dist/$name.tar.gz"
echo "Needs at run time: PipeWire with pipewire-pulse (pactl); libpipewire-0.3;"
echo "WirePlumber 0.5 or newer; glibc $glibc or newer."
