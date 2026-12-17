//! The window's icons, taken from the icon resource built into the program.
//! The frame's colours and corners are in winframe.rs.
//!
//! Loading the resource at the sizes Windows asks for (16 px for the title bar,
//! 32 px for the taskbar and Alt+Tab, more at higher scaling) picks the images
//! drawn for those sizes, which stay sharp. eframe's own icon is turned off in
//! main.rs so it does not replace these.

/// Sets the title bar and taskbar icons of the window just created.
#[cfg(windows)]
pub fn apply(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_SHARED, LoadImageW, SM_CXICON,
        SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
    };

    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    // SAFETY: the module of this program, resource id 1 (see build.rs), and a
    // window of this process that exists while `cc` does.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        for (kind, cx, cy) in [
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
            (ICON_BIG, SM_CXICON, SM_CYICON),
        ] {
            let icon = LoadImageW(
                module,
                1 as windows_sys::core::PCWSTR,
                IMAGE_ICON,
                GetSystemMetrics(cx),
                GetSystemMetrics(cy),
                LR_SHARED,
            );
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn apply(_: &eframe::CreationContext<'_>) {}
