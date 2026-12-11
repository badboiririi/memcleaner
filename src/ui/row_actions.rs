use super::scale;
use crate::config::Language;
use crate::model::ProcessInstanceKey;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::HFONT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LVIR_BOUNDS, LVM_GETCOUNTPERPAGE, LVM_GETHEADER, LVM_GETSUBITEMRECT, LVM_GETTOPINDEX,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BS_OWNERDRAW, BeginDeferWindowPos, CreateWindowExW, DeferWindowPos, DestroyWindow,
    EndDeferWindowPos, GetClientRect, GetWindowRect, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SendMessageW, SetWindowPos, SetWindowTextW, WM_COMMAND, WM_DRAWITEM, WM_NCDESTROY, WM_SETFONT, WS_CHILD,
    WS_TABSTOP,
};
use windows_sys::core::w;

pub(super) const ACTION_COLUMN: i32 = 2;
pub(super) const ROW_ACTION_ID: usize = 200;

#[derive(Default)]
pub(super) struct RowActions {
    buttons: Vec<RowButton>,
    language: Option<Language>,
}

impl RowActions {
    pub(super) fn is_empty(&self) -> bool {
        self.buttons.is_empty()
    }

    pub(super) fn sync<'row>(
        &mut self,
        list: HWND,
        font: HFONT,
        dpi: u32,
        row_count: usize,
        mut target_at: impl FnMut(usize) -> Option<(ProcessInstanceKey, &'row str, bool)>,
    ) {
        if row_count == 0 && self.buttons.is_empty() {
            return;
        }
        let language = Language::current();
        let relabel = self.language.replace(language) != Some(language);
        let mut viewport = RECT::default();
        unsafe { GetClientRect(list, &mut viewport) };
        let first = top_row(list);
        let page = unsafe { SendMessageW(list, LVM_GETCOUNTPERPAGE, 0, 0) }.max(0) as usize;
        let mut previous = std::mem::take(&mut self.buttons);
        let mut next = Vec::with_capacity(page + 1);
        let mut layout_changed = false;
        for index in first..first.saturating_add(page + 1).min(row_count) {
            let Some(cell) = action_cell(list, index) else { break };
            if cell.top >= viewport.bottom {
                break;
            }
            let width = scale(50, dpi).min(cell.right - cell.left - scale(4, dpi));
            let height = cell.bottom - cell.top - scale(4, dpi);
            if width <= 0 || height <= 0 {
                break;
            }
            let Some((key, name, enabled)) = target_at(index) else { break };
            let left = cell.left + (cell.right - cell.left - width) / 2;
            let top = cell.top + (cell.bottom - cell.top - height) / 2;
            let target_rect = RECT { left, top, right: left + width, bottom: top + height };
            let mut button = if let Some(found) = previous.iter().position(|button| button.key == key) {
                if found != 0 {
                    layout_changed = true;
                }
                let button = previous.remove(found);
                if relabel {
                    let label = RowButton::label(key.pid, name);
                    unsafe { SetWindowTextW(button.hwnd, label.as_ptr()) };
                }
                button
            } else {
                layout_changed = true;
                let Some(button) = RowButton::create(list, font, index, key, name) else { break };
                button
            };
            button.row = index;
            if button.enabled != enabled {
                unsafe {
                    if !enabled && GetFocus() == button.hwnd {
                        SetFocus(list);
                    }
                    EnableWindow(button.hwnd, i32::from(enabled));
                }
                button.enabled = enabled;
            }
            if !button.visible || !rect_eq(button.rect, target_rect) {
                layout_changed = true;
                button.rect = target_rect;
            }
            next.push(button);
        }
        if layout_changed && !next.is_empty() {
            let mut hdwp = unsafe { BeginDeferWindowPos(next.len() as i32) };
            let mut insert_after = HWND_TOP;
            for button in &next {
                if hdwp.is_null() {
                    break;
                }
                let flags = SWP_NOACTIVATE | if button.visible { 0 } else { SWP_SHOWWINDOW };
                hdwp = unsafe {
                    DeferWindowPos(
                        hdwp,
                        button.hwnd,
                        insert_after,
                        button.rect.left,
                        button.rect.top,
                        button.rect.right - button.rect.left,
                        button.rect.bottom - button.rect.top,
                        flags,
                    )
                };
                insert_after = button.hwnd;
            }
            let applied = !hdwp.is_null() && unsafe { EndDeferWindowPos(hdwp) } != 0;
            if !applied {
                let mut insert_after = HWND_TOP;
                for button in &next {
                    let flags = SWP_NOACTIVATE | if button.visible { 0 } else { SWP_SHOWWINDOW };
                    unsafe {
                        SetWindowPos(
                            button.hwnd,
                            insert_after,
                            button.rect.left,
                            button.rect.top,
                            button.rect.right - button.rect.left,
                            button.rect.bottom - button.rect.top,
                            flags,
                        );
                    }
                    insert_after = button.hwnd;
                }
            }
            for button in &mut next {
                button.visible = true;
            }
        }
        self.buttons = next;
        for button in previous {
            unsafe {
                if GetFocus() == button.hwnd {
                    SetFocus(list);
                }
                DestroyWindow(button.hwnd);
            }
        }
    }

    pub(super) fn target(&self, source: HWND) -> Option<(usize, ProcessInstanceKey)> {
        self.buttons.iter().find(|button| button.hwnd == source)
            .map(|button| (button.row, button.key))
    }

    pub(super) fn set_font(&self, font: HFONT) {
        for button in &self.buttons {
            unsafe { SendMessageW(button.hwnd, WM_SETFONT, font as WPARAM, 1) };
        }
    }
}

pub(super) fn whole_rows_height(list: HWND, available: i32) -> i32 {
    let Some(cell) = action_cell(list, top_row(list)) else { return available };
    let row_height = cell.bottom - cell.top;
    let header = unsafe { SendMessageW(list, LVM_GETHEADER, 0, 0) } as HWND;
    let mut header_rect = RECT::default();
    if row_height <= 0 || header.is_null() || unsafe { GetWindowRect(header, &mut header_rect) } == 0 {
        return available;
    }
    let body_height = available - (header_rect.bottom - header_rect.top);
    if body_height < row_height {
        available
    } else {
        available - body_height % row_height
    }
}

fn top_row(list: HWND) -> usize {
    unsafe { SendMessageW(list, LVM_GETTOPINDEX, 0, 0) }.max(0) as usize
}

fn action_cell(list: HWND, row: usize) -> Option<RECT> {
    let mut rect = RECT { left: LVIR_BOUNDS as i32, top: ACTION_COLUMN, ..RECT::default() };
    let found = unsafe { SendMessageW(list, LVM_GETSUBITEMRECT, row, (&raw mut rect) as LPARAM) };
    (found != 0).then_some(rect)
}

fn rect_eq(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

struct RowButton {
    hwnd: HWND,
    row: usize,
    key: ProcessInstanceKey,
    rect: RECT,
    enabled: bool,
    visible: bool,
}

impl RowButton {
    fn label(pid: u32, name: &str) -> Vec<u16> {
        let text = match Language::current() {
            Language::English => format!("End {name} (PID {pid})"),
            Language::Chinese => format!("结束 {name}（PID {pid}）"),
        };
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn create(list: HWND, font: HFONT, row: usize, key: ProcessInstanceKey, name: &str) -> Option<Self> {
        let label = Self::label(key.pid, name);
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("Button"),
                label.as_ptr(),
                WS_CHILD | WS_TABSTOP | BS_OWNERDRAW as u32,
                0, 0, 0, 0,
                list,
                ROW_ACTION_ID as _,
                GetModuleHandleW(null()),
                null_mut(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        unsafe { SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 0) };
        Some(Self {
            hwnd,
            row,
            key,
            rect: RECT::default(),
            enabled: true,
            visible: false,
        })
    }
}

pub(super) fn forward_button_messages(list: HWND, panel: HWND) -> bool {
    unsafe { SetWindowSubclass(list, Some(list_proc), 1, panel as usize) != 0 }
}

unsafe extern "system" fn list_proc(
    list: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, id: usize, panel: usize,
) -> LRESULT {
    match message {
        WM_COMMAND | WM_DRAWITEM if wparam & 0xffff == ROW_ACTION_ID => {
            return unsafe { SendMessageW(panel as HWND, message, wparam, lparam) };
        }
        WM_NCDESTROY => {
            unsafe { RemoveWindowSubclass(list, Some(list_proc), id) };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(list, message, wparam, lparam) }
}
