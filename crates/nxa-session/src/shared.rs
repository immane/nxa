//! Read-only access to an App/Server/Web session store for the TUI.
//!
//! The App/Server/Web side keeps its private single-writer store and file
//! formats unchanged. The TUI reads the published snapshot and append-only
//! journal opportunistically, filters sessions by the current project, and
//! copies one selected history into its own local store before continuation.
//! This module never opens the shared store for writing, breaks its lock, or
//! repairs its journal.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use nxa_config::projects::{ProjectCatalog, path_near_config};
use nxa_core::{
    AgentError, SessionCheckpoint, SessionId, SessionMetadata, SessionStore, SourceRecord,
    ToolIntentRecord, ToolOutcomeRecord,
};

use super::{
    RecoveredSession, atomic_write, check_keys, decode, field, load_operations_from, number,
    operations_path_for, read_snapshot, recover_session, store_error, sync_directory,
};

pub(super) const BINDINGS_FILE_NAME: &str = "tui-session-projects.json";
const BINDINGS_REVISION: u64 = 1;
const MAX_BINDINGS_BYTES: usize = 1024 * 1024;
const MAX_BINDING_ENTRIES: usize = nxa_core::store::MAX_SESSIONS + 64;
// The server retains up to 128 live sessions in addition to saved sessions.
const MAX_SERVER_BINDINGS: usize = nxa_core::store::MAX_SESSIONS + 128;
const MAX_PROJECT_BINDINGS_BYTES: usize = 128 * 1024;
const MAX_PROJECT_ID_BYTES: usize = 128;
const MAX_PATH_BYTES: usize = 4096;

/// Read-only location of one App/Server/Web session store plus the project
/// identity used to select visible sessions.
#[derive(Debug, Clone)]
#[cfg_attr(not(unix), allow(dead_code))]
pub struct SharedHistorySource {
    directory: Option<PathBuf>,
    workspace_root: Option<PathBuf>,
    projects_path: Option<PathBuf>,
    default_project_root: Option<PathBuf>,
}

impl SharedHistorySource {
    /// Binds a shared store to the TUI's current workspace. The workspace,
    /// catalog project roots and optional default project root are matched by
    /// canonical path.
    #[must_use]
    pub fn new(
        directory: PathBuf,
        workspace_root: PathBuf,
        user_config_path: Option<&Path>,
        default_project_root: Option<PathBuf>,
    ) -> Self {
        Self::scoped(
            Some(directory),
            Some(&workspace_root),
            user_config_path.map(path_near_config),
            default_project_root,
        )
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

    /// Whether a published shared snapshot exists for a usable workspace.
    /// This does not determine authorization for local sessions.
    #[must_use]
    pub fn source_present(&self) -> bool {
        #[cfg(unix)]
        {
            if self.workspace_root.is_none() {
                return false;
            }
            let Some(directory) = &self.directory else {
                return false;
            };
            let snapshot = directory.join("session-store.json");
            match fs::symlink_metadata(snapshot) {
                Ok(_) => true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                Err(_) => true,
            }
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// Lists only shared sessions bound to the TUI's current project.
    pub fn list_project_sessions(&self, limit: usize) -> Result<Vec<SessionMetadata>, AgentError> {
        #[cfg(unix)]
        {
            let Some(directory) = &self.directory else {
                return Ok(Vec::new());
            };
            let bindings = Self::load_project_bindings(directory)?;
            let catalog = if bindings.values().flatten().any(|id| id != "default") {
                self.load_catalog()?
            } else {
                None
            };
            let Some(store) = ReadOnlyFileSessionStore::open(directory)? else {
                return Err(store_error("shared session store was not found"));
            };
            let mut sessions = store.list_sessions(nxa_core::store::MAX_SESSIONS)?;
            sessions.retain(|entry| {
                self.binding_matches(
                    bindings
                        .get(entry.session.as_str())
                        .and_then(Option::as_deref),
                    catalog.as_ref(),
                )
            });
            sessions.truncate(limit);
            Ok(sessions)
        }
        #[cfg(not(unix))]
        {
            let _ = limit;
            Ok(Vec::new())
        }
    }

    /// Loads one selected shared session after verifying its project binding.
    /// The source store is never modified.
    pub fn load_project_session(
        &self,
        session: &SessionId,
    ) -> Result<RecoveredSession, AgentError> {
        #[cfg(unix)]
        {
            let directory = self
                .directory
                .as_deref()
                .ok_or_else(|| store_error("shared session store was not found"))?;
            let bindings = Self::load_project_bindings(directory)?;
            let bound = bindings.get(session.as_str()).and_then(Option::as_deref);
            let catalog = match bound {
                None | Some("default") => None,
                Some(_) => self.load_catalog()?,
            };
            if !self.binding_matches(bound, catalog.as_ref()) {
                return Err(store_error(
                    "saved session is not part of the current project",
                ));
            }
            let Some(store) = ReadOnlyFileSessionStore::open(directory)? else {
                return Err(store_error("shared session store was not found"));
            };
            recover_session(&store, session)
        }
        #[cfg(not(unix))]
        {
            let _ = session;
            Err(store_error(
                "shared session storage is unsupported on this platform",
            ))
        }
    }

    #[cfg(unix)]
    fn load_project_bindings(
        directory: &Path,
    ) -> Result<HashMap<String, Option<String>>, AgentError> {
        let path = directory.join("session-projects.json");
        let Some(bytes) = read_snapshot(&path)? else {
            return Ok(HashMap::new());
        };
        if bytes.len() > MAX_PROJECT_BINDINGS_BYTES {
            return Err(store_error("shared project bindings are invalid"));
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|_| store_error("shared project bindings are invalid"))?;
        let root = nxa_validation::parse_document_object(text, MAX_PROJECT_BINDINGS_BYTES)
            .map_err(|_| store_error("shared project bindings are invalid"))?;
        let object = root
            .as_object()
            .ok_or_else(|| store_error("shared project bindings are invalid"))?;
        if object.len() > MAX_SERVER_BINDINGS {
            return Err(store_error("shared project bindings are invalid"));
        }
        let mut entries = HashMap::with_capacity(object.len());
        for (session, value) in object {
            SessionId::new(session.clone())
                .map_err(|_| store_error("shared project bindings are invalid"))?;
            let entry = match value {
                serde_json::Value::Null => None,
                serde_json::Value::String(project) => {
                    if project.is_empty()
                        || project.len() > MAX_PROJECT_ID_BYTES
                        || project
                            .bytes()
                            .any(|byte| byte == 0 || byte.is_ascii_control())
                    {
                        return Err(store_error("shared project bindings are invalid"));
                    }
                    Some(project.clone())
                }
                _ => return Err(store_error("shared project bindings are invalid")),
            };
            entries.insert(session.clone(), entry);
        }
        Ok(entries)
    }

    #[cfg(unix)]
    fn load_catalog(&self) -> Result<Option<ProjectCatalog>, AgentError> {
        let Some(path) = &self.projects_path else {
            return Ok(None);
        };
        match ProjectCatalog::load(path) {
            Ok(None) => Err(store_error("shared project catalog is missing")),
            Ok(catalog) => Ok(catalog),
            Err(_) => Err(store_error("shared project catalog is invalid")),
        }
    }

    #[cfg(unix)]
    fn binding_matches(&self, project: Option<&str>, catalog: Option<&ProjectCatalog>) -> bool {
        let Some(workspace) = self.workspace_root.as_deref() else {
            return false;
        };
        match project {
            Some("default") => self.default_project_root.as_deref() == Some(workspace),
            Some(id) => catalog
                .and_then(|catalog| catalog.find(id))
                .is_some_and(|project| project.path == workspace),
            None => false,
        }
    }
}

/// Read-only snapshot plus journal view of one `FileSessionStore`. All write
/// operations fail; this type never repairs or truncates the shared files.
#[cfg(unix)]
struct ReadOnlyFileSessionStore {
    sessions: Vec<SessionCheckpoint>,
    source_records: Vec<SourceRecord>,
}

#[cfg(unix)]
impl ReadOnlyFileSessionStore {
    fn open(directory: &Path) -> Result<Option<Self>, AgentError> {
        Self::open_with_reader(directory, read_snapshot)
    }

    fn open_with_reader(
        directory: &Path,
        mut read: impl FnMut(&Path) -> Result<Option<Vec<u8>>, AgentError>,
    ) -> Result<Option<Self>, AgentError> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let metadata = match fs::symlink_metadata(directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(store_error("shared session store could not be read")),
        };
        if !metadata.file_type().is_dir()
            || metadata.permissions().mode() & 0o077 != 0
            || metadata.permissions().mode() & 0o700 != 0o700
        {
            return Err(store_error("shared session store directory is not private"));
        }
        let snapshot = directory.join("session-store.json");
        let identity = |path: &Path| {
            let metadata = fs::symlink_metadata(path).ok()?;
            metadata.file_type().is_file().then_some((
                metadata.dev(),
                metadata.ino(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        };
        let mut last_error = None;
        // The writer publishes the snapshot atomically and then removes its
        // journal. Retry when the snapshot identity changes around our read so
        // an old snapshot plus a newly removed journal cannot look complete.
        for _ in 0..3 {
            let before = identity(&snapshot);
            let Some(bytes) = read(&snapshot)? else {
                return Ok(None);
            };
            let loaded = (|| {
                let (sessions, mut intents, mut outcomes, mut source_records) = decode(&bytes)?;
                load_operations_from(
                    &operations_path_for(&snapshot),
                    &sessions,
                    &mut intents,
                    &mut outcomes,
                    &mut source_records,
                    false,
                )
                .map_err(|_| store_error("shared session store is invalid"))?;
                Ok((sessions, source_records))
            })();
            match loaded {
                Ok((sessions, source_records))
                    if before.is_some() && before == identity(&snapshot) =>
                {
                    return Ok(Some(Self {
                        sessions,
                        source_records,
                    }));
                }
                Ok(_) => {}
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| store_error("shared session store changed during read")))
    }
}

#[cfg(unix)]
impl SessionStore for ReadOnlyFileSessionStore {
    fn list_sessions(&self, limit: usize) -> Result<Vec<SessionMetadata>, AgentError> {
        let mut entries: Vec<_> = self
            .sessions
            .iter()
            .map(|checkpoint| SessionMetadata {
                session: checkpoint.session().clone(),
                logical_revision: checkpoint.logical_revision(),
            })
            .collect();
        entries.sort_by(|left, right| left.session.as_str().cmp(right.session.as_str()));
        entries.truncate(limit);
        Ok(entries)
    }

    fn load_session(&self, id: &SessionId) -> Result<SessionCheckpoint, AgentError> {
        self.sessions
            .iter()
            .find(|checkpoint| checkpoint.session() == id)
            .cloned()
            .ok_or_else(|| store_error("session was not found"))
    }

    fn save_checkpoint(&mut self, _checkpoint: &SessionCheckpoint) -> Result<(), AgentError> {
        Err(store_error("shared session history is read-only"))
    }

    fn record_intent(&mut self, _intent: &ToolIntentRecord) -> Result<(), AgentError> {
        Err(store_error("shared session history is read-only"))
    }

    fn record_outcome(&mut self, _outcome: &ToolOutcomeRecord) -> Result<(), AgentError> {
        Err(store_error("shared session history is read-only"))
    }

    fn load_source_records(
        &self,
        session: &SessionId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<SourceRecord>, AgentError> {
        Ok(self
            .source_records
            .iter()
            .filter(|record| record.session() == session && record.sequence() > after_sequence)
            .take(limit)
            .cloned()
            .collect())
    }
}

impl SharedHistorySource {
    pub(super) fn workspace_root(&self) -> Option<&Path> {
        self.workspace_root.as_deref()
    }

    pub(super) fn authorize_local(
        &self,
        path: &Path,
        session: &SessionId,
    ) -> Result<(), AgentError> {
        if read_tui_bindings(path)?.get(session) == self.workspace_root.as_ref()
            && self.workspace_root.is_some()
        {
            return Ok(());
        }
        Err(store_error(
            "saved session is not part of the current project",
        ))
    }

    /// Merges TUI-local saved metadata with project-matching shared sessions.
    /// Local sessions already copied from the shared store win by identity.
    pub(super) fn merge_sessions(
        &self,
        path: &Path,
        local: Vec<SessionMetadata>,
        limit: usize,
    ) -> Result<nxa_core::store::SessionListing, AgentError> {
        let bindings = read_tui_bindings(path)?;
        let local_ids: HashSet<SessionId> =
            local.iter().map(|entry| entry.session.clone()).collect();
        let mut merged: Vec<SessionMetadata> = local
            .into_iter()
            .filter(|entry| {
                bindings
                    .get(&entry.session)
                    .is_some_and(|bound| Some(bound) == self.workspace_root.as_ref())
            })
            .collect();
        // Only the optional shared read can degrade. A bad local sidecar
        // must never turn a scoped query into an unrestricted listing.
        let shared_unavailable = match self.list_project_sessions(nxa_core::store::MAX_SESSIONS) {
            Ok(shared) => {
                merged.extend(
                    shared
                        .into_iter()
                        .filter(|entry| !local_ids.contains(&entry.session)),
                );
                false
            }
            Err(_) => true,
        };
        merged.sort_by(|left, right| left.session.as_str().cmp(right.session.as_str()));
        merged.truncate(limit);
        Ok(nxa_core::store::SessionListing {
            sessions: merged,
            shared_unavailable,
        })
    }
}

pub(super) fn project_path(path: &Path) -> Result<&str, AgentError> {
    path.to_str()
        .filter(|s| path.is_absolute() && s.len() <= MAX_PATH_BYTES && !s.contains('\0'))
        .ok_or_else(|| store_error("workspace path is not valid for project bindings"))
}

/// Replay under the directory store's writer lock, before publishing its index.
pub(super) fn apply_binding(
    path: &Path,
    session: &SessionId,
    workspace: Option<&Path>,
    saved: &[SessionMetadata],
) -> Result<(), AgentError> {
    let mut bindings = read_tui_bindings(path)?;
    if let Some(root) = workspace {
        bindings.retain(|id, _| saved.iter().any(|entry| entry.session == *id));
        bindings.insert(session.clone(), root.to_owned());
    } else if bindings.remove(session).is_none() {
        return Ok(());
    }
    write_tui_bindings(path, &bindings)
}

fn read_tui_bindings(path: &Path) -> Result<HashMap<SessionId, PathBuf>, AgentError> {
    let Some(bytes) = read_snapshot(path)? else {
        return Ok(HashMap::new());
    };
    if bytes.len() > MAX_BINDINGS_BYTES {
        return Err(store_error("TUI session project bindings are invalid"));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| store_error("TUI session project bindings are invalid"))?;
    let root = nxa_validation::parse_document_object(text, MAX_BINDINGS_BYTES)
        .map_err(|_| store_error("TUI session project bindings are invalid"))?;
    check_keys(&root, &["revision", "sessions"])
        .map_err(|_| store_error("TUI session project bindings are invalid"))?;
    if number(field(&root, "revision")?)
        .map_err(|_| store_error("TUI session project bindings are invalid"))?
        != BINDINGS_REVISION
    {
        return Err(store_error(
            "TUI session project bindings revision is unsupported",
        ));
    }
    let entries = field(&root, "sessions")?
        .as_object()
        .ok_or_else(|| store_error("TUI session project bindings are invalid"))?;
    if entries.len() > MAX_BINDING_ENTRIES {
        return Err(store_error("TUI session project bindings are invalid"));
    }
    let mut bindings = HashMap::with_capacity(entries.len());
    for (session, value) in entries {
        let session = SessionId::new(session.clone())
            .map_err(|_| store_error("TUI session project bindings are invalid"))?;
        let project = value
            .as_str()
            .filter(|path| {
                !path.is_empty()
                    && path.len() <= MAX_PATH_BYTES
                    && !path.bytes().any(|byte| byte == 0)
            })
            .ok_or_else(|| store_error("TUI session project bindings are invalid"))?;
        bindings.insert(session, PathBuf::from(project));
    }
    Ok(bindings)
}

fn write_tui_bindings(
    path: &Path,
    bindings: &HashMap<SessionId, PathBuf>,
) -> Result<(), AgentError> {
    let mut ordered: Vec<_> = bindings.iter().collect();
    ordered.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));
    let sessions = ordered
        .into_iter()
        .map(|(session, project)| {
            let project = project
                .to_str()
                .ok_or_else(|| store_error("workspace path is not valid for project bindings"))?;
            Ok((
                session.as_str().to_owned(),
                serde_json::Value::String(project.to_owned()),
            ))
        })
        .collect::<Result<serde_json::Map<_, _>, AgentError>>()?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "revision": BINDINGS_REVISION,
        "sessions": sessions,
    }))
    .map_err(|_| store_error("TUI session project bindings could not be encoded"))?;
    if bytes.len() > MAX_BINDINGS_BYTES {
        return Err(store_error("TUI session project bindings are too large"));
    }
    let mut uncertain = false;
    atomic_write(path, &bytes, &mut uncertain, sync_directory)
        .map_err(|_| store_error("TUI session project bindings could not be written"))
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use nxa_core::store::StoredMessage;
    use nxa_core::{
        ModelContextItem, RunId, STORE_FORMAT_REVISION, SessionCheckpoint, SessionStore,
    };

    use super::*;
    use crate::{DirectorySessionStore, FileSessionStore};

    static NONCE: AtomicU64 = AtomicU64::new(0);

    struct Fixture {
        root: PathBuf,
        project: PathBuf,
        config_path: PathBuf,
        shared_directory: PathBuf,
        writer: FileSessionStore,
    }

    fn private_dir(path: &Path) {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn write_bindings(path: &Path, body: &serde_json::Value) {
        nxa_config::projects::write_project_data(path, body.to_string().as_bytes()).unwrap();
    }

    fn create_session(store: &mut FileSessionStore, id: &str, text: &str) {
        let session = SessionId::new(id).unwrap();
        let checkpoint = SessionCheckpoint::new(
            session.clone(),
            STORE_FORMAT_REVISION,
            1,
            vec![StoredMessage {
                source: "user".to_owned(),
                text: text.to_owned(),
                complete: true,
            }],
            "test-profile",
        )
        .unwrap();
        store.save_checkpoint(&checkpoint).unwrap();
        let run = RunId::new(format!("run-{id}")).unwrap();
        store
            .append_source_record(
                &SourceRecord::new(session, 1, run, ModelContextItem::user_text(text).unwrap())
                    .unwrap(),
            )
            .unwrap();
    }

    fn fixture(label: &str) -> Fixture {
        let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("nxa-shared-{label}-{}-{nonce}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        private_dir(&root);
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let project = fs::canonicalize(project).unwrap();
        let config_path = root.join("config.json");
        let catalog_path = path_near_config(&config_path);
        let mut catalog = ProjectCatalog::default();
        let project_entry = catalog.add("Project", &project).unwrap();
        catalog.save(&catalog_path).unwrap();
        let shared_directory = root.join("shared");
        let mut writer = FileSessionStore::open(&shared_directory).unwrap();
        create_session(&mut writer, "sess-project", "project history");
        create_session(&mut writer, "sess-default", "default history");
        create_session(&mut writer, "sess-other", "other history");
        create_session(&mut writer, "sess-unbound", "unbound history");
        create_session(&mut writer, "sess-unlisted", "unlisted history");
        write_bindings(
            &shared_directory.join("session-projects.json"),
            &serde_json::json!({
                "sess-project": project_entry.id,
                "sess-default": "default",
                "sess-other": "project-999",
                "sess-unbound": null,
            }),
        );
        Fixture {
            root,
            project,
            config_path,
            shared_directory,
            writer,
        }
    }

    #[test]
    fn read_only_source_filters_by_catalog_and_default_project_while_writer_holds_lock() {
        let fixture = fixture("filter");
        let snapshot_before =
            fs::read(fixture.shared_directory.join("session-store.json")).unwrap();
        let source = SharedHistorySource::new(
            fixture.shared_directory.clone(),
            fixture.project.clone(),
            Some(&fixture.config_path),
            Some(fixture.project.clone()),
        );
        assert!(source.source_present());
        let listed = source.list_project_sessions(128).unwrap();
        let ids: Vec<_> = listed.iter().map(|entry| entry.session.as_str()).collect();
        assert_eq!(ids, vec!["sess-default", "sess-project"]);

        let recovered = source
            .load_project_session(&SessionId::new("sess-project").unwrap())
            .unwrap();
        assert_eq!(recovered.source_records().len(), 1);
        assert_eq!(recovered.checkpoint().messages()[0].text, "project history");

        for hidden in ["sess-other", "sess-unbound", "sess-unlisted"] {
            assert!(
                source
                    .load_project_session(&SessionId::new(hidden).unwrap())
                    .is_err(),
                "{hidden} must stay outside the current project"
            );
        }

        let without_default = SharedHistorySource::new(
            fixture.shared_directory.clone(),
            fixture.project.clone(),
            Some(&fixture.config_path),
            None,
        );
        let ids: Vec<_> = without_default
            .list_project_sessions(128)
            .unwrap()
            .into_iter()
            .map(|entry| entry.session.as_str().to_owned())
            .collect();
        assert_eq!(ids, vec!["sess-project"]);
        let limited: Vec<_> = without_default
            .list_project_sessions(1)
            .unwrap()
            .into_iter()
            .map(|entry| entry.session.as_str().to_owned())
            .collect();
        assert_eq!(
            limited,
            vec!["sess-project"],
            "the project filter applies before the listing limit"
        );

        let different_workspace = fixture.root.join("other-workspace");
        fs::create_dir_all(&different_workspace).unwrap();
        let wrong = SharedHistorySource::new(
            fixture.shared_directory.clone(),
            different_workspace,
            Some(&fixture.config_path),
            Some(fixture.project.clone()),
        );
        assert!(wrong.list_project_sessions(128).unwrap().is_empty());

        // Reading the source never writes, repairs, or releases the lock.
        assert_eq!(
            fs::read(fixture.shared_directory.join("session-store.json")).unwrap(),
            snapshot_before
        );
        assert!(
            !fixture
                .shared_directory
                .join("session-pending.json")
                .exists()
        );
        assert_eq!(fixture.writer.list_sessions(128).unwrap().len(), 5);
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn scope_imports_one_history_and_deduplicates_local_copy() {
        let fixture = fixture("scope");
        let snapshot_before =
            fs::read(fixture.shared_directory.join("session-store.json")).unwrap();
        let source = SharedHistorySource::new(
            fixture.shared_directory.clone(),
            fixture.project.clone(),
            Some(&fixture.config_path),
            Some(fixture.project.clone()),
        );
        let local_directory = fixture.root.join("local");
        let mut local = DirectorySessionStore::open(&local_directory)
            .unwrap()
            .with_shared_history(source.clone());
        let initial = local.list_sessions(128).unwrap();
        assert_eq!(initial.len(), 2);

        let local_only = SessionId::new("sess-local").unwrap();
        let local_checkpoint = SessionCheckpoint::new(
            local_only.clone(),
            STORE_FORMAT_REVISION,
            1,
            vec![StoredMessage {
                source: "user".to_owned(),
                text: "local history".to_owned(),
                complete: true,
            }],
            "test-profile",
        )
        .unwrap();
        assert!(local.initialize_session(&local_checkpoint).unwrap());
        local.prepare_restore(&local_only).unwrap();
        let merged = local.list_sessions(128).unwrap();
        assert_eq!(merged.len(), 3);

        let shared_id = SessionId::new("sess-project").unwrap();
        local.prepare_restore(&shared_id).unwrap();
        let recovered = recover_session(&local, &shared_id).unwrap();
        assert_eq!(recovered.source_records().len(), 1);
        let merged = local.list_sessions(128).unwrap();
        let shared_entries = merged
            .iter()
            .filter(|entry| entry.session == shared_id)
            .count();
        assert_eq!(shared_entries, 1);

        // Continuing in local history appends only to the TUI copy.
        let run = RunId::new("run-local-follow-up").unwrap();
        local
            .append_source_record(
                &SourceRecord::new(
                    shared_id.clone(),
                    2,
                    run,
                    ModelContextItem::user_text("follow up").unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
        drop(local);
        let mut reopened = DirectorySessionStore::open(&local_directory)
            .unwrap()
            .with_shared_history(source);
        reopened.prepare_restore(&shared_id).unwrap();
        let recovered = recover_session(&reopened, &shared_id).unwrap();
        assert_eq!(recovered.source_records().len(), 2);
        assert_eq!(
            fs::read(fixture.shared_directory.join("session-store.json")).unwrap(),
            snapshot_before
        );
        drop(reopened);
        drop(fixture.writer);
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn missing_or_corrupt_snapshot_keeps_only_authorized_local_history() {
        let fixture = fixture("fallback");
        let scope = |root: &Path| {
            SharedHistorySource::new(
                fixture.shared_directory.clone(),
                root.to_owned(),
                Some(&fixture.config_path),
                None,
            )
        };
        let local_directory = fixture.root.join("local");
        let other = SessionId::new("sess-other").unwrap();
        let own = SessionId::new("sess-project").unwrap();
        let mut local = DirectorySessionStore::open(&local_directory)
            .unwrap()
            .with_shared_history(scope(&fixture.root));
        local
            .initialize_session(&fixture.writer.load_session(&other).unwrap())
            .unwrap();
        let mut local = local.with_shared_history(scope(&fixture.project));
        local.prepare_restore(&own).unwrap();
        assert!(!local.session_listing(10).unwrap().shared_unavailable);
        let snapshot = fixture.shared_directory.join("session-store.json");
        let bytes = fs::read(&snapshot).unwrap();
        for corrupt in [true, false] {
            if corrupt {
                fs::write(&snapshot, b"invalid").unwrap();
            } else {
                fs::remove_file(&snapshot).unwrap();
            }
            let listing = local.session_listing(10).unwrap();
            assert!(listing.shared_unavailable);
            assert_eq!(listing.sessions.len(), 1);
            assert_eq!(listing.sessions[0].session, own);
            local.prepare_restore(&own).unwrap();
            assert!(local.prepare_restore(&other).is_err());
            assert!(local.delete_session(&other).is_err());
        }
        nxa_config::projects::write_project_data(&snapshot, &bytes).unwrap();
        assert!(!local.session_listing(10).unwrap().shared_unavailable);
        let mut local =
            local.with_shared_history(SharedHistorySource::scoped(None, None, None, None));
        assert!(local.list_sessions(10).unwrap().is_empty());
        assert!(local.prepare_restore(&own).is_err());
        assert!(local.delete_session(&own).is_err());
        drop(local);
        let unrestricted = DirectorySessionStore::open(&local_directory).unwrap();
        assert_eq!(unrestricted.list_sessions(10).unwrap().len(), 2);
        drop(unrestricted);
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn custom_store_ids_resolve_only_in_the_selected_catalog() {
        let fixture = fixture("catalog");
        let mut other_catalog = ProjectCatalog::default();
        let other = other_catalog.add("Other", &fixture.root).unwrap();
        let catalog = path_near_config(&fixture.config_path);
        assert!(
            ProjectCatalog::load(&catalog)
                .unwrap()
                .unwrap()
                .find(&other.id)
                .is_some()
        );
        let id = SessionId::new("sess-project").unwrap();
        for path in [None, Some(catalog.clone())] {
            let source = SharedHistorySource::scoped(
                Some(fixture.shared_directory.clone()),
                Some(&fixture.root),
                path,
                None,
            );
            assert!(source.list_project_sessions(10).unwrap().is_empty());
            assert!(source.load_project_session(&id).is_err());
        }
        let source = SharedHistorySource::scoped(
            Some(fixture.shared_directory.clone()),
            Some(&fixture.project),
            Some(catalog),
            None,
        );
        assert!(source.load_project_session(&id).is_ok());
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn snapshot_replaced_after_read_retries_before_accepting_empty_journal() {
        let mut fixture = fixture("snapshot-race");
        let id = SessionId::new("sess-unlisted").unwrap();
        let mut reads = 0;
        let view = ReadOnlyFileSessionStore::open_with_reader(&fixture.shared_directory, |path| {
            let bytes = read_snapshot(path)?;
            reads += 1;
            if reads == 1 {
                let next = SessionCheckpoint::new(
                    id.clone(),
                    STORE_FORMAT_REVISION,
                    2,
                    vec![StoredMessage {
                        source: "user".into(),
                        text: "new checkpoint".into(),
                        complete: true,
                    }],
                    "test-profile",
                )
                .unwrap();
                fixture.writer.save_checkpoint(&next)?;
                assert!(!operations_path_for(path).exists());
            }
            Ok(bytes)
        })
        .unwrap()
        .unwrap();
        assert_eq!(reads, 2);
        let recovered = recover_session(&view, &id).unwrap();
        assert_eq!(recovered.checkpoint().logical_revision(), 2);
        assert_eq!(recovered.source_records().len(), 1);
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn startup_label_is_not_evidence_of_default_session_ownership() {
        let fixture = fixture("label");
        let path = path_near_config(&fixture.config_path);
        let mut catalog = ProjectCatalog::load(&path).unwrap().unwrap();
        catalog
            .rename("default", "Old label", Some(fixture.project.clone()))
            .unwrap();
        catalog.save_startup_label(&path).unwrap();
        for root in [None, Some(fixture.root.join("missing"))] {
            let source = SharedHistorySource::new(
                fixture.shared_directory.clone(),
                fixture.project.clone(),
                Some(&fixture.config_path),
                root,
            );
            let id = SessionId::new("sess-default").unwrap();
            assert!(
                !source
                    .list_project_sessions(64)
                    .unwrap()
                    .iter()
                    .any(|item| item.session == id)
            );
            assert!(source.load_project_session(&id).is_err());
        }
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn server_live_bindings_do_not_hide_saved_history() {
        let fixture = fixture("server-capacity");
        let mut bindings = serde_json::json!({"sess-default": "default"});
        for index in 0..128 {
            bindings[format!("sess-live-{index}")] = serde_json::Value::Null;
        }
        write_bindings(
            &fixture.shared_directory.join("session-projects.json"),
            &bindings,
        );
        let source = SharedHistorySource::new(
            fixture.shared_directory.clone(),
            fixture.project.clone(),
            Some(&fixture.config_path),
            Some(fixture.project.clone()),
        );
        let listed = source.list_project_sessions(64).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session.as_str(), "sess-default");
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn unbound_local_identity_is_never_reassigned_by_shared_restore() {
        let fixture = fixture("unbound-local");
        let mut local = DirectorySessionStore::open(fixture.root.join("local")).unwrap();
        let id = SessionId::new("sess-project").unwrap();
        local
            .initialize_session(&fixture.writer.load_session(&id).unwrap())
            .unwrap();
        let source = SharedHistorySource::new(
            fixture.shared_directory.clone(),
            fixture.project.clone(),
            Some(&fixture.config_path),
            None,
        );
        let mut local = local.with_shared_history(source);
        assert!(local.list_sessions(64).unwrap().is_empty());
        assert!(local.prepare_restore(&id).is_err());
        assert!(local.delete_session(&id).is_err());
        assert!(local.load_source_records(&id, 0, 10).unwrap().is_empty());
        assert!(!local.bindings_path().exists());
        drop(local);
        let _ = fs::remove_dir_all(fixture.root);
    }

    #[test]
    fn failed_binding_replays_original_workspace_before_exposing_import() {
        let fixture = fixture("binding-recovery");
        let directory = fixture.root.join("local");
        let source = |root: &Path| {
            SharedHistorySource::new(
                fixture.shared_directory.clone(),
                root.to_owned(),
                Some(&fixture.config_path),
                None,
            )
        };
        let mut local = DirectorySessionStore::open(&directory)
            .unwrap()
            .with_shared_history(source(&fixture.project));
        let id = SessionId::new("sess-project").unwrap();
        let bindings = directory.join(BINDINGS_FILE_NAME);
        // Force the sidecar write to fail after the body was installed.
        fs::create_dir(&bindings).unwrap();
        assert!(local.prepare_restore(&id).is_err());
        assert!(local.journal_path().exists());
        assert!(local.session_path(&id).exists());
        assert!(local.list_sessions(64).is_err());
        drop(local);
        fs::remove_dir(&bindings).unwrap();
        let mut other = DirectorySessionStore::open(&directory)
            .unwrap()
            .with_shared_history(source(&fixture.root));
        assert!(other.list_sessions(64).unwrap().is_empty());
        assert!(other.prepare_restore(&id).is_err());
        assert!(other.delete_session(&id).is_err());
        drop(other);
        let mut local = DirectorySessionStore::open(&directory)
            .unwrap()
            .with_shared_history(source(&fixture.project));
        local.prepare_restore(&id).unwrap();
        assert_eq!(
            recover_session(&local, &id).unwrap().source_records().len(),
            1
        );
        assert!(!local.journal_path().exists());
        local.delete_session(&id).unwrap();
        assert!(!read_tui_bindings(&bindings).unwrap().contains_key(&id));
        assert!(local.load_session(&id).is_err());
        assert!(fixture.writer.load_session(&id).is_ok());
        drop(local);
        let _ = fs::remove_dir_all(fixture.root);
    }
}
