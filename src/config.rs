//! Configuration loading, persistence, and URL helpers.

use std::env;
use std::fmt;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::error::Error;

/// Default production Amendable API base URL.
pub const DEFAULT_API_URL: &str = "https://api.amendable.io";
/// Default production Amendable website and Git HTTPS base URL.
pub const DEFAULT_APP_URL: &str = "https://amendable.io";
/// Internal staging Amendable API base URL.
pub const STAGING_API_URL: &str = "https://stage.api.amendable.io";
/// Internal staging Amendable website and Git HTTPS base URL.
pub const STAGING_APP_URL: &str = "https://stage.amendable.io";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FileConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    api_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<String>,
}

/// Resolved CLI configuration loaded from environment variables and `config.toml`.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// Base URL for the Amendable HTTP API.
    pub api_url: String,
    /// Base URL for the Amendable website and Git HTTPS endpoints.
    pub app_url: String,
    /// Access token used for Bearer API authentication and Git HTTPS pushes/pulls.
    pub token: Option<String>,
    /// Cached Amendable username, used as the default repository owner.
    pub username: Option<String>,
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Config>();
};

impl Default for Config {
    fn default() -> Self {
        Self {
            api_url: DEFAULT_API_URL.to_string(),
            app_url: DEFAULT_APP_URL.to_string(),
            token: None,
            username: None,
        }
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("api_url", &self.api_url)
            .field("app_url", &self.app_url)
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("username", &self.username)
            .finish()
    }
}

impl Config {
    /// Loads configuration from `config.toml` and overlays `AMENDABLE_*` environment variables.
    ///
    /// # Errors
    ///
    /// Returns an error if the config file exists but cannot be read or parsed as TOML.
    pub fn load() -> Result<Self, Error> {
        let path = config_path();
        Self::load_from(&path, |key| env::var(key).ok())
    }

    /// Loads configuration and overrides both API and app hosts with staging endpoints.
    ///
    /// # Errors
    ///
    /// Returns an error if the config file exists but cannot be read or parsed as TOML.
    pub fn load_staging() -> Result<Self, Error> {
        let mut cfg = Self::load()?;
        cfg.use_staging();
        Ok(cfg)
    }

    fn load_from(path: &Path, lookup_env: impl Fn(&str) -> Option<String>) -> Result<Self, Error> {
        let data = if path.is_file() {
            let text = fs::read_to_string(path)?;
            toml::from_str(&text)?
        } else {
            FileConfig::default()
        };
        let api_endpoint = lookup_env("AMENDABLE_API_URL")
            .filter(|v| !v.is_empty())
            .or(data.api_url)
            .unwrap_or_else(|| DEFAULT_API_URL.to_string());
        let site_endpoint = lookup_env("AMENDABLE_APP_URL")
            .filter(|v| !v.is_empty())
            .or(data.app_url)
            .unwrap_or_else(|| DEFAULT_APP_URL.to_string());
        let token = lookup_env("AMENDABLE_TOKEN")
            .filter(|v| !v.is_empty())
            .or(data.token);
        let username = lookup_env("AMENDABLE_USERNAME")
            .filter(|v| !v.is_empty())
            .or(data.username);
        Ok(Self {
            api_url: trim_slash(&api_endpoint),
            app_url: trim_slash(&site_endpoint),
            token,
            username,
        })
    }

    /// Writes this configuration to [`config_path`] with `0600` permissions on Unix.
    ///
    /// # Errors
    ///
    /// Returns an error if the parent directory cannot be created, serialization fails,
    /// or the file cannot be written or restricted.
    pub fn save(&self) -> Result<(), Error> {
        let path = config_path();
        self.save_to(&path)
    }

    fn save_to(&self, path: &Path) -> Result<(), Error> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = FileConfig {
            api_url: Some(self.api_url.clone()),
            app_url: Some(self.app_url.clone()),
            token: self.token.clone(),
            username: self.username.clone(),
        };
        let text = toml::to_string(&file)?;
        write_private_file(path, text.as_bytes())?;
        Ok(())
    }

    /// Returns the configured access token, or [`Error::NotLoggedIn`] if none is set.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotLoggedIn`] when `self.token` is `None`.
    pub fn require_token(&self) -> Result<&str, Error> {
        self.token.as_deref().ok_or(Error::NotLoggedIn)
    }

    /// Switches `api_url` and `app_url` to the internal staging hosts.
    pub fn use_staging(&mut self) {
        self.api_url = STAGING_API_URL.to_string();
        self.app_url = STAGING_APP_URL.to_string();
    }
}

/// Returns the directory holding Amendable CLI configuration files.
pub fn config_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("amendable");
        }
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("amendable")
}

/// Returns the active configuration file path, honoring `AMENDABLE_CONFIG`.
pub fn config_path() -> PathBuf {
    if let Ok(override_path) = env::var("AMENDABLE_CONFIG") {
        if !override_path.is_empty() {
            return PathBuf::from(override_path);
        }
    }
    config_dir().join("config.toml")
}

/// Builds the HTTPS Git clone URL for `username/name` under `app_url`.
pub fn git_clone_url(app_url: &str, username: &str, name: &str) -> String {
    format!("{}/r/{username}/{name}.git", app_url.trim_end_matches('/'))
}

fn write_private_file(path: &Path, contents: &[u8]) -> Result<(), Error> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut handle = options.open(path)?;
    handle.write_all(contents)?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn trim_slash(value: &str) -> String {
    value.trim_end_matches('/').to_string()
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn unique_config() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("create temp dir for config test");
        let path = dir.path().join("config.toml");
        (dir, path)
    }

    fn no_env(_key: &str) -> Option<String> {
        None
    }

    #[test]
    fn env_overrides_file_and_trims_trailing_slashes() {
        let (_dir, path) = unique_config();
        fs::write(
            &path,
            "api_url = \"https://file.api.example/\"\napp_url = \"https://file.app.example/\"\ntoken = \"file-tok\"\nusername = \"file-user\"\n",
        )
        .expect("write config fixture");

        let vars = HashMap::from([
            ("AMENDABLE_API_URL", "https://env.api.example///"),
            ("AMENDABLE_TOKEN", "env-tok"),
            ("AMENDABLE_USERNAME", ""),
        ]);

        let cfg =
            Config::load_from(&path, |key| vars.get(key).map(|v| (*v).to_string())).expect("load");
        assert_eq!(
            cfg.api_url, "https://env.api.example",
            "env API URL should override file and trim slashes"
        );
        assert_eq!(
            cfg.app_url, "https://file.app.example",
            "unset env app URL should fall back to file and trim slashes"
        );
        assert_eq!(
            cfg.token.as_deref(),
            Some("env-tok"),
            "env token should override file token"
        );
        assert_eq!(
            cfg.username.as_deref(),
            Some("file-user"),
            "empty env var should fall back to file value"
        );
    }

    #[test]
    fn use_staging_switches_hosts_and_persists_round_trip() {
        let (_dir, path) = unique_config();
        let mut cfg = Config::load_from(&path, no_env).expect("load default config");
        assert_ne!(
            cfg.api_url, STAGING_API_URL,
            "default load should not select staging API"
        );
        assert_ne!(
            cfg.app_url, STAGING_APP_URL,
            "default load should not select staging app"
        );

        cfg.use_staging();
        cfg.token = Some("secret-token".to_string());
        cfg.username = Some("alice".to_string());
        cfg.save_to(&path).expect("save staging config");

        let loaded = Config::load_from(&path, no_env).expect("reload saved config");
        assert_eq!(loaded, cfg, "saved config should round-trip losslessly");

        #[cfg(unix)]
        {
            let mode = fs::metadata(&path)
                .expect("stat saved config")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "config file must be restricted to owner rw");
        }
    }

    #[test]
    fn debug_redacts_token() {
        let cfg = Config {
            token: Some("super-secret-bearer-token".to_string()),
            ..Config::default()
        };
        let rendered = format!("{cfg:?}");
        assert!(
            !rendered.contains("super-secret-bearer-token"),
            "Debug output must not leak token: {rendered}"
        );
        assert!(
            rendered.contains("[REDACTED]"),
            "Debug output should indicate token presence: {rendered}"
        );
    }

    #[test]
    fn git_clone_url_strips_trailing_slashes() {
        assert_eq!(
            git_clone_url("https://amendable.io///", "alice", "demo"),
            "https://amendable.io/r/alice/demo.git",
            "trailing slashes on app_url must not double up"
        );
    }
}
