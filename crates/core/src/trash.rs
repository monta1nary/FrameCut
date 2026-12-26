//! «Убрать исходник в корзину»: after an export (or a conversion) that fully
//! succeeded, the source goes to the Windows Recycle Bin. Never deleted for
//! good: where the Recycle Bin cannot take the file (a network or USB disk,
//! the bin turned off or too small) the file stays and the user is told why.

use std::path::{Path, PathBuf};

/// Why the source stays where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keep {
    /// The setting is off: nothing is said.
    Off,
    /// Some folder did not get the file.
    FolderFailed,
    /// The result is not as long as asked for.
    DurationOff,
    /// A result is missing or empty.
    NoResult,
    /// A result is the source itself.
    SamePath,
    /// The source is a file this program made lately.
    MadeHere,
    /// The Recycle Bin cannot take it, and why.
    NoBin(String),
}

impl Keep {
    /// «Исходник оставлен: …», or nothing when the setting is off.
    pub fn note(&self) -> Option<String> {
        let reason = match self {
            Keep::Off => return None,
            Keep::FolderFailed => crate::i18n::t("trash.why_folder").to_string(),
            Keep::DurationOff => crate::i18n::t("trash.why_duration").to_string(),
            Keep::NoResult => crate::i18n::t("trash.why_no_result").to_string(),
            Keep::SamePath => crate::i18n::t("trash.why_same").to_string(),
            Keep::MadeHere => crate::i18n::t("trash.why_made_here").to_string(),
            Keep::NoBin(why) => return Some(crate::tr!("trash.failed", reason = why)),
        };
        Some(crate::tr!("trash.kept", reason = reason))
    }
}

/// What is known about a finished export when deciding on its source.
pub struct Check<'a> {
    /// «Убрать исходник в корзину» is on.
    pub enabled: bool,
    pub source: &'a Path,
    /// Every file made: the first folder's and each copy.
    pub results: &'a [PathBuf],
    /// Every folder asked for got the file.
    pub all_folders: bool,
    /// The result's length passed the check.
    pub duration_ok: bool,
    /// Files this program made lately (`Config::recent_outputs`).
    pub made_lately: &'a [PathBuf],
}

/// Whether two paths name the same file: the same once resolved, else the
/// same written (Windows names ignore case).
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => same_written(a, b),
    }
}

/// Whether two paths are the same as Windows reads them, without a look at
/// the disk.
pub fn same_written(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// Whether the source may go to the Recycle Bin: every condition, in turn.
/// `bin` tells whether the Recycle Bin can take the file (see [`bin_available`]).
pub fn verdict(check: &Check, bin: impl Fn(&Path) -> Result<(), String>) -> Result<(), Keep> {
    if !check.enabled {
        return Err(Keep::Off);
    }
    if !check.all_folders {
        return Err(Keep::FolderFailed);
    }
    if !check.duration_ok {
        return Err(Keep::DurationOff);
    }
    let made = |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0);
    if check.results.is_empty() || !check.results.iter().all(made) {
        return Err(Keep::NoResult);
    }
    if check.results.iter().any(|r| same_file(r, check.source)) {
        return Err(Keep::SamePath);
    }
    if check.made_lately.iter().any(|m| same_file(m, check.source)) {
        return Err(Keep::MadeHere);
    }
    bin(check.source).map_err(Keep::NoBin)
}

/// Moves `path` to the Recycle Bin. Checks first that the bin can take it;
/// should Windows still be about to delete it for good, it asks the user
/// itself (`FOF_WANTNUKEWARNING`).
pub fn move_to_trash(path: &Path) -> Result<(), String> {
    bin_available(path)?;
    imp::recycle(path)?;
    if path.exists() {
        return Err(crate::i18n::t("trash.still_there").into());
    }
    Ok(())
}

/// Whether the Recycle Bin of the file's disk can take it: a local disk
/// with the bin on and room for the file. The reason in words when not.
pub fn bin_available(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(crate::i18n::t("trash.no_file").into());
    }
    imp::bin_available(path)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
    };
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW, SHQUERYRBINFO, SHQueryRecycleBinW,
    };

    // GetDriveTypeW's answers (WindowsProgramming, not otherwise needed here).
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn from_wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    /// `C:\` for any path on that disk.
    fn volume_root(path: &Path) -> Option<Vec<u16>> {
        let name = wide(path.as_os_str());
        let mut buf = vec![0u16; 1024];
        // SAFETY: a NUL-terminated name and a buffer of the length given.
        let ok = unsafe { GetVolumePathNameW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if ok == 0 {
            return None;
        }
        let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
        buf.truncate(end + 1);
        Some(buf)
    }

    /// A DWORD from the registry, if it is there.
    fn dword(root: HKEY, key: &str, value: &str) -> Option<u32> {
        let (key, value) = (wide(key.as_ref()), wide(value.as_ref()));
        let mut data = 0u32;
        let mut size = 4u32;
        // SAFETY: valid strings and a 4-byte buffer for a DWORD.
        let err = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        (err == ERROR_SUCCESS).then_some(data)
    }

    pub fn bin_available(path: &Path) -> Result<(), String> {
        let t = crate::i18n::t;
        let root = volume_root(path).ok_or_else(|| t("trash.no_disk").to_string())?;
        // SAFETY: a NUL-terminated root path.
        match unsafe { GetDriveTypeW(root.as_ptr()) } {
            DRIVE_FIXED => {}
            DRIVE_REMOTE => return Err(t("trash.network").into()),
            DRIVE_REMOVABLE => return Err(t("trash.removable").into()),
            _ => return Err(t("trash.no_bin").into()),
        }
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            i64Size: 0,
            i64NumItems: 0,
        };
        // SAFETY: a NUL-terminated root and a structure with its size set.
        if unsafe { SHQueryRecycleBinW(root.as_ptr(), &mut info) } != 0 {
            return Err(t("trash.no_bin").into());
        }
        let policy = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
        if [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .any(|r| dword(r, policy, "NoRecycleFiles") == Some(1))
        {
            return Err(t("trash.turned_off").into());
        }
        // The bin's own settings for this disk: off («Уничтожать файлы сразу…»), or its size in MB.
        let mut guid = vec![0u16; 64];
        // SAFETY: a NUL-terminated root and a buffer of the length given.
        if unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), guid.as_mut_ptr(), guid.len() as u32)
        } != 0
        {
            let name = from_wide(&guid);
            if let Some(id) = name.split(['{', '}']).nth(1) {
                let key = format!(
                    r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{{{id}}}"
                );
                if dword(HKEY_CURRENT_USER, &key, "NukeOnDelete") == Some(1) {
                    return Err(t("trash.turned_off").into());
                }
                let size_mb =
                    std::fs::metadata(path).map_or(0, |m| m.len()) as f64 / (1024.0 * 1024.0);
                if let Some(max) = dword(HKEY_CURRENT_USER, &key, "MaxCapacity")
                    && max > 0
                    && size_mb > max as f64
                {
                    return Err(t("trash.too_big").into());
                }
            }
        }
        Ok(())
    }

    pub fn recycle(path: &Path) -> Result<(), String> {
        // Two NULs end the list of names.
        let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
        from.extend([0, 0]);
        let mut op = SHFILEOPSTRUCTW {
            hwnd: std::ptr::null_mut(),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: (FOF_ALLOWUNDO
                | FOF_NOCONFIRMATION
                | FOF_NOERRORUI
                | FOF_SILENT
                | FOF_WANTNUKEWARNING) as u16,
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // SAFETY: the structure and the double-NUL list live through the call.
        let code = unsafe { SHFileOperationW(&mut op) };
        if op.fAnyOperationsAborted != 0 {
            return Err(crate::i18n::t("trash.aborted").into());
        }
        if code != 0 {
            return Err(match code {
                5 | 0x78 => crate::i18n::t("file.no_access").into(),
                32 | 33 => crate::i18n::t("file.busy").into(),
                _ => crate::tr!("trash.code", code = format!("0x{code:X}")),
            });
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    pub fn bin_available(_: &Path) -> Result<(), String> {
        Err(crate::i18n::t("trash.no_bin").into())
    }

    pub fn recycle(_: &Path) -> Result<(), String> {
        Err(crate::i18n::t("trash.no_bin").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Files {
        _dir: tempfile::TempDir,
        source: PathBuf,
        result: PathBuf,
        copy: PathBuf,
    }

    fn files() -> Files {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("игра.mkv");
        let result = dir.path().join("игра_cut.mp4");
        let copy = dir.path().join("копия").join("игра_cut.mp4");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        for p in [&source, &result, &copy] {
            std::fs::write(p, b"video").unwrap();
        }
        Files {
            _dir: dir,
            source,
            result,
            copy,
        }
    }

    fn check<'a>(f: &'a Files, results: &'a [PathBuf]) -> Check<'a> {
        Check {
            enabled: true,
            source: &f.source,
            results,
            all_folders: true,
            duration_ok: true,
            made_lately: &[],
        }
    }

    fn bin_ok(_: &Path) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn everything_in_order_lets_it_go() {
        let f = files();
        let results = [f.result.clone(), f.copy.clone()];
        assert_eq!(verdict(&check(&f, &results), bin_ok), Ok(()));
    }

    #[test]
    fn off_says_nothing() {
        let f = files();
        let results = [f.result.clone()];
        let c = Check {
            enabled: false,
            ..check(&f, &results)
        };
        assert_eq!(verdict(&c, bin_ok), Err(Keep::Off));
        assert_eq!(Keep::Off.note(), None);
    }

    #[test]
    fn a_failed_folder_keeps_the_source() {
        let f = files();
        let results = [f.result.clone()];
        let c = Check {
            all_folders: false,
            ..check(&f, &results)
        };
        assert_eq!(verdict(&c, bin_ok), Err(Keep::FolderFailed));
        assert!(Keep::FolderFailed.note().is_some());
    }

    #[test]
    fn a_wrong_length_keeps_the_source() {
        let f = files();
        let results = [f.result.clone()];
        let c = Check {
            duration_ok: false,
            ..check(&f, &results)
        };
        assert_eq!(verdict(&c, bin_ok), Err(Keep::DurationOff));
    }

    #[test]
    fn an_empty_or_missing_result_keeps_the_source() {
        let f = files();
        std::fs::write(&f.copy, b"").unwrap();
        let results = [f.result.clone(), f.copy.clone()];
        assert_eq!(verdict(&check(&f, &results), bin_ok), Err(Keep::NoResult));
        let gone = [f.result.with_file_name("нет.mp4")];
        assert_eq!(verdict(&check(&f, &gone), bin_ok), Err(Keep::NoResult));
        assert_eq!(verdict(&check(&f, &[]), bin_ok), Err(Keep::NoResult));
    }

    #[test]
    fn the_result_being_the_source_keeps_it() {
        let f = files();
        let results = [f.source.clone()];
        assert_eq!(verdict(&check(&f, &results), bin_ok), Err(Keep::SamePath));
        // Written another way, the same file.
        let shouted = PathBuf::from(f.source.to_string_lossy().to_uppercase());
        assert!(same_file(&shouted, &f.source));
    }

    #[test]
    fn a_file_made_here_lately_is_kept() {
        let f = files();
        let results = [f.result.clone()];
        let lately = [f.source.clone()];
        let c = Check {
            made_lately: &lately,
            ..check(&f, &results)
        };
        assert_eq!(verdict(&c, bin_ok), Err(Keep::MadeHere));
    }

    #[test]
    fn no_recycle_bin_keeps_the_source_and_says_why() {
        let f = files();
        let results = [f.result.clone()];
        let refused = verdict(&check(&f, &results), |_| Err("сетевой диск".into()));
        assert_eq!(refused, Err(Keep::NoBin("сетевой диск".into())));
        let note = crate::i18n::scoped(crate::i18n::Lang::Ru, || {
            refused.unwrap_err().note().unwrap()
        });
        assert!(
            note.contains("сетевой диск") && note.contains("исходник оставлен"),
            "{note}"
        );
        assert!(f.source.exists(), "nothing was touched");
    }

    #[test]
    fn a_missing_file_has_nothing_to_move() {
        let f = files();
        assert!(bin_available(&f.source.with_file_name("нет.mkv")).is_err());
        assert!(move_to_trash(&f.source.with_file_name("нет.mkv")).is_err());
    }

    /// Needs the temporary folder on a local disk with the Recycle Bin on.
    #[test]
    #[ignore = "depends on this computer's Recycle Bin"]
    fn the_system_disk_has_a_bin() {
        let f = files();
        assert_eq!(bin_available(&f.source), Ok(()));
    }

    /// Really moves a small file to this computer's Recycle Bin.
    #[test]
    #[ignore = "puts framecut-trash-test.txt into the Recycle Bin"]
    fn a_file_goes_to_the_bin() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("framecut-trash-test.txt");
        std::fs::write(&path, b"FrameCut: test of the Recycle Bin").unwrap();
        assert_eq!(move_to_trash(&path), Ok(()));
        assert!(!path.exists());
    }
}
