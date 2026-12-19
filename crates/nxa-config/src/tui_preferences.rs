//! TUI-only preferences kept out of shared operational settings.
//!
//! Older server binaries reject unknown fields in the operational settings
//! schema, so TUI-only session-source choices live in a separate strict JSONC
//! document. Missing files and fields retain the built-in defaults.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::strip_comments;
use crate::store::{ConfigError, MAX_DOCUMENT_BYTES, invalid, parse_document};

/// File name beside the provider/model document.
pub const TUI_CONFIG_FILE_NAME: &str = "tui.json";
/// Optional environment override naming a different TUI preference file.
pub const TUI_CONFIG_ENV_VAR: &str = "NXA_TUI_CONFIG";
/// Internal TUI-to-child transport for the selected session source.
pub const TUI_SESSION_SOURCE_ENV: &str = "NXA_TUI_SESSION_SOURCE";
/// Internal TUI-to-child transport for the shared session store directory.
pub const TUI_SHARED_STORE_ENV: &str = "NXA_TUI_SHARED_STORE";
/// Internal TUI-to-child transport for the source's project catalog.
pub const TUI_SHARED_PROJECTS_ENV: &str = "NXA_TUI_SHARED_PROJECTS";
/// Internal TUI-to-child transport for the shared store's default project root.
pub const TUI_SHARED_DEFAULT_PROJECT_ENV: &str = "NXA_TUI_SHARED_DEFAULT_PROJECT";

const TUI_CONFIG_REVISION: u64 = 1;
const MAX_PATH_BYTES: usize = 4096;

/// Where the TUI lists restorable saved sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuiSessionSource {
    /// Read matching saved sessions from the App/Server/Web store, then copy a
    /// restored conversation into TUI-local history.
    #[default]
    Shared,
    /// Use only the TUI's own local history.
    Local,
}

impl TuiSessionSource {
    /// Returns the stable configuration spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Local => "local",
        }
    }

    /// Parses the stable configuration spelling.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "shared" => Some(Self::Shared),
            "local" => Some(Self::Local),
            _ => None,
        }
    }
}

/// TUI-local session-source preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TuiSessionConfig {
    /// Defaults to sharing read-only access with the App/Server/Web store.
    pub source: TuiSessionSource,
    /// Optional App/Server/Web session-store directory. Relative paths resolve
    /// from the process working directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_store: Option<String>,
    /// Server's projects.json for a custom shared store.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_projects: Option<String>,
    /// Optional workspace root for sessions bound to the shared store's
    /// reserved `default` project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_default_project: Option<String>,
}

impl Default for TuiSessionConfig {
    fn default() -> Self {
        Self {
            source: TuiSessionSource::Shared,
            shared_store: None,
            shared_projects: None,
            shared_default_project: None,
        }
    }
}

impl TuiSessionConfig {
    /// Rejects empty, oversized, or NUL-containing path strings.
    pub fn validate(&self) -> Result<(), ConfigError> {
        for path in [
            self.shared_store.as_deref(),
            self.shared_projects.as_deref(),
            self.shared_default_project.as_deref(),
        ] {
            if path.is_some_and(|value| {
                value.is_empty()
                    || value.len() > MAX_PATH_BYTES
                    || value.bytes().any(|byte| byte == 0)
            }) {
                return Err(invalid("TUI session preference path is invalid"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TuiPreferencesFile {
    revision: u64,
    #[serde(default)]
    session: TuiSessionConfig,
}

/// Computes the default TUI preference path from injected configuration
/// locations. Unlike a platform-native app store, this follows the existing
/// user configuration convention on every Unix platform.
#[must_use]
pub fn default_tui_config_path_with(
    xdg_config_home: Option<String>,
    home: Option<String>,
) -> Option<PathBuf> {
    let base = xdg_config_home
        .filter(|value| !value.is_empty())
        .or_else(|| {
            home.filter(|value| !value.is_empty())
                .map(|home| format!("{home}/.config"))
        })?;
    Some(PathBuf::from(base).join("nxa").join(TUI_CONFIG_FILE_NAME))
}

/// Returns the default TUI preference path (`$XDG_CONFIG_HOME/nxa/tui.json`,
/// else `$HOME/.config/nxa/tui.json`).
#[must_use]
pub fn default_tui_config_path() -> Option<PathBuf> {
    default_tui_config_path_with(
        std::env::var("XDG_CONFIG_HOME").ok(),
        std::env::var("HOME").ok(),
    )
}

/// Resolves the TUI preference path with `NXA_TUI_CONFIG` taking precedence.
#[must_use]
pub fn resolve_tui_config_path() -> Option<PathBuf> {
    std::env::var_os(TUI_CONFIG_ENV_VAR)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(default_tui_config_path)
}

/// Loads TUI session preferences. A missing file yields the defaults; a
/// present but invalid file is an explicit error.
pub fn load_tui_session_config(path: Option<&Path>) -> Result<TuiSessionConfig, ConfigError> {
    let Some(path) = path else {
        return Ok(TuiSessionConfig::default());
    };
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TuiSessionConfig::default());
        }
        Err(_) => return Err(invalid("TUI preferences could not be read")),
    };
    let mut text = String::new();
    file.take((MAX_DOCUMENT_BYTES + 1) as u64)
        .read_to_string(&mut text)
        .map_err(|_| invalid("TUI preferences could not be read"))?;
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid("TUI preferences are too large"));
    }
    let stripped = strip_comments(&text)?;
    let value: Value = parse_document(&stripped)?;
    let file: TuiPreferencesFile =
        serde_json::from_value(value).map_err(|_| invalid("TUI preferences are invalid"))?;
    if file.revision != TUI_CONFIG_REVISION {
        return Err(invalid("TUI preferences revision is unsupported"));
    }
    file.session.validate()?;
    Ok(file.session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_defaults_to_shared_reading() {
        let missing = std::env::temp_dir().join(format!(
            "nxa-tui-preferences-missing-{}.json",
            std::process::id()
        ));
        assert_eq!(
            load_tui_session_config(Some(&missing)).unwrap(),
            TuiSessionConfig::default()
        );
        assert_eq!(TuiSessionConfig::default().source, TuiSessionSource::Shared);
    }

    #[test]
    fn local_mode_and_comments_parse_but_unknown_fields_fail() {
        let path = std::env::temp_dir().join(format!(
            "nxa-tui-preferences-{}-{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(
            &path,
            r#"{
                "revision": 1,
                "session": {
                    // Keep TUI history out of the App/Server/Web store.
                    "source": "local"
                }
            }"#,
        )
        .unwrap();
        let config = load_tui_session_config(Some(&path)).unwrap();
        assert_eq!(config.source, TuiSessionSource::Local);
        assert_eq!(config.shared_store, None);
        let _ = std::fs::remove_file(&path);

        std::fs::write(
            &path,
            r#"{"revision":1,"session":{"source":"local","unknown":true}}"#,
        )
        .unwrap();
        assert!(load_tui_session_config(Some(&path)).is_err());
        std::fs::write(&path, r#"{"revision":2,"session":{}}"#).unwrap();
        assert!(load_tui_session_config(Some(&path)).is_err());
        std::fs::write(
            &path,
            r#"{"revision":1,"session":{"shared_store":"bad\u0000path"}}"#,
        )
        .unwrap();
        assert!(load_tui_session_config(Some(&path)).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn default_path_prefers_xdg_then_home() {
        assert_eq!(
            default_tui_config_path_with(Some("/xdg".into()), Some("/home/u".into())),
            Some(PathBuf::from("/xdg/nxa/tui.json"))
        );
        assert_eq!(
            default_tui_config_path_with(None, Some("/home/u".into())),
            Some(PathBuf::from("/home/u/.config/nxa/tui.json"))
        );
        assert_eq!(default_tui_config_path_with(None, None), None);
    }
}
