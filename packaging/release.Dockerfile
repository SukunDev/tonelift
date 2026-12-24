# Where release binaries are built (packaging/dist.sh --portable). A binary needs at least the
# glibc it was built with, so this is the oldest distribution Tonelift supports: Debian 13, the
# first Debian with WirePlumber 0.5.
FROM debian:13
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl clang pkg-config libpipewire-0.3-dev \
    && rm -rf /var/lib/apt/lists/*
ARG RUST_VERSION=stable
ENV RUSTUP_HOME=/opt/rustup PATH=/opt/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RUN curl -sSf https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- -y --profile minimal --default-toolchain "$RUST_VERSION"
