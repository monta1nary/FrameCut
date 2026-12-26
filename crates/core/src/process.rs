//! Child processes: no console windows, cancellable, and never left behind.
//!
//! All platform specific code of the crate lives here.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

type Shared = Arc<Mutex<Child>>;

/// Cancels every process registered with it, including ones started afterwards.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<TokenState>);

#[derive(Default)]
struct TokenState {
    cancelled: AtomicBool,
    children: Mutex<Vec<Weak<Mutex<Child>>>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        let children = std::mem::take(&mut *lock(&self.0.children));
        for child in children.iter().filter_map(Weak::upgrade) {
            let _ = lock(&child).kill();
        }
    }

    fn register(&self, child: &Shared) {
        let mut children = lock(&self.0.children);
        children.retain(|c| c.strong_count() > 0);
        children.push(Arc::downgrade(child));
        drop(children);
        // `cancel` may have run between the spawn and this registration.
        if self.is_cancelled() {
            let _ = lock(child).kill();
        }
    }
}

/// A poisoned lock only means another thread panicked; the data is still usable.
pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Normal,
    /// For thumbnails, waveforms and indexing, so that playback is not starved.
    Background,
}

/// A command with a null stdin and no console window.
pub fn command(program: &Path, priority: Priority) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    platform::configure(&mut command, priority);
    command
}

/// A running child. Dropping it kills the process.
pub struct Proc {
    child: Shared,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl Proc {
    pub fn spawn(mut command: Command, cancel: &CancelToken) -> io::Result<Self> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let mut child = command.spawn()?;
        platform::adopt(&child);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        cancel.register(&child);
        Ok(Self {
            child,
            stdout,
            stderr,
        })
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        // Polled so that `CancelToken::cancel` can still take the lock and kill.
        loop {
            if let Some(status) = lock(&self.child).try_wait()? {
                return Ok(status);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let mut child = lock(&self.child);
        if !matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// The command as it would be typed: the program and its arguments, those
/// with spaces or quotes in quotes. For the journal; nothing runs it.
pub fn describe(command: &Command) -> String {
    let quote = |s: &std::ffi::OsStr| {
        let s = s.to_string_lossy();
        if s.is_empty() || s.contains([' ', '"', ';', '[', '&', '|']) {
            format!("\"{}\"", s.replace('"', "\\\""))
        } else {
            s.into_owned()
        }
    };
    std::iter::once(quote(command.get_program()))
        .chain(command.get_args().map(quote))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs a command to completion, capturing both streams. A run that fails
/// (not cancelled) goes to the journal with the end of its error output.
pub fn run(mut command: Command, cancel: &CancelToken) -> io::Result<Output> {
    let described = describe(&command);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut proc = match Proc::spawn(command, cancel) {
        Ok(proc) => proc,
        Err(e) => {
            if !cancel.is_cancelled() {
                crate::applog::error(format_args!("could not start: {described}: {e}"));
            }
            return Err(e);
        }
    };
    let stderr = proc.stderr.take().map(drain_tail);
    let mut stdout = Vec::new();
    if let Some(mut pipe) = proc.stdout.take() {
        pipe.read_to_end(&mut stdout)?;
    }
    let status = proc.wait()?;
    if cancel.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    let stderr = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
    if !status.success() {
        crate::applog::warn(format_args!(
            "{described}\nexit code {}\n{}",
            status.code().map_or("-".into(), |c| c.to_string()),
            crate::applog::tail(&stderr, crate::report::STDERR_LINES)
        ));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Reads a stream on its own thread (a full stderr pipe would stall the child),
/// keeping only the last 64 KiB.
pub fn drain_tail(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    const KEEP: usize = 64 * 1024;
    std::thread::spawn(move || {
        let mut tail = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            tail.extend_from_slice(&chunk[..n]);
            if tail.len() > KEEP * 2 {
                tail.drain(..tail.len() - KEEP);
            }
        }
        String::from_utf8_lossy(&tail).into_owned()
    })
}

/// Moves a file without ever replacing an existing one.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    platform::rename_no_replace(from, to)
}

/// Whether the file could be moved or removed now; it stays as it is.
pub fn can_remove(path: &Path) -> io::Result<()> {
    platform::can_remove(path)
}

/// The file is open in another program. Antivirus scanners, search indexers and
/// galleries watching a folder (NVIDIA's, for one) open new files for a moment.
pub fn is_busy(e: &io::Error) -> bool {
    platform::is_busy(e)
}

/// Runs `op` until it succeeds, fails for another reason than [`is_busy`], or
/// `patience` runs out. Waits a little longer each time.
pub fn retry_while_busy<T>(
    patience: std::time::Duration,
    mut op: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let started = std::time::Instant::now();
    let mut pause = std::time::Duration::from_millis(50);
    loop {
        match op() {
            Err(e) if is_busy(&e) && started.elapsed() < patience => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(500));
            }
            result => return result,
        }
    }
}

/// Deletes a file, waiting while another program holds it. True when it is gone.
pub fn remove_file_patiently(path: &Path) -> bool {
    match retry_while_busy(std::time::Duration::from_secs(5), || {
        std::fs::remove_file(path)
    }) {
        Ok(()) => true,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

/// Opens the system file manager with `path` selected.
pub fn reveal_in_file_manager(path: &Path) -> io::Result<()> {
    platform::reveal(path)
}

/// Opens a file with the program associated with it.
pub fn open_with_default_app(path: &Path) -> io::Result<()> {
    platform::open(path)
}

/// Unfinished files that ffmpeg is writing now: deleted by [`clean_up_after_crash`].
static UNFINISHED: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// Remembers a file ffmpeg is about to write under a temporary name. Names
/// that are gone (finished, deleted) are forgotten on the way.
pub fn track_unfinished(path: &Path) {
    let mut list = lock(&UNFINISHED);
    list.retain(|p| p.exists());
    list.push(path.to_path_buf());
}

/// The program is going down with an error: every ffmpeg and ffprobe it
/// started is ended at once, and their unfinished files are deleted. The
/// source videos are never among them.
pub fn clean_up_after_crash() {
    platform::kill_children();
    // The ended processes may hold their files a moment longer: retried.
    let paths: Vec<std::path::PathBuf> =
        UNFINISHED.try_lock().map(|l| l.clone()).unwrap_or_default();
    for path in paths {
        let _ = retry_while_busy(
            std::time::Duration::from_secs(2),
            || match std::fs::remove_file(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        );
    }
}

/// Whether a process with this id is running. An id the system will not
/// say anything about counts as running: nothing of it is touched.
pub fn is_running(pid: u32) -> bool {
    platform::is_running(pid)
}

/// Bytes free for this user on the disk that holds `dir`.
pub fn free_space(dir: &Path) -> Option<u64> {
    platform::free_space(dir)
}

/// Starts a thread for work nobody waits on (the cache): it gets the processor
/// and the disk after everything else.
pub fn spawn_background(name: &str, work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            platform::lower_this_thread();
            work();
        });
}

/// Opens a web page in the default browser. Only plain `https://` addresses
/// are opened, nothing that a shell could read as a program or an option.
pub fn open_url(url: &str) -> io::Result<()> {
    if !is_plain_https(url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            crate::tr!("error.not_https", url = url),
        ));
    }
    platform::open_url(url)
}

fn is_plain_https(url: &str) -> bool {
    url.len() > "https://".len()
        && url.starts_with("https://")
        && url
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '^' | '`' | '|'))
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::sync::OnceLock;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

    pub fn configure(command: &mut Command, priority: Priority) {
        let mut flags = CREATE_NO_WINDOW;
        if priority == Priority::Background {
            flags |= BELOW_NORMAL_PRIORITY_CLASS;
        }
        command.creation_flags(flags);
    }

    /// A job that kills its processes when the last handle closes, i.e. when this
    /// process exits for any reason, a crash included.
    fn job() -> usize {
        static JOB: OnceLock<usize> = OnceLock::new();
        *JOB.get_or_init(|| {
            // SAFETY: plain Win32 calls; the structure is zero-initialisable and
            // its size is passed correctly. The handle is intentionally never closed.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return 0;
                }
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                );
                job as usize
            }
        })
    }

    pub fn is_running(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{
            CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE,
        };
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: the handle is checked and closed; the exit code is a plain out value.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                // No such process; anything else (no access) may be one.
                return GetLastError() != ERROR_INVALID_PARAMETER;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut code) != 0;
            CloseHandle(handle);
            !ok || code == STILL_ACTIVE as u32
        }
    }

    pub fn free_space(dir: &Path) -> Option<u64> {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let wide: Vec<u16> = dir
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut free = 0u64;
        // SAFETY: a zero-ended path; the other outputs are not asked for.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }

    pub fn lower_this_thread() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        // SAFETY: the pseudo handle of the calling thread needs no closing.
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
    }

    pub fn kill_children() {
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        let job = job();
        if job != 0 {
            // SAFETY: the job's handle stays open for the program's life.
            unsafe {
                TerminateJobObject(job as _, 1);
            }
        }
    }

    pub fn adopt(child: &Child) {
        let job = job();
        if job != 0 {
            // SAFETY: both handles are valid for the duration of the call.
            unsafe {
                AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
            }
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        let (from, to) = (wide(from), wide(to));
        // SAFETY: both are NUL terminated. Without MOVEFILE_REPLACE_EXISTING the
        // call fails if the destination exists.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn can_remove(path: &Path) -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        const DELETE: u32 = 0x0001_0000;
        // Shared with everyone: only a program that does not let the file go
        // stands in the way.
        const SHARE_ALL: u32 = 7;
        std::fs::OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(SHARE_ALL)
            .open(path)
            .map(drop)
    }

    pub fn is_busy(e: &io::Error) -> bool {
        // ERROR_ACCESS_DENIED (also a file being deleted), ERROR_SHARING_VIOLATION,
        // ERROR_LOCK_VIOLATION.
        matches!(e.raw_os_error(), Some(5 | 32 | 33))
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        // Explorer parses its command line itself and needs the quotes after the comma.
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(drop)
    }

    pub fn open(path: &Path) -> io::Result<()> {
        Command::new("explorer.exe").arg(path).spawn().map(drop)
    }

    pub fn open_url(url: &str) -> io::Result<()> {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| {
            std::ffi::OsStr::new(s)
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<u16>>()
        };
        let (verb, file) = (wide("open"), wide(url));
        // SAFETY: both strings are NUL terminated; the other pointers may be null.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // Values above 32 mean success.
        if result as usize > 32 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn configure(_command: &mut Command, _priority: Priority) {}

    pub fn adopt(_child: &Child) {}

    pub fn kill_children() {}

    pub fn lower_this_thread() {}

    pub fn is_running(pid: u32) -> bool {
        Path::new("/proc").join(pid.to_string()).exists() || !Path::new("/proc").exists()
    }

    pub fn free_space(_dir: &Path) -> Option<u64> {
        None
    }

    pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
        // `hard_link` fails when the destination exists, unlike `rename`.
        std::fs::hard_link(from, to)?;
        std::fs::remove_file(from)
    }

    pub fn can_remove(path: &Path) -> io::Result<()> {
        std::fs::symlink_metadata(path).map(drop)
    }

    pub fn is_busy(e: &io::Error) -> bool {
        e.kind() == io::ErrorKind::ResourceBusy
    }

    fn opener() -> &'static str {
        if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        }
    }

    pub fn reveal(path: &Path) -> io::Result<()> {
        Command::new(opener())
            .arg(path.parent().unwrap_or(path))
            .spawn()
            .map(drop)
    }

    pub fn open(path: &Path) -> io::Result<()> {
        Command::new(opener()).arg(path).spawn().map(drop)
    }

    pub fn open_url(url: &str) -> io::Result<()> {
        Command::new(opener()).arg(url).spawn().map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_https_addresses_are_opened() {
        assert!(is_plain_https(
            "https://github.com/owner/name/releases/tag/v1.2.0"
        ));
        for bad in [
            "http://github.com",
            "https://",
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\notepad.exe",
            "https://a.b/\" --flag",
            "https://a.b/x y",
            "https://a.b/x|calc",
            "https://пример.рф",
        ] {
            assert!(!is_plain_https(bad), "{bad}");
        }
    }

    #[test]
    fn rename_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a файл"), dir.path().join("b файл"));
        std::fs::write(&a, b"new").unwrap();
        std::fs::write(&b, b"old").unwrap();
        assert!(rename_no_replace(&a, &b).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"old");
        std::fs::remove_file(&b).unwrap();
        rename_no_replace(&a, &b).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"new");
        assert!(!a.exists());
    }

    /// Like a gallery or antivirus opening the freshly written file for a moment.
    #[cfg(windows)]
    #[test]
    fn rename_and_remove_wait_while_another_program_holds_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.part"), dir.path().join("b.mp4"));
        std::fs::write(&a, b"video").unwrap();
        let hold = |path: &Path| {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(path)
                .unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(400));
                drop(file);
            })
        };

        let holder = hold(&a);
        let first = rename_no_replace(&a, &b).unwrap_err();
        assert!(is_busy(&first), "{first}");
        retry_while_busy(Duration::from_secs(5), || rename_no_replace(&a, &b)).unwrap();
        holder.join().unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"video");

        let holder = hold(&b);
        assert!(remove_file_patiently(&b));
        holder.join().unwrap();
        assert!(!b.exists());
        assert!(remove_file_patiently(&b), "already gone counts as removed");
    }
}
