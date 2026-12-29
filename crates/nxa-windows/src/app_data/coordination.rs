//! Checkout-scoped coordination for managed revision-6 stores.

use std::ffi::OsStr;
use std::io;

use crate::ntfs::{PrivateDirectory, PrivateGuard};

use super::{ManagedV6, v6_missing, validate_checkout_layout};

const CHECKOUT_GUARD: &str = "checkout.lock";

/// How a managed revision-6 checkout is coordinated.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckoutMode {
    /// Normal operation: a shared guard that may create the guard entry.
    Normal,
    /// Read-only inspection: a shared guard that requires an existing entry.
    Inspect,
    /// Offline maintenance: an exclusive guard that requires an existing entry.
    Maintenance,
}

impl CheckoutMode {
    fn guard_parameters(self) -> (bool, bool) {
        match self {
            Self::Normal => (false, true),
            Self::Inspect => (false, false),
            Self::Maintenance => (true, false),
        }
    }
}

/// A coordinated capability for one verified checkout's revision-6 store.
///
/// The capability owns the pinned [`ManagedV6`] handles and the checkout
/// guard for its lifetime. Dropping it releases the guard without removing
/// the guard entry.
pub struct CoordinatedV6 {
    managed: ManagedV6,
    _guard: PrivateGuard,
    mode: CheckoutMode,
}

impl ManagedV6 {
    /// Acquire the checkout guard for `mode` and revalidate the pinned
    /// layout and verified project key while the guard is held. This never
    /// touches the legacy `owner` or `NXA.LCK` entries.
    pub fn coordinate(self, mode: CheckoutMode) -> io::Result<CoordinatedV6> {
        // Avoid creating even the v6 guard entry when the held binding no
        // longer matches the verified checkout. The post-guard check below
        // is authoritative against concurrent changes.
        self.validate_held_binding()?;
        let (exclusive, create) = mode.guard_parameters();
        let guard = self
            .v6
            .try_guard(OsStr::new(CHECKOUT_GUARD), exclusive, create)?;
        self.validate_held_binding()?;
        Ok(CoordinatedV6 {
            managed: self,
            _guard: guard,
            mode,
        })
    }

    fn validate_held_binding(&self) -> io::Result<()> {
        let layout = validate_checkout_layout(&self.checkout)?;
        if !layout.v6 {
            return Err(v6_missing());
        }
        if self.project.storage_key()? != self.storage_key {
            return Err(project_key_changed());
        }
        Ok(())
    }
}

impl CoordinatedV6 {
    /// The managed revision-6 store directory.
    pub fn directory(&self) -> &PrivateDirectory {
        self.managed.v6_directory()
    }

    /// The pinned per-checkout directory containing `v6/` and `desktop-view/`.
    pub fn checkout_directory(&self) -> &PrivateDirectory {
        self.managed.checkout_directory()
    }

    /// The coordination mode granted by this capability.
    pub fn mode(&self) -> CheckoutMode {
        self.mode
    }

    /// Existing verified checkout storage key captured from the binding.
    ///
    /// This is an internal scope key for store tokens, not a permission or
    /// authorization. It is never derived from a path spelling.
    pub fn checkout_key(&self) -> &str {
        &self.managed.storage_key
    }
}

fn project_key_changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Windows checkout project identity changed; reopen the checkout binding",
    )
}
