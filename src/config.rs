// spec §4: Configuration & Storage Paths.
// config.toml lives in the standard OS config directory; pat.db defaults to the
// standard OS data directory. Both `pat` and `pat server` resolve via this module.
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

pub const RESERVED_CATEGORIES: [&str; 2] = ["start", "end"];
pub const DEFAULT_CATEGORIES: [&str; 5] = ["work", "call", "meeting", "break", "gym"];

/// A reusable logging preset: fixed category + participants (and an optional
/// default description), offered as the first screen of the main TUI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Template {
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub participants: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Override for pat.db location; None = OS default data directory.
    pub db_path: Option<PathBuf>,
    pub categories: Vec<String>,
    #[serde(default)]
    pub templates: Vec<Template>,
    pub port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            db_path: None,
            categories: DEFAULT_CATEGORIES.iter().map(|s| s.to_string()).collect(),
            templates: Vec::new(),
            port: 3000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_file: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    /// Linux:   ~/.config/pat/config.toml            + ~/.local/share/pat
    /// macOS:   ~/Library/Application Support/pat/…  (config_dir == data_dir)
    /// Windows: %APPDATA%\pat\config.toml            + %APPDATA%\pat
    pub fn new() -> Result<Self> {
        let dirs = ProjectDirs::from("", "", "pat")
            .context("could not resolve OS config/data directories")?;
        Ok(Self {
            config_file: dirs.config_dir().join("config.toml"),
            data_dir: dirs.data_dir().to_path_buf(),
        })
    }
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Self> {
        if !paths.config_file.exists() {
            return Ok(Config::default());
        }
        let text = fs::read_to_string(&paths.config_file)
            .with_context(|| format!("reading {}", paths.config_file.display()))?;
        let cfg: Config = toml::from_str(&text).context("parsing config.toml")?;
        Ok(cfg)
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        if let Some(parent) = paths.config_file.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)?;
        fs::write(&paths.config_file, text)?;
        Ok(())
    }

    /// Resolved location of pat.db (spec §4 Runtime Resolution).
    pub fn db_path(&self, paths: &Paths) -> PathBuf {
        self.db_path
            .clone()
            .unwrap_or_else(|| paths.data_dir.join("pat.db"))
    }

    /// Categories shown in the main TUI: user categories + built-in "end" (spec §3.B.1).
    /// "start" never appears — it is an internal marker (D4), not a selectable category.
    pub fn selectable_categories(&self) -> Vec<String> {
        let mut v = self.categories.clone();
        v.push("end".to_string());
        v
    }
}

/// Validation for template creation: name non-empty + unique, category
/// non-empty and not system-reserved.
pub fn validate_template(cfg: &Config, name: &str, category: &str) -> Result<(), String> {
    let n = name.trim();
    let c = category.trim();
    if n.is_empty() {
        return Err("Template name cannot be empty".to_string());
    }
    if c.is_empty() {
        return Err("Template category cannot be empty".to_string());
    }
    if RESERVED_CATEGORIES.contains(&c) {
        return Err(format!("'{c}' is system-reserved and cannot be used"));
    }
    if cfg.templates.iter().any(|t| t.name == n) {
        return Err(format!("'{n}' already exists"));
    }
    Ok(())
}

/// spec §3.C: validation for setup category edits.
pub fn validate_new_category(cfg: &Config, name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Category name cannot be empty".to_string());
    }
    if RESERVED_CATEGORIES.contains(&n) {
        return Err(format!("'{n}' is system-reserved and cannot be used"));
    }
    if cfg.categories.iter().any(|c| c == n) {
        return Err(format!("'{n}' already exists"));
    }
    Ok(())
}

/// spec §3.C: move an existing database to a new folder (cross-device safe).
pub fn move_database(from: &Path, to: &Path) -> Result<()> {
    if !from.exists() {
        anyhow::bail!("no database at {}", from.display());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            // cross-device fallback: copy then delete
            fs::copy(from, to).with_context(|| {
                format!("copying {} -> {}", from.display(), to.display())
            })?;
            fs::remove_file(from).with_context(|| format!("removing old db {}", from.display()))?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_serializable() {
        // spec §4: config round-trips through toml
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.categories, cfg.categories);
        assert_eq!(back.port, 3000);
        assert!(back.db_path.is_none());
    }

    #[test]
    fn load_missing_file_returns_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
        };
        let cfg = Config::load(&paths).unwrap();
        assert_eq!(cfg.categories, DEFAULT_CATEGORIES.to_vec());
    }

    #[test]
    fn db_path_override_and_default() {
        // spec §4: default = data dir; config override wins
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
        };
        let cfg = Config::default();
        assert_eq!(cfg.db_path(&paths), paths.data_dir.join("pat.db"));
        let cfg2 = Config {
            db_path: Some(PathBuf::from("/tmp/custom/pat.db")),
            ..Default::default()
        };
        assert_eq!(cfg2.db_path(&paths), PathBuf::from("/tmp/custom/pat.db"));
    }

    #[test]
    fn selectable_appends_end_only() {
        // spec §3.B.1: user categories + built-in end; start never selectable
        let cfg = Config::default();
        let sel = cfg.selectable_categories();
        assert_eq!(sel.last().unwrap(), "end");
        assert!(!sel.contains(&"start".to_string()));
        assert!(sel.contains(&"work".to_string()));
    }

    #[test]
    fn template_roundtrip_and_validation() {
        let cfg = Config {
            templates: vec![Template {
                name: "standup".into(),
                category: "call".into(),
                participants: "Alice".into(),
                description: String::new(),
            }],
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.templates.len(), 1);
        assert_eq!(back.templates[0].name, "standup");
        assert_eq!(back.templates[0].participants, "Alice");
        // validation: duplicate name, empty name, reserved category
        assert!(validate_template(&cfg, "standup", "call").is_err());
        assert!(validate_template(&cfg, "", "call").is_err());
        assert!(validate_template(&cfg, "retro", "end").is_err());
        assert!(validate_template(&cfg, "retro", "work").is_ok());
    }

    #[test]
    fn default_config_has_no_templates() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config_file: dir.path().join("config.toml"),
            data_dir: dir.path().to_path_buf(),
        };
        let cfg = Config::load(&paths).unwrap();
        assert!(cfg.templates.is_empty());
    }

    #[test]
    fn reserved_categories_rejected() {
        // spec §3.C: start/end are system-reserved
        let cfg = Config::default();
        assert!(validate_new_category(&cfg, "start").is_err());
        assert!(validate_new_category(&cfg, "end").is_err());
        assert!(validate_new_category(&cfg, "work").is_err()); // duplicate
        assert!(validate_new_category(&cfg, "").is_err());
        assert!(validate_new_category(&cfg, "study").is_ok());
    }

    #[test]
    fn moves_file_and_creates_target_dir() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old/pat.db");
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::write(&old, b"sqlite").unwrap();
        let new = dir.path().join("new/place/pat.db");
        move_database(&old, &new).unwrap();
        assert!(!old.exists());
        assert_eq!(fs::read(&new).unwrap(), b"sqlite");
    }

    #[test]
    fn missing_source_is_error() {
        let dir = tempfile::tempdir().unwrap();
        let r = move_database(&dir.path().join("nope.db"), &dir.path().join("x.db"));
        assert!(r.is_err());
    }
}
