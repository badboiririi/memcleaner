use super::dialog::{self, Class, STATIC_CLASS};
use super::popover::to_wide;
use super::{scale, tr, window_dpi};
use std::mem::size_of;
use std::ptr::null;
use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_HOTLIGHT, COLOR_WINDOW, CreateFontIndirectW, DeleteObject, GetObjectW, GetSysColor,
    GetSysColorBrush, HDC, HFONT, LOGFONTW, SetBkColor, SetTextColor,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{LWS_TRANSPARENT, NM_CLICK, NM_RETURN, NMHDR, NMLINK};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DialogBoxIndirectParamW, EndDialog, GWLP_USERDATA, GetDlgItem, GetWindowLongPtrW, IDCANCEL,
    MB_ICONERROR, MessageBoxW, PostMessageW, SW_SHOWNORMAL, SendMessageW, SetWindowLongPtrW,
    WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORDLG, WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_GETFONT,
    WM_INITDIALOG, WM_NCDESTROY, WM_NOTIFY, WM_SETFONT, WS_TABSTOP,
};
use windows_sys::core::w;

const VERSION_LABEL: i32 = 100;
const LINKS: i32 = 101;
const REFRESH_FONT: u32 = WM_APP + 1;
const PROJECT_URL: &str = env!("CARGO_PKG_REPOSITORY");
const CONTACT_EMAIL: &str = "sumuzh3@gmail.com";

pub(super) fn show_about(owner: HWND) {
    let version = concat!("MemCleaner ", env!("CARGO_PKG_VERSION"));
    let author = tr("Powered by", "作者");
    let source = tr("Source on GitHub", "GitHub 源码");
    let content = format!("{author} <a id=\"contact\">Sumuzh3</a> ({CONTACT_EMAIL})\n<a id=\"source\">{source}</a>");
    let template = dialog::template(tr("About MemCleaner", "关于 MemCleaner"), [212, 46], &[
        ([6, 6, 200, 14], STATIC_CLASS, VERSION_LABEL, 0, version),
        ([6, 22, 200, 18], Class::Name("SysLink"), LINKS, WS_TABSTOP | LWS_TRANSPARENT, &content),
    ]);
    if unsafe {
        DialogBoxIndirectParamW(GetModuleHandleW(null()), template.as_ptr().cast(), owner, Some(about_proc), 0)
    } == -1 {
        unsafe { MessageBoxW(owner, tr(w!("Could not open About."), w!("无法打开关于窗口。")), w!("MemCleaner"), MB_ICONERROR) };
    }
}

unsafe extern "system" fn about_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match message {
        WM_INITDIALOG | REFRESH_FONT => set_version_font(hwnd),
        WM_DPICHANGED => {
            unsafe { PostMessageW(hwnd, REFRESH_FONT, 0, 0) };
            return 0;
        }
        WM_CTLCOLORDLG | WM_CTLCOLORSTATIC => unsafe {
            let dc = wparam as HDC;
            SetBkColor(dc, GetSysColor(COLOR_WINDOW));
            if message == WM_CTLCOLORSTATIC && lparam as HWND == GetDlgItem(hwnd, VERSION_LABEL) {
                SetTextColor(dc, GetSysColor(COLOR_HOTLIGHT));
            }
            return GetSysColorBrush(COLOR_WINDOW) as isize;
        },
        WM_CLOSE => { unsafe { EndDialog(hwnd, 0) }; }
        WM_COMMAND if (wparam & 0xffff) as i32 == IDCANCEL => { unsafe { EndDialog(hwnd, 0) }; }
        WM_NOTIFY if lparam != 0 => {
            let header = unsafe { &*(lparam as *const NMHDR) };
            if header.idFrom != LINKS as usize || !matches!(header.code, NM_CLICK | NM_RETURN) {
                return 0;
            }
            let link = unsafe { &*(lparam as *const NMLINK) };
            let target = match link.item.iLink {
                0 => to_wide(&format!("mailto:{CONTACT_EMAIL}")),
                1 => to_wide(PROJECT_URL),
                _ => return 0,
            };
            let result = unsafe { ShellExecuteW(hwnd, w!("open"), target.as_ptr(), null(), null(), SW_SHOWNORMAL) };
            if result as isize <= 32 {
                unsafe { MessageBoxW(hwnd, target.as_ptr(), tr(w!("Could not open link"), w!("无法打开链接")), MB_ICONERROR) };
            }
        }
        WM_NCDESTROY => {
            let font = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as HFONT;
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
            return 0;
        }
        _ => return 0,
    }
    1
}

fn set_version_font(hwnd: HWND) {
    let mut font = LOGFONTW::default();
    unsafe {
        let base = SendMessageW(hwnd, WM_GETFONT, 0, 0) as HFONT;
        if GetObjectW(base, size_of::<LOGFONTW>() as i32, (&raw mut font).cast()) == 0 {
            return;
        }
        font.lfHeight = -scale(16, window_dpi(hwnd));
        let font = CreateFontIndirectW(&font);
        if !font.is_null() {
            SendMessageW(GetDlgItem(hwnd, VERSION_LABEL), WM_SETFONT, font as WPARAM, 1);
            let old = SetWindowLongPtrW(hwnd, GWLP_USERDATA, font as isize) as HFONT;
            if !old.is_null() {
                DeleteObject(old);
            }
        }
    }
}
