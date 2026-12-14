//! One pass over other processes in the caller's Windows logon session.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{io, process, ptr};

use anyhow::{Context, Result};
use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, HANDLE, LUID};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics,
};
use windows_sys::Win32::System::ProcessStatus::{K32EmptyWorkingSet, K32EnumProcesses};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA,
};

use crate::{budget, display, i18n::tr};

/// A failed or inaccessible target must not prevent processing the remaining PIDs.
pub(crate) fn run() -> Result<()> {
    let own_pid = process::id();
    let logon = logon_id(unsafe { GetCurrentProcess() })?;
    let pids = process_ids()?;
    let before = budget::memory_status()?.ullAvailPhys;
    let mut trimmed = 0;
    let mut skipped = 0;
    for pid in pids {
        if pid == 0 || pid == own_pid {
            continue;
        }
        match trim_process(pid, logon) {
            Ok(true) => trimmed += 1,
            Ok(false) => skipped += 1,
            Err(error) => {
                skipped += 1;
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::PermissionDenied)
                {
                    tracing::debug!(pid, ?error, "memory_trim_access_denied");
                } else {
                    display::trim_warning(&error.context(tr!("trim-process", pid = pid)));
                }
            }
        }
    }
    let after = budget::memory_status()?.ullAvailPhys;
    display::memory_trimmed(trimmed, skipped, before, after);
    Ok(())
}

fn process_ids() -> Result<Vec<u32>> {
    let mut ids = Vec::new();
    let mut count = 1024;
    loop {
        let bytes = u32::try_from(count * size_of::<u32>())?;
        ids.try_reserve_exact(count - ids.len())?;
        ids.resize(count, 0);
        let mut written = 0;
        // PSAPI reports bytes written. A full array may have truncated the list.
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), bytes, &mut written) } == 0 {
            return Err(io::Error::last_os_error()).context("K32EnumProcesses");
        }
        if written < bytes {
            ids.truncate(written as usize / size_of::<u32>());
            return Ok(ids);
        }
        count *= 2;
    }
}

fn trim_process(pid: u32, logon: LUID) -> Result<bool> {
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA;
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() {
        let error = io::Error::last_os_error();
        // A process can exit between enumeration and OpenProcess.
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(false);
        }
        return Err(error).context("OpenProcess");
    }
    // Keep the same handle for the identity check and the trim, even if the PID is reused.
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    let target = logon_id(process.as_raw_handle())?;
    if target.HighPart != logon.HighPart || target.LowPart != logon.LowPart {
        return Ok(false);
    }
    if unsafe { K32EmptyWorkingSet(process.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error()).context("K32EmptyWorkingSet");
    }
    Ok(true)
}

/// AuthenticationId identifies the user's individual logon, including across token copies.
fn logon_id(process: HANDLE) -> Result<LUID> {
    let mut handle = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut handle) } == 0 {
        return Err(io::Error::last_os_error()).context("OpenProcessToken");
    }
    let token = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut stats = TOKEN_STATISTICS::default();
    let mut written = 0;
    // TokenStatistics returns a fixed-size structure with no borrowed token data.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenStatistics,
            ptr::from_mut(&mut stats).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut written,
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("GetTokenInformation");
    }
    Ok(stats.AuthenticationId)
}
