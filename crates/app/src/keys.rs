//! Keyboard shortcuts in the window: every key press that is a shortcut goes
//! through [`take`]; recording a new one goes through [`record`].

use eframe::egui::{self, Event, Key, Modifiers};
use framecut_core::keybinds::{self, Action, KeyBind, Keybinds};

/// A press as a shortcut. Ctrl and ⌘ count the same. The modifiers come from
/// the event's state, never from the key: the key is the one pressed.
pub fn bind(key: Key, m: Modifiers) -> KeyBind {
    KeyBind {
        key: keybinds::normalize_key(key.name()),
        ctrl: m.ctrl || m.command,
        shift: m.shift,
        alt: m.alt,
    }
}

/// A shortcut pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Press {
    pub action: Action,
    /// With «Пауза» (K) held: L and J step a frame instead, repeating.
    pub with_pause: bool,
}

/// Takes this frame's presses of shortcuts out of the input, so no widget
/// sees them, and returns them in order. Only `allowed` actions are taken;
/// other presses stay for the widgets. A held key repeats only frame steps
/// and jumps, and L or J while K is held (a frame step each).
pub fn take(ctx: &egui::Context, binds: &Keybinds, allowed: impl Fn(Action) -> bool) -> Vec<Press> {
    ctx.input_mut(|i| {
        let pause_key = binds
            .get(Action::Pause)
            .and_then(|b| Key::from_name(&b.key));
        let with_pause = pause_key.is_some_and(|k| i.key_down(k));
        let mut actions = Vec::new();
        i.events.retain(|e| {
            let Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = e
            else {
                return true;
            };
            match binds.find(&bind(*key, *modifiers), &allowed) {
                Some(action) => {
                    let shuttle = matches!(action, Action::PlayForward | Action::PlayBackward);
                    let stepping = shuttle && with_pause;
                    if !*repeat || action.repeats() || stepping {
                        actions.push(Press {
                            action,
                            with_pause: stepping,
                        });
                    }
                    false
                }
                None => true,
            }
        });
        actions
    })
}

/// ← or → alone: what a segmented switch with the keyboard uses.
pub fn is_plain_arrow(b: &KeyBind) -> bool {
    !b.ctrl
        && !b.shift
        && !b.alt
        && (b.key == Key::ArrowLeft.name() || b.key == Key::ArrowRight.name())
}

/// What the next key press did while a shortcut was being recorded.
#[derive(Debug, PartialEq)]
pub enum Recorded {
    /// Esc.
    Cancel,
    /// Backspace or Delete.
    Clear,
    Bind(KeyBind),
}

/// What a key press means while a shortcut is being recorded: Esc cancels,
/// Backspace or Delete alone clears, a modifier key alone (Shift, Ctrl, Alt,
/// Win, left or right) only shows what is held, any other key is the shortcut
/// with the modifiers held at that moment.
pub fn recorded(key: Key, modifiers: Modifiers) -> Option<Recorded> {
    let plain = !(modifiers.ctrl || modifiers.command || modifiers.shift || modifiers.alt);
    match key {
        k if keybinds::is_modifier_key(k.name()) => None,
        Key::Escape => Some(Recorded::Cancel),
        Key::Backspace | Key::Delete if plain => Some(Recorded::Clear),
        k => Some(Recorded::Bind(bind(k, modifiers))),
    }
}

/// While recording, every key press and typed character is taken from the
/// input: nothing else reacts. Returns the first press that ends the
/// recording, if there was one (see [`recorded`]).
pub fn record(ctx: &egui::Context) -> Option<Recorded> {
    ctx.input_mut(|i| {
        let mut got = None;
        i.events.retain(|e| match e {
            Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } => {
                if *pressed && got.is_none() {
                    got = recorded(*key, *modifiers);
                }
                false
            }
            Event::Text(_) | Event::Copy | Event::Cut | Event::Paste(_) => false,
            _ => true,
        });
        got
    })
}

/// "Shift + …" while only modifiers are held during a recording.
pub fn held(ctx: &egui::Context) -> Option<String> {
    let m = ctx.input(|i| i.modifiers);
    keybinds::held_label(m.ctrl || m.command, m.alt, m.shift)
}

/// "Играть или пауза (Пробел)": a hover text with the action's shortcut.
pub fn hint(text: &str, binds: &Keybinds, action: Action) -> String {
    match binds.get(action) {
        Some(b) => format!("{text} ({})", b.label()),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_key_names_are_egui_keys() {
        let binds = Keybinds::default();
        for a in Action::ALL {
            let b = binds.get(a).unwrap();
            let key =
                Key::from_name(&b.key).unwrap_or_else(|| panic!("{a:?}: no egui key {}", b.key));
            assert_eq!(key.name(), b.key);
        }
    }

    /// A key whose letter egui does not know comes by its place on the
    /// keyboard: so Ctrl+Я and Ctrl+Н are Ctrl+Z and Ctrl+Y. None of the
    /// letters of the Russian and the Ukrainian layout is taken for another.
    #[test]
    fn cyrillic_letters_leave_the_keys_to_their_places() {
        let letters = "абвгґдеёєжзиіїйклмнопрстуфхцчшщъыьэюя";
        for c in letters.chars() {
            let up: String = c.to_uppercase().collect();
            assert_eq!(Key::from_name(&c.to_string()), None, "{c}");
            assert_eq!(Key::from_name(&up), None, "{up}");
        }
    }

    #[test]
    fn undo_and_redo_come_by_their_exact_keys_and_repeat() {
        let both = Modifiers {
            shift: true,
            ..Modifiers::COMMAND
        };
        let alt = Modifiers {
            alt: true,
            ..Modifiers::COMMAND
        };
        let (actions, left) = run(
            vec![
                press(Key::Z, Modifiers::COMMAND, false),
                press(Key::Z, Modifiers::COMMAND, true),
                press(Key::Y, Modifiers::COMMAND, false),
                press(Key::Z, both, false),
                // AltGr+Z types a letter on some layouts.
                press(Key::Z, alt, false),
                press(Key::Y, both, false),
                press(Key::Z, Modifiers::NONE, false),
            ],
            |_| true,
        );
        assert_eq!(
            actions,
            [Action::Undo, Action::Undo, Action::Redo, Action::RedoOther]
        );
        assert_eq!(left, 3);
    }

    fn press(key: Key, modifiers: Modifiers, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat,
            modifiers,
        }
    }

    fn run(events: Vec<Event>, allowed: impl Fn(Action) -> bool) -> (Vec<Action>, usize) {
        let (presses, left) = run_held(events, &[], allowed);
        (presses.into_iter().map(|p| p.action).collect(), left)
    }

    /// `held`: keys down since an earlier frame.
    fn run_held(
        events: Vec<Event>,
        held: &[Key],
        allowed: impl Fn(Action) -> bool,
    ) -> (Vec<Press>, usize) {
        let ctx = egui::Context::default();
        // A first frame in which the held keys go down.
        let down = held
            .iter()
            .map(|&k| Event::Key {
                key: k,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .collect();
        let mut out = ctx.run_ui(
            egui::RawInput {
                events: down,
                ..Default::default()
            },
            |_| {},
        );
        out.textures_delta.clear();
        let mut taken = (Vec::new(), 0);
        let mut out = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                taken.0 = take(ui.ctx(), &Keybinds::default(), &allowed);
                taken.1 = ui.ctx().input(|i| i.events.len());
            },
        );
        out.textures_delta.clear();
        taken
    }

    #[test]
    fn l_or_j_with_k_held_steps_and_repeats() {
        let (presses, _) = run_held(
            vec![
                press(Key::L, Modifiers::NONE, false),
                press(Key::L, Modifiers::NONE, true),
                press(Key::J, Modifiers::NONE, true),
            ],
            &[Key::K],
            |_| true,
        );
        assert_eq!(
            presses,
            [
                Press {
                    action: Action::PlayForward,
                    with_pause: true
                },
                Press {
                    action: Action::PlayForward,
                    with_pause: true
                },
                Press {
                    action: Action::PlayBackward,
                    with_pause: true
                },
            ]
        );
        // Without K a held L does not speed up again by itself.
        let (presses, _) = run_held(
            vec![
                press(Key::L, Modifiers::NONE, false),
                press(Key::L, Modifiers::NONE, true),
            ],
            &[],
            |_| true,
        );
        assert_eq!(
            presses,
            [Press {
                action: Action::PlayForward,
                with_pause: false
            }]
        );
    }

    #[test]
    fn presses_become_actions_and_are_taken() {
        let (actions, left) = run(
            vec![
                press(Key::Space, Modifiers::NONE, false),
                press(Key::ArrowLeft, Modifiers::SHIFT, false),
                press(Key::ArrowLeft, Modifiers::NONE, true),
                press(Key::Space, Modifiers::NONE, true),
                press(Key::E, Modifiers::COMMAND, false),
                press(Key::Q, Modifiers::NONE, false),
            ],
            |_| true,
        );
        assert_eq!(
            actions,
            [
                Action::PlayPause,
                Action::JumpBack,
                Action::PrevFrame,
                Action::Export
            ],
            "a held Space does not toggle again"
        );
        assert_eq!(left, 1, "Q is not a shortcut and stays");
        let (actions, left) = run(vec![press(Key::Tab, Modifiers::NONE, false)], |a| {
            a != Action::TogglePanels
        });
        assert!(actions.is_empty());
        assert_eq!(left, 1);
    }

    #[test]
    fn arrows_alone_are_for_a_focused_switch() {
        let binds = Keybinds::default();
        assert!(is_plain_arrow(binds.get(Action::PrevFrame).unwrap()));
        assert!(is_plain_arrow(binds.get(Action::NextFrame).unwrap()));
        assert!(
            !is_plain_arrow(binds.get(Action::JumpBack).unwrap()),
            "Shift+← stays a shortcut"
        );
        assert!(!is_plain_arrow(binds.get(Action::PlayPause).unwrap()));
    }

    #[test]
    fn hints_name_the_shortcut() {
        let mut binds = Keybinds::default();
        assert_eq!(hint("Экспорт", &binds, Action::Export), "Экспорт (Ctrl+E)");
        binds.set(Action::Export, None);
        assert_eq!(hint("Экспорт", &binds, Action::Export), "Экспорт");
    }

    #[test]
    fn a_modifier_alone_does_not_end_the_recording() {
        for key in [
            Key::ShiftLeft,
            Key::ShiftRight,
            Key::ControlLeft,
            Key::ControlRight,
            Key::AltLeft,
            Key::AltRight,
            Key::SuperLeft,
            Key::SuperRight,
        ] {
            assert_eq!(recorded(key, Modifiers::SHIFT), None, "{key:?}");
        }
        // The key pressed with Shift held: Shift from the state, not the key.
        assert_eq!(
            recorded(Key::S, Modifiers::SHIFT),
            Some(Recorded::Bind(KeyBind::from_config("Shift+S").unwrap()))
        );
        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        let Some(Recorded::Bind(b)) = recorded(Key::F5, ctrl_alt) else {
            panic!("no shortcut");
        };
        assert_eq!(b.to_config(), "Ctrl+Alt+F5");
        assert_eq!(
            recorded(Key::Escape, Modifiers::NONE),
            Some(Recorded::Cancel)
        );
        assert_eq!(
            recorded(Key::Delete, Modifiers::NONE),
            Some(Recorded::Clear)
        );
        assert_eq!(
            recorded(Key::Backspace, Modifiers::NONE),
            Some(Recorded::Clear)
        );
    }
}
