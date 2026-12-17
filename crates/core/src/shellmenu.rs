//! The "FrameCut" submenu on video files in Explorer.
//!
//! Everything lives under `HKEY_CURRENT_USER\Software\Classes`, so no
//! administrator rights are needed and other users are not affected:
//!
//! ```text
//! SystemFileAssociations\.mp4\shell\FrameCut      MUIVerb, Icon, ExtendedSubCommandsKey
//! …the same for .mkv .mov .webm .avi
//! FrameCut.Menu\shell\1quick                      MUIVerb, Icon
//! FrameCut.Menu\shell\1quick\command              "framecut.exe" --quick "%1"
//! FrameCut.Menu\shell\2size1\command              "framecut.exe" --compress 10 "%1"
//! FrameCut.Menu\shell\2size2\command              "framecut.exe" --compress 25 "%1"
//! FrameCut.Menu\shell\4open\command               "framecut.exe" --open "%1"
//! FrameCut.MenuConvert\shell\…                     the same, and
//! FrameCut.MenuConvert\shell\3remux\command        "framecut.exe" --remux "%1"
//! ```
//!
//! .mkv, .mov, .webm and .avi open `FrameCut.MenuConvert`: their menu also has
//! «Конвертировать в MP4». An MP4 needs no converting.
//!
//! `SystemFileAssociations` adds the menu whatever program the type is opened
//! with, and leaves the user's choice of that program alone. The items are kept
//! once under `FrameCut.Menu` and shared by every extension. Registering always
//! removes the old entries first, so changed sizes or a moved program leave
//! nothing stale; removing also deletes the parent keys it leaves empty.
//!
//! The program was called QuickCut before: its keys (`shell\QuickCut`,
//! `QuickCut.Menu`) are removed along with ours, so the menu never shows both.
//!
//! `Icon` is `"<program>",0`: the first icon in the program file.

/// File types that get the menu.
pub const EXTENSIONS: [&str; 5] = ["mp4", "mkv", "mov", "webm", "avi"];
/// The submenu's key under each type's `shell`.
pub const VERB: &str = "FrameCut";
/// Where the submenu's items live, relative to the classes root.
pub const SUBMENU: &str = "FrameCut.Menu";
/// The items with «Конвертировать в MP4», for the types that are not MP4.
pub const SUBMENU_CONVERT: &str = "FrameCut.MenuConvert";

/// The submenu a file type opens.
pub fn submenu_for(ext: &str) -> &'static str {
    if crate::remux::REMUX_EXTENSIONS.contains(&ext) {
        SUBMENU_CONVERT
    } else {
        SUBMENU
    }
}
/// The same keys under the old name of the program; only ever deleted.
const LEGACY_VERB: &str = "QuickCut";
const LEGACY_SUBMENU: &str = "QuickCut.Menu";
/// The real classes root of the current user.
pub const CLASSES: &str = r"Software\Classes";

/// One item of the submenu.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Key name; items are listed in its order.
    pub key: String,
    pub label: String,
    /// Arguments before the file.
    pub args: String,
}

/// "10", "7.5": the number as the command line gets it.
fn plain_mb(mb: f64) -> String {
    let text = format!("{mb:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The items for these "compress" sizes, named in the interface's language
/// (a menu written in another language reads as outdated and is rewritten).
pub fn items(sizes: &[f64]) -> Vec<Item> {
    let mut items = vec![Item {
        key: "1quick".into(),
        label: crate::i18n::t("menu.quick").into(),
        args: "--quick".into(),
    }];
    for (k, &mb) in sizes.iter().enumerate() {
        items.push(Item {
            key: format!("2size{}", k + 1),
            label: crate::tr!("menu.compress", size = crate::i18n::decimal_trimmed(mb, 2)),
            args: format!("--compress {}", plain_mb(mb)),
        });
    }
    items.push(Item {
        key: "4open".into(),
        label: crate::i18n::t("menu.open").into(),
        args: "--open".into(),
    });
    items
}

/// The items of the types that are not MP4: the same, and «Конвертировать в
/// MP4» after the sizes.
pub fn convert_items(sizes: &[f64]) -> Vec<Item> {
    let mut items = items(sizes);
    let at = items.len() - 1;
    items.insert(
        at,
        Item {
            key: "3remux".into(),
            label: crate::i18n::t("menu.remux").into(),
            args: "--remux".into(),
        },
    );
    items
}

/// Each submenu with its items.
fn submenus(sizes: &[f64]) -> [(&'static str, Vec<Item>); 2] {
    [
        (SUBMENU, items(sizes)),
        (SUBMENU_CONVERT, convert_items(sizes)),
    ]
}

/// The command Explorer runs: the program and the file both quoted, so spaces
/// and Cyrillic in either survive.
pub fn command(exe: &std::path::Path, item: &Item) -> String {
    format!("\"{}\" {} \"%1\"", exe.display(), item.args)
}

/// The registry value that shows the program's own icon, quoted for spaces.
pub fn icon(exe: &std::path::Path) -> String {
    format!("\"{}\",0", exe.display())
}

/// Whether the menu is there and matches this program and these sizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Absent,
    Current,
    /// There, but for another path of the program or other sizes.
    Outdated,
}

#[cfg(windows)]
pub use imp::{legacy_present, register, registered_exe, state, unregister};

#[cfg(not(windows))]
pub fn legacy_present(_: &str) -> bool {
    false
}

#[cfg(not(windows))]
pub fn registered_exe(_: &str) -> Option<std::path::PathBuf> {
    None
}

/// The program in a command written by [`command`].
pub fn exe_of(command: &str) -> Option<std::path::PathBuf> {
    let rest = command.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(std::path::PathBuf::from(&rest[..end]))
}

#[cfg(not(windows))]
pub fn register(_: &str, _: &std::path::Path, _: &[f64]) -> Result<(), String> {
    Err(crate::i18n::t("menu.windows_only").into())
}

#[cfg(not(windows))]
pub fn unregister(_: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(not(windows))]
pub fn state(_: &str, _: &std::path::Path, _: &[f64]) -> State {
    State::Absent
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteKeyW, RegDeleteTreeW, RegOpenKeyExW, RegQueryInfoKeyW,
        RegQueryValueExW, RegSetValueExW,
    };
    use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

    use super::{
        CLASSES, EXTENSIONS, LEGACY_SUBMENU, LEGACY_VERB, SUBMENU, SUBMENU_CONVERT, State, VERB,
        command, icon, items, submenu_for, submenus,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: opened by `create` or `open`.
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Key {
        fn create(path: &str) -> Result<Key, String> {
            let mut key = std::ptr::null_mut();
            let name = wide(path);
            // SAFETY: valid strings and out pointer.
            let err = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    name.as_ptr(),
                    0,
                    std::ptr::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE | KEY_READ,
                    std::ptr::null(),
                    &mut key,
                    std::ptr::null_mut(),
                )
            };
            if err == ERROR_SUCCESS {
                Ok(Key(key))
            } else {
                Err(crate::tr!("menu.write_failed_at", path = path, code = err))
            }
        }

        fn open(path: &str) -> Option<Key> {
            let mut key = std::ptr::null_mut();
            let name = wide(path);
            // SAFETY: valid string and out pointer.
            let err =
                unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, KEY_READ, &mut key) };
            (err == ERROR_SUCCESS).then_some(Key(key))
        }

        /// `None` sets the key's default value.
        fn set(&self, name: Option<&str>, value: &str) -> Result<(), String> {
            let name = name.map(wide);
            let data = wide(value);
            // SAFETY: the data is a NUL-terminated UTF-16 string of the given byte length.
            let err = unsafe {
                RegSetValueExW(
                    self.0,
                    name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            };
            if err == ERROR_SUCCESS {
                Ok(())
            } else {
                Err(crate::tr!("menu.write_failed", code = err))
            }
        }

        fn get(&self, name: Option<&str>) -> Option<String> {
            let name = name.map(wide);
            let name_ptr = name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr());
            let mut len = 0u32;
            // SAFETY: size query, then a read into a buffer of that size.
            unsafe {
                if RegQueryValueExW(
                    self.0,
                    name_ptr,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut len,
                ) != ERROR_SUCCESS
                {
                    return None;
                }
                let mut buf = vec![0u16; (len as usize).div_ceil(2)];
                if RegQueryValueExW(
                    self.0,
                    name_ptr,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    buf.as_mut_ptr().cast(),
                    &mut len,
                ) != ERROR_SUCCESS
                {
                    return None;
                }
                let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
                Some(String::from_utf16_lossy(&buf[..end]))
            }
        }

        /// Subkeys and values.
        fn counts(&self) -> (u32, u32) {
            let (mut keys, mut values) = (0u32, 0u32);
            // SAFETY: only the two counts are asked for.
            unsafe {
                RegQueryInfoKeyW(
                    self.0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    &mut keys,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut values,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            (keys, values)
        }
    }

    fn delete_tree(path: &str) -> Result<(), String> {
        let name = wide(path);
        // SAFETY: a valid string.
        let err = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, name.as_ptr()) };
        if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
            // RegDeleteTreeW empties the key; the key itself goes separately.
            delete_if_empty(path);
            Ok(())
        } else {
            Err(crate::tr!("menu.delete_failed", path = path, code = err))
        }
    }

    /// Deletes a key with no subkeys and no values.
    fn delete_if_empty(path: &str) {
        let empty = Key::open(path).is_some_and(|k| k.counts() == (0, 0));
        if empty {
            let name = wide(path);
            // SAFETY: a valid string.
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, name.as_ptr()) };
        }
    }

    fn notify_shell(root: &str) {
        if root == CLASSES {
            // SAFETY: no items are passed with this event.
            unsafe {
                SHChangeNotify(
                    SHCNE_ASSOCCHANGED as i32,
                    SHCNF_IDLIST,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
        }
    }

    fn type_key(root: &str, ext: &str) -> String {
        format!(r"{root}\SystemFileAssociations\.{ext}")
    }

    /// Removes the menu, the one of the program's old name, and the keys they
    /// leave empty.
    pub fn unregister(root: &str) -> Result<(), String> {
        let mut result = Ok(());
        for ext in EXTENSIONS {
            let ty = type_key(root, ext);
            for verb in [VERB, LEGACY_VERB] {
                if let Err(e) = delete_tree(&format!(r"{ty}\shell\{verb}")) {
                    result = Err(e);
                }
            }
            delete_if_empty(&format!(r"{ty}\shell"));
            delete_if_empty(&ty);
        }
        delete_if_empty(&format!(r"{root}\SystemFileAssociations"));
        for submenu in [SUBMENU, SUBMENU_CONVERT, LEGACY_SUBMENU] {
            if let Err(e) = delete_tree(&format!(r"{root}\{submenu}")) {
                result = Err(e);
            }
        }
        notify_shell(root);
        result
    }

    /// Items of QuickCut, the program's old name, are still in the menu.
    pub fn legacy_present(root: &str) -> bool {
        Key::open(&format!(r"{root}\{LEGACY_SUBMENU}")).is_some()
            || EXTENSIONS.iter().any(|ext| {
                Key::open(&format!(r"{}\shell\{LEGACY_VERB}", type_key(root, ext))).is_some()
            })
    }

    /// Writes the menu for this program and these "compress" sizes, replacing
    /// whatever was there.
    pub fn register(root: &str, exe: &Path, sizes: &[f64]) -> Result<(), String> {
        unregister(root)?;
        let icon = icon(exe);
        let write = || -> Result<(), String> {
            for ext in EXTENSIONS {
                let key = Key::create(&format!(r"{}\shell\{VERB}", type_key(root, ext)))?;
                key.set(Some("MUIVerb"), "FrameCut")?;
                key.set(Some("Icon"), &icon)?;
                key.set(Some("ExtendedSubCommandsKey"), submenu_for(ext))?;
                // Any number of selected files; the default hides verbs past 15.
                key.set(Some("MultiSelectModel"), "Player")?;
            }
            for (submenu, list) in submenus(sizes) {
                for item in list {
                    let path = format!(r"{root}\{submenu}\shell\{}", item.key);
                    let key = Key::create(&path)?;
                    key.set(Some("MUIVerb"), &item.label)?;
                    key.set(Some("Icon"), &icon)?;
                    key.set(Some("MultiSelectModel"), "Player")?;
                    Key::create(&format!(r"{path}\command"))?.set(None, &command(exe, &item))?;
                }
            }
            Ok(())
        };
        let result = write();
        if result.is_err() {
            // Half a menu is worse than none.
            let _ = unregister(root);
        } else {
            notify_shell(root);
        }
        result
    }

    /// The program the menu currently starts, if the menu is there.
    pub fn registered_exe(root: &str) -> Option<std::path::PathBuf> {
        let first = items(&[]).into_iter().next()?;
        let cmd =
            Key::open(&format!(r"{root}\{SUBMENU}\shell\{}\command", first.key))?.get(None)?;
        super::exe_of(&cmd)
    }

    pub fn state(root: &str, exe: &Path, sizes: &[f64]) -> State {
        let present = EXTENSIONS
            .iter()
            .filter(|ext| Key::open(&format!(r"{}\shell\{VERB}", type_key(root, ext))).is_some())
            .count();
        let menu = Key::open(&format!(r"{root}\{SUBMENU}\shell"));
        if present == 0 && menu.is_none() {
            return State::Absent;
        }
        let icon = icon(exe);
        let types_match = EXTENSIONS.iter().all(|ext| {
            let verb = Key::open(&format!(r"{}\shell\{VERB}", type_key(root, ext)));
            verb.as_ref().and_then(|k| k.get(Some("Icon"))) == Some(icon.clone())
                && verb
                    .as_ref()
                    .and_then(|k| k.get(Some("ExtendedSubCommandsKey")))
                    .as_deref()
                    == Some(submenu_for(ext))
        });
        let submenus_match = submenus(sizes).iter().all(|(submenu, expected)| {
            Key::open(&format!(r"{root}\{submenu}\shell"))
                .is_some_and(|m| m.counts().0 as usize == expected.len())
                && expected.iter().all(|item| {
                    let path = format!(r"{root}\{submenu}\shell\{}", item.key);
                    let label = Key::open(&path).and_then(|k| k.get(Some("MUIVerb")));
                    let item_icon = Key::open(&path).and_then(|k| k.get(Some("Icon")));
                    let cmd = Key::open(&format!(r"{path}\command")).and_then(|k| k.get(None));
                    label.as_deref() == Some(item.label.as_str())
                        && item_icon.as_deref() == Some(icon.as_str())
                        && cmd == Some(command(exe, item))
                })
        });
        let matches =
            present == EXTENSIONS.len() && types_match && !legacy_present(root) && submenus_match;
        if matches {
            State::Current
        } else {
            State::Outdated
        }
    }

    #[cfg(test)]
    pub(super) fn read(path: &str, name: Option<&str>) -> Option<String> {
        Key::open(path)?.get(name)
    }

    #[cfg(test)]
    pub(super) fn exists(path: &str) -> bool {
        Key::open(path).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn items_follow_the_sizes() {
        let items = items(&[10.0, 7.5]);
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Быстро обрезать",
                "Сжать до 10 МБ",
                "Сжать до 7,5 МБ",
                "Открыть в полном окне"
            ]
        );
        assert_eq!(items[2].args, "--compress 7.5");
        let convert = convert_items(&[10.0, 7.5]);
        let labels: Vec<_> = convert.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Быстро обрезать",
                "Сжать до 10 МБ",
                "Сжать до 7,5 МБ",
                "Конвертировать в MP4",
                "Открыть в полном окне"
            ]
        );
        assert_eq!(convert[3].args, "--remux");
        for list in [&items, &convert] {
            let mut keys: Vec<_> = list.iter().map(|i| i.key.clone()).collect();
            let listed = keys.clone();
            keys.sort();
            assert_eq!(keys, listed, "the key order is the menu order");
        }
        assert_eq!(submenu_for("mp4"), SUBMENU);
        for ext in ["mkv", "mov", "webm", "avi"] {
            assert_eq!(submenu_for(ext), SUBMENU_CONVERT);
        }
        let exe = Path::new(r"E:\Программы с пробелом\framecut.exe");
        assert_eq!(
            command(exe, &items[0]),
            r#""E:\Программы с пробелом\framecut.exe" --quick "%1""#
        );
    }

    /// Works in a scratch key under HKCU, never the real menu.
    #[cfg(windows)]
    #[test]
    fn register_update_and_remove_leave_nothing_behind() {
        let root = format!(r"Software\FrameCut-test-{}", std::process::id());
        let exe = Path::new(r"E:\Программы с пробелом\framecut.exe");
        assert_eq!(state(&root, exe, &[10.0, 25.0]), State::Absent);

        register(&root, exe, &[10.0, 25.0, 50.0]).unwrap();
        assert_eq!(state(&root, exe, &[10.0, 25.0, 50.0]), State::Current);
        assert_eq!(registered_exe(&root).as_deref(), Some(exe));
        for ext in EXTENSIONS {
            let verb = format!(r"{root}\SystemFileAssociations\.{ext}\shell\FrameCut");
            assert_eq!(
                imp::read(&verb, Some("ExtendedSubCommandsKey")).as_deref(),
                Some(submenu_for(ext))
            );
            assert_eq!(
                imp::read(&verb, Some("MUIVerb")).as_deref(),
                Some("FrameCut")
            );
            assert_eq!(
                imp::read(&verb, Some("Icon")).as_deref(),
                Some(r#""E:\Программы с пробелом\framecut.exe",0"#)
            );
        }
        let item_icon = imp::read(&format!(r"{root}\{SUBMENU}\shell\1quick"), Some("Icon"));
        assert_eq!(
            item_icon.as_deref(),
            Some(r#""E:\Программы с пробелом\framecut.exe",0"#)
        );
        let cmd = imp::read(&format!(r"{root}\{SUBMENU}\shell\2size3\command"), None).unwrap();
        assert_eq!(
            cmd,
            r#""E:\Программы с пробелом\framecut.exe" --compress 50 "%1""#
        );
        let remux = imp::read(
            &format!(r"{root}\{SUBMENU_CONVERT}\shell\3remux\command"),
            None,
        )
        .unwrap();
        assert_eq!(
            remux,
            r#""E:\Программы с пробелом\framecut.exe" --remux "%1""#
        );
        assert!(
            !imp::exists(&format!(r"{root}\{SUBMENU}\shell\3remux")),
            "an MP4 is not converted"
        );

        // Other sizes or another place of the program: outdated, and rewriting
        // drops the item that is gone.
        assert_eq!(state(&root, exe, &[10.0, 25.0]), State::Outdated);
        assert_eq!(
            state(
                &root,
                Path::new(r"C:\new\framecut.exe"),
                &[10.0, 25.0, 50.0]
            ),
            State::Outdated
        );
        register(&root, exe, &[10.0, 25.0]).unwrap();
        assert_eq!(state(&root, exe, &[10.0, 25.0]), State::Current);
        assert!(!imp::exists(&format!(r"{root}\{SUBMENU}\shell\2size3")));

        // Items of the old name are replaced, not shown next to ours.
        register_foreign(&format!(
            r"{root}\SystemFileAssociations\.mp4\shell\{LEGACY_VERB}"
        ));
        register_foreign(&format!(r"{root}\{LEGACY_SUBMENU}\shell\1quick\command"));
        assert!(legacy_present(&root));
        assert_eq!(state(&root, exe, &[10.0, 25.0]), State::Outdated);
        register(&root, exe, &[10.0, 25.0]).unwrap();
        assert!(!legacy_present(&root));
        assert_eq!(state(&root, exe, &[10.0, 25.0]), State::Current);
        register_foreign(&format!(
            r"{root}\SystemFileAssociations\.mkv\shell\{LEGACY_VERB}"
        ));

        // A key someone else keeps under the same type survives removal.
        let foreign = format!(r"{root}\SystemFileAssociations\.mp4\shell\другая программа");
        register_foreign(&foreign);
        unregister(&root).unwrap();
        assert_eq!(state(&root, exe, &[10.0, 25.0]), State::Absent);
        assert!(imp::exists(&foreign));
        assert!(!imp::exists(&format!(
            r"{root}\SystemFileAssociations\.mkv"
        )));
        assert!(!imp::exists(&format!(r"{root}\{SUBMENU}")));
        assert!(!imp::exists(&format!(r"{root}\{SUBMENU_CONVERT}")));
        assert!(
            !legacy_present(&root),
            "removal takes the old name's items too"
        );

        delete_scratch(&root);
    }

    #[cfg(windows)]
    fn register_foreign(path: &str) {
        let status = std::process::Command::new("reg")
            .args(["add", &format!(r"HKCU\{path}"), "/ve", "/d", "x", "/f"])
            .output()
            .unwrap()
            .status;
        assert!(status.success());
    }

    #[cfg(windows)]
    fn delete_scratch(root: &str) {
        let _ = std::process::Command::new("reg")
            .args(["delete", &format!(r"HKCU\{root}"), "/f"])
            .output();
        assert!(!imp::exists(root));
    }
}
