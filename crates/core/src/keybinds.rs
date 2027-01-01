//! Keyboard shortcuts: what can be bound, the defaults, and how they are kept
//! in the settings file (`[keybinds]`, one line per action, `"Ctrl+Shift+E"`,
//! an empty string for a shortcut the user cleared).
//!
//! Keys are named as egui names them (`Space`, `Left`, `E`, `F5`): the
//! program turns them into egui keys, the core only stores and compares them.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Something a shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Action {
    PlayPause,
    PrevFrame,
    NextFrame,
    JumpBack,
    JumpForward,
    SetStart,
    SetEnd,
    GoToStart,
    GoToEnd,
    Loop,
    Export,
    OpenFile,
    TogglePanels,
    MuteGame,
    MuteMic,
    CompactSave,
    CompactClose,
    OpenSettings,
    /// L: play forward, faster with each press (1×, 2×, 4×).
    PlayForward,
    /// K: pause; held with L or J, a frame step.
    Pause,
    /// J: play backward, faster with each press.
    PlayBackward,
    /// Ctrl+I: «Инфо о файле».
    FileInfo,
    /// Ctrl+←: the video before this one in its folder.
    PrevFile,
    /// Ctrl+→: the video after this one.
    NextFile,
    /// Ctrl+Z: the cut as it was before its last change.
    Undo,
    /// Ctrl+Y: what was undone comes back.
    Redo,
    /// Ctrl+Shift+Z: the same by the other usual keys.
    RedoOther,
}

impl Action {
    /// In the order of the settings list.
    pub const ALL: [Action; 27] = [
        Action::PlayPause,
        Action::PlayForward,
        Action::Pause,
        Action::PlayBackward,
        Action::PrevFrame,
        Action::NextFrame,
        Action::JumpBack,
        Action::JumpForward,
        Action::SetStart,
        Action::SetEnd,
        Action::Undo,
        Action::Redo,
        Action::RedoOther,
        Action::GoToStart,
        Action::GoToEnd,
        Action::Loop,
        Action::Export,
        Action::OpenFile,
        Action::TogglePanels,
        Action::OpenSettings,
        Action::FileInfo,
        Action::PrevFile,
        Action::NextFile,
        Action::MuteGame,
        Action::MuteMic,
        Action::CompactSave,
        Action::CompactClose,
    ];

    /// The name in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Action::PlayPause => "play_pause",
            Action::PrevFrame => "prev_frame",
            Action::NextFrame => "next_frame",
            Action::JumpBack => "jump_back",
            Action::JumpForward => "jump_forward",
            Action::SetStart => "set_start",
            Action::SetEnd => "set_end",
            Action::GoToStart => "go_to_start",
            Action::GoToEnd => "go_to_end",
            Action::Loop => "loop",
            Action::Export => "export",
            Action::OpenFile => "open_file",
            Action::TogglePanels => "toggle_panels",
            Action::MuteGame => "mute_game",
            Action::MuteMic => "mute_mic",
            Action::CompactSave => "compact_save",
            Action::CompactClose => "compact_close",
            Action::OpenSettings => "open_settings",
            Action::PlayForward => "play_forward",
            Action::Pause => "pause",
            Action::PlayBackward => "play_backward",
            Action::FileInfo => "file_info",
            Action::PrevFile => "prev_file",
            Action::NextFile => "next_file",
            Action::Undo => "undo",
            Action::Redo => "redo",
            Action::RedoOther => "redo_other",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// What the user reads, in the interface's language.
    pub fn title(self) -> &'static str {
        crate::i18n::t(self.title_key())
    }

    /// The key of [Self::title] in the language tables.
    pub fn title_key(self) -> &'static str {
        match self {
            Action::PlayPause => "action.play_pause",
            Action::PrevFrame => "action.prev_frame",
            Action::NextFrame => "action.next_frame",
            Action::JumpBack => "action.jump_back",
            Action::JumpForward => "action.jump_forward",
            Action::SetStart => "action.set_start",
            Action::SetEnd => "action.set_end",
            Action::GoToStart => "action.go_to_start",
            Action::GoToEnd => "action.go_to_end",
            Action::Loop => "action.loop",
            Action::Export => "action.export",
            Action::OpenFile => "action.open_file",
            Action::TogglePanels => "action.toggle_panels",
            Action::MuteGame => "action.mute_game",
            Action::MuteMic => "action.mute_mic",
            Action::CompactSave => "action.compact_save",
            Action::CompactClose => "action.compact_close",
            Action::OpenSettings => "action.open_settings",
            Action::PlayForward => "action.play_forward",
            Action::Pause => "action.pause",
            Action::PlayBackward => "action.play_backward",
            Action::FileInfo => "action.file_info",
            Action::PrevFile => "action.prev_file",
            Action::NextFile => "action.next_file",
            Action::Undo => "action.undo",
            Action::Redo => "action.redo",
            Action::RedoOther => "action.redo_other",
        }
    }

    /// Holding the key repeats the action (frame steps, jumps, undo); a
    /// toggle fires once per press.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Action::PrevFrame | Action::NextFrame | Action::JumpBack | Action::JumpForward
        ) || self.is_undo()
    }

    /// Undo and redo of the cut. Only their exact keys count: Ctrl+Shift+Z
    /// cleared or given to nothing must not undo like Ctrl+Z.
    pub fn is_undo(self) -> bool {
        matches!(self, Action::Undo | Action::Redo | Action::RedoOther)
    }

    /// The shortcut the program has out of the box. The first nine and Export,
    /// panels, compact save/close are the keys the program always used.
    pub fn default_bind(self) -> Option<KeyBind> {
        let (key, ctrl, shift) = match self {
            Action::PlayPause => ("Space", false, false),
            Action::PrevFrame => ("Left", false, false),
            Action::NextFrame => ("Right", false, false),
            Action::JumpBack => ("Left", false, true),
            Action::JumpForward => ("Right", false, true),
            Action::SetStart => ("I", false, false),
            Action::SetEnd => ("O", false, false),
            Action::GoToStart => ("Home", false, false),
            Action::GoToEnd => ("End", false, false),
            // L went to playing forward; «Цикл» moved next to it.
            Action::Loop => ("L", false, true),
            Action::Export => ("E", true, false),
            Action::OpenFile => ("O", true, false),
            Action::TogglePanels => ("Tab", false, false),
            Action::MuteGame => ("M", false, false),
            Action::MuteMic => ("M", false, true),
            Action::CompactSave => ("Enter", false, false),
            Action::CompactClose => ("Escape", false, false),
            Action::OpenSettings => ("Comma", true, false),
            Action::PlayForward => ("L", false, false),
            Action::Pause => ("K", false, false),
            Action::PlayBackward => ("J", false, false),
            Action::FileInfo => ("I", true, false),
            Action::PrevFile => ("Left", true, false),
            Action::NextFile => ("Right", true, false),
            Action::Undo => ("Z", true, false),
            Action::Redo => ("Y", true, false),
            Action::RedoOther => ("Z", true, true),
        };
        Some(KeyBind {
            key: key.into(),
            ctrl,
            shift,
            alt: false,
        })
    }
}

/// A key with its modifiers. `ctrl` is Ctrl on Windows and Linux, ⌘ on a Mac.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyBind {
    /// egui's name of the key: `Space`, `Left`, `E`.
    pub key: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl KeyBind {
    /// "Ctrl+Shift+Left": the form kept in the settings file.
    pub fn to_config(&self) -> String {
        let mut s = String::new();
        for (on, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if on {
                s += name;
            }
        }
        s + &self.key
    }

    /// Reads [`Self::to_config`]'s form, in any order of the modifiers; the
    /// key name is checked by the program. A modifier key in a modifier's
    /// place counts as that modifier ("ShiftLeft+E" is Shift+E). `None` for
    /// a shortcut that is only modifiers ("Shift+ShiftLeft", written by
    /// recording before 0.6) or names something unknown.
    pub fn from_config(text: &str) -> Option<Self> {
        let mut bind = KeyBind {
            key: String::new(),
            ctrl: false,
            shift: false,
            alt: false,
        };
        let mut parts: Vec<&str> = text.split('+').map(str::trim).collect();
        // "Ctrl++" would be Ctrl and the plus key.
        if text.ends_with("++") {
            parts.pop();
            parts.pop();
            parts.push("+");
        }
        let key = parts.pop().filter(|k| !k.is_empty())?;
        for m in parts {
            match modifier_of(m) {
                Some(Modifier::Ctrl) => bind.ctrl = true,
                Some(Modifier::Shift) => bind.shift = true,
                Some(Modifier::Alt) => bind.alt = true,
                // The Windows key is not a modifier of the program's shortcuts.
                Some(Modifier::Win) | None => return None,
            }
        }
        if modifier_of(key).is_some() {
            return None;
        }
        bind.key = normalize_key(key);
        Some(bind)
    }

    /// "Ctrl+Shift+←", "Пробел": what the user reads.
    pub fn label(&self) -> String {
        self.parts().join("+")
    }

    /// The keys one by one, for key caps: ["Ctrl", "Shift", "←"].
    pub fn parts(&self) -> Vec<String> {
        let mut parts: Vec<String> = [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, name)| name.to_string())
        .collect();
        parts.push(Self::key_label(&self.key).to_string());
        parts
    }

    fn key_label(key: &str) -> &str {
        match key {
            "Space" => crate::i18n::t("key.space"),
            "Comma" => ",",
            "Period" => ".",
            "Minus" => "-",
            "Plus" | "Equals" => "+",
            "Left" | "ArrowLeft" => "←",
            "Right" | "ArrowRight" => "→",
            "Up" | "ArrowUp" => "↑",
            "Down" | "ArrowDown" => "↓",
            "Escape" => "Esc",
            "Delete" => "Del",
            "PageUp" => "PgUp",
            "PageDown" => "PgDn",
            "Insert" => "Ins",
            other => other,
        }
    }
}

/// A modifier, whichever of its keys (left, right) is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Win,
}

/// The modifier a key name stands for: "Shift", "ShiftLeft", "ControlRight",
/// "Ctrl", "AltLeft", "SuperLeft"… (case aside); `None` for any other key.
pub fn modifier_of(name: &str) -> Option<Modifier> {
    let n = name.trim().to_ascii_lowercase();
    let n = n
        .strip_suffix("left")
        .or_else(|| n.strip_suffix("right"))
        .unwrap_or(&n);
    match n {
        "ctrl" | "control" | "cmd" | "command" => Some(Modifier::Ctrl),
        "shift" => Some(Modifier::Shift),
        "alt" | "option" | "altgr" => Some(Modifier::Alt),
        "win" | "super" | "meta" | "windows" | "os" => Some(Modifier::Win),
        _ => None,
    }
}

/// Whether `name` is a key of a modifier, left or right: pressing it alone
/// never ends the recording of a shortcut.
pub fn is_modifier_key(name: &str) -> bool {
    modifier_of(name).is_some()
}

/// One name for each key, as egui names it: "Left" for "ArrowLeft", "Comma"
/// for ",", letters in capitals.
pub fn normalize_key(key: &str) -> String {
    match key {
        "ArrowLeft" => "Left".into(),
        "ArrowRight" => "Right".into(),
        "ArrowUp" => "Up".into(),
        "ArrowDown" => "Down".into(),
        "Esc" => "Escape".into(),
        "," => "Comma".into(),
        "." => "Period".into(),
        "-" => "Minus".into(),
        ";" => "Semicolon".into(),
        "/" => "Slash".into(),
        k if k.chars().count() == 1 => k.to_uppercase(),
        k => k.to_string(),
    }
}

/// What the field shows while a shortcut is recorded and only modifiers are
/// held: "Shift + …", "Ctrl + Alt + …"; `None` with none held.
pub fn held_label(ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let names: Vec<&str> = [(ctrl, "Ctrl"), (alt, "Alt"), (shift, "Shift")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| n)
        .collect();
    (!names.is_empty()).then(|| format!("{} + …", names.join(" + ")))
}

/// Every action's shortcut; `None` when the user cleared it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keybinds(pub HashMap<Action, Option<KeyBind>>);

impl Default for Keybinds {
    fn default() -> Self {
        Self(
            Action::ALL
                .into_iter()
                .map(|a| (a, a.default_bind()))
                .collect(),
        )
    }
}

impl Keybinds {
    pub fn get(&self, action: Action) -> Option<&KeyBind> {
        self.0.get(&action).and_then(Option::as_ref)
    }

    pub fn set(&mut self, action: Action, bind: Option<KeyBind>) {
        self.0.insert(action, bind);
    }

    /// The action other than `except` that already has this shortcut.
    pub fn holder(&self, bind: &KeyBind, except: Action) -> Option<Action> {
        Action::ALL
            .into_iter()
            .find(|&a| a != except && self.get(a) == Some(bind))
    }

    /// Gives `action` the shortcut and takes it from whoever had it; returns that one.
    pub fn assign(&mut self, action: Action, bind: KeyBind) -> Option<Action> {
        let previous = self.holder(&bind, action);
        if let Some(p) = previous {
            self.set(p, None);
        }
        self.set(action, Some(bind));
        previous
    }

    pub fn reset(&mut self, action: Action) {
        self.set(action, action.default_bind());
    }

    pub fn is_default(&self, action: Action) -> bool {
        self.get(action) == action.default_bind().as_ref()
    }

    /// The action a key press means: the exact shortcut first, else one that
    /// asks for neither Shift nor Alt when those are held (as the program
    /// always did: Shift+I set the start like I), except undo and redo.
    /// Only among `allowed`.
    pub fn find(&self, pressed: &KeyBind, allowed: impl Fn(Action) -> bool) -> Option<Action> {
        let exact = Action::ALL
            .into_iter()
            .find(|&a| allowed(a) && self.get(a) == Some(pressed));
        exact.or_else(|| {
            Action::ALL.into_iter().find(|&a| {
                allowed(a)
                    && !a.is_undo()
                    && self.get(a).is_some_and(|b| {
                        b.key == pressed.key
                            && b.ctrl == pressed.ctrl
                            && (!b.shift || pressed.shift)
                            && (!b.alt || pressed.alt)
                    })
            })
        })
    }
}

impl Serialize for Keybinds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let map: BTreeMap<&str, String> = Action::ALL
            .into_iter()
            .map(|a| {
                (
                    a.id(),
                    self.get(a).map(KeyBind::to_config).unwrap_or_default(),
                )
            })
            .collect();
        map.serialize(serializer)
    }
}

/// Shortcuts that were the default before a version changed them: a file
/// that has the old one and lacks the action that took its key was never
/// changed by hand, so it gets the new default.
const MOVED_DEFAULTS: [(Action, &str, Action); 1] = [(Action::Loop, "L", Action::PlayForward)];

/// Missing actions get their default; unknown names and unreadable values are
/// skipped. An action newer than the file does not take a key the file gave
/// to another: it starts without one (see also [`MOVED_DEFAULTS`]).
impl<'de> Deserialize<'de> for Keybinds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = BTreeMap::<String, String>::deserialize(deserializer)?;
        let mut binds = Keybinds::default();
        let mut listed = Vec::new();
        let mut broken = Vec::new();
        for (id, value) in &map {
            let Some(action) = Action::from_id(id) else {
                continue;
            };
            listed.push(action);
            if value.trim().is_empty() {
                binds.set(action, None);
            } else if let Some(bind) = KeyBind::from_config(value) {
                binds.set(action, Some(bind));
            } else {
                // Unreadable, or only modifiers ("Shift+ShiftLeft", which the
                // recording wrote before 0.6): the default, unless another
                // action of the file holds it (seen below).
                broken.push(action);
            }
        }
        if listed.is_empty() {
            return Ok(binds);
        }
        for (moved, old, by) in MOVED_DEFAULTS {
            if !listed.contains(&by)
                && binds.get(moved).map(KeyBind::to_config).as_deref() == Some(old)
            {
                binds.reset(moved);
            }
        }
        for &action in &broken {
            binds.reset(action);
            if let Some(bind) = action.default_bind()
                && binds.holder(&bind, action).is_some()
            {
                binds.set(action, None);
            }
        }
        for action in Action::ALL.into_iter().filter(|a| !listed.contains(a)) {
            if let Some(bind) = action.default_bind()
                && binds
                    .holder(&bind, action)
                    .is_some_and(|h| listed.contains(&h))
            {
                binds.set(action, None);
            }
        }
        Ok(binds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(text: &str) -> KeyBind {
        KeyBind::from_config(text).unwrap()
    }

    #[test]
    fn defaults_are_the_old_keys_and_distinct() {
        let b = Keybinds::default();
        assert_eq!(b.get(Action::PlayPause), Some(&bind("Space")));
        assert_eq!(b.get(Action::PrevFrame), Some(&bind("Left")));
        assert_eq!(b.get(Action::JumpForward), Some(&bind("Shift+Right")));
        assert_eq!(b.get(Action::SetStart), Some(&bind("I")));
        assert_eq!(b.get(Action::SetEnd), Some(&bind("O")));
        assert_eq!(b.get(Action::Export), Some(&bind("Ctrl+E")));
        assert_eq!(b.get(Action::TogglePanels), Some(&bind("Tab")));
        assert_eq!(b.get(Action::CompactSave), Some(&bind("Enter")));
        assert_eq!(b.get(Action::CompactClose), Some(&bind("Escape")));
        for a in Action::ALL {
            let mine = b.get(a).unwrap();
            assert_eq!(b.holder(mine, a), None, "{a:?} shares {mine:?}");
        }
    }

    #[test]
    fn text_form_round_trips() {
        for text in [
            "Space",
            "Ctrl+E",
            "Ctrl+Alt+Shift+F5",
            "Shift+Left",
            "Ctrl++",
        ] {
            assert_eq!(bind(text).to_config(), text);
        }
        assert_eq!(bind("ctrl+shift+o"), bind("Ctrl+Shift+O"));
        assert_eq!(
            bind("Shift+ArrowLeft"),
            bind("Shift+Left"),
            "egui's other name for the key"
        );
        assert!(KeyBind::from_config("Hyper+E").is_none());
        assert!(KeyBind::from_config("Ctrl+").is_none());
        assert_eq!(bind("Shift+Left").label(), "Shift+←");
        assert_eq!(bind("Space").label(), "Пробел");
    }

    #[test]
    fn a_taken_shortcut_moves_and_resets_come_back() {
        let mut b = Keybinds::default();
        assert_eq!(
            b.holder(&bind("I"), Action::PlayPause),
            Some(Action::SetStart)
        );
        assert_eq!(
            b.assign(Action::PlayPause, bind("I")),
            Some(Action::SetStart)
        );
        assert_eq!(b.get(Action::SetStart), None);
        assert_eq!(b.get(Action::PlayPause), Some(&bind("I")));
        assert!(!b.is_default(Action::PlayPause));
        b.reset(Action::PlayPause);
        b.reset(Action::SetStart);
        assert_eq!(b, Keybinds::default());
    }

    #[test]
    fn presses_find_their_action() {
        let b = Keybinds::default();
        let all = |_| true;
        assert_eq!(b.find(&bind("Shift+Left"), all), Some(Action::JumpBack));
        assert_eq!(b.find(&bind("Left"), all), Some(Action::PrevFrame));
        // Held Shift or Alt with a plain shortcut still counts, as before.
        assert_eq!(b.find(&bind("Shift+I"), all), Some(Action::SetStart));
        assert_eq!(b.find(&bind("Alt+Space"), all), Some(Action::PlayPause));
        // Ctrl must match.
        assert_eq!(b.find(&bind("Ctrl+M"), all), None);
        assert_eq!(b.find(&bind("E"), all), None);
        // The exact one wins over the lenient one.
        assert_eq!(b.find(&bind("Shift+M"), all), Some(Action::MuteMic));
        // Not allowed here: nothing.
        assert_eq!(b.find(&bind("Tab"), |a| a != Action::TogglePanels), None);
    }

    #[test]
    fn settings_file_form() {
        #[derive(Serialize, Deserialize)]
        struct File {
            keybinds: Keybinds,
        }
        let mut b = Keybinds::default();
        b.set(Action::Loop, None);
        b.assign(Action::PlayPause, bind("Ctrl+Shift+P"));
        let text = toml::to_string(&File {
            keybinds: b.clone(),
        })
        .unwrap();
        assert!(text.contains("[keybinds]"), "{text}");
        assert!(text.contains("loop = \"\""), "{text}");
        assert!(text.contains("play_pause = \"Ctrl+Shift+P\""), "{text}");
        let back: File = toml::from_str(&text).unwrap();
        assert_eq!(back.keybinds, b);
        // An older file: missing names get their default, unknown ones are skipped.
        let partial: File =
            toml::from_str("[keybinds]\nexport = \"Ctrl+S\"\nfly = \"F\"\nloop = \"Hyper+L\"\n")
                .unwrap();
        assert_eq!(partial.keybinds.get(Action::Export), Some(&bind("Ctrl+S")));
        assert_eq!(partial.keybinds.get(Action::Loop), Some(&bind("Shift+L")));
        assert_eq!(
            partial.keybinds.get(Action::PlayPause),
            Some(&bind("Space"))
        );
    }

    #[test]
    fn j_k_l_and_the_info_window_have_keys() {
        let b = Keybinds::default();
        assert_eq!(b.get(Action::PlayForward), Some(&bind("L")));
        assert_eq!(b.get(Action::Pause), Some(&bind("K")));
        assert_eq!(b.get(Action::PlayBackward), Some(&bind("J")));
        assert_eq!(b.get(Action::FileInfo), Some(&bind("Ctrl+I")));
        assert_eq!(b.get(Action::Loop), Some(&bind("Shift+L")));
        let all = |_| true;
        assert_eq!(b.find(&bind("L"), all), Some(Action::PlayForward));
        assert_eq!(b.find(&bind("Shift+L"), all), Some(Action::Loop));
        assert_eq!(b.find(&bind("Ctrl+I"), all), Some(Action::FileInfo));
        assert_eq!(b.find(&bind("I"), all), Some(Action::SetStart));
    }

    #[test]
    fn older_files_keep_working_with_the_new_keys() {
        #[derive(Deserialize)]
        struct File {
            keybinds: Keybinds,
        }
        // As 0.5 wrote it: every action of its own, «Цикл» on L.
        let old = Action::ALL
            .into_iter()
            .filter(|a| {
                !matches!(
                    a,
                    Action::PlayForward | Action::Pause | Action::PlayBackward | Action::FileInfo
                )
            })
            .map(|a| {
                let value = if a == Action::Loop {
                    "L".to_string()
                } else {
                    a.default_bind().unwrap().to_config()
                };
                format!("{} = \"{value}\"\n", a.id())
            })
            .collect::<String>();
        let file: File = toml::from_str(&format!("[keybinds]\n{old}")).unwrap();
        assert_eq!(
            file.keybinds,
            Keybinds::default(),
            "the old default moved with the program"
        );
        // A key the user gave to another action stays theirs; the new
        // action whose default it is starts without one.
        let mine: File = toml::from_str("[keybinds]\nexport = \"K\"\nloop = \"Ctrl+L\"\n").unwrap();
        assert_eq!(mine.keybinds.get(Action::Export), Some(&bind("K")));
        assert_eq!(
            mine.keybinds.get(Action::Pause),
            None,
            "K was taken in the file"
        );
        assert_eq!(mine.keybinds.get(Action::Loop), Some(&bind("Ctrl+L")));
        assert_eq!(mine.keybinds.get(Action::PlayForward), Some(&bind("L")));
        // A file that already knows the new actions is read as it is.
        let new: File = toml::from_str("[keybinds]\nloop = \"L\"\nplay_forward = \"\"\n").unwrap();
        assert_eq!(new.keybinds.get(Action::Loop), Some(&bind("L")));
        assert_eq!(new.keybinds.get(Action::PlayForward), None);
    }

    #[test]
    fn undo_and_redo_have_keys_nobody_had() {
        let b = Keybinds::default();
        assert_eq!(b.get(Action::Undo), Some(&bind("Ctrl+Z")));
        assert_eq!(b.get(Action::Redo), Some(&bind("Ctrl+Y")));
        assert_eq!(b.get(Action::RedoOther), Some(&bind("Ctrl+Shift+Z")));
        // Cleared, Ctrl+Shift+Z does not undo in its place.
        let mut cleared = b.clone();
        cleared.set(Action::RedoOther, None);
        assert_eq!(cleared.find(&bind("Ctrl+Shift+Z"), |_| true), None);
        // A file from before them: their keys, except one given to another.
        #[derive(Deserialize)]
        struct File {
            keybinds: Keybinds,
        }
        let old: File = toml::from_str("[keybinds]\nexport = \"Ctrl+E\"\n").unwrap();
        assert_eq!(old.keybinds, b);
        let mine: File = toml::from_str("[keybinds]\nexport = \"Ctrl+Z\"\n").unwrap();
        assert_eq!(mine.keybinds.get(Action::Export), Some(&bind("Ctrl+Z")));
        assert_eq!(mine.keybinds.get(Action::Undo), None);
        assert_eq!(mine.keybinds.get(Action::Redo), Some(&bind("Ctrl+Y")));
    }

    #[test]
    fn modifiers_are_written_ctrl_alt_shift_and_left_or_right_are_one() {
        assert_eq!(bind("Shift+Alt+Ctrl+F5").to_config(), "Ctrl+Alt+Shift+F5");
        assert_eq!(bind("Alt+Shift+E").label(), "Alt+Shift+E");
        assert_eq!(bind("ShiftLeft+E"), bind("Shift+E"));
        assert_eq!(bind("ControlRight+AltLeft+X"), bind("Ctrl+Alt+X"));
        assert_eq!(bind("Ctrl+,"), bind("Ctrl+Comma"));
        assert!(is_modifier_key("ShiftLeft"));
        assert!(is_modifier_key("ControlRight"));
        assert!(is_modifier_key("AltRight"));
        assert!(is_modifier_key("SuperLeft"));
        assert!(!is_modifier_key("S"));
        assert!(!is_modifier_key("Space"));
        assert_eq!(held_label(false, false, true).as_deref(), Some("Shift + …"));
        assert_eq!(
            held_label(true, true, true).as_deref(),
            Some("Ctrl + Alt + Shift + …")
        );
        assert_eq!(held_label(false, false, false), None);
    }

    #[test]
    fn shortcuts_of_only_modifiers_are_refused_and_mended_on_load() {
        for broken in [
            "Shift+ShiftLeft",
            "ShiftRight",
            "Ctrl+ControlLeft",
            "Alt+AltLeft",
        ] {
            assert_eq!(KeyBind::from_config(broken), None, "{broken}");
        }
        #[derive(Deserialize)]
        struct File {
            keybinds: Keybinds,
        }
        // As the recording wrote it before: the modifier as the key.
        let file: File = toml::from_str(
            "[keybinds]\nset_start = \"Shift+ShiftLeft\"\nexport = \"Ctrl+ControlLeft\"\nloop = \"Ctrl+ShiftLeft+L\"\n",
        )
        .unwrap();
        assert_eq!(file.keybinds.get(Action::SetStart), Some(&bind("I")));
        assert_eq!(file.keybinds.get(Action::Export), Some(&bind("Ctrl+E")));
        // A modifier key among the modifiers is that modifier.
        assert_eq!(file.keybinds.get(Action::Loop), Some(&bind("Ctrl+Shift+L")));
        // The default of a broken one held by another action of the file: none.
        let taken: File =
            toml::from_str("[keybinds]\nset_start = \"Shift+ShiftLeft\"\nexport = \"I\"\n")
                .unwrap();
        assert_eq!(taken.keybinds.get(Action::Export), Some(&bind("I")));
        assert_eq!(taken.keybinds.get(Action::SetStart), None);
    }
}
