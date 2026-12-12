use std::ffi::c_void;
use std::io::{self, Write};
use std::mem::size_of_val;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
};
use windows_sys::core::{PCWSTR, w};

const HOST: PCWSTR = w!("memcleaner.memcleaner-sumuzh3.workers.dev");

struct HttpHandle(*mut c_void);

impl HttpHandle {
    fn new(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(handle)) }
    }
}

impl Drop for HttpHandle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

pub fn request(path: PCWSTR, body: Option<&[u8]>, limit: usize, output: &mut dyn Write) -> io::Result<()> {
    let session = HttpHandle::new(unsafe {
        WinHttpOpen(w!("MemCleaner"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0)
    })?;
    if unsafe { WinHttpSetTimeouts(session.0, 5_000, 5_000, 5_000, 5_000) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let connection = HttpHandle::new(unsafe { WinHttpConnect(session.0, HOST, 443, 0) })?;
    let (method, expected, headers, data, length) = match body {
        Some(body) => (w!("POST"), 204, w!("Content-Type: text/plain\r\n"), body.as_ptr().cast(), body.len() as u32),
        None => (w!("GET"), 200, null(), null(), 0),
    };
    let request = HttpHandle::new(unsafe {
        WinHttpOpenRequest(connection.0, method, path, null(), null(), null(), WINHTTP_FLAG_SECURE)
    })?;
    let redirects = WINHTTP_DISABLE_REDIRECTS;
    if unsafe {
        WinHttpSetOption(request.0, WINHTTP_OPTION_DISABLE_FEATURE, (&raw const redirects).cast(), size_of_val(&redirects) as u32) == 0
            || WinHttpSendRequest(request.0, headers, if headers.is_null() { 0 } else { u32::MAX }, data, length, length, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
    } {
        return Err(io::Error::last_os_error());
    }
    let mut status = 0u32;
    let mut size = size_of_val(&status) as u32;
    if unsafe {
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(), (&raw mut status).cast(), &mut size, null_mut())
    } == 0 {
        return Err(io::Error::last_os_error());
    }
    if status != expected {
        return Err(io::Error::other(format!("HTTP {status}")));
    }
    let mut received = 0;
    let mut chunk = [0u8; 8192];
    while limit != 0 {
        let mut read = 0;
        if unsafe { WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut read) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if read == 0 {
            break;
        }
        received += read as usize;
        if received > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        output.write_all(&chunk[..read as usize])?;
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(HEX[usize::from(byte >> 4)] as char);
        result.push(HEX[usize::from(byte & 15)] as char);
    }
    result
}
