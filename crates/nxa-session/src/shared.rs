//! Project-scoped TUI history resolution for a shared revision-6 store.
//!
//! Unified clients open the shared store directly. The source carries the
//! workspace and optional catalog mapping used to select the logical project;
//! it never reads old snapshot stores.

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use nxa_core::{AgentError, SessionStore};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use super::store_error;

/// Location and workspace identity of one App/Server/Web session store.
#[derive(Debug, Clone)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct SharedHistorySource {
    directory: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    projects_path: Option<PathBuf>,
    default_project_root: Option<PathBuf>,
}

impl SharedHistorySource {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn workspace_binding(&self) -> Result<(&Path, super::ProjectMapping), AgentError> {
        let mapping = super::ProjectMapping {
            catalog: self.projects_path.clone(),
            default_root: self.default_project_root.clone(),
        };
        let workspace = self
            .workspace_root
            .as_deref()
            .ok_or_else(|| store_error("workspace is unavailable; check --tools-root"))?;
        Ok((workspace, mapping))
    }

    /// A missing or rolled-back catalog must not let a fresh workspace
    /// inherit the history of an orphaned project with the same generated ID.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn validate_new_project(&self, id: &str) -> Result<(), AgentError> {
        let directory = self
            .directory
            .as_deref()
            .ok_or_else(|| store_error("shared store is unavailable"))?;
        let store = super::DirectorySessionStore::open_unified(directory)?;
        if !store.for_project(id)?.list_sessions(1)?.is_empty() {
            return Err(store_error(
                "project ID already has history; restore the matching project catalog",
            ));
        }
        Ok(())
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    pub fn open_unified(
        &self,
        fallback: &Path,
    ) -> Result<super::AppendOnlySessionStore, AgentError> {
        let (workspace, mapping) = self.workspace_binding()?;
        let project = mapping.resolve(workspace)?;
        Ok(super::DirectorySessionStore::open_unified(
            self.directory.as_deref().unwrap_or(fallback),
        )?
        .for_project(&project)?
        .bind_workspace(mapping, workspace.into()))
    }

    /// Bind local visibility to the workspace independently of source availability.
    /// Catalog IDs are meaningful only with the selected store's own catalog.
    #[must_use]
    pub fn scoped(
        directory: Option<PathBuf>,
        workspace_root: Option<&Path>,
        projects_path: Option<PathBuf>,
        default_project_root: Option<PathBuf>,
    ) -> Self {
        let workspace_root = workspace_root
            .and_then(|root| fs::canonicalize(root).ok())
            .filter(|path| path.is_dir());
        let default_project_root =
            default_project_root.and_then(|path| fs::canonicalize(path).ok());
        Self {
            directory,
            workspace_root,
            projects_path,
            default_project_root,
        }
    }
}
