use super::scale;
use crate::config::tr;
use crate::model::PressureLevel;
use std::mem::size_of;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{COLORREF, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_3DLIGHT, COLOR_BTNFACE, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT,
    COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, CreatePen, DC_BRUSH, DC_PEN, DT_CALCRECT, DT_CENTER,
    DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject, DrawFocusRect, DrawTextW, Ellipse,
    FillRect, GetDC, GetStockObject, GetSysColor, GetSysColorBrush, HDC, HFONT, HOLLOW_BRUSH, LineTo,
    MoveToEx, PS_SOLID, ReleaseDC, RestoreDC, RoundRect, SaveDC, SelectObject, SetBkMode, SetDCBrushColor,
    SetDCPenColor, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_GRAYED, ODS_HOTLIGHT, ODS_NOFOCUSRECT, ODS_SELECTED,
};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};
use windows_sys::core::{PCWSTR, w};

const MENU_INSET: i32 = 14;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ButtonFace {
    Close(bool),
    Settings(bool),
    Help(bool),
    Clear,
    Dismiss,
    Clean(bool),
    End,
}

pub(super) fn chrome(
    dc: HDC,
    dpi: u32,
    title: RECT,
    font: HFONT,
    meter: RECT,
    meter_percent: u8,
    search: RECT,
    feedback: Option<RECT>,
    search_focused: bool,
) {
    unsafe {
        let saved = SaveDC(dc);
        SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
        let mut title = title;
        DrawTextW(dc, w!("MemCleaner"), -1, &mut title, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        draw_meter(dc, meter, meter_percent);
        let outline = if search_focused { COLOR_HIGHLIGHT } else { COLOR_3DLIGHT };
        rounded(dc, search, scale(16, dpi), GetSysColor(COLOR_WINDOW), GetSysColor(outline));
        if let Some(feedback) = feedback {
            let fill = GetSysColor(COLOR_BTNFACE);
            rounded(dc, feedback, scale(16, dpi), fill, fill);
        }

        let radius = scale(4, dpi);
        let handle_start = (radius * 7 + 5) / 10;
        let handle_end = radius + scale(2, dpi);
        let x = search.left + scale(16, dpi);
        let y = (search.top + search.bottom - 1) / 2 - (handle_end - radius) / 2;
        let pen = CreatePen(PS_SOLID, scale(1, dpi), GetSysColor(COLOR_GRAYTEXT));
        if !pen.is_null() {
            let old_pen = SelectObject(dc, pen);
            SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
            Ellipse(dc, x - radius, y - radius, x + radius + 1, y + radius + 1);
            MoveToEx(dc, x + handle_start, y + handle_start, null_mut());
            LineTo(dc, x + handle_end + 1, y + handle_end + 1);
            SelectObject(dc, old_pen);
            DeleteObject(pen);
        }
        RestoreDC(dc, saved);
    }
}

pub(super) fn clean_label(cleaning: bool) -> PCWSTR {
    if cleaning { tr(w!("Cleaning"), w!("清理中")) } else { tr(w!("Clean"), w!("清理")) }
}

pub(super) fn button(item: &DRAWITEMSTRUCT, face: ButtonFace, dpi: u32, font: HFONT) {
    let dc = item.hDC;
    let mut rect = item.rcItem;
    let disabled = item.itemState & ODS_DISABLED != 0;
    let pressed = item.itemState & ODS_SELECTED != 0;
    let header = matches!(face, ButtonFace::Settings(_) | ButtonFace::Help(_));
    let focused = item.itemState & ODS_FOCUS != 0 && (!header || item.itemState & ODS_NOFOCUSRECT == 0);
    let hovered = match face {
        ButtonFace::Close(hovered) | ButtonFace::Settings(hovered) | ButtonFace::Help(hovered) => hovered,
        _ => item.itemState & ODS_HOTLIGHT != 0,
    };
    let backdrop = if face == ButtonFace::Dismiss { COLOR_BTNFACE } else { COLOR_WINDOW };
    let fill = if pressed {
        COLOR_HIGHLIGHT
    } else if hovered || disabled || matches!(face, ButtonFace::Clean(_)) {
        COLOR_BTNFACE
    } else {
        backdrop
    };
    let title_selected = header && (hovered || pressed || focused) && !disabled;
    let flat_highlight = title_selected && !high_contrast();
    let system_highlight = if header { title_selected && !flat_highlight } else { pressed };
    let ink = if disabled {
        COLOR_GRAYTEXT
    } else if system_highlight {
        COLOR_HIGHLIGHTTEXT
    } else if matches!(face, ButtonFace::End | ButtonFace::Clean(_)) {
        COLOR_HOTLIGHT
    } else {
        COLOR_WINDOWTEXT
    };
    unsafe {
        let saved = SaveDC(dc);
        FillRect(dc, &rect, GetSysColorBrush(backdrop));
        if flat_highlight {
            fill_highlight(dc, &rect);
        } else if title_selected {
            FillRect(dc, &rect, GetSysColorBrush(COLOR_HIGHLIGHT));
        } else if !header {
            let stroke = if face == ButtonFace::End && !pressed { COLOR_3DLIGHT } else { fill };
            rounded(dc, rect, scale(14, dpi), GetSysColor(fill), GetSysColor(stroke));
        }
        let label = match face {
            ButtonFace::Settings(_) => Some(tr(w!("Settings"), w!("设置"))),
            ButtonFace::Help(_) => Some(tr(w!("Help"), w!("帮助"))),
            ButtonFace::End => Some(tr(w!("End"), w!("结束"))),
            ButtonFace::Clean(cleaning) => Some(clean_label(cleaning)),
            _ => None,
        };
        if let Some(label) = label {
            SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, GetSysColor(ink));
            DrawTextW(dc, label, -1, &mut rect, DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        } else {
            let pen = CreatePen(PS_SOLID, scale(1, dpi), GetSysColor(ink));
            if !pen.is_null() {
                let old_pen = SelectObject(dc, pen);
                let x = (rect.left + rect.right) / 2;
                let y = (rect.top + rect.bottom) / 2;
                let radius = scale(if matches!(face, ButtonFace::Close(_)) { 4 } else { 3 }, dpi);
                MoveToEx(dc, x - radius, y - radius, null_mut());
                LineTo(dc, x + radius + 1, y + radius + 1);
                MoveToEx(dc, x + radius, y - radius, null_mut());
                LineTo(dc, x - radius - 1, y + radius + 1);
                SelectObject(dc, old_pen);
                DeleteObject(pen);
            }
        }
        if focused && !disabled && !header {
            let inset = scale(2, dpi);
            rect.left += inset;
            rect.top += inset;
            rect.right -= inset;
            rect.bottom -= inset;
            DrawFocusRect(dc, &rect);
        }
        RestoreDC(dc, saved);
    }
}

pub(super) fn menu_item_width(hwnd: HWND, label: PCWSTR, dpi: u32, font: HFONT) -> u32 {
    let mut bounds = RECT::default();
    unsafe {
        let dc = GetDC(hwnd);
        if !dc.is_null() {
            let previous_font = SelectObject(dc, font);
            DrawTextW(dc, label, -1, &mut bounds, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            SelectObject(dc, previous_font);
            ReleaseDC(hwnd, dc);
        }
    }
    scale(94, dpi).max(bounds.right + 2 * scale(MENU_INSET, dpi)) as u32
}

pub(super) fn menu_item(item: &DRAWITEMSTRUCT, label: PCWSTR, dpi: u32, font: HFONT) {
    let dc = item.hDC;
    let mut rect = item.rcItem;
    unsafe {
        let saved = SaveDC(dc);
        let disabled = item.itemState & (ODS_DISABLED | ODS_GRAYED) != 0;
        if !disabled && item.itemState & (ODS_SELECTED | ODS_HOTLIGHT) != 0 {
            fill_highlight(dc, &rect);
        } else {
            FillRect(dc, &rect, GetSysColorBrush(COLOR_WINDOW));
        }
        SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, GetSysColor(if disabled { COLOR_GRAYTEXT } else { COLOR_WINDOWTEXT }));
        rect.left += scale(MENU_INSET, dpi);
        DrawTextW(dc, label, -1, &mut rect, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        RestoreDC(dc, saved);
    }
}

pub(super) fn high_contrast() -> bool {
    let mut info = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..HIGHCONTRASTW::default() };
    let loaded = unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, info.cbSize, (&raw mut info).cast(), 0) };
    loaded != 0 && info.dwFlags & HCF_HIGHCONTRASTON != 0
}

unsafe fn fill_highlight(dc: HDC, rect: &RECT) {
    unsafe {
        SetDCBrushColor(dc, rgb(0xf5, 0xf5, 0xf5));
        FillRect(dc, rect, GetStockObject(DC_BRUSH));
    }
}

unsafe fn draw_meter(dc: HDC, rect: RECT, percent: u8) {
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return;
    }
    let track = rgb(0xEB, 0xEE, 0xF2);
    let fill = match PressureLevel::from_percent(percent) {
        PressureLevel::Normal => rgb(0x22, 0xC5, 0x5E),
        PressureLevel::Elevated => rgb(0xF5, 0x9E, 0x0B),
        PressureLevel::High => rgb(0xDC, 0x26, 0x26),
    };
    unsafe {
        FillRect(dc, &rect, GetSysColorBrush(COLOR_WINDOW));
        rounded(dc, rect, height, track, track);
        let clamped = percent.min(100);
        if clamped > 0 {
            let raw_width = ((width as i64 * i64::from(clamped) + 50) / 100) as i32;
            let fill_width = raw_width.max(height).min(width);
            let bar = RECT {
                left: rect.left,
                top: rect.top,
                right: rect.left + fill_width,
                bottom: rect.bottom,
            };
            rounded(dc, bar, height, fill, fill);
        }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

unsafe fn rounded(dc: HDC, rect: RECT, diameter: i32, fill: COLORREF, stroke: COLORREF) {
    unsafe {
        SelectObject(dc, GetStockObject(DC_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCPenColor(dc, stroke);
        SetDCBrushColor(dc, fill);
        RoundRect(dc, rect.left, rect.top, rect.right, rect.bottom, diameter, diameter);
    }
}
