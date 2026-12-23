use super::*;
use nxa_config::projects::{DEFAULT_PROJECT_ID, ProjectCatalog};
use std::os::unix::fs::DirBuilderExt;

/// Paths supplied by the host, never inferred from a session name.
#[derive(Clone)]
pub struct ProjectMapping {
    pub catalog: Option<PathBuf>,
    pub default_root: Option<PathBuf>,
}

impl ProjectMapping {
    pub fn resolve(&self, workspace: &Path) -> Result<String, AgentError> {
        let workspace = workspace
            .canonicalize()
            .map_err(|_| store_error("workspace is unavailable"))?;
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
        id.ok_or_else(||store_error("register this workspace in the project catalog or configure session.shared_default_project"))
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

impl DirectorySessionStore {
    /// Open only existing metadata. CLI previews must not initialize, repair
    /// or truncate a store on the user's behalf.
    pub fn inspect_unified(root: &Path) -> Result<AppendOnlySessionStore, AgentError> {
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
        let legacy = existing(&root.join("session-store.lock"), false)?;
        legacy
            .try_lock_shared()
            .map_err(|_| store_error("session store already has a writer"))?;
        existing(&root.join("index.lock"), false)?;
        Ok(AppendOnlySessionStore {
            root,
            project: None,
            workspace: None,
            migration_guard: Some(guard),
            _legacy_guard: legacy,
            writers: HashMap::new(),
            provisional: HashSet::new(),
            read_cache: Mutex::new(None),
        })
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
                "close old clients and run nxa sessions migrate --from legacy-v5 for this store",
            ));
        }
        let mut store = Self::open_append_only(root)?;
        store.project = None;
        store.migration_guard = Some(guard);
        Ok(store)
    }
}

fn legacy(path: &Path) -> Result<SnapshotRecords, AgentError> {
    use std::os::unix::fs::FileExt;
    existing(path, false)?;
    let journal = operations_path_for(path);
    if let Some(file) = open_operations(&journal, false, false)? {
        let len = private(&file)?.len();
        if len != 0 {
            let mut last = [0];
            file.read_exact_at(&mut last, len - 1).map_err(io_error)?;
            if last[0] != b'\n' {
                return Err(store_error(
                    "reconcile the incomplete legacy operation journal before migration",
                ));
            }
        }
    }
    let bytes = read_snapshot(path)?.ok_or_else(invalid)?;
    if !snapshot_is_current(Some(&bytes))? {
        return Err(store_error("migration requires snapshot revision 5"));
    }
    let (sessions, mut intents, mut outcomes, mut sources) = decode(&bytes)?;
    load_operations_from(
        &journal,
        &sessions,
        &mut intents,
        &mut outcomes,
        &mut sources,
        false,
    )?;
    Ok((sessions, intents, outcomes, sources))
}

struct History {
    checkpoint: SessionCheckpoint,
    project: String,
    sources: Vec<SourceRecord>,
    intents: Vec<ToolIntentRecord>,
    outcomes: Vec<ToolOutcomeRecord>,
}

fn split(records: SnapshotRecords) -> Result<HashMap<SessionId, History>, AgentError> {
    let (sessions, intents, outcomes, sources) = records;
    let mut owners = HashMap::new();
    let mut histories = HashMap::new();
    for cp in sessions {
        histories.insert(
            cp.session().clone(),
            History {
                checkpoint: cp,
                project: String::new(),
                sources: Vec::new(),
                intents: Vec::new(),
                outcomes: Vec::new(),
            },
        );
    }
    for source in sources {
        if owners
            .insert(source.run().clone(), source.session().clone())
            .is_some_and(|old| &old != source.session())
        {
            return Err(store_error("ambiguous legacy run ownership"));
        }
        histories
            .get_mut(source.session())
            .ok_or_else(invalid)?
            .sources
            .push(source);
    }
    for intent in intents {
        let id = owners
            .get(&intent.run)
            .ok_or_else(|| store_error("legacy intent has no owning run"))?;
        histories
            .get_mut(id)
            .ok_or_else(invalid)?
            .intents
            .push(intent);
    }
    for outcome in outcomes {
        let id = owners
            .get(&outcome.run)
            .ok_or_else(|| store_error("legacy outcome has no owning run"))?;
        let history = histories.get_mut(id).ok_or_else(invalid)?;
        if !pre_dispatch(&outcome)
            && !history
                .intents
                .iter()
                .any(|i| i.run == outcome.run && i.call == outcome.call)
        {
            return Err(store_error("legacy outcome lacks intent"));
        }
        history.outcomes.push(outcome);
    }
    Ok(histories)
}

impl History {
    fn compare(&self, other: &Self) -> Result<(), AgentError> {
        if other.project != self.project {
            return Err(store_error("conflicting legacy project bindings"));
        }
        let common = self
            .sources
            .iter()
            .zip(&other.sources)
            .take_while(|(a, b)| a == b)
            .count();
        let relation = if self.sources == other.sources
            && self.intents == other.intents
            && self.outcomes == other.outcomes
            && self.checkpoint == other.checkpoint
        {
            "identical"
        } else if common == self.sources.len().min(other.sources.len()) {
            "prefix"
        } else {
            "divergent"
        };
        let extra = other
            .intents
            .iter()
            .filter(|i| !self.intents.contains(i))
            .count();
        let evidence = other
            .outcomes
            .iter()
            .filter(|o| !self.outcomes.contains(o))
            .count();
        println!(
            "{}: {relation}; desktop selected; backup-only TUI sources={}, intents={extra}, outcomes={evidence}",
            self.checkpoint.session(),
            other.sources.len() - common
        );
        for intent in &other.intents {
            let matches = |o: &&ToolOutcomeRecord| o.run == intent.run && o.call == intent.call;
            let outcome = other.outcomes.iter().find(matches);
            if outcome.is_none_or(|o| {
                o.effect == EffectState::Unknown || o.evidence == Evidence::Uncertain
            }) && (!self.intents.contains(intent)
                || self.outcomes.iter().find(matches) != outcome)
            {
                return Err(store_error(
                    "desktop selection would hide unresolved TUI effects",
                ));
            }
        }
        Ok(())
    }

    fn events(
        &self,
        mut emit: impl FnMut(&[u8]) -> Result<(), AgentError>,
    ) -> Result<(), AgentError> {
        for source in &self.sources {
            emit(&encode_event(
                "source_batch",
                Value::Array(vec![source_record_value(source)]),
            )?)?;
        }
        for intent in &self.intents {
            emit(&encode_event("intent", intent_value(intent))?)?
        }
        for outcome in &self.outcomes {
            emit(&encode_event("outcome", outcome_value(outcome))?)?
        }
        Ok(())
    }

    fn transfer(&self, store: &AppendOnlySessionStore, write: bool) -> Result<(), AgentError> {
        let id = self.checkpoint.session();
        let mut scoped = store.for_project(&self.project)?;
        if write {
            if !scoped.initialize_session(&self.checkpoint)? {
                return Err(invalid());
            }
            let mut file = std::io::BufWriter::new(scoped.body(id, true)?);
            use std::io::Seek;
            file.seek(std::io::SeekFrom::End(0)).map_err(io_error)?;
            self.events(|bytes| file.write_all(bytes).map_err(io_error))?;
            file.flush()
                .and_then(|_| file.get_ref().sync_all())
                .map_err(io_error)?;
            scoped.close_session(id);
        }
        if scoped.load_session(id)? != self.checkpoint
            || scoped.last_source_sequence(id)? != self.sources.len() as u64
        {
            return Err(invalid());
        }
        // Compare the exact ordered operation evidence, including missing outcomes.
        let mut file = BufReader::new(scoped.body(id, false)?);
        let mut buf = Vec::new();
        for _ in 0..2 {
            file.skip_until(b'\n').map_err(io_error)?;
        }
        self.events(|bytes| {
            buf.resize(bytes.len(), 0);
            file.read_exact(&mut buf).map_err(io_error)?;
            if buf != bytes {
                return Err(invalid());
            }
            Ok(())
        })?;
        if !file.fill_buf().map_err(io_error)?.is_empty() {
            return Err(invalid());
        }
        Ok(())
    }
}

// Desktop is one bounded snapshot. Process each bounded TUI body separately.
fn visit(
    tui: &Path,
    server: Option<&Path>,
    mapping: &ProjectMapping,
    store: Option<&AppendOnlySessionStore>,
    write: bool,
) -> Result<(), AgentError> {
    if tui
        .join("session-pending.json")
        .try_exists()
        .map_err(io_error)?
        || tui
            .join("sessions/pending-body.json")
            .try_exists()
            .map_err(io_error)?
    {
        return Err(store_error(
            "reconcile the unfinished legacy transaction before migration",
        ));
    }
    // Linux can migrate a standalone Server directory in place. After
    // publication its source lives in the backup, just like a TUI store.
    let app = server.unwrap_or(tui);
    let snapshot = app.join("session-store.json");
    let mut histories =
        if snapshot.try_exists().map_err(io_error)? {
            let mut histories = split(legacy(&snapshot)?)?;
            if !histories.is_empty() {
                let mut projects = SharedHistorySource::load_project_bindings(app)?;
                for (id, h) in &mut histories {
                    h.project =
                        index::project_id(projects.remove(id.as_str()).flatten().ok_or_else(
                            || store_error("server session has no project mapping"),
                        )?)?;
                }
            }
            histories
        } else {
            if operations_path_for(&snapshot)
                .try_exists()
                .map_err(io_error)?
            {
                return Err(invalid());
            }
            HashMap::new()
        };
    let entries = read_session_index(&tui.join(index::INDEX))?;
    let mut paths = shared::read_tui_bindings(&tui.join(shared::BINDINGS_FILE_NAME))?;
    let mut count = 0;
    let mut bytes = 0u64;
    let mut duplicates = 0;
    let mut select = |h: History| -> Result<(), AgentError> {
        count += 1;
        let start = bytes;
        bytes += encode_event("checkpoint", checkpoint_value(&h.checkpoint))?.len() as u64;
        h.events(|data| {
            bytes += data.len() as u64;
            Ok(())
        })?;
        if let Some(store) = store {
            h.transfer(store, write)?
        } else {
            let warning = if bytes - start >= WARNING_BYTES {
                " (at least 256 MiB)"
            } else {
                ""
            };
            println!("{} -> {}{warning}", h.checkpoint.session(), h.project)
        }
        Ok(())
    };
    let bodies = tui.join("sessions");
    if identity(&bodies)?.is_some() {
        let mut expected = HashSet::new();
        for row in &entries {
            let path = bodies.join(format!("{}.json", session_hex(&row.session)));
            expected.insert(operations_path_for(&path));
            expected.insert(path);
        }
        for item in bodies.read_dir().map_err(io_error)? {
            if !expected.remove(&item.map_err(io_error)?.path()) {
                return Err(store_error(
                    "unindexed legacy session file; reconcile before migration",
                ));
            }
        }
    }
    for row in &entries {
        let id = &row.session;
        let path = tui
            .join("sessions")
            .join(format!("{}.json", session_hex(id)));
        let mut records = split(legacy(&path)?)?;
        if records.len() != 1 {
            return Err(invalid());
        }
        let mut h = records.remove(id).ok_or_else(invalid)?;
        if h.checkpoint.logical_revision() != row.logical_revision {
            return Err(invalid());
        }
        h.project = mapping.resolve(
            paths
                .remove(id)
                .as_deref()
                .ok_or_else(|| store_error("TUI session has no workspace binding"))?,
        )?;
        if let Some(preferred) = histories.remove(id) {
            duplicates += 1;
            preferred.compare(&h)?;
            select(preferred)?;
        } else {
            select(h)?
        }
    }
    for h in histories.into_values() {
        select(h)?
    }
    if let Some(store) = store {
        if store.list_sessions(count + 1)?.len() != count {
            return Err(invalid());
        }
    } else {
        println!(
            "sessions={count} duplicates={duplicates} TUI-only={} estimated record bytes={bytes}",
            entries.len() - duplicates
        );
    }
    Ok(())
}

fn identity(path: &Path) -> Result<Option<u64>, AgentError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(e)),
    };
    check_directory(path)?;
    Ok(Some(meta.ino()))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn publish(from: &Path, to: &Path) -> Result<(), AgentError> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)
        .map_err(|_| store_error("migration rename failed; inspect target and retry"))?;
    sync_directory(to.parent().ok_or_else(invalid)?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn publish(_: &Path, _: &Path) -> Result<(), AgentError> {
    Err(store_error("unsupported migration platform"))
}

fn staging_store(path: &Path) -> Result<AppendOnlySessionStore, AgentError> {
    let mut store = DirectorySessionStore::open_append_only(path)?;
    store.project = None;
    Ok(store)
}

/// Inspect without opening a writer, or explicitly publish a verified union.
pub fn migrate_legacy(root: &Path, mapping: &ProjectMapping, dry: bool) -> Result<(), AgentError> {
    let root = std::path::absolute(root).map_err(io_error)?;
    #[cfg(not(target_os = "linux"))]
    let server = Some(desktop(&root)?);
    #[cfg(target_os = "linux")]
    let server = None;
    migrate(root, server, mapping, dry)
}

/// Linux has no conventional desktop store. A second source is opt-in.
#[cfg(target_os = "linux")]
pub fn migrate_with_server(
    root: &Path,
    server: &Path,
    mapping: &ProjectMapping,
    dry: bool,
) -> Result<(), AgentError> {
    check_directory(server)?;
    let server = server.canonicalize().map_err(io_error)?;
    let root = std::path::absolute(root).map_err(io_error)?;
    let parent = root.parent().ok_or_else(invalid)?;
    let mut existing = parent;
    while !existing.try_exists().map_err(io_error)? {
        existing = existing.parent().ok_or_else(invalid)?;
    }
    let suffix = root.strip_prefix(existing).map_err(|_| invalid())?;
    if suffix
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(invalid());
    }
    let root = existing.canonicalize().map_err(io_error)?.join(suffix);
    if root.starts_with(&server) || server.starts_with(&root) {
        return Err(store_error("legacy session roots overlap"));
    }
    if !server
        .join("session-store.json")
        .try_exists()
        .map_err(io_error)?
    {
        return Err(store_error("missing legacy server snapshot"));
    }
    migrate(root, Some(server), mapping, dry)
}

fn migrate(
    root: PathBuf,
    server: Option<PathBuf>,
    mapping: &ProjectMapping,
    dry: bool,
) -> Result<(), AgentError> {
    let parent = root.parent().ok_or_else(invalid)?;
    let app = server.as_deref();
    let marker = sibling(&root, ".migration.json")?;
    let _guard = if dry {
        None
    } else {
        if !parent.try_exists().map_err(io_error)? {
            prepare_directory(parent)?
        }
        let lock = lock_file(&sibling(&root, ".migration.lock")?)?;
        lock.try_lock()
            .map_err(|_| store_error("close all session clients before migration"))?;
        Some(lock)
    };
    let pending = read_snapshot(&marker)?;
    let current = identity(&root)?;
    #[cfg(target_os="linux")]
    let source=app.map(|dir| {
        let meta=fs::symlink_metadata(dir).map_err(io_error)?;
        Ok::<_,AgentError>(json!({"path":dir.to_str().ok_or_else(invalid)?,"device":meta.dev(),"inode":meta.ino()}))
    }).transpose()?;
    if pending.is_none() && is_unified(&root)? {
        index::Index::open(&root)?;
        #[cfg(target_os = "linux")]
        if app.is_some() {
            return Err(store_error(
                "destination already uses revision 6; cannot merge a legacy server store",
            ));
        }
        println!("already migrated");
        return Ok(());
    }
    let (nonce, old, new) = if let Some(bytes) = &pending {
        let data = document(bytes)?;
        #[cfg(not(target_os = "linux"))]
        check_keys(&data, &["nonce", "old", "new", "target"])?;
        #[cfg(target_os = "linux")]
        {
            if data.get("server") != source.as_ref() {
                return Err(store_error(
                    "migration source changed; use the same --server-store",
                ));
            }
            if source.is_some() {
                check_keys(&data, &["nonce", "old", "new", "target", "server"])?;
            } else {
                check_keys(&data, &["nonce", "old", "new", "target"])?;
            }
        }
        if field(&data, "target")? != root.to_str().ok_or_else(invalid)? {
            return Err(invalid());
        }
        (
            number(field(&data, "nonce")?)?,
            match field(&data, "old")? {
                Value::Null => None,
                value => Some(number(value)?),
            },
            Some(number(field(&data, "new")?)?),
        )
    } else {
        (
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| invalid())?
                .as_secs(),
            current,
            None,
        )
    };
    let backup = sibling(&root, &format!(".backup-{nonce}"))?;
    let stage = sibling(&root, &format!(".staging-{nonce}"))?;
    let original = if current == old && old.is_some() {
        &root
    } else {
        &backup
    };
    if new.is_some() && (new == old || new == Some(0))
        || old == Some(0)
        || identity(original)? != old
        || (new.is_some() && current == new && identity(&stage)?.is_some())
        || (current.is_some() && current != old && current != new)
        || (original == &root && identity(&backup)?.is_some())
        || (new.is_some() && current != new && identity(&stage)? != new)
    {
        return Err(store_error(
            "ambiguous migration state; inspect backup, staging and target",
        ));
    }
    let mut locks = Vec::new();
    let mut inputs = vec![original.as_path()];
    if let Some(server) = app {
        if server == original || server.starts_with(&backup) || server.starts_with(&stage) {
            return Err(store_error("legacy session roots overlap"));
        }
        inputs.push(server);
    }
    inputs.sort();
    for path in inputs {
        if identity(path)?.is_some() && !dry {
            locks.push(acquire_lock(path)?)
        }
    }
    if old.is_none()
        && !app
            .unwrap_or(original)
            .join("session-store.json")
            .try_exists()
            .map_err(io_error)?
    {
        return Err(store_error("no legacy session store found"));
    }
    if old.is_some() {
        let in_place = app.is_none()
            && original
                .join("session-store.json")
                .try_exists()
                .map_err(io_error)?;
        for item in original.read_dir().map_err(io_error)? {
            match item.map_err(io_error)?.file_name().to_str() {
                Some("session-store.lock") => {}
                Some(
                    "session-store.json"
                    | "session-store.operations.jsonl"
                    | "session-projects.json",
                ) if in_place => {}
                Some(
                    "sessions" | index::INDEX | shared::BINDINGS_FILE_NAME | "session-pending.json",
                ) if !in_place => {}
                _ => {
                    return Err(store_error(
                        "unrecognized file in legacy directory; reconcile before migration",
                    ));
                }
            }
        }
    }
    visit(original, app, mapping, None, false)?;
    if dry {
        return Ok(());
    }
    if old.is_some() {
        println!("Legacy backup: {}", backup.display())
    }
    if new.is_none() {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&stage)
            .map_err(io_error)?;
        visit(original, app, mapping, Some(&staging_store(&stage)?), true)?;
        visit(original, app, mapping, Some(&staging_store(&stage)?), false)?;
        sync_directory(&stage)?;
        sync_directory(parent)?;
        let data = json!({"target":root.to_str().ok_or_else(invalid)?,"nonce":nonce,"old":old,"new":identity(&stage)?.ok_or_else(invalid)?});
        #[cfg(target_os = "linux")]
        let data = if let Some(source) = source {
            let mut data = data;
            data["server"] = source;
            data
        } else {
            data
        };
        atomic_write(
            &marker,
            data.to_string().as_bytes(),
            &mut false,
            sync_directory,
        )?;
    } else if current != new {
        visit(original, app, mapping, Some(&staging_store(&stage)?), false)?;
    }
    if new.is_none() || current != new {
        if original == &root {
            publish(&root, &backup)?
        }
        publish(&stage, &root)?;
    }
    visit(&backup, app, mapping, Some(&staging_store(&root)?), false)?;
    fs::remove_file(marker).map_err(io_error)?;
    sync_directory(parent)?;
    println!("verified {}", root.display());
    Ok(())
}
