use super::{confirm, popover::to_wide};
use crate::{config::tr, update::{self, Release}};
use std::cell::RefCell;
use std::io;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MessageBoxW, PostMessageW, WM_APP,
};
use windows_sys::core::w;

pub(super) const UPDATE_READY: u32 = WM_APP + 4;

#[derive(Default)]
pub(super) struct Updates(RefCell<Option<Receiver<io::Result<Option<Release>>>>>);

impl Updates {
    pub(super) fn pending(&self) -> bool {
        self.0.borrow().is_some()
    }

    pub(super) fn check(&self, owner: HWND) {
        if self.pending() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let window = owner as usize;
        *self.0.borrow_mut() = Some(receiver);
        if thread::Builder::new().spawn(move || {
            if sender.send(update::check()).is_ok() {
                unsafe { PostMessageW(window as HWND, UPDATE_READY, 0, 0) };
            }
        }).is_err() {
            let _ = self.show_result(owner);
        }
    }

    pub(super) fn show_result(&self, owner: HWND) -> Option<Release> {
        let receiver = self.0.borrow_mut().take()?;
        let (message, icon) = match receiver.try_recv() {
            Ok(Ok(Some(release))) => {
                let heading = to_wide(&format!("MemCleaner {}", release.version));
                return (confirm(owner, heading.as_ptr(),
                    tr(w!("MemCleaner will install the update and restart."), w!("MemCleaner 将安装新版并自动重启。")),
                    tr(w!("Update now"), w!("立即更新")), tr(w!("Later"), w!("稍后"))) == Some(true))
                    .then_some(release);
            }
            Ok(Ok(None)) => (tr(w!("MemCleaner is up to date."), w!("MemCleaner 已是最新版。")), MB_ICONINFORMATION),
            _ => (tr(w!("Could not confirm the update. Please try again."), w!("无法确认更新，请稍后重试。")), MB_ICONERROR),
        };
        unsafe { MessageBoxW(owner, message, w!("MemCleaner"), icon) };
        None
    }
}
