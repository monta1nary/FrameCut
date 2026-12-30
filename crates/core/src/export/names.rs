//! The finished file's name: the suffixes, the name template, and what Windows
//! allows.

use super::*;

/// `<name>_cut.mp4`, then `<name>_cut_2.mp4` and so on; never an existing file.
/// Added to the source's name for a cut: `clip_cut.mp4`.
pub const CUT_SUFFIX: &str = "_cut";

/// For a file compressed to a size: `clip_10MB.mp4`, `clip_7.5MB.mp4`.
pub fn size_suffix(limit_mb: f64) -> String {
    format!("_{}MB", format_mb(limit_mb).replace(',', "."))
}

pub fn output_path(
    dir: &Path,
    input: &Path,
    container: Container,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    output_path_named(dir, input, CUT_SUFFIX, container, exists)
}

/// `<source name><suffix>.<ext>` in `dir`, numbered when taken.
pub fn output_path_named(
    dir: &Path,
    input: &Path,
    name_suffix: &str,
    container: Container,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    output_path_base(
        dir,
        &format!("{}{name_suffix}", source_stem(input)),
        container,
        exists,
    )
}

/// The source's name without its extension.
pub(super) fn source_stem(input: &Path) -> String {
    input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into())
}

/// `<base>.<ext>` in `dir`, then `<base>_2.<ext>` and so on: never a file that exists.
pub fn output_path_base(
    dir: &Path,
    base: &str,
    container: Container,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    (1..)
        .map(|n| {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("_{n}")
            };
            dir.join(format!("{base}{suffix}.{}", container.extension()))
        })
        .find(|p| !exists(p))
        .expect("an unused name always exists")
}

/// A moment of the local clock, for `{date}` and `{time}` in a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl Stamp {
    /// Now, by the computer's clock and time zone.
    #[cfg(windows)]
    pub fn now() -> Self {
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime only writes the structure it is given.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            GetLocalTime(&mut t);
            t
        };
        Self {
            year: t.wYear,
            month: t.wMonth as u8,
            day: t.wDay as u8,
            hour: t.wHour as u8,
            minute: t.wMinute as u8,
            second: t.wSecond as u8,
        }
    }

    /// Now, in UTC: other systems have no time zone at hand here.
    #[cfg(not(windows))]
    pub fn now() -> Self {
        let secs = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let (days, rest) = (secs / 86_400, secs % 86_400);
        // Days to a civil date (Howard Hinnant's algorithm).
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as u16;
        Self {
            year,
            month,
            day,
            hour: (rest / 3600) as u8,
            minute: (rest / 60 % 60) as u8,
            second: (rest % 60) as u8,
        }
    }
}

/// What a name template may hold, in English; [`NAME_ALIASES`] are the same
/// fields as typed in Russian.
pub const NAME_FIELDS: [&str; 7] = [
    "{name}", "{n}", "{date}", "{time}", "{start}", "{end}", "{dur}",
];

/// The Russian names of the fields: {имя}, {номер}, {дата}, {время},
/// {начало}, {конец}, {длит}.
pub const NAME_ALIASES: [(&str, &str); 7] = [
    ("{\u{438}\u{43c}\u{44f}}", "{name}"),
    ("{\u{43d}\u{43e}\u{43c}\u{435}\u{440}}", "{n}"),
    ("{\u{434}\u{430}\u{442}\u{430}}", "{date}"),
    ("{\u{432}\u{440}\u{435}\u{43c}\u{44f}}", "{time}"),
    ("{\u{43d}\u{430}\u{447}\u{430}\u{43b}\u{43e}}", "{start}"),
    ("{\u{43a}\u{43e}\u{43d}\u{435}\u{446}}", "{end}"),
    ("{\u{434}\u{43b}\u{438}\u{442}}", "{dur}"),
];

/// The fields as a list for a hint: in Russian {имя}, {номер}…, else
/// {name}, {n}…; `other` the other way round.
pub fn field_list(other: bool) -> String {
    let russian = (crate::i18n::current() == crate::i18n::Lang::Ru) != other;
    NAME_ALIASES
        .iter()
        .map(|(ru, en)| if russian { *ru } else { *en })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether names made by `template` change with the cut.
pub fn names_the_cut(template: &str) -> bool {
    let cut = ["{start}", "{end}", "{dur}"];
    NAME_ALIASES
        .iter()
        .filter(|(_, en)| cut.contains(en))
        .any(|(ru, en)| template.contains(ru) || template.contains(en))
}

/// A full path of a finished file stays within this many characters: older
/// programs and Explorer's copy do not take longer ones.
pub const MAX_PATH_CHARS: usize = 240;

/// Room kept in a name for the number a taken name gets (`_2`, `_10`…).
pub(super) const NUMBER_ROOM: usize = 4;

/// Names Windows keeps for devices: a file cannot be called so, with any
/// extension.
pub(super) const RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A name made fit for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanName {
    pub name: String,
    /// Characters Windows does not allow were replaced with `_`, or the name
    /// was one Windows keeps for a device.
    pub changed: bool,
}

/// Whether Windows does not allow `c` in a file name.
pub fn bad_in_name(c: char) -> bool {
    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// The device Windows would take `name` for: what comes before the first
/// dot counts («con.part 2»).
pub fn device_name(name: &str) -> Option<String> {
    let head = name.split('.').next().unwrap_or_default().trim_end();
    RESERVED_NAMES
        .contains(&head.to_uppercase().as_str())
        .then(|| head.to_string())
}

/// `raw` as a file name without its extension: characters Windows does not
/// allow (`\ / : * ? " < > |` and control characters) become `_`, a typed
/// video extension is dropped (the format gives it), spaces and dots at the
/// end go (Windows drops them), and a device name (CON, PRN, AUX, NUL,
/// COM1…, LPT1…) gets a `_`. `None`: nothing is left.
pub fn clean_name(raw: &str) -> Option<CleanName> {
    let mut changed = false;
    let replaced: String = raw
        .chars()
        .map(|c| {
            if bad_in_name(c) {
                changed = true;
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut name = replaced.trim().to_string();
    // «clip.mp4» typed: the extension comes from the format.
    let lower = name.to_lowercase();
    if let Some(ext) = crate::browse::VIDEO_EXTENSIONS
        .iter()
        .chain(&["gif"])
        .find(|e| lower.ends_with(&format!(".{e}")))
    {
        name.truncate(name.len() - ext.len() - 1);
    }
    // Windows drops dots and spaces at the end of a name.
    let name = name.trim_end_matches(['.', ' ']).trim().to_string();
    if name.is_empty() {
        return None;
    }
    if device_name(&name).is_some() {
        let (head, tail) = name.split_at(name.find('.').unwrap_or(name.len()));
        return Some(CleanName {
            name: format!("{head}_{tail}"),
            changed: true,
        });
    }
    Some(CleanName { name, changed })
}

/// `name` shortened so that `dir\name_NN.ext` stays within
/// [`MAX_PATH_CHARS`]; at least one character is kept.
pub fn fit_length(name: &str, dir: &Path, container: Container) -> String {
    let dir_chars = dir.as_os_str().to_string_lossy().chars().count();
    let room = MAX_PATH_CHARS
        .saturating_sub(dir_chars + 1 + 1 + container.extension().len() + NUMBER_ROOM)
        .max(1);
    if name.chars().count() <= room {
        return name.to_string();
    }
    let short: String = name.chars().take(room).collect();
    let short = short.trim_end_matches(['.', ' ']).to_string();
    if short.is_empty() {
        name.chars().take(1).collect()
    } else {
        short
    }
}

/// Whether `template` numbers the fragments itself ({n} or {номер}).
pub fn has_number_field(template: &str) -> bool {
    template.contains("{n}") || template.contains(NAME_ALIASES[1].0)
}

/// The template with every field filled in, not yet made fit for a file.
pub(super) fn fill(
    template: &str,
    source: &Path,
    (start, end): (f64, f64),
    number: usize,
    now: &Stamp,
) -> String {
    let clock = |t: f64| crate::timefmt::tick_label(t.max(0.0), 1.0).replace([':', '.'], "-");
    let mut text = template.to_string();
    for (alias, field) in NAME_ALIASES {
        text = text.replace(alias, field);
    }
    text.replace("{name}", &source_stem(source))
        .replace("{n}", &number.to_string())
        .replace(
            "{date}",
            &format!("{:04}-{:02}-{:02}", now.year, now.month, now.day),
        )
        .replace(
            "{time}",
            &format!("{:02}-{:02}-{:02}", now.hour, now.minute, now.second),
        )
        .replace("{start}", &clock(start))
        .replace("{end}", &clock(end))
        .replace("{dur}", &clock(end - start))
}

/// The name of a cut, without its extension, from `template`: `{name}` the
/// source's name without its extension, `{date}` 2026-12-15, `{time}`
/// 14-03-27, `{start}` and `{end}` the cut's ends and `{dur}` its length as
/// 01-02 (minutes and seconds; with hours 1-02-03), `{n}` 1; the Russian
/// names of [`NAME_ALIASES`] the same. Anything else stays as written; see
/// [`clean_name`] for what a file name may not hold. A name of nothing is
/// the default `<name>_cut`.
pub fn render_name(template: &str, source: &Path, start: f64, end: f64, now: &Stamp) -> String {
    render_fragment(template, source, (start, end), (1, 1), now).name
}

/// [`render_name`] for fragment `number` of `count`. With more than one and
/// no `{n}` in the template, `_1`, `_2`… is added, so that they differ.
pub fn render_fragment(
    template: &str,
    source: &Path,
    range: (f64, f64),
    (number, count): (usize, usize),
    now: &Stamp,
) -> CleanName {
    let filled = fill(template, source, range, number, now);
    let mut clean = clean_name(&filled).unwrap_or_else(|| CleanName {
        name: format!("{}{CUT_SUFFIX}", source_stem(source)),
        changed: false,
    });
    if count > 1 && !has_number_field(template) {
        clean.name = format!("{}_{number}", clean.name);
    }
    clean
}
