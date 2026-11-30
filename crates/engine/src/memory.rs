use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, OpenProcess,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
    PROCESS_VM_READ, ProcessPowerThrottling, SetPriorityClass, SetProcessInformation,
};

use crate::error::{EngineError, EngineResult};

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Measures working set (bytes) of `root_pid` plus all descendant child processes (e.g. WebView2).
pub fn process_tree_working_set_bytes(root_pid: u32) -> EngineResult<u64> {
    let entries = process_tree_breakdown(root_pid)?;
    Ok(entries.into_iter().map(|(_, _, ws)| ws).sum())
}

/// Returns `(pid, exe_name, working_set_bytes)` for `root_pid` and all descendant processes.
pub fn process_tree_breakdown(root_pid: u32) -> EngineResult<Vec<(u32, String, u64)>> {
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(|e| {
        EngineError::Io {
            context: "taking Win32 process snapshot".to_string(),
            source: std::io::Error::from_raw_os_error(e.code().0),
        }
    })?;
    let _guard = HandleGuard(snap);

    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut exe_names: HashMap<u32, String> = HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            exe_names.insert(
                entry.th32ProcessID,
                String::from_utf16_lossy(&entry.szExeFile[..end]),
            );
            children
                .entry(entry.th32ParentProcessID)
                .or_default()
                .push(entry.th32ProcessID);
            if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                break;
            }
        }
    }

    let mut pids = HashSet::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if pids.insert(pid)
            && let Some(kids) = children.get(&pid)
        {
            stack.extend(kids.iter().copied());
        }
    }

    let mut out = Vec::with_capacity(pids.len());
    for pid in pids {
        if let Ok(proc_handle) = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                false,
                pid,
            )
        } {
            let _pg = HandleGuard(proc_handle);
            let mut counters = PROCESS_MEMORY_COUNTERS {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                ..Default::default()
            };
            if unsafe {
                GetProcessMemoryInfo(
                    proc_handle,
                    &mut counters,
                    std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                )
            }
            .is_ok()
            {
                let name = exe_names
                    .remove(&pid)
                    .unwrap_or_else(|| "unknown".to_string());
                out.push((pid, name, counters.WorkingSetSize as u64));
            }
        }
    }

    Ok(out)
}

/// Enables EcoQoS power throttling and below-normal priority for background worker processes.
pub fn apply_eco_qos_to_current_process() -> EngineResult<()> {
    unsafe {
        let current = GetCurrentProcess();
        SetPriorityClass(current, BELOW_NORMAL_PRIORITY_CLASS).map_err(|e| EngineError::Io {
            context: "setting below-normal priority class".to_string(),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;

        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        };
        SetProcessInformation(
            current,
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .map_err(|e| EngineError::Io {
            context: "enabling Windows EcoQoS power throttling".to_string(),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;
    }
    Ok(())
}

/// Creates a Windows Job Object enforcing a hard per-process memory cap and kill-on-close.
pub struct WorkerJob {
    handle: HANDLE,
}

unsafe impl Send for WorkerJob {}
unsafe impl Sync for WorkerJob {}

impl WorkerJob {
    pub fn new(max_process_bytes: usize) -> EngineResult<Self> {
        let handle = unsafe { CreateJobObjectW(None, None) }.map_err(|e| EngineError::Io {
            context: "creating Windows Job Object".to_string(),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;

        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.ProcessMemoryLimit = max_process_bytes;

        unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        }
        .map_err(|e| EngineError::Io {
            context: "configuring Windows Job Object memory cap".to_string(),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;

        Ok(Self { handle })
    }

    pub fn assign_pid(&self, pid: u32) -> EngineResult<()> {
        let proc_h = unsafe {
            OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
        }
        .map_err(|e| EngineError::Io {
            context: format!("opening worker pid {pid} for job assignment"),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })?;
        let _pg = HandleGuard(proc_h);
        unsafe { AssignProcessToJobObject(self.handle, proc_h) }.map_err(|e| EngineError::Io {
            context: format!("assigning pid {pid} to Job Object"),
            source: std::io::Error::from_raw_os_error(e.code().0),
        })
    }
}

impl Drop for WorkerJob {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}
