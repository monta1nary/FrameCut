//! Self-update (beta): downloads a release's zip and its checksum, unpacks
//! it into a temporary folder, and — only after the user said so — puts the
//! new program in place of the running one, keeping the old one as
//! `framecut.old.exe` to go back to.
//!
//! The steps, each written to the log with the `updater` tag:
//! 1. [`download`]: `FrameCut-X.Y.Z.zip` and `FrameCut-X.Y.Z.zip.sha256` of
//!    the release into `%TEMP%\FrameCut-update-<random>`; the zip's SHA-256
//!    must be the published one; unpacked, it must hold `framecut.exe`.
//!    When the release has [`MANIFEST_ASSET`] and the program's ffmpeg.exe
//!    and ffprobe.exe are the ones it names, the small
//!    `FrameCut-X.Y.Z-app.zip` (no ffmpeg) is downloaded instead; without
//!    the manifest, always the full zip.
//! 2. [`install`]: the running `framecut.exe` is renamed to
//!    `framecut.old.exe` (Windows lets a running program be renamed) and the
//!    new one copied in; ffmpeg, ffprobe and the licenses only when they
//!    differ. A file in use is put beside its old one (`.update-new`) and
//!    swapped at the next start. Any failure puts everything back.
//! 3. [`write_pending`] (from, to, the release's notes for «Что нового») and
//!    [`watch_launch`]; the new program is started with [`CLEANUP_ARG`] and
//!    this one exits.
//! 4. The new program: [`on_start`] decides whether the last start of this
//!    version failed (then the old one is put back); after
//!    [`CONFIRM_AFTER`] of normal work [`confirm_launch`]; [`cleanup`] takes
//!    away what the update left (backups, the temporary folder).

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::CancelToken;
use crate::update::{self, Asset, Progress, Release};

/// The previous version, kept for «Откатить на предыдущую версию».
pub const OLD_EXE: &str = "framecut.old.exe";
/// The version rolled back from, taken away at the next start.
const ROLLED_BACK_EXE: &str = "framecut.rolledback.exe";
/// A file replaced by the update, until the update is through.
const BACKUP_SUFFIX: &str = ".update-old";
/// A new file that could not take its place (in use): swapped at the next start.
const NEW_SUFFIX: &str = ".update-new";
/// In `%APPDATA%\FrameCut`: what was updated, for «Что нового».
pub const PENDING_FILE: &str = "pending_update.json";
/// In `%APPDATA%\FrameCut`: whether the updated version has started well.
pub const LAUNCH_FILE: &str = "update_launch.json";
/// The temporary folders' names start so.
pub const TEMP_PREFIX: &str = "FrameCut-update-";
/// A start is good once the program has worked this long.
pub const CONFIRM_AFTER: Duration = Duration::from_secs(10);
/// The argument the new program is started with after an update.
pub const CLEANUP_ARG: &str = "--cleanup-old";
/// The argument the old program is started with after putting it back.
pub const FAILED_ARG: &str = "--update-failed";

fn log(what: fmt::Arguments<'_>) {
    crate::applog::info(format_args!("updater: {what}"));
}

fn log_warn(what: fmt::Arguments<'_>) {
    crate::applog::warn(format_args!("updater: {what}"));
}

/// Why an update could not be downloaded.
#[derive(Debug)]
pub enum Error {
    /// The release has no such file.
    MissingAsset(String),
    Download(update::Error),
    /// The zip is not what its checksum says (or the checksum is unreadable).
    Checksum,
    Unpack(String),
    /// The zip holds no `framecut.exe`.
    NoProgram,
    Cancelled,
    Disk(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::MissingAsset(name) => crate::tr!("selfupdate.missing_asset", name = name),
            Self::Download(e) => crate::tr!("selfupdate.download_failed", why = e),
            Self::Checksum => crate::i18n::t("selfupdate.checksum").to_string(),
            Self::Unpack(why) => crate::tr!("selfupdate.unpack_failed", why = why),
            Self::NoProgram => crate::i18n::t("selfupdate.no_program").to_string(),
            Self::Cancelled => crate::i18n::t("update.cancelled").to_string(),
            Self::Disk(why) => crate::tr!("selfupdate.disk", why = why),
        };
        f.write_str(&text)
    }
}

impl Error {
    /// The release page is the way out: the files are not as they should be.
    pub fn offers_page(&self) -> bool {
        matches!(
            self,
            Self::MissingAsset(_) | Self::Checksum | Self::NoProgram | Self::Unpack(_)
        )
    }
}

/// The release's zip and its checksum file.
pub fn assets_of(release: &Release) -> Result<(&Asset, &Asset), Error> {
    let zip = format!("FrameCut-{}.zip", release.version);
    zip_and_sum(release, &zip)
}

/// The file `zip` of the release and its `.sha256`.
fn zip_and_sum<'a>(release: &'a Release, zip: &str) -> Result<(&'a Asset, &'a Asset), Error> {
    let sum = format!("{zip}.sha256");
    let find = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| Error::MissingAsset(name.to_string()))
    };
    Ok((find(zip)?, find(&sum)?))
}

/// What a release says about its ffmpeg, so an update can leave it alone.
pub const MANIFEST_ASSET: &str = "release-manifest.json";

/// `release-manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub ffmpeg_sha256: String,
    pub ffprobe_sha256: String,
    /// `FrameCut-X.Y.Z.zip`: everything.
    pub full_asset: String,
    /// `FrameCut-X.Y.Z-app.zip`: everything but ffmpeg.
    pub app_asset: String,
}

/// Reads a manifest; `None` when it is not one.
pub fn parse_manifest(text: &str) -> Option<Manifest> {
    let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    (hex(&m.ffmpeg_sha256) && hex(&m.ffprobe_sha256)).then_some(m)
}

/// The SHA-256 of the program's own ffmpeg.exe and ffprobe.exe; `None`
/// for one that is not there.
pub fn local_tools(app_dir: &Path) -> (Option<String>, Option<String>) {
    let sum = |name: &str| {
        crate::sha256::file(&app_dir.join(name))
            .ok()
            .map(|h| crate::sha256::hex(&h))
    };
    (sum("ffmpeg.exe"), sum("ffprobe.exe"))
}

/// Which zip to download: the small one only when the release says which
/// ffmpeg it has and that is the one in place; the full one otherwise.
/// Returns the zip, its checksum and whether it is the small one.
pub fn choose_assets<'a>(
    release: &'a Release,
    manifest: Option<&Manifest>,
    local: &(Option<String>, Option<String>),
) -> Result<(&'a Asset, &'a Asset, bool), Error> {
    let same = |have: &Option<String>, want: &str| {
        have.as_deref()
            .is_some_and(|h| crate::ffmpeg_pin::same_sha256(h, want))
    };
    if let Some(m) = manifest
        && m.version == release.version
        && same(&local.0, &m.ffmpeg_sha256)
        && same(&local.1, &m.ffprobe_sha256)
        && let Ok((zip, sum)) = zip_and_sum(release, &m.app_asset)
    {
        return Ok((zip, sum, true));
    }
    let (zip, sum) = assets_of(release)?;
    Ok((zip, sum, false))
}

/// A downloaded, checked and unpacked update.
#[derive(Debug, Clone, PartialEq)]
pub struct Staged {
    /// The temporary folder, taken away once the update is through.
    pub temp: PathBuf,
    /// The folder of the unpacked program (with `framecut.exe`).
    pub root: PathBuf,
    pub version: String,
    pub notes: String,
}

/// A new folder `%TEMP%\FrameCut-update-<random>`.
fn new_temp() -> Result<PathBuf, Error> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tag = u64::from(nanos) ^ (u64::from(std::process::id()) << 32);
    let dir = std::env::temp_dir().join(format!("{TEMP_PREFIX}{tag:016x}"));
    std::fs::create_dir_all(&dir).map_err(|e| Error::Disk(e.to_string()))?;
    Ok(dir)
}

/// Writes into a file and hashes what goes in.
struct Hashing {
    file: std::io::BufWriter<std::fs::File>,
    hash: crate::sha256::Sha256,
}

impl Write for Hashing {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(buf)?;
        self.hash.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Downloads `release`'s zip into a new temporary folder, checks it against
/// its published SHA-256 and unpacks it. `progress` follows the zip;
/// `cancel` stops it. On any failure the temporary folder is taken away.
pub fn download(
    release: &Release,
    agent: &str,
    app_dir: Option<&Path>,
    progress: &mut dyn FnMut(Progress),
    cancel: &CancelToken,
) -> Result<Staged, Error> {
    // The manifest first: with the same ffmpeg in place, the small zip will do.
    let manifest = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(MANIFEST_ASSET))
        .and_then(|asset| {
            let mut text = Vec::new();
            update::download(&asset.url, agent, &mut text, &mut |_| {}, cancel).ok()?;
            parse_manifest(&String::from_utf8_lossy(&text))
        });
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let local = match (&manifest, app_dir) {
        (Some(_), Some(dir)) => local_tools(dir),
        _ => (None, None),
    };
    let (zip, sum, small) = choose_assets(release, manifest.as_ref(), &local)?;
    log(format_args!(
        "{}",
        match (&manifest, small) {
            (None, _) => "no release manifest: the full zip".to_string(),
            (Some(_), true) => "ffmpeg in place is the release's: the zip without ffmpeg".into(),
            (Some(_), false) => "ffmpeg differs from the release's: the full zip".into(),
        }
    ));
    let temp = new_temp()?;
    log(format_args!(
        "downloading {} ({} bytes) into {}",
        zip.url,
        zip.size,
        temp.display()
    ));
    let result = (|| {
        let mut sum_text = Vec::new();
        update::download(&sum.url, agent, &mut sum_text, &mut |_| {}, cancel)
            .map_err(|e| failed_download(e, cancel))?;
        let expected =
            crate::sha256::parse_sum(&String::from_utf8_lossy(&sum_text)).ok_or(Error::Checksum)?;
        let zip_path = temp.join(&zip.name);
        let file = std::fs::File::create(&zip_path).map_err(|e| Error::Disk(e.to_string()))?;
        let mut sink = Hashing {
            file: std::io::BufWriter::new(file),
            hash: crate::sha256::Sha256::new(),
        };
        update::download(&zip.url, agent, &mut sink, progress, cancel)
            .map_err(|e| failed_download(e, cancel))?;
        sink.flush().map_err(|e| Error::Disk(e.to_string()))?;
        let got = sink.hash.finish();
        if got != expected {
            log_warn(format_args!(
                "checksum mismatch: expected {}, got {}",
                crate::sha256::hex(&expected),
                crate::sha256::hex(&got)
            ));
            return Err(Error::Checksum);
        }
        log(format_args!(
            "checksum {} matches",
            crate::sha256::hex(&got)
        ));
        let root = stage(&zip_path, &temp.join("unpacked"))?;
        // The zip is not needed once unpacked.
        let _ = std::fs::remove_file(&zip_path);
        Ok(Staged {
            temp: temp.clone(),
            root,
            version: release.version.clone(),
            notes: release.notes.clone(),
        })
    })();
    match &result {
        Ok(staged) => log(format_args!("staged in {}", staged.root.display())),
        Err(e) => {
            log_warn(format_args!("download failed: {e:?}"));
            remove_temp(&temp);
        }
    }
    result
}

fn failed_download(e: update::Error, cancel: &CancelToken) -> Error {
    if cancel.is_cancelled() {
        Error::Cancelled
    } else {
        Error::Download(e)
    }
}

/// Takes a temporary folder away (with what is in it).
pub fn remove_temp(dir: &Path) {
    if dir
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with(TEMP_PREFIX))
        && let Err(e) = std::fs::remove_dir_all(dir)
    {
        log_warn(format_args!("could not remove {}: {e}", dir.display()));
    }
}

/// Unpacks `zip` into `out` and finds the program in it: the folder with
/// `framecut.exe` (any case), at most two folders deep.
pub fn stage(zip: &Path, out: &Path) -> Result<PathBuf, Error> {
    crate::unzip::extract(zip, out).map_err(|e| Error::Unpack(e.to_string()))?;
    find_program(out, 2)
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .ok_or(Error::NoProgram)
}

fn is_program(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("framecut.exe"))
}

fn find_program(dir: &Path, depth: usize) -> Option<PathBuf> {
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    if let Some(exe) = entries.iter().find(|p| p.is_file() && is_program(p)) {
        return Some(exe.clone());
    }
    if depth == 0 {
        return None;
    }
    entries
        .iter()
        .filter(|p| p.is_dir())
        .find_map(|d| find_program(d, depth - 1))
}

/// Whether files can be written in `dir` (not so in Program Files without
/// the administrator's rights).
pub fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".framecut-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => std::fs::remove_file(&probe).is_ok(),
        Err(_) => false,
    }
}

/// What [`install`] left for the next start.
#[derive(Debug, Default, PartialEq)]
pub struct Installed {
    /// Files in use that wait beside their old ones as `.update-new`.
    pub waiting: Vec<PathBuf>,
}

/// Why the update could not be put in place.
#[derive(Debug, PartialEq)]
pub enum InstallError {
    /// The program's folder takes no writing (Program Files).
    ReadOnly(PathBuf),
    /// A step failed; `restored`: everything was put back as it was.
    Failed { why: String, restored: bool },
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly(dir) => {
                f.write_str(&crate::tr!("selfupdate.read_only", dir = dir.display()))
            }
            Self::Failed {
                why,
                restored: true,
            } => f.write_str(&crate::tr!("selfupdate.install_failed", why = why)),
            Self::Failed {
                why,
                restored: false,
            } => f.write_str(&crate::tr!("selfupdate.install_broken", why = why)),
        }
    }
}

/// One step of [`install`], to undo it.
enum Done {
    Renamed { from: PathBuf, to: PathBuf },
    Created(PathBuf),
}

/// Undoes `done`, last first. Whether all of it went back.
fn undo(done: Vec<Done>) -> bool {
    let mut all = true;
    for step in done.into_iter().rev() {
        let ok = match &step {
            Done::Created(path) => std::fs::remove_file(path).is_ok(),
            Done::Renamed { from, to } => std::fs::rename(to, from).is_ok(),
        };
        if !ok {
            all = false;
            log_warn(format_args!(
                "could not undo {}",
                match &step {
                    Done::Created(p) | Done::Renamed { to: p, .. } => p.display().to_string(),
                }
            ));
        }
    }
    all
}

/// The files under `dir`, as paths relative to it.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(read) = std::fs::read_dir(dir.join(&rel)) else {
            continue;
        };
        for e in read.flatten() {
            let rel = rel.join(e.file_name());
            if e.path().is_dir() {
                stack.push(rel);
            } else {
                out.push(rel);
            }
        }
    }
    out.sort();
    out
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Puts the update unpacked in `root` in place of the program in `app_dir`
/// (`exe_name` is the running program's file name). Never called without
/// the user's confirmation (see [`step`]).
pub fn install(root: &Path, app_dir: &Path, exe_name: &str) -> Result<Installed, InstallError> {
    install_with(root, app_dir, exe_name, &mut |from, to| {
        std::fs::copy(from, to).map(|_| ())
    })
}

/// [`install`] with the copying given, to try its failures.
fn install_with(
    root: &Path,
    app_dir: &Path,
    exe_name: &str,
    copy: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<Installed, InstallError> {
    if !writable(app_dir) {
        log_warn(format_args!("{} is read-only", app_dir.display()));
        return Err(InstallError::ReadOnly(app_dir.to_path_buf()));
    }
    let exe = app_dir.join(exe_name);
    let old = app_dir.join(OLD_EXE);
    let fail = |why: String, done: Vec<Done>| {
        log_warn(format_args!("install failed: {why}; putting back"));
        let restored = undo(done);
        log(format_args!(
            "{}",
            if restored {
                "put back as it was"
            } else {
                "could not put everything back"
            }
        ));
        InstallError::Failed { why, restored }
    };
    let Some(new_exe) = find_program(root, 0) else {
        return Err(fail("no framecut.exe".into(), Vec::new()));
    };
    let mut done = Vec::new();
    // The version before last goes: the one running now takes its place.
    if old.exists()
        && let Err(e) = std::fs::remove_file(&old)
    {
        return Err(fail(format!("{}: {e}", old.display()), done));
    }
    if let Err(e) = std::fs::rename(&exe, &old) {
        return Err(fail(format!("{} → {}: {e}", exe.display(), OLD_EXE), done));
    }
    log(format_args!("{} → {OLD_EXE}", exe.display()));
    done.push(Done::Renamed {
        from: exe.clone(),
        to: old.clone(),
    });
    if let Err(e) = copy(&new_exe, &exe) {
        return Err(fail(format!("{}: {e}", exe.display()), done));
    }
    done.push(Done::Created(exe.clone()));
    log(format_args!("new {} in place", exe.display()));
    let mut installed = Installed::default();
    let mut backups = Vec::new();
    for rel in files_under(root) {
        let from = root.join(&rel);
        if is_program(&from) && rel.parent().is_none_or(|p| p.as_os_str().is_empty()) {
            continue;
        }
        let to = app_dir.join(&rel);
        // Unchanged (ffmpeg usually is): left alone.
        if to.is_file() && crate::sha256::file(&to).ok() == crate::sha256::file(&from).ok() {
            continue;
        }
        if let Some(parent) = to.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            return Err(fail(format!("{}: {e}", parent.display()), done));
        }
        if to.exists() {
            let backup = with_suffix(&to, BACKUP_SUFFIX);
            let _ = std::fs::remove_file(&backup);
            if std::fs::rename(&to, &backup).is_err() {
                // In use and not to be renamed: beside it, for the next start.
                let waiting = with_suffix(&to, NEW_SUFFIX);
                if let Err(e) = copy(&from, &waiting) {
                    return Err(fail(format!("{}: {e}", waiting.display()), done));
                }
                log(format_args!(
                    "{} is in use: waits as {NEW_SUFFIX}",
                    to.display()
                ));
                done.push(Done::Created(waiting));
                installed.waiting.push(to);
                continue;
            }
            done.push(Done::Renamed {
                from: to.clone(),
                to: backup.clone(),
            });
            backups.push(backup);
        }
        if let Err(e) = copy(&from, &to) {
            return Err(fail(format!("{}: {e}", to.display()), done));
        }
        log(format_args!("{} replaced", to.display()));
        done.push(Done::Created(to));
    }
    for backup in backups {
        // Left for the next start's cleanup when still in use.
        let _ = std::fs::remove_file(backup);
    }
    log(format_args!("installed into {}", app_dir.display()));
    Ok(installed)
}

/// Whether «Откатить на предыдущую версию» can be pressed: the previous
/// version is kept beside this one.
pub fn can_roll_back(app_dir: &Path) -> bool {
    app_dir.join(OLD_EXE).is_file()
}

/// Puts the previous version back in place of this one (`exe_name`): this
/// one is put aside and taken away at the next start.
pub fn restore_previous(app_dir: &Path, exe_name: &str) -> Result<(), String> {
    let exe = app_dir.join(exe_name);
    let old = app_dir.join(OLD_EXE);
    let aside = app_dir.join(ROLLED_BACK_EXE);
    if !old.is_file() {
        return Err(format!("{OLD_EXE}: not found"));
    }
    let _ = std::fs::remove_file(&aside);
    std::fs::rename(&exe, &aside).map_err(|e| format!("{}: {e}", exe.display()))?;
    if let Err(e) = std::fs::rename(&old, &exe) {
        let _ = std::fs::rename(&aside, &exe);
        return Err(format!("{OLD_EXE}: {e}"));
    }
    log(format_args!("{OLD_EXE} put back as {exe_name}"));
    Ok(())
}

/// What the update leaves behind, taken away: the version rolled back from,
/// backups of replaced files, the temporary folders in `temp_root`; files
/// that waited (`.update-new`) take their places now. The old program may
/// still be closing: each file is tried for a few seconds.
pub fn cleanup(app_dir: &Path, temp_root: &Path) {
    let retry = |what: &dyn Fn() -> bool| {
        for _ in 0..20 {
            if what() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    };
    let gone = app_dir.join(ROLLED_BACK_EXE);
    if gone.exists() && !retry(&|| std::fs::remove_file(&gone).is_ok()) {
        log_warn(format_args!("could not remove {}", gone.display()));
    }
    for rel in files_under(app_dir) {
        let path = app_dir.join(&rel);
        let name = path.to_string_lossy().into_owned();
        if let Some(target) = name.strip_suffix(NEW_SUFFIX) {
            let target = PathBuf::from(target);
            let backup = with_suffix(&target, BACKUP_SUFFIX);
            let swapped = retry(&|| {
                let _ = std::fs::remove_file(&backup);
                (!target.exists() || std::fs::rename(&target, &backup).is_ok())
                    && std::fs::rename(&path, &target).is_ok()
            });
            if swapped {
                log(format_args!("{} took its place", target.display()));
                let _ = std::fs::remove_file(&backup);
            } else {
                log_warn(format_args!("{} still waits", path.display()));
            }
        } else if name.ends_with(BACKUP_SUFFIX) && !retry(&|| std::fs::remove_file(&path).is_ok()) {
            log_warn(format_args!("could not remove {}", path.display()));
        }
    }
    cleanup_temp(temp_root);
}

/// The temporary folders of downloads in `temp_root`, taken away (at every
/// start: one may be left by a download cut short). One made in the last
/// minute is left: a download of this run may have just begun.
pub fn cleanup_temp(temp_root: &Path) {
    let fresh = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(60))
    };
    if let Ok(read) = std::fs::read_dir(temp_root) {
        for e in read.flatten() {
            let path = e.path();
            if e.file_name().to_string_lossy().starts_with(TEMP_PREFIX)
                && path.is_dir()
                && !fresh(&path)
            {
                remove_temp(&path);
            }
        }
    }
}

/// What was updated, kept until «Что нового» has been shown.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Pending {
    pub from: String,
    pub to: String,
    /// The release's notes (Markdown).
    #[serde(default)]
    pub notes: String,
}

pub fn read_pending(data_dir: &Path) -> Option<Pending> {
    let text = std::fs::read_to_string(data_dir.join(PENDING_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_pending(data_dir: &Path, pending: &Pending) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    let text = serde_json::to_string_pretty(pending).map_err(std::io::Error::other)?;
    std::fs::write(data_dir.join(PENDING_FILE), text)
}

pub fn remove_pending(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(PENDING_FILE));
}

/// How the updated version's starts went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    pub version: String,
    /// Starts of that version so far.
    pub starts: u32,
    /// One of them worked [`CONFIRM_AFTER`].
    pub confirmed: bool,
}

fn read_launch(data_dir: &Path) -> Option<Launch> {
    serde_json::from_str(&std::fs::read_to_string(data_dir.join(LAUNCH_FILE)).ok()?).ok()
}

fn write_launch(data_dir: &Path, launch: &Launch) {
    let _ = std::fs::create_dir_all(data_dir);
    if let Ok(text) = serde_json::to_string_pretty(launch) {
        let _ = std::fs::write(data_dir.join(LAUNCH_FILE), text);
    }
}

/// Before starting the new version: its starts are counted from now.
pub fn watch_launch(data_dir: &Path, version: &str) {
    write_launch(
        data_dir,
        &Launch {
            version: version.to_string(),
            starts: 0,
            confirmed: false,
        },
    );
}

/// What a start finds of an update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// Nothing to do (no update, or it has proved itself, or this is its first start).
    Normal,
    /// The updated version started before and never worked long enough: the
    /// previous one is to be put back.
    Restore,
    /// The same, but the previous version is not there to put back.
    CannotRestore,
}

/// Counts this start of `current` and says what to do. A start that is not
/// of the updated version (the old one put back) is [`Start::Normal`].
pub fn on_start(data_dir: &Path, app_dir: &Path, current: &str) -> Start {
    let Some(mut launch) = read_launch(data_dir) else {
        return Start::Normal;
    };
    if launch.confirmed || update::compare(&launch.version, current) != std::cmp::Ordering::Equal {
        return Start::Normal;
    }
    if launch.starts == 0 {
        launch.starts = 1;
        write_launch(data_dir, &launch);
        log(format_args!("first start of {current}"));
        return Start::Normal;
    }
    // Started before and not confirmed: that start failed.
    let _ = std::fs::remove_file(data_dir.join(LAUNCH_FILE));
    if can_roll_back(app_dir) {
        log_warn(format_args!(
            "{current} did not start well: putting the previous version back"
        ));
        Start::Restore
    } else {
        log_warn(format_args!(
            "{current} did not start well and {OLD_EXE} is gone"
        ));
        Start::CannotRestore
    }
}

/// Whether this run of `current` is an updated version's that has not yet
/// worked [`CONFIRM_AFTER`] (after [`on_start`] counted it).
pub fn awaits_confirmation(data_dir: &Path, current: &str) -> bool {
    read_launch(data_dir).is_some_and(|l| {
        !l.confirmed && update::compare(&l.version, current) == std::cmp::Ordering::Equal
    })
}

/// The updated version has worked [`CONFIRM_AFTER`]: it stays.
pub fn confirm_launch(data_dir: &Path, current: &str) {
    if let Some(mut launch) = read_launch(data_dir)
        && !launch.confirmed
        && update::compare(&launch.version, current) == std::cmp::Ordering::Equal
    {
        launch.confirmed = true;
        write_launch(data_dir, &launch);
        log(format_args!("start of {current} confirmed"));
    }
}

/// Where the update is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Idle,
    /// A newer version was found.
    Available,
    /// It is being downloaded in the background («Скачивать автоматически»).
    Background,
    /// Downloaded and unpacked: «Перезапустить и обновить».
    Ready,
    /// The confirmation is on screen; `ready`: already downloaded.
    Confirm {
        ready: bool,
    },
    /// Confirmed: downloading, then installing.
    Fetch,
    /// Put in place and restart.
    Install,
}

/// What happens to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The check found a newer version.
    Found,
    Downloaded,
    Failed,
    /// «Обновить сейчас» or «Перезапустить и обновить».
    AskInstall,
    /// «Обновить» in the confirmation.
    Confirmed,
    Cancel,
}

/// The next stage. Nothing is ever installed but through the confirmation:
/// [`Stage::Install`] is reached only from [`Stage::Confirm`] by
/// [`Event::Confirmed`] (directly, or after its download), whatever the
/// settings say; and not while an export runs.
pub fn step(stage: Stage, event: Event, auto_download: bool, exporting: bool) -> Stage {
    use Event::*;
    use Stage::*;
    match (stage, event) {
        (Idle | Available, Found) => {
            if auto_download {
                Background
            } else {
                Available
            }
        }
        (Background, Downloaded) => Ready,
        (Background, Failed | Cancel) => Available,
        (Available, AskInstall) if !exporting => Confirm { ready: false },
        (Ready, AskInstall) if !exporting => Confirm { ready: true },
        (Confirm { ready: true }, Confirmed) if !exporting => Install,
        (Confirm { ready: false }, Confirmed) if !exporting => Fetch,
        (Confirm { ready }, Cancel) => {
            if ready {
                Ready
            } else {
                Available
            }
        }
        (Fetch, Downloaded) => Install,
        (Fetch, Failed | Cancel) => Available,
        (s, _) => s,
    }
}

/// Whether «Что нового» shows at this start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhatsNew {
    /// Shown with these notes (Markdown) for this version.
    Show { version: String, notes: String },
    /// Not shown; this version is written down as seen (the first start
    /// ever, or nothing to show).
    Record,
    /// Not shown, nothing written (the same version again, or an older one).
    Nothing,
}

/// «Что нового» for `current`, the version last seen being `last_seen`:
/// shown once after an update (the release's notes from `pending`) or after
/// a newer version was put in by hand (`embedded`, this version's section of
/// the changelog built in). The very first start shows nothing.
pub fn whats_new(
    last_seen: Option<&str>,
    current: &str,
    pending: Option<&Pending>,
    embedded: Option<String>,
) -> WhatsNew {
    use std::cmp::Ordering;
    let newer = last_seen.is_none_or(|l| update::compare(l, current) == Ordering::Less);
    if !newer {
        return WhatsNew::Nothing;
    }
    let updated = pending.filter(|p| update::compare(&p.to, current) == Ordering::Equal);
    if last_seen.is_none() && updated.is_none() {
        return WhatsNew::Record;
    }
    let notes = updated
        .map(|p| p.notes.trim().to_string())
        .filter(|n| !n.is_empty())
        .or(embedded.filter(|n| !n.trim().is_empty()));
    match notes {
        Some(notes) => WhatsNew::Show {
            version: current.to_string(),
            notes,
        },
        None => WhatsNew::Record,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str, names: &[&str]) -> Release {
        Release {
            version: version.into(),
            page: format!("https://github.com/o/n/releases/tag/v{version}"),
            notes: "notes".into(),
            assets: names
                .iter()
                .map(|n| Asset {
                    name: n.to_string(),
                    url: format!("https://github.com/o/n/releases/download/v{version}/{n}"),
                    size: 1,
                })
                .collect(),
        }
    }

    const FF: &str = "b9fb1e0934e04b91b6924de97edd2e1b80fc5dfa0a7f08c32b9c5cca3a12717b";
    const PROBE: &str = "715cfcbe8b1d2da94074a56cb772ac63a572b85ad87ddb73b2292f96d05c1fe9";

    fn manifest_text(version: &str) -> String {
        format!(
            r#"{{"version": "{version}", "ffmpeg_sha256": "{FF}", "ffprobe_sha256": "{PROBE}",
                "full_asset": "FrameCut-{version}.zip", "app_asset": "FrameCut-{version}-app.zip"}}"#
        )
    }

    #[test]
    fn the_manifest_is_read() {
        let m = parse_manifest(&manifest_text("0.7.0")).unwrap();
        assert_eq!(m.version, "0.7.0");
        assert_eq!(m.app_asset, "FrameCut-0.7.0-app.zip");
        assert_eq!(m.full_asset, "FrameCut-0.7.0.zip");
        assert!(parse_manifest(&format!("\u{feff}{}", manifest_text("0.7.0"))).is_some());
        assert_eq!(parse_manifest("not json"), None);
        assert_eq!(
            parse_manifest(&manifest_text("0.7.0").replace(FF, "abc")),
            None,
            "not a checksum"
        );
    }

    /// The same ffmpeg in place: the small zip; another or none, or no
    /// manifest: the whole one.
    #[test]
    fn the_small_zip_only_when_ffmpeg_is_the_same() {
        let all = [
            "FrameCut-0.7.0.zip",
            "FrameCut-0.7.0.zip.sha256",
            "FrameCut-0.7.0-app.zip",
            "FrameCut-0.7.0-app.zip.sha256",
            MANIFEST_ASSET,
        ];
        let r = release("0.7.0", &all);
        let m = parse_manifest(&manifest_text("0.7.0")).unwrap();
        let same = (Some(FF.to_uppercase()), Some(PROBE.to_string()));
        let (zip, sum, small) = choose_assets(&r, Some(&m), &same).unwrap();
        assert!(small);
        assert_eq!(
            (zip.name.as_str(), sum.name.as_str()),
            ("FrameCut-0.7.0-app.zip", "FrameCut-0.7.0-app.zip.sha256")
        );
        let full = |local: (Option<String>, Option<String>), m: Option<&Manifest>, r: &Release| {
            let (zip, _, small) = choose_assets(r, m, &local).unwrap();
            assert!(!small);
            zip.name.clone()
        };
        let other = (Some("0".repeat(64)), Some(PROBE.to_string()));
        assert_eq!(full(other, Some(&m), &r), "FrameCut-0.7.0.zip");
        assert_eq!(full((None, None), Some(&m), &r), "FrameCut-0.7.0.zip");
        assert_eq!(full(same.clone(), None, &r), "FrameCut-0.7.0.zip");
        // A manifest of another version, or a small zip not published.
        let old = parse_manifest(&manifest_text("0.6.9")).unwrap();
        assert_eq!(full(same.clone(), Some(&old), &r), "FrameCut-0.7.0.zip");
        let no_app = release("0.7.0", &all[..2]);
        assert_eq!(full(same, Some(&m), &no_app), "FrameCut-0.7.0.zip");
    }

    #[test]
    fn the_programs_own_ffmpeg_is_hashed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(local_tools(dir.path()), (None, None));
        std::fs::write(dir.path().join("ffmpeg.exe"), b"abc").unwrap();
        let (ff, probe) = local_tools(dir.path());
        assert_eq!(
            ff.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(probe, None);
    }

    #[test]
    fn the_zip_and_its_checksum_are_found_or_missed() {
        let r = release(
            "0.6.0",
            &["FrameCut-0.6.0.zip", "FrameCut-0.6.0.zip.sha256"],
        );
        let (zip, sum) = assets_of(&r).unwrap();
        assert_eq!(zip.name, "FrameCut-0.6.0.zip");
        assert_eq!(sum.name, "FrameCut-0.6.0.zip.sha256");
        let no_sum = release("0.6.0", &["FrameCut-0.6.0.zip"]);
        assert!(
            matches!(assets_of(&no_sum), Err(Error::MissingAsset(n)) if n.ends_with(".sha256"))
        );
        let none = release("0.6.0", &[]);
        let e = assets_of(&none).unwrap_err();
        assert!(e.offers_page());
    }

    #[test]
    fn the_unpacked_program_is_found_in_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("u.zip");
        crate::unzip::tests::make_zip(
            &zip,
            &[
                ("FrameCut-0.6.0/FrameCut.exe", b"new exe", true),
                ("FrameCut-0.6.0/ffmpeg.exe", b"ffmpeg", true),
            ],
        );
        let root = stage(&zip, &dir.path().join("out")).unwrap();
        assert!(root.ends_with("FrameCut-0.6.0"));
        // Without the program: refused.
        crate::unzip::tests::make_zip(&zip, &[("x/readme.txt", b"hi", false)]);
        assert!(matches!(
            stage(&zip, &dir.path().join("out2")),
            Err(Error::NoProgram)
        ));
    }

    /// A program folder and an unpacked update, with what each file holds.
    fn folders(
        app: &[(&str, &str)],
        update: &[(&str, &str)],
    ) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (a, u) = (dir.path().join("app"), dir.path().join("update"));
        for (base, files) in [(&a, app), (&u, update)] {
            for (name, text) in files {
                let p = base.join(name);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
        }
        (dir, a, u)
    }

    fn read(dir: &Path, name: &str) -> Option<String> {
        std::fs::read_to_string(dir.join(name)).ok()
    }

    #[test]
    fn an_update_takes_the_place_and_keeps_the_old_program() {
        let (_d, app, upd) = folders(
            &[
                ("FrameCut.exe", "old exe"),
                ("ffmpeg.exe", "same ffmpeg"),
                ("licenses/a.txt", "old licence"),
            ],
            &[
                ("FrameCut.exe", "new exe"),
                ("ffmpeg.exe", "same ffmpeg"),
                ("licenses/a.txt", "new licence"),
                ("licenses/b.txt", "added"),
            ],
        );
        assert!(!can_roll_back(&app), "nothing to go back to yet");
        let installed = install(&upd, &app, "FrameCut.exe").unwrap();
        assert_eq!(installed, Installed::default());
        assert_eq!(read(&app, "FrameCut.exe").as_deref(), Some("new exe"));
        assert_eq!(read(&app, OLD_EXE).as_deref(), Some("old exe"));
        assert_eq!(read(&app, "licenses/a.txt").as_deref(), Some("new licence"));
        assert_eq!(read(&app, "licenses/b.txt").as_deref(), Some("added"));
        assert_eq!(read(&app, "ffmpeg.exe").as_deref(), Some("same ffmpeg"));
        // No backups left behind.
        assert!(
            files_under(&app)
                .iter()
                .all(|p| !p.to_string_lossy().ends_with(BACKUP_SUFFIX))
        );
        // «Откатить» is possible now, and puts the old one back.
        assert!(can_roll_back(&app));
        restore_previous(&app, "FrameCut.exe").unwrap();
        assert_eq!(read(&app, "FrameCut.exe").as_deref(), Some("old exe"));
        assert!(!can_roll_back(&app));
        assert_eq!(read(&app, ROLLED_BACK_EXE).as_deref(), Some("new exe"));
        // The next start takes the rolled-back one away.
        cleanup(&app, &_d.path().join("no-temp"));
        assert!(!app.join(ROLLED_BACK_EXE).exists());
        assert!(restore_previous(&app, "FrameCut.exe").is_err());
    }

    #[test]
    fn a_failed_copy_puts_everything_back() {
        let (_d, app, upd) = folders(
            &[
                ("FrameCut.exe", "old exe"),
                ("ffprobe.exe", "old probe"),
                ("licenses/a.txt", "old licence"),
            ],
            &[
                ("FrameCut.exe", "new exe"),
                ("ffprobe.exe", "new probe"),
                ("licenses/a.txt", "new licence"),
            ],
        );
        // The second file after the program fails (a full disk, say).
        let mut copies = 0;
        let result = install_with(&upd, &app, "FrameCut.exe", &mut |from, to| {
            copies += 1;
            if copies == 3 {
                return Err(std::io::Error::other("disk full"));
            }
            std::fs::copy(from, to).map(|_| ())
        });
        match result {
            Err(InstallError::Failed { restored, why }) => {
                assert!(restored, "{why}");
                assert!(why.contains("disk full"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(read(&app, "FrameCut.exe").as_deref(), Some("old exe"));
        assert_eq!(read(&app, "ffprobe.exe").as_deref(), Some("old probe"));
        assert_eq!(read(&app, "licenses/a.txt").as_deref(), Some("old licence"));
        assert!(!app.join(OLD_EXE).exists());
        assert!(
            files_under(&app)
                .iter()
                .all(|p| !p.to_string_lossy().contains(".update-"))
        );
        // The program itself failing: the same.
        let result = install_with(&upd, &app, "FrameCut.exe", &mut |_, _| {
            Err(std::io::Error::other("denied"))
        });
        assert!(matches!(
            result,
            Err(InstallError::Failed { restored: true, .. })
        ));
        assert_eq!(read(&app, "FrameCut.exe").as_deref(), Some("old exe"));
    }

    #[test]
    fn a_file_in_use_waits_for_the_next_start() {
        let (_d, app, upd) = folders(
            &[("FrameCut.exe", "old exe"), ("ffmpeg.exe", "old ffmpeg")],
            &[("FrameCut.exe", "new exe"), ("ffmpeg.exe", "new ffmpeg")],
        );
        // Open without sharing deletion: Windows refuses to rename it.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ only
                .open(app.join("ffmpeg.exe"))
                .unwrap();
            let installed = install(&upd, &app, "FrameCut.exe").unwrap();
            assert_eq!(installed.waiting, vec![app.join("ffmpeg.exe")]);
            assert_eq!(read(&app, "ffmpeg.exe").as_deref(), Some("old ffmpeg"));
            assert_eq!(
                read(&app, &format!("ffmpeg.exe{NEW_SUFFIX}")).as_deref(),
                Some("new ffmpeg")
            );
            drop(held);
            cleanup(&app, &_d.path().join("no-temp"));
            assert_eq!(read(&app, "ffmpeg.exe").as_deref(), Some("new ffmpeg"));
            assert!(!app.join(format!("ffmpeg.exe{NEW_SUFFIX}")).exists());
        }
        #[cfg(not(windows))]
        let _ = (app, upd);
    }

    #[test]
    fn nothing_is_installed_without_the_users_confirmation() {
        use Event::*;
        let events = [Found, Downloaded, Failed, AskInstall, Cancel];
        // Every sequence of up to six events but «Обновить», with either
        // setting, an export running or not: never installed.
        for auto in [false, true] {
            for exporting in [false, true] {
                let mut stages = vec![Stage::Idle];
                for _ in 0..6 {
                    let mut next = Vec::new();
                    for &s in &stages {
                        for &e in &events {
                            let n = step(s, e, auto, exporting);
                            assert_ne!(n, Stage::Install, "{s:?} + {e:?} (auto {auto})");
                            next.push(n);
                        }
                    }
                    next.sort_by_key(|s| format!("{s:?}"));
                    next.dedup();
                    stages = next;
                }
            }
        }
        // With it: installed, right away when downloaded, after the download
        // when not; never while exporting.
        let s = step(Stage::Idle, Found, true, false);
        let s = step(s, Downloaded, true, false);
        assert_eq!(s, Stage::Ready, "downloaded in the background, waiting");
        let s = step(s, AskInstall, true, false);
        assert_eq!(step(s, Confirmed, true, true), s, "not during an export");
        assert_eq!(step(s, Confirmed, true, false), Stage::Install);
        let s = step(Stage::Idle, Found, false, false);
        assert_eq!(s, Stage::Available);
        assert_eq!(step(s, AskInstall, false, true), s, "not during an export");
        let s = step(s, AskInstall, false, false);
        let s = step(s, Confirmed, false, false);
        assert_eq!(s, Stage::Fetch);
        assert_eq!(step(s, Downloaded, false, false), Stage::Install);
        assert_eq!(step(Stage::Fetch, Cancel, false, false), Stage::Available);
    }

    #[test]
    fn a_start_that_never_worked_brings_the_old_version_back() {
        let data = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        std::fs::write(app.path().join(OLD_EXE), b"old").unwrap();
        // No update: nothing.
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Normal);
        watch_launch(data.path(), "0.6.0");
        // The first start of the new version is counted.
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Normal);
        assert!(awaits_confirmation(data.path(), "0.6.0"));
        assert!(!awaits_confirmation(data.path(), "0.5.0"));
        // It worked 10 s: confirmed, and later starts are normal.
        confirm_launch(data.path(), "0.6.0");
        assert!(!awaits_confirmation(data.path(), "0.6.0"));
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Normal);
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Normal);
        // It never got to 10 s: the next start puts the old one back.
        watch_launch(data.path(), "0.6.0");
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Normal);
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Restore);
        // Put back, the old version starts normally (the mark is gone).
        assert_eq!(on_start(data.path(), app.path(), "0.5.0"), Start::Normal);
        // Without the old program: said so instead.
        std::fs::remove_file(app.path().join(OLD_EXE)).unwrap();
        watch_launch(data.path(), "0.6.0");
        on_start(data.path(), app.path(), "0.6.0");
        assert_eq!(
            on_start(data.path(), app.path(), "0.6.0"),
            Start::CannotRestore
        );
        // Another version's mark does not count for this one.
        watch_launch(data.path(), "0.7.0");
        on_start(data.path(), app.path(), "0.6.0");
        assert_eq!(on_start(data.path(), app.path(), "0.6.0"), Start::Normal);
        confirm_launch(data.path(), "0.6.0");
        assert!(!read_launch(data.path()).unwrap().confirmed);
    }

    #[test]
    fn the_rollback_button_is_there_only_with_the_old_program() {
        let app = tempfile::tempdir().unwrap();
        assert!(!can_roll_back(app.path()));
        std::fs::create_dir(app.path().join(OLD_EXE)).unwrap();
        assert!(!can_roll_back(app.path()), "a folder is not a program");
        std::fs::remove_dir(app.path().join(OLD_EXE)).unwrap();
        std::fs::write(app.path().join(OLD_EXE), b"old").unwrap();
        assert!(can_roll_back(app.path()));
    }

    #[test]
    fn whats_new_shows_once_after_an_update_or_a_newer_version() {
        let pending = Pending {
            from: "0.5.0".into(),
            to: "0.6.0".into(),
            notes: "## Release notes".into(),
        };
        let section = || Some("### Добавлено\n- x".to_string());
        // The very first start: nothing shown, the version written down.
        assert_eq!(whats_new(None, "0.6.0", None, section()), WhatsNew::Record);
        // After an update (even from a version that kept no record): the
        // release's own notes.
        let shown = WhatsNew::Show {
            version: "0.6.0".into(),
            notes: "## Release notes".into(),
        };
        assert_eq!(whats_new(None, "0.6.0", Some(&pending), section()), shown);
        assert_eq!(
            whats_new(Some("0.5.0"), "0.6.0", Some(&pending), section()),
            shown
        );
        // Put in by hand: the changelog built in.
        assert_eq!(
            whats_new(Some("0.5.0"), "0.6.0", None, section()),
            WhatsNew::Show {
                version: "0.6.0".into(),
                notes: "### Добавлено\n- x".into()
            }
        );
        // An update without notes: the changelog; nothing at all: not shown.
        let bare = Pending {
            notes: " ".into(),
            ..pending.clone()
        };
        assert_eq!(
            whats_new(Some("0.5.0"), "0.6.0", Some(&bare), section()),
            WhatsNew::Show {
                version: "0.6.0".into(),
                notes: "### Добавлено\n- x".into()
            }
        );
        assert_eq!(
            whats_new(Some("0.5.0"), "0.6.0", Some(&bare), None),
            WhatsNew::Record
        );
        // Started again: not again. An older version (rolled back): nothing.
        assert_eq!(
            whats_new(Some("0.6.0"), "0.6.0", Some(&pending), section()),
            WhatsNew::Nothing
        );
        assert_eq!(
            whats_new(Some("0.6.0"), "0.5.0", None, section()),
            WhatsNew::Nothing
        );
        // A pending note of another version is not this one's.
        let other = Pending {
            to: "0.7.0".into(),
            ..pending.clone()
        };
        assert_eq!(
            whats_new(None, "0.6.0", Some(&other), section()),
            WhatsNew::Record
        );
        // The pending file, written and read back.
        let dir = tempfile::tempdir().unwrap();
        write_pending(dir.path(), &pending).unwrap();
        assert_eq!(read_pending(dir.path()), Some(pending));
        remove_pending(dir.path());
        assert_eq!(read_pending(dir.path()), None);
    }
}
