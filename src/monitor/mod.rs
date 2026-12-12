use crate::config::{friendly_app_name_from_path, normalize_exe_path};
use crate::model::{ProcessInstanceKey, ProcessSnapshot, SystemMemorySnapshot};
use std::collections::HashMap;
use std::mem::{size_of, zeroed};
use std::sync::Arc;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::ProcessStatus::{
    K32EnumProcesses, K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetProcessTimes, IsProcessCritical, OpenProcess, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

struct CachedMeta {
    name: Arc<str>,
    can_end: bool,
    seen: bool,
}

pub struct WindowsMonitor {
    self_pid: u32,
    protected_pid: u32,
    session: Option<u32>,
    windows_directory: Option<String>,
    meta_cache: HashMap<ProcessInstanceKey, CachedMeta>,
}

impl WindowsMonitor {
    pub fn new(protected_pid: u32) -> Self {
        let self_pid = unsafe { GetCurrentProcessId() };
        Self {
            self_pid,
            protected_pid,
            session: session_id(self_pid).filter(|session| *session != 0),
            windows_directory: windows_directory(),
            meta_cache: HashMap::new(),
        }
    }

    fn is_protected_pid(&self, pid: u32, extra_protected_pid: u32) -> bool {
        pid == self.self_pid
            || (self.protected_pid != 0 && pid == self.protected_pid)
            || (extra_protected_pid != 0 && pid == extra_protected_pid)
    }

    fn query_process(&mut self, pid: u32) -> Option<ProcessSnapshot> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let _guard = HandleGuard(handle);
        let key = ProcessInstanceKey {
            pid,
            creation_time_100ns: query_process_creation(handle)?,
        };
        let (working_set_bytes, _, _, uses_shared_ws_fallback) = query_process_memory(handle)?;

        if !self.meta_cache.contains_key(&key) {
            let raw_path = query_full_image_path(handle);
            let name = raw_path
                .as_deref()
                .map(friendly_app_name_from_path)
                .unwrap_or_else(|| format!("PID {pid}"));
            let can_end = self.can_end_cached(handle, key.pid, raw_path.as_deref());
            self.meta_cache.insert(key, CachedMeta { name: name.into(), can_end, seen: false });
        }

        let meta = self.meta_cache.get_mut(&key)?;
        meta.seen = true;
        Some(ProcessSnapshot {
            key,
            name: meta.name.clone(),
            working_set_bytes,
            uses_shared_ws_fallback,
            can_end: meta.can_end,
        })
    }

    fn can_end_cached(&self, query_handle: HANDLE, pid: u32, raw_path: Option<&str>) -> bool {
        if self.is_protected_pid(pid, 0) || self.session.is_none() || session_id(pid) != self.session {
            return false;
        }
        let (Some(directory), Some(path)) = (self.windows_directory.as_deref(), raw_path) else {
            return false;
        };
        if normalize_exe_path(path).starts_with(directory) {
            return false;
        }
        let mut critical = 0;
        if unsafe { IsProcessCritical(query_handle, &mut critical) } == 0 || critical != 0 {
            return false;
        }
        let terminate = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if terminate.is_null() {
            return false;
        }
        let _guard = HandleGuard(terminate);
        true
    }

    fn open_end_target(
        &self,
        key: ProcessInstanceKey,
        extra_protected_pid: u32,
    ) -> Result<(HandleGuard, String), (&'static str, &'static str)> {
        if self.is_protected_pid(key.pid, extra_protected_pid)
            || self.session.is_none()
            || session_id(key.pid) != self.session
        {
            return Err(("This process cannot be ended", "此进程无法结束"));
        }
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                0,
                key.pid,
            )
        };
        if handle.is_null() {
            return Err(("Process exited or access denied", "进程已退出或权限不足"));
        }
        let target = HandleGuard(handle);
        if query_process_creation(target.0) != Some(key.creation_time_100ns) {
            return Err(("Process exited or restarted", "进程已经退出或重启"));
        }
        let Some(directory) = self.windows_directory.as_deref() else {
            return Err(("Cannot verify system process protection", "无法确认系统保护范围"));
        };
        let Some(raw_path) = query_full_image_path(target.0) else {
            return Err(("Cannot identify the target process", "无法识别目标进程"));
        };
        let path = normalize_exe_path(&raw_path);
        let mut critical = 0;
        if path.starts_with(directory)
            || unsafe { IsProcessCritical(target.0, &mut critical) } == 0
            || critical != 0
        {
            return Err(("This process is protected", "此进程受系统保护"));
        }
        Ok((target, raw_path))
    }

    pub fn end_process(
        &self,
        key: ProcessInstanceKey,
        extra_protected_pid: u32,
    ) -> Result<String, (&'static str, &'static str)> {
        let (target, raw_path) = self.open_end_target(key, extra_protected_pid)?;
        if unsafe { WaitForSingleObject(target.0, 0) } == WAIT_OBJECT_0 {
            return Err(("Process already exited", "进程已经退出"));
        }
        if unsafe { TerminateProcess(target.0, 1) } == 0 {
            return Err(("Could not end the process", "无法结束进程"));
        }
        if unsafe { WaitForSingleObject(target.0, 500) } != WAIT_OBJECT_0 {
            return Err(("Waiting for the process to exit", "已请求结束，仍在等待进程退出"));
        }
        Ok(raw_path)
    }
}

impl WindowsMonitor {
    pub fn clear_process_cache(&mut self) {
        self.meta_cache.clear();
    }

    pub fn sample_processes(&mut self) -> Result<Vec<ProcessSnapshot>, String> {
        let pids = enumerate_pids()?;
        let mut results = Vec::with_capacity(pids.len());

        for pid in pids {
            if let Some(snapshot) = self.query_process(pid) {
                results.push(snapshot);
            }
        }

        self.meta_cache.retain(|_, meta| std::mem::take(&mut meta.seen));
        results.sort_unstable_by_key(|process| {
            (std::cmp::Reverse(process.working_set_bytes), process.key)
        });
        Ok(results)
    }
}

fn session_id(pid: u32) -> Option<u32> {
    let mut session = 0;
    (unsafe { ProcessIdToSessionId(pid, &mut session) } != 0).then_some(session)
}

fn windows_directory() -> Option<String> {
    let mut buffer = [0u16; 260];
    let len = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    let path = normalize_exe_path(&String::from_utf16(&buffer[..len]).ok()?);
    Some(format!("{}\\", path.trim_end_matches('\\')))
}

pub fn sample_system() -> Option<SystemMemorySnapshot> {
    let mut info: PERFORMANCE_INFORMATION = unsafe { zeroed() };
    info.cb = size_of::<PERFORMANCE_INFORMATION>() as u32;
    let ok = unsafe { K32GetPerformanceInfo(&mut info, info.cb) };
    if ok == 0 {
        return None;
    }
    let page = info.PageSize as u64;
    Some(SystemMemorySnapshot {
        physical_total_bytes: (info.PhysicalTotal as u64).saturating_mul(page),
        physical_available_bytes: (info.PhysicalAvailable as u64).saturating_mul(page),
    })
}

fn query_process_creation(handle: HANDLE) -> Option<u64> {
    let mut creation: FILETIME = unsafe { zeroed() };
    let mut exit: FILETIME = unsafe { zeroed() };
    let mut kernel: FILETIME = unsafe { zeroed() };
    let mut user: FILETIME = unsafe { zeroed() };
    let ok = unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) };
    (ok != 0).then(|| filetime_to_u64(creation))
}

pub fn query_process_memory(handle: HANDLE) -> Option<(u64, u64, u64, bool)> {
    let mut ex2: PROCESS_MEMORY_COUNTERS_EX2 = unsafe { zeroed() };
    ex2.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    let ok_ex2 = unsafe {
        K32GetProcessMemoryInfo(
            handle,
            (&mut ex2 as *mut PROCESS_MEMORY_COUNTERS_EX2).cast::<PROCESS_MEMORY_COUNTERS>(),
            ex2.cb,
        )
    };
    if ok_ex2 != 0 {
        return Some((
            ex2.PrivateWorkingSetSize as u64,
            ex2.WorkingSetSize as u64,
            ex2.PrivateUsage as u64,
            false,
        ));
    }

    let mut ex: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    ex.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok_ex = unsafe {
        K32GetProcessMemoryInfo(
            handle,
            (&mut ex as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            ex.cb,
        )
    };
    if ok_ex != 0 {
        return Some((
            ex.WorkingSetSize as u64,
            ex.WorkingSetSize as u64,
            ex.PrivateUsage as u64,
            true,
        ));
    }
    None
}

fn query_full_image_path(handle: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len)
    };
    if ok == 0 || len == 0 {
        return None;
    }
    String::from_utf16(&buffer[..len as usize]).ok()
}

fn enumerate_pids() -> Result<Vec<u32>, String> {
    let mut capacity = 1024usize;
    loop {
        let mut pids = vec![0u32; capacity];
        let mut bytes_returned: u32 = 0;
        let bytes_cap = (capacity * size_of::<u32>()) as u32;
        let ok = unsafe { K32EnumProcesses(pids.as_mut_ptr(), bytes_cap, &mut bytes_returned) };
        if ok == 0 {
            return Err("K32EnumProcesses failed".to_string());
        }
        let count = (bytes_returned as usize) / size_of::<u32>();
        if count < capacity || capacity >= 65_536 {
            pids.truncate(count);
            return Ok(pids);
        }
        capacity *= 2;
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub struct HandleGuard(pub HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}
