use crate::model::SystemCleanOutcome;
use crate::monitor::HandleGuard;
use crate::tray::{SingleInstanceAcquire, SingleInstanceGuard};
use std::ffi::c_void;
use std::mem::{size_of, transmute, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, GetLastError, HANDLE, LUID};
use windows_sys::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, ImpersonateSelf, LUID_AND_ATTRIBUTES,
    LookupPrivilegeValueW, RevertToSelf, SE_PRIVILEGE_ENABLED, SecurityImpersonation,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::SetSystemFileCacheSize;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, OpenProcessToken, OpenThreadToken};
use windows_sys::core::{PCWSTR, w};

pub const SYSTEM_CLEAN_ARG: &str = "--system-clean";

const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
const MEMORY_EMPTY_WORKING_SETS: u32 = 2;

const EXIT_OK: i32 = 0;
const EXIT_MISSING_PRIVILEGE: i32 = 2;
const EXIT_PARTIAL: i32 = 3;
const EXIT_FAILED: i32 = 4;
const EXIT_ALREADY_RUNNING: i32 = 5;

type NtSetSystemInformation = unsafe extern "system" fn(i32, *mut c_void, u32) -> i32;

pub fn clean_system() -> SystemCleanOutcome {
    match run_elevated_system_clean() {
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

    if unsafe { ImpersonateSelf(SecurityImpersonation) } == 0 {
        return EXIT_MISSING_PRIVILEGE;
    }
    let result = clean_with_thread_token();
    if unsafe { RevertToSelf() } == 0 {
        std::process::abort();
    }
    result
}

fn clean_with_thread_token() -> i32 {
    let mut token = null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, 1, &mut token) } == 0 {
        return EXIT_MISSING_PRIVILEGE;
    }
    let token = HandleGuard(token);
    if !enable_privilege(token.0, w!("SeProfileSingleProcessPrivilege")) {
        return EXIT_MISSING_PRIVILEGE;
    }

    let module = unsafe { GetModuleHandleW(w!("ntdll.dll")) };
    if module.is_null() {
        return EXIT_FAILED;
    }
    let Some(address) = (unsafe { GetProcAddress(module, b"NtSetSystemInformation\0".as_ptr()) })
    else {
        return EXIT_FAILED;
    };
    let set_information: NtSetSystemInformation = unsafe { transmute(address) };
    let file_cache_trimmed = enable_privilege(token.0, w!("SeIncreaseQuotaPrivilege"))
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

fn enable_privilege(token: HANDLE, name: PCWSTR) -> bool {
    let mut luid: LUID = unsafe { zeroed() };
    let looked_up = unsafe { LookupPrivilegeValueW(null(), name, &mut luid) };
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
