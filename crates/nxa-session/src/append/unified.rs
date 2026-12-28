use super::*;
use nxa_config::projects::{DEFAULT_PROJECT_ID, ProjectCatalog};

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

fn sibling(root: &Path, suffix: &str) -> Result<PathBuf, AgentError> {
    let mut name = root.file_name().ok_or_else(invalid)?.to_owned();
    name.push(suffix);
    Ok(root.with_file_name(name))
}

#[cfg(not(target_os = "linux"))]
fn desktop(root: &Path) -> Result<PathBuf, AgentError> {
    let parent = root.parent().ok_or_else(invalid)?;
    let path = parent.join("desktop/sessions");
    if root == parent.join("desktop")
        || root.ends_with("desktop/sessions")
        || (path.try_exists().map_err(io_error)?
            && (fs::symlink_metadata(parent.join("desktop"))
                .map_err(io_error)?
                .is_symlink()
                || path.canonicalize().map_err(io_error)?.starts_with(root)))
    {
        return Err(store_error("legacy session roots overlap"));
    }
    Ok(path)
}

fn legacy_server_present(root: &Path) -> Result<bool, AgentError> {
    #[cfg(not(target_os = "linux"))]
    let root = desktop(root)?;
    let snapshot = root.join("session-store.json");
    Ok(snapshot.try_exists().map_err(io_error)?
        || operations_path_for(&snapshot)
            .try_exists()
            .map_err(io_error)?)
}

fn is_unified(root: &Path) -> Result<bool, AgentError> {
    let Some(file) = open_operations(&root.join(index::INDEX), false, false)? else {
        return Ok(false);
    };
    private(&file)?;
    let mut first = [0; 1];
    (&file).read_exact(&mut first).map_err(io_error)?;
    Ok(first[0] == b'[')
}

// A project fork shares the store guards, never a session writer or read cache.
pub(super) struct Binding {
    workspace: Option<(ProjectMapping, PathBuf)>,
    sibling_guard: Option<File>,
    store_guard: File,
}

impl Binding {
    pub(super) fn try_clone(&self) -> Result<Self, AgentError> {
        Ok(Self {
            workspace: self.workspace.clone(),
            sibling_guard: self
                .sibling_guard
                .as_ref()
                .map(File::try_clone)
                .transpose()
                .map_err(io_error)?,
            store_guard: self.store_guard.try_clone().map_err(io_error)?,
        })
    }
}

impl AppendOnlySessionStore {
    pub(crate) fn bind_workspace(mut self, mapping: ProjectMapping, workspace: PathBuf) -> Self {
        self.binding.workspace = Some((mapping, workspace));
        self
    }

    pub(super) fn check_scope(&self) -> Result<(), AgentError> {
        if let Some((mapping, workspace)) = &self.binding.workspace
            && self.project.as_ref() != Some(&mapping.resolve(workspace)?)
        {
            return Err(session_unavailable_error());
        }
        Ok(())
    }
}

impl DirectorySessionStore {
    /// Opens a new or existing revision-6 store, never a v5 snapshot root.
    pub fn open_append_only(
        directory: impl Into<PathBuf>,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        Self::open_normal(directory.into(), Some(DEFAULT_PROJECT_ID.into()), None)
    }

    fn open_normal(
        root: PathBuf,
        project: Option<String>,
        sibling_guard: Option<File>,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        prepare_directory(&root)?;
        let guard = lock_file(&root.join("session-store.lock"))?;
        guard
            .try_lock_shared()
            .map_err(|_| store_error("session store already has a writer"))?;
        let store = AppendOnlySessionStore::from_binding(
            root,
            UnixStoreMode::Normal,
            project,
            Binding {
                workspace: None,
                sibling_guard,
                store_guard: guard,
            },
        );
        store.initialize()?;
        Ok(store)
    }

    /// Shared opener for a Unix append-only store. Normal use may create the
    /// store; inspection and maintenance open only existing data with all
    /// required coordination locks present and private.
    pub fn open_unix(
        root: &Path,
        mode: UnixStoreMode,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        match mode {
            UnixStoreMode::Normal => Self::open_unified(root),
            UnixStoreMode::Inspect => Self::inspect_unified_mode(root, mode),
            UnixStoreMode::Maintenance => Self::inspect_unified(root),
        }
    }

    fn inspect_unified_mode(
        root: &Path,
        mode: UnixStoreMode,
    ) -> Result<AppendOnlySessionStore, AgentError> {
        let root = std::path::absolute(root).map_err(io_error)?;
        check_directory(&root)?;
        let guard = existing(&sibling(&root, ".migration.lock")?, false)?;
        guard
            .try_lock_shared()
            .map_err(|_| store_error("session migration is active"))?;
        if sibling(&root, ".migration.json")?
            .try_exists()
            .map_err(io_error)?
            || !is_unified(&root)?
        {
            return Err(store_error("migration required"));
        }
        let store_guard = existing(&root.join("session-store.lock"), false)?;
        store_guard
            .try_lock_shared()
            .map_err(|_| store_error("session store already has a writer"))?;
        existing(&root.join("index.lock"), false)?;
        Ok(AppendOnlySessionStore::from_binding(
            root,
            mode,
            None,
            Binding {
                workspace: None,
                sibling_guard: Some(guard),
                store_guard,
            },
        ))
    }

    /// Open only existing metadata as an explicit maintenance capability.
    /// Callers must keep previews read-only; only an explicit rewrite may
    /// acquire an exclusive session lease or publish changed metadata.
    pub fn inspect_unified(root: &Path) -> Result<AppendOnlySessionStore, AgentError> {
        Self::inspect_unified_mode(root, UnixStoreMode::Maintenance)
    }

    /// The sibling lock also protects the gap between migration renames.
    pub fn open_unified(root: &Path) -> Result<AppendOnlySessionStore, AgentError> {
        let root = std::path::absolute(root).map_err(io_error)?;
        let parent = root.parent().ok_or_else(invalid)?;
        if !parent.try_exists().map_err(io_error)? {
            prepare_directory(parent)?
        }
        let guard = lock_file(&sibling(&root, ".migration.lock")?)?;
        guard
            .try_lock_shared()
            .map_err(|_| store_error("session migration is active"))?;
        if root.try_exists().map_err(io_error)? {
            check_directory(&root)
                .map_err(|_| store_error("session store directory is not private"))?;
        }
        if sibling(&root, ".migration.json")?
            .try_exists()
            .map_err(io_error)?
            || (!is_unified(&root)?
                && (root.join(index::INDEX).try_exists().map_err(io_error)?
                    || root
                        .join("session-store.json")
                        .try_exists()
                        .map_err(io_error)?
                    || root
                        .join("session-pending.json")
                        .try_exists()
                        .map_err(io_error)?
                    || legacy_server_present(&root)?))
        {
            return Err(store_error(
                "session migration required; see the session store guide",
            ));
        }
        Self::open_normal(root, None, Some(guard))
    }
}
