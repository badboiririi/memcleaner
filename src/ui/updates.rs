use super::confirm;
use super::popover::to_wide;
use crate::{config::tr, service};
use serde::Deserialize;
use std::cell::RefCell;
use std::ffi::OsString;
use std::fs::{OpenOptions, remove_file};
use std::io::{self, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MessageBoxW, PostMessageW, WM_APP,
};
use windows_sys::core::w;

pub(super) const UPDATE_READY: u32 = WM_APP + 4;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_DOWNLOAD: usize = 25 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    version: String,
    size: usize,
    sha256: String,
}

enum Update {
    Available(Release),
    Current,
    Downloaded,
}

#[derive(Default)]
pub(super) struct Updates(RefCell<Option<Receiver<io::Result<Update>>>>);

impl Updates {
    pub(super) fn pending(&self) -> bool {
        self.0.borrow().is_some()
    }

    pub(super) fn check(&self, owner: HWND) {
        if !self.pending() {
            self.run(owner, || {
                let release: Release = serde_json::from_slice(&service::request(w!("/latest.json"), None, 1024)?)?;
                let latest = parse_version(&release.version).ok_or(io::ErrorKind::InvalidData)?;
                let current = parse_version(VERSION).ok_or(io::ErrorKind::InvalidData)?;
                if latest <= current {
                    return Ok(Update::Current);
                }
                if !(1..=MAX_DOWNLOAD).contains(&release.size) || release.sha256.len() != 64
                    || !release.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Ok(Update::Available(release))
            });
        }
    }

    fn run(&self, owner: HWND, work: impl FnOnce() -> io::Result<Update> + Send + 'static) {
        let (sender, receiver) = mpsc::channel();
        let window = owner as usize;
        *self.0.borrow_mut() = Some(receiver);
        if thread::Builder::new().spawn(move || {
            if sender.send(work()).is_ok() {
                unsafe { PostMessageW(window as HWND, UPDATE_READY, 0, 0) };
            }
        }).is_err() {
            self.show_result(owner);
        }
    }

    pub(super) fn show_result(&self, owner: HWND) {
        let Some(receiver) = self.0.borrow_mut().take() else { return };
        let message = match receiver.try_recv() {
            Ok(Ok(Update::Available(release))) => {
                let heading = to_wide(&format!("MemCleaner {}", release.version));
                if confirm(owner, heading.as_ptr(), tr(w!("A new version is available."), w!("有新版可用。")),
                    tr(w!("Download"), w!("下载")), tr(w!("Later"), w!("稍后"))) == Some(true)
                {
                    let filename = format!("MemCleaner-v{}-windows-x64.exe", release.version);
                    match save_path(owner, &filename) {
                        Ok(Some(path)) => self.run(owner, move || download(release, &filename, path)),
                        Ok(None) => {}
                        Err(_) => show_failure(owner),
                    }
                }
                return;
            }
            Ok(Ok(Update::Current)) => tr(w!("MemCleaner is up to date."), w!("MemCleaner 已是最新版。")),
            Ok(Ok(Update::Downloaded)) => tr(
                w!("Download complete. Exit MemCleaner from the tray, then open the new EXE."),
                w!("下载完成。请从托盘退出 MemCleaner，再打开新版 EXE。"),
            ),
            _ => { show_failure(owner); return; }
        };
        unsafe { MessageBoxW(owner, message, w!("MemCleaner"), MB_ICONINFORMATION) };
    }
}

fn show_failure(owner: HWND) {
    unsafe {
        MessageBoxW(owner, tr(w!("The update could not be completed. Check your connection and choose a new filename when saving."),
            w!("更新未完成。请检查网络，保存时请选择一个新的文件名。")), w!("MemCleaner"), MB_ICONERROR);
    }
}

fn parse_version(version: &str) -> Option<[u16; 3]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if part.len() > 5 || (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn save_path(owner: HWND, filename: &str) -> io::Result<Option<PathBuf>> {
    let mut path = [0u16; 1024];
    let filename = to_wide(filename);
    path[..filename.len()].copy_from_slice(&filename);
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: w!("EXE\0*.exe\0"),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        lpstrDefExt: w!("exe"),
        lpstrInitialDir: null(),
        ..OPENFILENAMEW::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 { Ok(None) } else { Err(io::Error::other("save dialog")) };
    }
    let len = path.iter().position(|&ch| ch == 0).ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(PathBuf::from(OsString::from_wide(&path[..len]))))
}

fn download(release: Release, filename: &str, path: PathBuf) -> io::Result<Update> {
    let uri = to_wide(&format!("/downloads/{filename}"));
    let data = service::request(uri.as_ptr(), None, release.size)?;
    let mut hash = [0; 32];
    if data.len() != release.size || unsafe {
        BCryptHash(BCRYPT_SHA256_ALG_HANDLE, null(), 0, data.as_ptr(), data.len() as u32,
            hash.as_mut_ptr(), hash.len() as u32)
    } < 0 || service::hex(&hash) != release.sha256 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
    if let Err(error) = file.write_all(&data) {
        drop(file);
        let _ = remove_file(path);
        return Err(error);
    }
    Ok(Update::Downloaded)
}
