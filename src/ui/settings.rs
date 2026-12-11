use super::popover::font_metrics;
use super::{scale, window_dpi};
use crate::config::{AutoCleanSettings, Language, login_startup_enabled, set_login_startup, tr};
use crate::telemetry;
use std::io;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED, CheckDlgButton, EM_SETRECT, IsDlgButtonChecked};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL,
    CB_SETCURSEL, DS_CENTER, DS_MODALFRAME, DS_SETFONT, DialogBoxIndirectParamW, ES_AUTOHSCROLL,
    ES_MULTILINE, ES_NUMBER, EndDialog, GetClientRect,
    GetDlgItem, GetDlgItemTextW, IDCANCEL, IDOK, MB_ICONERROR, MB_ICONWARNING, MessageBoxW,
    PostMessageW, SendMessageW, SetDlgItemInt, WM_APP, WM_COMMAND, WM_DPICHANGED, WM_GETFONT,
    WM_INITDIALOG, WS_BORDER, WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows_sys::core::w;

const ENABLED: i32 = 100;
const THRESHOLD: i32 = 101;
const INTERVAL: i32 = 102;
const LOGIN_STARTUP: i32 = 103;
const LANGUAGE: i32 = 104;
const INSTALL_STATS: i32 = 105;
const BUTTON_CLASS: u16 = 0x80;
const EDIT_CLASS: u16 = 0x81;
const STATIC_CLASS: u16 = 0x82;
const COMBOBOX_CLASS: u16 = 0x85;
const ALIGN_NUMBER_FIELDS: u32 = WM_APP + 1;

pub(super) fn show_settings(owner: HWND) -> io::Result<bool> {
    let startup_enabled = login_startup_enabled()?;
    let template = settings_template();
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(null()), template.as_ptr().cast(), owner, Some(dialog_proc),
            isize::from(startup_enabled),
        )
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(result == IDOK as isize)
}

fn settings_template() -> Vec<u32> {
    let edit_style = WS_TABSTOP | WS_BORDER | (ES_NUMBER | ES_MULTILINE | ES_AUTOHSCROLL) as u32;
    let checkbox_style = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
    let controls = [
        ([10, 11, 90, 12], STATIC_CLASS, -1, 0, tr("Language", "语言")),
        ([108, 8, 68, 54], COMBOBOX_CLASS, LANGUAGE, WS_TABSTOP | CBS_DROPDOWNLIST as u32, ""),
        ([10, 34, 166, 14], BUTTON_CLASS, LOGIN_STARTUP, checkbox_style, tr("Start at sign-in (stay in tray)", "开机自动启动（登录后驻留托盘）")),
        ([10, 58, 166, 14], BUTTON_CLASS, ENABLED, checkbox_style, tr("Enable auto cleanup", "启用自动清理")),
        ([10, 83, 90, 12], STATIC_CLASS, -1, 0, tr("Memory threshold (%)", "内存阈值（%）")),
        ([108, 80, 68, 13], EDIT_CLASS, THRESHOLD, edit_style, ""),
        ([10, 105, 90, 12], STATIC_CLASS, -1, 0, tr("Check interval (min)", "检查间隔（分钟）")),
        ([108, 102, 68, 13], EDIT_CLASS, INTERVAL, edit_style, ""),
        ([10, 126, 166, 14], BUTTON_CLASS, INSTALL_STATS, checkbox_style, tr("Share install statistics", "允许统计启动实例")),
        ([66, 152, 52, 16], BUTTON_CLASS, IDOK, WS_TABSTOP | BS_DEFPUSHBUTTON as u32, tr("Save", "保存")),
        ([124, 152, 52, 16], BUTTON_CLASS, IDCANCEL, WS_TABSTOP, tr("Cancel", "取消")),
    ];
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_CENTER | DS_MODALFRAME | DS_SETFONT) as u32;
    let mut words = vec![style as u16, (style >> 16) as u16, 0, 0, controls.len() as u16,
        0, 0, 186, 178, 0, 0];
    words.extend(tr("Settings", "设置").encode_utf16().chain(Some(0)));
    words.push(9);
    words.extend("Segoe UI".encode_utf16().chain(Some(0)));

    for ([x, y, width, height], class, id, style, label) in controls {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        let style = style | WS_CHILD | WS_VISIBLE;
        words.extend([style as u16, (style >> 16) as u16, 0, 0, x, y, width, height, id as u16, 0xffff, class]);
        words.extend(label.encode_utf16().chain(Some(0)));
        words.push(0);
    }
    if words.len() % 2 != 0 {
        words.push(0);
    }
    words.chunks_exact(2).map(|pair| u32::from(pair[0]) | (u32::from(pair[1]) << 16)).collect()
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            let settings = AutoCleanSettings::load();
            let checked = if settings.enabled { BST_CHECKED } else { BST_UNCHECKED };
            unsafe {
                let combo = GetDlgItem(hwnd, LANGUAGE);
                SendMessageW(combo, CB_ADDSTRING, 0, w!("English") as LPARAM);
                SendMessageW(combo, CB_ADDSTRING, 0, w!("简体中文") as LPARAM);
                SendMessageW(combo, CB_SETCURSEL, tr(0, 1), 0);
                CheckDlgButton(hwnd, LOGIN_STARTUP, if lparam != 0 { BST_CHECKED } else { BST_UNCHECKED });
                CheckDlgButton(hwnd, ENABLED, checked);
                CheckDlgButton(hwnd, INSTALL_STATS, if telemetry::consent() == Some(true) { BST_CHECKED } else { BST_UNCHECKED });
                SetDlgItemInt(hwnd, THRESHOLD, settings.threshold, 0);
                SetDlgItemInt(hwnd, INTERVAL, settings.interval_minutes, 0);
            }
            enable_auto_clean_inputs(hwnd, settings.enabled);
            align_number_fields(hwnd);
        }
        WM_DPICHANGED => {
            unsafe { PostMessageW(hwnd, ALIGN_NUMBER_FIELDS, 0, 0) };
            return 0;
        }
        ALIGN_NUMBER_FIELDS => align_number_fields(hwnd),
        WM_COMMAND => match (wparam & 0xffff) as i32 {
            ENABLED if (wparam >> 16) as u32 == BN_CLICKED => {
                enable_auto_clean_inputs(hwnd, unsafe { IsDlgButtonChecked(hwnd, ENABLED) } == BST_CHECKED);
            }
            IDOK => save_settings(hwnd),
            IDCANCEL => { unsafe { EndDialog(hwnd, IDCANCEL as isize) }; }
            _ => return 0,
        },
        _ => return 0,
    }
    1
}

fn align_number_fields(hwnd: HWND) {
    let horizontal_padding = scale(6, window_dpi(hwnd));
    for id in [THRESHOLD, INTERVAL] {
        let field = unsafe { GetDlgItem(hwnd, id) };
        let mut rect = RECT::default();
        if unsafe { GetClientRect(field, &mut rect) } == 0 {
            continue;
        }
        let font = unsafe { SendMessageW(field, WM_GETFONT, 0, 0) } as HFONT;
        let Some(metrics) = font_metrics(field, font) else { continue };
        let vertical_padding = ((rect.bottom - rect.top - metrics.tmHeight) / 2).max(0);
        rect.top += vertical_padding;
        rect.bottom -= vertical_padding;
        rect.left += horizontal_padding;
        rect.right -= horizontal_padding;
        unsafe { SendMessageW(field, EM_SETRECT, 0, &raw const rect as LPARAM) };
    }
}

fn enable_auto_clean_inputs(hwnd: HWND, enabled: bool) {
    unsafe {
        EnableWindow(GetDlgItem(hwnd, THRESHOLD), enabled.into());
        EnableWindow(GetDlgItem(hwnd, INTERVAL), enabled.into());
    }
}

fn save_settings(hwnd: HWND) {
    let title = tr(w!("Settings"), w!("设置"));
    let previous_settings = AutoCleanSettings::load();
    let enabled = unsafe { IsDlgButtonChecked(hwnd, ENABLED) } == BST_CHECKED;
    let settings = if enabled {
        AutoCleanSettings {
            enabled,
            threshold: read_number(hwnd, THRESHOLD),
            interval_minutes: read_number(hwnd, INTERVAL),
        }
    } else {
        AutoCleanSettings { enabled, ..previous_settings }
    };
    if !settings.is_valid() {
        unsafe {
            MessageBoxW(
                hwnd, tr(w!("Enter a threshold of 1–100% and an interval of 1–1440 minutes."),
                    w!("阈值请输入 1–100，间隔请输入 1–1440 分钟。")),
                title, MB_ICONWARNING,
            )
        };
        return;
    }
    let startup_enabled = unsafe { IsDlgButtonChecked(hwnd, LOGIN_STARTUP) } == BST_CHECKED;
    let Ok(previous_startup) = login_startup_enabled() else {
        unsafe {
            MessageBoxW(hwnd, tr(w!("Could not read the sign-in setting."), w!("无法读取开机自动启动设置，请重试。")), title, MB_ICONERROR)
        };
        return;
    };
    if (startup_enabled || previous_startup) && set_login_startup(startup_enabled).is_err() {
        unsafe {
            MessageBoxW(hwnd, tr(w!("Could not save the sign-in setting."), w!("无法保存开机自动启动设置，请重试。")), title, MB_ICONERROR)
        };
        return;
    }
    if settings != previous_settings && settings.save().is_err() {
        let message = if startup_enabled != previous_startup {
            tr(w!("Sign-in setting saved. Could not save auto cleanup settings."),
                w!("开机自动启动已保存，自动清理设置保存失败。"))
        } else {
            tr(w!("Could not save auto cleanup settings."), w!("无法保存自动清理设置，请重试。"))
        };
        unsafe { MessageBoxW(hwnd, message, title, MB_ICONERROR) };
        return;
    }
    let language = match unsafe { SendMessageW(GetDlgItem(hwnd, LANGUAGE), CB_GETCURSEL, 0, 0) } {
        0 => Language::English,
        1 => Language::Chinese,
        _ => Language::current(),
    };
    if language != Language::current() && language.save().is_err() {
        unsafe {
            MessageBoxW(hwnd, tr(w!("Could not save the language setting."), w!("无法保存语言设置。")), title, MB_ICONERROR)
        };
        return;
    }
    let allowed = unsafe { IsDlgButtonChecked(hwnd, INSTALL_STATS) } == BST_CHECKED;
    if telemetry::consent() != Some(allowed) && telemetry::set_consent(allowed).is_err() {
        unsafe {
            MessageBoxW(hwnd, tr(w!("Could not save your privacy choice."), w!("无法保存隐私选择。")), title, MB_ICONERROR)
        };
        return;
    }
    unsafe { EndDialog(hwnd, IDOK as isize) };
}

fn read_number(hwnd: HWND, id: i32) -> u32 {
    let mut text = [0; 32];
    let len = unsafe { GetDlgItemTextW(hwnd, id, text.as_mut_ptr(), text.len() as i32) } as usize;
    if len >= text.len() - 1 {
        return 0;
    }
    String::from_utf16_lossy(&text[..len]).trim().parse().unwrap_or(0)
}
