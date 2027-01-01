//! Child processes: no console windows, cancellable, and never left behind.
//!
//! All platform specific code of the crate lives here.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use platform::Child;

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

/// Where an output of a [`Program`] goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stdio {
    /// Nowhere.
    Null,
    /// To this program: [`Proc::stdout`], [`Proc::stderr`].
    Piped,
}

impl Stdio {
    pub fn null() -> Self {
        Self::Null
    }

    pub fn piped() -> Self {
        Self::Piped
    }
}

/// A program to start: as [`Command`], but one that ends with this one
/// whenever that is. Its input is empty, its outputs go nowhere unless asked
/// for, and it has no console window.
#[derive(Debug)]
pub struct Program {
    command: Command,
    priority: Priority,
    stdout: Stdio,
    stderr: Stdio,
}

/// A program with an empty input and no console window.
pub fn command(program: &Path, priority: Priority) -> Program {
    Program {
        command: Command::new(program),
        priority,
        stdout: Stdio::Null,
        stderr: Stdio::Null,
    }
}

impl Program {
    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.command.arg(arg);
        self
    }

    pub fn args(&mut self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> &mut Self {
        self.command.args(args);
        self
    }

    pub fn current_dir(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.command.current_dir(dir);
        self
    }

    pub fn stdout(&mut self, to: Stdio) -> &mut Self {
        self.stdout = to;
        self
    }

    pub fn stderr(&mut self, to: Stdio) -> &mut Self {
        self.stderr = to;
        self
    }

    /// Runs it to its end.
    pub fn status(&mut self) -> io::Result<ExitStatus> {
        Proc::start(self, &CancelToken::new())?.wait()
    }
}

/// A running child. Dropping it kills the process.
pub struct Proc {
    child: Shared,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
}

impl Proc {
    pub fn spawn(program: Program, cancel: &CancelToken) -> io::Result<Self> {
        Self::start(&program, cancel)
    }

    fn start(program: &Program, cancel: &CancelToken) -> io::Result<Self> {
        if cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let (child, stdout, stderr) = platform::spawn(program)?;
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
pub fn describe(program: &Program) -> String {
    let command = &program.command;
    let quote = |s: &OsStr| {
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
pub fn run(mut command: Program, cancel: &CancelToken) -> io::Result<Output> {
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
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::{CommandExt, ExitStatusExt};
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, HANDLE,
        HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CreateProcessW,
        DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE,
        InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
        TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
    };

    /// Held while a program is started. What is given to one is open to be
    /// inherited for that moment, and another one started by the standard
    /// library then would take it too: an output it holds would never end.
    static STARTING: Mutex<()> = Mutex::new(());

    /// Room in a pipe, as much as the standard library gives: pictures of the
    /// player go through it.
    const PIPE_SIZE: u32 = 64 * 1024;

    /// A program started by [`spawn`].
    pub struct Child {
        process: OwnedHandle,
        status: Option<ExitStatus>,
    }

    impl Child {
        fn ended(&mut self, patience: u32) -> io::Result<Option<ExitStatus>> {
            if self.status.is_none() {
                let process = self.process.as_raw_handle() as HANDLE;
                // SAFETY: the handle is open as long as `self`; the code is a
                // plain out value.
                unsafe {
                    match WaitForSingleObject(process, patience) {
                        WAIT_OBJECT_0 => {}
                        WAIT_TIMEOUT => return Ok(None),
                        _ => return Err(io::Error::last_os_error()),
                    }
                    let mut code = 0;
                    if GetExitCodeProcess(process, &mut code) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    self.status = Some(ExitStatus::from_raw(code));
                }
            }
            Ok(self.status)
        }

        pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.ended(0)
        }

        pub fn wait(&mut self) -> io::Result<ExitStatus> {
            let ended = self.ended(INFINITE)?;
            ended.ok_or_else(|| io::ErrorKind::TimedOut.into())
        }

        /// Ends it; nothing when it has ended by itself.
        pub fn kill(&mut self) -> io::Result<()> {
            // SAFETY: as in `ended`.
            if unsafe { TerminateProcess(self.process.as_raw_handle() as HANDLE, 1) } == 0 {
                let error = io::Error::last_os_error();
                if !matches!(self.try_wait(), Ok(Some(_))) {
                    return Err(error);
                }
            }
            Ok(())
        }
    }

    /// The program's end of one of its streams, and ours of a pipe.
    fn stream(to: Stdio) -> io::Result<(OwnedHandle, Option<File>)> {
        let (theirs, ours) = match to {
            Stdio::Null => {
                let null = std::fs::OpenOptions::new().write(true).open("NUL")?;
                (OwnedHandle::from(null), None)
            }
            Stdio::Piped => {
                let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
                // SAFETY: two out values; both handles are owned from here on.
                unsafe {
                    if CreatePipe(&mut read, &mut write, std::ptr::null(), PIPE_SIZE) == 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let read = OwnedHandle::from_raw_handle(read as _);
                    let write = OwnedHandle::from_raw_handle(write as _);
                    (write, Some(File::from(read)))
                }
            }
        };
        Ok((theirs, ours))
    }

    /// Starts a program inside [`job`]: from its very first moment it is one
    /// that ends with this one. The standard library can only put it there
    /// after: were this program to end in between, the other, made and not
    /// yet let run, would stay as it is for good, its file in use.
    pub fn spawn(program: &Program) -> io::Result<(Child, Option<File>, Option<File>)> {
        let exe = resolve(program.command.get_program())?;
        let line = command_line(&exe, program.command.get_args())?;
        let exe = wide(&long(&exe));
        let dir = program.command.get_current_dir().map(wide);

        let _one = lock(&STARTING);
        let input = OwnedHandle::from(File::open("NUL")?);
        let (output, stdout) = stream(program.stdout)?;
        let (errors, stderr) = stream(program.stderr)?;
        let streams = [&input, &output, &errors].map(|h| h.as_raw_handle() as HANDLE);
        for handle in streams {
            // SAFETY: open until the end of this function.
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
        }

        let mut flags = CREATE_NO_WINDOW;
        if program.priority == Priority::Background {
            flags |= BELOW_NORMAL_PRIORITY_CLASS;
        }
        let make = |job| create(&exe, line.clone(), dir.as_deref(), flags, streams, job);
        let job = job() as HANDLE;
        let process = match make(job) {
            // Inside a job of another program that allows no other in it:
            // started all the same, and tied to this one if that works.
            Err(e)
                if !job.is_null()
                    && [
                        ERROR_ACCESS_DENIED,
                        ERROR_INVALID_PARAMETER,
                        ERROR_NOT_SUPPORTED,
                    ]
                    .map(|n| Some(n as i32))
                    .contains(&e.raw_os_error()) =>
            {
                let process = make(std::ptr::null_mut())?;
                // SAFETY: both handles are open.
                unsafe {
                    AssignProcessToJobObject(job, process.as_raw_handle() as HANDLE);
                }
                process
            }
            made => made?,
        };
        let child = Child {
            process,
            status: None,
        };
        Ok((child, stdout, stderr))
    }

    /// `CreateProcessW` with these streams and nothing else of ours, in `job`
    /// unless it is null.
    fn create(
        exe: &[u16],
        mut line: Vec<u16>,
        dir: Option<&[u16]>,
        flags: u32,
        streams: [HANDLE; 3],
        job: HANDLE,
    ) -> io::Result<OwnedHandle> {
        use std::ptr::{null, null_mut};
        // SAFETY: the strings end with a zero; the list is as big as Windows
        // asks and is let go of before the values it points to; the two
        // handles that come back are owned here.
        unsafe {
            let mut size = 0;
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size);
            let mut room = vec![0usize; size.div_ceil(size_of::<usize>())];
            let list = room.as_mut_ptr().cast();
            if InitializeProcThreadAttributeList(list, 2, 0, &mut size) == 0 {
                return Err(io::Error::last_os_error());
            }
            let give = |what: u32, value: &[HANDLE]| {
                let (at, size) = (value.as_ptr().cast(), size_of_val(value));
                UpdateProcThreadAttribute(list, 0, what as usize, at, size, null_mut(), null()) != 0
            };
            let jobs = [job];
            let mut made: PROCESS_INFORMATION = std::mem::zeroed();
            let ok = give(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &streams)
                && (job.is_null() || give(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs))
                && {
                    let mut info: STARTUPINFOEXW = std::mem::zeroed();
                    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
                    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
                    info.StartupInfo.hStdInput = streams[0];
                    info.StartupInfo.hStdOutput = streams[1];
                    info.StartupInfo.hStdError = streams[2];
                    info.lpAttributeList = list;
                    CreateProcessW(
                        exe.as_ptr(),
                        line.as_mut_ptr(),
                        null(),
                        null(),
                        1,
                        flags | EXTENDED_STARTUPINFO_PRESENT,
                        null(),
                        dir.map_or(null(), <[u16]>::as_ptr),
                        (&raw const info).cast(),
                        &mut made,
                    ) != 0
                };
            let error = io::Error::last_os_error();
            DeleteProcThreadAttributeList(list);
            if !ok {
                return Err(error);
            }
            drop(OwnedHandle::from_raw_handle(made.hThread as _));
            Ok(OwnedHandle::from_raw_handle(made.hProcess as _))
        }
    }

    /// The file of a program, found as the standard library does: a path as
    /// it is; a bare name beside this program, in Windows' folders, in PATH.
    /// Never in the current folder.
    fn resolve(program: &OsStr) -> io::Result<PathBuf> {
        use windows_sys::Win32::System::SystemInformation::{
            GetSystemDirectoryW, GetWindowsDirectoryW,
        };
        let path = Path::new(program);
        let mut name = path.to_path_buf();
        if path.extension().is_none() {
            name.as_mut_os_string().push(".exe");
        }
        let missing = || io::Error::new(io::ErrorKind::NotFound, "program not found");
        // Scripts are run by cmd.exe, which reads their arguments its own way.
        let script = |p: &Path| {
            let ext = p.extension().unwrap_or_default();
            ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd")
        };
        if script(path) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        if path.components().count() > 1 {
            return Ok(if name.is_file() { name } else { path.into() });
        }
        let folder = |get: unsafe extern "system" fn(*mut u16, u32) -> u32| {
            let mut text = [0u16; 512];
            // SAFETY: no more is written than there is room for.
            let n = unsafe { get(text.as_mut_ptr(), text.len() as u32) } as usize;
            (n > 0 && n < text.len())
                .then(|| PathBuf::from(std::ffi::OsString::from_wide(&text[..n])))
        };
        let own = std::env::current_exe().ok();
        let own = own.and_then(|e| e.parent().map(Path::to_path_buf));
        let paths = std::env::var_os("PATH").unwrap_or_default();
        own.into_iter()
            .chain(folder(GetSystemDirectoryW))
            .chain(folder(GetWindowsDirectoryW))
            .chain(std::env::split_paths(&paths).filter(|p| !p.as_os_str().is_empty()))
            .map(|dir| dir.join(&name))
            .find(|p| p.is_file())
            .ok_or_else(missing)
    }

    /// A path Windows takes whatever its length.
    fn long(path: &Path) -> PathBuf {
        const MAX: usize = 247;
        let full = std::path::absolute(path).unwrap_or_else(|_| path.into());
        let text = full.as_os_str();
        if text.encode_wide().count() < MAX || text.to_string_lossy().starts_with(r"\\") {
            return path.into();
        }
        let mut whole = std::ffi::OsString::from(r"\\?\");
        whole.push(text);
        whole.into()
    }

    /// The program and its arguments in one line, each to be read back as it
    /// is by the rules of the C runtime.
    fn command_line<'a>(exe: &Path, args: impl Iterator<Item = &'a OsStr>) -> io::Result<Vec<u16>> {
        const QUOTE: u16 = b'"' as u16;
        const SLASH: u16 = b'\\' as u16;
        let mut line = vec![QUOTE];
        line.extend(exe.as_os_str().encode_wide());
        line.push(QUOTE);
        for arg in args {
            line.push(b' ' as u16);
            let quoted = arg.is_empty()
                || (arg.encode_wide()).any(|c| c == b' ' as u16 || c == b'\t' as u16);
            if quoted {
                line.push(QUOTE);
            }
            // Backslashes stand for themselves except before a quote.
            let mut slashes = 0;
            for c in arg.encode_wide() {
                if c == SLASH {
                    slashes += 1;
                } else {
                    if c == QUOTE {
                        line.extend(std::iter::repeat_n(SLASH, slashes + 1));
                    }
                    slashes = 0;
                }
                line.push(c);
            }
            if quoted {
                line.extend(std::iter::repeat_n(SLASH, slashes));
                line.push(QUOTE);
            }
        }
        if line.contains(&0) {
            let kind = io::ErrorKind::InvalidInput;
            return Err(io::Error::new(kind, "a zero in an argument"));
        }
        line.push(0);
        Ok(line)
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
        let _one = lock(&STARTING);
        // Explorer parses its command line itself and needs the quotes after the comma.
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(drop)
    }

    pub fn open(path: &Path) -> io::Result<()> {
        let _one = lock(&STARTING);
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

    pub use std::process::Child;

    pub fn spawn(program: &Program) -> io::Result<(Child, Option<File>, Option<File>)> {
        use std::os::fd::OwnedFd;
        let to = |s: Stdio| match s {
            Stdio::Null => std::process::Stdio::null(),
            Stdio::Piped => std::process::Stdio::piped(),
        };
        let mut command = Command::new(program.command.get_program());
        command
            .args(program.command.get_args())
            .stdin(std::process::Stdio::null())
            .stdout(to(program.stdout))
            .stderr(to(program.stderr));
        if let Some(dir) = program.command.get_current_dir() {
            command.current_dir(dir);
        }
        let mut child = command.spawn()?;
        let stdout = child.stdout.take().map(|p| File::from(OwnedFd::from(p)));
        let stderr = child.stderr.take().map(|p| File::from(OwnedFd::from(p)));
        Ok((child, stdout, stderr))
    }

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
    use std::time::Instant;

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

    /// Not a test of its own: says what it was given to the test below.
    #[test]
    fn says_its_arguments() {
        for arg in std::env::args_os().skip_while(|a| a != "--").skip(1) {
            println!("<{arg:?}>");
        }
        let dir = std::env::current_dir().unwrap();
        println!("in {:?}", dir.file_name().unwrap());
    }

    #[test]
    fn a_program_gets_its_arguments_and_folder_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("папка с пробелом");
        std::fs::create_dir(&dir).unwrap();
        let args = [
            "plain",
            "",
            "with space",
            "кириллица и 日本",
            r"C:\Видео\клип 1.mp4",
            r"ends with a slash\",
            r"slash\",
            r#"a "quoted" one"#,
            r#"slashes\\" and a quote"#,
            "tab\there",
            "%PATH% & | > ^",
        ];
        let mut c = command(&std::env::current_exe().unwrap(), Priority::Background);
        c.args(["--exact", "process::tests::says_its_arguments"])
            .args(["--nocapture", "--"])
            .args(args)
            .current_dir(&dir);
        let out = run(c, &CancelToken::new()).unwrap();
        assert!(out.status.success(), "{}", out.stderr);
        let said = String::from_utf8(out.stdout).unwrap();
        for arg in args {
            let whole = format!("<{:?}>", OsStr::new(arg));
            assert!(said.contains(&whole), "{whole} in {said}");
        }
        assert!(said.contains("in \"папка с пробелом\""), "{said}");
    }

    #[cfg(windows)]
    #[test]
    fn a_program_is_found_told_apart_and_ended() {
        let token = CancelToken::new();
        let cmd = |line: &str| {
            let mut c = command(Path::new("cmd"), Priority::Normal);
            c.args(["/d", "/c", line]);
            c
        };
        // Both outputs, more than a pipe holds, and the code.
        let out = run(
            cmd("(for /l %i in (1,1,9000) do @echo 0123456789) & echo bad 1>&2 & exit 7"),
            &token,
        )
        .unwrap();
        assert_eq!(out.status.code(), Some(7));
        assert_eq!(out.stdout.len(), 9000 * 12);
        assert_eq!(out.stderr.trim(), "bad");
        assert_eq!(cmd("exit 3").status().unwrap().code(), Some(3));
        // Not there, by name and by path.
        for missing in ["no-such-program-at-all", r"C:\no such folder\x.exe"] {
            let e = command(Path::new(missing), Priority::Normal).status();
            let e = e.unwrap_err().kind();
            assert_eq!(e, io::ErrorKind::NotFound, "{missing}");
        }
        // Stopped, its pipe ends at once.
        let mut c = command(Path::new("ping"), Priority::Normal);
        c.args(["-n", "60", "127.0.0.1"]).stdout(Stdio::piped());
        let mut proc = Proc::spawn(c, &token).unwrap();
        let mut pipe = proc.stdout.take().unwrap();
        let since = Instant::now();
        token.cancel();
        pipe.read_to_end(&mut Vec::new()).unwrap();
        assert!(!proc.wait().unwrap().success());
        assert!(since.elapsed() < Duration::from_secs(10));
        let late = Proc::spawn(cmd("exit"), &token).err().unwrap();
        assert_eq!(late.kind(), io::ErrorKind::Interrupted);
    }

    /// Set for [`closes_while_starting_programs`]: how long it lives, ms.
    #[cfg(windows)]
    const CLOSES_AFTER: &str = "FRAMECUT_TEST_CLOSES_AFTER";

    /// Not a test of its own: the program [`nothing_is_left_of_a_program_that_closes`]
    /// runs, which closes while its threads start others.
    #[cfg(windows)]
    #[test]
    fn closes_while_starting_programs() {
        let Some(after) = std::env::var(CLOSES_AFTER)
            .ok()
            .and_then(|v| v.parse().ok())
        else {
            return;
        };
        // Until the test has it in its job.
        let _ = io::stdin().read_line(&mut String::new());
        let (started, first) = std::sync::mpsc::channel();
        for _ in 0..8 {
            let started = started.clone();
            std::thread::spawn(move || {
                loop {
                    let mut c = command(Path::new("cmd.exe"), Priority::Normal);
                    c.args(["/d", "/c", "exit"]);
                    if let Ok(mut p) = Proc::spawn(c, &CancelToken::new()) {
                        let _ = started.send(());
                        let _ = p.wait();
                    }
                }
            });
        }
        // However busy the computer is, something has been started.
        first.recv().unwrap();
        // Then `main` returns, as FrameCut's does when its window is closed.
        std::thread::sleep(Duration::from_millis(after));
    }

    /// Closed in the middle of starting ffmpeg, the program once left it
    /// behind: made but not yet let run, it stayed so for good. Nothing waits
    /// for those being started now, so nearly every round closes in one.
    #[cfg(windows)]
    #[test]
    fn nothing_is_left_of_a_program_that_closes() {
        use std::io::Write;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            JobObjectBasicAccountingInformation, QueryInformationJobObject, TerminateJobObject,
        };

        let mut left = Vec::new();
        for round in 0..24u64 {
            // Everything the program starts is counted in this job.
            // SAFETY: plain Win32 calls; the job is closed below.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            assert!(!job.is_null());
            let mut program = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "process::tests::closes_while_starting_programs",
                    "--nocapture",
                ])
                .env(CLOSES_AFTER, (round * 3).to_string())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            // SAFETY: both handles are open.
            let taken = unsafe { AssignProcessToJobObject(job, program.as_raw_handle() as _) };
            assert_ne!(taken, 0);
            program.stdin.take().unwrap().write_all(b"\n").unwrap();
            let status = program.wait().unwrap();
            assert!(status.success(), "{status}");
            let running = || {
                // SAFETY: a plain structure with its own size.
                unsafe {
                    let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                    let ok = QueryInformationJobObject(
                        job,
                        JobObjectBasicAccountingInformation,
                        (&raw mut info).cast(),
                        size_of_val(&info) as u32,
                        std::ptr::null_mut(),
                    );
                    assert_ne!(ok, 0);
                    assert!(info.TotalProcesses > 1, "it started nothing");
                    info.ActiveProcesses
                }
            };
            // Those that run are ended with it, in a moment.
            let since = Instant::now();
            while running() > 0 && since.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(10));
            }
            if running() > 0 {
                left.push((round, running()));
            }
            // SAFETY: the job made above; nothing of it is to outlive the test.
            unsafe {
                TerminateJobObject(job, 1);
                CloseHandle(job);
            }
        }
        assert!(left.is_empty(), "left behind (round, how many): {left:?}");
    }
}
