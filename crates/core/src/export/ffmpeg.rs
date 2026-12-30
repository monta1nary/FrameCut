//! One run of ffmpeg: its log, progress, load on the computer and work folder, and
//! what its result or its error means.

use super::*;

/// A finished file shorter or longer than asked for by more than 0.3 s (or a
/// frame, when frames are longer): something went wrong, though the file
/// plays. The file is kept; this says so.
pub fn check_duration(tools: &FfTools, path: &Path, expected: f64, frame: f64) -> Option<String> {
    let made = probe::probe(tools, path, &CancelToken::new())
        .ok()?
        .duration;
    let off = made - expected;
    (off.abs() > DURATION_SLACK.max(frame)).then(|| {
        crate::tr!(
            "export.duration_off",
            made = crate::i18n::seconds(made),
            expected = crate::i18n::seconds(expected),
        )
    })
}

/// See [`check_duration`].
pub(super) const DURATION_SLACK: f64 = 0.3;

/// Turns ffmpeg's log into something a person can act on.
pub fn explain(log: &str) -> String {
    let lower = log.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    let reason = if has(&["no space left", "not enough space", "disk full"]) {
        crate::i18n::t("export.disk_full")
    } else if has(&["permission denied", "access is denied"]) {
        crate::i18n::t("export.no_access")
    } else if has(&[
        "error while opening encoder",
        "could not open encoder",
        "openencodesessionex",
        "no capable devices",
        "nvenc",
        "error initializing output stream",
    ]) {
        crate::i18n::t("export.encoder_failed")
    } else if has(&[
        "not currently supported in container",
        "could not write header",
    ]) {
        crate::i18n::t("export.bad_container")
    } else if has(&["moov atom not found"]) {
        crate::i18n::t("probe.unfinished_mp4")
    } else if has(&[
        "decoder (codec",
        "unknown decoder",
        "no decoder",
        "codec not currently supported",
        "unsupported codec",
    ]) {
        crate::i18n::t("export.unknown_codec")
    } else if has(&["invalid data found", "error while decoding"]) {
        crate::i18n::t("export.bad_source")
    } else if has(&["no such file or directory"]) {
        crate::i18n::t("export.source_gone")
    } else {
        crate::i18n::t("export.ffmpeg_failed")
    };
    let detail = log
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("[error]") || l.starts_with("[fatal]"))
        .or_else(|| log.lines().rev().map(str::trim).find(|l| !l.is_empty()));
    match detail {
        Some(detail) => format!("{reason}\n{detail}"),
        None => reason.to_string(),
    }
}

pub(super) fn display_command(program: &Path, args: &[OsString]) -> String {
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(|a| {
            let a = a.to_string_lossy();
            if a.contains([' ', ';', '[']) {
                format!("\"{a}\"")
            } else {
                a.into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Copies ffmpeg's stderr into the log file, keeping the text for the error message.
pub(super) fn log_writer(
    mut pipe: impl Read + Send + 'static,
    mut file: std::fs::File,
) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(n) = pipe.read(&mut chunk) {
            if n == 0 {
                break;
            }
            let _ = file.write_all(&chunk[..n]);
            if all.len() < 4 * 1024 * 1024 {
                all.extend_from_slice(&chunk[..n]);
            }
        }
        String::from_utf8_lossy(&all).into_owned()
    })
}

pub(crate) struct Attempt {
    pub(crate) ok: bool,
    pub(crate) log_text: String,
}

/// Where one ffmpeg run sits in the whole export's progress bar.
#[derive(Clone, Copy)]
pub(crate) struct Span {
    /// Share of the bar before this run, and this run's share.
    pub(super) offset: f64,
    pub(super) share: f64,
    pub(super) pass: Pass,
    /// When the export started; the remaining time counts from there.
    pub(super) started: Instant,
}

impl Span {
    pub(crate) fn whole(started: Instant) -> Self {
        Self {
            offset: 0.0,
            share: 1.0,
            pass: Pass::Only,
            started,
        }
    }

    /// This run writes the file (a first pass only learns the picture): its
    /// end is the index moved to the front.
    pub(super) fn last(&self) -> bool {
        self.pass != Pass::First
    }
}

/// Exports run below normal priority (Settings, on by default).
pub(super) static LOW_PRIORITY: AtomicBool = AtomicBool::new(true);

/// Processor threads an export may use; 0: ffmpeg's own choice.
pub(super) static THREADS: AtomicUsize = AtomicUsize::new(0);

/// How hard exports from now on may load the computer: below normal
/// priority, so a game in front keeps its frames, and how many threads. The
/// program's own window keeps its priority.
pub fn set_load(low_priority: bool, threads: crate::config::ExportThreads) {
    static CORES: OnceLock<usize> = OnceLock::new();
    let cores = *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()));
    LOW_PRIORITY.store(low_priority, Ordering::Relaxed);
    THREADS.store(threads.count(cores).unwrap_or(0), Ordering::Relaxed);
}

/// `args` limited to `n` threads: for the decoding of each input, for the
/// encoders (before the output, the last argument) and for x265, which keeps
/// pools of its own.
pub(super) fn limit_threads(args: &[OsString], n: usize) -> Vec<OsString> {
    let count = OsString::from(n.to_string());
    let mut out = Vec::with_capacity(args.len() + 8);
    let mut x265 = false;
    for (k, arg) in args.iter().enumerate() {
        if arg == "-i" || k + 1 == args.len() {
            out.extend([OsString::from("-threads"), count.clone()]);
        }
        if x265 {
            let mut params = arg.clone();
            params.push(format!(":pools={n}"));
            out.push(params);
            x265 = false;
            continue;
        }
        x265 = arg == "-x265-params";
        out.push(arg.clone());
    }
    out
}

/// Runs ffmpeg, reporting progress. The log is appended to, so the passes of
/// one export share a file. `cwd` is the folder ffmpeg runs in.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_ffmpeg(
    tools: &FfTools,
    args: &[OsString],
    duration: f64,
    log_path: &Path,
    cwd: Option<&Path>,
    span: Span,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
) -> std::io::Result<Attempt> {
    let threads = THREADS.load(Ordering::Relaxed);
    let limited;
    let args = if threads > 0 {
        limited = limit_threads(args, threads);
        &limited[..]
    } else {
        args
    };
    let shown = display_command(&tools.ffmpeg, args);
    crate::applog::info(format_args!("ffmpeg: {shown}"));
    let mut log = match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
    {
        Ok(log) => log,
        Err(e) => {
            crate::applog::error(format_args!("export log {}: {e}", log_path.display()));
            return Err(e);
        }
    };
    writeln!(log, "{shown}\n")?;
    // The output, written under a temporary name: a crash deletes it.
    if let Some(out) = args.last().map(Path::new)
        && out
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(TEMP_PREFIX))
    {
        process::track_unfinished(out);
    }

    let priority = if LOW_PRIORITY.load(Ordering::Relaxed) {
        Priority::Background
    } else {
        Priority::Normal
    };
    let mut command = process::command(&tools.ffmpeg, priority);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut proc = match Proc::spawn(command, cancel) {
        Ok(proc) => proc,
        Err(e) => {
            crate::applog::error(format_args!("ffmpeg did not start: {e}"));
            return Err(e);
        }
    };
    let stderr = proc.stderr.take().map(|pipe| log_writer(pipe, log));
    if let Some(stdout) = proc.stdout.take() {
        let mut furthest = 0.0;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(us) = line.strip_prefix("out_time_us=") {
                let Some(own) = reached(us, duration, &mut furthest) else {
                    continue;
                };
                let fraction = span.offset + own * span.share;
                let elapsed = span.started.elapsed().as_secs_f64();
                let remaining = (fraction > 0.02).then_some(elapsed * (1.0 - fraction) / fraction);
                if own >= 0.999 && span.last() {
                    on_progress(Stage::Finishing);
                } else {
                    on_progress(Stage::Encoding {
                        fraction,
                        remaining,
                        pass: span.pass,
                    });
                }
            } else if line == "progress=end" && span.last() {
                on_progress(Stage::Finishing);
            }
        }
    }
    let status = proc.wait()?;
    let log_text = stderr.and_then(|t| t.join().ok()).unwrap_or_default();
    let code = status.code().map_or("-".into(), |c| c.to_string());
    if status.success() {
        crate::applog::info(format_args!("ffmpeg: exit code {code}"));
    } else if cancel.is_cancelled() {
        crate::applog::info(format_args!("ffmpeg: cancelled, exit code {code}"));
    } else {
        let tail = crate::applog::tail(&log_text, crate::report::STDERR_LINES);
        crate::applog::warn(format_args!("ffmpeg: exit code {code}\n{tail}"));
        crate::report::record_failure(&shown, &log_text);
    }
    Ok(Attempt {
        ok: status.success(),
        log_text,
    })
}

/// The share of `duration` a run has reached, from ffmpeg's `out_time_us`;
/// `None` before anything is written ("N/A"). It names now the picture's
/// time, now the sound's, so it may be a little less than before: the
/// furthest so far counts.
pub(super) fn reached(us: &str, duration: f64, furthest: &mut f64) -> Option<f64> {
    let us: f64 = us.trim().parse().ok()?;
    *furthest = (us / 1e6 / duration).clamp(0.0, 1.0).max(*furthest);
    Some(*furthest)
}

/// A folder of its own for one export's two-pass statistics, removed when
/// dropped: after success, failure and cancelling alike.
pub(super) struct WorkDir(pub(super) PathBuf);

/// Longest work folder an encoder is given. x264 and x265 open their
/// statistics with the old file calls, which stop at 260 characters with
/// the file's own name; ffmpeg itself and Rust have no such limit.
pub(super) const WORK_DIR_MAX: usize = 200;

impl WorkDir {
    pub(super) fn create(parent: &Path) -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("framecut-2pass-{}-{nanos}", std::process::id());
        let mut dir = parent.join(&name);
        if !fits_old_paths(&dir) {
            let fallback = std::env::temp_dir().join(&name);
            crate::applog::warn(format_args!(
                "work folder too long ({} characters), using {}",
                path_len(&dir),
                fallback.display()
            ));
            dir = fallback;
        }
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

/// Characters of a path, as Windows counts them.
pub(super) fn path_len(path: &Path) -> usize {
    path.as_os_str().to_string_lossy().encode_utf16().count()
}

pub(super) fn fits_old_paths(dir: &Path) -> bool {
    path_len(dir) <= WORK_DIR_MAX
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = process::retry_while_busy(std::time::Duration::from_secs(5), || {
            match std::fs::remove_dir_all(&self.0) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        });
    }
}
