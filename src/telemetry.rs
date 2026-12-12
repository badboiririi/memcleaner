use crate::config::SETTINGS_KEY;
use crate::service;
use std::io;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_BINARY, RRF_RT_REG_BINARY, RegGetValueW, RegSetKeyValueW};
use windows_sys::core::{PCWSTR, w};

const CONSENT: PCWSTR = w!("InstallStatsConsent");
const INSTALL_ID: PCWSTR = w!("InstallStatsId");
const SENT: PCWSTR = w!("InstallStatsSent");
static ATTEMPTED: AtomicBool = AtomicBool::new(false);

pub fn consent() -> Option<bool> {
    match read::<1>(CONSENT) {
        Ok(Some([1])) => Some(true),
        Ok(None) => None,
        _ => Some(false),
    }
}

pub fn set_consent(allowed: bool) -> io::Result<()> {
    save(CONSENT, &[u8::from(allowed)])
}

pub fn report() {
    if consent() != Some(true) || !matches!(read::<1>(SENT), Ok(None))
        || ATTEMPTED.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let _ = thread::Builder::new().spawn(|| {
        let id = match read::<16>(INSTALL_ID)? {
            Some(id) => id,
            None => {
                let mut id = [0; 16];
                if unsafe { BCryptGenRandom(null_mut(), id.as_mut_ptr(), id.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) } < 0 {
                    return Err(io::Error::other("random install ID"));
                }
                save(INSTALL_ID, &id)?;
                id
            }
        };
        if consent() == Some(true) {
            service::request(w!("/api/install"), Some(service::hex(&id).as_bytes()), 0, &mut io::sink())?;
            save(SENT, &[1])?;
        }
        Ok::<_, io::Error>(())
    });
}

fn read<const N: usize>(value: PCWSTR) -> io::Result<Option<[u8; N]>> {
    let mut data = [0; N];
    let mut size = N as u32;
    match unsafe {
        RegGetValueW(HKEY_CURRENT_USER, SETTINGS_KEY, value, RRF_RT_REG_BINARY,
            null_mut(), data.as_mut_ptr().cast(), &mut size)
    } {
        ERROR_SUCCESS if size == N as u32 => Ok(Some(data)),
        ERROR_SUCCESS => Err(io::ErrorKind::InvalidData.into()),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        status => Err(io::Error::from_raw_os_error(status as i32)),
    }
}

fn save(value: PCWSTR, data: &[u8]) -> io::Result<()> {
    let status = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, SETTINGS_KEY, value, REG_BINARY, data.as_ptr().cast(), data.len() as u32)
    };
    if status == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(status as i32)) }
}
