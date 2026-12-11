use windows_sys::Win32::UI::WindowsAndMessaging::{
    DS_CENTER, DS_MODALFRAME, DS_SETFONT, WS_CAPTION, WS_CHILD, WS_POPUP, WS_SYSMENU, WS_VISIBLE,
};

pub(super) const STATIC_CLASS: Class = Class::Ordinal(0x82);

#[derive(Clone, Copy)]
pub(super) enum Class {
    Ordinal(u16),
    Name(&'static str),
}

pub(super) type Control<'a> = ([u16; 4], Class, i32, u32, &'a str);

pub(super) fn template(title: &str, [width, height]: [u16; 2], controls: &[Control<'_>]) -> Vec<u32> {
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_CENTER | DS_MODALFRAME | DS_SETFONT) as u32;
    let mut words = vec![style as u16, (style >> 16) as u16, 0, 0, controls.len() as u16,
        0, 0, width, height, 0, 0];
    words.extend(title.encode_utf16().chain(Some(0)));
    words.push(9);
    words.extend("Segoe UI".encode_utf16().chain(Some(0)));

    for &([x, y, width, height], class, id, style, label) in controls {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        let style = style | WS_CHILD | WS_VISIBLE;
        words.extend([style as u16, (style >> 16) as u16, 0, 0, x, y, width, height, id as u16]);
        match class {
            Class::Ordinal(id) => words.extend([0xffff, id]),
            Class::Name(name) => words.extend(name.encode_utf16().chain(Some(0))),
        }
        words.extend(label.encode_utf16().chain(Some(0)));
        words.push(0);
    }
    if words.len() % 2 != 0 {
        words.push(0);
    }
    words.chunks_exact(2).map(|pair| u32::from(pair[0]) | (u32::from(pair[1]) << 16)).collect()
}
