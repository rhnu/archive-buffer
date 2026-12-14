use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use std::{fmt, io};

use windows_sys::Win32::Foundation::{
    ERROR_COMMITMENT_LIMIT, ERROR_NOT_ENOUGH_MEMORY, ERROR_OUTOFMEMORY, HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::i18n::tr;

const MIB: u64 = 1024 * 1024;
const MIN_SYSTEM_RESERVE: u64 = 64 * MIB;
const PROCESS_RESERVE: u64 = 16 * MIB;
const MAX_BUFFER_GROWTH_AGE: Duration = Duration::from_millis(100);
const MAX_CACHED_BUFFER_GROWTH: u64 = 8 * MIB;
const MIN_CACHED_BUFFER_HEADROOM: u64 = 16 * MIB;
const MAX_CACHED_BUFFER_ALLOCATION: u64 = MIB;

/// Track this process's commit and enforce an absolute commit ceiling through Windows.
pub(crate) struct Budget {
    job: OwnedHandle,
    startup_limit: u64,
    effective_ceiling: u64,
    limit: Mutex<LimitState>,
}

struct LimitState {
    hard_limit: u64,
    buffer_growth: Option<BufferGrowth>,
}

/// A recent snapshot permits a limited amount of small buffer allocations.
struct BufferGrowth {
    checked_at: Instant,
    remaining: u64,
}

impl BufferGrowth {
    fn after_check(checked_at: Instant, available: u64, allocated: u64) -> Option<Self> {
        let remaining = available
            .saturating_sub(allocated)
            .saturating_sub(MIN_CACHED_BUFFER_HEADROOM)
            .min(MAX_CACHED_BUFFER_GROWTH);
        (remaining != 0).then_some(Self {
            checked_at,
            remaining,
        })
    }

    fn charge(&mut self, bytes: u64, now: Instant) -> bool {
        if bytes > MAX_CACHED_BUFFER_ALLOCATION
            || bytes > self.remaining
            || now.duration_since(self.checked_at) >= MAX_BUFFER_GROWTH_AGE
        {
            return false;
        }
        self.remaining -= bytes;
        true
    }
}

pub(crate) struct MemoryReport {
    pub(crate) current: u64,
    pub(crate) peak: u64,
    pub(crate) startup_limit: u64,
    pub(crate) hard_limit: u64,
    pub(crate) available_growth: u64,
}

impl Budget {
    pub(crate) fn new() -> io::Result<Self> {
        let state = MemoryState::read()?;
        let startup_limit = round_down(
            state.available_physical - state.available_physical.div_ceil(5),
            state.page_size,
        );
        let process = unsafe { GetCurrentProcess() };
        let mut in_job = 0;
        if unsafe { IsProcessInJob(process, ptr::null_mut(), &mut in_job) } == 0 {
            return Err(last_error("budget-is-process-in-job-failed"));
        }
        let effective_ceiling = if in_job != 0 {
            startup_limit.min(inherited_ceiling()?)
        } else {
            startup_limit
        };
        let effective_ceiling = round_down(effective_ceiling, state.page_size);
        if effective_ceiling.saturating_sub(state.current) < PROCESS_RESERVE {
            return Err(io::Error::new(
                io::ErrorKind::OutOfMemory,
                tr!(
                    "budget-startup-headroom",
                    ceiling = effective_ceiling,
                    current = state.current
                ),
            ));
        }

        // The job is unnamed and starts empty. The returned handle is owned by this budget.
        let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if handle.is_null() {
            return Err(last_error("budget-create-job-object-failed"));
        }
        let job = unsafe { OwnedHandle::from_raw_handle(handle) };
        set_job_limit(job.as_raw_handle(), startup_limit)?;
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            let message = if in_job != 0 {
                "budget-attach-to-existing-job-failed"
            } else {
                "budget-attach-process-limit-failed"
            };
            return Err(last_error(message));
        }
        Ok(Self {
            job,
            startup_limit,
            effective_ceiling,
            limit: Mutex::new(LimitState {
                hard_limit: startup_limit,
                buffer_growth: None,
            }),
        })
    }

    /// Refresh the admission limit immediately before a potentially large operation.
    pub(crate) fn preflight(&self, additional: u64) -> io::Result<()> {
        check_growth(additional, self.available_growth()?)
    }

    pub(crate) fn available_growth(&self) -> io::Result<u64> {
        let mut limit = self.lock_limit()?;
        self.refresh_growth(&mut limit)
    }

    /// Admit a buffer reservation and charge its full allocation to the shared allowance.
    pub(crate) fn reserve_buffer(
        &self,
        minimum: u64,
        preferred: u64,
        allocate: impl FnOnce(u64) -> io::Result<()>,
    ) -> io::Result<()> {
        // Serialize admission through the allocation so another check observes its commit.
        let mut limit = self.lock_limit()?;
        let now = Instant::now();
        if let Some(growth) = &mut limit.buffer_growth
            && growth.charge(preferred, now)
        {
            let result = allocate(preferred);
            if result.is_err() {
                limit.buffer_growth = None;
            }
            return result;
        }

        let available = self.refresh_growth(&mut limit)?;
        check_growth(minimum, available)?;
        let allocated = preferred.min(available);
        allocate(allocated)?;
        limit.buffer_growth = BufferGrowth::after_check(now, available, allocated);
        Ok(())
    }

    fn refresh_growth(&self, limit: &mut LimitState) -> io::Result<u64> {
        // Explicit preflights may precede native allocations outside the allowance.
        limit.buffer_growth = None;
        let mut state = MemoryState::read()?;
        let desired = state.desired_limit(self.effective_ceiling);
        let raised = desired > limit.hard_limit;
        if desired != limit.hard_limit {
            set_job_limit(self.job.as_raw_handle(), desired)?;
            limit.hard_limit = desired;
        }
        // The first observation may still reflect our previous, tighter job limit.
        if raised {
            state = MemoryState::read()?;
        }
        Ok(state.available_growth(limit.hard_limit))
    }

    pub(crate) fn report(&self) -> io::Result<MemoryReport> {
        let limit = self.lock_limit()?;
        let state = MemoryState::read()?;
        Ok(MemoryReport {
            current: state.current,
            peak: state.peak,
            startup_limit: self.startup_limit,
            hard_limit: limit.hard_limit,
            available_growth: state.available_growth(limit.hard_limit.min(self.effective_ceiling)),
        })
    }

    fn lock_limit(&self) -> io::Result<MutexGuard<'_, LimitState>> {
        self.limit
            .lock()
            .map_err(|_| io::Error::other(tr!("budget-limit-lock-poisoned")))
    }
}

struct MemoryState {
    current: u64,
    peak: u64,
    available_physical: u64,
    available_system_commit: u64,
    available_process_commit: u64,
    page_size: u64,
}

/// Query the same Windows memory counters for startup trimming and budget checks.
pub(crate) fn memory_status() -> io::Result<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..MEMORYSTATUSEX::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(last_error("budget-get-global-memory-status-failed"));
    }
    Ok(status)
}

impl MemoryState {
    fn read() -> io::Result<Self> {
        let status = memory_status()?;
        let mut system = PERFORMANCE_INFORMATION::default();
        let mut process = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..PROCESS_MEMORY_COUNTERS_EX::default()
        };

        // These writable structures match the respective Win32 API layouts and sizes.
        if unsafe {
            K32GetPerformanceInfo(&mut system, size_of::<PERFORMANCE_INFORMATION>() as u32)
        } == 0
        {
            return Err(last_error("budget-get-performance-info-failed"));
        }
        if unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                ptr::from_mut(&mut process).cast(),
                size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
        } == 0
        {
            return Err(last_error("budget-get-process-memory-info-failed"));
        }

        Ok(Self {
            current: process.PrivateUsage as u64,
            peak: process.PeakPagefileUsage as u64,
            available_physical: status.ullAvailPhys,
            available_system_commit: ((system.CommitLimit.saturating_sub(system.CommitTotal))
                as u64)
                .saturating_mul(system.PageSize as u64),
            available_process_commit: status.ullAvailPageFile,
            page_size: system.PageSize as u64,
        })
    }

    fn system_growth(&self) -> u64 {
        let physical_reserve = MIN_SYSTEM_RESERVE.max(self.available_physical.div_ceil(5));
        self.available_physical
            .saturating_sub(physical_reserve)
            .min(
                self.available_system_commit
                    .saturating_sub(MIN_SYSTEM_RESERVE),
            )
    }

    fn desired_limit(&self, startup_limit: u64) -> u64 {
        // Leave room for existing allocations and small allocations needed to report OOM.
        let process_floor = self
            .current
            .saturating_add(PROCESS_RESERVE)
            .saturating_add(self.page_size - 1);
        let system_limit = self.current.saturating_add(self.system_growth());
        round_down(process_floor.max(system_limit), self.page_size).min(startup_limit)
    }

    fn available_growth(&self, hard_limit: u64) -> u64 {
        self.system_growth()
            .min(self.available_process_commit)
            .min(hard_limit.saturating_sub(self.current))
            .saturating_sub(PROCESS_RESERVE)
    }
}

fn round_down(value: u64, page_size: u64) -> u64 {
    value - value % page_size
}

fn inherited_ceiling() -> io::Result<u64> {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // A null handle queries the current immediate job before we attach our own job.
    if unsafe {
        QueryInformationJobObject(
            ptr::null_mut(),
            JobObjectExtendedLimitInformation,
            ptr::from_mut(&mut info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(last_error("budget-query-existing-job-limits-failed"));
    }
    let flags = info.BasicLimitInformation.LimitFlags;
    let mut limit = u64::MAX;
    if flags & JOB_OBJECT_LIMIT_PROCESS_MEMORY != 0 {
        limit = limit.min(info.ProcessMemoryLimit as u64);
    }
    if flags & JOB_OBJECT_LIMIT_JOB_MEMORY != 0 {
        // The aggregate limit is an upper bound. Windows accounts for other processes in the job.
        limit = limit.min(info.JobMemoryLimit as u64);
    }
    Ok(limit)
}

fn set_job_limit(job: HANDLE, limit: u64) -> io::Result<()> {
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    info.ProcessMemoryLimit = limit as usize;
    // The job handle is live, and the information class matches the structure passed in.
    if unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(last_error("budget-set-process-limit-failed"));
    }
    Ok(())
}

fn check_growth(additional: u64, available: u64) -> io::Result<()> {
    if additional > available {
        return Err(io::Error::new(
            io::ErrorKind::OutOfMemory,
            tr!(
                "budget-insufficient-growth",
                additional = additional,
                available = available
            ),
        ));
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
struct OperationError {
    message: &'static str,
    source: io::Error,
}

impl fmt::Display for OperationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&tr!(self.message))
    }
}

fn last_error(message: &'static str) -> io::Error {
    operation_error(message, io::Error::last_os_error())
}

fn operation_error(message: &'static str, source: io::Error) -> io::Error {
    let kind = match source.raw_os_error().map(|code| code as u32) {
        Some(ERROR_COMMITMENT_LIMIT | ERROR_NOT_ENOUGH_MEMORY | ERROR_OUTOFMEMORY) => {
            io::ErrorKind::OutOfMemory
        }
        _ => source.kind(),
    };
    io::Error::new(kind, OperationError { message, source })
}

#[cfg(test)]
mod tests;
