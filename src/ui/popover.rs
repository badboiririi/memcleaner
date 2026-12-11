use super::paint::{self, ButtonFace};
use super::row_actions::{
    ACTION_COLUMN, ROW_ACTION_ID, RowActions, forward_button_messages, whole_rows_height,
};
use super::settings::show_settings;
use super::updates::{UPDATE_READY, Updates};
use super::{confirm, scale, tr, window_dpi};
use crate::config::Language;
use crate::model::{ProcessInstanceKey, ProcessSnapshot, format_bytes};
use crate::runtime::{Feedback, PanelCommand, RuntimeSnapshot};
use crate::telemetry;
use std::cell::{Cell, RefCell};
use std::io;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc::Sender};
use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, S_OK,
    SetLastError, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_3DLIGHT, COLOR_BTNFACE, COLOR_WINDOW, COLOR_WINDOWTEXT, CreateFontIndirectW,
    DEFAULT_GUI_FONT, DeleteObject, EndPaint, FrameRect, GetDC, GetStockObject, GetSysColor,
    GetSysColorBrush, GetTextMetricsW, HDC, HFONT, InvalidateRect, PAINTSTRUCT, ReleaseDC, ScreenToClient,
    SelectObject, SetBkColor, SetTextColor, TEXTMETRICW,
};
use windows_sys::Win32::UI::Accessibility::{MSAA_MENU_SIG, MSAAMENUINFO};
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_SETCUEBANNER, HIMAGELIST, ILC_COLOR32, I_IMAGENONE, ImageList_Create,
    ImageList_Destroy, LVCF_FMT, LVCF_TEXT, LVCFMT_CENTER, LVCFMT_LEFT, LVCFMT_RIGHT, LVCOLUMNW,
    LVIF_IMAGE, LVIF_TEXT, LVIS_FOCUSED, LVIS_SELECTED, LVITEMW, LVM_ENSUREVISIBLE, LVM_GETNEXTITEM,
    LVM_INSERTCOLUMNW, LVM_SETCOLUMNW, LVM_SETCOLUMNWIDTH, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETIMAGELIST,
    LVM_SETITEMCOUNT, LVM_SETITEMSTATE, LVM_SETUNICODEFORMAT, LVN_ENDSCROLL, LVN_GETDISPINFOW,
    LVNI_SELECTED, LVS_EX_FULLROWSELECT, LVS_NOSORTHEADER, LVS_OWNERDATA, LVS_REPORT,
    LVS_SHAREIMAGELISTS, LVS_SHOWSELALWAYS, LVS_SINGLESEL, LVSICF_NOINVALIDATEALL, LVSICF_NOSCROLL,
    LVSIL_SMALL, MEASUREITEMSTRUCT, NMHDR, NMLVDISPINFOW, ODT_MENU, TASKDIALOG_BUTTON, TASKDIALOGCONFIG,
    TDF_ALLOW_DIALOG_CANCELLATION, TDF_ENABLE_HYPERLINKS, TDN_HYPERLINK_CLICKED,
    TaskDialogIndirect, WC_LISTVIEWW, WM_MOUSELEAVE,
};
use windows_sys::Win32::UI::HiDpi::{GetSystemMetricsForDpi, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_RETURN,
};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BN_CLICKED, BS_OWNERDRAW, CREATESTRUCTW, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyMenu, DestroyWindow, EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS, ES_AUTOHSCROLL,
    GWLP_USERDATA, GetClientRect, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, HTCAPTION, HTCLIENT, HWND_NOTOPMOST, HWND_TOPMOST, IDCANCEL, IDOK, KillTimer,
    MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OKCANCEL, MENUINFO,
    MF_GRAYED, MF_OWNERDRAW, MF_STRING, MIM_STYLE, MNS_NOCHECK, MSG,
    MessageBoxW, MoveWindow, NONCLIENTMETRICSW,
    PostMessageW, PostQuitMessage, SM_CXVSCROLL, SPI_GETNONCLIENTMETRICS, SW_HIDE, SW_SHOWNORMAL, SW_SHOWNA,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetMenuInfo, SetTimer,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTALIGN, TrackPopupMenu, WM_APP, WM_COMMAND,
    WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_DRAWITEM, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MEASUREITEM, WM_MOUSEMOVE,
    WM_NCCALCSIZE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_NOTIFY, WM_PAINT, WM_SETFONT,
    WM_SETREDRAW, WM_SIZE, WM_TIMER, WS_CHILD, WS_CLIPCHILDREN, WS_EX_CONTROLPARENT, WS_TABSTOP,
    WS_VISIBLE,
};
use windows_sys::core::{PCWSTR, w};

const SS_NOPREFIX: u32 = 0x0080;
const SS_CENTERIMAGE: u32 = 0x0200;
const SS_ENDELLIPSIS: u32 = 0x4000;
const TITLE_HEIGHT: i32 = 44;
const CLOSE_SIZE: i32 = 28;
const TITLE_BUTTON_WIDTH: i32 = 42;
const TITLE_BUTTON_GAP: i32 = 4;
const PANEL_MARGIN: i32 = 14;
const ABOUT_MENU_ID: usize = 1;
const UPDATE_MENU_ID: usize = 2;
const PROJECT_URL: &str = env!("CARGO_PKG_REPOSITORY");
const CONTACT_EMAIL: &str = "sumuzh3@gmail.com";
pub(super) const SNAPSHOT_READY: u32 = WM_APP + 1;
const UPDATE_ROW_ACTIONS: u32 = WM_APP + 2;
const TITLE_HOVER: u32 = WM_APP + 3;
const UNPIN_CLEAN_TIMER: usize = 1;
const UNPIN_CLEAN_DELAY_MS: u32 = 250;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CleanPin {
    Idle,
    Requested,
    Active,
    Settling,
}

pub(super) struct Popover {
    commands: Sender<PanelCommand>,
    snapshots: Arc<Mutex<Option<RuntimeSnapshot>>>,
    hwnd: Cell<HWND>,
    controls: Cell<Option<Controls>>,
    rows: RefCell<Rows>,
    row_actions: RefCell<RowActions>,
    actions_pending: Cell<bool>,
    font: Cell<HFONT>,
    title_font: Cell<HFONT>,
    row_images: Cell<HIMAGELIST>,
    dpi: Cell<u32>,
    text_height: Cell<i32>,
    edit_height: Cell<i32>,
    dwm_frame: Cell<bool>,
    meter_bounds: Cell<RECT>,
    meter_percent: Cell<u8>,
    search_bounds: Cell<RECT>,
    feedback_bounds: Cell<Option<RECT>>,
    hovered_title_button: Cell<HWND>,
    help_menu_open: Cell<bool>,
    updates: Updates,
    cleaning: Cell<bool>,
    clean_pin: Cell<CleanPin>,
    has_feedback: Cell<bool>,
    process_sample_ok: Cell<bool>,
}

impl Popover {
    pub(super) fn new(commands: Sender<PanelCommand>) -> Self {
        Self {
            commands,
            snapshots: Arc::new(Mutex::new(None)),
            hwnd: Cell::new(null_mut()),
            controls: Cell::new(None),
            rows: RefCell::new(Rows {
                processes: Arc::from([]),
                filtered: None,
            }),
            row_actions: RefCell::new(RowActions::default()),
            actions_pending: Cell::new(false),
            font: Cell::new(null_mut()),
            title_font: Cell::new(null_mut()),
            row_images: Cell::new(0),
            dpi: Cell::new(96),
            text_height: Cell::new(16),
            edit_height: Cell::new(18),
            dwm_frame: Cell::new(false),
            meter_bounds: Cell::new(RECT::default()),
            meter_percent: Cell::new(0),
            search_bounds: Cell::new(RECT::default()),
            feedback_bounds: Cell::new(None),
            hovered_title_button: Cell::new(null_mut()),
            help_menu_open: Cell::new(false),
            updates: Updates::default(),
            cleaning: Cell::new(false),
            clean_pin: Cell::new(CleanPin::Idle),
            has_feedback: Cell::new(false),
            process_sample_ok: Cell::new(true),
        }
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    pub(super) fn ask_install_stats(&self) {
        if telemetry::consent().is_some() {
            return;
        }
        let Some(allowed) = confirm(
            self.hwnd(), tr(w!("Share install statistics?"), w!("允许统计启动实例吗？")),
            tr(w!("If you allow, MemCleaner sends one random ID to Cloudflare to count first launches. You can change your choice in Settings."),
                w!("同意后，MemCleaner 会向 Cloudflare 发送一次随机编号，用于统计首次启动。你可以随时在设置中修改选择。")),
            tr(w!("Allow"), w!("允许")), tr(w!("Decline"), w!("拒绝")),
        ) else { return };
        if telemetry::set_consent(allowed).is_ok() {
            let _ = self.commands.send(PanelCommand::ReloadSettings);
        } else {
            unsafe {
                MessageBoxW(self.hwnd(), tr(w!("Could not save your privacy choice."), w!("无法保存隐私选择。")),
                    w!("MemCleaner"), MB_ICONERROR);
            }
        }
    }

    pub(super) fn set_dwm_frame(&self, enabled: bool) {
        self.dwm_frame.set(enabled);
    }

    pub(super) fn close(&self) {
        let hwnd = self.hwnd();
        if !hwnd.is_null() {
            unsafe { DestroyWindow(hwnd) };
        }
    }

    pub(super) fn pending_snapshots(&self) -> Arc<Mutex<Option<RuntimeSnapshot>>> {
        self.snapshots.clone()
    }

    pub(super) fn create_controls(&self, instance: HINSTANCE) -> io::Result<()> {
        let controls = Controls::create(self.hwnd(), instance)?;
        if !forward_button_messages(controls.list, self.hwnd()) {
            return Err(io::Error::last_os_error());
        }
        for control in [controls.settings, controls.help, controls.close] {
            if unsafe { SetWindowSubclass(control, Some(title_button_proc), 1, self.hwnd() as usize) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        self.controls.set(Some(controls));
        self.set_font(controls, window_dpi(self.hwnd()), false);
        Ok(())
    }

    pub(super) fn apply_initial(&self, snapshot: &RuntimeSnapshot) {
        let Some(controls) = self.controls.get() else { return };
        self.apply_snapshot(controls, snapshot, false);
        self.layout(controls, false);
        if self.rows.borrow().len() != 0 {
            self.update_actions(controls);
        }
    }

    pub(super) fn handle_list_enter(&self, message: &MSG) -> bool {
        let Some(controls) = self.controls.get() else { return false };
        if message.message != WM_KEYDOWN || message.wParam != VK_RETURN as WPARAM
            || message.hwnd != controls.list
        {
            return false;
        }
        if message.lParam & (1 << 30) == 0 {
            let key = selected_row(controls.list)
                .and_then(|row| self.rows.borrow().get(row).map(|process| process.key));
            if let Some(key) = key {
                self.confirm_end(key);
            }
        }
        true
    }

    fn refresh_pending(&self) {
        let snapshot = self.snapshots.lock().ok().and_then(|mut snapshot| snapshot.take());
        if let Some(snapshot) = snapshot {
            self.refresh(&snapshot);
        }
    }

    fn refresh(&self, snapshot: &RuntimeSnapshot) {
        let Some(controls) = self.controls.get() else { return };
        self.apply_snapshot(controls, snapshot, true);
    }

    fn apply_snapshot(&self, controls: Controls, snapshot: &RuntimeSnapshot, live: bool) {
        let dashboard = &snapshot.dashboard;
        let system = &dashboard.system;
        let (summary, percent) = if dashboard.system_sample_ok {
            let percent = system.physical_used_pct();
            let memory = tr("Memory", "内存");
            let used = tr("Used", "已用");
            (
                format!(
                    "{memory} {percent}%\r\n{used} {} / {}",
                    format_bytes(system.physical_used_bytes()),
                    format_bytes(system.physical_total_bytes),
                ),
                percent,
            )
        } else {
            (tr("Memory data unavailable", "内存采集不可用").to_owned(), 0)
        };
        set_text(controls.summary, &summary);
        if self.meter_percent.replace(percent) != percent && live {
            let meter = self.meter_bounds.get();
            unsafe { InvalidateRect(self.hwnd(), &meter, 0) };
        }

        self.cleaning.set(snapshot.cleaning);
        self.sync_clean_pin(snapshot);
        unsafe {
            let label = if snapshot.cleaning {
                tr(w!("Cleaning…"), w!("清理中…"))
            } else {
                tr(w!("Clean memory"), w!("系统清理"))
            };
            SetWindowTextW(controls.clean, label);
            if snapshot.cleaning && GetFocus() == controls.clean {
                SetFocus(self.hwnd());
            }
            EnableWindow(controls.clean, (!snapshot.cleaning) as i32);
        }

        let feedback = snapshot.feedback.as_ref().map(Feedback::text).unwrap_or("");
        set_text(controls.feedback, feedback);
        let has_feedback = !feedback.is_empty();
        if self.has_feedback.replace(has_feedback) != has_feedback {
            let show = if has_feedback { SW_SHOWNA } else { SW_HIDE };
            unsafe {
                if !has_feedback && GetFocus() == controls.dismiss {
                    SetFocus(controls.search);
                }
                ShowWindow(controls.feedback, show);
                ShowWindow(controls.dismiss, show);
            }
            if live {
                self.layout(controls, true);
            }
        }

        self.process_sample_ok.set(dashboard.process_sample_ok);
        let new_processes = self.rows.borrow().processes.as_ref() != dashboard.processes.as_ref();
        if new_processes {
            self.update_rows(controls, dashboard.processes.clone(), false, live);
        } else {
            self.update_footer(controls, live);
        }
    }

    fn pin_for_clean(&self, next: CleanPin) {
        let hwnd = self.hwnd();
        if hwnd.is_null() {
            return;
        }
        let was = self.clean_pin.replace(next);
        unsafe {
            if was == CleanPin::Settling {
                KillTimer(hwnd, UNPIN_CLEAN_TIMER);
            }
            if was == CleanPin::Idle {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn schedule_unpin(&self) {
        let hwnd = self.hwnd();
        if hwnd.is_null() {
            self.clean_pin.set(CleanPin::Idle);
            return;
        }
        self.clean_pin.set(CleanPin::Settling);
        if unsafe { SetTimer(hwnd, UNPIN_CLEAN_TIMER, UNPIN_CLEAN_DELAY_MS, None) } == 0 {
            self.finish_unpin();
        }
    }

    fn finish_unpin(&self) {
        let hwnd = self.hwnd();
        let was = self.clean_pin.replace(CleanPin::Idle);
        if hwnd.is_null() {
            return;
        }
        unsafe {
            KillTimer(hwnd, UNPIN_CLEAN_TIMER);
            if was != CleanPin::Idle {
                SetWindowPos(
                    hwnd,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn sync_clean_pin(&self, snapshot: &RuntimeSnapshot) {
        if snapshot.manual_cleaning {
            self.pin_for_clean(CleanPin::Active);
            return;
        }
        match self.clean_pin.get() {
            CleanPin::Active => self.schedule_unpin(),
            CleanPin::Requested if snapshot.cleaning
                || snapshot.feedback.as_ref().is_some_and(|feedback| feedback.clean_launch_failed) => {
                self.finish_unpin();
            }
            CleanPin::Idle | CleanPin::Requested | CleanPin::Settling => {}
        }
    }

    fn update_rows(
        &self,
        controls: Controls,
        processes: Arc<[ProcessSnapshot]>,
        search_changed: bool,
        live: bool,
    ) {
        let query = read_text(controls.search);
        let was_empty = self.rows.borrow().len() == 0;
        let selected = if search_changed {
            None
        } else {
            selected_row(controls.list)
                .and_then(|index| self.rows.borrow().get(index).map(|process| process.key))
        };
        let (count, selected) = {
            let mut rows = self.rows.borrow_mut();
            rows.processes = processes;
            rows.filter(&query);
            let selected = selected.and_then(|key| {
                (0..rows.len()).position(|index| rows.get(index).is_some_and(|p| p.key == key))
            });
            (rows.len(), selected)
        };

        let state = LVITEMW {
            stateMask: LVIS_SELECTED | LVIS_FOCUSED,
            ..LVITEMW::default()
        };
        unsafe {
            SendMessageW(controls.list, WM_SETREDRAW, 0, 0);
            SendMessageW(controls.list, LVM_SETITEMSTATE, usize::MAX, &state as *const _ as LPARAM);
            SendMessageW(
                controls.list,
                LVM_SETITEMCOUNT,
                count,
                (LVSICF_NOINVALIDATEALL | LVSICF_NOSCROLL) as LPARAM,
            );
            if let Some(row) = selected {
                let item = LVITEMW { state: LVIS_SELECTED | LVIS_FOCUSED, ..state };
                SendMessageW(controls.list, LVM_SETITEMSTATE, row, &item as *const _ as LPARAM);
            }
            if search_changed && count != 0 {
                SendMessageW(controls.list, LVM_ENSUREVISIBLE, 0, 0);
            }
            SendMessageW(controls.list, WM_SETREDRAW, 1, 0);
            if live {
                InvalidateRect(controls.list, null(), 1);
            }
            ShowWindow(controls.clear, if query.is_empty() { SW_HIDE } else { SW_SHOWNA });
        }
        if live && was_empty && count != 0 {
            self.layout(controls, true);
        }
        self.update_footer(controls, live);
    }

    fn update_footer(&self, controls: Controls, defer_actions: bool) {
        let rows = self.rows.borrow();
        let count = rows.len();
        let mut status = if !self.process_sample_ok.get() {
            tr("Process data unavailable", "进程采集失败").to_owned()
        } else if rows.filtered.is_some() && count == 0 {
            tr("No matching processes", "未找到匹配的进程").to_owned()
        } else if rows.filtered.is_some() {
            match Language::current() {
                Language::English => format!("{count} {}", if count == 1 { "match" } else { "matches" }),
                Language::Chinese => format!("匹配 {count} 个进程"),
            }
        } else if count == 0 {
            tr("No process data yet", "暂无进程数据").to_owned()
        } else {
            format!("{count} {}", tr(if count == 1 { "process" } else { "processes" }, "个进程"))
        };
        if (0..count).any(|index| rows.get(index).is_some_and(|process| process.uses_shared_ws_fallback)) {
            status.push_str(tr(" · * Includes shared memory", " · * 含共享内存"));
        }
        drop(rows);
        set_text(controls.status, &status);
        if defer_actions {
            self.request_actions();
        }
    }

    fn request_actions(&self) {
        if self.rows.borrow().len() == 0 && self.row_actions.borrow().is_empty() {
            return;
        }
        if !self.actions_pending.replace(true)
            && unsafe { PostMessageW(self.hwnd(), UPDATE_ROW_ACTIONS, 0, 0) } == 0
        {
            self.actions_pending.set(false);
        }
    }

    fn update_actions(&self, controls: Controls) {
        self.actions_pending.set(false);
        let rows = self.rows.borrow();
        let cleaning = self.cleaning.get();
        self.row_actions.borrow_mut().sync(
            controls.list, self.body_font(), self.dpi.get(), rows.len(),
            |index| rows.get(index).map(|process| (process.key, process.name.as_str(), process.can_end && !cleaning)),
        );
    }

    fn confirm_end(&self, key: ProcessInstanceKey) {
        if self.cleaning.get() {
            return;
        }
        let name = self.rows.borrow().processes.iter()
            .find(|process| process.key == key && process.can_end)
            .map(|process| process.name.clone());
        let Some(name) = name else { return };
        let prompt = match Language::current() {
            Language::English => format!("End {name} (PID {})?\r\nUnsaved work may be lost.", key.pid),
            Language::Chinese => format!("结束 {name}（PID {}）？\r\n未保存的内容可能丢失。", key.pid),
        };
        let prompt = to_wide(&prompt);
        let answer = unsafe {
            MessageBoxW(
                self.hwnd(),
                prompt.as_ptr(),
                tr(w!("End process"), w!("结束进程")),
                MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        };
        if answer == IDOK {
            let _ = self.commands.send(PanelCommand::EndProcess(key));
        }
    }

    fn confirm_row_button(&self, source: HWND) {
        if self.actions_pending.get() {
            return;
        }
        let target = self.row_actions.try_borrow().ok().and_then(|actions| actions.target(source));
        if let Some((row, key)) = target {
            let still_matches = self.rows.borrow().get(row).is_some_and(|process| process.key == key);
            if still_matches {
                self.confirm_end(key);
            }
        }
    }

    fn command(&self, controls: Controls, param: WPARAM, source: HWND) {
        if source.is_null() && (param & 0xffff) as i32 == IDCANCEL {
            self.close();
            return;
        }
        let notification = (param >> 16) as u32 & 0xffff;
        if source == controls.search {
            match notification {
                EN_CHANGE => {
                    let processes = self.rows.borrow().processes.clone();
                    self.update_rows(controls, processes, true, true);
                }
                EN_SETFOCUS | EN_KILLFOCUS => {
                    unsafe { InvalidateRect(self.hwnd(), &self.search_bounds.get(), 0) };
                }
                _ => {}
            }
        } else if notification == BN_CLICKED {
            if source == controls.clean && !self.cleaning.get() {
                self.pin_for_clean(CleanPin::Requested);
                unsafe {
                    if GetFocus() == controls.clean {
                        SetFocus(self.hwnd());
                    }
                }
                let _ = self.commands.send(PanelCommand::SystemClean);
            } else if source == controls.clear {
                unsafe {
                    SetFocus(controls.search);
                    SetWindowTextW(controls.search, w!(""));
                }
            } else if source == controls.dismiss {
                let _ = self.commands.send(PanelCommand::DismissFeedback);
            } else if source == controls.settings {
                match show_settings(self.hwnd()) {
                    Ok(true) => {
                        if Language::reload() {
                            controls.relabel();
                            self.layout(controls, true);
                        }
                        let _ = self.commands.send(PanelCommand::ReloadSettings);
                    }
                    Ok(false) => {}
                    Err(_) => unsafe {
                        MessageBoxW(
                            self.hwnd(), tr(w!("Could not open Settings."), w!("无法打开设置。")),
                            w!("MemCleaner"), MB_ICONERROR,
                        );
                    },
                }
            } else if source == controls.help {
                self.show_help_menu(controls.help);
            } else if source == controls.close {
                self.close();
            } else if param & 0xffff == ROW_ACTION_ID {
                self.confirm_row_button(source);
            }
        }
    }

    fn show_help_menu(&self, button: HWND) {
        let mut anchor = RECT::default();
        if unsafe { GetWindowRect(button, &mut anchor) } == 0 {
            return;
        }
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }
        let menu_info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as u32,
            fMask: MIM_STYLE,
            dwStyle: MNS_NOCHECK,
            ..MENUINFO::default()
        };
        let (caption, caption_len) = about_caption();
        let menu_text = MSAAMENUINFO {
            dwMSAASignature: MSAA_MENU_SIG as u32,
            cchWText: caption_len,
            pszWText: caption.cast_mut(),
        };
        unsafe {
            SetMenuInfo(menu, &menu_info);
            let added = !paint::high_contrast()
                && AppendMenuW(menu, MF_OWNERDRAW, ABOUT_MENU_ID, (&raw const menu_text).cast()) != 0;
            if !added && AppendMenuW(menu, MF_STRING, ABOUT_MENU_ID, caption) == 0 {
                DestroyMenu(menu);
                return;
            }
            let (flags, update_caption) = if self.updates.pending() {
                (MF_STRING | MF_GRAYED, tr(w!("Updating…"), w!("正在处理更新…")))
            } else {
                (MF_STRING, tr(w!("Check for updates"), w!("检查更新")))
            };
            AppendMenuW(menu, flags, UPDATE_MENU_ID, update_caption);
            self.help_menu_open.set(true);
            InvalidateRect(button, null(), 0);
            let selection = TrackPopupMenu(
                menu, TPM_RIGHTALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                anchor.right, anchor.bottom, 0, self.hwnd(), null(),
            );
            self.help_menu_open.set(false);
            InvalidateRect(button, null(), 0);
            DestroyMenu(menu);
            if selection == ABOUT_MENU_ID as i32 {
                show_about(self.hwnd());
            } else if selection == UPDATE_MENU_ID as i32 {
                self.updates.check(self.hwnd());
            }
        }
    }

    fn display_item(&self, item: &mut LVITEMW) {
        if item.mask & LVIF_IMAGE != 0 {
            item.iImage = I_IMAGENONE;
        }
        if item.mask & LVIF_TEXT == 0
            || item.pszText.is_null()
            || item.pszText as usize == usize::MAX
            || item.cchTextMax <= 0
        {
            return;
        }
        let buffer = unsafe { std::slice::from_raw_parts_mut(item.pszText, item.cchTextMax as usize) };
        let rows = self.rows.borrow();
        let Some(process) = rows.get(item.iItem as usize) else {
            buffer[0] = 0;
            return;
        };
        match item.iSubItem {
            0 => copy_text(buffer, &process.name),
            1 => {
                let mut memory = format_bytes(process.working_set_bytes);
                if process.uses_shared_ws_fallback {
                    memory.push('*');
                }
                copy_text(buffer, &memory);
            }
            _ => buffer[0] = 0,
        }
    }

    fn body_font(&self) -> HFONT {
        let font = self.font.get();
        if font.is_null() { unsafe { GetStockObject(DEFAULT_GUI_FONT) } } else { font }
    }

    fn set_font(&self, controls: Controls, dpi: u32, redraw: bool) {
        self.dpi.set(dpi);
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..NONCLIENTMETRICSW::default()
        };
        let (font, title_font) = unsafe {
            if SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&raw mut metrics).cast(),
                0,
                dpi,
            ) != 0
            {
                metrics.lfCaptionFont.lfWeight = 600;
                (CreateFontIndirectW(&metrics.lfMessageFont), CreateFontIndirectW(&metrics.lfCaptionFont))
            } else {
                (null_mut(), null_mut())
            }
        };
        let old = self.font.replace(font);
        let old_title = self.title_font.replace(title_font);
        let handle = self.body_font();
        let redraw_flag = LPARAM::from(redraw);
        for control in [
            controls.summary, controls.clean, controls.search, controls.clear, controls.feedback,
            controls.dismiss, controls.list, controls.status, controls.settings, controls.help, controls.close,
        ] {
            unsafe { SendMessageW(control, WM_SETFONT, handle as WPARAM, redraw_flag) };
        }
        self.row_actions.borrow().set_font(handle);
        for font in [old, old_title] {
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
        }

        let text_height = font_metrics(self.hwnd(), handle)
            .map(|metrics| metrics.tmHeight)
            .unwrap_or_else(|| scale(16, dpi));
        self.text_height.set(text_height);
        self.edit_height.set(text_height + scale(2, dpi));
        let row_height = scale(27, dpi).max(text_height + scale(9, dpi));
        let images = unsafe { ImageList_Create(1, row_height, ILC_COLOR32, 1, 1) };
        if images != 0 {
            unsafe { SendMessageW(controls.list, LVM_SETIMAGELIST, LVSIL_SMALL as WPARAM, images as LPARAM) };
            let old_images = self.row_images.replace(images);
            if old_images != 0 {
                unsafe { ImageList_Destroy(old_images) };
            }
        }
    }

    fn layout(&self, controls: Controls, defer_actions: bool) {
        let mut rect = RECT::default();
        if unsafe { GetClientRect(self.hwnd(), &mut rect) } == 0 {
            return;
        }
        let dpi = self.dpi.get();
        let px = |value| scale(value, dpi);
        let margin = px(PANEL_MARGIN);
        let content_width = (rect.right - 2 * margin).max(0);
        let right = rect.right - margin;
        let clean_width = px(tr(98, 82));
        let close_size = px(CLOSE_SIZE);
        let icon_size = px(24);
        let search_top = px(104);
        let search_height = px(34).max(self.edit_height.get() + px(8));
        let search = bounds(margin, search_top, content_width, search_height);
        let feedback_top = search.bottom + px(8);
        let feedback_height = px(34).max(self.edit_height.get() + px(8));
        let feedback = bounds(margin, feedback_top, content_width, feedback_height);
        let footer_height = px(24);
        let footer_top = (rect.bottom - margin - footer_height).max(0);
        let list_top = if self.has_feedback.get() { feedback.bottom + px(8) } else { feedback_top };
        self.meter_bounds.set(bounds(margin, px(89), content_width, px(6)));
        self.search_bounds.set(search);
        self.feedback_bounds.set(self.has_feedback.get().then_some(feedback));

        let scrollbar_width = unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, dpi) };
        let list_width = (content_width - scrollbar_width - px(2)).max(0);
        let action_width = px(64).min(list_width / 3);
        let memory_width = px(76).min(list_width / 3);

        let title_y = (px(TITLE_HEIGHT) - close_size) / 2;
        let close_x = right - close_size;
        let title_button_width = px(tr(56, TITLE_BUTTON_WIDTH));
        let title_button_gap = px(TITLE_BUTTON_GAP);
        let help_x = close_x - title_button_width - title_button_gap;
        place(controls.close, close_x, title_y, close_size, close_size);
        place(controls.help, help_x, title_y, title_button_width, close_size);
        place(controls.settings, help_x - title_button_width - title_button_gap, title_y, title_button_width, close_size);
        place(controls.summary, margin, px(50), content_width - clean_width - px(8), px(37));
        place(controls.clean, right - clean_width, px(51), clean_width, px(29));
        place(
            controls.search,
            margin + px(30),
            self.search_text_top(search),
            content_width - px(64),
            self.edit_height.get(),
        );
        place(
            controls.clear, right - icon_size - px(4), search.top + (search_height - icon_size) / 2,
            icon_size, icon_size,
        );
        place(
            controls.feedback, margin + px(10), feedback.top,
            content_width - icon_size - px(18), feedback_height,
        );
        place(
            controls.dismiss, right - icon_size - px(4), feedback.top + (feedback_height - icon_size) / 2,
            icon_size, icon_size,
        );
        let list_height = whole_rows_height(controls.list, (footer_top - list_top - px(4)).max(0));
        place(controls.list, margin, list_top, content_width, list_height);
        place(controls.status, margin, footer_top, content_width, footer_height);
        unsafe {
            SendMessageW(controls.list, LVM_SETCOLUMNWIDTH, 0, (list_width - action_width - memory_width) as LPARAM);
            SendMessageW(controls.list, LVM_SETCOLUMNWIDTH, 1, memory_width as LPARAM);
            SendMessageW(controls.list, LVM_SETCOLUMNWIDTH, ACTION_COLUMN as WPARAM, action_width as LPARAM);
            if defer_actions {
                InvalidateRect(self.hwnd(), null(), 1);
            }
        }
        if defer_actions {
            self.request_actions();
        }
    }

    fn search_text_top(&self, search: RECT) -> i32 {
        search.top + (search.bottom - search.top - self.text_height.get()) / 2
    }

    fn paint(&self, controls: Controls) {
        let mut ps = PAINTSTRUCT::default();
        let dc = unsafe { BeginPaint(self.hwnd(), &mut ps) };
        let dpi = self.dpi.get();
        let mut client = RECT::default();
        unsafe { GetClientRect(self.hwnd(), &mut client) };
        if !self.dwm_frame.get() {
            let border = unsafe { GetSysColorBrush(COLOR_3DLIGHT) };
            for inset in 0..scale(1, dpi) {
                let edge = bounds(inset, inset, client.right - 2 * inset, client.bottom - 2 * inset);
                unsafe { FrameRect(dc, &edge, border) };
            }
        }
        let margin = scale(PANEL_MARGIN, dpi);
        let title_buttons = CLOSE_SIZE + 2 * (TITLE_BUTTON_WIDTH + TITLE_BUTTON_GAP);
        let title = bounds(
            margin, 0, client.right - margin * 2 - scale(title_buttons + 8, dpi), scale(TITLE_HEIGHT, dpi),
        );
        let font = self.title_font.get();
        let font = if font.is_null() { self.body_font() } else { font };
        paint::chrome(
            dc,
            dpi,
            title,
            font,
            self.meter_bounds.get(),
            self.meter_percent.get(),
            self.search_bounds.get(),
            self.feedback_bounds.get(),
            unsafe { GetFocus() == controls.search },
        );
        unsafe { EndPaint(self.hwnd(), &ps) };
    }

    fn draw_button(&self, controls: Controls, item: &DRAWITEMSTRUCT) -> bool {
        let hovered = self.hovered_title_button.get() == item.hwndItem;
        let face = if item.hwndItem == controls.close {
            ButtonFace::Close(hovered)
        } else if item.hwndItem == controls.settings {
            ButtonFace::Settings(hovered)
        } else if item.hwndItem == controls.help {
            ButtonFace::Help(hovered || self.help_menu_open.get())
        } else if item.hwndItem == controls.clear {
            ButtonFace::Clear
        } else if item.hwndItem == controls.dismiss {
            ButtonFace::Dismiss
        } else if item.hwndItem == controls.clean {
            ButtonFace::Clean(self.cleaning.get())
        } else if item.CtlID == ROW_ACTION_ID as u32 {
            ButtonFace::End
        } else {
            return false;
        };
        paint::button(item, face, self.dpi.get(), self.body_font());
        true
    }

    fn hit_test(&self, controls: Controls, position: LPARAM) -> LRESULT {
        let mut point = message_point(position);
        for control in [controls.settings, controls.help, controls.close] {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(control, &mut rect) } != 0 && contains(rect, point) {
                return HTCLIENT as LRESULT;
            }
        }
        if unsafe { ScreenToClient(self.hwnd(), &mut point) } != 0
            && point.y >= 0 && point.y < scale(TITLE_HEIGHT, self.dpi.get())
        {
            HTCAPTION as LRESULT
        } else {
            HTCLIENT as LRESULT
        }
    }
}

impl Drop for Popover {
    fn drop(&mut self) {
        for font in [self.font.get(), self.title_font.get()] {
            if !font.is_null() {
                unsafe { DeleteObject(font) };
            }
        }
        let images = self.row_images.get();
        if images != 0 {
            unsafe { ImageList_Destroy(images) };
        }
    }
}

pub(super) unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCALCSIZE {
        return 0;
    }
    if message == WM_NCCREATE {
        let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        if result == 0 {
            return 0;
        }
        let create = unsafe { &*(lparam as *const CREATESTRUCTW) };
        let shared = create.lpCreateParams.cast::<Rc<Popover>>();
        if shared.is_null() {
            return 0;
        }
        let shared = unsafe { &*shared };
        let panel = Rc::into_raw(Rc::clone(shared));
        unsafe {
            SetLastError(ERROR_SUCCESS);
            if SetWindowLongPtrW(hwnd, GWLP_USERDATA, panel as isize) == 0
                && GetLastError() != ERROR_SUCCESS
            {
                drop(Rc::from_raw(panel));
                return 0;
            }
        }
        shared.hwnd.set(hwnd);
        return result;
    }

    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Popover;
    if raw.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }

    if message == WM_NCDESTROY {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        let panel = unsafe { Rc::from_raw(raw) };
        panel.hwnd.set(null_mut());
        panel.controls.set(None);
        unsafe { PostQuitMessage(0) };
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }

    let panel = unsafe {
        Rc::increment_strong_count(raw);
        Rc::from_raw(raw)
    };
    if let Some(controls) = panel.controls.get() {
        match message {
            SNAPSHOT_READY => panel.refresh_pending(),
            UPDATE_READY => panel.updates.show_result(hwnd),
            UPDATE_ROW_ACTIONS => panel.update_actions(controls),
            TITLE_HOVER => {
                let button = lparam as HWND;
                let previous = panel.hovered_title_button.get();
                let next = if wparam != 0 {
                    button
                } else if previous == button {
                    null_mut()
                } else {
                    previous
                };
                if previous != next {
                    panel.hovered_title_button.set(next);
                    for control in [previous, next] {
                        if !control.is_null() {
                            unsafe { InvalidateRect(control, null(), 0) };
                        }
                    }
                }
                return isize::from(previous != next);
            }
            WM_NCHITTEST => return panel.hit_test(controls, lparam),
            WM_PAINT => panel.paint(controls),
            WM_LBUTTONDOWN if contains(panel.search_bounds.get(), message_point(lparam)) => {
                unsafe { SetFocus(controls.search) };
            }
            WM_COMMAND => panel.command(controls, wparam, lparam as HWND),
            WM_MEASUREITEM if lparam != 0 => {
                let item = unsafe { &mut *(lparam as *mut MEASUREITEMSTRUCT) };
                if item.CtlType == ODT_MENU && item.itemID == ABOUT_MENU_ID as u32 {
                    let dpi = panel.dpi.get();
                    item.itemWidth = scale(94, dpi) as u32;
                    item.itemHeight = scale(20, dpi).max(panel.text_height.get() + scale(4, dpi)) as u32;
                    return 1;
                }
            }
            WM_DRAWITEM if lparam != 0 => {
                let item = unsafe { &*(lparam as *const DRAWITEMSTRUCT) };
                if item.CtlType == ODT_MENU && item.itemID == ABOUT_MENU_ID as u32 {
                    paint::menu_item(item, about_caption().0, panel.dpi.get(), panel.body_font());
                    return 1;
                }
                if panel.draw_button(controls, item) {
                    return 1;
                }
            }
            WM_CTLCOLORSTATIC => {
                let dc = wparam as HDC;
                let background = if lparam as HWND == controls.feedback { COLOR_BTNFACE } else { COLOR_WINDOW };
                unsafe {
                    SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
                    SetBkColor(dc, GetSysColor(background));
                    return GetSysColorBrush(background) as LRESULT;
                }
            }
            WM_NOTIFY if lparam != 0 => {
                let header = unsafe { &*(lparam as *const NMHDR) };
                if header.hwndFrom != controls.list {
                    return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
                }
                match header.code {
                    LVN_GETDISPINFOW => {
                        let info = unsafe { &mut *(lparam as *mut NMLVDISPINFOW) };
                        panel.display_item(&mut info.item);
                    }
                    LVN_ENDSCROLL => panel.request_actions(),
                    _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
                }
            }
            WM_SIZE => panel.layout(controls, true),
            WM_TIMER if wparam == UNPIN_CLEAN_TIMER => panel.finish_unpin(),
            WM_DPICHANGED if lparam != 0 => {
                let suggested = unsafe { *(lparam as *const RECT) };
                panel.set_font(controls, (wparam & 0xffff) as u32, true);
                unsafe {
                    SetWindowPos(
                        hwnd, null_mut(), suggested.left, suggested.top,
                        suggested.right - suggested.left, suggested.bottom - suggested.top,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
                panel.layout(controls, true);
            }
            _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

unsafe extern "system" fn title_button_proc(
    hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, id: usize, owner: usize,
) -> LRESULT {
    match message {
        WM_MOUSEMOVE if unsafe { SendMessageW(owner as HWND, TITLE_HOVER, 1, hwnd as LPARAM) } != 0 => {
            let mut tracking = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            unsafe { TrackMouseEvent(&mut tracking) };
        }
        WM_MOUSELEAVE => {
            unsafe { SendMessageW(owner as HWND, TITLE_HOVER, 0, hwnd as LPARAM) };
        }
        WM_NCDESTROY => {
            unsafe { RemoveWindowSubclass(hwnd, Some(title_button_proc), id) };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

struct Rows {
    processes: Arc<[ProcessSnapshot]>,
    filtered: Option<Vec<usize>>,
}

impl Rows {
    fn len(&self) -> usize {
        self.filtered.as_ref().map_or(self.processes.len(), Vec::len)
    }

    fn get(&self, row: usize) -> Option<&ProcessSnapshot> {
        let index = match &self.filtered {
            Some(matches) => *matches.get(row)?,
            None => row,
        };
        self.processes.get(index)
    }

    fn filter(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            self.filtered = None;
            return;
        }
        let pid_query = query.strip_prefix("pid ").map(str::trim).unwrap_or(&query);
        let search_by_pid = pid_query.bytes().all(|byte| byte.is_ascii_digit());
        let matches = self.filtered.get_or_insert_with(Vec::new);
        matches.clear();
        for (index, process) in self.processes.iter().enumerate() {
            if process.name.to_lowercase().contains(&query)
                || (search_by_pid && process.key.pid.to_string().contains(pid_query))
            {
                matches.push(index);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Controls {
    summary: HWND,
    clean: HWND,
    search: HWND,
    clear: HWND,
    feedback: HWND,
    dismiss: HWND,
    list: HWND,
    status: HWND,
    settings: HWND,
    help: HWND,
    close: HWND,
}

impl Controls {
    fn create(owner: HWND, instance: HINSTANCE) -> io::Result<Self> {
        let mut id = 100usize;
        let mut create = |ex_style: u32, class: PCWSTR, text: PCWSTR, style: u32| {
            id += 1;
            let window = unsafe {
                CreateWindowExW(
                    ex_style, class, text, WS_CHILD | style, 0, 0, 0, 0,
                    owner, id as _, instance, null(),
                )
            };
            if window.is_null() { Err(io::Error::last_os_error()) } else { Ok(window) }
        };

        let icon_button = BS_OWNERDRAW as u32 | WS_TABSTOP;
        let controls = Self {
            summary: create(0, w!("Static"), w!(""), WS_VISIBLE)?,
            clean: create(0, w!("Button"), w!(""), WS_VISIBLE | icon_button)?,
            search: create(
                0, w!("Edit"), w!(""), WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            )?,
            clear: create(0, w!("Button"), w!(""), icon_button)?,
            feedback: create(0, w!("Static"), w!(""), SS_NOPREFIX | SS_CENTERIMAGE | SS_ENDELLIPSIS)?,
            dismiss: create(0, w!("Button"), w!(""), icon_button)?,
            list: create(
                WS_EX_CONTROLPARENT,
                WC_LISTVIEWW, w!(""),
                WS_VISIBLE | WS_TABSTOP | WS_CLIPCHILDREN | LVS_OWNERDATA | LVS_REPORT
                    | LVS_SINGLESEL | LVS_SHOWSELALWAYS | LVS_NOSORTHEADER | LVS_SHAREIMAGELISTS,
            )?,
            status: create(0, w!("Static"), w!(""), WS_VISIBLE | SS_CENTERIMAGE | SS_ENDELLIPSIS)?,
            settings: create(0, w!("Button"), w!(""), WS_VISIBLE | icon_button)?,
            help: create(0, w!("Button"), w!(""), WS_VISIBLE | icon_button)?,
            close: create(0, w!("Button"), w!(""), WS_VISIBLE | icon_button)?,
        };

        unsafe {
            SendMessageW(controls.list, LVM_SETUNICODEFORMAT, 1, 0);
            SendMessageW(controls.list, LVM_SETEXTENDEDLISTVIEWSTYLE, 0, LVS_EX_FULLROWSELECT as LPARAM);
            for (index, fmt) in [LVCFMT_LEFT, LVCFMT_RIGHT, LVCFMT_CENTER].into_iter().enumerate()
            {
                let column = LVCOLUMNW {
                    mask: LVCF_FMT,
                    fmt,
                    ..LVCOLUMNW::default()
                };
                if SendMessageW(controls.list, LVM_INSERTCOLUMNW, index, &column as *const _ as LPARAM) == -1 {
                    return Err(io::Error::other("Could not create process list columns"));
                }
            }
        }
        controls.relabel();
        Ok(controls)
    }

    fn relabel(self) {
        unsafe {
            for (control, label) in [
                (self.clear, tr(w!("Clear search"), w!("清空搜索"))),
                (self.dismiss, tr(w!("Dismiss message"), w!("关闭提示"))),
                (self.settings, tr(w!("Settings"), w!("设置"))),
                (self.help, tr(w!("Help"), w!("帮助"))),
                (self.close, tr(w!("Close panel"), w!("关闭面板"))),
            ] {
                SetWindowTextW(control, label);
            }
            let placeholder = tr(w!("Process name or PID"), w!("进程名或 PID"));
            SendMessageW(self.search, EM_SETCUEBANNER, 1, placeholder as LPARAM);
            let columns = tr(
                [w!("Process"), w!("Memory"), w!("Action")],
                [w!("进程名"), w!("内存占用"), w!("操作")],
            );
            for (index, label) in columns.into_iter().enumerate() {
                let column = LVCOLUMNW {
                    mask: LVCF_TEXT,
                    pszText: label.cast_mut(),
                    ..LVCOLUMNW::default()
                };
                SendMessageW(self.list, LVM_SETCOLUMNW, index, &raw const column as LPARAM);
            }
        }
    }
}

fn selected_row(list: HWND) -> Option<usize> {
    let index = unsafe { SendMessageW(list, LVM_GETNEXTITEM, usize::MAX, LVNI_SELECTED as LPARAM) };
    usize::try_from(index).ok()
}

fn bounds(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT { left: x, top: y, right: x + width.max(0), bottom: y + height.max(0) }
}

fn contains(rect: RECT, point: POINT) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn message_point(position: LPARAM) -> POINT {
    POINT { x: position as i16 as i32, y: (position >> 16) as i16 as i32 }
}

pub(super) fn font_metrics(hwnd: HWND, font: HFONT) -> Option<TEXTMETRICW> {
    let dc = unsafe { GetDC(hwnd) };
    if dc.is_null() {
        return None;
    }
    let mut metrics = TEXTMETRICW::default();
    unsafe {
        let previous = SelectObject(dc, font);
        let measured = GetTextMetricsW(dc, &mut metrics) != 0;
        SelectObject(dc, previous);
        ReleaseDC(hwnd, dc);
        measured.then_some(metrics)
    }
}

fn place(control: HWND, x: i32, y: i32, width: i32, height: i32) {
    unsafe { MoveWindow(control, x, y, width.max(0), height.max(0), 1) };
}

pub(super) fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn about_caption() -> (PCWSTR, u32) {
    tr((w!("About"), 5), (w!("关于"), 2))
}

fn show_about(owner: HWND) {
    let version = concat!("MemCleaner ", env!("CARGO_PKG_VERSION"));
    let title = tr(w!("About MemCleaner"), w!("关于 MemCleaner"));
    let heading = to_wide(version);
    let author = tr("Powered by", "作者");
    let source = tr("Source on GitHub", "GitHub 源码");
    let content = to_wide(&format!(
        "{author} <a href=\"contact\">Sumuzh3</a> ({CONTACT_EMAIL})\n<a href=\"github\">{source}</a>"
    ));
    let close = TASKDIALOG_BUTTON { nButtonID: IDCANCEL, pszButtonText: tr(w!("Close"), w!("关闭")) };
    let dialog = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ENABLE_HYPERLINKS | TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: title,
        pszMainInstruction: heading.as_ptr(),
        pszContent: content.as_ptr(),
        cButtons: 1,
        pButtons: &raw const close,
        pfCallback: Some(about_link_clicked),
        ..TASKDIALOGCONFIG::default()
    };
    if unsafe { TaskDialogIndirect(&dialog, null_mut(), null_mut(), null_mut()) } < 0 {
        let fallback = to_wide(&format!(
            "{version}\r\n\r\n{author} Sumuzh3 ({CONTACT_EMAIL})\r\n{PROJECT_URL}"
        ));
        unsafe { MessageBoxW(owner, fallback.as_ptr(), title, MB_ICONINFORMATION) };
    }
}

unsafe extern "system" fn about_link_clicked(
    hwnd: HWND, message: u32, _wparam: WPARAM, lparam: LPARAM, _data: isize,
) -> i32 {
    if message != TDN_HYPERLINK_CLICKED as u32 || lparam == 0 {
        return S_OK;
    }
    let target = match unsafe { *(lparam as PCWSTR) } {
        key if key == u16::from(b'g') => to_wide(PROJECT_URL),
        key if key == u16::from(b'c') => to_wide(&format!("mailto:{CONTACT_EMAIL}")),
        _ => return S_OK,
    };
    let result = unsafe { ShellExecuteW(hwnd, w!("open"), target.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    if result as isize <= 32 {
        unsafe { MessageBoxW(hwnd, target.as_ptr(), tr(w!("Could not open link"), w!("无法打开链接")), MB_ICONERROR) };
    }
    S_OK
}

fn set_text(hwnd: HWND, text: &str) {
    let text = to_wide(text);
    unsafe { SetWindowTextW(hwnd, text.as_ptr()) };
}

fn read_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut text = vec![0u16; len as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..copied as usize])
}

fn copy_text(buffer: &mut [u16], text: &str) {
    let limit = buffer.len() - 1;
    let mut end = 0;
    for (slot, unit) in buffer[..limit].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
        end += 1;
    }
    if end > 0 && (0xd800..=0xdbff).contains(&buffer[end - 1]) {
        end -= 1;
    }
    buffer[end] = 0;
}
