use super::*;
use host::lock_file;
use nxa_config::projects::{DEFAULT_PROJECT_ID, ProjectCatalog};
use std::sync::Arc;

/// Paths supplied by the host, never inferred from a session name.
#[derive(Clone)]
pub struct ProjectMapping {
    pub catalog: Option<PathBuf>,
    pub default_root: Option<PathBuf>,
}

impl ProjectMapping {
    pub fn resolve(&self, workspace: &Path) -> Result<String, AgentError> {
        self.lookup(workspace)?.ok_or_else(|| {
            store_error("register this workspace in the project catalog or configure session.shared_default_project")
        })
    }

    /// Only a valid, unambiguous lookup with no match permits onboarding.
    pub fn lookup(&self, workspace: &Path) -> Result<Option<String>, AgentError> {
        let workspace = workspace
            .canonicalize()
            .map_err(|_| store_error("workspace is unavailable"))?;
        if !workspace.is_dir() {
            return Err(store_error("workspace is unavailable"));
        }
        let mut id = None;
        if let Some(root) = &self.default_root
            && root.canonicalize().map_err(io_error)? == workspace
        {
            id = Some(DEFAULT_PROJECT_ID.to_owned());
        }
        if let Some(path) = &self.catalog
            && let Some(catalog) =
                ProjectCatalog::load(path).map_err(|_| store_error("invalid project catalog"))?
        {
            for project in catalog.projects() {
                if project.path == workspace && id.replace(project.id.clone()).is_some() {
                    return Err(store_error(
                        "workspace matches multiple projects; resolve the mapping first",
                    ));
                }
            }
        }
        Ok(id)
    }
}

fn path_present(path: &Path) -> Result<bool, AgentError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(error)),
    }
}

#[cfg(not(target_os = "linux"))]
fn legacy_server_present(root: &Path) -> Result<bool, AgentError> {
    let parent = root.parent().ok_or_else(invalid)?;
    let path = parent.join("desktop/sessions");
    if root == parent.join("desktop")
        || root.ends_with("desktop/sessions")
        || (path_present(&path)?
            && (fs::symlink_metadata(parent.join("desktop"))
                .map_err(io_error)?
                .is_symlink()
                || path.canonicalize().map_err(io_error)?.starts_with(root)))
    {
        return Err(layout_error());
    }
    legacy_files_present(&path)
}

fn legacy_files_present(root: &Path) -> Result<bool, AgentError> {
    Ok(path_present(&root.join("session-store.json"))?
        || path_present(&root.join("session-store.operations.jsonl"))?)
}

// Before first index publication only the coordination files and an
// interrupted publication's exact empty binding map can already exist.
pub(super) fn initial_bindings_present(root: &Path) -> Result<bool, AgentError> {
    for entry in fs::read_dir(root).map_err(io_error)? {
        if !matches!(
            entry.map_err(io_error)?.file_name().to_str(),
            Some("session-store.lock" | "index.lock" | index::BINDINGS)
        ) {
            return Err(layout_error());
        }
    }
    let Some(mut file) = host::optional(&root.join(index::BINDINGS))? else {
        return Ok(false);
    };
    let mut bytes = [0; 4];
    if private(&file)?.len() != 4 || file.read_exact(&mut bytes).is_err() || &bytes != b"{\n}\n" {
        return Err(layout_error());
    }
    Ok(true)
}

/// Check the selected layout before creating even a lock file.
fn validate_layout(root: &Path, require_v6: bool) -> Result<(), AgentError> {
    let mut marker = root.file_name().ok_or_else(invalid)?.to_owned();
    marker.push(".migration.json");
    if path_present(&root.with_file_name(marker))? {
        return Err(layout_error());
    }
    #[cfg(not(target_os = "linux"))]
    if legacy_server_present(root)? {
        return Err(layout_error());
    }
    if !require_v6 && !path_present(root)? {
        return Ok(());
    }
    check_directory(root).map_err(|_| store_error("session store directory is not private"))?;
    if legacy_files_present(root)? || path_present(&root.join("tui-session-projects.json"))? {
        return Err(layout_error());
    }
    // If no publisher exists yet, initialization rechecks the empty layout
    // under the new index lock. Otherwise pin publication for the header
    // check so a concurrent rename cannot invalidate the single-link check.
    let lock_path = root.join("index.lock");
    if !require_v6 && !path_present(&lock_path)? && initial_bindings_present(root).is_ok() {
        return Ok(());
    }
    let lock = host::optional(&lock_path)?;
    if let Some(lock) = &lock {
        private(lock)?;
        lock.lock_shared().map_err(io_error)?;
    }
    if let Some(file) = host::optional(&root.join(index::INDEX))? {
        private(&file)?;
        index::Index::read_header(file).map_err(|_| layout_error())?;
        if require_v6 && lock.is_none() {
            return Err(invalid());
        }
    } else if require_v6 {
        return Err(layout_error());
    } else {
        initial_bindings_present(root)?;
    }
    Ok(())
}

// A project fork shares the store guard, never a session writer or read cache.
#[derive(Clone)]
pub(super) struct Binding {
    workspace: Option<Arc<(ProjectMapping, PathBuf)>>,
    _guard: Arc<File>,
}

impl AppendOnlySessionStore {
    pub(crate) fn bind_workspace(mut self, mapping: ProjectMapping, workspace: PathBuf) -> Self {
        self.binding.workspace = Some(Arc::new((mapping, workspace)));
        self
    }

    pub(super) fn check_scope(&self) -> Result<(), AgentError> {
        if let Some((mapping, workspace)) = self.binding.workspace.as_deref()
            && self.project.as_ref() != Some(&mapping.resolve(workspace)?)
        {
            return Err(session_unavailable_error());
        }
        Ok(())
    }
}

impl DirectorySessionStore {
    /// Opens a new or existing revision-6 store. Old or mixed layouts are
    /// refused before creation.
    pub fn open_append_only(
        directory: impl Into<PathBuf>,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        Self::open(
            &directory.into(),
            UnixStoreMode::Normal,
            Some(DEFAULT_PROJECT_ID.into()),
        )
    }

    fn open(
        root: &Path,
        mode: UnixStoreMode,
        project: Option<String>,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        let root = std::path::absolute(root).map_err(io_error)?;
        let normal = mode == UnixStoreMode::Normal;
        validate_layout(&root, !normal)?;
        let path = root.join("session-store.lock");
        let guard = if normal {
            prepare_directory(&root)?;
            lock_file(&path)?
        } else {
            existing(&path, false)?
        };
        guard
            .try_lock_shared()
            .map_err(|_| store_error("session store already has a writer"))?;
        let store = AppendOnlySessionStore::from_binding(
            root,
            mode,
            project,
            Binding {
                workspace: None,
                _guard: Arc::new(guard),
            },
        );
        if normal {
            store.initialize()?;
        }
        Ok(store)
    }

    /// Shared opener for a Unix append-only store. Normal use may create the
    /// store; inspection and maintenance open only existing data with all
    /// required coordination locks present and private.
    pub fn open_unix(
        root: &Path,
        mode: UnixStoreMode,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        Self::open(root, mode, None)
    }

    /// Open only existing metadata as an explicit maintenance capability.
    /// Callers must keep previews read-only; only an explicit rewrite may
    /// acquire an exclusive session lease or publish changed metadata.
    pub fn inspect_unified(root: &Path) -> Result<AppendOnlySessionStore, AgentError> {
        Self::open_unix(root, UnixStoreMode::Maintenance)
    }

    /// Opens an existing revision-6 store or initializes a clean missing one
    /// after validating that no old or mixed layout is present.
    pub fn open_unified(root: &Path) -> Result<AppendOnlySessionStore, AgentError> {
        Self::open_unix(root, UnixStoreMode::Normal)
    }
}
