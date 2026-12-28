//! Test-only process memory queries for native measurement probes.

use std::io;
use std::mem::size_of;

use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Peak working set of the current process in bytes.
pub fn peak_working_set_bytes() -> io::Result<u64> {
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: the process pseudo-handle is always valid for the caller, and
    // `counters` is a writable structure whose size is passed in `cb`.
    let status = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if status == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(counters.PeakWorkingSetSize as u64)
}
