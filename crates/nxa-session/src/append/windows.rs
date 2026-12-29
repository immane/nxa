//! Read-only v6 inspection on a coordinated, pinned Windows checkout.

use super::*;
use nxa_windows::app_data::CoordinatedV6;
use nxa_windows::ntfs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io;
use std::sync::Arc;

#[path = "windows/open.rs"]
mod open;
#[path = "windows/selection.rs"]
mod selection;
#[path = "windows/store.rs"]
mod store;
#[path = "windows/stream.rs"]
mod stream;
#[path = "windows/transaction.rs"]
mod transaction;
pub use selection::WindowsDesktopSelection;
pub use store::WindowsManagedStore;
pub(super) use stream::{DataFile, Stamp, private, reader, same_file};

#[cfg(test)]
#[path = "windows/probe.rs"]
mod probe;
#[cfg(test)]
#[path = "windows/tests.rs"]
mod tests;

enum Root {
    Managed(Arc<CoordinatedV6>),
    #[cfg(test)]
    Fixture(Arc<PrivateDirectory>),
}

/// A read-only history capability. Holds the checkout guard for its lifetime;
/// individual operations release all data handles before their session lease.
pub struct WindowsHistoryInspection {
    root: Root,
    scope: String,
    cache: Mutex<Option<Log<()>>>,
    #[cfg(test)]
    hits: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    trace: stream::ReadTrace,
}

// The continuation scope is not a grant. Never put the physical checkout
// key (volume serial, file ID and creation time) in a client-visible token.
fn scope(key: &str) -> String {
    format!("w6-{:x}", Sha256::digest(key.as_bytes()))
}

#[cfg(test)]
fn inspect_fixture(directory: PrivateDirectory, key: &str) -> WindowsHistoryInspection {
    WindowsHistoryInspection {
        root: Root::Fixture(Arc::new(directory)),
        scope: scope(key),
        cache: Mutex::new(None),
        hits: Default::default(),
        trace: Default::default(),
    }
}

fn access(error: io::Error) -> AgentError {
    if error.kind() == io::ErrorKind::WouldBlock {
        busy_lease_error()
    } else {
        io_error(error)
    }
}

impl WindowsHistoryInspection {
    /// Retain the bound checkout and its live guard. This does not initialize
    /// metadata, repair logs or complete pending transactions.
    pub fn new(checkout: CoordinatedV6) -> Self {
        Self {
            scope: scope(checkout.checkout_key()),
            root: Root::Managed(Arc::new(checkout)),
            cache: Mutex::new(None),
            #[cfg(test)]
            hits: Default::default(),
            #[cfg(test)]
            trace: Default::default(),
        }
    }

    /// A project fork shares the pinned checkout capability and guard but has
    /// an independent read cache; session writers are never shared.
    pub(super) fn fork(&self) -> Self {
        Self {
            root: match &self.root {
                Root::Managed(checkout) => Root::Managed(Arc::clone(checkout)),
                #[cfg(test)]
                Root::Fixture(directory) => Root::Fixture(Arc::clone(directory)),
            },
            scope: self.scope.clone(),
            cache: Mutex::new(None),
            #[cfg(test)]
            hits: Default::default(),
            #[cfg(test)]
            trace: Default::default(),
        }
    }

    fn directory(&self) -> &PrivateDirectory {
        match &self.root {
            Root::Managed(checkout) => checkout.directory(),
            #[cfg(test)]
            Root::Fixture(directory) => directory,
        }
    }

    pub(super) fn checkout_directory(&self) -> Option<&PrivateDirectory> {
        match &self.root {
            Root::Managed(checkout) => Some(checkout.checkout_directory()),
            #[cfg(test)]
            Root::Fixture(_) => None,
        }
    }

    pub(super) fn cursor_scope(&self) -> Option<&str> {
        Some(&self.scope)
    }

    pub(super) fn version<F>(&self, log: &Log<F>) -> String {
        // Also reject a same-length replacement with identical logical metadata.
        let material = log.body_version();
        let digest = Sha256::digest(
            [
                self.scope.as_bytes(),
                &material,
                log.entry.id.as_str().as_bytes(),
            ]
            .concat(),
        );
        format!("{}:{}:w6-{digest:x}", log.entry.generation, log.end)
    }

    pub(super) fn accepts(&self, entry: &Entry) -> bool {
        entry.project == "default"
    }

    pub(super) fn index(&self) -> Result<index::Index, AgentError> {
        let root = self.directory();
        let _guard = root
            .try_guard(OsStr::new("index.lock"), false, false)
            .map_err(access)?;
        match root.open_stream(OsStr::new(index::PENDING)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(access(error)),
            Ok(_) => {
                return Err(store_error(
                    "session publication requires recovery; reopen the store",
                ));
            }
        }
        let open = |name: &str| {
            root.open_stream(OsStr::new(name))
                .map(DataFile::new)
                .map_err(access)
        };
        let (input, epoch) = index::Index::read_header(open(index::INDEX)?)?;
        index::Index::read_bindings(open(index::BINDINGS)?, input, epoch)
    }

    /// Stream one metadata page without opening any session body.
    pub fn list_page(
        &self,
        cursor: Option<&SessionCursor>,
        limit: usize,
    ) -> Result<SessionPage, AgentError> {
        self.read_page(cursor, limit)
    }

    /// Return the bounded suffix and number of omitted records without
    /// acquiring a writer or replaying any operation.
    pub fn restore_window(
        &self,
        id: &SessionId,
        max_items: usize,
        max_bytes: usize,
    ) -> Result<(Vec<SourceRecord>, usize), AgentError> {
        self.read(id, |log| log.window(max_items, max_bytes))
    }

    #[cfg(test)]
    fn cache_hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    fn body_reads(&self) -> Vec<(u64, usize)> {
        std::mem::take(&mut *self.trace.lock().unwrap())
    }

    pub(super) fn read<T>(
        &self,
        id: &SessionId,
        visit: impl FnOnce(&Log) -> Result<T, AgentError>,
    ) -> Result<T, AgentError> {
        self.with_body(id, false, |dir, entry| {
            let file = DataFile::new(dir.open_stream(OsStr::new(EVENTS)).map_err(access)?);
            #[cfg(test)]
            let file = {
                let mut file = file;
                file.trace = Some(self.trace.clone());
                file
            };
            // Never hold the cache mutex across an I/O operation or a visitor.
            let cached = self.cache.lock().map_err(|_| invalid())?.take();
            let log = if let Some(state) = cached
                && state.reusable(&entry, &private(&file)?)
            {
                #[cfg(test)]
                self.hits.fetch_add(1, Ordering::Relaxed);
                state.with_file(file)
            } else {
                Log::fold(file, entry)?
            };
            let result = visit(&log)?;
            let state = log.with_file(());
            *self.cache.lock().map_err(|_| invalid())? = Some(state);
            Ok(result)
        })
    }

    fn with_body<T>(
        &self,
        id: &SessionId,
        exclusive: bool,
        visit: impl FnOnce(&PrivateDirectory, Entry) -> Result<T, AgentError>,
    ) -> Result<T, AgentError> {
        let root = self.directory();
        let key = session_hex(id);
        let locks = root
            .open_existing_child(OsStr::new("locks"))
            .map_err(access)?;
        let _lease = locks
            .try_guard(OsStr::new(&format!("{key}.lock")), exclusive, false)
            .map_err(access)?;
        // A mutation probe must also reject corruption after the selected row.
        // Ordinary reads keep the shared lazy lookup path.
        let entry = if exclusive {
            self.index()?.find(id, true)?
        } else {
            self.lookup(id)?
        }
        .ok_or_else(session_unavailable_error)?;
        let dir = root
            .open_existing_child(OsStr::new("sessions"))
            .and_then(|sessions| sessions.open_existing_child(OsStr::new(&key)))
            .map_err(access)?;
        visit(&dir, entry)
    }
}
