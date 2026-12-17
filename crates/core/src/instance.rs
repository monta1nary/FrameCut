//! One running copy of the program per user session.
//!
//! The first process takes a named mutex and listens on a named pipe. Every
//! later launch (another file from the Explorer menu, several selected files,
//! a double click on the shortcut) finds the mutex taken, hands its command to
//! the first process through the pipe and exits before it creates a window.
//!
//! Explorer starts one process per selected file, all at once; the pipe takes
//! them one after another, so none is lost and the order of arrival is kept.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// What a launch asks the running program to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Just come to the front (started without files).
    Focus,
    /// Open in the full window.
    Open(Vec<PathBuf>),
    /// Cut in the compact window; files after the first wait in a queue.
    Quick(Vec<PathBuf>),
    /// Compress to a size without the editor, one after another.
    Compress { limit_mb: f64, paths: Vec<PathBuf> },
    /// Put into an MP4 without re-encoding, one after another, without the editor.
    Remux(Vec<PathBuf>),
}

/// The message size is capped: a command is a few paths.
const MAX_MESSAGE: usize = 1 << 20;

/// How long a later launch keeps trying to reach the first one, which may be
/// starting up itself.
pub const SEND_PATIENCE: Duration = Duration::from_secs(5);

/// Unique per user session: `FrameCut-<session id>`.
pub fn default_name() -> String {
    format!("FrameCut-{}", imp::session_id())
}

pub enum Role {
    /// This process is the one; keep the value alive while running.
    First(Guard),
    /// Another process is running: send it the command.
    Later,
}

pub struct Guard(#[allow(dead_code)] imp::Mutex);

/// Decides whether this process is the first.
pub fn claim(name: &str) -> Role {
    match imp::Mutex::create(name) {
        Some(m) => Role::First(Guard(m)),
        None => Role::Later,
    }
}

/// Delivers a command to the first process.
pub fn send(name: &str, command: &Command, patience: Duration) -> Result<(), String> {
    let bytes = serde_json::to_vec(command).map_err(|e| e.to_string())?;
    imp::send(name, &bytes, Instant::now() + patience)
}

/// Listens for commands on a thread of its own, for as long as the process runs.
pub fn serve(
    name: &str,
    mut on_command: impl FnMut(Command) + Send + 'static,
) -> std::io::Result<()> {
    let name = name.to_string();
    let listener = imp::Listener::create(&name)?;
    std::thread::Builder::new()
        .name("instance-pipe".into())
        .spawn(move || {
            let mut listener = Some(listener);
            loop {
                let current = match listener.take() {
                    Some(l) => l,
                    None => match imp::Listener::create_next(&name) {
                        Ok(l) => l,
                        Err(_) => {
                            std::thread::sleep(Duration::from_millis(100));
                            continue;
                        }
                    },
                };
                if let Some(bytes) = current.receive()
                    && let Ok(command) = serde_json::from_slice::<Command>(&bytes)
                {
                    on_command(command);
                }
            }
        })?;
    Ok(())
}

#[cfg(windows)]
mod imp {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, GENERIC_WRITE, GetLastError,
        HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FlushFileBuffers, OPEN_EXISTING,
        PIPE_ACCESS_INBOUND, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

    use super::MAX_MESSAGE;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn pipe_path(name: &str) -> Vec<u16> {
        wide(&format!(r"\\.\pipe\{name}"))
    }

    pub fn session_id() -> u32 {
        let mut id = 0;
        // SAFETY: plain out parameter.
        unsafe { ProcessIdToSessionId(std::process::id(), &mut id) };
        id
    }

    pub struct Mutex(HANDLE);

    // SAFETY: a kernel handle, only closed in `Drop`.
    unsafe impl Send for Mutex {}

    impl Mutex {
        /// `None` when another process already holds it.
        pub fn create(name: &str) -> Option<Self> {
            let name = wide(&format!(r"Local\{name}"));
            // SAFETY: a valid name; the handle is closed by `Drop`.
            unsafe {
                let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
                if handle.is_null() {
                    // Could not even ask: behave as the first, so the program still opens.
                    return Some(Mutex(handle));
                }
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    CloseHandle(handle);
                    return None;
                }
                Some(Mutex(handle))
            }
        }
    }

    impl Drop for Mutex {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: created in `create`.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub struct Listener(HANDLE);

    // SAFETY: a kernel handle used by one thread at a time.
    unsafe impl Send for Listener {}

    impl Listener {
        fn open(name: &str, first: bool) -> std::io::Result<Self> {
            let path = pipe_path(name);
            let flags = PIPE_ACCESS_INBOUND
                | if first {
                    FILE_FLAG_FIRST_PIPE_INSTANCE
                } else {
                    0
                };
            // SAFETY: a valid name; default security lets only this user and
            // administrators write to the pipe.
            let handle = unsafe {
                CreateNamedPipeW(
                    path.as_ptr(),
                    flags,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    0,
                    64 * 1024,
                    0,
                    std::ptr::null(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(Self(handle))
            }
        }

        /// The first instance: fails if someone else made a pipe of that name.
        pub fn create(name: &str) -> std::io::Result<Self> {
            Self::open(name, true)
        }

        pub fn create_next(name: &str) -> std::io::Result<Self> {
            Self::open(name, false)
        }

        /// Waits for one sender and reads everything it writes.
        pub fn receive(self) -> Option<Vec<u8>> {
            // SAFETY: a pipe handle owned by `self`; buffers are sized as passed.
            unsafe {
                if ConnectNamedPipe(self.0, std::ptr::null_mut()) == 0
                    && GetLastError() != ERROR_PIPE_CONNECTED
                {
                    return None;
                }
                let mut message = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let mut got = 0u32;
                    let ok = ReadFile(
                        self.0,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut got,
                        std::ptr::null_mut(),
                    );
                    if ok == 0 || got == 0 {
                        break;
                    }
                    message.extend_from_slice(&buf[..got as usize]);
                    if message.len() > MAX_MESSAGE {
                        return None;
                    }
                }
                DisconnectNamedPipe(self.0);
                Some(message)
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // SAFETY: created in `open`.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn send(name: &str, bytes: &[u8], deadline: Instant) -> Result<(), String> {
        let path = pipe_path(name);
        // The first process may raise its window: this launch came from a
        // click, so it may hand that right on.
        // SAFETY: plain call.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let handle = loop {
            // SAFETY: a valid name; the handle is closed below.
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                break handle;
            }
            // Busy with another sender, or between two listeners: try again.
            if Instant::now() >= deadline {
                return Err(crate::tr!(
                    "instance.no_answer",
                    error = std::io::Error::last_os_error()
                ));
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        let mut written_all = true;
        let mut rest = bytes;
        while !rest.is_empty() {
            let mut written = 0u32;
            // SAFETY: writes from a live slice.
            let ok = unsafe {
                WriteFile(
                    handle,
                    rest.as_ptr(),
                    rest.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || written == 0 {
                written_all = false;
                break;
            }
            rest = &rest[written as usize..];
        }
        // SAFETY: waits until the reader has taken everything, then closes.
        unsafe {
            FlushFileBuffers(handle);
            CloseHandle(handle);
        }
        if written_all {
            Ok(())
        } else {
            Err(crate::i18n::t("instance.not_passed").into())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::time::Instant;

    pub fn session_id() -> u32 {
        0
    }

    pub struct Mutex;

    impl Mutex {
        pub fn create(_: &str) -> Option<Self> {
            Some(Mutex)
        }
    }

    pub struct Listener;

    impl Listener {
        pub fn create(_: &str) -> std::io::Result<Self> {
            Ok(Listener)
        }

        pub fn create_next(_: &str) -> std::io::Result<Self> {
            Ok(Listener)
        }

        pub fn receive(self) -> Option<Vec<u8>> {
            std::thread::park();
            None
        }
    }

    pub fn send(_: &str, _: &[u8], _: Instant) -> Result<(), String> {
        Err(crate::i18n::t("instance.windows_only").into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn unique() -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("FrameCut-test-{}-{nanos}", std::process::id())
    }

    #[test]
    fn later_launches_reach_the_first_and_nothing_is_lost() {
        let name = unique();
        let Role::First(guard) = claim(&name) else {
            panic!("first")
        };
        assert!(matches!(claim(&name), Role::Later));
        let (tx, rx) = mpsc::channel();
        serve(&name, move |c| {
            let _ = tx.send(c);
        })
        .unwrap();

        // Fifteen launches at once, as Explorer does for fifteen files.
        let senders: Vec<_> = (0..15)
            .map(|k| {
                let name = name.clone();
                std::thread::spawn(move || {
                    let path = PathBuf::from(format!(r"D:\Видео с пробелом\клип {k}.mp4"));
                    send(&name, &Command::Quick(vec![path]), SEND_PATIENCE).unwrap();
                })
            })
            .collect();
        for s in senders {
            s.join().unwrap();
        }
        let mut got: Vec<String> = (0..15)
            .map(|_| match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Command::Quick(p) => p[0].display().to_string(),
                other => panic!("{other:?}"),
            })
            .collect();
        got.sort();
        let mut want: Vec<String> = (0..15)
            .map(|k| format!(r"D:\Видео с пробелом\клип {k}.mp4"))
            .collect();
        want.sort();
        assert_eq!(got, want);

        let compress = Command::Compress {
            limit_mb: 7.5,
            paths: vec![PathBuf::from(r"C:\а.mkv"), PathBuf::from(r"C:\б.webm")],
        };
        send(&name, &compress, SEND_PATIENCE).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), compress);

        // Once the first is gone, the next launch becomes the first.
        drop(guard);
        assert!(matches!(claim(&name), Role::First(_)));
    }

    #[test]
    fn nobody_listening_is_reported_in_time() {
        let started = Instant::now();
        let err = send(&unique(), &Command::Focus, Duration::from_millis(200)).unwrap_err();
        assert!(err.contains("не отвечает"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
