use crate::model::SystemCleanOutcome;
use crate::monitor::HandleGuard;
use crate::tray::{SingleInstanceAcquire, SingleInstanceGuard};
use std::ffi::c_void;
use std::mem::{size_of, transmute, zeroed};
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, GetLastError, HANDLE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TokenElevation,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::SetSystemFileCacheSize;
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentProcess, OpenProcessToken};

pub const SYSTEM_CLEAN_ARG: &str = "--system-clean";

const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
const MEMORY_EMPTY_WORKING_SETS: u32 = 2;

const EXIT_OK: i32 = 0;
const EXIT_MISSING_PRIVILEGE: i32 = 2;
const EXIT_PARTIAL: i32 = 3;
const EXIT_FAILED: i32 = 4;
const EXIT_ALREADY_RUNNING: i32 = 5;

type NtSetSystemInformation = unsafe extern "system" fn(i32, *mut c_void, u32) -> i32;

pub fn launch_system_clean() -> SystemCleanOutcome {
    let Ok(exe) = std::env::current_exe() else {
        return SystemCleanOutcome::LaunchFailed;
    };
    let Ok(mut child) = Command::new(exe)
        .arg(SYSTEM_CLEAN_ARG)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    else {
        return SystemCleanOutcome::LaunchFailed;
    };
    child.wait().ok().and_then(|status| status.code())
        .map_or(SystemCleanOutcome::Failed, clean_outcome)
}

fn clean_outcome(exit_code: i32) -> SystemCleanOutcome {
    match exit_code {
        EXIT_OK => SystemCleanOutcome::Completed,
        EXIT_MISSING_PRIVILEGE => SystemCleanOutcome::MissingPrivilege,
        EXIT_PARTIAL => SystemCleanOutcome::Partial,
        EXIT_ALREADY_RUNNING => SystemCleanOutcome::StillRunning,
        _ => SystemCleanOutcome::Failed,
    }
}

pub fn is_elevated() -> bool {
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let token = HandleGuard(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    let queried = unsafe {
        GetTokenInformation(
            token.0, TokenElevation, (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32, &mut size,
        )
    };
    queried != 0 && elevation.TokenIsElevated != 0
}

pub fn run_elevated_system_clean() -> i32 {
    let _guard = match SingleInstanceGuard::acquire("Global\\MemFreeSystemClean") {
        Ok(SingleInstanceAcquire::Acquired(guard)) => guard,
        Ok(SingleInstanceAcquire::AlreadyRunning) => return EXIT_ALREADY_RUNNING,
        Err(_) => return EXIT_FAILED,
    };

    if !enable_privilege("SeProfileSingleProcessPrivilege") {
        return EXIT_MISSING_PRIVILEGE;
    }

    let ntdll = to_wide_null("ntdll.dll");
    let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
    if module.is_null() {
        return EXIT_FAILED;
    }
    let Some(address) = (unsafe { GetProcAddress(module, b"NtSetSystemInformation\0".as_ptr()) })
    else {
        return EXIT_FAILED;
    };
    let set_information: NtSetSystemInformation = unsafe { transmute(address) };
    let file_cache_trimmed = enable_privilege("SeIncreaseQuotaPrivilege")
        && unsafe { SetSystemFileCacheSize(usize::MAX, usize::MAX, 0) != 0 };

    let mut command = MEMORY_EMPTY_WORKING_SETS;
    let working_sets_trimmed = unsafe {
        set_information(
            SYSTEM_MEMORY_LIST_INFORMATION,
            (&mut command as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    } >= 0;

    match (file_cache_trimmed, working_sets_trimmed) {
        (true, true) => EXIT_OK,
        (false, false) => EXIT_FAILED,
        _ => EXIT_PARTIAL,
    }
}

fn enable_privilege(name: &str) -> bool {
    let mut token: HANDLE = null_mut();
    let opened = unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    };
    if opened == 0 || token.is_null() {
        return false;
    }
    let _guard = HandleGuard(token);

    let wide = to_wide_null(name);
    let mut luid: LUID = unsafe { zeroed() };
    let looked_up = unsafe { LookupPrivilegeValueW(null(), wide.as_ptr(), &mut luid) };
    if looked_up == 0 {
        return false;
    }

    let tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };

    let adjusted = unsafe {
        AdjustTokenPrivileges(
            token,
            0,
            &tp,
            size_of::<TOKEN_PRIVILEGES>() as u32,
            null_mut(),
            null_mut(),
        )
    };
    if adjusted == 0 {
        return false;
    }
    unsafe { GetLastError() == ERROR_SUCCESS }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
