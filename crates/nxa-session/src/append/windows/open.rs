use super::{WindowsHistoryInspection, access};
use crate::store_error;
use nxa_core::AgentError;
use nxa_windows::app_data::{AppData, CheckoutMode};
use std::io;
use std::path::Path;

pub(super) fn open_error(error: io::Error) -> AgentError {
    match error.kind() {
        io::ErrorKind::NotFound => {
            store_error("saved session history is unavailable for this checkout")
        }
        io::ErrorKind::PermissionDenied => {
            store_error("private Windows session location is unavailable")
        }
        io::ErrorKind::Unsupported => store_error(
            "unsupported Windows history location or layout; use local NTFS and back up any legacy history before resetting",
        ),
        _ => access(error),
    }
}

impl WindowsHistoryInspection {
    /// Open an existing verified checkout's managed revision-6 store for
    /// read-only inspection. Check the first page now; later pages and bodies
    /// are validated on demand. Never create or repair missing data.
    pub fn open_existing(project: &Path) -> Result<Self, AgentError> {
        let binding = AppData::bind_checkout(project).map_err(open_error)?;
        let managed = binding.inspect_existing().map_err(open_error)?;
        let checkout = managed
            .coordinate(CheckoutMode::Inspect)
            .map_err(open_error)?;
        let inspection = Self::new(checkout);
        // Validate the opening index and binding pair without opening a body.
        inspection.list_page(None, 1)?;
        Ok(inspection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nxa_core::{ErrorCategory, RetryGuidance};

    #[test]
    fn opening_errors_are_sanitized_with_unavailable_and_busy_mappings() {
        for (kind, expected) in [
            (
                io::ErrorKind::NotFound,
                "saved session history is unavailable for this checkout",
            ),
            (
                io::ErrorKind::PermissionDenied,
                "private Windows session location is unavailable",
            ),
            (
                io::ErrorKind::Unsupported,
                "unsupported Windows history location or layout; use local NTFS and back up any legacy history before resetting",
            ),
        ] {
            let error = open_error(io::Error::new(kind, "C:\\private\\checkout\\secret"));
            assert_eq!(error.category(), ErrorCategory::StorageFailure);
            assert_eq!(error.message(), expected);
            assert_eq!(error.retry(), RetryGuidance::DoNotRetry);
            assert!(!error.message().contains("private\\checkout"));
        }
        let busy = open_error(io::Error::new(
            io::ErrorKind::WouldBlock,
            "C:\\private\\checkout\\checkout.lock",
        ));
        assert_eq!(busy.message(), "session is in use by another writer");
        assert_eq!(busy.retry(), RetryGuidance::RetryAfterBackoff);
    }
}
