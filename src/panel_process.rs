use crate::runtime::{PanelCommand, RuntimeHandle, RuntimeSnapshot};
use crate::ui::CLASS_NAME;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::thread;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FLASHW_STOP, FLASHWINFO, FindWindowExW, FlashWindowEx,
    GetLastActivePopup, GetWindowThreadProcessId, IsWindowVisible, PostThreadMessageW,
    SetForegroundWindow,
};

pub const PANEL_ARG: &str = "--panel";

pub struct PanelProcess {
    child: Child,
    runtime: RuntimeHandle,
    session: u64,
    updates: Option<SyncSender<RuntimeSnapshot>>,
    exiting: Arc<AtomicBool>,
    sent_version: u64,
}

impl PanelProcess {
    pub fn launch(anchor: Option<RECT>, standalone: bool) -> io::Result<Child> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(PANEL_ARG).arg(if standalone { "show" } else { "tray" });
        if let Some(rect) = anchor.filter(|rect| rect.left < rect.right && rect.top < rect.bottom) {
            command.args([rect.left, rect.top, rect.right, rect.bottom].map(|coordinate| coordinate.to_string()));
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
    }

    pub fn connect(
        child: Child,
        runtime: &RuntimeHandle,
        notify_thread: u32,
        exit_message: u32,
    ) -> io::Result<Self> {
        let pid = child.id();
        let session = runtime.attach_panel(pid);
        let (updates, pending) = mpsc::sync_channel(1);
        let exiting = Arc::new(AtomicBool::new(false));
        let (initial_version, initial_snapshot) = runtime.versioned_snapshot();
        let mut panel = Self {
            child,
            runtime: runtime.clone(),
            session,
            updates: Some(updates),
            exiting: exiting.clone(),
            sent_version: initial_version,
        };
        unsafe { AllowSetForegroundWindow(pid) };

        let input = panel.child.stdin.take().ok_or_else(|| io::Error::other("panel stdin unavailable"))?;
        let output = panel.child.stdout.take().ok_or_else(|| io::Error::other("panel stdout unavailable"))?;
        thread::Builder::new().name("memfree-panel-updates".into()).spawn(move || {
            let _ = write_messages(input, std::iter::once(initial_snapshot).chain(pending));
        })?;
        let reader_runtime = runtime.clone();
        thread::Builder::new().name("memfree-panel-commands".into()).spawn(move || {
            for command in read_messages::<PanelCommand>(output).map_while(Result::ok) {
                reader_runtime.send_panel(session, command);
            }
            exiting.store(true, Ordering::Release);
            if notify_thread != 0 {
                unsafe { PostThreadMessageW(notify_thread, exit_message, 0, 0) };
            }
        })?;
        Ok(panel)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    pub fn is_closing(&self) -> bool {
        self.updates.is_none() || self.exiting.load(Ordering::Acquire)
    }

    pub fn close(&mut self) {
        self.updates = None;
    }

    pub fn focus(&self) {
        focus_panel_window(self.pid());
    }

    pub fn publish(&mut self, version: u64, snapshot: &RuntimeSnapshot) {
        if self.sent_version == version || self.exiting.load(Ordering::Acquire) {
            return;
        }
        if let Some(updates) = &self.updates {
            match updates.try_send(snapshot.clone()) {
                Ok(()) => self.sent_version = version,
                Err(TrySendError::Full(_)) => {}
                Err(TrySendError::Disconnected(_)) => self.close(),
            }
        }
    }
}

impl Drop for PanelProcess {
    fn drop(&mut self) {
        self.close();
        if matches!(self.child.try_wait(), Ok(None)) && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
        self.runtime.clear_panel_pid(self.session);
    }
}

pub fn find_panel_window(pid: u32) -> HWND {
    if pid == 0 {
        return null_mut();
    }
    let mut window = null_mut();
    loop {
        window = unsafe { FindWindowExW(null_mut(), window, CLASS_NAME, null()) };
        if window.is_null() {
            return null_mut();
        }
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, &mut owner) };
        if owner == pid {
            return window;
        }
    }
}

pub fn focus_panel_window(pid: u32) {
    let window = find_panel_window(pid);
    if !window.is_null() && unsafe { IsWindowVisible(window) } != 0 {
        unsafe {
            let popup = GetLastActivePopup(window);
            let target = if IsWindowVisible(popup) != 0 { popup } else { window };
            AllowSetForegroundWindow(pid);
            if SetForegroundWindow(target) == 0 {
                stop_window_flash(target);
            }
        }
    }
}

pub fn stop_window_flash(hwnd: HWND) {
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd,
        dwFlags: FLASHW_STOP,
        uCount: 0,
        dwTimeout: 0,
    };
    unsafe { FlashWindowEx(&info) };
}

pub fn panel_options(args: &[OsString]) -> io::Result<(bool, Option<RECT>)> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid panel arguments");
    let standalone = match args.first().and_then(|arg| arg.to_str()) {
        Some("show") => true,
        Some("tray") => false,
        _ => return Err(invalid()),
    };
    match &args[1..] {
        [] => Ok((standalone, None)),
        [left, top, right, bottom] => {
            let coordinate = |arg: &OsString| arg.to_str().and_then(|value| value.parse::<i32>().ok()).ok_or_else(invalid);
            let anchor = RECT {
                left: coordinate(left)?,
                top: coordinate(top)?,
                right: coordinate(right)?,
                bottom: coordinate(bottom)?,
            };
            if anchor.left >= anchor.right || anchor.top >= anchor.bottom {
                return Err(invalid());
            }
            Ok((standalone, Some(anchor)))
        }
        _ => Err(invalid()),
    }
}

pub fn read_messages<T: DeserializeOwned>(source: impl Read) -> impl Iterator<Item = io::Result<T>> {
    let mut reader = BufReader::new(source);
    let mut line = Vec::new();
    std::iter::from_fn(move || loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return None,
            Ok(_) if line.iter().all(u8::is_ascii_whitespace) => continue,
            Ok(_) => return Some(serde_json::from_slice(&line).map_err(Into::into)),
            Err(error) => return Some(Err(error)),
        }
    })
}

pub fn write_messages<T: Serialize>(target: impl Write, messages: impl IntoIterator<Item = T>) -> io::Result<()> {
    let mut writer = BufWriter::new(target);
    let writer: &mut dyn Write = &mut writer;
    for message in messages {
        serde_json::to_writer(&mut *writer, &message)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    Ok(())
}
