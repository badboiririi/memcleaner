use crate::config::Language;
use crate::model::PressureLevel;
use std::f32::consts::TAU;
use std::io;
use std::mem::{replace, size_of};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM,
    LRESULT, POINT, RECT, S_OK, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CW_USEDEFAULT, ChangeWindowMessageFilterEx, CreateIcon, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, EnableMenuItem,
    GetCursorPos, HICON, HMENU, MF_DISABLED, MF_ENABLED, MF_SEPARATOR, MF_STRING, MSG,
    MSGFLT_ALLOW, PostMessageW, PostThreadMessageW, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TrackPopupMenu, WM_APP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_OVERLAPPED,
};
use windows_sys::core::{PCWSTR, w};

const ICON_SIZE: usize = 32;
const SPINNER_FRAMES: u8 = 12;
const TRAY_ICON_ID: u32 = 2;
const TRAY_WINDOW_CLASS: PCWSTR = w!("tray_icon_app");
const WM_TRAY_ICON: u32 = WM_APP + 4;
const WM_TRAY_LEFT_CLICK: u32 = WM_APP + 5;
const WM_TRAY_RIGHT_CLICK: u32 = WM_APP + 6;
const WM_TRAY_LEFT_DOWN: u32 = WM_APP + 7;
const OPEN: i32 = 1;
const CLEAN: i32 = 2;
const QUIT: i32 = 3;
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static RESTORE_TRAY_ICON: AtomicBool = AtomicBool::new(false);

pub enum TrayAction {
    PreparePopover(RECT),
    TogglePopover(RECT),
    OpenPopover,
    SystemClean,
    Quit,
}

pub enum SingleInstanceAcquire {
    Acquired(SingleInstanceGuard),
    AlreadyRunning,
}

pub struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    pub fn is_running(name: &str) -> bool {
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let handle = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
        if handle.is_null() {
            return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
        }
        unsafe { CloseHandle(handle) };
        true
    }

    pub fn acquire(name: &str) -> Result<SingleInstanceAcquire, u32> {
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return Err(unsafe { GetLastError() });
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            return Ok(SingleInstanceAcquire::AlreadyRunning);
        }
        Ok(SingleInstanceAcquire::Acquired(Self(handle)))
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub struct TrayController {
    icon: NOTIFYICONDATAW,
    menu: HMENU,
    language: Language,
    last_icon: (u8, bool),
    spinner: Option<u8>,
    last_tooltip: String,
}

impl TrayController {
    pub fn new(initial_pct: u8, initial_dark: bool) -> io::Result<Self> {
        let mut tray = Self {
            icon: NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: create_tray_window()?,
                uID: TRAY_ICON_ID,
                uCallbackMessage: WM_TRAY_ICON,
                ..NOTIFYICONDATAW::default()
            },
            menu: null_mut(),
            language: Language::current(),
            last_icon: (initial_pct, initial_dark),
            spinner: None,
            last_tooltip: String::new(),
        };
        tray.menu = create_tray_menu(tray.language)?;
        tray.icon.hIcon = render_icon(initial_pct, initial_dark, None)?;
        tray.set_tooltip(&format!("MemCleaner · {initial_pct}%"));
        tray.register_icon();
        Ok(tray)
    }

    pub fn update(&mut self, pct: u8, dark: bool, tooltip: &str, cleaning: bool) {
        let language = Language::current();
        if language != self.language && let Ok(menu) = create_tray_menu(language) {
            unsafe { DestroyMenu(replace(&mut self.menu, menu)) };
            self.language = language;
        }
        self.publish(pct, dark, cleaning.then_some(self.spinner.unwrap_or(0)), Some(tooltip));
    }

    pub fn animate(&mut self) {
        let Some(frame) = self.spinner else { return };
        let (pct, dark) = self.last_icon;
        self.publish(pct, dark, Some((frame + 1) % SPINNER_FRAMES), None);
    }

    fn publish(&mut self, pct: u8, dark: bool, frame: Option<u8>, tooltip: Option<&str>) {
        let mut previous = null_mut();
        if (self.last_icon != (pct, dark) || self.spinner != frame)
            && let Ok(icon) = render_icon(pct, dark, frame)
        {
            previous = replace(&mut self.icon.hIcon, icon);
            self.last_icon = (pct, dark);
            self.spinner = frame;
            self.icon.uFlags |= NIF_ICON;
        }
        if let Some(tooltip) = tooltip && self.last_tooltip != tooltip {
            self.set_tooltip(tooltip);
            self.icon.uFlags |= NIF_TIP;
        }
        self.notify(NIM_MODIFY);
        if !previous.is_null() {
            unsafe { DestroyIcon(previous) };
        }
    }

    pub fn rect(&self) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.icon.hWnd,
            uID: TRAY_ICON_ID,
            ..NOTIFYICONIDENTIFIER::default()
        };
        let mut rect = RECT::default();
        (unsafe { Shell_NotifyIconGetRect(&id, &mut rect) } == S_OK).then_some(rect)
    }

    pub fn action(&mut self, message: &MSG, can_clean: bool) -> Option<TrayAction> {
        if RESTORE_TRAY_ICON.swap(false, Ordering::Relaxed) {
            self.register_icon();
        }
        if !message.hwnd.is_null() {
            return None;
        }
        match message.message {
            WM_TRAY_LEFT_DOWN => self.rect().map(TrayAction::PreparePopover),
            WM_TRAY_LEFT_CLICK => self.rect().map(TrayAction::TogglePopover),
            WM_TRAY_RIGHT_CLICK => {
                self.rect()?;
                let flags = if can_clean { MF_ENABLED } else { MF_DISABLED };
                unsafe { EnableMenuItem(self.menu, CLEAN as u32, flags) };
                self.show_menu(message.wParam as i32, message.lParam as i32)
            }
            _ => None,
        }
    }

    fn set_tooltip(&mut self, tooltip: &str) {
        self.last_tooltip.clear();
        self.last_tooltip.push_str(tooltip);
        self.icon.szTip.fill(0);
        let limit = self.icon.szTip.len() - 1;
        for (unit, value) in self.icon.szTip[..limit].iter_mut().zip(tooltip.encode_utf16()) {
            *unit = value;
        }
    }

    fn register_icon(&mut self) {
        self.icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        self.notify(NIM_ADD);
    }

    fn notify(&mut self, action: u32) {
        if self.icon.uFlags != 0 && unsafe { Shell_NotifyIconW(action, &self.icon) } != 0 {
            self.icon.uFlags = 0;
        }
    }

    fn show_menu(&self, x: i32, y: i32) -> Option<TrayAction> {
        let window = self.icon.hWnd;
        let command = unsafe {
            SetForegroundWindow(window);
            let command = TrackPopupMenu(
                self.menu, TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_NONOTIFY | TPM_RETURNCMD,
                x, y, 0, window, null(),
            );
            PostMessageW(window, WM_NULL, 0, 0);
            command
        };
        match command {
            OPEN => Some(TrayAction::OpenPopover),
            CLEAN => Some(TrayAction::SystemClean),
            QUIT => Some(TrayAction::Quit),
            _ => None,
        }
    }
}

impl Drop for TrayController {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.icon);
            DestroyWindow(self.icon.hWnd);
            if !self.icon.hIcon.is_null() {
                DestroyIcon(self.icon.hIcon);
            }
            if !self.menu.is_null() {
                DestroyMenu(self.menu);
            }
        }
    }
}

fn create_tray_window() -> io::Result<HWND> {
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if taskbar_created == 0 {
        return Err(io::Error::last_os_error());
    }
    TASKBAR_CREATED.store(taskbar_created, Ordering::Relaxed);
    let instance = unsafe { GetModuleHandleW(null()) };
    let class = WNDCLASSW {
        lpfnWndProc: Some(tray_window_proc),
        hInstance: instance,
        lpszClassName: TRAY_WINDOW_CLASS,
        ..WNDCLASSW::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            TRAY_WINDOW_CLASS, null(), WS_OVERLAPPED, CW_USEDEFAULT, 0, CW_USEDEFAULT, 0,
            null_mut(), null_mut(), instance, null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    unsafe { ChangeWindowMessageFilterEx(window, taskbar_created, MSGFLT_ALLOW, null_mut()) };
    Ok(window)
}

unsafe extern "system" fn tray_window_proc(
    window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM,
) -> LRESULT {
    if message == WM_TRAY_ICON && wparam == TRAY_ICON_ID as usize {
        let click = match lparam as u32 {
            WM_LBUTTONDOWN => WM_TRAY_LEFT_DOWN,
            WM_LBUTTONUP => WM_TRAY_LEFT_CLICK,
            WM_RBUTTONUP => WM_TRAY_RIGHT_CLICK,
            _ => return 0,
        };
        let mut cursor = POINT::default();
        if click != WM_TRAY_RIGHT_CLICK || unsafe { GetCursorPos(&mut cursor) } != 0 {
            unsafe { PostThreadMessageW(GetCurrentThreadId(), click, cursor.x as usize, cursor.y as isize) };
        }
        return 0;
    }
    if message == TASKBAR_CREATED.load(Ordering::Relaxed) {
        RESTORE_TRAY_ICON.store(true, Ordering::Relaxed);
        unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, 0, 0) };
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn create_tray_menu(language: Language) -> io::Result<HMENU> {
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return Err(io::Error::last_os_error());
    }
    let added = unsafe {
        AppendMenuW(menu, MF_STRING, OPEN as usize, language.choose(w!("Open"), w!("打开"))) != 0
            && AppendMenuW(menu, MF_STRING, CLEAN as usize, language.choose(w!("Clean"), w!("清理"))) != 0
            && AppendMenuW(menu, MF_SEPARATOR, 0, null()) != 0
            && AppendMenuW(menu, MF_STRING, QUIT as usize, language.choose(w!("Exit"), w!("退出"))) != 0
    };
    if !added {
        let error = io::Error::last_os_error();
        unsafe { DestroyMenu(menu) };
        return Err(error);
    }
    Ok(menu)
}

fn render_icon(pct: u8, dark_taskbar: bool, frame: Option<u8>) -> io::Result<HICON> {
    let clamped = pct.min(100);
    let (bg, border, fg, bar_fill, track) = match (PressureLevel::from_percent(clamped), dark_taskbar) {
        (PressureLevel::High, true) => (
            [0xDCu8, 0x26, 0x26, 0xFF],
            [0xEFu8, 0x44, 0x44, 0xFF],
            [0xFFu8, 0xFF, 0xFF, 0xFF],
            [0xFFu8, 0xFF, 0xFF, 0xEE],
            [0xFFu8, 0xFF, 0xFF, 0x48],
        ),
        (PressureLevel::High, false) => (
            [0xDCu8, 0x26, 0x26, 0xFF],
            [0xB9u8, 0x1C, 0x1C, 0xFF],
            [0xFFu8, 0xFF, 0xFF, 0xFF],
            [0xFFu8, 0xFF, 0xFF, 0xEE],
            [0xFFu8, 0xFF, 0xFF, 0x48],
        ),
        (PressureLevel::Elevated, true) => (
            [0x36u8, 0x28, 0x10, 0xF5],
            [0xF5u8, 0x9E, 0x0B, 0xCC],
            [0xFDu8, 0xE6, 0x8A, 0xFF],
            [0xF5u8, 0x9E, 0x0B, 0xFF],
            [0xF5u8, 0x9E, 0x0B, 0x40],
        ),
        (PressureLevel::Elevated, false) => (
            [0xFEu8, 0xF3, 0xC7, 0xFA],
            [0xD9u8, 0x77, 0x06, 0xCC],
            [0x92u8, 0x40, 0x0E, 0xFF],
            [0xD9u8, 0x77, 0x06, 0xFF],
            [0xD9u8, 0x77, 0x06, 0x38],
        ),
        (PressureLevel::Normal, true) => (
            [0x25u8, 0x24, 0x20, 0xEE],
            [0x22u8, 0xC5, 0x5E, 0x88],
            [0xF3u8, 0xF1, 0xEC, 0xFF],
            [0x22u8, 0xC5, 0x5E, 0xFF],
            [0x22u8, 0xC5, 0x5E, 0x38],
        ),
        (PressureLevel::Normal, false) => (
            [0xF3u8, 0xF1, 0xEC, 0xF5],
            [0x16u8, 0xA3, 0x4A, 0x78],
            [0x25u8, 0x24, 0x20, 0xFF],
            [0x16u8, 0xA3, 0x4A, 0xFF],
            [0x16u8, 0xA3, 0x4A, 0x28],
        ),
    };

    let mut rgba = [0u8; ICON_SIZE * ICON_SIZE * 4];
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let corner_dist =
                rounded_box_sdf(x as f32 + 0.5, y as f32 + 0.5, 16.0, 16.0, 14.5, 6.0);
            if corner_dist <= 0.0 {
                put_pixel(&mut rgba, x, y, if corner_dist > -1.3 { border } else { bg });
            }
        }
    }

    match frame {
        Some(frame) => draw_spinner(&mut rgba, frame, fg, track),
        None => draw_percentage(&mut rgba, clamped, fg, bar_fill, track),
    }

    let mut mask = [0u8; ICON_SIZE * ICON_SIZE];
    for (pixel, opacity) in rgba.chunks_exact_mut(4).zip(&mut mask) {
        pixel.swap(0, 2);
        *opacity = pixel[3].wrapping_sub(u8::MAX);
    }
    let icon = unsafe {
        CreateIcon(null_mut(), ICON_SIZE as i32, ICON_SIZE as i32, 1, 32, mask.as_ptr(), rgba.as_ptr())
    };
    if icon.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(icon)
}

fn draw_percentage(rgba: &mut [u8], pct: u8, fg: [u8; 4], bar_fill: [u8; 4], track: [u8; 4]) {
    let bar_x0 = 5usize;
    let bar_x1 = 27usize;
    let bar_w = bar_x1 - bar_x0;
    let fill_w = ((bar_w as f32) * (pct as f32 / 100.0)).round() as usize;
    for y in 24..27 {
        for x in bar_x0..bar_x1 {
            let color = if x - bar_x0 < fill_w { bar_fill } else { track };
            blend_pixel(rgba, x, y, color);
        }
    }

    if pct == 100 {
        draw_digit_3x5(rgba, 1, 5, 8, 2, fg);
        draw_digit_3x5(rgba, 0, 13, 8, 2, fg);
        draw_digit_3x5(rgba, 0, 21, 8, 2, fg);
    } else if pct >= 10 {
        draw_digit_5x7(rgba, pct / 10, 5, 7, 2, fg);
        draw_digit_5x7(rgba, pct % 10, 17, 7, 2, fg);
    } else {
        draw_digit_5x7(rgba, pct, 11, 7, 2, fg);
    }
}

fn draw_spinner(rgba: &mut [u8], frame: u8, fg: [u8; 4], track: [u8; 4]) {
    const RADIUS: f32 = 9.5;
    const THICKNESS: f32 = 1.25;
    const ARC: f32 = 0.72;
    debug_assert!(frame < SPINNER_FRAMES);
    let start = frame as f32 / SPINNER_FRAMES as f32 * TAU;
    for y in 0..ICON_SIZE {
        for x in 0..ICON_SIZE {
            let dx = x as f32 + 0.5 - 16.0;
            let dy = y as f32 + 0.5 - 16.0;
            let distance = (dx * dx + dy * dy).sqrt();
            let edge = (THICKNESS - (distance - RADIUS).abs()).clamp(0.0, 1.0);
            if edge == 0.0 {
                continue;
            }
            let progress = (dy.atan2(dx) - start).rem_euclid(TAU) / TAU;
            let (mut color, strength) = if progress < ARC {
                (fg, 0.18 + 0.82 * progress / ARC)
            } else {
                (track, 1.0)
            };
            color[3] = (color[3] as f32 * strength * edge) as u8;
            blend_pixel(rgba, x, y, color);
        }
    }
}

fn rounded_box_sdf(px: f32, py: f32, cx: f32, cy: f32, half: f32, radius: f32) -> f32 {
    let qx = (px - cx).abs() - (half - radius);
    let qy = (py - cy).abs() - (half - radius);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - radius
}

fn put_pixel(buf: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
    if x >= ICON_SIZE || y >= ICON_SIZE {
        return;
    }
    let idx = (y * ICON_SIZE + x) * 4;
    buf[idx..idx + 4].copy_from_slice(&color);
}

fn blend_pixel(buf: &mut [u8], x: usize, y: usize, src: [u8; 4]) {
    if x >= ICON_SIZE || y >= ICON_SIZE {
        return;
    }
    let idx = (y * ICON_SIZE + x) * 4;
    let a = src[3] as u32;
    let inv = 255 - a;
    for ch in 0..3 {
        buf[idx + ch] = ((src[ch] as u32 * a + buf[idx + ch] as u32 * inv + 127) / 255) as u8;
    }
    buf[idx + 3] = buf[idx + 3].max(src[3]);
}

fn draw_digit_5x7(buf: &mut [u8], digit: u8, ox: usize, oy: usize, scale: usize, color: [u8; 4]) {
    const GLYPHS: [[u8; 7]; 10] = [
        [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        [0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110],
        [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
    ];
    let glyph = GLYPHS[(digit % 10) as usize];
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..5 {
            if (bits & (1 << (4 - col))) != 0 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        put_pixel(buf, ox + col * scale + dx, oy + row * scale + dy, color);
                    }
                }
            }
        }
    }
}

fn draw_digit_3x5(buf: &mut [u8], digit: u8, ox: usize, oy: usize, scale: usize, color: [u8; 4]) {
    const GLYPHS: [[u8; 5]; 2] = [
        [0b111, 0b101, 0b101, 0b101, 0b111],
        [0b010, 0b110, 0b010, 0b010, 0b111],
    ];
    let glyph = GLYPHS[usize::from(digit != 0)];
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..3 {
            if (bits & (1 << (2 - col))) != 0 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        put_pixel(buf, ox + col * scale + dx, oy + row * scale + dy, color);
                    }
                }
            }
        }
    }
}
