//! The interface's languages: Russian and English.
//!
//! Every text a user reads comes from the tables in `assets/lang/ru.json` and
//! `assets/lang/en.json` (built into the program), by a stable key such as
//! `export.button`. A key missing in the chosen language falls back to
//! English, then to the key itself. Values name what they take in braces,
//! `{name}`, `{count}`, `{size}`, filled in by [`tr!`](crate::tr); texts are
//! never glued together from pieces.
//!
//! Numbers follow the language too: «18,4 МБ» and "18.4 MB". Time codes such
//! as 00:36.978 are the same in both.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Lang {
    Ru,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Ru, Lang::En];

    /// The language's own name, the same in every interface language.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Ru => "Русский",
            Lang::En => "English",
        }
    }

    /// The code Windows and browsers use.
    pub fn code(self) -> &'static str {
        match self {
            Lang::Ru => "ru",
            Lang::En => "en",
        }
    }

    /// The interface language for a system language such as "ru-RU",
    /// "en-US" or "uk-UA": Russian for Russian, English for everything else.
    pub fn for_system(tag: &str) -> Lang {
        let primary = tag
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if primary == "ru" { Lang::Ru } else { Lang::En }
    }

    fn index(self) -> u8 {
        match self {
            Lang::Ru => 0,
            Lang::En => 1,
        }
    }

    fn from_index(i: u8) -> Lang {
        if i == 0 { Lang::Ru } else { Lang::En }
    }
}

const RU_JSON: &str = include_str!("../../../assets/lang/ru.json");
const EN_JSON: &str = include_str!("../../../assets/lang/en.json");

type Table = HashMap<&'static str, &'static str>;

/// The tables, parsed once. The texts live as long as the program, so a
/// translation is a `&'static str` like the literal it replaced.
fn tables() -> &'static (Table, Table) {
    static TABLES: OnceLock<(Table, Table)> = OnceLock::new();
    TABLES.get_or_init(|| (parse(RU_JSON), parse(EN_JSON)))
}

fn parse(json: &'static str) -> Table {
    let map: HashMap<String, String> = serde_json::from_str(json).unwrap_or_default();
    map.into_iter()
        .map(|(k, v)| {
            (
                &*Box::leak(k.into_boxed_str()),
                &*Box::leak(v.into_boxed_str()),
            )
        })
        .collect()
}

fn table(lang: Lang) -> &'static Table {
    let (ru, en) = tables();
    match lang {
        Lang::Ru => ru,
        Lang::En => en,
    }
}

/// Every key of a language's table, for tests and the settings' search.
pub fn keys(lang: Lang) -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = table(lang).keys().copied().collect();
    keys.sort_unstable();
    keys
}

/// The raw table of a language (for tests).
pub fn entries(lang: Lang) -> Vec<(&'static str, &'static str)> {
    let mut all: Vec<(&'static str, &'static str)> =
        table(lang).iter().map(|(k, v)| (*k, *v)).collect();
    all.sort_unstable();
    all
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

thread_local! {
    /// A language for this thread only: tests that check one language do not
    /// disturb others running at the same time.
    static OVERRIDE: std::cell::Cell<Option<Lang>> = const { std::cell::Cell::new(None) };
}

/// The interface language from now on, in every window and thread.
pub fn set(lang: Lang) {
    CURRENT.store(lang.index(), Ordering::Relaxed);
}

pub fn current() -> Lang {
    OVERRIDE
        .with(|o| o.get())
        .unwrap_or_else(|| Lang::from_index(CURRENT.load(Ordering::Relaxed)))
}

/// Runs `f` with `lang` as this thread's language.
pub fn scoped<R>(lang: Lang, f: impl FnOnce() -> R) -> R {
    let before = OVERRIDE.with(|o| o.replace(Some(lang)));
    let result = f();
    OVERRIDE.with(|o| o.set(before));
    result
}

/// The text of `key` in the current language; English if it has none there,
/// the key itself if neither has it.
pub fn t(key: &'static str) -> &'static str {
    lookup(current(), key).unwrap_or(key)
}

/// [`t`] in a given language.
pub fn t_in(lang: Lang, key: &'static str) -> &'static str {
    lookup(lang, key).unwrap_or(key)
}

fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    table(lang)
        .get(key)
        .or_else(|| table(Lang::En).get(key))
        .copied()
}

/// Puts the values into the `{name}` places of a text. A place without a
/// value stays as it is, so a mistake shows instead of vanishing.
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let name = &after[..close];
                match values.iter().find(|(n, _)| *n == name) {
                    Some((_, value)) => out.push_str(&value.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The names in braces of a text: `{count}` gives `count`.
pub fn placeholders(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        names.push(&after[..close]);
        rest = &after[close + 1..];
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// The text of `key` with its places filled:
/// `tr!("export.saved_to", name = file, count = 3)`.
#[macro_export]
macro_rules! tr {
    ($key:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::fill(
            $crate::i18n::t($key),
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*],
        )
    };
}

/// Which plural form a count takes: Russian has one (1, 21), few (2–4,
/// 22–24) and many (5–20, 11–14, 0); English one (1) and other.
pub fn plural_form(lang: Lang, n: u64) -> &'static str {
    match lang {
        Lang::Ru => match (n % 10, n % 100) {
            (1, r) if r != 11 => "one",
            (2..=4, r) if !(12..=14).contains(&r) => "few",
            _ => "many",
        },
        Lang::En => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

/// The forms a language's plural keys have.
pub fn plural_forms(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::Ru => &["one", "few", "many"],
        Lang::En => &["one", "other"],
    }
}

/// `base.one`, `base.few`... for `n`, with `{count}` and the other values
/// filled in: `plural("unit.folders", 3, &[])` gives «3 папки».
pub fn plural(base: &str, n: u64, values: &[(&str, &dyn Display)]) -> String {
    let lang = current();
    let form = plural_form(lang, n);
    let template = lookup(lang, &format!("{base}.{form}"))
        .or_else(|| lookup(Lang::En, &format!("{base}.{}", plural_form(Lang::En, n))))
        .unwrap_or(base);
    let mut all: Vec<(&str, &dyn Display)> = vec![("count", &n)];
    all.extend_from_slice(values);
    fill(template, &all)
}

/// [`plural`] as a macro: `trn!("unit.folders", n, name = x)`.
#[macro_export]
macro_rules! trn {
    ($base:expr, $n:expr $(, $name:ident = $value:expr)* $(,)?) => {
        $crate::i18n::plural(
            $base,
            ($n) as u64,
            &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),*],
        )
    };
}

/// A number with `places` decimals and the language's separator: «18,4» or "18.4".
pub fn decimal(value: f64, places: usize) -> String {
    let text = format!("{value:.places$}");
    match current() {
        Lang::Ru => text.replace('.', ","),
        Lang::En => text,
    }
}

/// A number with at most `places` decimals, trailing zeros dropped: «2,5», «20».
pub fn decimal_trimmed(value: f64, places: usize) -> String {
    let text = format!("{value:.places$}");
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    };
    match current() {
        Lang::Ru => text.replace('.', ","),
        Lang::En => text,
    }
}

const MB: f64 = 1024.0 * 1024.0;

/// "18,4 МБ" / "18.4 MB", "0,35 МБ", "245 МБ", "1,8 ГБ": the size of a
/// result, finer under 100 MB.
pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 {
        tr!("unit.gb", value = decimal(mb / 1024.0, 1))
    } else if mb >= 100.0 {
        tr!("unit.mb", value = decimal(mb, 0))
    } else if mb >= 1.0 {
        tr!("unit.mb", value = decimal(mb, 1))
    } else {
        tr!("unit.mb", value = decimal(mb, 2))
    }
}

/// "245 МБ", "1,4 ГБ": a size in lists, rounder.
pub fn size_short(bytes: u64) -> String {
    let mb = bytes as f64 / MB;
    if mb >= 1000.0 {
        tr!("unit.gb", value = decimal(mb / 1024.0, 1))
    } else if mb >= 10.0 {
        tr!("unit.mb", value = decimal(mb, 0))
    } else {
        tr!("unit.mb", value = decimal(mb, 1))
    }
}

/// "18,7 с" / "18.7 s".
pub fn seconds(value: f64) -> String {
    tr!("unit.s", value = decimal(value.max(0.0), 1))
}

/// How long ago, in words: «только что», «5 мин назад», «вчера», «2 дн. назад»
/// / "just now", "5 min ago", "yesterday", "2 days ago".
pub fn age(age: std::time::Duration) -> String {
    let s = age.as_secs();
    match s {
        0..60 => t("age.now").to_string(),
        60..3600 => trn!("age.minutes", s / 60),
        3600..86_400 => trn!("age.hours", s / 3600),
        86_400..172_800 => t("age.yesterday").to_string(),
        _ => trn!("age.days", s / 86_400),
    }
}

/// The language Windows shows its own interface in, as "ru-RU"; `None`
/// where that cannot be asked.
pub fn system_language() -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{
            GetUserDefaultLocaleName, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
        };
        let (mut count, mut len) = (0u32, 0u32);
        // SAFETY: the first call only asks for the buffer length.
        let ok = unsafe {
            GetUserPreferredUILanguages(
                MUI_LANGUAGE_NAME,
                &mut count,
                std::ptr::null_mut(),
                &mut len,
            )
        };
        if ok != 0 && len > 0 {
            let mut buf = vec![0u16; len as usize];
            // SAFETY: `buf` holds `len` UTF-16 units, as the first call asked.
            let ok = unsafe {
                GetUserPreferredUILanguages(
                    MUI_LANGUAGE_NAME,
                    &mut count,
                    buf.as_mut_ptr(),
                    &mut len,
                )
            };
            if ok != 0 {
                // A list of names, each ended by a zero; the first is preferred.
                let first: Vec<u16> = buf.iter().copied().take_while(|&c| c != 0).collect();
                if !first.is_empty() {
                    return Some(String::from_utf16_lossy(&first));
                }
            }
        }
        let mut buf = [0u16; 85];
        // SAFETY: `buf` is LOCALE_NAME_MAX_LENGTH (85) units long.
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n > 1 {
            return Some(String::from_utf16_lossy(&buf[..(n - 1) as usize]));
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::var("LANG").ok().filter(|l| !l.is_empty())
    }
}

/// The interface language for this computer: Russian on a Russian system,
/// English on any other.
pub fn detect() -> Lang {
    system_language().map_or(Lang::En, |tag| Lang::for_system(&tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// A key without its plural form: `unit.folders.few` is `unit.folders`.
    fn base(key: &str) -> &str {
        for form in ["one", "few", "many", "other"] {
            if let Some(b) = key.strip_suffix(form).and_then(|b| b.strip_suffix('.')) {
                return b;
            }
        }
        key
    }

    fn is_plural(lang: Lang, key: &str) -> bool {
        plural_forms(lang)
            .iter()
            .any(|f| key.ends_with(&format!(".{f}")))
    }

    #[test]
    fn both_languages_have_the_same_keys() {
        let set = |lang: Lang| -> BTreeSet<&str> { keys(lang).into_iter().map(base).collect() };
        let (ru, en) = (set(Lang::Ru), set(Lang::En));
        let only_ru: Vec<_> = ru.difference(&en).collect();
        let only_en: Vec<_> = en.difference(&ru).collect();
        assert!(
            only_ru.is_empty() && only_en.is_empty(),
            "only in ru: {only_ru:?}\nonly in en: {only_en:?}"
        );
        assert!(ru.len() > 300, "the tables are read: {}", ru.len());
        // Plural keys have every form of their language.
        for lang in Lang::ALL {
            let all: BTreeSet<&str> = keys(lang).into_iter().collect();
            for key in &all {
                if is_plural(lang, key) {
                    for form in plural_forms(lang) {
                        let want = format!("{}.{form}", base(key));
                        assert!(all.contains(want.as_str()), "{lang:?}: {want} is missing");
                    }
                }
            }
        }
    }

    #[test]
    fn places_and_values_match() {
        let en: HashMap<&str, &str> = entries(Lang::En).into_iter().collect();
        let mut by_base: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        for (k, v) in entries(Lang::En) {
            by_base.entry(base(k)).or_default().extend(placeholders(v));
        }
        for (key, ru) in entries(Lang::Ru) {
            assert!(!ru.trim().is_empty(), "ru: {key} is empty");
            let ru_places: BTreeSet<&str> = placeholders(ru).into_iter().collect();
            if is_plural(Lang::Ru, key) {
                let en_places = by_base.get(base(key)).cloned().unwrap_or_default();
                assert_eq!(ru_places, en_places, "places of {key}");
            } else {
                let en_value = en.get(key).unwrap_or_else(|| panic!("en has no {key}"));
                let en_places: BTreeSet<&str> = placeholders(en_value).into_iter().collect();
                assert_eq!(
                    ru_places, en_places,
                    "places of {key}: «{ru}» / \"{en_value}\""
                );
            }
        }
        for (key, value) in entries(Lang::En) {
            assert!(!value.trim().is_empty(), "en: {key} is empty");
        }
    }

    #[test]
    fn the_english_table_is_english() {
        // The language row is named in both languages on purpose: someone who
        // cannot read the current one still finds it.
        for (key, value) in entries(Lang::En)
            .into_iter()
            .filter(|(k, _)| *k != "lang.name")
        {
            assert!(
                !value.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c))
                    || value.contains("Русский"),
                "en: {key} = {value}"
            );
        }
    }

    #[test]
    fn plural_forms_of_both_languages() {
        let ru: Vec<&str> = [0, 1, 2, 4, 5, 11, 12, 14, 21, 22, 25, 101, 111]
            .iter()
            .map(|&n| plural_form(Lang::Ru, n))
            .collect();
        assert_eq!(
            ru,
            [
                "many", "one", "few", "few", "many", "many", "many", "many", "one", "few", "many",
                "one", "many"
            ]
        );
        assert_eq!(plural_form(Lang::En, 1), "one");
        assert_eq!(plural_form(Lang::En, 0), "other");
        assert_eq!(plural_form(Lang::En, 21), "other");
        scoped(Lang::Ru, || {
            assert_eq!(trn!("unit.folders", 1), "1 папка");
            assert_eq!(trn!("unit.folders", 3), "3 папки");
            assert_eq!(trn!("unit.folders", 12), "12 папок");
        });
        scoped(Lang::En, || {
            assert_eq!(trn!("unit.folders", 1), "1 folder");
            assert_eq!(trn!("unit.folders", 3), "3 folders");
        });
    }

    #[test]
    fn numbers_sizes_and_ages_follow_the_language() {
        let mb = 1024 * 1024;
        scoped(Lang::Ru, || {
            assert_eq!(size(18 * mb + 400 * 1024), "18,4 МБ");
            assert_eq!(size(2 * 1024 * mb), "2,0 ГБ");
            assert_eq!(seconds(18.66), "18,7 с");
            assert_eq!(age(std::time::Duration::from_secs(90_000)), "вчера");
            assert_eq!(
                age(std::time::Duration::from_secs(2 * 86_400 + 5)),
                "2 дн. назад"
            );
            assert_eq!(decimal_trimmed(2.50, 2), "2,5");
        });
        scoped(Lang::En, || {
            assert_eq!(size(18 * mb + 400 * 1024), "18.4 MB");
            assert_eq!(size_short(245 * mb), "245 MB");
            assert_eq!(seconds(18.66), "18.7 s");
            assert_eq!(age(std::time::Duration::from_secs(90_000)), "yesterday");
            assert_eq!(
                age(std::time::Duration::from_secs(2 * 86_400 + 5)),
                "2 days ago"
            );
            assert_eq!(age(std::time::Duration::from_secs(5 * 60)), "5 min ago");
        });
        // Time codes are the same everywhere.
        assert_eq!(crate::timefmt::timecode(36.978), "00:36.978");
    }

    #[test]
    fn values_fill_their_places() {
        assert_eq!(fill("{a} и {b}", &[("a", &1), ("b", &"два")]), "1 и два");
        assert_eq!(fill("{missing} {a}", &[("a", &"x")]), "{missing} x");
        assert_eq!(fill("no {end", &[]), "no {end");
        assert_eq!(placeholders("{size} of {limit}, {size}"), ["limit", "size"]);
    }

    #[test]
    fn a_missing_key_falls_back() {
        assert_eq!(t("no.such.key"), "no.such.key");
        scoped(Lang::Ru, || assert_eq!(t("lang.name"), "Язык / Language"));
    }

    #[test]
    fn system_languages_map_to_two() {
        assert_eq!(Lang::for_system("ru-RU"), Lang::Ru);
        assert_eq!(Lang::for_system("ru"), Lang::Ru);
        assert_eq!(Lang::for_system("RU_ru"), Lang::Ru);
        assert_eq!(Lang::for_system("uk-UA"), Lang::En);
        assert_eq!(Lang::for_system("en-US"), Lang::En);
        assert_eq!(Lang::for_system("de-DE"), Lang::En);
        assert_eq!(Lang::for_system(""), Lang::En);
    }

    /// No Russian text in the program's code: every word a user reads comes
    /// from the tables. Comments and tests may have it.
    #[test]
    fn no_cyrillic_outside_the_tables() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = Vec::new();
        for krate in ["core", "app"] {
            let src = root.join(krate).join("src");
            let mut stack = vec![src];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|e| e == "rs") {
                        let text = std::fs::read_to_string(&path).unwrap();
                        for (line, literal) in cyrillic_literals(&text) {
                            found.push(format!("{}:{line}: {literal}", path.display()));
                        }
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "Russian text in code, move it to assets/lang:\n{}",
            found.join("\n")
        );
    }

    /// String literals with Cyrillic in the code before its tests, with their
    /// line numbers; comments are skipped. The language names are allowed.
    fn cyrillic_literals(text: &str) -> Vec<(usize, String)> {
        let tests = ["\n#[cfg(test)]", "\n#[cfg(all(test"]
            .iter()
            .filter_map(|m| text.find(m))
            .min();
        let code = &text[..tests.unwrap_or(text.len())];
        let mut out = Vec::new();
        let chars: Vec<char> = code.chars().collect();
        let (mut i, mut line) = (0, 1);
        while i < chars.len() {
            let c = chars[i];
            if c == '\n' {
                line += 1;
                i += 1;
            } else if c == '/' && chars.get(i + 1) == Some(&'/') {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            } else if c == '/' && chars.get(i + 1) == Some(&'*') {
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 2;
            } else if c == '\'' {
                // A char literal ('a', '\n', '…') or a lifetime ('a): skip either.
                if chars.get(i + 2) == Some(&'\'') {
                    i += 3;
                } else if chars.get(i + 1) == Some(&'\\') {
                    i += 2;
                    while i < chars.len() && chars[i] != '\'' {
                        i += 1;
                    }
                    i += 1;
                } else {
                    i += 1;
                }
            } else if c == '"' {
                let start_line = line;
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        s.push(chars[i]);
                        i += 1;
                    }
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    s.push(chars[i]);
                    i += 1;
                }
                i += 1;
                if s.chars().any(|c| ('\u{400}'..='\u{4ff}').contains(&c)) && s != "Русский"
                {
                    out.push((start_line, s));
                }
            } else {
                i += 1;
            }
        }
        out
    }
}
