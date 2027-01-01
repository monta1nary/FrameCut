//! Undo and redo of the cut: what it was before each change, for each file.

use std::collections::VecDeque;

/// The start and the end of the cut, seconds.
pub(super) type Cut = (f64, f64);

/// Steps kept for a file, the oldest going first.
const STEPS: usize = 200;
/// A cut this near the one before is the same: dragged there and back.
const SAME: f64 = 1e-6;

fn same(a: Cut, b: Cut) -> bool {
    (a.0 - b.0).abs() < SAME && (a.1 - b.1).abs() < SAME
}

/// The changes of one file's cut. It is told what the cut is now
/// ([`Self::note`]) and finds the steps itself, so that whatever changes the
/// cut can be undone.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct History {
    past: VecDeque<Cut>,
    now: Cut,
    /// What was undone, the next to come back last.
    undone: Vec<Cut>,
}

impl History {
    pub(super) fn new(cut: Cut) -> Self {
        Self {
            past: VecDeque::new(),
            now: cut,
            undone: Vec::new(),
        }
    }

    /// The cut is `cut` now: another one than before is a step, and what was
    /// undone cannot come back any more.
    pub(super) fn note(&mut self, cut: Cut) {
        if same(cut, self.now) {
            return;
        }
        if self.past.len() == STEPS {
            self.past.pop_front();
        }
        self.past.push_back(self.now);
        self.now = cut;
        self.undone.clear();
    }

    /// The cut before the last change, if there was one.
    pub(super) fn undo(&mut self) -> Option<Cut> {
        let cut = self.past.pop_back()?;
        self.undone.push(std::mem::replace(&mut self.now, cut));
        Some(cut)
    }

    /// The cut the last [`Self::undo`] took away.
    pub(super) fn redo(&mut self) -> Option<Cut> {
        let cut = self.undone.pop()?;
        self.past.push_back(std::mem::replace(&mut self.now, cut));
        Some(cut)
    }

    /// Whether every cut kept passes `ok`.
    pub(super) fn all(&self, ok: impl Fn(Cut) -> bool) -> bool {
        let steps = self.past.iter().chain(&self.undone);
        steps.chain([&self.now]).all(|&cut| ok(cut))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_go_back_and_forth() {
        let mut h = History::new((0.0, 60.0));
        assert_eq!((h.undo(), h.redo()), (None, None));
        h.note((10.0, 60.0));
        h.note((10.0, 60.0));
        h.note((10.0, 20.0));
        assert_eq!(h.undo(), Some((10.0, 60.0)));
        assert_eq!(h.undo(), Some((0.0, 60.0)));
        assert_eq!(h.undo(), None);
        assert_eq!(h.redo(), Some((10.0, 60.0)));
        assert_eq!(h.redo(), Some((10.0, 20.0)));
        assert_eq!(h.redo(), None);
    }

    #[test]
    fn a_new_change_drops_what_was_undone() {
        let mut h = History::new((0.0, 60.0));
        h.note((10.0, 60.0));
        h.note((20.0, 60.0));
        h.undo();
        // Told of the same cut again, nothing is lost.
        h.note((10.0, 60.0));
        assert_eq!(h.redo(), Some((20.0, 60.0)));
        h.undo();
        h.note((30.0, 60.0));
        assert_eq!(h.redo(), None);
        assert_eq!(h.undo(), Some((10.0, 60.0)));
        assert_eq!(h.undo(), Some((0.0, 60.0)));
    }

    #[test]
    fn many_steps_are_kept_but_not_without_end() {
        const { assert!(STEPS >= 50) };
        let mut h = History::new((0.0, 1000.0));
        for k in 1..=STEPS + 10 {
            h.note((k as f64, 1000.0));
        }
        let back = std::iter::from_fn(|| h.undo()).collect::<Vec<_>>();
        assert_eq!(back.len(), STEPS);
        assert_eq!(back.last(), Some(&(10.0, 1000.0)));
        assert_eq!(std::iter::from_fn(|| h.redo()).count(), STEPS);
    }

    #[test]
    fn there_and_back_is_no_step() {
        let mut h = History::new((0.0, 60.0));
        h.note((1e-9, 60.0 - 1e-9));
        assert_eq!(h.undo(), None);
    }
}

/// The keys in the window drawn without a screen.
#[cfg(test)]
mod keys_tests {
    use eframe::egui::{self, Event, Key, Modifiers, Pos2, pos2, vec2};
    use framecut_core::config::{Config, ExportMode};
    use framecut_core::keybinds::{Action, KeyBind};

    use super::super::uitest::Screen;
    use super::Cut;
    use crate::theme;

    const CTRL_SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::COMMAND
    };

    fn screen() -> Screen {
        let config = Config {
            mode: ExportMode::Precise,
            smooth_timeline: false,
            ..Config::default()
        };
        let mut s = Screen::new(vec2(1600.0, 900.0), config);
        s.open_video();
        s
    }

    fn sel(s: &Screen) -> Cut {
        s.app.doc.as_ref().unwrap().sel
    }

    fn cursor(s: &Screen) -> f64 {
        s.app.doc.as_ref().unwrap().cursor
    }

    /// The part of the file the timeline shows: from and to.
    fn view(s: &Screen) -> (f64, f64) {
        let [start, span] = s.app.doc.as_ref().unwrap().timeline.views()[1];
        (start, start + span)
    }

    /// A key with modifiers, as the keyboard sends it.
    fn chord(s: &mut Screen, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            s.pass(vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
    }

    fn undo(s: &mut Screen) {
        chord(s, Key::Z, Modifiers::COMMAND);
    }

    fn redo(s: &mut Screen) {
        chord(s, Key::Y, Modifiers::COMMAND);
    }

    /// The playhead there, then the key of an end.
    fn set(s: &mut Screen, key: Key, t: f64) {
        s.app.doc.as_mut().unwrap().cursor = t;
        s.key(key);
    }

    /// The frame around the cut.
    fn frame(s: &Screen) -> egui::Rect {
        let line = |line: &egui::Stroke| line.width == 2.0 && line.color == theme::ACC_DEFAULT;
        let mut all = s.outlines.iter().filter(|(_, l, _)| line(l));
        let found = all.next().expect("the cut's frame").0;
        assert!(all.next().is_none());
        found
    }

    /// The left button held at `at` and moved `dx` in many small steps.
    fn drag(s: &mut Screen, at: Pos2, dx: f32) {
        s.point(at, true);
        for k in 1..=20 {
            let to = at + vec2(dx * k as f32 / 20.0, 0.0);
            s.frame_after(1.0 / 60.0, vec![Event::PointerMoved(to)]);
        }
    }

    fn let_go(s: &mut Screen, at: Pos2) {
        s.pass(vec![Screen::button(at, false)]);
        s.pass(vec![Event::PointerGone]);
    }

    #[test]
    fn a_drag_is_one_step_however_long() {
        let mut s = screen();
        let whole = sel(&s);
        let all = frame(&s);
        let grip = pos2(all.right() - 6.0, all.center().y);
        drag(&mut s, grip, -300.0);
        let_go(&mut s, grip - vec2(300.0, 0.0));
        let shorter = sel(&s);
        assert!(shorter.1 < 50.0);
        // The start, then the whole cut by its strip.
        let all = frame(&s);
        let grip = pos2(all.left() + 6.0, all.center().y);
        drag(&mut s, grip, 200.0);
        let_go(&mut s, grip + vec2(200.0, 0.0));
        let both = sel(&s);
        assert!(both.0 > 5.0 && both.1 == shorter.1);
        let strip = s.fills.iter().find(|(r, c)| {
            *c == theme::ACC_DEFAULT && (r.height() - 8.0).abs() < 0.01 && r.bottom() < all.top()
        });
        let grip = strip.expect("the strip").0.center();
        drag(&mut s, grip, 100.0);
        let_go(&mut s, grip + vec2(100.0, 0.0));
        let moved = sel(&s);
        assert!(moved.0 > both.0 && moved.1 > both.1);
        // A press without a move is no step.
        let all = frame(&s);
        s.click(pos2(all.left() + 6.0, all.center().y));
        assert_eq!(sel(&s), moved);
        for before in [both, shorter, whole, whole] {
            undo(&mut s);
            assert_eq!(sel(&s), before);
        }
        for after in [shorter, both, moved, moved] {
            redo(&mut s);
            assert_eq!(sel(&s), after);
        }
    }

    #[test]
    fn the_keys_of_the_ends_are_undone_and_nothing_else_is() {
        let mut s = screen();
        set(&mut s, Key::I, 10.0);
        set(&mut s, Key::O, 30.0);
        assert_eq!(sel(&s), (10.0, 30.0));
        s.app.doc.as_mut().unwrap().cursor = 44.0;
        s.app.config.size_limit_mb = 77.0;
        s.app.config.loop_playback = true;
        s.app.doc.as_mut().unwrap().tracks[0].enabled = false;
        s.draw();
        undo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0));
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 60.0));
        let doc = s.app.doc.as_ref().unwrap();
        assert!(!doc.tracks[0].enabled);
        assert_eq!((doc.cursor, doc.override_time), (44.0, None));
        assert_eq!(s.app.config.size_limit_mb, 77.0);
        assert!(s.app.config.loop_playback);
        // Both ways back.
        redo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0));
        chord(&mut s, Key::Z, CTRL_SHIFT);
        assert_eq!(sel(&s), (10.0, 30.0));
        // A new change: what was undone is gone.
        undo(&mut s);
        set(&mut s, Key::O, 50.0);
        redo(&mut s);
        chord(&mut s, Key::Z, CTRL_SHIFT);
        assert_eq!(sel(&s), (10.0, 50.0));
        undo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0));
    }

    #[test]
    fn two_ends_set_in_one_frame_are_two_steps() {
        let mut s = screen();
        s.app.doc.as_mut().unwrap().cursor = 20.0;
        let press = |key, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        // The start; the end at the same place takes the start to 0.
        s.pass(vec![
            press(Key::I, Modifiers::NONE),
            press(Key::O, Modifiers::NONE),
            press(Key::Z, Modifiers::COMMAND),
        ]);
        assert_eq!(sel(&s), (20.0, 60.0));
    }

    #[test]
    fn nothing_is_undone_while_something_is_dragged() {
        let mut s = screen();
        set(&mut s, Key::I, 10.0);
        let all = frame(&s);
        // An end of the cut.
        let grip = pos2(all.right() - 6.0, all.center().y);
        drag(&mut s, grip, -200.0);
        let held = sel(&s);
        undo(&mut s);
        redo(&mut s);
        assert_eq!(sel(&s), held);
        let_go(&mut s, grip - vec2(200.0, 0.0));
        // The playhead.
        let ruler = pos2(all.center().x, all.center().y);
        drag(&mut s, ruler, 50.0);
        undo(&mut s);
        assert_eq!(sel(&s), held);
        let_go(&mut s, ruler + vec2(50.0, 0.0));
        undo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0));
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 60.0));
    }

    #[test]
    fn nothing_is_undone_behind_a_window() {
        let mut s = screen();
        set(&mut s, Key::I, 10.0);
        let tried = |s: &mut Screen, what: &str| {
            s.draw();
            undo(s);
            assert_eq!(sel(s), (10.0, 60.0), "{what}");
        };
        s.app.settings_open = true;
        tried(&mut s, "the settings");
        s.app.settings_open = false;
        s.app.info_open = true;
        tried(&mut s, "the file info");
        s.app.info_open = false;
        s.app.updater.notes = Some(super::super::updater::Notes {
            version: "99.0.0".into(),
            notes: "- Новое".into(),
            at_start: false,
        });
        tried(&mut s, "what is new");
        assert!(s.app.updater.notes_up);
        s.app.updater.notes = None;
        s.app.ask_rename("no such folder/other.mp4".into());
        assert!(s.app.rename_ask.is_some());
        tried(&mut s, "the new name");
        s.app.rename_ask = None;
        let popup = egui::Id::unique("a menu");
        egui::Popup::open_id(&s.context(), popup);
        undo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0), "a menu");
        egui::Popup::close_all(&s.context());
        s.draw();
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 60.0));
    }

    #[test]
    fn in_a_text_field_the_text_is_undone() {
        let mut s = screen();
        // High enough for the whole export panel.
        s.resize(vec2(1600.0, 1400.0));
        set(&mut s, Key::I, 10.0);
        s.draw();
        let id = egui::Id::unique("export-name-field");
        let name = s.context().read_response(id).expect("the file name");
        s.click(name.rect.center());
        assert!(s.context().text_edit_focused());
        let before = s.app.name_edit.clone();
        s.pass(vec![Event::Text("xyz".into())]);
        // The field takes a step once the text has rested a second.
        for _ in 0..15 {
            s.pass(Vec::new());
        }
        assert_ne!(s.app.name_edit, before);
        undo(&mut s);
        assert_eq!(s.app.name_edit, before);
        assert_eq!(sel(&s), (10.0, 60.0));
        redo(&mut s);
        assert!(s.app.name_edit.contains("xyz"));
        assert_eq!(sel(&s), (10.0, 60.0));
        // Out of the field, the same keys are the cut's.
        s.key(Key::Escape);
        s.draw();
        assert!(!s.context().egui_wants_keyboard_input());
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 60.0));
    }

    #[test]
    fn every_file_has_its_own_steps() {
        let mut s = screen();
        set(&mut s, Key::I, 10.0);
        set(&mut s, Key::O, 30.0);
        undo(&mut s);
        s.open_video_at("no such folder/other.mp4", 40);
        assert_eq!(sel(&s), (0.0, 40.0));
        undo(&mut s);
        redo(&mut s);
        assert_eq!(sel(&s), (0.0, 40.0), "nothing was changed in this one");
        set(&mut s, Key::I, 5.0);
        // Left in the middle of a drag: a step as well.
        let all = frame(&s);
        let grip = pos2(all.right() - 6.0, all.center().y);
        drag(&mut s, grip, -200.0);
        let dragged = sel(&s);
        assert!(dragged.1 < 40.0);
        s.open_video_at("no such folder/clip.mp4", 60);
        let_go(&mut s, grip - vec2(200.0, 0.0));
        assert_eq!(sel(&s), (10.0, 60.0));
        redo(&mut s);
        assert_eq!(sel(&s), (10.0, 30.0));
        undo(&mut s);
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 60.0));
        s.open_video_at("no such folder/other.mp4", 40);
        assert_eq!(sel(&s), dragged);
        undo(&mut s);
        assert_eq!(sel(&s), (5.0, 40.0));
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 40.0));
    }

    #[test]
    fn the_cut_undone_comes_into_view() {
        let mut s = screen();
        let right = frame(&s).right();
        set(&mut s, Key::I, 5.0);
        set(&mut s, Key::O, 7.0);
        set(&mut s, Key::O, 7.5);
        // Zoomed in about the far end of the file.
        let all = frame(&s);
        let far = pos2(right - 20.0, all.center().y);
        for _ in 0..3 {
            s.pass(vec![
                Event::PointerMoved(far),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: vec2(0.0, 5.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: Modifiers::NONE,
                },
            ]);
            s.draw();
        }
        s.pass(vec![Event::PointerGone]);
        let (from, to) = view(&s);
        assert!(
            from > 10.0 && to - from > 3.0 && to - from < 40.0,
            "{from} {to}"
        );
        undo(&mut s);
        assert_eq!(sel(&s), (5.0, 7.0));
        let (a, b) = view(&s);
        assert!(a <= 5.0 && b >= 7.0, "{a} {b}");
        assert!((b - a - (to - from)).abs() < 1e-6, "as far zoomed in");
        // Drawn there, whole.
        s.draw();
        let (_, _, shown) = s.outlines[s.outlines.iter().position(|o| o.0 == frame(&s)).unwrap()];
        assert!((shown.width() - frame(&s).width()).abs() < 0.01);
        // In view already: the view stays.
        let before = view(&s);
        redo(&mut s);
        assert_eq!((sel(&s), view(&s)), ((5.0, 7.5), before));
        assert_eq!(cursor(&s), 7.5);
    }

    #[test]
    fn the_keys_can_be_changed() {
        let mut s = screen();
        let bind = |k: &str| KeyBind::from_config(k);
        s.app.config.keybinds.set(Action::Undo, bind("Alt+U"));
        s.app.config.keybinds.set(Action::RedoOther, None);
        set(&mut s, Key::I, 10.0);
        undo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0), "Ctrl+Z is nobody's now");
        chord(&mut s, Key::U, Modifiers::ALT);
        assert_eq!(sel(&s), (0.0, 60.0));
        chord(&mut s, Key::Z, CTRL_SHIFT);
        assert_eq!(sel(&s), (0.0, 60.0), "cleared");
        redo(&mut s);
        assert_eq!(sel(&s), (10.0, 60.0));
    }

    /// A change of the mode may move the start to a keyframe; here it moves
    /// nothing and is no step.
    #[test]
    fn the_settings_are_no_steps() {
        let mut s = screen();
        set(&mut s, Key::I, 10.0);
        s.app.set_export_mode(ExportMode::FitSize);
        s.app.config.show_keyframes = !s.app.config.show_keyframes;
        s.draw();
        undo(&mut s);
        assert_eq!(sel(&s), (0.0, 60.0));
        assert_eq!(s.app.config.mode, ExportMode::FitSize);
    }
}
