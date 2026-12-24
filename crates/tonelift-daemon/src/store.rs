// Copyright (C) 2026  Tonelift contributors. AGPL-3.0-or-later.
//
// Files the daemon keeps between runs, in TOML:
//
//   settings.toml        the last state: sound, preset, power, output device, channels
//   presets/<name>.toml  user presets: effects and EQ, like FxSound's presets
//
// Writes go to a temporary file that is then renamed over the old one, so a crash never
// leaves half a file. A file that cannot be read is set aside (".bad") and replaced by
// defaults rather than stopping the daemon.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tonelift_dsp::Settings;
use tonelift_dsp::preset::{self, Preset};
use serde::{Deserialize, Serialize};

use crate::protocol::{Effects, Equalizer, PresetInfo, Sound};

/// What settings.toml holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub version: u32,
    pub preset: String,
    /// System audio goes through Tonelift.
    pub power: bool,
    /// The device the user chose (Tonelift falls back to another while it is missing).
    pub output: Option<String>,
    /// Forced sink channel count; absent follows the device.
    pub channels: Option<usize>,
    pub sound: Sound,
}

impl Default for Saved {
    fn default() -> Self {
        let general = &builtin()[0];
        Saved {
            version: 1,
            preset: general.name.clone(),
            power: true,
            output: None,
            channels: None,
            sound: Sound::from(&general.settings),
        }
    }
}

/// A user preset file. Like FxSound's presets it holds effects and EQ only: loading it
/// keeps master gain, balance and volume leveling.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct PresetFile {
    name: String,
    #[serde(default)]
    effects: Effects,
    #[serde(default)]
    eq: Equalizer,
}

pub struct Store {
    dir: PathBuf,
    /// settings.toml is broken and could not be set aside: never write over it.
    frozen: std::sync::atomic::AtomicBool,
}

/// Longest preset name accepted.
pub const MAX_PRESET_NAME: usize = 64;

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into(), frozen: Default::default() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.toml")
    }

    pub fn presets_dir(&self) -> PathBuf {
        self.dir.join("presets")
    }

    /// The saved state, or defaults if there is none. A broken file is renamed to
    /// settings.toml.bad; the second value then says what was wrong.
    pub fn load(&self) -> (Saved, Option<String>) {
        let path = self.settings_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Saved::default(), None),
            Err(e) => return (Saved::default(), Some(format!("cannot read {}: {e}", path.display()))),
        };
        let parsed = toml::from_str::<Saved>(&text)
            .map_err(|e| e.to_string())
            .and_then(|s| s.sound.to_settings().map(|_| s));
        match parsed {
            Ok(s) => (s, None),
            Err(e) => {
                // Set aside, never deleted; an earlier .bad is not overwritten.
                let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let mut bad = path.with_extension("toml.bad");
                if bad.exists() {
                    bad = path.with_extension(format!("toml.bad-{secs}"));
                }
                if let Err(re) = std::fs::rename(&path, &bad) {
                    // Could not move it: leave it in place, untouched, and do not save over it.
                    self.frozen.store(true, std::sync::atomic::Ordering::Relaxed);
                    return (Saved::default(), Some(format!("{} is invalid ({e}) and could not be moved ({re})", path.display())));
                }
                (Saved::default(), Some(format!("{} is invalid ({e}); moved it to {}", path.display(), bad.display())))
            }
        }
    }

    pub fn save(&self, saved: &Saved) -> Result<()> {
        if self.frozen.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("not saving: {} is invalid and was left as it was", self.settings_path().display());
        }
        let text = toml::to_string(saved).context("cannot encode settings")?;
        write_atomic(&self.settings_path(), &text)
    }

    /// The user's presets, sorted by name. Unreadable files are skipped and reported.
    pub fn user_presets(&self) -> (Vec<Preset>, Vec<String>) {
        let mut presets = Vec::new();
        let mut problems = Vec::new();
        let Ok(entries) = std::fs::read_dir(self.presets_dir()) else { return (presets, problems) };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "toml") {
                continue;
            }
            let read = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|t| toml::from_str::<PresetFile>(&t).map_err(|e| e.to_string()))
                .and_then(|f| {
                    let sound = Sound { effects: f.effects, eq: f.eq, ..Sound::default() };
                    let settings = sound.to_settings()?;
                    check_name(&f.name).map_err(|e| e.to_string())?;
                    Ok(Preset { name: f.name, settings })
                });
            match read {
                Ok(p) => presets.push(p),
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
        presets.sort_by_key(|p| p.name.to_lowercase());
        presets.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
        (presets, problems)
    }

    /// Built-in presets, then the user's.
    pub fn all_presets(&self) -> Vec<Preset> {
        let mut all = builtin().to_vec();
        let (user, _) = self.user_presets();
        all.extend(user.into_iter().filter(|u| !is_builtin(&u.name)));
        all
    }

    pub fn preset_infos(&self) -> Vec<PresetInfo> {
        self.all_presets()
            .into_iter()
            .map(|p| PresetInfo { builtin: is_builtin(&p.name), sound: Sound::from(&p.settings), name: p.name })
            .collect()
    }

    /// Finds a preset by name, ignoring case.
    pub fn find_preset(&self, name: &str) -> Option<Preset> {
        self.all_presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Saves the effects and EQ of `settings` as a user preset, replacing one of the same
    /// name. Returns the file written.
    pub fn save_preset(&self, name: &str, settings: &Settings) -> Result<PathBuf> {
        let name = name.trim();
        check_name(name)?;
        if is_builtin(name) {
            bail!("{name:?} is a built-in preset; choose another name");
        }
        // Replace an existing preset with that name, whatever its file is called. Otherwise
        // use a new file: different names can give the same file name.
        let path = self.preset_file(name).unwrap_or_else(|| self.free_file(name));
        let sound = Sound::from(settings);
        let file = PresetFile { name: name.to_string(), effects: sound.effects, eq: sound.eq };
        write_atomic(&path, &toml::to_string(&file).context("cannot encode preset")?)?;
        Ok(path)
    }

    /// A file for a new preset: "late-night.toml", or "late-night-2.toml" and so on if that
    /// is taken (by another preset, or by a file Tonelift cannot read).
    fn free_file(&self, name: &str) -> PathBuf {
        let stem = file_stem(name);
        let taken = |p: &PathBuf| p.symlink_metadata().is_ok();
        std::iter::once(format!("{stem}.toml"))
            .chain((2u32..).map(|n| format!("{stem}-{n}.toml")))
            .map(|f| self.presets_dir().join(f))
            .find(|p| !taken(p))
            .expect("some number is free")
    }

    /// One of the user's presets has this name (ignoring case).
    pub fn user_preset_exists(&self, name: &str) -> bool {
        self.preset_file(name.trim()).is_some()
    }

    pub fn delete_preset(&self, name: &str) -> Result<()> {
        if is_builtin(name) {
            bail!("{name:?} is a built-in preset and cannot be deleted");
        }
        let path = self.preset_file(name).with_context(|| format!("no user preset named {name:?}"))?;
        std::fs::remove_file(&path).with_context(|| format!("cannot delete {}", path.display()))
    }

    /// The file holding the user preset `name`.
    fn preset_file(&self, name: &str) -> Option<PathBuf> {
        let entries = std::fs::read_dir(self.presets_dir()).ok()?;
        entries.flatten().map(|e| e.path()).find(|path| {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|t| toml::from_str::<PresetFile>(&t).ok())
                .is_some_and(|f| f.name.eq_ignore_ascii_case(name))
        })
    }
}

/// FxSound's presets, parsed once.
fn builtin() -> &'static [Preset] {
    static BUILTIN: std::sync::OnceLock<Vec<Preset>> = std::sync::OnceLock::new();
    BUILTIN.get_or_init(preset::builtin)
}

pub fn is_builtin(name: &str) -> bool {
    builtin().iter().any(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        bail!("a preset needs a name");
    }
    if name.chars().count() > MAX_PRESET_NAME {
        bail!("preset names are at most {MAX_PRESET_NAME} characters");
    }
    if name.chars().any(char::is_control) {
        bail!("preset names cannot contain control characters");
    }
    Ok(())
}

/// Longest file name stem, in bytes: file systems allow 255 for the whole name.
const MAX_STEM: usize = 200;

/// A safe file name for a preset, without the extension: "Late Night!" -> "late-night".
/// Several names can give the same one.
fn file_stem(name: &str) -> String {
    let mut s = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if s.len() + c.len_utf8() > MAX_STEM {
            break;
        }
        if c.is_alphanumeric() {
            s.push(c);
        } else if !s.ends_with('-') {
            s.push('-');
        }
    }
    let s = s.trim_matches('-');
    if s.is_empty() { "preset".into() } else { s.into() }
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let dir = path.parent().context("path has no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let tmp = dir.join(format!(".{}.tmp-{}", path.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    // Keep the permissions the user gave the file (say, 0600).
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        assert_eq!(store.load(), (Saved::default(), None));
        let mut saved = Saved { output: Some("hdmi".into()), channels: Some(6), power: false, ..Saved::default() };
        saved.sound.effects.bass = 7.0;
        saved.sound.eq = Sound::from(&{
            let mut s = Settings::default();
            s.set_num_bands(31);
            s.gains[30] = -4.0;
            s
        })
        .eq;
        store.save(&saved).unwrap();
        assert_eq!(store.load(), (saved, None));

        std::fs::write(store.settings_path(), "sound = 3").unwrap();
        let (s, problem) = store.load();
        assert_eq!(s, Saved::default());
        assert!(problem.unwrap().contains("invalid"));
        assert!(dir.path().join("settings.toml.bad").exists());
        // A second broken file does not replace the first one set aside.
        std::fs::write(store.settings_path(), "sound = 4").unwrap();
        store.load();
        let bad: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("settings.toml.bad"))
            .collect();
        assert_eq!(bad.len(), 2);
        assert_eq!(std::fs::read_to_string(dir.path().join("settings.toml.bad")).unwrap(), "sound = 3");
    }

    #[test]
    fn rewriting_keeps_the_users_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        store.save(&Saved::default()).unwrap();
        std::fs::set_permissions(store.settings_path(), std::fs::Permissions::from_mode(0o600)).unwrap();
        store.save(&Saved { power: false, ..Saved::default() }).unwrap();
        let mode = std::fs::metadata(store.settings_path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_broken_file_that_cannot_be_moved_is_never_overwritten() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        std::fs::write(store.settings_path(), "sound = 3").unwrap();
        // A read-only folder: the file can be read but not renamed.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let (_, problem) = store.load();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(problem.unwrap().contains("could not be moved"));
        assert!(store.save(&Saved::default()).is_err());
        assert_eq!(std::fs::read_to_string(store.settings_path()).unwrap(), "sound = 3");
    }

    #[test]
    fn presets_with_similar_names_keep_their_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let with_bass = |bass| Settings { bass, ..Settings::default() };
        let names = ["Late Night", "Late Night!", "late-night", "!!!", "???"];
        for (i, name) in names.iter().enumerate() {
            store.save_preset(name, &with_bass(i as f64 + 1.0)).unwrap();
        }
        // A file Tonelift cannot read is not replaced either.
        let broken = store.presets_dir().join("mine.toml");
        std::fs::write(&broken, "not a preset").unwrap();
        store.save_preset("Mine", &with_bass(9.0)).unwrap();
        assert_eq!(std::fs::read_to_string(&broken).unwrap(), "not a preset");
        // Saving one again replaces that one only.
        store.save_preset("LATE NIGHT!", &with_bass(8.0)).unwrap();
        let bass = |n: &str| store.find_preset(n).unwrap().settings.bass;
        assert_eq!(names.map(bass), [1.0, 8.0, 3.0, 4.0, 5.0]);
        store.delete_preset("Late Night").unwrap();
        assert_eq!(bass("Late Night!"), 8.0);
        // The longest name, in letters of four bytes.
        let long = "\u{20000}".repeat(MAX_PRESET_NAME);
        store.save_preset(&long, &with_bass(7.0)).unwrap();
        assert_eq!(bass(&long), 7.0);
    }

    #[test]
    fn user_presets() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let mut s = preset::builtin()[1].settings.clone();
        s.bass = 9.0;
        s.master_gain_db = 5.0;
        let path = store.save_preset("Late Night!", &s).unwrap();
        assert_eq!(path.file_name().unwrap(), "late-night.toml");
        let p = store.find_preset("late night!").unwrap();
        assert_eq!(p.settings.bass, 9.0);
        assert_eq!(p.settings.master_gain_db, 0.0, "presets do not carry the global controls");
        // Saving again under the same name (any case) replaces it.
        s.bass = 2.0;
        store.save_preset("LATE NIGHT!", &s).unwrap();
        let (user, problems) = store.user_presets();
        assert_eq!((user.len(), problems.len()), (1, 0));
        assert_eq!(user[0].settings.bass, 2.0);
        assert!(store.save_preset("Music", &s).is_err());
        assert!(store.save_preset("  ", &s).is_err());
        assert!(store.delete_preset("Music").is_err());
        assert_eq!(store.all_presets().len(), 13);

        std::fs::write(store.presets_dir().join("broken.toml"), "name = 1").unwrap();
        assert_eq!(store.user_presets().1.len(), 1);
        store.delete_preset("late night!").unwrap();
        assert!(store.find_preset("Late Night!").is_none());
        assert!(store.delete_preset("Late Night!").is_err());
    }
}
