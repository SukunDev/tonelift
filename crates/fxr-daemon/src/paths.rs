// Copyright (C) 2026  fxr contributors. AGPL-3.0-or-later.
//
// Where fxr keeps things, following the XDG base directories:
//
//   socket     $XDG_RUNTIME_DIR/fxr/daemon.sock   (FXR_SOCKET overrides)
//   settings   $XDG_CONFIG_HOME/fxr/settings.toml (FXR_CONFIG_DIR overrides the folder)
//   presets    $XDG_CONFIG_HOME/fxr/presets/*.toml
//   log        $XDG_STATE_HOME/fxr/daemon.log     (for a daemon started by `fxr start`)
//   audit      $XDG_STATE_HOME/fxr/audit.log      (FXR_AUDIT_LOG overrides)

use std::path::PathBuf;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn home() -> PathBuf {
    env_path("HOME").unwrap_or_else(|| PathBuf::from("/"))
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

pub fn socket() -> PathBuf {
    if let Some(p) = env_path("FXR_SOCKET") {
        return p;
    }
    let runtime = env_path("XDG_RUNTIME_DIR").unwrap_or_else(|| std::env::temp_dir().join(format!("fxr-{}", uid())));
    runtime.join("fxr").join("daemon.sock")
}

pub fn config_dir() -> PathBuf {
    env_path("FXR_CONFIG_DIR")
        .unwrap_or_else(|| env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config")).join("fxr"))
}

pub fn audit_log() -> PathBuf {
    env_path("FXR_AUDIT_LOG").unwrap_or_else(|| {
        env_path("XDG_STATE_HOME").unwrap_or_else(|| home().join(".local/state")).join("fxr").join("audit.log")
    })
}

pub fn log_file() -> PathBuf {
    env_path("FXR_LOG").unwrap_or_else(|| {
        env_path("XDG_STATE_HOME").unwrap_or_else(|| home().join(".local/state")).join("fxr").join("daemon.log")
    })
}
