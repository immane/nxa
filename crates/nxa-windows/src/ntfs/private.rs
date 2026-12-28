//! Private host data, separate from the project file-tool policy.

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;

use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
};
use windows_sys::Win32::Foundation::{
    ERROR_BUFFER_OVERFLOW, ERROR_HANDLE_EOF, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA,
    ERROR_SHARING_VIOLATION, ERROR_SUCCESS, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, ACL_SIZE_INFORMATION, AclSizeInformation, DACL_SECURITY_INFORMATION,
    EqualSid, GetAclInformation, GetLengthSid, GetSecurityDescriptorControl,
    GetSecurityDescriptorOwner, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID,
    SE_DACL_PRESENT, SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ALL_ACCESS, FILE_ATTRIBUTE_READONLY, FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY,
    FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STREAM_INFO, FILE_TRAVERSE,
    FILE_WRITE_DATA, FileStreamInfo, GetFileInformationByHandleEx, READ_CONTROL,
};
use windows_sys::Win32::System::Memory::LocalSize;
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::create::{Stage, disposition};
use super::{
    BoundRoot, FileIdentity, check_opened_type, file_identity, file_stamp, open_at,
    open_at_with_security, split_child,
};

#[cfg(feature = "mxc-internal")]
mod ephemeral;
#[cfg(feature = "mxc-internal")]
pub(crate) use ephemeral::EphemeralFile;
#[cfg(test)]
mod durability;
mod guard;
mod relocate;
mod retire;
mod stage;
mod stream;
mod update;
pub use guard::PrivateGuard;
pub use stage::{PrivateStage, PublishedError};
pub use stream::PrivateStream;
pub use update::PrivateUpdate;

// The canonical 8.3 spelling needs no automatic short-name alias.
pub(crate) const WRITER_LOCK: &str = "NXA.LCK";

/// An app-owned NTFS directory with an explicit, protected current-user DACL.
///
/// This is discretionary access control, not encryption or isolation from
/// the same user, administrators, or privileged system services. The caller
/// supplies a trusted local application-data parent outside project scope.
pub struct PrivateDirectory {
    directory: File,
    ancestors: Vec<File>,
    base: Arc<[File]>,
    leaf: Box<[u16]>,
}

impl PrivateDirectory {
    /// Bind one private child under an existing fixed NTFS parent. Refuse
    /// unsafe existing directories instead of repairing their ACLs.
    pub fn open_or_create(parent: &Path, name: &OsStr) -> io::Result<Self> {
        Self::open_under(&BoundRoot::open(parent)?, name)
    }

    /// Bind an existing private child under an existing fixed NTFS parent.
    /// This never creates the child or repairs its ACL; a missing entry is
    /// reported as `NotFound`.
    pub fn open_existing(parent: &Path, name: &OsStr) -> io::Result<Self> {
        Self::open_under_existing(&BoundRoot::open(parent)?, name)
    }

    pub(crate) fn open_under(parent: &BoundRoot, name: &OsStr) -> io::Result<Self> {
        let leaf = component(name)?;
        Ok(Self {
            directory: open_private_directory(parent.parent(&[]), name)?,
            ancestors: Vec::new(),
            base: Arc::clone(&parent.directories),
            leaf: leaf.into_boxed_slice(),
        })
    }

    pub(crate) fn open_under_existing(parent: &BoundRoot, name: &OsStr) -> io::Result<Self> {
        let leaf = component(name)?;
        let security = SecurityDescriptor::current_user()?;
        Ok(Self {
            directory: open_existing_private_directory(parent.parent(&[]), &leaf, &security)?,
            ancestors: Vec::new(),
            base: Arc::clone(&parent.directories),
            leaf: leaf.into_boxed_slice(),
        })
    }

    /// Bind one private child under this verified directory without reopening
    /// the parent by name. The caller supplies a trusted store name.
    pub fn open_child(&self, name: &OsStr) -> io::Result<Self> {
        verify_descriptor(&self.directory, &SecurityDescriptor::current_user()?)?;
        let leaf = component(name)?;
        let ancestors = self.child_ancestors()?;
        Ok(Self {
            directory: open_private_directory(&self.directory, name)?,
            ancestors,
            base: Arc::clone(&self.base),
            leaf: leaf.into_boxed_slice(),
        })
    }

    /// Bind one existing private child under this verified directory without
    /// creating it or reopening the parent by name. Missing children return
    /// `NotFound`; unsafe entries are refused without repair.
    pub fn open_existing_child(&self, name: &OsStr) -> io::Result<Self> {
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let leaf = component(name)?;
        let ancestors = self.child_ancestors()?;
        Ok(Self {
            directory: open_existing_private_directory(&self.directory, &leaf, &security)?,
            ancestors,
            base: Arc::clone(&self.base),
            leaf: leaf.into_boxed_slice(),
        })
    }

    /// Flush namespace metadata for this pinned directory through a verified
    /// writable directory handle reopened relative to its pinned parent. The
    /// identity and private descriptor are checked before and after reopening;
    /// the handle is never obtained by a filesystem path. This is the Windows
    /// equivalent of syncing a parent directory after a rename or unlink.
    pub fn sync_namespace(&self) -> io::Result<()> {
        let security = SecurityDescriptor::current_user()?;
        let parent = self
            .ancestors
            .last()
            .or_else(|| self.base.last())
            .ok_or_else(|| io::Error::other("private NTFS parent handle is missing"))?;
        let parent_identity = file_identity(parent)?;
        let reopened = open_at(
            parent,
            &self.leaf,
            FILE_GENERIC_WRITE | FILE_LIST_DIRECTORY | FILE_TRAVERSE | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            FILE_DIRECTORY_FILE,
        )?;
        if file_identity(parent)? != parent_identity {
            return Err(io::Error::other("private NTFS parent identity changed"));
        }
        if file_identity(&reopened)? != self.identity()? {
            return Err(io::Error::other(
                "private NTFS directory identity changed while reopening",
            ));
        }
        verify_descriptor(&reopened, &security)?;
        reopened.sync_all()?;
        verify_descriptor(&reopened, &security)?;
        if self.identity()? != file_identity(&reopened)? {
            return Err(io::Error::other(
                "private NTFS directory identity changed during flush",
            ));
        }
        Ok(())
    }

    fn child_ancestors(&self) -> io::Result<Vec<File>> {
        let mut ancestors = self
            .ancestors
            .iter()
            .map(File::try_clone)
            .collect::<io::Result<Vec<_>>>()?;
        ancestors.push(self.directory.try_clone()?);
        Ok(ancestors)
    }

    pub(crate) fn identity(&self) -> io::Result<FileIdentity> {
        file_identity(&self.directory)
    }

    pub(crate) fn dos_path(&self) -> io::Result<std::path::PathBuf> {
        super::names::dos_path(&self.directory)
    }

    /// Bounded enumeration through this pinned private directory handle. This
    /// does not create a writer lock or modify the directory.
    pub fn list(&self, limit: usize) -> io::Result<super::DirectoryListing> {
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        super::directory::check_limit(limit)?;
        let listing = super::directory::scan(&self.directory, limit)?;
        verify_descriptor(&self.directory, &security)?;
        Ok(listing)
    }

    /// Read a bounded private regular file. Only a missing leaf yields `None`.
    pub fn read(&self, name: &OsStr, limit: usize) -> io::Result<Option<Vec<u8>>> {
        let name = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let file = match open_at(
            &self.directory,
            &name,
            FILE_READ_DATA | READ_CONTROL,
            FILE_SHARE_READ,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        ) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        verify_descriptor(&file, &security)?;
        verify_unnamed_data_stream(&file)?;
        let stamp = file_stamp(&file)?;
        if !stamp.has_single_link() {
            return Err(not_private());
        }
        if stamp.size > limit as u64 {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        (&file)
            .take((limit as u64).saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() > limit {
            return Err(too_large());
        }
        verify_descriptor(&file, &security)?;
        verify_descriptor(&self.directory, &security)?;
        if file_stamp(&file)? != stamp {
            return Err(not_private());
        }
        Ok(Some(bytes))
    }

    /// Try to acquire the store's exclusive writer handle without waiting
    /// for a competing holder. The empty lock file persists; closing the
    /// handle releases ownership without removing or replacing the file.
    pub fn try_writer(&self) -> io::Result<PrivateWriter<'_>> {
        let security = SecurityDescriptor::current_user()?;
        verify_descriptor(&self.directory, &security)?;
        let leaf = component(OsStr::new(WRITER_LOCK))?;
        let lock = open_at_with_security(
            &self.directory,
            &leaf,
            FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL,
            0, // Require data access with no sharing, including no delete.
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )
        .map_err(|error| sharing_violation(error, "private NTFS writer is busy"))?;
        verify_descriptor(&lock, &security)?;
        let stamp = file_stamp(&lock)?;
        if !stamp.has_single_link() || stamp.size != 0 {
            return Err(not_private());
        }
        Ok(PrivateWriter {
            store: self,
            _lock: lock,
        })
    }

    /// Hold a private directory's exclusive writer lock for the life of a
    /// host service. This pin keeps the directory and its ancestry bound.
    pub fn lease(self) -> io::Result<PrivateLease> {
        let lock = self.try_writer()?._lock;
        Ok(PrivateLease {
            _lock: lock,
            _directory: self,
        })
    }
}

/// Exclusive ownership guard for one host service, released on close.
pub struct PrivateLease {
    _lock: File,
    _directory: PrivateDirectory,
}

fn open_private_directory(base: &File, name: &OsStr) -> io::Result<File> {
    let name = component(name)?;
    let security = SecurityDescriptor::current_user()?;
    let existing = || open_existing_private_directory(base, &name, &security);
    match existing() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let created = match open_at_with_security(
                base,
                &name,
                FILE_TRAVERSE | FILE_LIST_DIRECTORY | READ_CONTROL,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                FILE_CREATE,
                FILE_DIRECTORY_FILE,
                Some(&security),
            ) {
                // Another creator may have won. Only accept their object
                // after the same descriptor and reparse checks.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return existing(),
                result => result?,
            };
            let created = check_opened_type(created, true)?;
            verify_descriptor(&created, &security)?;
            Ok(created)
        }
        result => result,
    }
}

fn open_existing_private_directory(
    base: &File,
    name: &[u16],
    security: &SecurityDescriptor,
) -> io::Result<File> {
    let directory = open_at(
        base,
        name,
        FILE_TRAVERSE | FILE_LIST_DIRECTORY | READ_CONTROL,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        FILE_OPEN,
        FILE_DIRECTORY_FILE,
    )?;
    let directory = check_opened_type(directory, true)?;
    verify_descriptor(&directory, security)?;
    Ok(directory)
}

/// Exclusive writer for cooperating users of a private directory. It is not
/// a lock on individual data files against unrelated same-user programs.
pub struct PrivateWriter<'a> {
    store: &'a PrivateDirectory,
    _lock: File,
}

impl PrivateWriter<'_> {
    /// Bounded enumeration through the pinned private directory handle.
    pub fn list(&self, limit: usize) -> io::Result<super::DirectoryListing> {
        self.store.list(limit)
    }

    /// Hold the verified old private file without sharing so it can be
    /// retired by handle after publishing a new, distinct name.
    pub fn prepare_retirement(
        &self,
        name: &OsStr,
        expected: &[u8],
    ) -> io::Result<PrivateRetirement<'_>> {
        let name = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        let directory = &self.store.directory;
        verify_descriptor(directory, &security)?;
        let file = open_at(
            directory,
            &name,
            FILE_READ_DATA | READ_CONTROL | DELETE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        verify_descriptor(&file, &security)?;
        let stamp = file_stamp(&file)?.validate_replaceable()?;
        if stamp.size != expected.len() as u64 {
            return Err(not_private());
        }
        let mut buffer = [0; 8192];
        for part in expected.chunks(buffer.len()) {
            (&file).read_exact(&mut buffer[..part.len()])?;
            if buffer[..part.len()] != *part {
                return Err(not_private());
            }
        }
        if file_stamp(&file)? != stamp {
            return Err(not_private());
        }
        Ok(PrivateRetirement {
            file,
            directory,
            security,
            stamp,
        })
    }

    /// Stage an owner-only file, flush it and publish without replacing any
    /// existing name. This does not promise crash durability of the rename.
    pub fn create_new(&mut self, name: &OsStr, contents: &[u8]) -> io::Result<()> {
        self.publish_new(name, contents, None)
    }

    /// Use a reserved staging name so a caller can recognize and retire an
    /// abandoned stage after a process exit. Neither name may already exist.
    pub fn create_new_with_staging(
        &self,
        name: &OsStr,
        contents: &[u8],
        staging: &OsStr,
    ) -> io::Result<()> {
        self.publish_new(name, contents, Some(data_component(staging)?))
    }

    fn publish_new(
        &self,
        name: &OsStr,
        contents: &[u8],
        staging: Option<Vec<u16>>,
    ) -> io::Result<()> {
        let name = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        let directory = &self.store.directory;
        verify_descriptor(directory, &security)?;
        let stage = match staging {
            Some(staging) => Stage::create_named(directory, &staging, Some(&security)),
            None => Stage::create(directory, Some(&security)),
        }?;
        if let Err(error) = verify_descriptor(stage.file(), &security) {
            return Err(stage.discard(error));
        }
        stage.publish(&name, contents, || verify_descriptor(directory, &security))?;
        Ok(())
    }

    /// Append to an existing private file only when its complete bytes match
    /// `expected`. Validation and data I/O use the same unshared handle.
    /// A write or flush failure may leave some or all of the requested bytes
    /// present; reopen and reconcile rather than automatically retrying.
    pub fn append_existing(
        &mut self,
        name: &OsStr,
        expected: &[u8],
        data: &[u8],
        limit: usize,
    ) -> io::Result<()> {
        if expected
            .len()
            .checked_add(data.len())
            .is_none_or(|length| length > limit)
        {
            return Err(too_large());
        }
        let name = data_component(name)?;
        let security = SecurityDescriptor::current_user()?;
        let directory = &self.store.directory;
        verify_descriptor(directory, &security)?;
        let mut file = open_at(
            directory,
            &name,
            FILE_READ_DATA | FILE_GENERIC_WRITE,
            0,
            FILE_OPEN,
            FILE_NON_DIRECTORY_FILE,
        )?;
        verify_descriptor(&file, &security)?;
        let stamp = file_stamp(&file)?;
        if !stamp.has_single_link() || stamp.attributes & FILE_ATTRIBUTE_READONLY != 0 {
            return Err(not_private());
        }
        if stamp.size != expected.len() as u64 {
            return Err(changed_journal());
        }
        let mut buffer = [0u8; 8192];
        for expected in expected.chunks(buffer.len()) {
            let current = &mut buffer[..expected.len()];
            file.read_exact(current)?;
            if current != expected {
                return Err(changed_journal());
            }
        }
        verify_descriptor(&file, &security)?;
        verify_descriptor(directory, &security)?;
        if file_stamp(&file)? != stamp {
            return Err(changed_journal());
        }
        // The size check and exact read left this synchronous handle at
        // EOF. No name-based reopen or truncate occurs.
        if file.write_all(data).and_then(|()| file.sync_all()).is_err() {
            return Err(io::Error::other(
                "private NTFS append is uncertain; reopen required",
            ));
        }
        Ok(())
    }
}

/// Dropping this handle without committing leaves the original entry intact.
pub struct PrivateRetirement<'a> {
    file: File,
    directory: &'a File,
    security: SecurityDescriptor,
    stamp: super::FileStamp,
}

impl PrivateRetirement<'_> {
    /// Unlink only the opened object. Never delete whatever is now at a path.
    pub fn retire(self) -> io::Result<()> {
        verify_descriptor(&self.file, &self.security)?;
        verify_descriptor(self.directory, &self.security)?;
        if file_stamp(&self.file)? != self.stamp {
            return Err(not_private());
        }
        disposition(&self.file)
    }
}

fn changed_journal() -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        "private NTFS append target changed",
    )
}

fn data_component(name: &OsStr) -> io::Result<Vec<u16>> {
    if name.eq_ignore_ascii_case(WRITER_LOCK) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private NTFS writer lock name is reserved",
        ));
    }
    if name.eq_ignore_ascii_case("owner") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private NTFS owner name is reserved",
        ));
    }
    component(name)
}

fn sharing_violation(error: io::Error, message: &'static str) -> io::Error {
    if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
        io::Error::new(io::ErrorKind::WouldBlock, message)
    } else {
        error
    }
}

const STREAM_BUFFER_BYTES: usize = 4096;

// The I/O manager requires FILE_STREAM_INFO records to be 8-byte aligned.
#[repr(align(8))]
struct StreamBuffer([u8; STREAM_BUFFER_BYTES]);

const _: () = {
    assert!(offset_of!(FILE_STREAM_INFO, StreamName) == 24);
    assert!(STREAM_BUFFER_BYTES <= u32::MAX as usize);
};

// NTFS reports the unnamed default stream, `::$DATA`, for every file,
// including an empty NTFS file; directories may have no streams. A missing
// default stream, buffer overflow, extra stream, or malformed record fails
// closed.
fn verify_unnamed_data_stream(file: &File) -> io::Result<()> {
    let mut buffer = StreamBuffer([0; STREAM_BUFFER_BYTES]);
    // SAFETY: the handle is live and owned by `file`; the 4096-byte buffer is
    // 8-byte aligned and writable for the duration of the call. FileStreamInfo
    // writes a bounded linked list of FILE_STREAM_INFO records into it.
    let success = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            buffer.0.as_mut_ptr().cast(),
            STREAM_BUFFER_BYTES as u32,
        )
    };
    if success == 0 {
        let error = io::Error::last_os_error();
        let stream_error = matches!(
            error.raw_os_error(),
            Some(code)
                if code == ERROR_MORE_DATA as i32
                    || code == ERROR_INSUFFICIENT_BUFFER as i32
                    || code == ERROR_BUFFER_OVERFLOW as i32
                    || code == ERROR_HANDLE_EOF as i32
        );
        return if stream_error {
            Err(not_private())
        } else {
            Err(error)
        };
    }
    if single_unnamed_data_stream(&buffer.0) {
        Ok(())
    } else {
        Err(not_private())
    }
}

fn single_unnamed_data_stream(buffer: &[u8]) -> bool {
    const HEADER: usize = offset_of!(FILE_STREAM_INFO, StreamName);
    const UNNAMED_DATA: [u16; 7] = [58, 58, 36, 68, 65, 84, 65]; // "::$DATA"
    if buffer.len() < HEADER {
        return false;
    }
    let next = u32::from_le_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]);
    let name_length = u32::from_le_bytes([buffer[4], buffer[5], buffer[6], buffer[7]]) as usize;
    let Some(name_end) = HEADER.checked_add(name_length) else {
        return false;
    };
    if next != 0 || !name_length.is_multiple_of(2) || name_end > buffer.len() {
        return false;
    }
    // NTFS reports the unnamed stream as `::$DATA` and includes its
    // terminating NUL in StreamNameLength (14 bytes); accept either spelling.
    let raw = &buffer[HEADER..name_end];
    let mut matched = 0usize;
    let mut nul = false;
    for pair in raw.chunks_exact(2) {
        let unit = u16::from_le_bytes([pair[0], pair[1]]);
        if matched < UNNAMED_DATA.len() {
            if unit != UNNAMED_DATA[matched] {
                return false;
            }
            matched += 1;
        } else if unit == 0 && !nul {
            nul = true;
        } else {
            return false;
        }
    }
    matched == UNNAMED_DATA.len()
}

fn component(name: &OsStr) -> io::Result<Vec<u16>> {
    let wide: Vec<_> = name.encode_wide().collect();
    let (_, parents) = split_child(&wide)?;
    if !parents.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected one private NTFS entry name",
        ));
    }
    Ok(wide)
}

fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "private file exceeds read limit",
    )
}

fn not_private() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "NTFS entry does not have the required private access policy",
    )
}

struct LocalAllocation(NonNull<c_void>);

impl LocalAllocation {
    fn new(ptr: *mut c_void) -> io::Result<Self> {
        NonNull::new(ptr).map(Self).ok_or_else(not_private)
    }
}

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: this type owns one allocation from a LocalFree-compatible API.
        unsafe { LocalFree(self.0.as_ptr()) };
    }
}

pub(super) struct SecurityDescriptor(LocalAllocation);

impl SecurityDescriptor {
    fn current_user() -> io::Result<Self> {
        let sid = current_user_sid_text()?;
        // P suppresses inheritance. No ACE is inheritable; each managed
        // directory and file is created with its own explicit descriptor.
        Self::from_sddl(&format!("O:{sid}D:P(A;;FA;;;{sid})"))
    }

    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide: Vec<_> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor = null_mut();
        // SAFETY: the input is terminated and the descriptor output is live.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(LocalAllocation::new(descriptor)?))
    }

    pub(super) fn as_ptr(&self) -> *const SECURITY_DESCRIPTOR {
        self.0.0.as_ptr().cast()
    }

    fn explicit_owner(&self) -> io::Result<PSID> {
        let mut owner = null_mut();
        let mut defaulted = 0;
        // SAFETY: this descriptor stays live and both required outputs are
        // writable. The returned SID is borrowed from this descriptor.
        if unsafe {
            GetSecurityDescriptorOwner(self.as_ptr().cast_mut().cast(), &mut owner, &mut defaulted)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if owner.is_null() || defaulted != 0 {
            return Err(not_private());
        }
        Ok(owner)
    }
}

fn current_user_sid_text() -> io::Result<String> {
    let mut token = null_mut();
    // SAFETY: uses the current process pseudo-handle and a valid output slot.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: success returned an owned real token handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    const WORDS: usize =
        (size_of::<TOKEN_USER>() + SECURITY_MAX_SID_SIZE as usize).div_ceil(size_of::<usize>());
    let mut buffer = [0usize; WORDS];
    let mut used = 0;
    // SAFETY: the aligned buffer can hold TOKEN_USER and the largest SID.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of::<[usize; WORDS]>() as u32,
            &mut used,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut text = null_mut();
    // SAFETY: the successful token query wrote TOKEN_USER and a live SID.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    // SAFETY: the SID's backing buffer and output slot are live.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let text = LocalAllocation::new(text.cast())?;
    let mut wide = Vec::new();
    // Win32 returns a terminated numeric SID string.
    let ptr = text.0.as_ptr().cast::<u16>();
    for index in 0..184 {
        // SAFETY: the string remains live; stop before reading past its NUL.
        let unit = unsafe { *ptr.add(index) };
        if unit == 0 {
            return String::from_utf16(&wide).map_err(|_| not_private());
        }
        wide.push(unit);
    }
    Err(not_private())
}

fn verify_descriptor(file: &File, expected: &SecurityDescriptor) -> io::Result<()> {
    let expected_owner = expected.explicit_owner()?;
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut acl = null_mut();
    // SAFETY: the handle was opened with READ_CONTROL and output slots are live.
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    let descriptor = LocalAllocation::new(descriptor)?;
    let mut control = 0;
    let mut revision = 0;
    // SAFETY: owner and ACL point into the returned descriptor, which is live.
    if owner.is_null()
        || acl.is_null()
        || unsafe { EqualSid(owner, expected_owner) } == 0
        || unsafe {
            GetSecurityDescriptorControl(descriptor.0.as_ptr(), &mut control, &mut revision)
        } == 0
        || control & (SE_DACL_PRESENT | SE_DACL_PROTECTED) != (SE_DACL_PRESENT | SE_DACL_PROTECTED)
    {
        return Err(not_private());
    }

    let base = descriptor.0.as_ptr().cast::<u8>();
    // SAFETY: GetSecurityInfo returned a live LocalFree-owned allocation.
    let capacity = unsafe { LocalSize(descriptor.0.as_ptr()) };
    let ace_start = acl
        .addr()
        .checked_sub(base.addr())
        .and_then(|offset| offset.checked_add(size_of::<ACL>()))
        .filter(|end| *end <= capacity)
        .ok_or_else(not_private)?;

    let mut info = ACL_SIZE_INFORMATION::default();
    // SAFETY: GetSecurityInfo supplies the nonnull ACL within the live
    // descriptor. The output points to an initialized size-info struct.
    if unsafe {
        GetAclInformation(
            acl,
            (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
        || info.AceCount != 1
    {
        return Err(not_private());
    }
    // SAFETY: the explicit owner SID is borrowed from the live, expected
    // descriptor built by Win32 from the current user's SID.
    let sid_len = unsafe { GetLengthSid(expected_owner) } as usize;
    let ace_len = offset_of!(ACCESS_ALLOWED_ACE, SidStart) + sid_len;
    if sid_len == 0
        || sid_len > SECURITY_MAX_SID_SIZE as usize
        || info.AclBytesInUse as usize != size_of::<ACL>() + ace_len
        || ace_len > capacity - ace_start
    {
        return Err(not_private());
    }
    // SAFETY: AclBytesInUse covers the one initialized ACE after the ACL
    // header; the full range has also been checked against the allocation.
    let ace = unsafe { std::slice::from_raw_parts(base.add(ace_start), ace_len) };
    // SAFETY: Win32 returned this SID's byte length; expected stays live.
    let owner_sid = unsafe { std::slice::from_raw_parts(expected_owner.cast::<u8>(), sid_len) };
    if is_private_owner_ace(ace, owner_sid) {
        Ok(())
    } else {
        Err(not_private())
    }
}

fn is_private_owner_ace(ace: &[u8], owner: &[u8]) -> bool {
    const _: () = assert!(offset_of!(ACCESS_ALLOWED_ACE, SidStart) == 8);
    let [kind, flags, size_lo, size_hi, a, b, c, d, sid @ ..] = ace else {
        return false;
    };
    u32::from(*kind) == ACCESS_ALLOWED_ACE_TYPE
        && *flags == 0
        && usize::from(u16::from_le_bytes([*size_lo, *size_hi])) == ace.len()
        && u32::from_le_bytes([*a, *b, *c, *d]) == FILE_ALL_ACCESS
        && sid == owner
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod read_tests {
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> io::Result<Self> {
            for _ in 0..32 {
                let path = std::env::temp_dir().join(format!(
                    "nxa-private-read-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Ok(Self(path)),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(error) => return Err(error),
                }
            }
            Err(io::ErrorKind::AlreadyExists.into())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("private read fixture cleanup failed: {error}");
            }
        }
    }

    #[test]
    fn read_accepts_empty_files_and_refuses_named_streams_and_invalid_names() -> io::Result<()> {
        let fixture = Fixture::new()?;
        let dir = PrivateDirectory::open_or_create(&fixture.0, OsStr::new("private"))?;
        let empty = OsStr::new("empty.bin");
        {
            let mut writer = dir.try_writer()?;
            writer.create_new(empty, b"")?;
        }
        assert_eq!(dir.read(empty, 16)?.as_deref(), Some(b"".as_slice()));

        let name = OsStr::new("data.bin");
        {
            let mut writer = dir.try_writer()?;
            writer.create_new(name, b"body")?;
        }
        let security = SecurityDescriptor::current_user()?;
        let stream_component: Vec<u16> = "data.bin:hidden".encode_utf16().collect();
        let mut stream = open_at_with_security(
            &dir.directory,
            &stream_component,
            FILE_WRITE_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN_IF,
            FILE_NON_DIRECTORY_FILE,
            Some(&security),
        )?;
        stream.write_all(b"hidden")?;
        stream.sync_all()?;
        drop(stream);
        assert_eq!(
            dir.read(name, 16).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fs::read(fixture.0.join("private").join(name))?, b"body");

        for reserved in ["owner", "OWNER", "NXA.LCK", "nxa.lck"] {
            assert_eq!(
                dir.read(OsStr::new(reserved), 16).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{reserved}"
            );
        }
        let long_valid = "a".repeat(255);
        assert_eq!(dir.read(OsStr::new(&long_valid), 16)?, None);
        let long_invalid = "a".repeat(256);
        assert_eq!(
            dir.read(OsStr::new(&long_invalid), 16).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        Ok(())
    }
}
