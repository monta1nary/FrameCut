//! Locating `ffmpeg` and `ffprobe`: next to the executable first (the
//! release zip puts the pinned build there, see [`crate::ffmpeg_pin`]), then
//! in `third_party\ffmpeg` of the source tree (a program built from the
//! source; `scripts\fetch-ffmpeg.ps1` puts the same build there), then in
//! `PATH`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct FfTools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

fn exe_name(base: &str) -> String {
    format!("{base}{}", std::env::consts::EXE_SUFFIX)
}

/// `third_party\ffmpeg` of the source tree the program was built from.
pub fn source_tree_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/ffmpeg")
}

fn find_in(
    base: &str,
    exe_dir: Option<&Path>,
    dev_dir: Option<&Path>,
    path_var: Option<&OsStr>,
) -> Option<PathBuf> {
    let name = exe_name(base);
    exe_dir
        .map(Path::to_path_buf)
        .into_iter()
        .chain(dev_dir.map(Path::to_path_buf))
        .chain(path_var.into_iter().flat_map(std::env::split_paths))
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(&name))
        .find(|candidate| candidate.is_file())
}

impl FfTools {
    /// Searches the given places. Returns the names of the missing programs on failure.
    pub fn locate_in(
        exe_dir: Option<&Path>,
        dev_dir: Option<&Path>,
        path_var: Option<&OsStr>,
    ) -> Result<Self, Vec<&'static str>> {
        let ffmpeg = find_in("ffmpeg", exe_dir, dev_dir, path_var);
        let ffprobe = find_in("ffprobe", exe_dir, dev_dir, path_var);
        match (ffmpeg, ffprobe) {
            (Some(ffmpeg), Some(ffprobe)) => Ok(Self { ffmpeg, ffprobe }),
            (ffmpeg, ffprobe) => Err([("ffmpeg", ffmpeg), ("ffprobe", ffprobe)]
                .into_iter()
                .filter_map(|(name, found)| found.is_none().then_some(name))
                .collect()),
        }
    }

    pub fn locate() -> Result<Self, Vec<&'static str>> {
        let exe = std::env::current_exe().ok();
        Self::locate_in(
            exe.as_deref().and_then(Path::parent),
            Some(&source_tree_dir()),
            std::env::var_os("PATH").as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_dir_wins_over_path() {
        let near = tempfile::tempdir().unwrap();
        let in_path = tempfile::tempdir().unwrap();
        for dir in [near.path(), in_path.path()] {
            for name in ["ffmpeg", "ffprobe"] {
                std::fs::write(dir.join(exe_name(name)), b"").unwrap();
            }
        }
        let path = std::env::join_paths([in_path.path()]).unwrap();

        let found = FfTools::locate_in(Some(near.path()), None, Some(&path)).unwrap();
        assert_eq!(found.ffmpeg.parent(), Some(near.path()));

        let found = FfTools::locate_in(None, None, Some(&path)).unwrap();
        assert_eq!(found.ffprobe.parent(), Some(in_path.path()));
    }

    #[test]
    fn the_source_trees_ffmpeg_comes_before_path() {
        let dev = tempfile::tempdir().unwrap();
        let in_path = tempfile::tempdir().unwrap();
        for dir in [dev.path(), in_path.path()] {
            for name in ["ffmpeg", "ffprobe"] {
                std::fs::write(dir.join(exe_name(name)), b"").unwrap();
            }
        }
        let path = std::env::join_paths([in_path.path()]).unwrap();
        let found = FfTools::locate_in(None, Some(dev.path()), Some(&path)).unwrap();
        assert_eq!(found.ffmpeg.parent(), Some(dev.path()));
        assert!(source_tree_dir().ends_with("third_party/ffmpeg"));
    }

    #[test]
    fn reports_what_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(exe_name("ffmpeg")), b"").unwrap();
        let missing = FfTools::locate_in(Some(dir.path()), None, None).unwrap_err();
        assert_eq!(missing, vec!["ffprobe"]);
    }
}
