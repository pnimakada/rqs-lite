use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rqs_lib::Visibility;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AppTheme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Visibility mode advertised to nearby peers over mDNS.
    pub visibility: Visibility,
    /// When true, incoming transfers are accepted without prompting.
    pub auto_accept: bool,
    /// Optional override for received files. When unset, uses `<exe_dir>/downloads`.
    pub download_path: Option<PathBuf>,
    /// Optional fixed TCP port for inbound transfers.
    pub port: Option<u32>,
    /// Optional advertised display name; falls back to the hostname.
    pub device_name: Option<String>,
    /// Launch automatically when the user signs in.
    pub autostart: bool,
    /// Start hidden in the system tray instead of showing the main window.
    pub start_minimized: bool,
    /// Keep running in the tray when the main window is closed.
    pub close_to_tray: bool,
    /// Register an Explorer context menu entry ("Send with rqs-lite").
    pub shell_context_menu: bool,
    /// Alert when a nearby device is sharing over BLE while hidden.
    pub nearby_alerts: bool,
    /// UI color theme preference.
    pub theme: AppTheme,
    /// Optional log filter override (e.g. `"info"`, `"debug"`).
    pub log_level: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            visibility: Visibility::Visible,
            auto_accept: false,
            download_path: None,
            port: None,
            device_name: None,
            autostart: false,
            start_minimized: false,
            close_to_tray: true,
            shell_context_menu: true,
            nearby_alerts: true,
            theme: AppTheme::System,
            log_level: None,
        }
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(contents) => match serde_json::from_str::<serde_json::Value>(&contents) {
                Ok(mut value) => {
                    let legacy_visible = value.as_object().and_then(|obj| {
                        if obj.contains_key("visibility") {
                            None
                        } else {
                            obj.get("visible").and_then(serde_json::Value::as_bool)
                        }
                    });

                    if let Some(obj) = value.as_object_mut() {
                        if let Some(visible) = legacy_visible {
                            let vis = if visible {
                                Visibility::Visible
                            } else {
                                Visibility::Invisible
                            };
                            if let Ok(vis_val) = serde_json::to_value(vis) {
                                obj.insert("visibility".to_string(), vis_val);
                            }
                        }
                    }

                    match serde_json::from_value::<Self>(value) {
                        Ok(cfg) => cfg,
                        Err(e) => {
                            log::warn!("Invalid config at {}: {e}; using defaults", path.display());
                            Self::default()
                        }
                    }
                }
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
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("creating config directory {}", parent.display()))?;
            }
        }

        let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
        if fs::write(&tmp_path, &json).is_ok() {
            match fs::rename(&tmp_path, path) {
                Ok(()) => return Ok(()),
                Err(rename_err) => {
                    log::debug!(
                        "Atomic rename {} -> {} failed ({rename_err}); falling back to direct write",
                        tmp_path.display(),
                        path.display()
                    );
                    if let Err(rm_err) = fs::remove_file(&tmp_path) {
                        log::debug!(
                            "Could not remove temporary config {}: {rm_err}",
                            tmp_path.display()
                        );
                    }
                }
            }
        }

        fs::write(path, json).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    pub fn resolved_download_dir(&self, base_dir: &Path) -> PathBuf {
        self.download_path
            .clone()
            .unwrap_or_else(|| base_dir.join("downloads"))
    }

    /// Resets `Temporarily` to `Invisible` on startup so a temporary session
    /// never persists as permanently discoverable across restarts.
    pub fn startup_visibility(&self) -> Visibility {
        match self.visibility {
            Visibility::Temporarily => Visibility::Invisible,
            other => other,
        }
    }

    #[cfg(test)]
    pub fn visibility_index(&self) -> usize {
        match self.visibility {
            Visibility::Visible => 0,
            Visibility::Temporarily => 1,
            Visibility::Invisible => 2,
        }
    }

    #[cfg(test)]
    pub fn visibility_from_index(idx: usize) -> Visibility {
        match idx {
            0 => Visibility::Visible,
            1 => Visibility::Temporarily,
            _ => Visibility::Invisible,
        }
    }

    pub fn parse_port(input: &str) -> Result<Option<u32>, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let port = trimmed.parse::<u32>().map_err(|_| {
            format!("Invalid port '{trimmed}': expected a number between 1 and 65535")
        })?;
        if (1..=65535).contains(&port) {
            Ok(Some(port))
        } else {
            Err(format!("Invalid port {port}: must be between 1 and 65535"))
        }
    }

    pub fn effective_device_name(&self) -> String {
        if let Some(name) = self.device_name.as_deref() {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        rqs_lib::device_name()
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

pub fn log_path(base_dir: &Path) -> PathBuf {
    base_dir.join("rqs-lite.log")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "rqs-lite-config-{name}-{}-{id}",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_match_contract() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.visibility, Visibility::Visible);
        assert!(!cfg.auto_accept);
        assert_eq!(cfg.download_path, None);
        assert_eq!(cfg.port, None);
        assert_eq!(cfg.device_name, None);
        assert!(!cfg.autostart);
        assert!(!cfg.start_minimized);
        assert!(cfg.close_to_tray);
        assert!(cfg.shell_context_menu);
        assert!(cfg.nearby_alerts);
        assert_eq!(cfg.theme, AppTheme::System);
        assert_eq!(cfg.log_level, None);
    }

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
    fn visibility_index_roundtrip() {
        let mut cfg = AppConfig::default();
        for (idx, vis) in [
            (0, Visibility::Visible),
            (1, Visibility::Temporarily),
            (2, Visibility::Invisible),
        ] {
            cfg.visibility = vis;
            assert_eq!(cfg.visibility_index(), idx);
            assert_eq!(AppConfig::visibility_from_index(idx), vis);
        }
        assert_eq!(AppConfig::visibility_from_index(99), Visibility::Invisible);
    }

    #[test]
    fn startup_visibility_resets_temporarily() {
        let mut cfg = AppConfig {
            visibility: Visibility::Visible,
            ..Default::default()
        };
        assert_eq!(cfg.startup_visibility(), Visibility::Visible);

        cfg.visibility = Visibility::Invisible;
        assert_eq!(cfg.startup_visibility(), Visibility::Invisible);

        cfg.visibility = Visibility::Temporarily;
        assert_eq!(cfg.startup_visibility(), Visibility::Invisible);
    }

    #[test]
    fn parse_port_handles_valid_and_invalid_inputs() {
        assert_eq!(AppConfig::parse_port(""), Ok(None));
        assert_eq!(AppConfig::parse_port("   "), Ok(None));
        assert_eq!(AppConfig::parse_port("1"), Ok(Some(1)));
        assert_eq!(AppConfig::parse_port(" 53317 "), Ok(Some(53317)));
        assert_eq!(AppConfig::parse_port("65535"), Ok(Some(65535)));

        assert!(AppConfig::parse_port("0").is_err());
        assert!(AppConfig::parse_port("65536").is_err());
        assert!(AppConfig::parse_port("-1").is_err());
        assert!(AppConfig::parse_port("abc").is_err());
    }

    #[test]
    fn effective_device_name_trims_and_falls_back() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.effective_device_name(), rqs_lib::device_name());

        cfg.device_name = Some("   ".to_string());
        assert_eq!(cfg.effective_device_name(), rqs_lib::device_name());

        cfg.device_name = Some("  Desk PC  ".to_string());
        assert_eq!(cfg.effective_device_name(), "Desk PC");
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = temp_dir("roundtrip");
        let path = config_path(&dir);
        let original = AppConfig {
            visibility: Visibility::Temporarily,
            auto_accept: true,
            download_path: Some(PathBuf::from("custom_dl")),
            port: Some(12345),
            device_name: Some("My PC".to_string()),
            autostart: true,
            start_minimized: true,
            close_to_tray: false,
            shell_context_menu: false,
            nearby_alerts: false,
            theme: AppTheme::Dark,
            log_level: Some("debug".to_string()),
        };

        original.save(&path).expect("save config");
        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.visibility, original.visibility);
        assert_eq!(loaded.auto_accept, original.auto_accept);
        assert_eq!(loaded.download_path, original.download_path);
        assert_eq!(loaded.port, original.port);
        assert_eq!(loaded.device_name, original.device_name);
        assert_eq!(loaded.autostart, original.autostart);
        assert_eq!(loaded.start_minimized, original.start_minimized);
        assert_eq!(loaded.close_to_tray, original.close_to_tray);
        assert_eq!(loaded.shell_context_menu, original.shell_context_menu);
        assert_eq!(loaded.nearby_alerts, original.nearby_alerts);
        assert_eq!(loaded.theme, original.theme);
        assert_eq!(loaded.log_level, original.log_level);

        // Also verify Light theme roundtrip.
        let light_cfg = AppConfig {
            theme: AppTheme::Light,
            ..Default::default()
        };
        light_cfg.save(&path).expect("save light config");
        assert_eq!(AppConfig::load(&path).theme, AppTheme::Light);

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }

    #[test]
    fn load_migrates_legacy_visible_bool() {
        let dir = temp_dir("migrate-false");
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = config_path(&dir);

        fs::write(&path, r#"{"visible": false, "auto_accept": true}"#).expect("write legacy");
        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.visibility, Visibility::Invisible);
        assert!(loaded.auto_accept);
        assert!(loaded.close_to_tray);
        assert!(loaded.shell_context_menu);
        assert!(loaded.nearby_alerts);
        assert_eq!(loaded.theme, AppTheme::System);

        fs::write(&path, r#"{"visible": true}"#).expect("write legacy true");
        let loaded_true = AppConfig::load(&path);
        assert_eq!(loaded_true.visibility, Visibility::Visible);

        // Explicit `visibility` takes precedence over legacy `visible`.
        fs::write(&path, r#"{"visible": false, "visibility": "Temporarily"}"#)
            .expect("write mixed");
        let loaded_mixed = AppConfig::load(&path);
        assert_eq!(loaded_mixed.visibility, Visibility::Temporarily);

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }

    #[test]
    fn load_creates_default_file_when_missing() {
        let dir = temp_dir("create-default");
        let path = config_path(&dir);
        assert!(!path.exists());

        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.visibility, Visibility::Visible);
        assert!(loaded.shell_context_menu);
        assert!(loaded.nearby_alerts);
        assert_eq!(loaded.theme, AppTheme::System);
        assert!(path.exists());

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }

    #[test]
    fn load_falls_back_to_default_on_invalid_json() {
        let dir = temp_dir("invalid-json");
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = config_path(&dir);
        fs::write(&path, "{not valid json").expect("write invalid json");

        let loaded = AppConfig::load(&path);
        assert_eq!(loaded.visibility, Visibility::Visible);
        assert!(!loaded.auto_accept);
        assert!(loaded.close_to_tray);
        assert!(loaded.shell_context_menu);
        assert!(loaded.nearby_alerts);
        assert_eq!(loaded.theme, AppTheme::System);

        fs::remove_dir_all(&dir).expect("clean up temp dir");
    }

    #[test]
    fn log_path_joins_filename() {
        let base = PathBuf::from("portable_root");
        assert_eq!(log_path(&base), base.join("rqs-lite.log"));
    }
}
