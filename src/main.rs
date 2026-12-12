#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cleaner;
mod config;
mod model;
mod monitor;
mod panel_process;
mod runtime;
mod service;
mod telemetry;
mod tray;
mod ui;
mod update;

use crate::config::{Language, data_dir, system_taskbar_is_dark, tr};
use crate::model::{PressureLevel, format_bytes};
use crate::panel_process::{PANEL_ARG, PanelProcess, panel_options};
use crate::runtime::{RuntimeHandle, RuntimeSnapshot};
use crate::tray::{SingleInstanceAcquire, SingleInstanceGuard, TrayAction, TrayController};
use std::fs;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::process::Child;
use std::ptr::{null, null_mut};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_CANCELLED, HWND, RECT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::Ime::ImmDisableIME;
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, ChangeWindowMessageFilterEx, CreateWindowExW, DispatchMessageW,
    FindWindowExW, GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE, KillTimer, MB_ICONERROR,
    MB_ICONINFORMATION, MSG, MSGFLT_ALLOW, MessageBoxW, PostMessageW, SW_SHOWNORMAL, SetTimer,
    TranslateMessage, WM_APP, WM_TIMER,
};
use windows_sys::core::{PCWSTR, w};

const WM_RUNTIME_UPDATE: u32 = WM_APP + 1;
const WM_PANEL_EXITED: u32 = WM_APP + 2;
const WM_OPEN_PANEL: u32 = WM_APP + 3;
const SPINNER_INTERVAL_MS: u32 = 80;
const TRAY_INTERVAL_MS: u32 = 4000;
const ACTIVATION_WINDOW: PCWSTR = w!("MemFree.Activation");
const TRAY_INSTANCE: &str = "Local\\MemFreeSingleInstance";
const ELEVATION_INSTANCE: &str = "Local\\MemFreeElevation";

fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() == 2 && args[1] == cleaner::SYSTEM_CLEAN_ARG {
        std::process::exit(cleaner::run_elevated_system_clean());
    }
    Language::reload();
    if args.get(1).is_some_and(|arg| arg == update::INSTALL_ARG) {
        if cleaner::is_elevated() && let Err(error) = update::install(&args[2..]) {
            write_startup_error(&format!("update_install_failed={error}"));
        }
        return;
    }
    if args.get(1).is_some_and(|arg| arg == PANEL_ARG) {
        if let Err(error) = panel_options(&args[2..])
            .and_then(|(standalone, anchor)| ui::run_panel(standalone, anchor))
        {
            write_startup_error(&format!("panel_failed={error}"));
            std::process::exit(1);
        }
        return;
    }

    let show_on_start = args.iter().any(|arg| arg == "--show")
        || !args.iter().any(|arg| arg == "--tray");
    let update_token = match args.as_slice() {
        [_, flag, token] if flag == update::RESTARTED_ARG => token.to_str(),
        _ => None,
    };
    if !cleaner::is_elevated() {
        start_with_admin_prompt(show_on_start);
        return;
    }

    let _instance_guard = match SingleInstanceGuard::acquire(TRAY_INSTANCE) {
        Ok(SingleInstanceAcquire::Acquired(guard)) => guard,
        Ok(SingleInstanceAcquire::AlreadyRunning) | Err(ERROR_ACCESS_DENIED) => {
            show_running_instance(show_on_start);
            return;
        }
        Err(code) => {
            report_startup_error(&format!("single_instance_mutex_error={code}"), show_on_start);
            return;
        }
    };

    if unsafe { ImmDisableIME(u32::MAX) } == 0 {
        write_startup_error("tray_input_method_disable_failed");
    }
    let runtime = runtime::spawn_runtime();
    if let Err(error) = run_tray(&runtime, show_on_start, update_token) {
        report_startup_error(&error, show_on_start);
    }
    runtime.shutdown_and_wait();
}

fn start_with_admin_prompt(show_on_start: bool) {
    if SingleInstanceGuard::is_running(TRAY_INSTANCE) {
        show_running_instance(show_on_start);
        return;
    }
    let _guard = match SingleInstanceGuard::acquire(ELEVATION_INSTANCE) {
        Ok(SingleInstanceAcquire::Acquired(guard)) => guard,
        Ok(SingleInstanceAcquire::AlreadyRunning) => return,
        Err(code) => {
            report_startup_error(&format!("elevation_mutex_error={code}"), show_on_start);
            return;
        }
    };
    if SingleInstanceGuard::is_running(TRAY_INSTANCE) {
        show_running_instance(show_on_start);
        return;
    }
    if let Err(error) = relaunch_as_admin(show_on_start) {
        if error.raw_os_error() != Some(ERROR_CANCELLED as i32) {
            report_startup_error(&format!("elevation_failed={error}"), show_on_start);
        }
    }
}

fn relaunch_as_admin(show_on_start: bool) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: file.as_ptr(),
        lpParameters: if show_on_start { null() } else { w!("--tray") },
        nShow: SW_SHOWNORMAL,
        ..SHELLEXECUTEINFOW::default()
    };
    if unsafe { ShellExecuteExW(&mut launch) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn show_running_instance(open_panel: bool) {
    if open_panel && !activate_running_panel() {
        unsafe {
            MessageBoxW(
                null_mut(),
                tr(w!("Choose Open from the tray menu."), w!("请从托盘菜单选择「打开」。")),
                w!("MemCleaner"), MB_ICONINFORMATION,
            );
        }
    }
}

fn report_startup_error(message: &str, show_message: bool) {
    write_startup_error(message);
    if show_message {
        unsafe {
            MessageBoxW(
                null_mut(), tr(w!("MemCleaner failed to start."), w!("MemCleaner 启动失败。")),
                w!("MemCleaner"), MB_ICONERROR,
            )
        };
    }
}

fn activate_running_panel() -> bool {
    for _ in 0..40 {
        let window = unsafe { FindWindowExW(HWND_MESSAGE, null_mut(), w!("Static"), ACTIVATION_WINDOW) };
        if !window.is_null() {
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(window, &mut pid);
                if pid != 0 {
                    AllowSetForegroundWindow(pid);
                }
                if PostMessageW(window, WM_OPEN_PANEL, 0, 0) != 0 {
                    return true;
                }
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

fn create_activation_window() -> io::Result<HWND> {
    let window = unsafe {
        CreateWindowExW(
            0, w!("Static"), ACTIVATION_WINDOW, 0, 0, 0, 0, 0, HWND_MESSAGE, null_mut(),
            GetModuleHandleW(null()), null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    unsafe { ChangeWindowMessageFilterEx(window, WM_OPEN_PANEL, MSGFLT_ALLOW, null_mut()) };
    Ok(window)
}

fn poll_interval(panel_open: bool) -> u32 {
    if panel_open { 500 } else { TRAY_INTERVAL_MS }
}

fn run_tray(runtime: &RuntimeHandle, show_on_start: bool, update_token: Option<&str>) -> Result<(), String> {
    let activation_window = create_activation_window().map_err(|error| format!("activation_window_failed={error}"))?;
    let (mut last_version, mut snapshot) = runtime.versioned_snapshot();
    let mut taskbar_dark = system_taskbar_is_dark();
    let mut tray = TrayController::new(
        snapshot.system.physical_used_pct(),
        taskbar_dark,
    )
    .map_err(|error| format!("tray_init_failed={error}"))?;
    update_tray(&mut tray, &snapshot, taskbar_dark);
    let tray_thread = unsafe { GetCurrentThreadId() };
    runtime.set_wakeup(tray_thread, WM_RUNTIME_UPDATE);
    let mut panel = None;
    let mut prepared = None;
    if show_on_start {
        open_panel(&mut panel, runtime, tray.rect(), true, tray_thread, None);
    }

    let mut interval = poll_interval(panel.is_some());
    let mut timer = unsafe { SetTimer(null_mut(), 0, interval, None) };
    if timer == 0 {
        runtime.set_wakeup(0, 0);
        return Err(format!("tray_timer_failed={}", io::Error::last_os_error()));
    }
    if let Some(token) = update_token.filter(|_| panel.is_some()) {
        update::started(token);
    }

    let mut last_theme_check = Instant::now();
    let mut last_poll = last_theme_check;
    let mut message = MSG::default();
    let result = 'messages: loop {
        let received = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
        if received == -1 {
            break Err(format!("message_loop_failed={}", io::Error::last_os_error()));
        }
        if received == 0 {
            break Ok(());
        }
        let tick = message.hwnd.is_null() && message.message == WM_TIMER && message.wParam == timer;
        if tick && snapshot.cleaning && runtime.version() == last_version {
            tray.animate();
            if last_poll.elapsed() < Duration::from_millis(poll_interval(panel.is_some()).into()) {
                continue;
            }
        }
        if let Some(update) = runtime.take_update() {
            match update.start() {
                Ok(()) => break Ok(()),
                Err(error) => {
                    write_startup_error(&format!("update_start_failed={error}"));
                    runtime.update_failed();
                }
            }
        }

        let mut sync_state = false;

        if message.hwnd == activation_window && message.message == WM_OPEN_PANEL {
            prepared = None;
            reap_panel(&mut panel);
            open_panel(&mut panel, runtime, tray.rect(), true, tray_thread, None);
            sync_state = true;
        } else if tick {
            prepared = None;
            last_poll = Instant::now();
            reap_panel(&mut panel);
            sync_state = true;
        } else if message.hwnd.is_null() && message.message == WM_RUNTIME_UPDATE {
            sync_state = true;
        } else if message.hwnd.is_null() && message.message == WM_PANEL_EXITED {
            reap_panel(&mut panel);
        } else {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }

        if let Some(action) = tray.action(&message, snapshot.can_clean()) {
            reap_panel(&mut panel);
            let pending = prepared.take();
            match action {
                TrayAction::PreparePopover(rect) => {
                    if panel.is_none() && !snapshot.cleaning {
                        prepared = PanelProcess::launch(Some(rect), false).ok();
                    }
                }
                TrayAction::TogglePopover(rect) => {
                    if let Some(open) = panel.as_mut().filter(|open| !open.is_closing()) {
                        open.close();
                    } else {
                        open_panel(
                            &mut panel,
                            runtime,
                            Some(rect),
                            false,
                            tray_thread,
                            pending,
                        );
                    }
                }
                TrayAction::OpenPopover => {
                    open_panel(&mut panel, runtime, tray.rect(), false, tray_thread, None);
                }
                TrayAction::SystemClean => {
                    runtime.request_system_clean();
                }
                TrayAction::Quit => break 'messages Ok(()),
            }
            sync_state = true;
        }

        let theme_due = tick && last_theme_check.elapsed() >= Duration::from_millis(TRAY_INTERVAL_MS.into());
        if theme_due {
            taskbar_dark = system_taskbar_is_dark();
            last_theme_check = Instant::now();
        }

        if sync_state {
            let version = runtime.version();
            if version != last_version || theme_due {
                let (current_version, current_snapshot) = runtime.versioned_snapshot();
                snapshot = current_snapshot;
                update_tray(&mut tray, &snapshot, taskbar_dark);
                last_version = current_version;
            }
            if let Some(open) = panel.as_mut() {
                open.publish(last_version, &snapshot);
            }
        }

        let next_interval = if snapshot.cleaning {
            SPINNER_INTERVAL_MS
        } else {
            poll_interval(panel.is_some() || prepared.is_some())
        };
        if next_interval != interval {
            let next_timer = unsafe { SetTimer(null_mut(), timer, next_interval, None) };
            if next_timer == 0 {
                break Err(format!("tray_timer_failed={}", io::Error::last_os_error()));
            }
            timer = next_timer;
            interval = next_interval;
        }
    };

    runtime.set_wakeup(0, 0);
    unsafe { KillTimer(null_mut(), timer) };
    result
}

fn reap_panel(panel: &mut Option<PanelProcess>) {
    let Some(open) = panel.as_mut() else {
        return;
    };
    let finished = match open.try_wait() {
        Ok(None) => false,
        Ok(Some(status)) => {
            if !status.success() {
                write_startup_error(&format!("panel_exit={status}"));
            }
            true
        }
        Err(error) => {
            write_startup_error(&format!("panel_wait_failed={error}"));
            true
        }
    };
    if finished {
        *panel = None;
    }
}

fn open_panel(
    panel: &mut Option<PanelProcess>,
    runtime: &RuntimeHandle,
    anchor: Option<RECT>,
    standalone: bool,
    tray_thread: u32,
    prepared: Option<Child>,
) {
    if let Some(open) = panel.as_ref().filter(|open| !open.is_closing()) {
        open.focus();
        return;
    }
    *panel = None;
    let launch = if let Some(mut child) = prepared && matches!(child.try_wait(), Ok(None)) {
        Ok(child)
    } else {
        PanelProcess::launch(anchor, standalone)
    };
    match launch.and_then(|child| PanelProcess::connect(child, runtime, tray_thread, WM_PANEL_EXITED)) {
        Ok(open) => {
            *panel = Some(open);
        }
        Err(error) => {
            write_startup_error(&format!("panel_open_failed={error}"));
        }
    }
}

fn update_tray(tray: &mut TrayController, snapshot: &RuntimeSnapshot, dark: bool) {
    let system = &snapshot.system;
    let (pct, mut tooltip) = if snapshot.system_sample_ok {
        let pct = system.physical_used_pct();
        let pressure = match system.pressure() {
            PressureLevel::Normal => tr("Normal", "正常"),
            PressureLevel::Elevated => tr("Elevated", "偏紧"),
            PressureLevel::High => tr("High", "高压"),
        };
        let detail = if snapshot.cleaning {
            tr("Cleaning…", "正在清理…").to_string()
        } else {
            format!("{} {}", tr("Available", "可用"), format_bytes(system.physical_available_bytes))
        };
        (pct, format!("MemCleaner · {pct}% ({pressure}) · {detail}"))
    } else if snapshot.cleaning {
        (0, tr("MemCleaner · Cleaning…", "MemCleaner · 正在清理…").to_string())
    } else {
        (0, tr("MemCleaner · Memory data unavailable", "MemCleaner · 内存采集不可用").to_string())
    };
    if !snapshot.cleaning && let Some(feedback) = snapshot.feedback.as_ref().filter(|f| f.show_in_tray) {
        tooltip.push('\n');
        tooltip.push_str(feedback.text());
    }
    tray.update(pct, dark, &tooltip, snapshot.cleaning);
}

fn write_startup_error(message: &str) {
    let dir = data_dir();
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join("startup_error.log"), message);
}
