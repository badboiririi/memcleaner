use crate::model::DANGER_PERCENT;
use serde::{Deserialize, Serialize};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_BINARY, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::core::{PCWSTR, w};

pub(crate) const SETTINGS_KEY: PCWSTR = w!("Software\\MemFree");
const AUTO_CLEAN_VALUE: PCWSTR = w!("AutoClean");
const LANGUAGE_VALUE: PCWSTR = w!("Language");
const LOGIN_RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const LOGIN_RUN_VALUE: PCWSTR = w!("MemFree");

const ENGLISH_CODE: [u16; 3] = [b'e' as u16, b'n' as u16, 0];
const CHINESE_CODE: [u16; 3] = [b'z' as u16, b'h' as u16, 0];
const PRIMARY_LANGUAGE_MASK: u16 = 0x03ff;
const CHINESE_PRIMARY_LANGUAGE: u16 = 0x04;
static CHINESE_UI: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Chinese,
}

impl Language {
    pub fn current() -> Self {
        if CHINESE_UI.load(Ordering::Acquire) { Self::Chinese } else { Self::English }
    }

    pub fn set_current(self) -> bool {
        let chinese = self == Self::Chinese;
        CHINESE_UI.swap(chinese, Ordering::AcqRel) != chinese
    }

    pub fn reload() -> bool {
        let mut code = [0u16; 3];
        let mut bytes = size_of::<[u16; 3]>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER, SETTINGS_KEY, LANGUAGE_VALUE, RRF_RT_REG_SZ,
                null_mut(), code.as_mut_ptr().cast(), &mut bytes,
            )
        };
        match (status, code) {
            (ERROR_SUCCESS, CHINESE_CODE) => Self::Chinese,
            (ERROR_SUCCESS, ENGLISH_CODE) => Self::English,
            _ if (unsafe { GetUserDefaultUILanguage() } & PRIMARY_LANGUAGE_MASK) == CHINESE_PRIMARY_LANGUAGE => Self::Chinese,
            _ => Self::English,
        }.set_current()
    }

    pub fn save(self) -> io::Result<()> {
        let code = self.choose(ENGLISH_CODE, CHINESE_CODE);
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER, SETTINGS_KEY, LANGUAGE_VALUE, REG_SZ,
                code.as_ptr().cast(), size_of::<[u16; 3]>() as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(())
    }

    pub fn choose<T>(self, english: T, chinese: T) -> T {
        match self {
            Self::English => english,
            Self::Chinese => chinese,
        }
    }
}

pub fn tr<T>(english: T, chinese: T) -> T {
    Language::current().choose(english, chinese)
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
pub struct AutoCleanSettings {
    pub enabled: bool,
    pub threshold: u32,
    pub interval_minutes: u32,
}

impl Default for AutoCleanSettings {
    fn default() -> Self {
        Self { enabled: false, threshold: DANGER_PERCENT.into(), interval_minutes: 15 }
    }
}

impl AutoCleanSettings {
    pub fn load() -> Self {
        let mut data = [0u8; 128];
        let mut size = data.len() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER, SETTINGS_KEY, AUTO_CLEAN_VALUE, RRF_RT_REG_BINARY,
                null_mut(), data.as_mut_ptr().cast(), &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return Self::default();
        }
        serde_json::from_slice(&data[..size as usize]).ok()
            .filter(Self::is_valid).unwrap_or_default()
    }

    pub fn save(self) -> io::Result<()> {
        if !self.is_valid() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid auto-clean settings"));
        }
        let data = serde_json::to_vec(&self)?;
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER, SETTINGS_KEY, AUTO_CLEAN_VALUE, REG_BINARY,
                data.as_ptr().cast(), data.len() as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        (1..=100).contains(&self.threshold) && (1..=1440).contains(&self.interval_minutes)
    }

    pub fn interval(self) -> Duration {
        Duration::from_secs(u64::from(self.interval_minutes) * 60)
    }
}

pub fn login_startup_enabled() -> io::Result<bool> {
    let mut size = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, LOGIN_RUN_KEY, LOGIN_RUN_VALUE, RRF_RT_REG_SZ,
            null_mut(), null_mut(), &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

pub fn set_login_startup(enabled: bool) -> io::Result<()> {
    let status = if enabled {
        let exe = std::env::current_exe()?;
        let data: Vec<u16> = std::iter::once(b'"' as u16)
            .chain(exe.as_os_str().encode_wide())
            .chain("\" --tray".encode_utf16())
            .chain(Some(0))
            .collect();
        if data.len() - 1 > 260 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "startup command is too long"));
        }
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER, LOGIN_RUN_KEY, LOGIN_RUN_VALUE, REG_SZ,
                data.as_ptr().cast(), (data.len() * size_of::<u16>()) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, LOGIN_RUN_KEY, LOGIN_RUN_VALUE) }
    };
    match status {
        ERROR_SUCCESS => Ok(()),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND if !enabled => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("MemFree")
}

pub fn system_taskbar_is_dark() -> bool {
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    status != ERROR_SUCCESS || data == 0
}

pub fn normalize_exe_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('/', "\\");
    let lower = trimmed.to_ascii_lowercase();
    if let Some(unc_tail) = lower.strip_prefix(r"\\?\unc\") {
        format!(r"\\{}", unc_tail)
    } else if let Some(stripped) = lower.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        lower
    }
}

pub fn friendly_app_name_from_path(path: &str) -> String {
    friendly_app_name_for_language(path, Language::current())
}

pub fn friendly_app_name_for_language(path: &str, language: Language) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file);
    match stem.to_ascii_lowercase().as_str() {
        "chrome" => "Chrome".to_string(),
        "msedge" => "Edge".to_string(),
        "firefox" => "Firefox".to_string(),
        "cursor" => "Cursor".to_string(),
        "code" => "VS Code".to_string(),
        "wechat" | "weixin" => language.choose("WeChat", "微信").to_string(),
        "vmmem" | "vmmemwsl" => "Docker / WSL".to_string(),
        "notion" => "Notion".to_string(),
        "slack" => "Slack".to_string(),
        "discord" => "Discord".to_string(),
        "feishu" | "lark" => language.choose("Lark", "飞书").to_string(),
        "dingtalk" => language.choose("DingTalk", "钉钉").to_string(),
        "explorer" => "Explorer".to_string(),
        _ => {
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Unknown".to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_normalization() {
        assert_eq!(
            normalize_exe_path(r"\\?\UNC\FileSrv\Share\App.EXE"),
            r"\\filesrv\share\app.exe"
        );
        assert_eq!(
            normalize_exe_path(r"\\?\C:/Program Files/App/App.exe"),
            r"c:\program files\app\app.exe"
        );
    }
}
