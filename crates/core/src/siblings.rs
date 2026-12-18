//! The videos next to the open file, for «Предыдущий файл» and «Следующий
//! файл»: the folder's video files (no hidden or system ones), by name as
//! Windows Explorer sorts them, or by when they were changed.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// «Порядок переключения файлов».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Order {
    /// By name, numbers as numbers: «клип 2» before «клип 10».
    #[default]
    Name,
    /// Oldest first, as they were recorded.
    Modified,
}

impl From<String> for Order {
    /// An unknown word reads as the default.
    fn from(s: String) -> Self {
        if s == "modified" {
            Self::Modified
        } else {
            Self::Name
        }
    }
}

impl From<Order> for String {
    fn from(o: Order) -> Self {
        match o {
            Order::Name => "name",
            Order::Modified => "modified",
        }
        .into()
    }
}

/// Names compared as Explorer does (`StrCmpLogicalW`): letters without
/// regard to case, runs of digits by their value («2» < «10»), and when the
/// values are equal the run with fewer leading zeros first.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    // «2» and «02» are equal until the rest of the names says otherwise.
    let mut zeros = Ordering::Equal;
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return zeros,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                    let mut run = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        run.push(c);
                        it.next();
                    }
                    run
                };
                let (ra, rb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (ra.trim_start_matches('0'), rb.trim_start_matches('0'));
                let by_value = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if by_value != Ordering::Equal {
                    return by_value;
                }
                if zeros == Ordering::Equal {
                    zeros = ra.len().cmp(&rb.len());
                }
            }
            (Some(x), Some(y)) => {
                let (lx, ly) = (x.to_lowercase(), y.to_lowercase());
                let by_letter = lx.cmp(ly);
                if by_letter != Ordering::Equal {
                    return by_letter;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// A video file of the folder, with what it is sorted by.
#[derive(Debug, Clone, PartialEq)]
pub struct Sibling {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

/// Puts the files in `order`; names that compare equal keep a fixed order.
pub fn sort(files: &mut [Sibling], order: Order) {
    let name = |s: &Sibling| {
        s.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    files.sort_by(|a, b| {
        let by_name = || natural_cmp(&name(a), &name(b)).then_with(|| name(a).cmp(&name(b)));
        match order {
            Order::Name => by_name(),
            Order::Modified => a.modified.cmp(&b.modified).then_with(by_name),
        }
    });
}

/// The video files of `dir` in `order`: hidden and system files left out
/// (and names starting with a dot), folders too.
pub fn list(dir: &Path, order: Order) -> Vec<Sibling> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<Sibling> = read
        .flatten()
        .filter_map(|item| {
            let path = item.path();
            let meta = std::fs::metadata(&path).ok()?;
            let name = item.file_name().to_string_lossy().into_owned();
            (meta.is_file()
                && !name.starts_with('.')
                && !crate::browse::is_hidden(&meta)
                && crate::browse::is_video(&path))
            .then(|| Sibling {
                path,
                modified: meta.modified().ok(),
            })
        })
        .collect();
    sort(&mut files, order);
    files
}

/// Same file: Windows paths do not care about case.
fn same(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// The files before and after `current` in `files`; `None` at an end, or
/// when `current` is not among them.
pub fn around(files: &[Sibling], current: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(i) = files.iter().position(|s| same(&s.path, current)) else {
        return (None, None);
    };
    (
        i.checked_sub(1).map(|k| files[k].path.clone()),
        files.get(i + 1).map(|s| s.path.clone()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn names_sort_as_explorer_sorts_them() {
        let mut names = vec![
            "clip 10.mp4",
            "Clip 2.mp4",
            "clip 1.mp4",
            "clip 02.mp4",
            "a.mkv",
            "clip 2b.mp4",
            "B.mov",
            "clip 100.mp4",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            [
                "a.mkv",
                "B.mov",
                "clip 1.mp4",
                "Clip 2.mp4",
                "clip 02.mp4",
                "clip 2b.mp4",
                "clip 10.mp4",
                "clip 100.mp4"
            ]
        );
        assert_eq!(natural_cmp("x9", "x10"), Ordering::Less);
        assert_eq!(natural_cmp("ABC", "abc"), Ordering::Equal);
        assert_eq!(
            natural_cmp("2024-01-05 10-00", "2024-01-05 9-30"),
            Ordering::Greater
        );
    }

    #[test]
    fn the_folder_gives_its_videos_in_order_and_the_neighbours_of_one() {
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let p = dir.path().join(name);
            std::fs::write(&p, b"x").unwrap();
            p
        };
        let c10 = make("clip 10.mkv");
        let c2 = make("clip 2.mp4");
        let c1 = make("clip 1.MOV");
        make("notes.txt");
        make(".hidden.mp4");
        std::fs::create_dir(dir.path().join("folder.mp4")).unwrap();
        #[cfg(windows)]
        {
            let hidden = make("secret.mp4");
            let status = std::process::Command::new("attrib")
                .arg("+h")
                .arg(&hidden)
                .status();
            assert!(status.is_ok_and(|s| s.success()));
        }
        let files = list(dir.path(), Order::Name);
        let names: Vec<PathBuf> = files.iter().map(|s| s.path.clone()).collect();
        assert_eq!(names, [c1.clone(), c2.clone(), c10.clone()]);
        // In the middle: both ways; at the ends: one way only.
        assert_eq!(around(&files, &c2), (Some(c1.clone()), Some(c10.clone())));
        assert_eq!(around(&files, &c1), (None, Some(c2.clone())));
        assert_eq!(around(&files, &c10), (Some(c2.clone()), None));
        // The case of the path does not matter on Windows.
        let upper = PathBuf::from(c2.to_string_lossy().to_uppercase());
        assert_eq!(around(&files, &upper).1, Some(c10.clone()));
        // Not in the folder (removed meanwhile): nowhere to go.
        assert_eq!(around(&files, &dir.path().join("gone.mp4")), (None, None));
    }

    #[test]
    fn by_date_oldest_first() {
        let at = |s: u64| Some(SystemTime::UNIX_EPOCH + Duration::from_secs(s));
        let mut files = vec![
            Sibling {
                path: "a 1.mp4".into(),
                modified: at(300),
            },
            Sibling {
                path: "a 2.mp4".into(),
                modified: at(100),
            },
            Sibling {
                path: "a 3.mp4".into(),
                modified: at(200),
            },
        ];
        sort(&mut files, Order::Modified);
        let names: Vec<_> = files
            .iter()
            .map(|s| s.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a 2.mp4", "a 3.mp4", "a 1.mp4"]);
        sort(&mut files, Order::Name);
        assert_eq!(files[0].path, PathBuf::from("a 1.mp4"));
    }
}
