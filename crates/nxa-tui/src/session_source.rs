//! TUI session-source resolution and stdio-child environment transport.
//!
//! The TUI reads a dedicated preference document (never the shared server
//! operational schema) and resolves the App/Server/Web store once before the
//! terminal is initialized. The stdio child receives the same effective
//! values through inherited environment variables so older children ignore
//! them and keep their existing local-only behavior.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use nxa_config::{
    LaunchSettings, TUI_SESSION_SOURCE_ENV, TUI_SHARED_DEFAULT_PROJECT_ENV,
    TUI_SHARED_PROJECTS_ENV, TUI_SHARED_STORE_ENV, TUI_WORKSPACE_ONBOARD_ENV, TuiSessionConfig,
    TuiSessionSource,
};

/// Brief user-facing confirmation shown only when onboarding added a project.
pub(crate) const TUI_WORKSPACE_ADDED_NOTICE: &str = "workspace added to the project catalog";

/// Effective store and workspace mapping for one TUI process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ResolvedSessionSource {
    /// Project isolation applies even if no shared store can be discovered.
    pub(crate) scoped: bool,
    pub(crate) shared_store: Option<PathBuf>,
    pub(crate) projects_path: Option<PathBuf>,
    /// Optional workspace root for sessions bound to the shared store's
    /// reserved `default` project.
    pub(crate) default_project_root: Option<PathBuf>,
}

impl ResolvedSessionSource {
    #[cfg(test)]
    pub(crate) fn enabled(&self) -> bool {
        self.scoped
    }

    /// Configures the child environment. Spawn options apply `env` before
    /// `env_remove`, so keys we set are overridden and only absent internal
    /// variables are removed to prevent an inherited host value from leaking.
    pub(crate) fn apply_stdio_env(&self, options: &mut nxa_wire::SpawnOptions) {
        if self.scoped {
            options.env.push((
                OsString::from(TUI_SESSION_SOURCE_ENV),
                OsString::from(TuiSessionSource::Shared.as_str()),
            ));
            options.env.push((
                OsString::from(TUI_WORKSPACE_ONBOARD_ENV),
                OsString::from("1"),
            ));
        } else {
            options
                .env_remove
                .push(OsString::from(TUI_SESSION_SOURCE_ENV));
            options
                .env_remove
                .push(OsString::from(TUI_WORKSPACE_ONBOARD_ENV));
        }
        for (key, path) in [
            (TUI_SHARED_STORE_ENV, &self.shared_store),
            (TUI_SHARED_PROJECTS_ENV, &self.projects_path),
            (TUI_SHARED_DEFAULT_PROJECT_ENV, &self.default_project_root),
        ] {
            match path {
                Some(path) if self.scoped => {
                    options.env.push((key.into(), path.as_os_str().to_owned()))
                }
                _ => options.env_remove.push(key.into()),
            }
        }
    }
}

fn resolve_relative(cwd: &Path, path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    }
}

fn resolve_session_source_with(
    preferences: &TuiSessionConfig,
    launch: &LaunchSettings,
    cwd: &Path,
    desktop_store: Option<PathBuf>,
) -> ResolvedSessionSource {
    if preferences.source == TuiSessionSource::Local {
        return ResolvedSessionSource::default();
    }
    let explicit = preferences
        .shared_store
        .as_deref()
        .map(|path| resolve_relative(cwd, path));
    let launch_store = launch
        .session_store
        .as_deref()
        .map(|path| resolve_relative(cwd, path));
    // Catalog IDs are local to one server. Select the store and catalog as a pair.
    let custom_projects = preferences
        .shared_projects
        .as_deref()
        .map(|path| resolve_relative(cwd, path));
    let desktop_store = desktop_store.filter(|desktop| {
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            launch_store.is_none()
        } else {
            desktop.join("session-store.json").is_file()
        }
    });
    let (shared_store, projects_path) = match (explicit, desktop_store) {
        (Some(store), _) => (Some(store), custom_projects),
        (None, Some(desktop)) => (
            Some(desktop),
            nxa_config::default_path().map(|path| nxa_config::projects::path_near_config(&path)),
        ),
        _ => (launch_store, custom_projects),
    };
    // Both the App's current startup folder and launch.tools_root can change
    // independently of old `default` bindings. Only accept a user mapping.
    let default_project_root = preferences
        .shared_default_project
        .as_deref()
        .map(|path| resolve_relative(cwd, path));
    ResolvedSessionSource {
        scoped: true,
        shared_store,
        projects_path,
        default_project_root,
    }
}

/// Production resolution with platform defaults.
pub(crate) fn resolve_session_source(
    preferences: &TuiSessionConfig,
    launch: &LaunchSettings,
    cwd: &Path,
) -> ResolvedSessionSource {
    let platform_store = if cfg!(any(target_os = "macos", target_os = "linux")) {
        nxa_config::default_data_dir()
    } else {
        None
    };
    resolve_session_source_with(preferences, launch, cwd, platform_store)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "nxa-tui-source-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::canonicalize(path).unwrap()
    }

    #[test]
    fn local_mode_disables_shared_sources() {
        let launch = LaunchSettings::default();
        let prefs = TuiSessionConfig {
            source: TuiSessionSource::Local,
            shared_store: Some("/tmp/shared".into()),
            ..TuiSessionConfig::default()
        };
        let resolved = resolve_session_source_with(
            &prefs,
            &launch,
            Path::new("/workspace"),
            Some(PathBuf::from("/tmp/desktop")),
        );
        assert!(!resolved.enabled());
    }

    #[test]
    fn explicit_store_and_default_project_override_platform_defaults() {
        let launch = LaunchSettings {
            session_store: Some("ignored".into()),
            tools_root: Some("/ignored".into()),
            ..LaunchSettings::default()
        };
        let prefs = TuiSessionConfig {
            source: TuiSessionSource::Shared,
            shared_store: Some("custom-store".into()),
            shared_projects: Some("server/projects.json".into()),
            shared_default_project: Some("custom-project".into()),
        };
        let resolved = resolve_session_source_with(
            &prefs,
            &launch,
            Path::new("/workspace"),
            Some(PathBuf::from("/tmp/desktop")),
        );
        assert_eq!(
            resolved.shared_store,
            Some(PathBuf::from("/workspace/custom-store"))
        );
        assert_eq!(
            resolved.projects_path,
            Some(PathBuf::from("/workspace/server/projects.json"))
        );
        assert_eq!(
            resolved.default_project_root,
            Some(PathBuf::from("/workspace/custom-project"))
        );
    }

    #[test]
    fn explicit_launch_store_takes_precedence_over_legacy_files_on_unified_hosts() {
        let cwd = temp_dir("fallback");
        let desktop = cwd.join("desktop-sessions");
        let launch_store = cwd.join("launch-sessions");
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::create_dir_all(&launch_store).unwrap();
        std::fs::write(desktop.join("session-store.json"), "{}").unwrap();
        std::fs::write(launch_store.join("session-store.json"), "{}").unwrap();
        let launch = LaunchSettings {
            session_store: Some(launch_store.to_string_lossy().into_owned()),
            tools_root: Some("/launch-project".into()),
            ..LaunchSettings::default()
        };
        let prefs = TuiSessionConfig::default();
        let resolved = resolve_session_source_with(&prefs, &launch, &cwd, Some(desktop.clone()));
        assert_eq!(
            resolved.shared_store,
            Some(if cfg!(any(target_os = "macos", target_os = "linux")) {
                launch_store.clone()
            } else {
                desktop.clone()
            })
        );
        assert_eq!(resolved.default_project_root, None);

        std::fs::remove_file(desktop.join("session-store.json")).unwrap();
        let resolved = resolve_session_source_with(&prefs, &launch, &cwd, Some(desktop));
        assert_eq!(resolved.shared_store, Some(launch_store));
        assert_eq!(resolved.projects_path, None);
        assert_eq!(resolved.default_project_root, None);
        let _ = std::fs::remove_dir_all(cwd);
    }

    #[test]
    fn stdio_env_removes_inherited_values_and_encodes_shared_source() {
        let mut options = nxa_wire::SpawnOptions::default();
        ResolvedSessionSource {
            scoped: true,
            projects_path: Some(PathBuf::from("/server/projects.json")),
            shared_store: Some(PathBuf::from("/shared")),
            default_project_root: Some(PathBuf::from("/project")),
        }
        .apply_stdio_env(&mut options);
        assert!(
            options.env_remove.is_empty(),
            "set keys must not also be removed after spawn applies env"
        );
        assert!(options.env.contains(&(
            OsString::from(TUI_SESSION_SOURCE_ENV),
            OsString::from("shared")
        )));
        assert!(options.env.contains(&(
            OsString::from(TUI_WORKSPACE_ONBOARD_ENV),
            OsString::from("1")
        )));
        assert!(options.env.contains(&(
            OsString::from(TUI_SHARED_STORE_ENV),
            OsString::from("/shared")
        )));
        assert!(options.env.contains(&(
            OsString::from(TUI_SHARED_PROJECTS_ENV),
            OsString::from("/server/projects.json")
        )));
        assert!(options.env.contains(&(
            OsString::from(TUI_SHARED_DEFAULT_PROJECT_ENV),
            OsString::from("/project")
        )));

        let mut no_default = nxa_wire::SpawnOptions::default();
        ResolvedSessionSource {
            scoped: true,
            projects_path: None,
            shared_store: Some(PathBuf::from("/shared")),
            default_project_root: None,
        }
        .apply_stdio_env(&mut no_default);
        assert_eq!(
            no_default.env_remove,
            vec![
                OsString::from(TUI_SHARED_PROJECTS_ENV),
                OsString::from(TUI_SHARED_DEFAULT_PROJECT_ENV)
            ]
        );
        assert!(no_default.env.contains(&(
            OsString::from(TUI_SESSION_SOURCE_ENV),
            OsString::from("shared")
        )));
        assert!(no_default.env.contains(&(
            OsString::from(TUI_WORKSPACE_ONBOARD_ENV),
            OsString::from("1")
        )));

        let mut local = nxa_wire::SpawnOptions::default();
        ResolvedSessionSource::default().apply_stdio_env(&mut local);
        assert_eq!(local.env_remove.len(), 5);
        assert!(
            local
                .env_remove
                .contains(&OsString::from(TUI_WORKSPACE_ONBOARD_ENV)),
            "an inherited onboarding intent must not leak into a local launch"
        );
        assert!(local.env.is_empty());
    }
}
