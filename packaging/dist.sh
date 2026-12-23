#!/usr/bin/env bash
# Builds a release archive: target/dist/tonelift-<version>-<arch>-linux.tar.gz (+ .sha256).
# It holds the binary, install.sh, uninstall.sh, the service template and the docs (those
# in docs/, when this branch has them).
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$root"
cargo build --release --locked -p tonelift-cli
version=$(./target/release/tlift --version | awk '{print $2}')
name="tonelift-$version-$(uname -m)-linux"
stage="target/dist/$name"
rm -rf "$stage" && mkdir -p "$stage/bin" "$stage/docs"
install -m 755 target/release/tlift "$stage/bin/tlift"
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
echo "Needs at run time: PipeWire with pipewire-pulse (pactl); libpipewire-0.3."
