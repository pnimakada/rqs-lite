use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rqs_lib::Visibility;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Whether the device advertises as visible to everyone or stays hidden.
    pub visible: bool,
    /// When true, incoming transfers are accepted without prompting.
    pub auto_accept: bool,
    /// Optional override for received files. When unset, uses `<exe_dir>/downloads`.
    pub download_path: Option<PathBuf>,
    /// Optional fixed TCP port for inbound transfers.
    pub port: Option<u32>,
    /// Optional advertised display name; falls back to the hostname.
    pub device_name: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            visible: true,
            auto_accept: false,
            download_path: None,
            port: None,
            device_name: None,
        }
    }
}

impl AppConfig {
    pub fn visibility(&self) -> Visibility {
        if self.visible {
            Visibility::Visible
        } else {
            Visibility::Invisible
        }
    }

    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(contents) => match serde_json::from_str(&contents) {
                Ok(cfg) => cfg,
                Err(e) => {
                    log::warn!("Invalid config at {}: {e}; using defaults", path.display());
                    Self::default()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Self::default();
                if let Err(save_err) = cfg.save(path) {
                    log::warn!(
                        "Could not write default config at {}: {save_err}",
                        path.display()
                    );
                }
                cfg
            }
            Err(e) => {
                log::warn!(
                    "Could not read config at {}: {e}; using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self).context("serializing config.json")?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating config directory {}", parent.display()))?;
        }
        fs::write(path, json).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    pub fn resolved_download_dir(&self, base_dir: &Path) -> PathBuf {
        self.download_path
            .clone()
            .unwrap_or_else(|| base_dir.join("downloads"))
    }
}

/// Directory containing the running executable, used so config and received
/// files stay portable alongside the binary instead of in `%APPDATA%` or
/// `%USERPROFILE%`.
pub fn portable_base_dir() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("locating current executable")?;
    let dir = exe
        .parent()
        .context("executable path has no parent directory")?;
    Ok(dir.to_path_buf())
}

pub fn config_path(base_dir: &Path) -> PathBuf {
    base_dir.join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_download_dir_is_relative_to_base_dir() {
        let cfg = AppConfig::default();
        let base = PathBuf::from("portable_root");
        assert_eq!(
            cfg.resolved_download_dir(&base),
            PathBuf::from("portable_root").join("downloads")
        );
    }

    #[test]
    fn visibility_maps_from_visible_flag() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.visibility(), Visibility::Visible);
        cfg.visible = false;
        assert_eq!(cfg.visibility(), Visibility::Invisible);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rqs-lite-test-{}", std::process::id()));
        let path = config_path(&dir);
        let original = AppConfig {
            visible: false,
            auto_accept: true,
            download_path: Some(PathBuf::from("custom_dl")),
            port: Some(12345),
            device_name: Some("My PC".to_string()),
        };

        original.save(&path).expect("save config");
        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.visible, original.visible);
        assert_eq!(loaded.auto_accept, original.auto_accept);
        assert_eq!(loaded.download_path, original.download_path);
        assert_eq!(loaded.port, original.port);
        assert_eq!(loaded.device_name, original.device_name);

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }
}
