//! The system frame around the window in the program's colours, as on
//! Windows 11: a dark title bar of the window's background, its text and
//! border in the theme's colours, rounded corners. The frame stays the
//! system's own (Snap layouts, dragging, the buttons); only DWM's attributes
//! are set. The colours come from [`crate::theme::title_bar`].
//!
//! The program has one native window (the editor, the mini window and the
//! jobs window are modes of it); the settings, the file info and the other
//! dialogs are drawn inside it. So this runs once, when the window is made.
//!
//! What a system does not know it refuses, and that is fine: Windows 10
//! keeps the dark title bar (attribute 20, or 19 before build 18985) and
//! ignores the colours and corners (33–36, Windows 11 from build 22000).

use framecut_core::config::{ScreenArea, WindowPlace};

/// The window's handle, kept as a number.
#[cfg(windows)]
pub fn handle(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = cc.window_handle().ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    Some(win32.hwnd.get())
}

#[cfg(not(windows))]
pub fn handle(_: &eframe::CreationContext<'_>) -> Option<isize> {
    None
}

/// Puts the theme's frame on the window just made.
#[cfg(windows)]
pub fn apply(cc: &eframe::CreationContext<'_>) {
    let Some(hwnd) = handle(cc) else { return };
    style(
        hwnd as windows_sys::Win32::Foundation::HWND,
        crate::theme::title_bar(),
    );
}

#[cfg(not(windows))]
pub fn apply(_: &eframe::CreationContext<'_>) {}

/// The monitors' work areas (without the taskbar), physical pixels, and the
/// primary one's.
#[cfg(windows)]
pub fn screens() -> (Vec<ScreenArea>, Option<ScreenArea>) {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        // SAFETY: `data` is the vector below, alive for the whole enumeration;
        // MONITORINFO is plain data with its size set.
        unsafe {
            let found = &mut *(data as *mut Vec<(ScreenArea, bool)>);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                let r = info.rcWork;
                let area = ScreenArea {
                    x: r.left,
                    y: r.top,
                    w: r.right - r.left,
                    h: r.bottom - r.top,
                };
                found.push((area, info.dwFlags & MONITORINFOF_PRIMARY != 0));
            }
        }
        1
    }
    let mut found: Vec<(ScreenArea, bool)> = Vec::new();
    // SAFETY: the callback only touches `found` while this call runs.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(each),
            &raw mut found as LPARAM,
        );
    }
    let primary = found
        .iter()
        .find(|(_, p)| *p)
        .or(found.first())
        .map(|(a, _)| *a);
    (found.into_iter().map(|(a, _)| a).collect(), primary)
}

#[cfg(not(windows))]
pub fn screens() -> (Vec<ScreenArea>, Option<ScreenArea>) {
    (Vec::new(), None)
}

/// Puts the window, still hidden, where `place` says: moved first, so that
/// on a monitor of another scale the size is then set in its pixels;
/// `size: false` keeps the size it was made with. A maximized place is
/// maximized on its monitor.
#[cfg(windows)]
pub fn put(cc: &eframe::CreationContext<'_>, place: WindowPlace, size: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SW_MAXIMIZE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, ShowWindow,
    };
    let Some(hwnd) = handle(cc) else { return };
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    let keep = SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: the program's own window, alive while `cc` is.
    unsafe {
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            place.x,
            place.y,
            0,
            0,
            keep | SWP_NOSIZE,
        );
        if size {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                place.w,
                place.h,
                keep | SWP_NOMOVE,
            );
        }
        if place.maximized {
            // As a window made maximized: it shows at once, in the window's
            // background and the dark frame, until the first picture.
            ShowWindow(hwnd, SW_MAXIMIZE);
        }
    }
}

#[cfg(not(windows))]
pub fn put(_: &eframe::CreationContext<'_>, _: WindowPlace, _: bool) {}

/// Where the window is now: its outer frame in physical pixels, and whether
/// it is maximized or minimized.
#[cfg(windows)]
pub fn read(hwnd: isize) -> Option<(WindowPlace, bool, bool)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsZoomed};
    let hwnd = hwnd as windows_sys::Win32::Foundation::HWND;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: plain queries on the program's own window.
    let (ok, maximized, minimized) = unsafe {
        (
            GetWindowRect(hwnd, &mut r) != 0,
            IsZoomed(hwnd) != 0,
            IsIconic(hwnd) != 0,
        )
    };
    ok.then(|| {
        let place = WindowPlace {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
            maximized,
        };
        (place, maximized, minimized)
    })
}

#[cfg(not(windows))]
pub fn read(_: isize) -> Option<(WindowPlace, bool, bool)> {
    None
}

/// What to remember after looking at the window: its place while it is
/// neither maximized nor minimized; maximized, the place it had before with
/// the mark (or where it is, if there was none); minimized, nothing new.
pub fn remembered(
    before: Option<WindowPlace>,
    now: WindowPlace,
    maximized: bool,
    minimized: bool,
) -> Option<WindowPlace> {
    if minimized || now.w <= 0 || now.h <= 0 {
        return before;
    }
    if maximized {
        return Some(WindowPlace {
            maximized: true,
            ..before.unwrap_or(now)
        });
    }
    Some(WindowPlace {
        maximized: false,
        ..now
    })
}

/// DWM's attributes used here (dwmapi.h).
#[cfg(windows)]
mod attribute {
    /// Dark mode for the frame, Windows 10 from build 18985 and Windows 11.
    pub const DARK_MODE: u32 = 20;
    /// The same before build 18985 (Windows 10 1809 to 1909).
    pub const DARK_MODE_OLD: u32 = 19;
    pub const CORNERS: u32 = 33;
    pub const BORDER_COLOR: u32 = 34;
    pub const CAPTION_COLOR: u32 = 35;
    pub const TEXT_COLOR: u32 = 36;
    /// DWMWCP_ROUND.
    pub const ROUND: u32 = 2;
}

/// A colour as Windows takes it: 0x00BBGGRR.
#[cfg_attr(not(windows), allow(dead_code))]
fn colorref(c: eframe::egui::Color32) -> u32 {
    u32::from(c.r()) | (u32::from(c.g()) << 8) | (u32::from(c.b()) << 16)
}

#[cfg(windows)]
fn style(hwnd: windows_sys::Win32::Foundation::HWND, bar: crate::theme::TitleBar) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW};

    // True when the system took it. A refusal is expected on older systems
    // and is neither an error nor worth a log line.
    let set = |attribute: u32, value: u32| -> bool {
        // SAFETY: a window of this process that exists while `cc` does; each
        // of these attributes takes a 4-byte value.
        unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), 4) >= 0 }
    };
    let dark = u32::from(bar.dark);
    if !set(attribute::DARK_MODE, dark) {
        set(attribute::DARK_MODE_OLD, dark);
    }
    set(attribute::CORNERS, attribute::ROUND);
    set(attribute::CAPTION_COLOR, colorref(bar.caption));
    set(attribute::TEXT_COLOR, colorref(bar.text));
    set(attribute::BORDER_COLOR, colorref(bar.border));
    // What shows of the window before it is drawn again, while it is being
    // resized: the window's background, not the system's light grey. The
    // brush belongs to the window class from now on and lives as long as
    // the program.
    // SAFETY: the same window; a solid brush handed to its class.
    unsafe {
        let brush = CreateSolidBrush(colorref(bar.caption));
        if !brush.is_null() {
            SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush as isize);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_is_the_restored_window_with_its_maximized_mark() {
        let normal = WindowPlace {
            x: 100,
            y: 50,
            w: 1280,
            h: 760,
            maximized: false,
        };
        let full = WindowPlace {
            x: -7,
            y: -7,
            w: 1934,
            h: 1054,
            maximized: true,
        };
        // Moved or resized: taken as it is.
        assert_eq!(remembered(None, normal, false, false), Some(normal));
        // Maximized: the restored size and place stay, with the mark.
        assert_eq!(
            remembered(Some(normal), full, true, false),
            Some(WindowPlace {
                maximized: true,
                ..normal
            })
        );
        // Maximized from the start: where it is, so it comes back on that monitor.
        assert_eq!(remembered(None, full, true, false), Some(full));
        // Minimized: nothing changes.
        assert_eq!(
            remembered(
                Some(normal),
                WindowPlace {
                    x: -32000,
                    y: -32000,
                    w: 160,
                    h: 28,
                    maximized: false
                },
                false,
                true
            ),
            Some(normal)
        );
        // Restored again: not maximized any more.
        assert_eq!(
            remembered(
                Some(WindowPlace {
                    maximized: true,
                    ..normal
                }),
                normal,
                false,
                false
            ),
            Some(normal)
        );
    }

    #[test]
    fn colours_go_to_windows_as_bgr() {
        assert_eq!(
            colorref(eframe::egui::Color32::from_rgb(0x15, 0x15, 0x15)),
            0x0015_1515
        );
        assert_eq!(
            colorref(eframe::egui::Color32::from_rgb(0x12, 0x34, 0x56)),
            0x0056_3412
        );
    }

    #[test]
    fn the_frame_takes_the_themes_colours() {
        let bar = crate::theme::title_bar();
        assert!(bar.dark);
        assert_eq!(bar.caption, crate::theme::BG);
        assert_eq!(colorref(bar.caption), 0x0015_1515);
        assert_eq!(colorref(bar.text), 0x00e9_e9e9);
        assert_eq!(colorref(bar.border), 0x002a_2a2a);
    }
}
