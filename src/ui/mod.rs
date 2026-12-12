mod about;
mod dialog;
mod paint;
mod popover;
mod row_actions;
mod sampler;
mod settings;
mod updates;

use crate::config::tr;
use crate::panel_process::{read_messages, stop_window_flash, write_messages};
use crate::runtime::RuntimeSnapshot;
use popover::{Popover, SNAPSHOT_READY, window_proc};
use sampler::ProcessSampler;
use std::ffi::c_void;
use std::io;
use std::mem::{size_of, transmute};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use windows_sys::Win32::Foundation::{FreeLibrary, HINSTANCE, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_WINDOW, GetMonitorInfoW, HBRUSH, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFO, MonitorFromRect, MonitorFromWindow, RDW_ALLCHILDREN, RDW_UPDATENOW, RedrawWindow,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Controls::{
    ICC_LINK_CLASS, ICC_LISTVIEW_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TDF_ALLOW_DIALOG_CANCELLATION, TaskDialogIndirect,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, GetMessageW, GetSystemMetrics, IDC_ARROW, IDNO, IDYES, IsDialogMessageW,
    LoadCursorW, LoadIconW, MSG, PostMessageW, RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage,
    WM_CLOSE, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
    WS_SYSMENU,
};
use windows_sys::core::{PCWSTR, w};

pub(crate) const CLASS_NAME: PCWSTR = w!("MemFreePanel");
const PANEL_WIDTH: i32 = 320;
const PANEL_HEIGHT: i32 = 540;

pub fn run_panel(standalone: bool, anchor: Option<RECT>) -> io::Result<()> {
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        return Err(io::Error::last_os_error());
    }
    register_panel_class(instance)?;

    let mut updates = read_messages::<RuntimeSnapshot>(io::stdin());
    let Some(initial) = updates.next().transpose()? else {
        if standalone {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "panel initial snapshot unavailable"));
        }
        return Ok(());
    };
    let sampler = ProcessSampler::start(initial.tray_pid, initial.cleaning || initial.clean_pending)?;
    let (commands, outgoing) = mpsc::channel();
    let work = monitor_work_area(anchor.as_ref());
    let style = WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    let ex_style = if standalone { WS_EX_APPWINDOW } else { WS_EX_TOOLWINDOW };
    let panel = Rc::new(Popover::new(commands, sampler));
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            CLASS_NAME,
            w!("MemCleaner"),
            style,
            work.left,
            work.top,
            PANEL_WIDTH,
            PANEL_HEIGHT,
            null_mut(),
            null_mut(),
            instance,
            (&raw const panel).cast(),
        )
    };
    if hwnd.is_null() {
        return Err(io::Error::last_os_error());
    }
    panel.set_dwm_frame(apply_window_frame(hwnd));
    let mut command_writer = None;
    let result = (|| {
        place_panel(hwnd, anchor, work)?;
        panel.create_controls(instance)?;
        panel.apply_initial(&initial);
        drop(initial);
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            if SetForegroundWindow(hwnd) == 0 {
                stop_window_flash(hwnd);
            }
            RedrawWindow(hwnd, null(), null_mut(), RDW_ALLCHILDREN | RDW_UPDATENOW);
        }
        let window = hwnd as usize;
        let pending = panel.pending_snapshots();
        thread::Builder::new().name("memfree-panel-receiver".into()).spawn(move || {
            let window = window as HWND;
            for snapshot in updates.map_while(Result::ok) {
                let Ok(mut pending) = pending.lock() else { break };
                let notify = pending.replace(snapshot).is_none();
                drop(pending);
                if notify && unsafe { PostMessageW(window, SNAPSHOT_READY, 0, 0) } == 0 {
                    break;
                }
            }
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        })?;
        command_writer = Some(thread::Builder::new().name("memfree-panel-sender".into()).spawn(move || {
            let _ = write_messages(io::stdout().lock(), outgoing);
        })?);
        panel_message_loop(&panel)
    })();
    panel.stop_sampler();
    panel.close();
    let sampler_worker = panel.take_sampler_worker();
    drop(panel);
    if let Some(command_writer) = command_writer {
        let _ = command_writer.join();
    }
    if let Some(sampler_worker) = sampler_worker {
        let _ = sampler_worker.join();
    }
    result
}

fn panel_message_loop(panel: &Popover) -> io::Result<()> {
    let hwnd = panel.hwnd();
    panel.ask_install_stats();
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
            -1 => return Err(io::Error::last_os_error()),
            0 => return Ok(()),
            _ => {}
        }
        if !panel.handle_list_enter(&message) && unsafe { IsDialogMessageW(hwnd, &message) } == 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

fn confirm(owner: HWND, heading: PCWSTR, content: PCWSTR, yes: PCWSTR, no: PCWSTR) -> Option<bool> {
    let buttons = [
        TASKDIALOG_BUTTON { nButtonID: IDYES, pszButtonText: yes },
        TASKDIALOG_BUTTON { nButtonID: IDNO, pszButtonText: no },
    ];
    let dialog = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION,
        pszWindowTitle: w!("MemCleaner"),
        pszMainInstruction: heading,
        pszContent: content,
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: IDNO,
        ..TASKDIALOGCONFIG::default()
    };
    let mut choice = IDNO;
    (unsafe { TaskDialogIndirect(&dialog, &mut choice, null_mut(), null_mut()) } >= 0)
        .then_some(choice == IDYES)
}

fn register_panel_class(instance: HINSTANCE) -> io::Result<()> {
    let controls = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES | ICC_LINK_CLASS,
    };
    if unsafe { InitCommonControlsEx(&controls) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hIcon: unsafe { LoadIconW(instance, 1 as PCWSTR) },
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_WINDOW + 1) as usize as HBRUSH,
        lpszClassName: CLASS_NAME,
        ..WNDCLASSW::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn monitor_work_area(anchor: Option<&RECT>) -> RECT {
    let monitor = unsafe {
        match anchor {
            Some(rect) => MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST),
            None => MonitorFromWindow(null_mut(), MONITOR_DEFAULTTOPRIMARY),
        }
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        return info.rcWork;
    }
    RECT {
        left: 0,
        top: 0,
        right: unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1),
        bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1),
    }
}

fn place_panel(hwnd: HWND, anchor: Option<RECT>, work: RECT) -> io::Result<()> {
    let dpi = window_dpi(hwnd);

    let available_width = work.right - work.left;
    let available_height = work.bottom - work.top;
    let margin = scale(10, dpi).min(available_width / 4).min(available_height / 4);
    let width = scale(PANEL_WIDTH, dpi).min(available_width - 2 * margin);
    let height = scale(PANEL_HEIGHT, dpi).min(available_height - 2 * margin);
    let min_x = work.left + margin;
    let max_x = work.right - margin - width;
    let x = anchor.map_or(max_x, |rect| {
        (rect.left + (rect.right - rect.left - width) / 2).clamp(min_x, max_x)
    });
    let y = if anchor.is_some_and(|rect| rect.top < work.top + available_height / 2) {
        work.top + margin
    } else {
        work.bottom - margin - height
    };
    if unsafe { SetWindowPos(hwnd, null_mut(), x, y, width, height, SWP_NOACTIVATE | SWP_NOZORDER) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn apply_window_frame(hwnd: HWND) -> bool {
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWCP_ROUND: u32 = 2;
    const WINDOW_BORDER_COLOR: u32 = 0x00E4_DFDC;

    type DwmSetWindowAttribute = unsafe extern "system" fn(HWND, u32, *const c_void, u32) -> i32;

    let module = unsafe { LoadLibraryW(w!("dwmapi.dll")) };
    if module.is_null() {
        return false;
    }
    let applied = (|| {
        let address = unsafe { GetProcAddress(module, b"DwmSetWindowAttribute\0".as_ptr()) }?;
        let set_attribute: DwmSetWindowAttribute = unsafe { transmute(address) };
        let corner = DWMWCP_ROUND;
        let border = WINDOW_BORDER_COLOR;
        let rounded = unsafe {
            set_attribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner).cast(),
                size_of::<u32>() as u32,
            )
        } >= 0;
        let bordered = unsafe {
            set_attribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const border).cast(),
                size_of::<u32>() as u32,
            )
        } >= 0;
        Some(rounded && bordered)
    })()
    .unwrap_or(false);
    unsafe { FreeLibrary(module) };
    applied
}

fn window_dpi(hwnd: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 96 } else { dpi }
}

fn scale(value: i32, dpi: u32) -> i32 {
    (value * dpi as i32 + 48) / 96
}
