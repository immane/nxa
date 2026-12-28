//! Read-only v6 inspection on a coordinated, pinned Windows checkout.

use super::*;
use nxa_windows::app_data::CoordinatedV6;
use nxa_windows::ntfs::PrivateDirectory;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io;

#[path = "windows/stream.rs"]
mod stream;
pub(super) use stream::{DataFile, Stamp, private, reader, same_file};

#[cfg(test)]
#[path = "windows/tests.rs"]
mod tests;

enum Root {
    Managed(CoordinatedV6),
    #[cfg(test)]
    Fixture(PrivateDirectory),
}

/// A read-only history capability. Holds the checkout guard for its lifetime;
/// individual operations release all data handles before their session lease.
pub struct WindowsHistoryInspection {
    root: Root,
    scope: String,
}

// The continuation scope is not a grant. Never put the physical checkout
// key (volume serial, file ID and creation time) in a client-visible token.
fn scope(key: &str) -> String {
    format!("w6-{:x}", Sha256::digest(key.as_bytes()))
}

#[cfg(test)]
fn inspect_fixture(directory: PrivateDirectory, key: &str) -> WindowsHistoryInspection {
    WindowsHistoryInspection {
        root: Root::Fixture(directory),
        scope: scope(key),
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
            root: Root::Managed(checkout),
        }
    }

    fn directory(&self) -> &PrivateDirectory {
        match &self.root {
            Root::Managed(checkout) => checkout.directory(),
            #[cfg(test)]
            Root::Fixture(directory) => directory,
        }
    }

    pub(super) fn cursor_scope(&self) -> Option<&str> {
        Some(&self.scope)
    }

    pub(super) fn version(&self, log: &Log) -> String {
        format!(
            "{}:{}:{}:{}",
            log.entry.generation, log.end, self.scope, log.entry.id
        )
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

    pub(super) fn read<T>(
        &self,
        id: &SessionId,
        visit: impl FnOnce(&Log) -> Result<T, AgentError>,
    ) -> Result<T, AgentError> {
        let root = self.directory();
        let key = session_hex(id);
        let locks = root
            .open_existing_child(OsStr::new("locks"))
            .map_err(access)?;
        let _lease = locks
            .try_guard(OsStr::new(&format!("{key}.lock")), false, false)
            .map_err(access)?;
        let entry = self.lookup(id)?.ok_or_else(session_unavailable_error)?;
        let dir = root
            .open_existing_child(OsStr::new("sessions"))
            .and_then(|sessions| sessions.open_existing_child(OsStr::new(&key)))
            .map_err(access)?;
        let file = dir.open_stream(OsStr::new(EVENTS)).map_err(access)?;
        let log = Log::fold(DataFile::new(file), entry)?;
        visit(&log)
    }
}
