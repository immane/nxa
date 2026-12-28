//! Windows application-data placement, independent of frontend composition.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Arc;

use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath};
use windows_sys::core::GUID;

use crate::ntfs::{BoundRoot, FileIdentity, PrivateDirectory, PrivateLease};
use crate::path::MAX_PATH_UNITS;

mod coordination;
pub use coordination::{CheckoutMode, CoordinatedV6};

const APP_ROOT: &str = "nxa";
const V6_STORE: &str = "v6";
const DESKTOP_VIEW: &str = "desktop-view";
const CHECKOUT_LAYOUT_LIMIT: usize = 2;

/// Private per-user state outside the selected project's directory tree.
pub struct AppData {
    root: PrivateDirectory,
}

/// A verified checkout identity bound to the current user's private
/// application-data location. Constructing it neither creates nor locks
/// anything; store opens revalidate overlap against the bound handles.
pub struct CheckoutBinding {
    base: BoundRoot,
    project: Arc<BoundRoot>,
    storage_key: String,
}

/// A verified checkout's private session directory and its managed revision-6
/// store directory. The project and checkout handles stay pinned for its
/// lifetime.
pub struct ManagedV6 {
    project: Arc<BoundRoot>,
    checkout: PrivateDirectory,
    v6: PrivateDirectory,
    storage_key: String,
}

impl ManagedV6 {
    /// Identity of the pinned per-checkout session directory.
    pub fn checkout_identity(&self) -> io::Result<FileIdentity> {
        self.checkout.identity()
    }

    /// The managed revision-6 store directory.
    pub fn v6_directory(&self) -> &PrivateDirectory {
        &self.v6
    }

    /// The pinned per-checkout directory containing `v6/` and presentation
    /// state such as `desktop-view/`.
    pub fn checkout_directory(&self) -> &PrivateDirectory {
        &self.checkout
    }
}

/// Fixed host-owned areas. No project or model string chooses their names.
#[derive(Clone, Copy)]
pub enum AppDataArea {
    Config,
    Sessions,
    Logs,
    WebView,
    #[cfg(feature = "mxc-internal")]
    MxcRequests,
    #[cfg(feature = "mxc-component")]
    MxcRuntime,
}

impl AppDataArea {
    fn name(self) -> &'static str {
        match self {
            Self::Config => "config",
            Self::Sessions => "sessions",
            Self::Logs => "logs",
            Self::WebView => "webview",
            #[cfg(feature = "mxc-internal")]
            Self::MxcRequests => "mxc",
            #[cfg(feature = "mxc-component")]
            Self::MxcRuntime => "mxc-runtime-1.1.0",
        }
    }
}

impl AppData {
    /// Bind or create `nxa` under the current user's Local AppData known
    /// folder. No fallback to the workspace or a temporary directory.
    ///
    /// Call again when selecting another project. A project must not contain
    /// the app-data root or be located inside it.
    pub fn open_for_project(project: &Path) -> io::Result<Self> {
        Self::open_at(&known_local_app_data()?, project)
    }

    pub(crate) fn open_at(local_app_data: &Path, project: &Path) -> io::Result<Self> {
        let project = BoundRoot::open(project)?;
        let base = BoundRoot::open(local_app_data)?;
        open_app_creating(&base, &project)
    }

    /// Bind the selected checkout and its private sessions identity without
    /// creating directories or acquiring the legacy `owner` lease.
    pub fn bind_checkout(project: &Path) -> io::Result<CheckoutBinding> {
        Self::bind_checkout_at(&known_local_app_data()?, project)
    }

    /// Test-only checkout binding under an injected disposable Local AppData
    /// root. Never compiled into normal builds.
    #[cfg(feature = "test-hooks")]
    pub fn bind_checkout_at_for_tests(
        local_app_data: &Path,
        project: &Path,
    ) -> io::Result<CheckoutBinding> {
        Self::bind_checkout_at(local_app_data, project)
    }

    fn bind_checkout_at(local_app_data: &Path, project: &Path) -> io::Result<CheckoutBinding> {
        let project = Arc::new(BoundRoot::open(project)?);
        let base = BoundRoot::open(local_app_data)?;
        let storage_key = project.storage_key()?;
        Ok(CheckoutBinding {
            base,
            project,
            storage_key,
        })
    }

    /// Open a single area lazily through the already bound private root.
    /// Each area has its own writer guard. This does not configure a logger
    /// or a WebView engine, or authorize those libraries to write directly.
    pub fn open_area(&self, area: AppDataArea) -> io::Result<PrivateDirectory> {
        self.root.open_child(OsStr::new(area.name()))
    }

    // Open an existing private area without creating it.
    fn open_existing_area(&self, area: AppDataArea) -> io::Result<PrivateDirectory> {
        self.root.open_existing_child(OsStr::new(area.name()))
    }

    /// Bind a private profile for the native desktop. Retain the returned
    /// directory for the lifetime of the named WebView2 handoff.
    pub fn open_webview_profile(&self) -> io::Result<(PrivateDirectory, PathBuf)> {
        let directory = self.open_area(AppDataArea::WebView)?;
        let path = directory.dos_path()?;
        Ok((directory, path))
    }

    /// Open a workspace-specific, exclusive history store. The reserved
    /// `default` project designation must never bind another checkout's
    /// saved conversation to this workspace's tools.
    pub fn open_project_sessions(project: &Path) -> io::Result<(PrivateDirectory, PrivateLease)> {
        Self::open_project_sessions_at(&known_local_app_data()?, project)
    }

    fn open_project_sessions_at(
        local_app_data: &Path,
        project: &Path,
    ) -> io::Result<(PrivateDirectory, PrivateLease)> {
        let binding = Self::bind_checkout_at(local_app_data, project)?;
        let app = open_app_creating(&binding.base, binding.project.as_ref())?;
        let directory = app
            .open_area(AppDataArea::Sessions)?
            .open_child(OsStr::new(&binding.storage_key))?;
        let owner = directory.open_child(OsStr::new("owner"))?.lease()?;
        Ok((directory, owner))
    }
}

fn open_app_creating(base: &BoundRoot, project: &BoundRoot) -> io::Result<AppData> {
    if base.has_ancestor(project.identity())? {
        return Err(project_overlap());
    }
    let root = PrivateDirectory::open_under(base, OsStr::new(APP_ROOT))?;
    if project.has_ancestor(root.identity()?)? {
        return Err(project_overlap());
    }
    Ok(AppData { root })
}

fn open_app_existing(base: &BoundRoot, project: &BoundRoot) -> io::Result<AppData> {
    if base.has_ancestor(project.identity())? {
        return Err(project_overlap());
    }
    let root = PrivateDirectory::open_under_existing(base, OsStr::new(APP_ROOT))?;
    if project.has_ancestor(root.identity()?)? {
        return Err(project_overlap());
    }
    Ok(AppData { root })
}

impl CheckoutBinding {
    /// Open only an existing managed v6 store for inspection. This never
    /// creates directories, lock files or metadata, and refuses legacy or
    /// unknown checkout entries without modifying them.
    pub fn inspect_existing(&self) -> io::Result<ManagedV6> {
        self.bind_v6_layout(false)
    }

    /// Open or initialize the normal managed v6 store for a writer. Absent
    /// clean locations may be created; an old or unknown checkout layout fails
    /// closed untouched.
    pub fn open_managed_v6(&self) -> io::Result<ManagedV6> {
        self.bind_v6_layout(true)
    }

    fn bind_v6_layout(&self, creating: bool) -> io::Result<ManagedV6> {
        let checkout = if creating {
            self.open_managed_checkout()?
        } else {
            self.open_existing_checkout()?
        };
        let layout = validate_checkout_layout(&checkout)?;
        if layout.desktop_view {
            checkout.open_existing_child(OsStr::new(DESKTOP_VIEW))?;
        }
        let v6 = if creating {
            checkout.open_child(OsStr::new(V6_STORE))?
        } else {
            if !layout.v6 {
                return Err(v6_missing());
            }
            checkout.open_existing_child(OsStr::new(V6_STORE))?
        };
        Ok(ManagedV6 {
            project: Arc::clone(&self.project),
            checkout,
            v6,
            storage_key: self.storage_key.clone(),
        })
    }

    fn open_existing_checkout(&self) -> io::Result<PrivateDirectory> {
        let app = open_app_existing(&self.base, self.project.as_ref())?;
        let sessions = app.open_existing_area(AppDataArea::Sessions)?;
        sessions.open_existing_child(OsStr::new(&self.storage_key))
    }

    fn open_managed_checkout(&self) -> io::Result<PrivateDirectory> {
        let app = open_app_creating(&self.base, self.project.as_ref())?;
        let sessions = app.open_area(AppDataArea::Sessions)?;
        sessions.open_child(OsStr::new(&self.storage_key))
    }
}

struct CheckoutLayout {
    v6: bool,
    desktop_view: bool,
}

fn validate_checkout_layout(checkout: &PrivateDirectory) -> io::Result<CheckoutLayout> {
    let listing = checkout.list(CHECKOUT_LAYOUT_LIMIT)?;
    // Filtered entries (reparse points, staging names, invalid names) still
    // consume the scan budget but are omitted from `entries`; comparing the
    // counts makes any such entry fail closed.
    if listing.truncated || listing.scanned != listing.entries.len() {
        return Err(unsupported_layout());
    }
    let mut layout = CheckoutLayout {
        v6: false,
        desktop_view: false,
    };
    for entry in &listing.entries {
        if !entry.is_dir {
            return Err(unsupported_layout());
        }
        if layout_name_is(entry.name.as_os_str(), V6_STORE) {
            if layout.v6 {
                return Err(unsupported_layout());
            }
            layout.v6 = true;
        } else if layout_name_is(entry.name.as_os_str(), DESKTOP_VIEW) {
            if layout.desktop_view {
                return Err(unsupported_layout());
            }
            layout.desktop_view = true;
        } else {
            return Err(unsupported_layout());
        }
    }
    Ok(layout)
}

fn layout_name_is(name: &OsStr, expected: &str) -> bool {
    name.to_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

fn unsupported_layout() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "unsupported Windows session store layout; back up the store and remove or reset legacy entries",
    )
}

fn v6_missing() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "managed Windows v6 session store does not exist",
    )
}

/// Check whether the bound checkout can contain or reside in private
/// application data. An error means the check could not be completed.
/// Unlike opening the store, this never creates anything.
pub fn project_overlaps_private_data(project: &BoundRoot) -> io::Result<bool> {
    let base = BoundRoot::open(&known_local_app_data()?)?;
    overlaps(&base, project)
}

fn overlaps(base: &BoundRoot, project: &BoundRoot) -> io::Result<bool> {
    if base.has_ancestor(project.identity())? {
        return Ok(true);
    }
    // The held project ancestor chain prevents replacing an existing parent
    // between inspection and binding.
    match base.inspect_entry(Path::new(APP_ROOT))? {
        Some((id, _)) => project.has_ancestor(id),
        None => Ok(false),
    }
}

fn project_overlap() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Windows application data and project directories overlap",
    )
}

struct KnownFolderPath(*mut u16);

impl Drop for KnownFolderPath {
    fn drop(&mut self) {
        // SAFETY: the Shell API documents CoTaskMemFree for its result
        // including failure; CoTaskMemFree accepts null.
        unsafe { CoTaskMemFree(self.0.cast()) };
    }
}

pub(crate) fn known_local_app_data() -> io::Result<PathBuf> {
    known_folder(&FOLDERID_LocalAppData)
}

pub(crate) fn known_folder(folder: &GUID) -> io::Result<PathBuf> {
    let mut result = KnownFolderPath(null_mut());
    // SAFETY: the GUID and output slot are valid. Flags zero request
    // verification without creation, and a null token means current user.
    let status = unsafe { SHGetKnownFolderPath(folder, 0, null_mut(), &mut result.0) };
    if status < 0 {
        return Err(io::Error::other(format!(
            "Windows Known Folder lookup failed (HRESULT 0x{:08x})",
            status as u32,
        )));
    }
    if !result.0.is_null() {
        for length in 0..=MAX_PATH_UNITS {
            // SAFETY: success returns a terminated UTF-16 allocation; never
            // read past its first NUL or our local path size limit.
            if unsafe { *result.0.add(length) } == 0 {
                if length > 0 {
                    // SAFETY: the scan just established this initialized range.
                    let units = unsafe { std::slice::from_raw_parts(result.0, length) };
                    return Ok(OsString::from_wide(units).into());
                }
                break;
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Windows Known Folder path is invalid",
    ))
}

#[cfg(test)]
mod tests;
