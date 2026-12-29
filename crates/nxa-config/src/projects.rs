//! Operator-managed project roots selectable by web-created sessions.
//!
//! A project is an existing canonical directory that local file and command
//! tools may use as their project root. The web UI can add and remove entries
//! with the server bearer token, so every path is validated before admission:
//! the filesystem root, the user's home or any ancestor of it, and known
//! credential directories are refused. Canonicalization is not secret
//! detection; a project may still contain sensitive files.

#[cfg(unix)]
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

/// File stored next to the user configuration.
pub const PROJECTS_FILE_NAME: &str = "projects.json";
/// Maximum projects retained in one catalog.
pub const MAX_PROJECTS: usize = 32;
/// Maximum display-name length in bytes.
pub const MAX_PROJECT_NAME_BYTES: usize = 128;
/// Maximum serialized path length in bytes.
pub const MAX_PROJECT_PATH_BYTES: usize = 4096;
/// Parse budget for the catalog document.
pub const MAX_DOCUMENT_BYTES: usize = 32_768;
/// Reserved id for the startup `--tools-root` workspace.
pub const DEFAULT_PROJECT_ID: &str = "default";

#[cfg(unix)]
static SAVE_NONCE: AtomicU64 = AtomicU64::new(0);

/// Cross-process lock held while a catalog is reloaded, edited, and saved.
const PROJECT_LOCK_FILE_NAME: &str = ".nxa-projects.lock";
/// Total bounded wait for a busy catalog write lock.
const PROJECT_LOCK_TIMEOUT: Duration = Duration::from_secs(2);
/// Retry interval while a catalog write lock is held by another process.
const PROJECT_LOCK_RETRY: Duration = Duration::from_millis(10);
/// Optional persisted high-water mark for minted project IDs.
const NEXT_FIELD: &str = "next";
/// System directories that are too broad to use as a project root.
const BROAD_ROOTS: &[&str] = &[
    "/etc",
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/boot",
    "/dev",
    "/proc",
    "/sys",
    "/var",
    "/System",
    "/Library",
    "/Applications",
];
/// Known credential directories below the user's home directory.
const PROTECTED_HOME_DIRS: &[&str] = &[
    ".ssh",
    ".aws",
    ".gnupg",
    ".azure",
    ".kube",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".config/gcloud",
    ".config/gh",
];

/// A selectable project root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    /// Stable server-generated identity.
    pub id: String,
    /// Operator-facing label.
    pub name: String,
    /// Canonical existing directory.
    pub path: PathBuf,
}

impl Project {
    /// Returns the path as bounded UTF-8. Canonical paths admitted by this
    /// module are always UTF-8; deserialized entries are revalidated.
    #[must_use]
    pub fn path_text(&self) -> &str {
        self.path.to_str().unwrap_or("")
    }

    /// Returns whether the stored root is still an existing canonical
    /// directory that passes project-root validation. Availability is checked
    /// on every call and is never cached; a missing or replaced root is never
    /// silently used.
    #[must_use]
    pub fn available(&self) -> bool {
        validate_project_root(&self.path).is_ok_and(|canonical| canonical == self.path)
    }
}

/// Static project-catalog failure. Messages never echo caller paths or names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectErrorKind {
    /// Invalid name, path, or document.
    Invalid,
    /// Duplicate path, capacity, or still-referenced entry.
    Conflict,
    /// Filesystem read/write failure.
    Io,
}

/// Project error with a static diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectError {
    kind: ProjectErrorKind,
    message: &'static str,
}

impl ProjectError {
    /// Returns the failure class.
    #[must_use]
    pub fn kind(&self) -> ProjectErrorKind {
        self.kind
    }

    /// Returns the static diagnostic.
    #[must_use]
    pub fn message(&self) -> &'static str {
        self.message
    }

    /// Builds a conflict with a static diagnostic.
    #[must_use]
    #[cfg(test)]
    fn conflict(message: &'static str) -> Self {
        error(ProjectErrorKind::Conflict, message)
    }
}

impl std::fmt::Display for ProjectError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message)
    }
}

impl std::error::Error for ProjectError {}

fn error(kind: ProjectErrorKind, message: &'static str) -> ProjectError {
    ProjectError { kind, message }
}

fn invalid(message: &'static str) -> ProjectError {
    error(ProjectErrorKind::Invalid, message)
}

/// Persisted project list. The startup workspace is synthesized by the
/// server and never stored here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCatalog {
    projects: Vec<Project>,
    next: u64,
    startup_label: Option<(PathBuf, String)>,
}

impl Default for ProjectCatalog {
    fn default() -> Self {
        Self {
            projects: Vec::new(),
            next: 1,
            startup_label: None,
        }
    }
}

impl ProjectCatalog {
    pub fn startup_name(&self, path: &Path) -> Option<&str> {
        self.startup_label
            .as_ref()
            .filter(|(root, _)| root == path)
            .map(|(_, name)| name.as_str())
    }

    pub fn rename(
        &mut self,
        id: &str,
        name: &str,
        startup_root: Option<PathBuf>,
    ) -> Result<(), ProjectError> {
        let name = validated_name(name)?;
        if id == DEFAULT_PROJECT_ID {
            let root = startup_root.ok_or_else(|| invalid("startup project is unavailable"))?;
            startup_label_root(&root)?;
            self.startup_label = Some((root, name.to_owned()));
        } else {
            let project = self
                .projects
                .iter_mut()
                .find(|project| project.id == id)
                .ok_or_else(|| invalid("project is unknown"))?;
            project.name = name.to_owned();
        }
        Ok(())
    }

    /// Returns admitted projects in declaration order.
    #[must_use]
    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    #[cfg(test)]
    fn update<T>(
        path: &Path,
        edit: impl FnOnce(&mut Self) -> Result<T, ProjectError>,
    ) -> Result<T, ProjectError> {
        Self::try_update(path, edit, |e| e)
    }

    /// Reload and edit under one cross-process lock. Publish only changed
    /// documents; never retry the caller's edit or translate its own errors.
    pub fn try_update<T, E>(
        path: &Path,
        edit: impl FnOnce(&mut Self) -> Result<T, E>,
        persist_error: impl Fn(ProjectError) -> E,
    ) -> Result<T, E> {
        let _lock = ProjectLock::acquire(path).map_err(&persist_error)?;
        let before = Self::load(path)
            .map_err(&persist_error)?
            .unwrap_or_default();
        let mut edited = before.clone();
        let value = edit(&mut edited)?;
        let catalog_changed = edited.projects != before.projects || edited.next != before.next;
        let label_changed = edited.startup_label != before.startup_label;
        if catalog_changed {
            edited.save(path).map_err(&persist_error)?;
        }
        if label_changed {
            edited.save_startup_label(path).map_err(persist_error)?;
        }
        Ok(value)
    }

    /// Finds one project by id.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|project| project.id == id)
    }

    /// Adds a canonical existing directory. A blank name uses its folder name.
    /// Duplicate canonical paths are
    /// refused so two labels cannot accidentally describe the same root.
    pub fn add(&mut self, name: &str, path: &Path) -> Result<Project, ProjectError> {
        let path = validate_project_root(path)?;
        let name = if name.trim().is_empty() {
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .trim()
        } else {
            name.trim()
        };
        let name = validated_name(name)?;
        if self.projects.iter().any(|project| project.path == path) {
            return Err(error(
                ProjectErrorKind::Conflict,
                "project path is already registered",
            ));
        }
        if self.projects.len() >= MAX_PROJECTS {
            return Err(error(ProjectErrorKind::Conflict, "project list is full"));
        }
        let id = self
            .mint_id()
            .ok_or_else(|| error(ProjectErrorKind::Conflict, "project list is full"))?;
        let project = Project {
            id,
            name: name.to_owned(),
            path,
        };
        self.projects.push(project.clone());
        Ok(project)
    }

    /// Removes a project by id. Existing sessions are checked by the server,
    /// which owns session lifetime.
    pub fn remove(&mut self, id: &str) -> Result<(), ProjectError> {
        let before = self.projects.len();
        self.projects.retain(|project| project.id != id);
        if self.projects.len() == before {
            return Err(invalid("project is unknown"));
        }
        Ok(())
    }

    fn mint_id(&mut self) -> Option<String> {
        loop {
            if self.next == u64::MAX {
                return None;
            }
            let id = format!("project-{}", self.next);
            self.next += 1;
            if !self.projects.iter().any(|project| project.id == id) {
                return Some(id);
            }
        }
    }

    /// Serializes the catalog document. The optional high-water `next` field
    /// is emitted only when it exceeds the value derivable from stored IDs, so
    /// ordinary catalogs keep the existing revision-1 shape.
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut document = Map::new();
        document.insert("revision".to_owned(), Value::from(1));
        document.insert(
            "projects".to_owned(),
            Value::Array(
                self.projects
                    .iter()
                    .map(|project| {
                        let mut object = Map::new();
                        object.insert("id".to_owned(), Value::String(project.id.clone()));
                        object.insert("name".to_owned(), Value::String(project.name.clone()));
                        object.insert(
                            "path".to_owned(),
                            Value::String(project.path_text().to_owned()),
                        );
                        Value::Object(object)
                    })
                    .collect(),
            ),
        );
        if self.next > derived_next(&self.projects) {
            document.insert(NEXT_FIELD.to_owned(), Value::from(self.next));
        }
        Value::Object(document).to_string()
    }

    /// Parses and revalidates every stored project root. Unknown fields,
    /// duplicate keys or ids, invalid ids or paths, changed symlink identities,
    /// and malformed entries are explicit errors. A missing root directory is
    /// preserved and reported unavailable by [`Project::available`] instead of
    /// invalidating unrelated catalog entries.
    pub fn from_json(text: &str) -> Result<Self, ProjectError> {
        if text.len() > MAX_DOCUMENT_BYTES {
            return Err(invalid("project document is too large"));
        }
        let value: Value = nxa_validation::parse_document_object(text, MAX_DOCUMENT_BYTES)
            .map_err(|_| invalid("project document is invalid"))?;
        let document = value
            .as_object()
            .ok_or_else(|| invalid("project document is invalid"))?;
        if document
            .keys()
            .any(|key| !matches!(key.as_str(), "revision" | "projects" | "next"))
        {
            return Err(invalid("project document is invalid"));
        }
        if document.get("revision").and_then(Value::as_u64) != Some(1) {
            return Err(invalid("project document revision is unsupported"));
        }
        let entries = document
            .get("projects")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("project document is invalid"))?;
        if entries.len() > MAX_PROJECTS {
            return Err(invalid("project document is invalid"));
        }
        let mut catalog = Self::default();
        let mut max_sequence = 0u64;
        for entry in entries {
            let object = entry
                .as_object()
                .ok_or_else(|| invalid("project document is invalid"))?;
            if object
                .keys()
                .any(|key| !matches!(key.as_str(), "id" | "name" | "path"))
            {
                return Err(invalid("project document is invalid"));
            }
            let id = object
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("project document is invalid"))?;
            let sequence =
                project_sequence(id).ok_or_else(|| invalid("project document is invalid"))?;
            if sequence == 0 || catalog.projects.iter().any(|project| project.id == id) {
                return Err(invalid("project document is invalid"));
            }
            let name = object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("project document is invalid"))?;
            let name = validated_name(name).map_err(|_| invalid("project document is invalid"))?;
            let path = object
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("project document is invalid"))?;
            if path.len() > MAX_PROJECT_PATH_BYTES {
                return Err(invalid("project document is invalid"));
            }
            let path = validate_stored_project_root(path)?;
            if catalog.projects.iter().any(|project| project.path == path) {
                return Err(invalid("project document is invalid"));
            }
            catalog.projects.push(Project {
                id: id.to_owned(),
                name: name.to_owned(),
                path,
            });
            max_sequence = max_sequence.max(sequence);
        }
        let derived = max_sequence.saturating_add(1).max(1);
        catalog.next = match document.get(NEXT_FIELD) {
            Some(value) => {
                let next = value
                    .as_u64()
                    .ok_or_else(|| invalid("project document is invalid"))?;
                if next < derived {
                    return Err(invalid("project document is invalid"));
                }
                next
            }
            None => derived,
        };
        Ok(catalog)
    }

    /// Loads a catalog, treating a missing file as an empty catalog.
    pub fn load(path: &Path) -> Result<Option<Self>, ProjectError> {
        use std::io::Read;
        // Atomic publication replaces the named file, not a symlink target.
        // Never read through a link and then silently replace it at startup.
        if std::fs::symlink_metadata(path).is_ok_and(|meta| !meta.is_file()) {
            return Err(invalid("project catalog must be a regular file"));
        }
        let mut catalog = match std::fs::File::open(path) {
            Ok(file) => {
                let mut text = String::new();
                file.take(MAX_DOCUMENT_BYTES as u64 + 1)
                    .read_to_string(&mut text)
                    .map_err(|_| error(ProjectErrorKind::Io, "project list could not be read"))?;
                Some(Self::from_json(&text)?)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => {
                return Err(error(
                    ProjectErrorKind::Io,
                    "project list could not be read",
                ));
            }
        };
        if let Some(label) = load_startup_label(&startup_label_path(path))? {
            catalog.get_or_insert_with(Self::default).startup_label = Some(label);
        }
        Ok(catalog)
    }

    /// Atomically writes the catalog with owner-only permissions on Unix.
    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        let document = self.to_json();
        if document.len() > MAX_DOCUMENT_BYTES {
            return Err(invalid("project document is too large"));
        }
        write_project_data(path, document.as_bytes())
    }

    pub fn save_startup_label(&self, catalog_path: &Path) -> Result<(), ProjectError> {
        let (path, name) = self
            .startup_label
            .as_ref()
            .ok_or_else(|| invalid("startup project label is missing"))?;
        write_project_data(
            &startup_label_path(catalog_path),
            serde_json::json!({"path":startup_label_root(path)?,"name":name})
                .to_string()
                .as_bytes(),
        )
    }
}

fn project_sequence(id: &str) -> Option<u64> {
    let digits = id.strip_prefix("project-")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse::<u64>().ok())
        .flatten()
}

fn derived_next(projects: &[Project]) -> u64 {
    projects
        .iter()
        .filter_map(|project| project_sequence(&project.id))
        .max()
        .unwrap_or(0)
        .saturating_add(1)
        .max(1)
}

/// Held across the reload, edit, and atomic save so another process cannot
/// replace the catalog in between. The lock file is a stable sibling of the
/// catalog (atomic rename replaces the catalog inode), created owner-only on
/// Unix, and released when the file handle drops.
struct ProjectLock {
    _file: std::fs::File,
}

impl ProjectLock {
    fn acquire(path: &Path) -> Result<Self, ProjectError> {
        let unavailable = || error(ProjectErrorKind::Io, "project list could not be locked");
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if parent != Path::new(".") {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(parent).map_err(|_| unavailable())?;
        }
        let lock_path = parent.join(PROJECT_LOCK_FILE_NAME);
        match std::fs::symlink_metadata(&lock_path) {
            Ok(metadata) if !metadata.is_file() => return Err(unavailable()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(unavailable()),
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&lock_path).map_err(|_| unavailable())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata().map_err(|_| unavailable())?;
            let named = std::fs::symlink_metadata(&lock_path).map_err(|_| unavailable())?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.mode() & 0o077 != 0
                || (meta.dev(), meta.ino()) != (named.dev(), named.ino())
            {
                return Err(unavailable());
            }
        }
        let deadline = Instant::now() + PROJECT_LOCK_TIMEOUT;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline {
                        return Err(error(ProjectErrorKind::Io, "project list is busy"));
                    }
                    std::thread::sleep(PROJECT_LOCK_RETRY);
                }
                Err(std::fs::TryLockError::Error(_)) => return Err(unavailable()),
            }
        }
    }
}

fn startup_label_root(path: &Path) -> Result<&str, ProjectError> {
    path.to_str()
        .filter(|text| {
            path.is_absolute() && text.len() <= MAX_PROJECT_PATH_BYTES && !text.contains('\0')
        })
        .ok_or_else(|| invalid("startup project path cannot be saved"))
}

fn startup_label_path(catalog_path: &Path) -> PathBuf {
    catalog_path.with_file_name("startup-project-label.json")
}

fn load_startup_label(path: &Path) -> Result<Option<(PathBuf, String)>, ProjectError> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(error(
                ProjectErrorKind::Io,
                "startup project label could not be read",
            ));
        }
    };
    let invalid_label = || invalid("startup project label is invalid");
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid_label())?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid_label());
    }
    let label: Value = serde_json::from_slice(&bytes).map_err(|_| invalid_label())?;
    let label = label
        .as_object()
        .filter(|label| label.len() == 2)
        .ok_or_else(invalid_label)?;
    let path = label
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(invalid_label)?;
    startup_label_root(Path::new(path)).map_err(|_| invalid_label())?;
    let name = label
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(invalid_label)?;
    Ok(Some((
        PathBuf::from(path),
        validated_name(name)?.to_owned(),
    )))
}

fn validated_name(name: &str) -> Result<&str, ProjectError> {
    let name = name.trim();
    if name.is_empty() || name.len() > MAX_PROJECT_NAME_BYTES || name.chars().any(char::is_control)
    {
        return Err(invalid("project name is invalid"));
    }
    Ok(name)
}

#[cfg(unix)]
pub fn write_project_data(path: &Path, contents: &[u8]) -> Result<(), ProjectError> {
    let io_error = || error(ProjectErrorKind::Io, "project list could not be written");
    let parent = path.parent().ok_or_else(io_error)?;
    let pid = std::process::id();
    let mut attempts = 0;
    loop {
        let nonce = SAVE_NONCE.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let temporary = parent.join(format!(".nxa-projects-{pid}-{nanos}-{nonce}.tmp"));
        let mut file = match create_temp(&temporary) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempts < 8 => {
                attempts += 1;
                continue;
            }
            Err(_) => return Err(io_error()),
            Ok(file) => file,
        };
        if file.write_all(contents).is_err()
            || restrict_owner_only(&temporary).is_err()
            || file.sync_all().is_err()
        {
            drop(file);
            let _ = std::fs::remove_file(&temporary);
            return Err(io_error());
        }
        drop(file);
        if std::fs::rename(&temporary, path).is_err() {
            let _ = std::fs::remove_file(&temporary);
            return Err(io_error());
        }
        return Ok(());
    }
}

#[cfg(not(unix))]
pub fn write_project_data(_: &Path, _: &[u8]) -> Result<(), ProjectError> {
    Err(error(
        ProjectErrorKind::Io,
        "private project persistence is unavailable on Windows",
    ))
}

/// Returns the catalog path next to a configuration document.
#[must_use]
pub fn path_near_config(config_path: &Path) -> PathBuf {
    config_path.with_file_name(PROJECTS_FILE_NAME)
}

/// Create or reuse the default after real-tool selection and authentication.
/// Never create a parent or follow a redirect at the workspace leaf.
#[cfg(any(
    unix,
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
pub fn default_workspace() -> Option<PathBuf> {
    #[cfg(unix)]
    let home = {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if !home.is_absolute() {
            return None;
        }
        home.canonicalize().ok()?
    };
    #[cfg(not(unix))]
    let home = {
        let home = nxa_windows::app_data::user_profile().ok()?;
        let profile = nxa_windows::ntfs::BoundRoot::open(&home).ok()?;
        // The Windows file tools also bind USERPROFILE. Both sources must
        // identify the same directory before creating anything.
        if nxa_windows::ntfs::BoundRoot::open(Path::new(&std::env::var_os("USERPROFILE")?))
            .ok()?
            .identity()
            != profile.identity()
        {
            return None;
        }
        home
    };
    create_default_workspace_at(&home)
}

#[cfg(any(
    unix,
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
fn create_default_workspace_at(home: &Path) -> Option<PathBuf> {
    #[cfg(unix)]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
    home.parent()?;
    let path = home.join("nxa-workspace");
    if let Err(error) = builder.create(&path)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return None;
    }
    #[cfg(unix)]
    if validate_project_root(&path).ok()? != path {
        return None;
    }
    #[cfg(not(unix))]
    nxa_windows::ntfs::BoundRoot::open(&path).ok()?;
    Some(path)
}

/// Canonicalizes and validates an existing project root. The home directory,
/// any ancestor of it, the filesystem root, broad system roots, and known
/// credential directories are refused. This is a bounded access decision, not
/// secret detection.
pub fn validate_project_root(path: &Path) -> Result<PathBuf, ProjectError> {
    if !path.is_absolute() {
        return Err(invalid("project path must be absolute"));
    }
    let canonical =
        std::fs::canonicalize(path).map_err(|_| invalid("project path is unavailable"))?;
    let metadata =
        std::fs::metadata(&canonical).map_err(|_| invalid("project path is unavailable"))?;
    if !metadata.is_dir() {
        return Err(invalid("project path must be a directory"));
    }
    if canonical.to_str().is_none()
        || canonical
            .to_str()
            .is_some_and(|text| text.len() > MAX_PROJECT_PATH_BYTES)
    {
        return Err(invalid("project path is invalid"));
    }
    reject_broad_or_protected(&canonical)?;
    Ok(canonical)
}

/// Rejects paths outside project scope without requiring the candidate to
/// exist. Stored paths are canonical strings, so their lexical bounds can be
/// checked even while an unrelated directory is missing.
fn reject_broad_or_protected(path: &Path) -> Result<(), ProjectError> {
    if path.parent().is_none() {
        return Err(invalid("project path is too broad"));
    }
    for broad in BROAD_ROOTS {
        let literal = Path::new(broad);
        if path == literal
            || std::fs::canonicalize(literal).is_ok_and(|canonical| path == canonical)
        {
            return Err(invalid("project path is too broad"));
        }
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    let home_canonical = std::fs::canonicalize(&home).ok();
    for candidate in [Some(home.clone()), home_canonical].into_iter().flatten() {
        if path == candidate || candidate.starts_with(path) {
            return Err(invalid("project path is too broad"));
        }
    }
    for relative in PROTECTED_HOME_DIRS {
        let literal = home.join(relative);
        let canonical = std::fs::canonicalize(&literal).ok();
        for protected in std::iter::once(literal).chain(canonical) {
            if path == protected || protected.starts_with(path) {
                return Err(invalid("project path contains protected credentials"));
            }
        }
    }
    Ok(())
}

/// Validates the lexical form of a stored project path before checking its
/// filesystem identity. Invalid, non-normalized, broad, or protected paths
/// remain fatal catalog errors.
fn stored_root_path(text: &str) -> Result<PathBuf, ProjectError> {
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return Err(invalid("project path must be absolute"));
    }
    if path.parent().is_none() {
        return Err(invalid("project path is too broad"));
    }
    if text.len() > MAX_PROJECT_PATH_BYTES
        || text.contains('\0')
        || !normalized_absolute_path(text, &path)
    {
        return Err(invalid("project path is invalid"));
    }
    reject_broad_or_protected(&path)?;
    Ok(path)
}

#[cfg(unix)]
fn normalized_absolute_path(text: &str, _path: &Path) -> bool {
    text.len() > 1
        && text.starts_with('/')
        && !text.ends_with('/')
        && !text.contains("//")
        && text
            .split('/')
            .skip(1)
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

#[cfg(not(unix))]
fn normalized_absolute_path(text: &str, path: &Path) -> bool {
    path.components().collect::<PathBuf>().as_os_str() == text
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
}

/// Validates one stored catalog root. A missing directory is preserved as an
/// unavailable entry; a symlink component, non-directory, invalid path, or
/// canonical alias mismatch is rejected as a changed identity.
fn validate_stored_project_root(text: &str) -> Result<PathBuf, ProjectError> {
    let path = stored_root_path(text)?;
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component.as_os_str());
        match std::fs::symlink_metadata(&prefix) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(invalid("project path identity changed"));
                }
                if !metadata.is_dir() {
                    return Err(invalid("project path must be a directory"));
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                ) =>
            {
                return Ok(path);
            }
            Err(_) => return Err(invalid("project path is unavailable")),
        }
    }
    let canonical = path
        .canonicalize()
        .map_err(|_| invalid("project path is unavailable"))?;
    if canonical != path {
        return Err(invalid("project path identity changed"));
    }
    Ok(path)
}

#[cfg(unix)]
fn create_temp(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(unix)]
fn restrict_owner_only(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn temp_directory(label: &str) -> PathBuf {
        let nonce = SAVE_NONCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "nxa-projects-{label}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn paths_are_canonical_bounded_and_not_broad_roots() {
        let root = temp_directory("validate");
        let project = root.join("workspace");
        std::fs::create_dir_all(&project).unwrap();
        let canonical = std::fs::canonicalize(&project).unwrap();
        assert_eq!(validate_project_root(&project).unwrap(), canonical);
        assert!(validate_project_root(Path::new("/")).is_err());
        if Path::new("/etc").is_dir() {
            assert!(validate_project_root(Path::new("/etc")).is_err());
        }
        assert!(validate_project_root(Path::new("relative")).is_err());
        assert!(validate_project_root(&root.join("missing")).is_err());
        assert!(validate_project_root(&project.join("file")).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn catalog_adds_removes_and_round_trips() {
        let root = temp_directory("catalog");
        let one = root.join("one");
        let two = root.join("two");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        let mut catalog = ProjectCatalog::default();
        let first = catalog.add("First", &one).unwrap();
        assert_eq!(first.id, "project-1");
        assert_eq!(first.name, "First");
        assert_eq!(
            catalog.add("Again", &one).unwrap_err().kind(),
            ProjectErrorKind::Conflict
        );
        let second = catalog.add("Second", &two).unwrap();
        assert_eq!(second.id, "project-2");
        assert_eq!(catalog.projects().len(), 2);

        let encoded = catalog.to_json();
        let decoded = ProjectCatalog::from_json(&encoded).unwrap();
        assert_eq!(decoded, catalog);

        let path = root.join("projects.json");
        catalog.save(&path).unwrap();
        assert_eq!(ProjectCatalog::load(&path).unwrap(), Some(catalog.clone()));
        catalog.remove(&second.id).unwrap();
        assert!(catalog.find(&second.id).is_none());
        assert!(catalog.remove(&second.id).is_err());
        assert_eq!(
            ProjectCatalog::load(&root.join("missing.json")).unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn oversized_rename_does_not_overwrite_catalog() {
        let root = temp_directory("rename-size");
        let path = root.join("projects.json");
        let mut catalog = ProjectCatalog::default();
        // Use synthetic entries to hit the document boundary independently of
        // the host filesystem's path length limit.
        for index in 1..=MAX_PROJECTS {
            catalog.projects.push(Project {
                id: format!("project-{index}"),
                name: "a".to_owned(),
                path: root.join(index.to_string()),
            });
        }
        let padding = MAX_DOCUMENT_BYTES - catalog.to_json().len();
        for (index, project) in catalog.projects.iter_mut().enumerate() {
            project.path.push(
                "x".repeat(
                    padding / MAX_PROJECTS - 1 + usize::from(index < padding % MAX_PROJECTS),
                ),
            );
        }
        let original = catalog.to_json();
        assert_eq!(original.len(), MAX_DOCUMENT_BYTES);
        catalog.save(&path).unwrap();
        catalog.rename("project-1", "ab", None).unwrap();
        assert_eq!(
            catalog.save(&path).unwrap_err().kind(),
            ProjectErrorKind::Invalid
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn startup_rename_rejects_non_utf8_root() {
        use std::os::unix::ffi::OsStrExt;

        let root = Path::new(std::ffi::OsStr::from_bytes(b"/workspace/\xff"));
        let mut catalog = ProjectCatalog::default();
        assert_eq!(
            catalog
                .rename(DEFAULT_PROJECT_ID, "New name", Some(root.to_owned()))
                .unwrap_err()
                .kind(),
            ProjectErrorKind::Invalid
        );
        assert!(catalog.startup_name(root).is_none());
    }

    #[test]
    fn invalid_documents_are_rejected() {
        for text in [
            "not-json",
            "[]",
            r#"{"revision":2,"projects":[]}"#,
            r#"{"revision":1,"projects":[{"id":"bad","name":"x","path":"/"}]}"#,
            r#"{"revision":1,"projects":[{"id":"project-1","name":"","path":"/"}]}"#,
            r#"{"revision":1,"projects":[],"extra":true}"#,
            r#"{"revision":1,"revision":1,"projects":[]}"#,
        ] {
            assert!(ProjectCatalog::from_json(text).is_err(), "{text}");
        }
    }

    #[test]
    fn conflict_constructor_is_static_and_typed() {
        let error = ProjectError::conflict("custom conflict");
        assert_eq!(error.kind(), ProjectErrorKind::Conflict);
        assert_eq!(error.message(), "custom conflict");
        assert_eq!(error.to_string(), "custom conflict");
    }

    #[test]
    fn id_high_water_survives_deletion_and_reload() {
        let root = temp_directory("high-water");
        let one = root.join("one");
        let two = root.join("two");
        let three = root.join("three");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        std::fs::create_dir_all(&three).unwrap();
        let canonical_one = std::fs::canonicalize(&one).unwrap();

        let mut catalog = ProjectCatalog::default();
        let first = catalog.add("One", &one).unwrap();
        let second = catalog.add("Two", &two).unwrap();
        assert_eq!(first.id, "project-1");
        assert_eq!(second.id, "project-2");
        catalog.remove(&second.id).unwrap();
        let encoded = catalog.to_json();
        assert_eq!(ProjectCatalog::from_json(&encoded).unwrap(), catalog);

        let path = root.join("projects.json");
        catalog.save(&path).unwrap();
        let mut loaded = ProjectCatalog::load(&path).unwrap().unwrap();
        assert_eq!(loaded, catalog);
        let third = loaded.add("Three", &three).unwrap();
        assert_eq!(third.id, "project-3");

        loaded.save(&path).unwrap();
        let mut reloaded = ProjectCatalog::load(&path).unwrap().unwrap();
        reloaded.remove(&first.id).unwrap();
        reloaded.save(&path).unwrap();
        let mut restarted = ProjectCatalog::load(&path).unwrap().unwrap();
        assert_eq!(restarted.projects().len(), 1);
        assert_eq!(restarted.add("Again", &one).unwrap().id, "project-4");

        // A legacy document without the optional high-water field derives it
        // from stored IDs and remains readable.
        let legacy = format!(
            r#"{{"revision":1,"projects":[{{"id":"project-7","name":"Seven","path":{}}}]}}"#,
            serde_json::json!(canonical_one.to_str().unwrap())
        );
        let mut legacy_catalog = ProjectCatalog::from_json(&legacy).unwrap();
        assert_eq!(legacy_catalog.add("Eight", &two).unwrap().id, "project-8");

        for text in [
            r#"{"revision":1,"projects":[],"next":0}"#.to_owned(),
            r#"{"revision":1,"projects":[],"next":"2"}"#.to_owned(),
            format!(
                r#"{{"revision":1,"projects":[{{"id":"project-2","name":"Two","path":{}}}],"next":2}}"#,
                serde_json::json!(std::fs::canonicalize(&two).unwrap().to_str().unwrap())
            ),
        ] {
            assert!(ProjectCatalog::from_json(&text).is_err(), "{text}");
        }
        let mut explicit =
            ProjectCatalog::from_json(r#"{"revision":1,"projects":[],"next":5}"#).unwrap();
        assert_eq!(explicit.add("One", &one).unwrap().id, "project-5");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn missing_project_roots_are_preserved_and_never_silently_valid() {
        let root = temp_directory("missing-root");
        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let one = root.join("one");
        let two = root.join("two");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        let path = root.join("projects.json");
        let mut catalog = ProjectCatalog::default();
        let first = catalog.add("One", &one).unwrap();
        catalog.save(&path).unwrap();

        std::fs::remove_dir_all(&one).unwrap();
        let loaded = ProjectCatalog::load(&path).unwrap().unwrap();
        assert_eq!(loaded.projects().len(), 1);
        assert_eq!(loaded.projects()[0], first);
        assert!(!loaded.projects()[0].available());

        let added = ProjectCatalog::update(&path, |latest| {
            assert_eq!(latest.projects().len(), 1);
            assert!(!latest.projects()[0].available());
            latest.add("Two", &two)
        })
        .unwrap();
        assert_eq!(added.id, "project-2");
        let loaded = ProjectCatalog::load(&path).unwrap().unwrap();
        assert_eq!(loaded.projects().len(), 2);
        assert!(!loaded.projects()[0].available());
        assert!(loaded.projects()[1].available());

        // Recreating the directory validates it again; availability was never
        // cached as true while the root was missing.
        std::fs::create_dir_all(&first.path).unwrap();
        assert!(loaded.projects()[0].available());
        let reloaded = ProjectCatalog::load(&path).unwrap().unwrap();
        assert!(reloaded.projects()[0].available());

        let missing = canonical_root.join("missing").join("deep");
        let document = serde_json::json!({
            "revision": 1,
            "projects": [{"id": "project-9", "name": "Missing", "path": missing.to_str().unwrap()}]
        });
        let parsed = ProjectCatalog::from_json(&document.to_string()).unwrap();
        assert_eq!(parsed.projects()[0].path, missing);
        assert!(!parsed.projects()[0].available());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stored_paths_reject_invalid_and_changed_symlink_identities() {
        use std::os::unix::fs::symlink;

        let root = temp_directory("identity");
        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let project = root.join("project");
        let other = root.join("other");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let path = root.join("projects.json");
        let mut catalog = ProjectCatalog::default();
        let entry = catalog.add("Project", &project).unwrap();
        catalog.save(&path).unwrap();
        assert!(entry.available());

        for bad in [
            "relative/path".to_owned(),
            "/".to_owned(),
            "/etc".to_owned(),
            format!("{}/", canonical_root.display()),
            format!("{}/one/../two", canonical_root.display()),
            format!("{}/one//two", canonical_root.display()),
            format!("{}\0bad", canonical_root.display()),
        ] {
            let document = serde_json::json!({
                "revision": 1,
                "projects": [{"id": "project-1", "name": "Bad", "path": bad}]
            });
            assert!(
                ProjectCatalog::from_json(&document.to_string()).is_err(),
                "{bad}"
            );
        }
        let alias = root.join("alias");
        symlink(std::fs::canonicalize(&project).unwrap(), &alias).unwrap();
        let document = serde_json::json!({
            "revision": 1,
            "projects": [{"id": "project-1", "name": "Alias", "path": alias.to_str().unwrap()}]
        });
        assert!(ProjectCatalog::from_json(&document.to_string()).is_err());

        // Replacing the admitted directory with a symlink to another directory
        // changes its identity and is refused instead of following the target.
        std::fs::remove_dir_all(&project).unwrap();
        symlink(std::fs::canonicalize(&other).unwrap(), &project).unwrap();
        assert_eq!(
            ProjectCatalog::load(&path).unwrap_err().kind(),
            ProjectErrorKind::Invalid
        );
        assert!(!entry.available());

        std::fs::remove_file(&project).unwrap();
        symlink(root.join("nowhere"), &project).unwrap();
        assert!(ProjectCatalog::load(&path).is_err());

        std::fs::remove_file(&project).unwrap();
        std::fs::write(&project, b"not a directory").unwrap();
        assert!(ProjectCatalog::load(&path).is_err());
        std::fs::remove_file(&project).unwrap();
        let missing = ProjectCatalog::load(&path).unwrap().unwrap();
        assert!(!missing.projects()[0].available());
        std::fs::create_dir_all(&project).unwrap();
        assert!(ProjectCatalog::load(&path).unwrap().unwrap().projects()[0].available());

        let tree = root.join("tree");
        let child = tree.join("child");
        std::fs::create_dir_all(&child).unwrap();
        let nested_path = root.join("nested-projects.json");
        let mut nested = ProjectCatalog::default();
        nested.add("Child", &child).unwrap();
        nested.save(&nested_path).unwrap();
        let moved = root.join("tree-moved");
        std::fs::rename(&tree, &moved).unwrap();
        symlink(&moved, &tree).unwrap();
        assert!(ProjectCatalog::load(&nested_path).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn update_locks_reloads_rechecks_and_saves_only_when_changed() {
        let root = temp_directory("update");
        let one = root.join("one");
        let two = root.join("two");
        let startup = root.join("startup");
        std::fs::create_dir_all(&one).unwrap();
        std::fs::create_dir_all(&two).unwrap();
        std::fs::create_dir_all(&startup).unwrap();
        let path = root.join("projects.json");

        let value = ProjectCatalog::update(&path, |catalog| {
            assert!(catalog.projects().is_empty());
            Ok(5u8)
        })
        .unwrap();
        assert_eq!(value, 5);
        assert!(!path.exists());

        let first = ProjectCatalog::update(&path, |catalog| catalog.add("One", &one)).unwrap();
        assert_eq!(first.id, "project-1");
        let before = std::fs::read(&path).unwrap();
        let unchanged =
            ProjectCatalog::update(&path, |catalog| Ok(catalog.projects().len())).unwrap();
        assert_eq!(unchanged, 1);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let rejected = ProjectCatalog::update(&path, |catalog| -> Result<(), ProjectError> {
            catalog.add("Two", &two).unwrap();
            Err(ProjectError::conflict("stop"))
        })
        .unwrap_err();
        assert_eq!(rejected, ProjectError::conflict("stop"));
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let second = ProjectCatalog::update(&path, |catalog| {
            assert!(catalog.find(&first.id).is_some());
            catalog.add("Two", &two)
        })
        .unwrap();
        assert_eq!(second.id, "project-2");
        assert_eq!(
            ProjectCatalog::load(&path)
                .unwrap()
                .unwrap()
                .projects()
                .len(),
            2
        );

        use std::os::unix::fs::PermissionsExt;
        let lock = root.join(PROJECT_LOCK_FILE_NAME);
        assert_eq!(
            std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        std::fs::write(&path, b"not-json").unwrap();
        let called = std::cell::Cell::new(false);
        let result: Result<(), ProjectError> = ProjectCatalog::update(&path, |_| {
            called.set(true);
            Ok(())
        });
        assert!(result.is_err());
        assert!(!called.get());
        assert_eq!(std::fs::read(&path).unwrap(), b"not-json");
        std::fs::write(&path, &before).unwrap();

        let startup_root = std::fs::canonicalize(&startup).unwrap();
        ProjectCatalog::update(&path, |catalog| {
            catalog.rename(DEFAULT_PROJECT_ID, "Startup", Some(startup_root.clone()))
        })
        .unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "a startup label edit does not rewrite the catalog document"
        );
        assert_eq!(
            ProjectCatalog::load(&path)
                .unwrap()
                .unwrap()
                .startup_name(&startup_root),
            Some("Startup")
        );

        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock)
            .unwrap();
        held.try_lock().unwrap();
        let started = Instant::now();
        let busy_called = std::cell::Cell::new(false);
        let busy: Result<(), ProjectError> = ProjectCatalog::update(&path, |_| {
            busy_called.set(true);
            Ok(())
        });
        assert!(
            matches!(busy, Err(ref error) if error.kind() == ProjectErrorKind::Io && error.message() == "project list is busy"),
            "{busy:?}"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!busy_called.get());
        drop(held);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn concurrent_updates_merge_without_losing_or_duplicating_projects() {
        use std::sync::{Arc, Barrier};

        let root = temp_directory("race");
        let path = root.join("projects.json");
        let count = 6usize;
        let mut dirs = Vec::new();
        for index in 0..count {
            let directory = root.join(format!("dir-{index}"));
            std::fs::create_dir_all(&directory).unwrap();
            dirs.push(directory);
        }
        let barrier = Arc::new(Barrier::new(count));
        let mut handles = Vec::new();
        for (index, directory) in dirs.iter().cloned().enumerate() {
            let path = path.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                ProjectCatalog::update(&path, |catalog| {
                    std::thread::sleep(Duration::from_millis(25));
                    catalog.add(&format!("Dir {index}"), &directory)
                })
            }));
        }
        let mut ids = std::collections::BTreeSet::new();
        for handle in handles {
            let project = handle.join().unwrap().unwrap();
            assert!(ids.insert(project.id.clone()), "duplicate {}", project.id);
        }
        let loaded = ProjectCatalog::load(&path).unwrap().unwrap();
        assert_eq!(loaded.projects().len(), count);
        for directory in &dirs {
            let canonical = std::fs::canonicalize(directory).unwrap();
            assert_eq!(
                loaded
                    .projects()
                    .iter()
                    .filter(|project| project.path == canonical)
                    .count(),
                1
            );
        }

        let same = root.join("same");
        std::fs::create_dir_all(&same).unwrap();
        let same_path = same.join("projects.json");
        let shared_directory = same.join("workspace");
        std::fs::create_dir_all(&shared_directory).unwrap();
        let barrier = Arc::new(Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let path = same_path.clone();
            let directory = shared_directory.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                ProjectCatalog::update(&path, |catalog| {
                    std::thread::sleep(Duration::from_millis(20));
                    catalog.add("Workspace", &directory)
                })
            }));
        }
        let mut winners = 0;
        let mut conflicts = 0;
        for handle in handles {
            match handle.join().unwrap() {
                Ok(_) => winners += 1,
                Err(error) => {
                    assert_eq!(error.kind(), ProjectErrorKind::Conflict);
                    conflicts += 1;
                }
            }
        }
        assert_eq!((winners, conflicts), (1, 3));
        assert_eq!(
            ProjectCatalog::load(&same_path)
                .unwrap()
                .unwrap()
                .projects()
                .len(),
            1
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn catalog_keeps_the_32_project_cap() {
        let root = temp_directory("cap");
        let canonical_root = std::fs::canonicalize(&root).unwrap();
        let mut dirs = Vec::new();
        for index in 1..=MAX_PROJECTS + 1 {
            let directory = canonical_root.join(format!("p-{index}"));
            std::fs::create_dir_all(&directory).unwrap();
            dirs.push(directory);
        }
        let mut catalog = ProjectCatalog::default();
        for (index, directory) in dirs.iter().take(MAX_PROJECTS).enumerate() {
            catalog.add(&format!("P{}", index + 1), directory).unwrap();
        }
        assert_eq!(catalog.projects().len(), MAX_PROJECTS);
        let full = catalog.add("Overflow", &dirs[MAX_PROJECTS]).unwrap_err();
        assert_eq!(full.kind(), ProjectErrorKind::Conflict);
        assert_eq!(full.message(), "project list is full");

        let highest = catalog.projects()[MAX_PROJECTS - 1].clone();
        catalog.remove(&highest.id).unwrap();
        let replacement = catalog.add("Replacement", &dirs[MAX_PROJECTS]).unwrap();
        assert_eq!(replacement.id, "project-33");
        assert_eq!(catalog.projects().len(), MAX_PROJECTS);
        assert_eq!(
            ProjectCatalog::from_json(&catalog.to_json()).unwrap(),
            catalog
        );
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(all(test, not(unix)))]
mod windows_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn temp_directory(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "nxa-projects-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::canonicalize(path).unwrap()
    }

    #[test]
    fn default_workspace_creates_and_reuses_synthetic_home() {
        let home = temp_directory("default-reuse");
        let workspace = home.join("nxa-workspace");
        assert_eq!(create_default_workspace_at(&home), Some(workspace.clone()));
        assert!(workspace.is_dir());
        let marker = workspace.join("keep.txt");
        std::fs::write(&marker, b"keep").unwrap();
        assert_eq!(create_default_workspace_at(&home), Some(workspace.clone()));
        assert_eq!(std::fs::read(&marker).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn default_workspace_refuses_file_and_missing_parent() {
        let home = temp_directory("default-refuse");
        let workspace = home.join("nxa-workspace");
        std::fs::write(&workspace, b"not a directory").unwrap();
        assert_eq!(create_default_workspace_at(&home), None);
        assert_eq!(std::fs::read(&workspace).unwrap(), b"not a directory");
        assert_eq!(
            create_default_workspace_at(&home.join("missing").join("profile")),
            None
        );
        let _ = std::fs::remove_dir_all(home);
    }
}
