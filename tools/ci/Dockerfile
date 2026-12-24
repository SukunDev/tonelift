# The release build image plus what the tests need: a sound server and its tools.
ARG BASE
FROM $BASE
RUN rustup component add clippy \
    && apt-get update && apt-get install -y --no-install-recommends \
        pipewire pipewire-bin pipewire-pulse wireplumber pulseaudio-utils procps python3 \
    && rm -rf /var/lib/apt/lists/*
