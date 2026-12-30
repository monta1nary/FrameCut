//! Where the file goes: the temporary file, the room on the drive, the final name
//! and the copies in other folders.

use super::*;

/// Unfinished files start with this, next to where the result goes: a crash
/// leaves only them, never half a video under the final name.
pub const TEMP_PREFIX: &str = ".framecut-";

pub(super) const TEMP_EXT: &str = ".tmp";

/// `.framecut-<pid>-<n>.tmp` next to `final_path`. The process id tells
/// [`remove_leftovers`] whether its writer is still running.
pub(crate) fn temp_path(final_path: &Path) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    final_path.with_file_name(format!(
        "{TEMP_PREFIX}{}-{n}{nanos:09}{TEMP_EXT}",
        std::process::id()
    ))
}

/// The process that writes an unfinished file: `.framecut-<pid>-<n>.tmp`,
/// and before 0.5 `<name>.framecut-<pid>-<n>.part`.
pub(super) fn temp_writer(name: &str) -> Option<u32> {
    let rest = match name.strip_prefix(TEMP_PREFIX) {
        Some(rest) => rest.strip_suffix(TEMP_EXT)?,
        None => name.strip_suffix(".part")?.rsplit_once(TEMP_PREFIX)?.1,
    };
    let (pid, n) = rest.split_once('-')?;
    n.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    pid.parse().ok()
}

/// Deletes in `dirs` the unfinished files of exports whose program is no
/// longer running (it crashed, or the power went). Returns how many.
pub fn remove_leftovers(dirs: &[PathBuf]) -> usize {
    let mut removed = 0;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(pid) = temp_writer(&name) else {
                continue;
            };
            if !process::is_running(pid)
                && entry.path().is_file()
                && std::fs::remove_file(entry.path()).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}

/// "E:", or "\\server\share": the disk a folder is on, as people name it.
pub fn drive_name(dir: &Path) -> String {
    use std::path::{Component, Prefix};
    match dir.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                format!("{}:", char::from(d).to_ascii_uppercase())
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                format!(
                    r"\\{}\{}",
                    server.to_string_lossy(),
                    share.to_string_lossy()
                )
            }
            _ => p.as_os_str().to_string_lossy().into_owned(),
        },
        _ => dir
            .ancestors()
            .last()
            .map(|r| r.display().to_string())
            .unwrap_or_default(),
    }
}

/// Room asked for on top of the expected size.
pub(super) const SPACE_MARGIN: f64 = 0.10;

/// Bytes a file of about `expected` bytes needs free, with the margin.
pub fn space_needed(expected: u64) -> u64 {
    (expected as f64 * (1.0 + SPACE_MARGIN)).ceil() as u64
}

/// «На диске E: не хватает места: нужно около 1,2 ГБ, свободно 0,8 ГБ»,
/// when `free` is less than `need`. Both in the same unit, so they compare.
pub fn space_shortage(drive: &str, need: u64, free: u64) -> Option<String> {
    if free >= need {
        return None;
    }
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let text = |bytes: u64| {
        if need as f64 >= GB {
            crate::tr!(
                "unit.gb",
                value = crate::i18n::decimal(bytes as f64 / GB, 1)
            )
        } else {
            crate::i18n::size(bytes)
        }
    };
    Some(crate::tr!(
        "export.no_space",
        drive = drive,
        need = text(need),
        free = text(free)
    ))
}

/// About how big the result will be; `None` when it cannot be told.
pub(super) fn expected_size(job: &Job) -> Option<u64> {
    if job.settings.mode == ExportMode::FitSize {
        return Some((job.settings.size_limit_mb * 1024.0 * 1024.0) as u64);
    }
    match job.settings.format {
        OutputFormat::Gif => {
            return Some(estimate_gif(
                &job.info,
                job.settings.gif,
                job.start,
                job.end,
            ));
        }
        OutputFormat::WebM => return estimate_webm(&job.info, &job.settings, job.start, job.end),
        OutputFormat::Mp4 => {}
    }
    let input = crate::estimate::Input {
        info: &job.info,
        settings: &job.settings,
        start: job.start,
        end: job.end,
        sizes: None,
        keyframe: None,
    };
    crate::estimate::estimate(&input).map(|e| e.bytes)
}

/// Every disk the file goes to has room for it (each folder on it, a copy).
pub(super) fn check_space(job: &Job, dest: &Dest) -> Result<(), Failure> {
    let Some(expected) = expected_size(job) else {
        return Ok(());
    };
    let mut drives: Vec<(String, &Path, u64)> = Vec::new();
    for dir in std::iter::once(&dest.main).chain(&dest.others) {
        let drive = drive_name(dir);
        match drives.iter_mut().find(|d| d.0 == drive) {
            Some(d) => d.2 += space_needed(expected),
            None => drives.push((drive, dir, space_needed(expected))),
        }
    }
    for (drive, dir, need) in drives {
        if let Some(message) =
            process::free_space(dir).and_then(|free| space_shortage(&drive, need, free))
        {
            return Err(Failure::new(message, None));
        }
    }
    Ok(())
}

/// How long to wait for another program to let go of the finished file.
pub(crate) const RELEASE_PATIENCE: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 1 } else { 15 });

/// What a finished file may do to those already there.
#[derive(Clone, Copy)]
pub(super) struct Place<'a> {
    /// See [`Job::replace`].
    pub(super) replace: &'a [PathBuf],
    /// Never replaced.
    pub(super) source: &'a Path,
    /// Until the file has its name, the export can be stopped.
    pub(super) cancel: &'a CancelToken,
}

/// Moves the finished temporary file to its final name in `dir`. Someone may
/// have created a file with the same name meanwhile, and another program may be
/// looking into the new file for a moment. A file that is replaced is there
/// until the new one takes its place, in one step.
pub(super) fn finish_file(
    tmp: &Path,
    dir: &Path,
    base: &str,
    container: Container,
    place: Place,
) -> Result<PathBuf, String> {
    let patiently = |op: &dyn Fn() -> std::io::Result<()>| {
        process::retry_while_busy(RELEASE_PATIENCE, || {
            if place.cancel.is_cancelled() {
                return Err(std::io::Error::other("cancelled"));
            }
            op()
        })
    };
    let failed = |e: std::io::Error| {
        if process::is_busy(&e) {
            crate::i18n::t("export.file_busy").to_string()
        } else {
            crate::tr!("export.save_failed", error = e)
        }
    };
    let plain = dir.join(format!("{base}.{}", container.extension()));
    if place.replace.contains(&plain)
        && plain.is_file()
        && !crate::trash::same_file(&plain, place.source)
    {
        return match patiently(&|| std::fs::rename(tmp, &plain)) {
            Ok(()) => Ok(plain),
            Err(e) => Err(failed(e)),
        };
    }
    let mut target = output_path_base(dir, base, container, Path::exists);
    loop {
        match patiently(&|| process::rename_no_replace(tmp, &target)) {
            Ok(()) => return Ok(target),
            Err(e) if place.cancel.is_cancelled() => return Err(failed(e)),
            Err(_) if target.exists() => {
                target = output_path_base(dir, base, container, Path::exists);
            }
            Err(e) => return Err(failed(e)),
        }
    }
}

/// [`finish_file`] for the file all the work went into: when the one it
/// should replace cannot be (a player has it open), it gets a number instead
/// of being lost. The second value says so.
pub(super) fn finish_main(
    tmp: &Path,
    dir: &Path,
    base: &str,
    container: Container,
    place: Place,
) -> Result<(PathBuf, Option<String>), String> {
    match finish_file(tmp, dir, base, container, place) {
        Err(why) if !place.replace.is_empty() && !place.cancel.is_cancelled() => {
            crate::applog::warn(format_args!("the old file could not be replaced: {why}"));
            let numbered = Place {
                replace: &[],
                ..place
            };
            let path = finish_file(tmp, dir, base, container, numbered)?;
            let old = format!("{base}.{}", container.extension());
            Ok((path, Some(crate::tr!("export.not_replaced", file = old))))
        }
        done => Ok((done?, None)),
    }
}

/// A file with its final name.
#[derive(Debug)]
pub struct Delivered {
    pub path: PathBuf,
    pub copies: Vec<Copied>,
    /// It should have replaced a file and could not.
    pub warning: Option<String>,
}

/// Keeps a result that is over the limit: gives it its final name and copies
/// it to the other folders. `source`: the file it was made from, by the name
/// it has now.
pub fn keep_oversized(o: &Oversized, source: &Path) -> Result<Delivered, String> {
    let never = CancelToken::new();
    let place = Place {
        replace: &o.replace,
        source,
        cancel: &never,
    };
    let (path, warning) = finish_main(&o.tmp, &o.dir, &o.base, o.container, place)?;
    let mut copies = o.failed.clone();
    copies.extend(copy_out(
        &path,
        &o.copy_to,
        &o.base,
        o.container,
        place,
        &mut |_| {},
        0.0,
    ));
    Ok(Delivered {
        path,
        copies: sorted(copies, &o.order),
        warning,
    })
}

/// Whether a file can be created in `dir`: a test file is made and removed.
pub fn check_writable(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(crate::i18n::t("export.no_folder").into());
    }
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let probe = dir.join(format!(
        ".framecut-write-test-{}-{nanos}",
        std::process::id()
    ));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => Err(io_reason(&e)),
    }
}

/// What a failed write or copy means, in words.
pub(super) fn io_reason(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => crate::i18n::t("export.disk_full").into(),
        std::io::ErrorKind::PermissionDenied => crate::i18n::t("export.no_folder_access").into(),
        std::io::ErrorKind::NotFound => crate::i18n::t("export.no_folder").into(),
        _ => crate::tr!("export.write_failed", error = e),
    }
}

/// The folder the file is made in, the other writable folders, and those
/// that cannot be written to. The first folder asked for is used if it can
/// be; otherwise the next one that can.
pub(super) fn targets(job: &Job) -> Result<(PathBuf, Vec<PathBuf>, Vec<Copied>), Failure> {
    let mut good = Vec::new();
    let mut failed = Vec::new();
    for dir in std::iter::once(&job.dir).chain(&job.copy_to) {
        if good.iter().any(|g: &PathBuf| g == dir) {
            continue;
        }
        match check_writable(dir) {
            Ok(()) => good.push(dir.clone()),
            Err(reason) => failed.push(Copied {
                dir: dir.clone(),
                result: Err(reason),
            }),
        }
    }
    if good.is_empty() {
        let message = match failed.as_slice() {
            [one] => crate::tr!(
                "export.save_into_failed",
                folder = one.dir.display(),
                error = one.result.clone().unwrap_err()
            ),
            _ => crate::i18n::t("export.no_folder_writable").into(),
        };
        return Err(Failure::new(message, None));
    }
    let main = good.remove(0);
    Ok((main, good, failed))
}

/// Copies the finished file into each folder, under a temporary name first
/// and its final (numbered, if taken and not to be replaced) name once
/// complete. The file is made: this is not stopped halfway.
pub(super) fn copy_out(
    file: &Path,
    dirs: &[PathBuf],
    base: &str,
    container: Container,
    place: Place,
    on_progress: &mut dyn FnMut(Stage),
    start: f64,
) -> Vec<Copied> {
    let never = CancelToken::new();
    let place = Place {
        cancel: &never,
        ..place
    };
    let total = dirs.len();
    dirs.iter()
        .enumerate()
        .map(|(k, dir)| {
            on_progress(Stage::Copying {
                fraction: start + (1.0 - start) * k as f64 / total as f64,
                done: k,
                total,
            });
            let guess = output_path_base(dir, base, container, Path::exists);
            let tmp = temp_path(&guess);
            let result = match std::fs::copy(file, &tmp) {
                Ok(_) => finish_file(&tmp, dir, base, container, place),
                Err(e) => Err(io_reason(&e)),
            };
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            Copied {
                dir: dir.clone(),
                result,
            }
        })
        .collect()
}

/// The copies in the order the folders were asked for.
pub(super) fn sorted(mut copies: Vec<Copied>, order: &[PathBuf]) -> Vec<Copied> {
    copies.sort_by_key(|c| order.iter().position(|d| *d == c.dir).unwrap_or(usize::MAX));
    copies
}

/// Gives the made file its final name, then copies it to the other folders.
#[allow(clippy::too_many_arguments)]
pub(super) fn deliver(
    tmp: &Path,
    job: &Job,
    main: &Path,
    others: &[PathBuf],
    failed: Vec<Copied>,
    container: Container,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Stage),
) -> Result<Delivered, String> {
    on_progress(if others.is_empty() {
        Stage::Finishing
    } else {
        Stage::Copying {
            fraction: ENCODE_SHARE_WITH_COPIES,
            done: 0,
            total: others.len(),
        }
    });
    let base = job.base_name();
    let place = Place {
        replace: &job.replace,
        source: &job.info.path,
        cancel,
    };
    let (path, warning) = finish_main(tmp, main, &base, container, place)?;
    let mut copies = failed;
    copies.extend(copy_out(
        &path,
        others,
        &base,
        container,
        place,
        on_progress,
        ENCODE_SHARE_WITH_COPIES,
    ));
    Ok(Delivered {
        path,
        copies: sorted(copies, &order(job)),
        warning,
    })
}

/// Why a finished file did not get its name: stopped at the last moment, or
/// `message`. The file goes.
pub(super) fn undelivered(
    message: String,
    log: Option<PathBuf>,
    cancel: &CancelToken,
    tmp: &Path,
) -> Failure {
    if cancel.is_cancelled() {
        Failure::cancelled().discarding(tmp)
    } else {
        Failure::new(message, log).discarding(tmp)
    }
}

pub(super) fn order(job: &Job) -> Vec<PathBuf> {
    std::iter::once(job.dir.clone())
        .chain(job.copy_to.iter().cloned())
        .collect()
}

/// Squeezes encoding's progress into its share of the bar when copies follow.
pub(super) fn scaled(on_progress: &mut dyn FnMut(Stage), copies: usize) -> impl FnMut(Stage) + '_ {
    move |stage| {
        if copies == 0 {
            return on_progress(stage);
        }
        let share = ENCODE_SHARE_WITH_COPIES;
        on_progress(match stage {
            Stage::Encoding {
                fraction,
                remaining,
                pass,
            } => Stage::Encoding {
                fraction: fraction * share,
                remaining: remaining.map(|r| r / share),
                pass,
            },
            Stage::Finishing => Stage::Copying {
                fraction: share,
                done: 0,
                total: copies,
            },
            other => other,
        })
    }
}

/// Deletes a result that is over the limit. False when it could not be deleted.
pub fn discard_oversized(o: &Oversized) -> bool {
    process::remove_file_patiently(&o.tmp)
}

/// Where an export's file goes: see [`targets`].
pub(super) struct Dest {
    pub(super) main: PathBuf,
    pub(super) others: Vec<PathBuf>,
    pub(super) failed: Vec<Copied>,
}
