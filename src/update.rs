use crate::{config::tr, service};
use crate::tray::{SingleInstanceAcquire, SingleInstanceGuard};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::ptr::{null, null_mut};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_SHARING_VIOLATION,
    GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey,
    BCryptFinishHash, BCryptGenRandom, BCryptHashData, BCryptImportKeyPair, BCryptVerifySignature,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateEventW, EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE, MB_ICONERROR, MessageBoxW,
};
use windows_sys::core::w;

pub const INSTALL_ARG: &str = "--install-update";
pub const RESTARTED_ARG: &str = "--update-restarted";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_DOWNLOAD: usize = 25 * 1024 * 1024;
const MANIFEST_LIMIT: usize = 1024;
const PUBLIC_KEY: &[u8] = include_bytes!("../cloudflare/update-signing-public.cng");
const RUNNER: &str = "update.exe";
const MANIFEST: &str = "release.json";
const REPLACEMENT: &str = "replacement.tmp";
const BACKUP: &str = "previous.exe";

#[derive(Deserialize, Serialize)]
pub struct Release {
    pub version: String,
    size: usize,
    sha256: String,
    #[serde(default)]
    signature: String,
}

impl Release {
    fn verify_signature(&self) -> io::Result<()> {
        if parse_version(&self.version).is_none() || !(1..=MAX_DOWNLOAD).contains(&self.size)
            || !lower_hex(&self.sha256, 64) || !lower_hex(&self.signature, 128)
        {
            return Err(invalid());
        }
        let mut signature = [0u8; 64];
        for (byte, pair) in signature.iter_mut().zip(self.signature.as_bytes().chunks_exact(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).map_err(|_| invalid())?, 16)
                .map_err(|_| invalid())?;
        }
        let signed = format!("MemCleaner update v1\n{}\n{}\n{}\n", self.version, self.size, self.sha256);
        let digest = sha256(&mut signed.as_bytes(), signed.len())?;
        let mut key = null_mut();
        unsafe {
            if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, null_mut(), BCRYPT_ECCPUBLIC_BLOB,
                &mut key, PUBLIC_KEY.as_ptr(), PUBLIC_KEY.len() as u32, 0) < 0
            {
                return Err(invalid());
            }
            let status = BCryptVerifySignature(key, null(), digest.as_ptr(), digest.len() as u32,
                signature.as_ptr(), signature.len() as u32, 0);
            BCryptDestroyKey(key);
            if status < 0 {
                return Err(invalid());
            }
        }
        Ok(())
    }

    fn is_newer(&self) -> io::Result<bool> {
        Ok(parse_version(&self.version).ok_or_else(invalid)? > parse_version(VERSION).ok_or_else(invalid)?)
    }
}

pub fn check() -> io::Result<Option<Release>> {
    let mut manifest = Vec::new();
    service::request(w!("/latest.json"), None, MANIFEST_LIMIT, &mut manifest)?;
    let release: Release = serde_json::from_slice(&manifest)?;
    if !release.is_newer()? {
        return Ok(None);
    }
    release.verify_signature()?;
    Ok(Some(release))
}

pub struct PreparedUpdate {
    target: PathBuf,
    folder: PathBuf,
    token: String,
    handed_off: bool,
}

impl Drop for PreparedUpdate {
    fn drop(&mut self) {
        if !self.handed_off {
            clean_stage(&self.folder);
        }
    }
}

pub fn prepare(release: Release) -> io::Result<PreparedUpdate> {
    release.verify_signature()?;
    if !release.is_newer()? {
        return Err(invalid());
    }
    let target = std::env::current_exe()?;
    let mut id = [0u8; 16];
    if unsafe { BCryptGenRandom(null_mut(), id.as_mut_ptr(), id.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) } < 0 {
        return Err(io::Error::other("could not create update ID"));
    }
    let token = service::hex(&id);
    let folder = stage_dir(&target, &token)?;
    fs::create_dir(&folder)?;
    let staged = PreparedUpdate { target, folder, token, handed_off: false };
    let request = wide(format!("/downloads/MemCleaner-v{}-windows-x64.exe", release.version).as_ref());
    let download = staged.folder.join(REPLACEMENT);
    let mut file = OpenOptions::new().read(true).write(true).share_mode(FILE_SHARE_READ).create_new(true)
        .open(&download)?;
    service::request(request.as_ptr(), None, release.size, &mut file)?;
    file.rewind()?;
    verify_file(&mut file, &release)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&download, staged.folder.join(RUNNER))?;
    let manifest = serde_json::to_vec(&release)?;
    write_new(&staged.folder.join(MANIFEST), &mut manifest.as_slice())?;
    Ok(staged)
}

impl PreparedUpdate {
    pub fn start(mut self) -> io::Result<()> {
        let release = read_release(&self.folder)?;
        let runner = self.folder.join(RUNNER);
        let _verified_file = verified_exe(&runner, &release)?;
        let ready = event("installer", &self.token)?;
        let mut child = Command::new(&runner).arg(INSTALL_ARG).arg(&self.target)
            .arg(std::process::id().to_string()).arg(&self.token)
            .creation_flags(CREATE_NO_WINDOW).spawn()?;
        wait_ready(&mut child, &ready, 8_000)?;
        self.handed_off = true;
        Ok(())
    }
}

pub fn install(args: &[OsString]) -> io::Result<()> {
    let [target, pid, token] = args else { return Err(invalid()) };
    let target = PathBuf::from(target);
    let token = token.to_str().filter(|token| lower_hex(token, 32)).ok_or_else(invalid)?;
    let pid: u32 = pid.to_str().and_then(|pid| pid.parse().ok()).ok_or_else(invalid)?;
    let folder = stage_dir(&target, token)?;
    let runner = folder.join(RUNNER);
    if !is_stage_folder(&folder) || !std::env::current_exe()?.as_os_str().eq_ignore_ascii_case(runner.as_os_str()) {
        return Err(invalid());
    }
    let _guard = match SingleInstanceGuard::acquire("Global\\MemCleanerUpdate") {
        Ok(SingleInstanceAcquire::Acquired(guard)) => guard,
        Ok(SingleInstanceAcquire::AlreadyRunning) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(code) => return Err(io::Error::from_raw_os_error(code as i32)),
    };
    let release = read_release(&folder)?;
    if release.version != VERSION {
        return Err(invalid());
    }
    let mut verified_file = verified_exe(&runner, &release)?;
    let parent = open_parent(pid, &target)?;
    signal("installer", token)?;
    if unsafe { WaitForSingleObject(parent.0, 30_000) } != WAIT_OBJECT_0 {
        show_error(tr(w!("Close MemCleaner and try the update again."), w!("请退出 MemCleaner 后重试更新。")));
        return Err(io::ErrorKind::TimedOut.into());
    }

    let replacement = folder.join(REPLACEMENT);
    let backup = folder.join(BACKUP);
    let mut replaced = false;
    let result = (|| {
        verified_file.rewind()?;
        write_new(&replacement, &mut verified_file)?;
        write_new(&backup, &mut File::open(&target)?)?;
        replace(&replacement, &target)?;
        replaced = true;
        restart(&target, token, Some(&release))
    })();
    if let Err(error) = result {
        if replaced && let Err(rollback) = replace(&backup, &target) {
            let message = format!("{}\n{}", tr("The previous EXE is saved here.", "旧版 EXE 保存在这里。"), backup.display());
            show_error(wide(message.as_ref()).as_ptr());
            return Err(rollback);
        }
        let _ = fs::remove_file(&backup);
        show_error(tr(w!("The update failed. Your previous version is still available."), w!("更新失败，旧版本已保留。")));
        let _ = restart(&target, token, None);
        return Err(error);
    }
    let _ = fs::remove_file(&backup);
    Ok(())
}

pub fn started(token: &str) {
    if !lower_hex(token, 32) || signal("started", token).is_err() {
        return;
    }
    if let Ok(folder) = std::env::current_exe().and_then(|target| stage_dir(&target, token)) {
        let _ = thread::Builder::new().spawn(move || {
            for _ in 0..30 {
                clean_stage(&folder);
                if !folder.exists() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        });
    }
}

fn restart(target: &Path, token: &str, release: Option<&Release>) -> io::Result<()> {
    let _verified_file = release.map(|release| verified_exe(target, release)).transpose()?;
    let ready = event("started", token)?;
    let mut child = Command::new(target).args([RESTARTED_ARG, token])
        .creation_flags(CREATE_NO_WINDOW).spawn()?;
    wait_ready(&mut child, &ready, 20_000)
}

fn open_parent(pid: u32, target: &Path) -> io::Result<Handle> {
    let tray = unsafe { FindWindowExW(HWND_MESSAGE, null_mut(), w!("Static"), crate::ACTIVATION_WINDOW) };
    let mut tray_pid = 0;
    if tray.is_null() || unsafe { GetWindowThreadProcessId(tray, &mut tray_pid) } == 0 || tray_pid != pid {
        return Err(invalid());
    }
    let process = Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, 0, pid) })?;
    let mut buffer = vec![0; 32_768];
    let mut len = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !OsString::from_wide(&buffer[..len as usize]).eq_ignore_ascii_case(target.as_os_str()) {
        return Err(invalid());
    }
    Ok(process)
}

fn stage_dir(target: &Path, token: &str) -> io::Result<PathBuf> {
    if !target.is_absolute() || !lower_hex(token, 32) {
        return Err(invalid());
    }
    Ok(target.parent().ok_or_else(invalid)?.join(format!(".memcleaner-update-{token}")))
}

fn clean_stage(folder: &Path) {
    if !is_stage_folder(folder) {
        return;
    }
    for name in [RUNNER, MANIFEST, REPLACEMENT] {
        let _ = fs::remove_file(folder.join(name));
    }
    let _ = fs::remove_dir(folder);
}

fn is_stage_folder(folder: &Path) -> bool {
    fs::symlink_metadata(folder).is_ok_and(|metadata| {
        metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    })
}

fn write_new(path: &Path, source: &mut dyn Read) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    io::copy(source, &mut file)?;
    file.sync_all()
}

fn read_release(folder: &Path) -> io::Result<Release> {
    let mut bytes = Vec::new();
    File::open(folder.join(MANIFEST))?.take((MANIFEST_LIMIT + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MANIFEST_LIMIT {
        return Err(invalid());
    }
    let release: Release = serde_json::from_slice(&bytes)?;
    release.verify_signature()?;
    Ok(release)
}

fn verified_exe(path: &Path, release: &Release) -> io::Result<File> {
    let mut file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path)?;
    verify_file(&mut file, release)?;
    Ok(file)
}

fn verify_file(file: &mut File, release: &Release) -> io::Result<()> {
    if file.metadata()?.len() != release.size as u64
        || service::hex(&sha256(file, release.size)?) != release.sha256
    {
        return Err(invalid());
    }
    Ok(())
}

fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let from = wide(from.as_os_str());
    let to = wide(to.as_os_str());
    for attempt in 0..10 {
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if attempt == 9 || !matches!(error.raw_os_error().map(|value| value as u32), Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED)) {
            return Err(error);
        }
        thread::sleep(Duration::from_millis(200));
    }
    unreachable!()
}

struct Handle(HANDLE);

impl Handle {
    fn new(handle: HANDLE) -> io::Result<Self> {
        if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn event_name(phase: &str, token: &str) -> Vec<u16> {
    wide(format!("Local\\MemCleaner.Update.{phase}.{token}").as_ref())
}

fn event(phase: &str, token: &str) -> io::Result<Handle> {
    let name = event_name(phase, token);
    let event = Handle::new(unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) })?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    Ok(event)
}

fn signal(phase: &str, token: &str) -> io::Result<()> {
    let name = event_name(phase, token);
    let event = Handle::new(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) })?;
    if unsafe { SetEvent(event.0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wait_ready(child: &mut Child, event: &Handle, timeout: u32) -> io::Result<()> {
    let handles = [event.0, child.as_raw_handle()];
    if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout) } != WAIT_OBJECT_0 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("the update process did not start"));
    }
    Ok(())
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

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn sha256(source: &mut dyn Read, mut remaining: usize) -> io::Result<[u8; 32]> {
    let mut hash = null_mut();
    if unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash, null_mut(), 0, null(), 0, 0) } < 0
    {
        return Err(invalid());
    }
    let result = (|| {
        let mut buffer = [0; 8192];
        while remaining != 0 {
            let size = remaining.min(buffer.len());
            source.read_exact(&mut buffer[..size])?;
            if unsafe { BCryptHashData(hash, buffer.as_ptr(), size as u32, 0) } < 0 {
                return Err(invalid());
            }
            remaining -= size;
        }
        let mut digest = [0; 32];
        if unsafe { BCryptFinishHash(hash, digest.as_mut_ptr(), digest.len() as u32, 0) } < 0 {
            return Err(invalid());
        }
        Ok(digest)
    })();
    unsafe { BCryptDestroyHash(hash) };
    result
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid MemCleaner update")
}

fn show_error(message: windows_sys::core::PCWSTR) {
    unsafe { MessageBoxW(null_mut(), message, w!("MemCleaner"), MB_ICONERROR) };
}
