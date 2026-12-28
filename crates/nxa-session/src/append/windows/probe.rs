use super::{DataFile, Root, WindowsHistoryInspection, access};
use crate::append::{EVENTS, Log, invalid};
use nxa_core::{AgentError, SessionId};
use std::ffi::OsStr;

impl WindowsHistoryInspection {
    /// Verify a private stage without replacing the live body or publishing metadata.
    pub(super) fn probe_rewrite(
        &self,
        id: &SessionId,
        selected: &[u64],
        expected_version: &str,
    ) -> Result<(), AgentError> {
        if !matches!(self.root, Root::Fixture(_)) {
            return Err(invalid());
        }
        self.with_body(id, true, |dir, entry| {
            let stream = dir.open_stream(OsStr::new(EVENTS)).map_err(access)?;
            let log = Log::fold(DataFile::new(stream), entry)?;
            self.stage_fixture_rewrite(&log, selected, expected_version, dir)
        })
    }

    /// Synthetic append validation only; never exposed in production builds.
    pub(super) fn probe_append(&self, id: &SessionId, bytes: &[u8]) -> Result<bool, AgentError> {
        if !matches!(self.root, Root::Fixture(_)) {
            return Err(invalid());
        }
        self.with_body(id, true, |dir, entry| {
            let stream = dir.open_stream(OsStr::new(EVENTS)).map_err(access)?;
            // Keep the raw stamp for the exclusive update after the reader drops.
            let stamp = stream.stamp().map_err(access)?;
            let log = Log::fold(DataFile::new(stream), entry.clone())?;
            let append = log.validate_unindexed_append(bytes)?;
            let end = log.end;
            if stamp.size() < end {
                return Err(invalid());
            }
            // NTFS update access excludes every stream reader, including clones.
            drop(log);

            let expected = if append {
                end.checked_add(u64::try_from(bytes.len()).map_err(|_| invalid())?)
                    .ok_or_else(invalid)?
            } else {
                end
            };

            let mut update = dir.open_update(OsStr::new(EVENTS), stamp).map_err(access)?;
            let truncated = stamp.size() > end;
            if truncated {
                update.truncate(end).map_err(access)?;
            }
            if append {
                update.append(end, bytes).map_err(access)?;
            } else if !truncated {
                // A surviving complete record must be flushed before an idempotent retry.
                update.flush().map_err(access)?;
            }
            drop(update);

            let reopened = dir.open_stream(OsStr::new(EVENTS)).map_err(access)?;
            let observed = reopened.stamp().map_err(access)?;
            if observed.identity() != stamp.identity() || observed.size() != expected {
                return Err(invalid());
            }
            let log = Log::fold(DataFile::new(reopened), entry)?;
            if log.end != expected || log.validate_unindexed_append(bytes)? {
                return Err(invalid());
            }
            Ok(append)
        })
    }
}
