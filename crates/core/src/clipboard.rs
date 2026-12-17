//! Putting a finished file on the clipboard as a file, so Ctrl+V in Explorer,
//! a chat or a mail program attaches it.
//!
//! Windows: the `CF_HDROP` format (a `DROPFILES` header and the UTF-16 paths),
//! the same thing Explorer's own "Copy" puts there, written directly with
//! `windows-sys`, which the program already uses. UTF-16 keeps spaces and
//! Cyrillic in paths intact. "Preferred DropEffect" marks it as a copy, not a
//! cut, so pasting never moves the export away.
//!
//! macOS: `osascript` sets the clipboard to the file (a file URL on the
//! pasteboard). Linux: `wl-copy` or `xclip` with `text/uri-list`.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How many times a busy clipboard is tried, and the pause between tries.
pub const ATTEMPTS: u32 = 10;
pub const PAUSE: Duration = Duration::from_millis(40);

/// Puts `path` on the clipboard as a file. Blocks for at most about half a
/// second while another program holds the clipboard; call it off the UI thread.
pub fn copy_file(path: &Path) -> Result<(), String> {
    copy_files(&[path.to_path_buf()])
}

/// Puts several files on the clipboard at once, to paste them together.
pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err(crate::i18n::t("clip.nothing").into());
    }
    let mut absolute = Vec::with_capacity(paths.len());
    for path in paths {
        let path = std::path::absolute(path).map_err(|e| crate::tr!("clip.failed", error = e))?;
        if !path.is_file() {
            return Err(crate::i18n::t("clip.gone").into());
        }
        absolute.push(path);
    }
    imp::copy_files(&absolute)
}

/// The files on the clipboard, for checking that a copy worked.
pub fn files() -> Result<Vec<PathBuf>, String> {
    imp::files()
}

/// `file:///C:/Видео/a%20b.mp4`: the form `text/uri-list` wants.
pub fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from(if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                uri.push(b as char)
            }
            _ => uri.push_str(&format!("%{b:02X}")),
        }
    }
    uri
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY};
    use windows_sys::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE,
    };

    use super::{ATTEMPTS, PAUSE};

    const BUSY: &str = "clip.busy";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// An invisible window to own the clipboard: with no owner, `SetClipboardData`
    /// may fail after `EmptyClipboard`.
    struct Owner(HWND);

    impl Owner {
        fn new() -> Self {
            let class = wide("STATIC");
            // SAFETY: a message-only window of a system class; no callbacks of ours.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            Self(hwnd)
        }
    }

    impl Drop for Owner {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: created by this thread in `new`.
                unsafe { DestroyWindow(self.0) };
            }
        }
    }

    /// An open clipboard, closed when dropped.
    struct Open;

    impl Open {
        fn new(owner: HWND) -> Option<Self> {
            for attempt in 0..ATTEMPTS {
                // SAFETY: plain call; closed by `Drop`.
                if unsafe { OpenClipboard(owner) } != 0 {
                    return Some(Open);
                }
                if attempt + 1 < ATTEMPTS {
                    std::thread::sleep(PAUSE);
                }
            }
            None
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: opened in `new`.
            unsafe { CloseClipboard() };
        }
    }

    /// Movable global memory holding `bytes`, as the clipboard wants it.
    fn global(bytes: &[u8]) -> Result<HANDLE, String> {
        // SAFETY: the block is `bytes.len()` long and locked while written.
        unsafe {
            let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if mem.is_null() {
                return Err(crate::i18n::t("clip.no_memory").into());
            }
            let ptr = GlobalLock(mem) as *mut u8;
            if ptr.is_null() {
                GlobalFree(mem);
                return Err(crate::i18n::t("clip.no_memory").into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            GlobalUnlock(mem);
            Ok(mem)
        }
    }

    /// `DROPFILES` followed by the paths, each ending in a zero, and one more zero.
    pub(super) fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
        let header = DROPFILES {
            pFiles: size_of::<DROPFILES>() as u32,
            pt: Default::default(),
            fNC: 0,
            fWide: 1,
        };
        // SAFETY: DROPFILES is plain old data.
        let mut bytes = unsafe {
            std::slice::from_raw_parts(
                (&header as *const DROPFILES).cast::<u8>(),
                size_of::<DROPFILES>(),
            )
        }
        .to_vec();
        for path in paths {
            for unit in path.as_os_str().encode_wide().chain([0]) {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&[0, 0]);
        bytes
    }

    fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
        let mem = global(bytes)?;
        // SAFETY: on success the clipboard owns `mem`; otherwise it is ours to free.
        unsafe {
            if SetClipboardData(format, mem).is_null() {
                GlobalFree(mem);
                return Err(crate::i18n::t("clip.refused").into());
            }
        }
        Ok(())
    }

    pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
        let owner = Owner::new();
        let _open = Open::new(owner.0).ok_or_else(|| crate::i18n::t(BUSY).to_string())?;
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(crate::i18n::t(BUSY).into());
        }
        put(CF_HDROP as u32, &hdrop_bytes(paths))?;
        let effect = wide("Preferred DropEffect");
        // SAFETY: a valid wide string.
        let format = unsafe { RegisterClipboardFormatW(effect.as_ptr()) };
        if format != 0 {
            // Only a hint for the pasting program; the file is already there.
            let _ = put(format, &DROPEFFECT_COPY.to_le_bytes());
        }
        Ok(())
    }

    pub fn files() -> Result<Vec<PathBuf>, String> {
        let _open =
            Open::new(std::ptr::null_mut()).ok_or_else(|| crate::i18n::t(BUSY).to_string())?;
        // SAFETY: the clipboard is open; the handle stays the clipboard's.
        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP as u32) == 0 {
                return Ok(Vec::new());
            }
            let drop = GetClipboardData(CF_HDROP as u32) as HDROP;
            if drop.is_null() {
                return Ok(Vec::new());
            }
            let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
            let mut files = Vec::new();
            for k in 0..count {
                let len = DragQueryFileW(drop, k, std::ptr::null_mut(), 0);
                let mut buf = vec![0u16; len as usize + 1];
                let got = DragQueryFileW(drop, k, buf.as_mut_ptr(), buf.len() as u32);
                buf.truncate(got as usize);
                files.push(PathBuf::from(std::ffi::OsString::from_wide(&buf)));
            }
            Ok(files)
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;
    use std::process::Command;

    pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
        // The paths go in as arguments, never into the script text.
        let status = Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "set theFiles to {}",
                "-e",
                "repeat with p in argv",
                "-e",
                "set end of theFiles to (POSIX file (p as text))",
                "-e",
                "end repeat",
                "-e",
                "if (count of theFiles) is 1 then set the clipboard to item 1 of theFiles",
                "-e",
                "if (count of theFiles) > 1 then set the clipboard to theFiles",
                "-e",
                "end run",
            ])
            .args(paths)
            .status()
            .map_err(|e| crate::tr!("clip.tool_failed", tool = "osascript", error = e))?;
        if status.success() {
            Ok(())
        } else {
            Err(crate::i18n::t("clip.refused").into())
        }
    }

    pub fn files() -> Result<Vec<PathBuf>, String> {
        Err(crate::i18n::t("clip.read_unsupported").into())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
        let list: String = paths
            .iter()
            .map(|p| format!("{}\r\n", super::file_uri(p)))
            .collect();
        let tools: [(&str, &[&str]); 2] = [
            ("wl-copy", &["--type", "text/uri-list"]),
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list"]),
        ];
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        for (tool, args) in tools {
            if tool == "wl-copy" && !wayland {
                continue;
            }
            let Ok(mut child) = Command::new(tool).args(args).stdin(Stdio::piped()).spawn() else {
                continue;
            };
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(list.as_bytes());
            }
            // Both keep running in the background to serve the clipboard; they
            // detach on their own, so this returns once the data is handed over.
            return match child.wait() {
                Ok(s) if s.success() => Ok(()),
                _ => Err(crate::tr!("clip.tool_refused", tool = tool)),
            };
        }
        Err(crate::i18n::t("clip.need_tool").into())
    }

    pub fn files() -> Result<Vec<PathBuf>, String> {
        Err(crate::i18n::t("clip.read_unsupported").into())
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    use std::path::PathBuf;

    pub fn copy_files(_: &[PathBuf]) -> Result<(), String> {
        Err(crate::i18n::t("clip.unsupported").into())
    }

    pub fn files() -> Result<Vec<PathBuf>, String> {
        Err(crate::i18n::t("clip.unsupported").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_escape_spaces_and_cyrillic() {
        assert_eq!(
            file_uri(Path::new("/home/я/a b.mp4")),
            "file:///home/%D1%8F/a%20b.mp4"
        );
        assert_eq!(
            file_uri(Path::new(r"C:\Видео\x.mp4")),
            "file:///C:/%D0%92%D0%B8%D0%B4%D0%B5%D0%BE/x.mp4"
        );
    }

    #[test]
    fn a_missing_file_is_not_copied() {
        let err = copy_file(Path::new("нет такого файла.mp4")).unwrap_err();
        assert!(err.contains("Файла больше нет"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn the_drop_list_is_wide_and_double_terminated() {
        let bytes = imp::hdrop_bytes(&[
            PathBuf::from(r"C:\Видео с пробелом\клип.mp4"),
            PathBuf::from(r"D:\б.mkv"),
        ]);
        assert_eq!(
            u32::from_le_bytes(bytes[0..4].try_into().unwrap()),
            20,
            "pFiles"
        );
        assert_eq!(
            u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            1,
            "fWide"
        );
        let units: Vec<u16> = bytes[20..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(&units[units.len() - 2..], [0, 0]);
        let text = String::from_utf16(&units[..units.len() - 2]).unwrap();
        assert_eq!(text, "C:\\Видео с пробелом\\клип.mp4\0D:\\б.mkv");
    }

    /// Replaces whatever the user has on the clipboard, so it runs only on request:
    /// `cargo test -p framecut-core clipboard -- --ignored`.
    #[test]
    #[ignore]
    fn a_copied_file_reads_back_from_the_clipboard() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("папка с пробелом").join("клип №1.mp4");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        copy_file(&path).unwrap();
        assert_eq!(files().unwrap(), std::slice::from_ref(&path));
        let second = path.with_file_name("второй клип.mkv");
        std::fs::write(&second, b"y").unwrap();
        copy_files(&[path.clone(), second.clone()]).unwrap();
        assert_eq!(files().unwrap(), [path, second]);
    }
}
