// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Where Tonelift keeps things, following the XDG base directories:
//
//   socket     $XDG_RUNTIME_DIR/tonelift/daemon.sock   (TONELIFT_SOCKET overrides)
//   settings   $XDG_CONFIG_HOME/tonelift/settings.toml (TONELIFT_CONFIG_DIR overrides the folder)
//   presets    $XDG_CONFIG_HOME/tonelift/presets/*.toml
//   log        $XDG_STATE_HOME/tonelift/daemon.log     (for a daemon started by `tlift start`)
//   audit      $XDG_STATE_HOME/tonelift/audit.log      (TONELIFT_AUDIT_LOG overrides)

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
    if let Some(p) = env_path("TONELIFT_SOCKET") {
        return p;
    }
    let runtime = env_path("XDG_RUNTIME_DIR").unwrap_or_else(|| std::env::temp_dir().join(format!("tonelift-{}", uid())));
    runtime.join("tonelift").join("daemon.sock")
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = env_path("TONELIFT_CONFIG_DIR") {
        return dir;
    }
    let base = env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config"));
    let dir = base.join("tonelift");
    migrate_from_working_name(&base.join("fxr"), &dir);
    dir
}

/// Before it was named, Tonelift kept its settings and presets in `fxr/` (its working name).
/// Moves that folder to the new place once, if the new one does not exist yet. Best effort:
/// if the move fails, the old folder stays where it is and Tonelift starts with defaults.
fn migrate_from_working_name(old: &std::path::Path, new: &std::path::Path) {
    if new.symlink_metadata().is_err() && old.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::rename(old, new);
    }
}

pub fn audit_log() -> PathBuf {
    env_path("TONELIFT_AUDIT_LOG").unwrap_or_else(|| {
        env_path("XDG_STATE_HOME").unwrap_or_else(|| home().join(".local/state")).join("tonelift").join("audit.log")
    })
}

pub fn log_file() -> PathBuf {
    env_path("TONELIFT_LOG").unwrap_or_else(|| {
        env_path("XDG_STATE_HOME").unwrap_or_else(|| home().join(".local/state")).join("tonelift").join("daemon.log")
    })
}

#[cfg(test)]
mod tests {
    use super::migrate_from_working_name;

    #[test]
    fn moves_the_old_folder_once_and_never_over_a_new_one() {
        let root = std::env::temp_dir().join(format!("tonelift-paths-{}", std::process::id()));
        let (old, new) = (root.join("fxr"), root.join("tonelift"));
        std::fs::create_dir_all(old.join("presets")).unwrap();
        std::fs::write(old.join("settings.toml"), "x = 1\n").unwrap();
        migrate_from_working_name(&old, &new);
        assert!(!old.exists());
        assert_eq!(std::fs::read_to_string(new.join("settings.toml")).unwrap(), "x = 1\n");
        assert!(new.join("presets").is_dir());

        // An old folder appearing next to an existing new one is left alone.
        std::fs::create_dir_all(&old).unwrap();
        migrate_from_working_name(&old, &new);
        assert!(old.exists() && new.join("settings.toml").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
