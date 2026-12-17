//! The window's taskbar button while exporting: the progress on the button,
//! a blink when the window is in the background and the file is ready, a
//! system notification and a short sound (Settings → Export).
//!
//! The notification goes through a notification-area icon of its own, shown
//! only while the notification is up: it needs no installation or registered
//! program id, which a toast would.

use std::time::{Duration, Instant};

/// How long the notification's icon stays when nobody comes back to the window.
const NOTICE_LASTS: Duration = Duration::from_secs(12);

pub struct Taskbar {
    #[cfg(windows)]
    win: Option<win::Window>,
    /// Shown on the button now, in thousandths; `None` without progress.
    shown: Option<u32>,
    /// The notification's icon is up until then.
    notice_until: Option<Instant>,
}

impl Taskbar {
    /// For the window being created; without one (tests) nothing is shown.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(not(windows))]
        let _ = cc;
        Self {
            #[cfg(windows)]
            win: win::Window::of(cc),
            shown: None,
            notice_until: None,
        }
    }

    /// The progress on the button: `Some(0.0..=1.0)` while a file is being
    /// made, `None` once there is none.
    pub fn progress(&mut self, fraction: Option<f64>) {
        let value = fraction.map(|f| (f.clamp(0.0, 1.0) * 1000.0).round() as u32);
        if value == self.shown {
            return;
        }
        self.shown = value;
        #[cfg(windows)]
        if let Some(win) = &self.win {
            win.progress(value);
        }
    }

    /// The button blinks until the window is brought back.
    pub fn flash(&self) {
        #[cfg(windows)]
        if let Some(win) = &self.win {
            win.flash();
        }
    }

    /// A system notification with the program's icon.
    pub fn notify(&mut self, title: &str, text: &str) {
        #[cfg(windows)]
        if let Some(win) = &self.win
            && win.notify(title, text)
        {
            self.notice_until = Some(Instant::now() + NOTICE_LASTS);
        }
        #[cfg(not(windows))]
        let _ = (title, text);
    }

    /// The system's short «done» sound.
    pub fn beep(&self) {
        #[cfg(windows)]
        win::beep();
    }

    /// Takes the notification's icon away once the window is back or it has
    /// been up long enough. Returns when to look again.
    pub fn upkeep(&mut self, focused: bool) -> Option<Duration> {
        let until = self.notice_until?;
        let left = until.saturating_duration_since(Instant::now());
        if focused || left.is_zero() {
            self.notice_until = None;
            #[cfg(windows)]
            if let Some(win) = &self.win {
                win.remove_icon();
            }
            return None;
        }
        Some(left)
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        // No icon left behind in the notification area.
        if self.notice_until.take().is_some() {
            #[cfg(windows)]
            if let Some(win) = &self.win {
                win.remove_icon();
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Shell::{ITaskbarList3, TBPF_NOPROGRESS, TBPF_NORMAL, TaskbarList};
    use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_INFO, NIF_TIP, NIIF_LARGE_ICON, NIIF_USER, NIM_ADD, NIM_DELETE,
        NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetSystemMetrics, IMAGE_ICON,
        LR_SHARED, LoadImageW, MB_ICONASTERISK, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    };

    /// The id of the notification's icon among the window's.
    const ICON_ID: u32 = 1;

    pub struct Window {
        hwnd: windows_sys::Win32::Foundation::HWND,
        list: Option<ITaskbarList3>,
    }

    impl Window {
        pub fn of(cc: &eframe::CreationContext<'_>) -> Option<Self> {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let handle = cc.window_handle().ok()?;
            let RawWindowHandle::Win32(win32) = handle.as_raw() else {
                return None;
            };
            let hwnd = win32.hwnd.get() as windows_sys::Win32::Foundation::HWND;
            // SAFETY: COM on the window's thread (winit has usually set it up
            // already, which is fine); the taskbar list is used on this thread only.
            let list = unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                    .ok()
                    .filter(|l| l.HrInit().is_ok())
            };
            Some(Self { hwnd, list })
        }

        fn hwnd(&self) -> HWND {
            HWND(self.hwnd)
        }

        pub fn progress(&self, thousandths: Option<u32>) {
            let Some(list) = &self.list else { return };
            // SAFETY: the window of this program, on its own thread.
            unsafe {
                match thousandths {
                    Some(v) => {
                        let _ = list.SetProgressState(self.hwnd(), TBPF_NORMAL);
                        let _ = list.SetProgressValue(self.hwnd(), v as u64, 1000);
                    }
                    None => {
                        let _ = list.SetProgressState(self.hwnd(), TBPF_NOPROGRESS);
                    }
                }
            }
        }

        pub fn flash(&self) {
            let info = FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd: self.hwnd,
                dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
                uCount: 0,
                dwTimeout: 0,
            };
            // SAFETY: a filled-in struct for a window of this program.
            unsafe { FlashWindowEx(&info) };
        }

        fn icon(cx: i32, cy: i32) -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
            // SAFETY: resource id 1 of this program (see build.rs), shared: never freed.
            unsafe {
                LoadImageW(
                    windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()),
                    1 as windows_sys::core::PCWSTR,
                    IMAGE_ICON,
                    GetSystemMetrics(cx),
                    GetSystemMetrics(cy),
                    LR_SHARED,
                )
            }
        }

        /// False when the system did not take it.
        pub fn notify(&self, title: &str, text: &str) -> bool {
            self.remove_icon();
            // SAFETY: plain data; all zeroes is a valid empty value.
            let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
            data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            data.hWnd = self.hwnd;
            data.uID = ICON_ID;
            data.uFlags = NIF_ICON | NIF_TIP | NIF_INFO;
            data.hIcon = Self::icon(SM_CXSMICON, SM_CYSMICON);
            data.hBalloonIcon = Self::icon(SM_CXICON, SM_CYICON);
            data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON;
            copy_into(&mut data.szTip, "FrameCut");
            copy_into(&mut data.szInfoTitle, title);
            copy_into(&mut data.szInfo, text);
            // SAFETY: a filled-in struct for a window of this program.
            unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 }
        }

        pub fn remove_icon(&self) {
            // SAFETY: as in `notify`; removing an icon that is not there does nothing.
            unsafe {
                let mut data: NOTIFYICONDATAW = std::mem::zeroed();
                data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                data.hWnd = self.hwnd;
                data.uID = ICON_ID;
                Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
    }

    /// `text` into a fixed UTF-16 field, cut to fit, ending with a zero.
    fn copy_into(field: &mut [u16], text: &str) {
        let mut units: Vec<u16> = text.encode_utf16().take(field.len() - 1).collect();
        // A surrogate pair is not split.
        if units.last().is_some_and(|u| (0xD800..0xDC00).contains(u)) {
            units.pop();
        }
        field[..units.len()].copy_from_slice(&units);
        field[units.len()] = 0;
    }

    pub fn beep() {
        // SAFETY: no arguments to get wrong.
        unsafe { MessageBeep(MB_ICONASTERISK) };
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn long_texts_are_cut_to_the_field() {
            let mut field = [7u16; 8];
            copy_into(&mut field, "Export is done");
            assert_eq!(String::from_utf16(&field[..7]).unwrap(), "Export ");
            assert_eq!(field[7], 0);
            // An emoji is two units: never half of one.
            let mut field = [7u16; 4];
            copy_into(&mut field, "ab😀");
            assert_eq!(&field[..3], &[97, 98, 0]);
        }
    }
}
