use super::dialog::{self, Class, Control, STATIC_CLASS};
use super::popover::{LANGUAGE_CHANGED, font_metrics, to_wide};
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
    BN_CLICKED, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, CBN_CLOSEUP, CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING,
    CB_GETCURSEL, CB_SETCURSEL, DialogBoxIndirectParamW, ES_AUTOHSCROLL, ES_MULTILINE, ES_NUMBER,
    EndDialog, GWLP_USERDATA, GetClientRect, GetDlgItem, GetDlgItemTextW, GetWindowLongPtrW,
    IDCANCEL, IDOK, MB_ICONERROR, MB_ICONWARNING, MessageBoxW, PostMessageW, SendMessageW,
    SetDlgItemInt, SetDlgItemTextW, SetWindowLongPtrW, SetWindowTextW, WM_APP, WM_CLOSE, WM_COMMAND,
    WM_DPICHANGED, WM_GETFONT, WM_INITDIALOG, WS_BORDER, WS_TABSTOP,
};
use windows_sys::core::w;

const ENABLED: i32 = 100;
const THRESHOLD: i32 = 101;
const INTERVAL: i32 = 102;
const LOGIN_STARTUP: i32 = 103;
const LANGUAGE: i32 = 104;
const INSTALL_STATS: i32 = 105;
const LANGUAGE_LABEL: i32 = 106;
const THRESHOLD_LABEL: i32 = 107;
const INTERVAL_LABEL: i32 = 108;
const BUTTON_CLASS: Class = Class::Ordinal(0x80);
const EDIT_CLASS: Class = Class::Ordinal(0x81);
const COMBOBOX_CLASS: Class = Class::Ordinal(0x85);
const ALIGN_NUMBER_FIELDS: u32 = WM_APP + 1;

struct SettingsDialog {
    owner: HWND,
    language: Language,
    startup_enabled: bool,
}

pub(super) fn show_settings(owner: HWND) -> io::Result<bool> {
    let state = SettingsDialog {
        owner,
        language: Language::current(),
        startup_enabled: login_startup_enabled()?,
    };
    let template = dialog::template(tr("Settings", "设置"), [186, 178], &settings_controls());
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(null()), template.as_ptr().cast(), owner, Some(dialog_proc),
            &raw const state as LPARAM,
        )
    };
    let error = (result == -1).then(io::Error::last_os_error);
    let saved = result == IDOK as isize;
    let language_changed = if saved { Language::reload() } else { state.language.set_current() };
    if language_changed {
        unsafe { SendMessageW(owner, LANGUAGE_CHANGED, 0, 0) };
    }
    error.map_or(Ok(saved), Err)
}

fn settings_controls() -> [Control<'static>; 11] {
    let edit_style = WS_TABSTOP | WS_BORDER | (ES_NUMBER | ES_MULTILINE | ES_AUTOHSCROLL) as u32;
    let checkbox_style = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
    [
        ([10, 11, 90, 12], STATIC_CLASS, LANGUAGE_LABEL, 0, tr("Language", "语言")),
        ([108, 8, 68, 54], COMBOBOX_CLASS, LANGUAGE, WS_TABSTOP | CBS_DROPDOWNLIST as u32, ""),
        ([10, 34, 166, 14], BUTTON_CLASS, LOGIN_STARTUP, checkbox_style, tr("Start at sign-in (stay in tray)", "开机自动启动（登录后驻留托盘）")),
        ([10, 58, 166, 14], BUTTON_CLASS, ENABLED, checkbox_style, tr("Enable auto cleanup", "启用自动清理")),
        ([10, 83, 90, 12], STATIC_CLASS, THRESHOLD_LABEL, 0, tr("Memory threshold (%)", "内存阈值（%）")),
        ([108, 80, 68, 13], EDIT_CLASS, THRESHOLD, edit_style, ""),
        ([10, 105, 90, 12], STATIC_CLASS, INTERVAL_LABEL, 0, tr("Check interval (min)", "检查间隔（分钟）")),
        ([108, 102, 68, 13], EDIT_CLASS, INTERVAL, edit_style, ""),
        ([10, 126, 166, 14], BUTTON_CLASS, INSTALL_STATS, checkbox_style, tr("Share usage statistics", "参与使用统计")),
        ([66, 152, 52, 16], BUTTON_CLASS, IDOK, WS_TABSTOP | BS_DEFPUSHBUTTON as u32, tr("Save", "保存")),
        ([124, 152, 52, 16], BUTTON_CLASS, IDCANCEL, WS_TABSTOP, tr("Cancel", "取消")),
    ]
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match message {
        WM_INITDIALOG => {
            let state = unsafe { &*(lparam as *const SettingsDialog) };
            let settings = AutoCleanSettings::load();
            let checked = if settings.enabled { BST_CHECKED } else { BST_UNCHECKED };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam);
                let combo = GetDlgItem(hwnd, LANGUAGE);
                SendMessageW(combo, CB_ADDSTRING, 0, w!("English") as LPARAM);
                SendMessageW(combo, CB_ADDSTRING, 0, w!("简体中文") as LPARAM);
                SendMessageW(combo, CB_SETCURSEL, tr(0, 1), 0);
                CheckDlgButton(hwnd, LOGIN_STARTUP, if state.startup_enabled { BST_CHECKED } else { BST_UNCHECKED });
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
        WM_CLOSE => { unsafe { EndDialog(hwnd, IDCANCEL as isize) }; }
        WM_COMMAND => {
            let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SettingsDialog;
            let Some(state) = (unsafe { state.as_ref() }) else { return 0 };
            match (wparam & 0xffff) as i32 {
                ENABLED if (wparam >> 16) as u32 == BN_CLICKED => {
                    enable_auto_clean_inputs(hwnd, unsafe { IsDlgButtonChecked(hwnd, ENABLED) } == BST_CHECKED);
                }
                LANGUAGE if matches!((wparam >> 16) as u32, CBN_SELCHANGE | CBN_CLOSEUP) => {
                    if selected_language(hwnd).is_some_and(Language::set_current) {
                        relabel(hwnd);
                        unsafe { SendMessageW(state.owner, LANGUAGE_CHANGED, 0, 0) };
                    }
                }
                IDOK => save_settings(hwnd, state.language),
                IDCANCEL => { unsafe { EndDialog(hwnd, IDCANCEL as isize) }; }
                _ => return 0,
            }
        }
        _ => return 0,
    }
    1
}

fn selected_language(hwnd: HWND) -> Option<Language> {
    match unsafe { SendMessageW(GetDlgItem(hwnd, LANGUAGE), CB_GETCURSEL, 0, 0) } {
        0 => Some(Language::English),
        1 => Some(Language::Chinese),
        _ => None,
    }
}

fn relabel(hwnd: HWND) {
    unsafe { SetWindowTextW(hwnd, tr(w!("Settings"), w!("设置"))) };
    for (_, _, id, _, label) in settings_controls() {
        if !label.is_empty() {
            unsafe { SetDlgItemTextW(hwnd, id, to_wide(label).as_ptr()) };
        }
    }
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

fn save_settings(hwnd: HWND, original_language: Language) {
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
    let allowed = unsafe { IsDlgButtonChecked(hwnd, INSTALL_STATS) } == BST_CHECKED;
    if telemetry::consent() != Some(allowed) && telemetry::set_consent(allowed).is_err() {
        unsafe {
            MessageBoxW(hwnd, tr(w!("Could not save your privacy choice."), w!("无法保存隐私选择。")), title, MB_ICONERROR)
        };
        return;
    }
    if selected_language(hwnd).is_some_and(|language| language != original_language && language.save().is_err()) {
        unsafe {
            MessageBoxW(hwnd, tr(w!("Could not save the language setting."), w!("无法保存语言设置。")), title, MB_ICONERROR)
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
