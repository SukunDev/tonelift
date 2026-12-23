// Copyright (C) 2026  fxr contributors. AGPL-3.0-or-later.
//
// packaging/install.sh and uninstall.sh, run for real into a temporary home. `systemctl`
// is replaced by a stand-in that records every call, so the test also proves the scripts
// never enable, start or reload anything unless asked. The user's settings and presets
// must survive installs, upgrades and uninstalls.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/systemctl.log"
case "$*" in
    *show-environment*) exit 0 ;;
    *is-enabled*) exit 1 ;;
    *show*) echo "" ;;
esac
exit 0
"#;

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Home {
        let h = Home { dir: tempfile::tempdir().unwrap() };
        let bin = h.path().join("fakebin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("systemctl"), SYSTEMCTL).unwrap();
        chmod_x(&bin.join("systemctl"));
        // Settings and a preset from an earlier fxr.
        let cfg = h.path().join(".config/fxr");
        std::fs::create_dir_all(cfg.join("presets")).unwrap();
        std::fs::write(cfg.join("settings.toml"), "preset = \"Mine\"\npower = false\n").unwrap();
        std::fs::write(cfg.join("presets/mine.toml"), "name = \"Mine\"\n[effects]\nbass = 9.0\n").unwrap();
        h
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn run(&self, script: &Path, args: &[&str]) -> Output {
        let path = format!("{}:{}", self.path().join("fakebin").display(), std::env::var("PATH").unwrap());
        let out = Command::new("bash")
            .arg(script)
            .args(args)
            .env_clear()
            .env("HOME", self.path())
            .env("PATH", path)
            .env("FXR_SOCKET", self.path().join("fxr.sock")) // never the user's daemon
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{} {args:?} failed:\n{}{}",
            script.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    fn config_snapshot(&self) -> Vec<(PathBuf, String)> {
        let cfg = self.path().join(".config/fxr");
        let mut v: Vec<_> = walk(&cfg).into_iter().map(|p| (p.clone(), std::fs::read_to_string(&p).unwrap())).collect();
        v.sort();
        v
    }

    fn systemctl_calls(&self) -> String {
        std::fs::read_to_string(self.path().join("systemctl.log")).unwrap_or_default()
    }
}

fn chmod_x(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() { out.extend(walk(&p)) } else { out.push(p) }
    }
    out
}

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging").join(name)
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn install_upgrade_uninstall_keep_user_files() {
    let home = Home::new();
    let config = home.config_snapshot();
    let fxr = env!("CARGO_BIN_EXE_fxr");
    let local = home.path().join(".local");

    // ---- install ------------------------------------------------------------------------
    let out = text(&home.run(&script("install.sh"), &["--binary", fxr]));
    assert!(out.contains("Installing fxr"), "{out}");
    assert!(out.contains("(not enabled)") && out.contains("systemctl --user enable --now fxr"), "{out}");
    assert!(out.contains("not in your PATH"), "{out}");
    let bin = local.join("bin/fxr");
    let v = Command::new(&bin).arg("--version").output().unwrap();
    assert!(String::from_utf8_lossy(&v.stdout).starts_with("fxr "));
    let unit = std::fs::read_to_string(local.join("share/systemd/user/fxr.service")).unwrap();
    assert!(unit.contains(&format!("ExecStart={}/bin/fxr daemon", local.display())), "{unit}");
    assert!(unit.contains("RestartPreventExitStatus=73") && !unit.contains('@'), "{unit}");
    for doc in ["README.md", "CHANGELOG.md", "INSTALL.md", "TROUBLESHOOTING.md", "STATUS-BAR.md", "RELEASE.md"] {
        assert!(local.join("share/doc/fxr").join(doc).exists(), "{doc}");
    }
    assert!(local.join("share/licenses/fxr/LICENSE").exists());
    let manifest = local.join("share/fxr/installed-files");
    assert!(std::fs::read_to_string(&manifest).unwrap().contains(bin.to_str().unwrap()));
    assert_eq!(home.config_snapshot(), config, "install leaves settings and presets alone");

    // ---- upgrade: files the old version had but the new one does not are removed -------
    let stale = local.join("share/doc/fxr/OLD.md");
    std::fs::write(&stale, "old").unwrap();
    let mut m = std::fs::read_to_string(&manifest).unwrap();
    m = m.replacen("# fxr ", "# fxr 0.0.9\n# was ", 1);
    m.push_str(&format!("{}\n", stale.display()));
    std::fs::write(&manifest, m).unwrap();
    let out = text(&home.run(&script("install.sh"), &["--binary", fxr]));
    assert!(out.contains("Upgrading fxr 0.0.9 ->"), "{out}");
    assert!(!stale.exists(), "stale file removed");
    assert!(bin.exists());
    assert_eq!(home.config_snapshot(), config, "upgrade leaves settings and presets alone");

    // ---- uninstall ------------------------------------------------------------------------
    let out = text(&home.run(&local.join("share/fxr/uninstall.sh"), &[]));
    assert!(out.contains("fxr is uninstalled") && out.contains("still in"), "{out}");
    assert!(!bin.exists());
    assert!(!local.join("share/systemd/user/fxr.service").exists());
    assert!(!local.join("share/doc/fxr").exists() && !local.join("share/fxr").exists());
    assert_eq!(home.config_snapshot(), config, "uninstall leaves settings and presets alone");

    // Nothing was enabled, started, restarted, stopped or reloaded.
    let calls = home.systemctl_calls();
    for verb in ["enable", "start", "stop", "disable", "daemon-reload"] {
        assert!(!calls.split_whitespace().any(|w| w == verb || w == "--now"), "systemctl {verb} was called:\n{calls}");
    }
}

#[test]
fn purge_removes_user_files_only_when_asked() {
    let home = Home::new();
    let fxr = env!("CARGO_BIN_EXE_fxr");
    home.run(&script("install.sh"), &["--binary", fxr, "--no-service"]);
    let local = home.path().join(".local");
    assert!(!local.join("share/systemd/user/fxr.service").exists(), "--no-service");
    let out = text(&home.run(&local.join("share/fxr/uninstall.sh"), &["--purge", "--yes"]));
    assert!(out.contains("Deleted"), "{out}");
    assert!(!home.path().join(".config/fxr").exists());
}

#[test]
fn staged_install_for_distribution_packages() {
    let home = Home::new();
    let stage = home.path().join("stage");
    let fxr = env!("CARGO_BIN_EXE_fxr");
    let out = text(&home.run(&script("install.sh"), &["--binary", fxr, "--prefix", "/usr", "--destdir", stage.to_str().unwrap()]));
    assert!(out.contains("Installing fxr"), "{out}");
    assert!(stage.join("usr/bin/fxr").exists());
    let unit = std::fs::read_to_string(stage.join("usr/lib/systemd/user/fxr.service")).unwrap();
    assert!(unit.contains("ExecStart=/usr/bin/fxr daemon"), "{unit}");
    let manifest = std::fs::read_to_string(stage.join("usr/share/fxr/installed-files")).unwrap();
    assert!(manifest.lines().any(|l| l == "/usr/bin/fxr"), "manifest lists final paths:\n{manifest}");
    assert_eq!(home.systemctl_calls(), "", "a staged install never talks to systemd");
}

#[test]
fn a_tampered_manifest_cannot_delete_anything_else() {
    let home = Home::new();
    let config = home.config_snapshot();
    let fxr = env!("CARGO_BIN_EXE_fxr");
    home.run(&script("install.sh"), &["--binary", fxr]);
    let local = home.path().join(".local");
    let manifest = local.join("share/fxr/installed-files");
    let outside = home.path().join("important.txt");
    std::fs::write(&outside, "keep me").unwrap();
    let log = local.join("state/fxr/daemon.log");
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "log").unwrap();
    let mut m = std::fs::read_to_string(&manifest).unwrap();
    for victim in [
        home.path().join(".config/fxr/settings.toml"),
        home.path().join(".config/fxr/presets/mine.toml"),
        outside.clone(),
        log.clone(),
        local.join("bin/../../important.txt"),
    ] {
        m.push_str(&format!("{}\n", victim.display()));
    }
    std::fs::write(&manifest, m).unwrap();

    // An upgrade drops entries it no longer installs; none of these may go.
    let out = text(&home.run(&script("install.sh"), &["--binary", fxr]));
    assert!(out.contains("outside the installation"), "{out}");
    // Put the entries back for the uninstaller.
    let mut m = std::fs::read_to_string(&manifest).unwrap();
    m.push_str(&format!("{}\n{}\n{}\n", home.path().join(".config/fxr/settings.toml").display(), outside.display(), log.display()));
    std::fs::write(&manifest, m).unwrap();
    let out = text(&home.run(&local.join("share/fxr/uninstall.sh"), &[]));
    assert!(out.contains("not part of the installation"), "{out}");

    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep me");
    assert!(log.exists());
    assert_eq!(home.config_snapshot(), config);
    assert!(!local.join("bin/fxr").exists(), "the real files did go");
}

#[test]
fn purge_without_a_terminal_keeps_everything() {
    let home = Home::new();
    let config = home.config_snapshot();
    home.run(&script("install.sh"), &["--binary", env!("CARGO_BIN_EXE_fxr")]);
    // stdin is not a terminal (and empty): the question is answered "no".
    let out = text(&home.run(&home.path().join(".local/share/fxr/uninstall.sh"), &["--purge"]));
    assert!(out.contains("Kept them"), "{out}");
    assert_eq!(home.config_snapshot(), config);
}

#[test]
fn bad_options_are_refused() {
    let home = Home::new();
    let path = format!("{}:{}", home.path().join("fakebin").display(), std::env::var("PATH").unwrap());
    for args in [vec!["--prefix", "relative/dir"], vec!["--enable-service", "--no-service"], vec!["--bogus"]] {
        let out = Command::new("bash")
            .arg(script("install.sh"))
            .args(&args)
            .args(["--binary", env!("CARGO_BIN_EXE_fxr")])
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?} was accepted");
    }
    assert!(!home.path().join(".local/bin/fxr").exists());
}
