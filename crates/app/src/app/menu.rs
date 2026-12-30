//! The Explorer's menu: where it points, and the offer to put that right.

use super::*;

/// Whether two paths name the same program file (they may differ in case or form).
pub(super) fn same_program(a: &Path, b: &Path) -> bool {
    a == b
        || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

impl App {
    /// At start: menu sizes edited by another run follow silently; a menu that
    /// opens a program which is no longer there (the folder was moved or
    /// renamed) is offered to be pointed here. A menu of another copy that
    /// still exists is left alone.
    pub(super) fn refresh_shell_menu(&mut self) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let sizes = config::menu_sizes(&self.config);
        match shellmenu::registered_exe(shellmenu::CLASSES) {
            Some(target) if same_program(&target, &exe) => {
                if shellmenu::state(shellmenu::CLASSES, &exe, &sizes) == shellmenu::State::Outdated
                {
                    let _ = shellmenu::register(shellmenu::CLASSES, &exe, &sizes);
                }
            }
            Some(target) if !target.exists() => self.menu_stale = Some(target),
            _ => {}
        }
        self.look_up_shell_menu(&exe);
    }

    pub(super) fn look_up_shell_menu(&mut self, exe: &Path) {
        self.shell_state = Some(shellmenu::state(
            shellmenu::CLASSES,
            exe,
            &config::menu_sizes(&self.config),
        ));
        self.shell_legacy = shellmenu::legacy_present(shellmenu::CLASSES);
        self.shell_target =
            shellmenu::registered_exe(shellmenu::CLASSES).filter(|t| !same_program(t, exe));
    }

    /// Adds or rewrites the menu for this copy, or removes it; the message to show.
    pub(super) fn change_shell_menu(&mut self, add: bool) -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let result = if add {
            shellmenu::register(shellmenu::CLASSES, &exe, &config::menu_sizes(&self.config))
                .map(|()| tr!("menu.written", path = exe.display()))
        } else {
            shellmenu::unregister(shellmenu::CLASSES).map(|()| t("menu.removed").to_string())
        };
        self.menu_stale = None;
        self.look_up_shell_menu(&exe);
        result
    }

    /// The offer to point a stale menu at this copy, over the window.
    pub(super) fn menu_prompt(&mut self, ui: &mut Ui) {
        let Some(stale) = self.menu_stale.clone() else {
            return;
        };
        let mut choice = None;
        let pad = if self.mode == Mode::Compact {
            theme::PAD_MINI
        } else {
            theme::PAD
        };
        egui::Panel::top("menu-prompt")
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDE)
                    .inner_margin(egui::Margin::symmetric(pad as i8, theme::GAP as i8)),
            )
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    widgets::text(
                        ui,
                        tr!("menu.stale_prompt", path = stale.display()),
                        theme::font(theme::SIZE_BODY),
                        TEXT,
                    );
                    ui.add_space(theme::GAP);
                    if widgets::link(ui, t("menu.update_items"))
                        .on_hover_text(t("menu.update_items_hint"))
                        .clicked()
                    {
                        choice = Some(Some(true));
                    }
                    if widgets::link(ui, t("menu.remove")).clicked() {
                        choice = Some(Some(false));
                    }
                    if widgets::link(ui, t("menu.not_now")).clicked() {
                        choice = Some(None);
                    }
                });
                let r = ui.max_rect();
                theme::hline(
                    ui.painter(),
                    r.x_range(),
                    r.bottom() + theme::GAP,
                    theme::LINE,
                );
            });
        match choice {
            Some(Some(add)) => {
                let result = self.change_shell_menu(add);
                self.notice = Some(match result {
                    Ok(text) => (text, true, Instant::now()),
                    Err(e) => (e, false, Instant::now()),
                });
            }
            Some(None) => self.menu_stale = None,
            None => {}
        }
    }
}
