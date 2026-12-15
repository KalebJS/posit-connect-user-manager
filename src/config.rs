use crate::error::AppError;
use crate::ui::theme::ThemeVariant;
use crate::util::write_private;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Config {
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_access_path")]
    pub access_path: String,
    /// RFC3339 timestamp of the last successful users/content refresh.
    #[serde(default)]
    pub last_refresh: Option<String>,
    #[serde(default)]
    pub theme: ThemeVariant,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            api_key: String::new(),
            access_path: default_access_path(),
            last_refresh: None,
            theme: ThemeVariant::default(),
        }
    }
}

pub fn default_access_path() -> String {
    "~/.config/posit-access/access.json".to_string()
}

pub fn config_dir_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("posit-access")
}

impl Config {
    pub fn config_path() -> PathBuf {
        config_dir_path().join("config.toml")
    }

    pub fn load() -> Result<Self, AppError> {
        let path = Self::config_path();
        if !path.exists() {
            return Ok(Config::default());
        }
        let contents = std::fs::read_to_string(&path).map_err(AppError::Io)?;
        toml::from_str(&contents).map_err(|e| AppError::Toml(e.to_string()))
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), AppError> {
        let contents = toml::to_string_pretty(self).map_err(|e| AppError::Toml(e.to_string()))?;
        write_private(path, &contents).map_err(AppError::Io)?;
        Ok(())
    }

    pub fn is_configured(&self) -> bool {
        !self.server_url.trim().is_empty() && !self.api_key.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_has_expected_access_path() {
        let config = Config::default();
        assert_eq!(config.access_path, "~/.config/posit-access/access.json");
        assert!(!config.is_configured());
    }

    #[test]
    fn old_config_without_new_fields_gets_defaults() {
        let toml_str = r#"
server_url = "https://connect.example.com"
api_key = "abc123"
"#;
        let config: Config = toml::from_str(toml_str).unwrap();
        assert_eq!(config.access_path, default_access_path());
        assert!(config.last_refresh.is_none());
        assert!(config.is_configured());
    }

    #[test]
    fn config_roundtrip_preserves_fields() {
        let config = Config {
            server_url: "https://connect.example.com".into(),
            api_key: "secret".into(),
            access_path: "~/custom/access.json".into(),
            last_refresh: Some("2026-01-01T00:00:00Z".into()),
            theme: ThemeVariant::OneLight,
        };

        let text = toml::to_string_pretty(&config).unwrap();
        let restored: Config = toml::from_str(&text).unwrap();
        assert_eq!(restored.server_url, config.server_url);
        assert_eq!(restored.api_key, config.api_key);
        assert_eq!(restored.access_path, config.access_path);
        assert_eq!(restored.last_refresh, config.last_refresh);
        assert_eq!(restored.theme, ThemeVariant::OneLight);
    }

    #[test]
    fn is_configured_requires_both_fields() {
        let config = Config {
            server_url: "https://connect.example.com".into(),
            ..Config::default()
        };
        assert!(!config.is_configured());

        let config = Config {
            server_url: "https://connect.example.com".into(),
            api_key: "key".into(),
            ..Config::default()
        };
        assert!(config.is_configured());
    }

    #[test]
    fn config_dir_is_under_home_dot_config() {
        let path = config_dir_path();
        assert!(path.ends_with(".config/posit-access"));
    }
}
