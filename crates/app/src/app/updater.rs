//! Self-update in the window: the «Обновления» block of «О программе»,
//! the background download, the confirmation, the progress card, putting the
//! new version in place and the restart; «Откатить на предыдущую версию»;
//! «Что нового» once after an update. The work itself is
//! [`framecut_core::selfupdate`]'s.

use std::sync::Mutex;
use std::time::Duration;

use eframe::egui::{Sense, vec2};
use framecut_core::CancelToken;
use framecut_core::markdown::{self, Block, Span};
use framecut_core::selfupdate::{self, Event, InstallError, Installed, Stage, Staged, WhatsNew};
use framecut_core::update::{Progress, Release};

use super::dialog::{buttons, card_sized, main_button, main_button_if, title};
use super::settings::note;
use super::*;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The changelog the program was built with (empty without one).
const CHANGELOG: &str = include_str!(concat!(env!("OUT_DIR"), "/CHANGELOG.md"));

/// The cards of the update; «Что нового» is wider.
const CARD_W: f32 = 440.0;
const NOTES_W: f32 = 520.0;
/// The notes scroll past this height.
const NOTES_MAX_H: f32 = 420.0;

/// What a start before the window found, for the window to say.
static START_NOTICE: Mutex<Option<String>> = Mutex::new(None);

/// Said in the window once it is up (from `main`, before it).
pub fn set_start_notice(text: String) {
    if let Ok(mut slot) = START_NOTICE.lock() {
        *slot = Some(text);
    }
}

/// `%APPDATA%\FrameCut`, where the update keeps its notes; none in tests,
/// which must not touch the user's.
fn data_dir() -> Option<PathBuf> {
    if cfg!(test) { None } else { config::app_dir() }
}

/// The running program's folder and file name, as it was started: learnt
/// once, before an update renames the file under it.
fn program() -> Option<(PathBuf, String)> {
    static PROGRAM: std::sync::OnceLock<Option<(PathBuf, String)>> = std::sync::OnceLock::new();
    PROGRAM
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            let name = exe.file_name()?.to_string_lossy().into_owned();
            Some((exe.parent()?.to_path_buf(), name))
        })
        .clone()
}

/// This version's section of the built-in changelog.
pub(super) fn embedded_notes(version: &str) -> Option<String> {
    markdown::changelog_section(CHANGELOG, version)
}

/// What a background piece of the update tells the window.
enum Msg {
    Progress(Progress),
    /// The newer release (when it had to be asked for first).
    Release(Release),
    Downloaded(Result<Staged, selfupdate::Error>),
    Installed(Result<Installed, InstallError>),
}

struct Task {
    rx: mpsc::Receiver<Msg>,
    cancel: CancelToken,
    progress: Progress,
}

/// «Что нового» to show.
pub(super) struct Notes {
    pub version: String,
    pub notes: String,
    /// Shown by itself at a start: written down as seen when shown.
    pub at_start: bool,
}

/// The update's state in the window.
pub(super) struct Updater {
    stage: Stage,
    /// The newer release, once known in this run.
    release: Option<Release>,
    staged: Option<Staged>,
    task: Option<Task>,
    /// The last failure, and whether the release page is the way out.
    error: Option<(String, bool)>,
    /// That failure is shown in a card (the user was waiting for it).
    error_card: bool,
    /// «Откатить на предыдущую версию?» is asked.
    rollback_ask: bool,
    started: Instant,
    confirmed: bool,
    /// «Что нового» waiting for its moment, or on screen.
    pub notes: Option<Notes>,
    /// «Что нового» is on screen.
    pub notes_up: bool,
}

impl Updater {
    /// At start: «Что нового» decided, a release found earlier remembered.
    pub fn new(config: &mut Config) -> Self {
        // Learnt now, while the file is where it was started from.
        let _ = program();
        let mut notes = None;
        if let Some(data) = data_dir() {
            let pending = selfupdate::read_pending(&data);
            match selfupdate::whats_new(
                config.last_seen_version.as_deref(),
                VERSION,
                pending.as_ref(),
                embedded_notes(VERSION),
            ) {
                WhatsNew::Show {
                    version,
                    notes: text,
                } => {
                    applog::info(format_args!("updater: «what's new» for {version} waits"));
                    notes = Some(Notes {
                        version,
                        notes: text,
                        at_start: true,
                    });
                }
                WhatsNew::Record => {
                    config.last_seen_version = Some(VERSION.to_string());
                    if pending.is_some() {
                        selfupdate::remove_pending(&data);
                    }
                }
                WhatsNew::Nothing => {}
            }
        }
        // Nothing to confirm unless this is an updated version's first run.
        let confirmed =
            data_dir().is_none_or(|data| !selfupdate::awaits_confirmation(&data, VERSION));
        let stage = if update::still_newer(config.update_available.as_ref(), VERSION) {
            Stage::Available
        } else {
            Stage::Idle
        };
        Self {
            stage,
            release: None,
            staged: None,
            task: None,
            error: None,
            error_card: false,
            rollback_ask: false,
            started: Instant::now(),
            confirmed,
            notes,
            notes_up: false,
        }
    }

    /// A card of the update is on screen (or wants to be).
    pub fn wants_card(&self) -> bool {
        matches!(
            self.stage,
            Stage::Confirm { .. } | Stage::Fetch | Stage::Install
        ) || self.error_card
            || self.rollback_ask
    }
}

/// The newer release's version, from this run or an earlier check.
fn newer_version(app: &App) -> Option<String> {
    app.updater
        .release
        .as_ref()
        .map(|r| r.version.clone())
        .or_else(|| {
            app.config
                .update_available
                .as_ref()
                .filter(|n| update::compare(&n.version, VERSION).is_gt())
                .map(|n| n.version.clone())
        })
}

/// Whether the program's folder takes the new files (not so in Program
/// Files without the administrator's rights).
fn program_writable() -> bool {
    program().is_some_and(|(dir, _)| selfupdate::writable(&dir))
}

fn releases_page() -> Option<String> {
    update::repository().map(|r| r.releases_page())
}

impl App {
    /// An export (or a conversion in the background) runs: the program must
    /// not restart under it.
    fn update_blocked(&self) -> bool {
        matches!(self.export, ExportState::Running { .. }) || self.jobs.busy()
    }

    fn update_step(&mut self, event: Event) {
        let before = self.updater.stage;
        let blocked = self.update_blocked();
        self.updater.stage =
            selfupdate::step(before, event, self.config.auto_download_updates, blocked);
        if self.updater.stage != before {
            applog::info(format_args!(
                "updater: {before:?} + {event:?} → {:?}",
                self.updater.stage
            ));
        }
    }

    /// A check found `release`, newer than this version.
    pub(super) fn update_found(&mut self, release: Release, ctx: &egui::Context) {
        let same = self
            .updater
            .release
            .as_ref()
            .is_some_and(|r| r.version == release.version);
        if !same {
            // Another version: what was downloaded for the last one goes.
            if let Some(staged) = self.updater.staged.take() {
                selfupdate::remove_temp(&staged.temp);
            }
            if self.updater.stage == Stage::Ready {
                self.updater.stage = Stage::Available;
            }
        }
        self.updater.release = Some(release);
        if self.updater.stage == Stage::Ready || self.updater.task.is_some() {
            return;
        }
        self.update_step(Event::Found);
        if self.updater.stage == Stage::Background {
            if program_writable() {
                self.start_download(ctx);
            } else {
                // It could not be put in place: not downloaded for nothing.
                applog::info(format_args!(
                    "updater: the program's folder is read-only, no background download"
                ));
                self.updater.stage = Stage::Available;
            }
        }
    }

    /// Downloads the newer release (asking GitHub for it first if this run
    /// has not seen it) in the background.
    fn start_download(&mut self, ctx: &egui::Context) {
        let Some(repository) = update::repository() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let cancel = CancelToken::new();
        let known = self.updater.release.clone();
        let (stop, ctx) = (cancel.clone(), ctx.clone());
        process::spawn_background("update download", move || {
            let agent = format!("FrameCut/{VERSION}");
            let release = match known {
                Some(r) => r,
                None => match update::check(&repository, VERSION) {
                    Ok(update::Outcome::Newer(r)) => {
                        let _ = tx.send(Msg::Release(r.clone()));
                        r
                    }
                    Ok(_) => {
                        let _ = tx.send(Msg::Downloaded(Err(selfupdate::Error::Download(
                            update::Error::NoRelease,
                        ))));
                        ctx.request_repaint();
                        return;
                    }
                    Err(e) => {
                        let _ = tx.send(Msg::Downloaded(Err(selfupdate::Error::Download(e))));
                        ctx.request_repaint();
                        return;
                    }
                },
            };
            let mut last = Instant::now();
            // The program's folder: with the same ffmpeg in it, the small zip.
            let app_dir = std::env::current_exe()
                .ok()
                .and_then(|e| e.parent().map(std::path::Path::to_path_buf));
            let result = selfupdate::download(
                &release,
                &agent,
                app_dir.as_deref(),
                &mut |p| {
                    if last.elapsed() >= Duration::from_millis(100) {
                        last = Instant::now();
                        let _ = tx.send(Msg::Progress(p));
                        ctx.request_repaint();
                    }
                },
                &stop,
            );
            let _ = tx.send(Msg::Downloaded(result));
            ctx.request_repaint();
        });
        self.updater.error = None;
        self.updater.task = Some(Task {
            rx,
            cancel,
            progress: Progress {
                done: 0,
                total: None,
            },
        });
    }

    /// Puts the downloaded version in place, in the background.
    fn start_install(&mut self, ctx: &egui::Context) {
        let (Some(staged), Some((dir, name))) = (self.updater.staged.clone(), program()) else {
            self.update_failed(t("update.no_program_path").into(), false, true);
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        process::spawn_background("update install", move || {
            let _ = tx.send(Msg::Installed(selfupdate::install(
                &staged.root,
                &dir,
                &name,
            )));
            ctx.request_repaint();
        });
        self.updater.task = Some(Task {
            rx,
            cancel: CancelToken::new(),
            progress: Progress {
                done: 0,
                total: None,
            },
        });
    }

    fn update_failed(&mut self, text: String, page: bool, card: bool) {
        applog::warn(format_args!("updater: {text}"));
        self.updater.error = Some((text, page));
        self.updater.error_card = card;
    }

    /// Each frame: the background pieces, the start's confirmation after
    /// [`selfupdate::CONFIRM_AFTER`], the notice of a failed update.
    pub(super) fn update_upkeep(&mut self, ctx: &egui::Context) {
        if let Some(text) = START_NOTICE.lock().ok().and_then(|mut s| s.take()) {
            self.notice = Some((text, false, Instant::now()));
        }
        if !self.updater.confirmed {
            let gone = self.updater.started.elapsed();
            if gone >= selfupdate::CONFIRM_AFTER {
                self.updater.confirmed = true;
                if let Some(data) = data_dir() {
                    selfupdate::confirm_launch(&data, VERSION);
                }
            } else {
                ctx.request_repaint_after(selfupdate::CONFIRM_AFTER - gone);
            }
        }
        // «Проверить обновления»: its answer.
        if let UpdateCheck::Running(rx) = &self.update
            && let Ok(result) = rx.try_recv()
        {
            if let Ok(outcome) = &result {
                self.note_check(outcome.clone(), ctx);
            }
            self.update = UpdateCheck::Done(result);
        }
        let mut messages = Vec::new();
        if let Some(task) = &self.updater.task {
            while let Ok(m) = task.rx.try_recv() {
                messages.push(m);
            }
        }
        for m in messages {
            match m {
                Msg::Progress(p) => {
                    if let Some(task) = &mut self.updater.task {
                        task.progress = p;
                    }
                }
                Msg::Release(r) => self.updater.release = Some(r),
                Msg::Downloaded(result) => self.downloaded(result, ctx),
                Msg::Installed(result) => self.installed(result, ctx),
            }
        }
    }

    /// What a check (by the button or in the background) found, kept.
    pub(super) fn note_check(&mut self, outcome: update::Outcome, ctx: &egui::Context) {
        self.config.update_checked = update::now_secs();
        match outcome {
            update::Outcome::Newer(r) => {
                self.config.update_available = Some(config::UpdateNote {
                    version: r.version.clone(),
                    page: r.page.clone(),
                });
                self.update_found(r, ctx);
            }
            update::Outcome::Same(_) | update::Outcome::Older(_) => {
                self.config.update_available = None;
            }
        }
    }

    fn downloaded(&mut self, result: Result<Staged, selfupdate::Error>, ctx: &egui::Context) {
        self.updater.task = None;
        let waited = self.updater.stage == Stage::Fetch;
        match result {
            Ok(staged) => {
                self.updater.staged = Some(staged);
                self.update_step(Event::Downloaded);
                if self.updater.stage == Stage::Install {
                    self.start_install(ctx);
                }
            }
            Err(e) => {
                let cancelled = matches!(e, selfupdate::Error::Cancelled);
                self.update_step(if cancelled {
                    Event::Cancel
                } else {
                    Event::Failed
                });
                if cancelled {
                    applog::info(format_args!("updater: download cancelled"));
                } else {
                    self.update_failed(e.to_string(), e.offers_page(), waited);
                }
            }
        }
    }

    fn installed(&mut self, result: Result<Installed, InstallError>, ctx: &egui::Context) {
        self.updater.task = None;
        let staged = self.updater.staged.take();
        match result {
            Ok(installed) => {
                let Some(staged) = staged else { return };
                if !installed.waiting.is_empty() {
                    applog::info(format_args!(
                        "updater: {} file(s) wait for the next start",
                        installed.waiting.len()
                    ));
                }
                if let Some(data) = data_dir() {
                    let pending = selfupdate::Pending {
                        from: VERSION.into(),
                        to: staged.version.clone(),
                        notes: staged.notes.clone(),
                    };
                    if let Err(e) = selfupdate::write_pending(&data, &pending) {
                        applog::warn(format_args!("updater: {}: {e}", selfupdate::PENDING_FILE));
                    }
                    selfupdate::watch_launch(&data, &staged.version);
                }
                selfupdate::remove_temp(&staged.temp);
                self.restart_into(ctx, selfupdate::CLEANUP_ARG);
            }
            Err(e) => {
                if let Some(staged) = &staged {
                    selfupdate::remove_temp(&staged.temp);
                }
                self.updater.stage = Stage::Available;
                if let InstallError::ReadOnly(_) = e
                    && let Some(page) = releases_page()
                {
                    let _ = process::open_url(&page);
                }
                let page = !matches!(e, InstallError::Failed { restored: true, .. });
                self.update_failed(e.to_string(), page, true);
            }
        }
    }

    /// Starts the program now in this one's place (`arg` tells it why) and
    /// closes this window.
    fn restart_into(&mut self, ctx: &egui::Context, arg: &str) {
        let Some((dir, name)) = program() else { return };
        let exe = dir.join(&name);
        applog::info(format_args!("updater: starting {} {arg}", exe.display()));
        match std::process::Command::new(&exe).arg(arg).spawn() {
            Ok(_) => {
                self.write_config();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Err(e) => {
                self.update_failed(tr!("update.restart_failed", error = e), false, true);
            }
        }
    }

    /// «Откатить на предыдущую версию», confirmed.
    fn roll_back(&mut self, ctx: &egui::Context) {
        let Some((dir, name)) = program() else { return };
        match selfupdate::restore_previous(&dir, &name) {
            Ok(()) => self.restart_into(ctx, selfupdate::CLEANUP_ARG),
            Err(e) => self.update_failed(tr!("update.rollback_failed", error = e), true, true),
        }
    }

    /// «Обновить сейчас» / «Перезапустить и обновить».
    fn ask_install(&mut self) {
        self.updater.error = None;
        self.updater.error_card = false;
        self.update_step(Event::AskInstall);
    }

    /// The «Обновления» block of «О программе».
    pub(super) fn updates_block(&mut self, ui: &mut Ui, width: f32) {
        let repository = update::repository();
        let checking = matches!(self.update, UpdateCheck::Running(_));
        let newer = newer_version(self);
        let stage = self.updater.stage;
        // The state in one line, and when it was learnt.
        let status = if checking {
            t("update.checking").to_string()
        } else if let Some(v) = &newer {
            match stage {
                Stage::Ready => tr!("update.ready", version = v),
                _ => tr!("update.available", version = v),
            }
        } else if let UpdateCheck::Done(Err(e)) = &self.update {
            tr!("common.error", error = e)
        } else if self.config.update_checked > 0 {
            t("update.latest").to_string()
        } else {
            t("update.never_checked").to_string()
        };
        widgets::text(ui, status, theme::font(theme::SIZE_BODY), TEXT);
        if self.config.update_checked > 0 {
            let when = update::checked_text(
                self.config.update_checked,
                update::now_secs(),
                framecut_core::export::Stamp::now(),
            );
            widgets::text(ui, when, theme::font(theme::SIZE_CAPTION), MUTED);
        }
        if let Some(task) = &self.updater.task
            && stage == Stage::Background
        {
            let p = task.progress;
            let fraction = p.total.filter(|&t| t > 0).map(|t| p.done as f32 / t as f32);
            ui.add_space(theme::GAP_LINE);
            widgets::progress_bar(ui, fraction, width.min(320.0));
            widgets::text(
                ui,
                tr!("update.downloading_in_background", done = progress_text(p)),
                theme::font(theme::SIZE_CAPTION),
                MUTED,
            );
        }
        if let Some((text, page)) = self.updater.error.clone()
            && !self.updater.error_card
        {
            note(ui, text, theme::CLIP);
            if page {
                self.release_page_link(ui, "update.open_page");
            }
        }
        ui.add_space(theme::GAP_TIGHT);
        let blocked = self.update_blocked();
        let mut check = false;
        let mut install = false;
        let mut cancel_background = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP;
            let r = ui
                .add_enabled_ui(repository.is_some() && !checking, |ui| {
                    widgets::secondary_button(ui, t("about.check"))
                })
                .inner;
            check = if repository.is_none() {
                r.on_disabled_hover_text(t("about.no_repo")).clicked()
            } else {
                r.clicked()
            };
            if checking {
                widgets::spinner(ui);
            }
            if newer.is_some() {
                let label = if stage == Stage::Ready {
                    t("update.restart_now")
                } else {
                    t("update.now")
                };
                let busy = matches!(stage, Stage::Background | Stage::Fetch | Stage::Install);
                let enabled = !blocked && !busy && repository.is_some();
                let r = main_button_if(ui, label, enabled);
                let r = if blocked {
                    r.on_hover_text(t("update.wait_export"))
                } else {
                    r.on_hover_text(t("update.now_hint"))
                };
                install = r.clicked() && enabled;
                if stage == Stage::Background
                    && widgets::link_sized(ui, t("common.cancel"), theme::SIZE_CAPTION).clicked()
                {
                    cancel_background = true;
                }
            }
        });
        if check && let Some(repository) = repository.clone() {
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            process::spawn_background("update check", move || {
                let _ = tx.send(update::check(&repository, VERSION));
                ctx.request_repaint();
            });
            self.update = UpdateCheck::Running(rx);
        }
        if install {
            self.ask_install();
        }
        if cancel_background && let Some(task) = &self.updater.task {
            task.cancel.cancel();
        }
        // «Что нового» of the newer version, «Скачать вручную на GitHub».
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP_BLOCK;
            if let Some(v) = &newer {
                let notes = self
                    .updater
                    .release
                    .as_ref()
                    .map(|r| r.notes.clone())
                    .filter(|n| !n.trim().is_empty());
                let r = ui
                    .add_enabled_ui(notes.is_some(), |ui| {
                        widgets::link_sized(ui, t("update.whats_new"), theme::SIZE_CAPTION)
                    })
                    .inner
                    .on_disabled_hover_text(t("update.whats_new_unknown"));
                if r.clicked()
                    && let Some(notes) = notes
                {
                    self.updater.notes = Some(Notes {
                        version: v.clone(),
                        notes,
                        at_start: false,
                    });
                }
            }
            self.release_page_link(ui, "update.manual");
        });
        // «Откатить на предыдущую версию»: only with the previous one beside.
        let can = program().is_some_and(|(dir, _)| selfupdate::can_roll_back(&dir));
        let r = ui
            .add_enabled_ui(can && !blocked, |ui| {
                widgets::secondary_button(ui, t("update.rollback"))
            })
            .inner;
        let r = if !can {
            r.on_disabled_hover_text(t("update.rollback_none"))
        } else if blocked {
            r.on_disabled_hover_text(t("update.wait_export"))
        } else {
            r.on_hover_text(t("update.rollback_hint"))
        };
        if r.clicked() {
            self.updater.rollback_ask = true;
        }
        ui.add_space(theme::GAP_LINE);
        note(ui, t("update.manual_note"), MUTED);
    }

    fn release_page_link(&mut self, ui: &mut Ui, key: &'static str) {
        let Some(page) = releases_page() else { return };
        if widgets::link_sized(ui, t(key), theme::SIZE_CAPTION)
            .on_hover_text(&page)
            .clicked()
            && let Err(e) = process::open_url(&page)
        {
            self.notice = Some((tr!("error.browser", error = e), false, Instant::now()));
        }
    }

    /// «FrameCut 0.6.0» in «О программе»: «Что нового в этой версии».
    pub(super) fn version_notes(&mut self, ui: &mut Ui, _width: f32) {
        let notes = embedded_notes(VERSION);
        let r = ui
            .add_enabled_ui(notes.is_some(), |ui| {
                widgets::link_sized(ui, t("update.this_version"), theme::SIZE_CAPTION)
            })
            .inner
            .on_disabled_hover_text(t("update.whats_new_unknown"));
        if r.clicked()
            && let Some(notes) = notes
        {
            self.updater.notes = Some(Notes {
                version: VERSION.into(),
                notes,
                at_start: false,
            });
        }
    }

    /// The update's cards: the confirmation, the download, the failure,
    /// «Откатить?», and «Что нового» when nothing else is on screen.
    pub(super) fn update_cards(&mut self, ctx: &egui::Context) {
        let blocked = self.update_blocked();
        let newer = newer_version(self).unwrap_or_default();
        match self.updater.stage {
            Stage::Confirm { .. } => {
                let mut answer = None;
                card_sized(ctx, "update-confirm", CARD_W, |ui, w| {
                    title(ui, &tr!("update.confirm_title", version = &newer));
                    note(ui, t("update.confirm_text"), MUTED);
                    if blocked {
                        note(ui, t("update.wait_export"), theme::CLIP);
                    }
                    buttons(ui, w, |ui| {
                        let go = ui
                            .add_enabled_ui(!blocked, |ui| main_button(ui, t("update.confirm")))
                            .inner;
                        if go.clicked()
                            || (!blocked
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                                }))
                        {
                            answer = Some(Event::Confirmed);
                        }
                        if widgets::secondary_button(ui, t("common.cancel")).clicked()
                            || ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            })
                        {
                            answer = Some(Event::Cancel);
                        }
                    });
                });
                if let Some(event) = answer {
                    self.update_step(event);
                    if matches!(self.updater.stage, Stage::Fetch | Stage::Install)
                        && !program_writable()
                    {
                        let dir = program().map(|(d, _)| d).unwrap_or_default();
                        self.updater.stage = if self.updater.staged.is_some() {
                            Stage::Ready
                        } else {
                            Stage::Available
                        };
                        if let Some(page) = releases_page() {
                            let _ = process::open_url(&page);
                        }
                        self.update_failed(InstallError::ReadOnly(dir).to_string(), true, true);
                        return;
                    }
                    match self.updater.stage {
                        Stage::Fetch => self.start_download(ctx),
                        Stage::Install => self.start_install(ctx),
                        _ => {}
                    }
                }
                return;
            }
            Stage::Fetch | Stage::Install => {
                let installing = self.updater.stage == Stage::Install;
                let progress = self.updater.task.as_ref().map(|t| t.progress);
                let mut cancel = false;
                card_sized(ctx, "update-progress", CARD_W, |ui, w| {
                    title(
                        ui,
                        if installing {
                            t("update.installing")
                        } else {
                            t("update.downloading")
                        },
                    );
                    widgets::text(
                        ui,
                        tr!("update.version", version = &newer),
                        theme::font(theme::SIZE_BODY),
                        MUTED,
                    );
                    ui.add_space(theme::GAP_TIGHT);
                    let fraction = progress
                        .filter(|_| !installing)
                        .and_then(|p| p.total.filter(|&t| t > 0).map(|t| p.done as f32 / t as f32));
                    widgets::progress_bar(ui, fraction, w);
                    if let Some(p) = progress.filter(|_| !installing) {
                        widgets::text(
                            ui,
                            progress_text(p),
                            theme::font(theme::SIZE_CAPTION),
                            MUTED,
                        );
                    }
                    if !installing {
                        buttons(ui, w, |ui| {
                            if widgets::secondary_button(ui, t("common.cancel")).clicked()
                                || ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                                })
                            {
                                cancel = true;
                            }
                        });
                    }
                });
                if cancel && let Some(task) = &self.updater.task {
                    task.cancel.cancel();
                }
                return;
            }
            _ => {}
        }
        if self.updater.error_card {
            let (text, page) = self.updater.error.clone().unwrap_or_default();
            let mut close = false;
            let mut open = false;
            card_sized(ctx, "update-failed", CARD_W, |ui, w| {
                title(ui, t("update.failed_title"));
                note(ui, text, TEXT);
                buttons(ui, w, |ui| {
                    if main_button(ui, t("common.close")).clicked()
                        || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        close = true;
                    }
                    if page
                        && releases_page().is_some()
                        && widgets::secondary_button(ui, t("update.open_page")).clicked()
                    {
                        open = true;
                    }
                });
            });
            if open && let Some(p) = releases_page() {
                let _ = process::open_url(&p);
                close = true;
            }
            if close {
                self.updater.error_card = false;
            }
            return;
        }
        if self.updater.rollback_ask {
            let mut answer = None;
            card_sized(ctx, "update-rollback", CARD_W, |ui, w| {
                title(ui, t("update.rollback_title"));
                note(ui, t("update.confirm_text"), MUTED);
                buttons(ui, w, |ui| {
                    let go = ui
                        .add_enabled_ui(!blocked, |ui| main_button(ui, t("update.rollback_go")))
                        .inner;
                    if go.clicked() {
                        answer = Some(true);
                    }
                    if widgets::secondary_button(ui, t("common.cancel")).clicked()
                        || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                    {
                        answer = Some(false);
                    }
                });
            });
            if let Some(go) = answer {
                self.updater.rollback_ask = false;
                if go {
                    self.roll_back(ctx);
                }
            }
            return;
        }
        // «Что нового»: not over another card, an export, a progress.
        self.updater.notes_up = false;
        let others = self.wants_card();
        if others || blocked {
            return;
        }
        let Some(notes) = &mut self.updater.notes else {
            return;
        };
        self.updater.notes_up = true;
        if notes.at_start {
            // Shown: seen, whatever the window does next.
            notes.at_start = false;
            self.config.last_seen_version = Some(VERSION.into());
            if let Some(data) = data_dir() {
                selfupdate::remove_pending(&data);
            }
        }
        let (version, text) = (notes.version.clone(), notes.notes.clone());
        let mut close = false;
        let mut open = false;
        let page = update::repository().map(|r| {
            format!(
                "{}/tag/v{}",
                r.releases_page().trim_end_matches('/'),
                version
            )
        });
        card_sized(ctx, "whats-new", NOTES_W, |ui, w| {
            title(ui, &tr!("update.whats_new_title", version = &version));
            ui.add_space(theme::GAP_TIGHT);
            egui::ScrollArea::vertical()
                .max_height(NOTES_MAX_H)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(w - 8.0);
                    if let Some(url) = render_notes(ui, &text) {
                        let _ = process::open_url(&url);
                    }
                });
            buttons(ui, w, |ui| {
                if main_button(ui, t("common.close")).clicked()
                    || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    close = true;
                }
                if page.is_some() && widgets::secondary_button(ui, t("update.on_github")).clicked()
                {
                    open = true;
                }
            });
        });
        if open && let Some(p) = &page {
            let _ = process::open_url(p);
        }
        if close {
            self.updater.notes = None;
            self.updater.notes_up = false;
        }
    }
}

/// "12,3 из 140,0 МБ" or "12,3 МБ".
fn progress_text(p: Progress) -> String {
    match p.total {
        Some(total) if total > 0 => tr!(
            "update.progress",
            done = size_text(p.done),
            total = size_text(total)
        ),
        _ => size_text(p.done),
    }
}

/// The notes' Markdown: headings, list items, paragraphs. Returns the
/// address of a link clicked.
fn render_notes(ui: &mut Ui, text: &str) -> Option<String> {
    let mut clicked = None;
    let blocks = markdown::parse(text);
    let line = notes_line(ui);
    ui.spacing_mut().item_spacing.y = theme::GAP_ROW;
    for (k, block) in blocks.iter().enumerate() {
        match block {
            Block::Heading(level, heading) => {
                if k > 0 {
                    ui.add_space(theme::GAP_ROW);
                }
                let size = if *level <= 3 {
                    theme::SIZE_BUTTON
                } else {
                    theme::SIZE_BODY
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(heading)
                            .font(theme::semibold(size))
                            .color(TEXT),
                    )
                    .wrap()
                    .selectable(false),
                );
            }
            Block::Bullet(spans) => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, line), Sense::hover());
                    ui.painter().circle_filled(
                        egui::pos2(r.left() + 5.0, r.center().y),
                        2.0,
                        MUTED,
                    );
                    ui.vertical(|ui| {
                        if let Some(url) = render_spans(ui, spans, line) {
                            clicked = Some(url);
                        }
                    });
                });
            }
            Block::Paragraph(spans) => {
                if let Some(url) = render_spans(ui, spans, line) {
                    clicked = Some(url);
                }
            }
        }
    }
    clicked
}

/// The font of `code` in the notes.
fn code_font() -> egui::FontId {
    egui::FontId::monospace(theme::SIZE_CAPTION)
}

/// The height of a line of the notes, on the pixels of the screen: the
/// tallest of the fonts a line can have, so that all of them are the same.
fn notes_line(ui: &Ui) -> f32 {
    let fonts = [
        theme::font(theme::SIZE_BODY),
        theme::semibold(theme::SIZE_BODY),
        code_font(),
    ];
    let tallest = ui.fonts_mut(|f| {
        fonts
            .iter()
            .map(|font| f.row_height(font))
            .fold(0.0, f32::max)
    });
    let ppp = ui.ctx().pixels_per_point();
    (tallest * ppp).round() / ppp
}

/// Spans wrapped word by word in lines `line` high; links underlined and
/// clickable.
fn render_spans(ui: &mut Ui, spans: &[Span], line: f32) -> Option<String> {
    let mut clicked = None;
    // The first line is never lower than this: by itself a button high.
    ui.spacing_mut().interact_size.y = line;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, theme::GAP_LINE);
        let body = theme::font(theme::SIZE_BODY);
        for span in spans {
            let (text, rich): (&str, fn(&str) -> RichText) = match span {
                Span::Text(s) => (s, |w| RichText::new(w).color(TEXT)),
                Span::Bold(s) => (s, |w| RichText::new(w).color(TEXT).strong()),
                Span::Code(s) => (s, |w| {
                    RichText::new(w)
                        .font(code_font())
                        .color(TEXT)
                        .background_color(theme::LINE)
                }),
                Span::Link { text, .. } => (text, |w| RichText::new(w).color(TEXT).underline()),
            };
            for word in words(text) {
                let mut r = rich(word).line_height(Some(line));
                if !matches!(span, Span::Code(_)) {
                    r = r.font(if matches!(span, Span::Bold(_)) {
                        theme::semibold(theme::SIZE_BODY)
                    } else {
                        body.clone()
                    });
                }
                match span {
                    Span::Link { url, .. } if markdown::safe_url(url) => {
                        let resp = ui
                            .add(egui::Label::new(r).selectable(false).sense(Sense::click()))
                            .on_hover_text(url.as_str());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            clicked = Some(url.clone());
                        }
                    }
                    _ => {
                        ui.add(egui::Label::new(r).selectable(false));
                    }
                }
            }
        }
    });
    clicked
}

/// `text` cut after each space, the spaces kept: the pieces wrap apart.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_their_spaces_and_lose_nothing() {
        let text = "Скорость  от 0,1× до 4×";
        assert_eq!(words(text).collect::<String>(), text);
        assert_eq!(words("один").count(), 1);
    }

    /// What `render_notes` draws in a column `width` wide, at a scale of the
    /// screen and of the interface: the rows of text (top, height, text) from
    /// the top down, the dots' middles and the height it took.
    fn notes_drawn(
        text: &str,
        width: f32,
        ppp: f32,
        zoom: f32,
    ) -> (Vec<(f32, f32, String)>, Vec<f32>, f32) {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx.set_zoom_factor(zoom);
        let mut took = 0.0;
        let mut frame = || {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(900.0, 4000.0),
                )),
                ..Default::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(ppp);
            let mut out = ctx.run_ui(input, |ui| {
                took = ui
                    .scope(|ui| {
                        ui.set_width(width);
                        render_notes(ui, text);
                    })
                    .response
                    .rect
                    .height();
            });
            out.textures_delta.clear();
            out
        };
        // The scale is taken by the second frame.
        frame();
        let out = frame();
        assert!((ctx.pixels_per_point() - ppp * zoom).abs() < 1e-3);
        let mut rows: Vec<(f32, f32, String)> = Vec::new();
        let mut dots = Vec::new();
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::Text(t) => {
                    for row in t.galley.rows.iter().filter(|r| !r.glyphs.is_empty()) {
                        let (top, h) = (t.pos.y + row.pos.y, row.size.y);
                        let word = row.text();
                        match rows.last_mut() {
                            // The same line: every piece as high as the others.
                            Some(last) if (last.0 - top).abs() < 1.0 => {
                                assert!((last.0 - top).abs() < 0.05, "«{word}» after {last:?}");
                                assert!((last.1 - h).abs() < 0.05, "«{word}» {h}: {last:?}");
                                last.2.push_str(&word);
                            }
                            _ => rows.push((top, h, word)),
                        }
                    }
                }
                egui::Shape::Circle(c) => dots.push(c.center.y),
                _ => {}
            }
        }
        (rows, dots, took)
    }

    /// Every line of an item and of a paragraph is as far from the one before
    /// as the others, whatever is in it, and the dot is at the middle of the
    /// first: at every scale of the interface and of the screen.
    #[test]
    fn the_lines_of_the_notes_are_even() {
        let long = "слова обычного текста, которых хватает на несколько строк подряд";
        let link = "[ссылка из нескольких слов](https://example.com/a)";
        let bodies = [
            long.to_string(),
            format!("`код первым` {long} и ещё `код` {long}"),
            format!("**Жирный первым** {long} **и жирный** {long}"),
            format!("{link} {long} {link} {long}"),
            format!("{long} `код` **жирный** {link} {long} `код в конце`"),
            "`код` `код` `код` `код` `код` `код` `код` `код` `код` `код` `код` `код`".to_string(),
            "короткий".to_string(),
            "`код`".to_string(),
        ];
        for scale in framecut_core::config::UI_SCALES {
            for ppp in [1.0, 1.25, 1.5, 2.0] {
                let zoom = scale as f32 / 100.0;
                // To a pixel of the screen, however the scales multiply.
                let pixel = 1.0 / (ppp * zoom);
                let mut pitch: Option<f32> = None;
                for body in &bodies {
                    for item in [true, false] {
                        let text = if item {
                            format!("- {body}")
                        } else {
                            body.clone()
                        };
                        let at = format!("{scale} %, ×{ppp}: {text}");
                        let (rows, dots, took) = notes_drawn(&text, 300.0, ppp, zoom);
                        let h = *pitch.get_or_insert(rows[0].1);
                        for (k, (top, height, _)) in rows.iter().enumerate() {
                            assert!((height - h).abs() < 0.05, "line {k}: {height}, {h}; {at}");
                            let want = rows[0].0 + h * k as f32;
                            assert!((top - want).abs() < 0.05, "line {k}: {rows:?}; {at}");
                        }
                        let all = h * rows.len() as f32;
                        assert!((took - all).abs() < 0.1, "{took}, not {all}; {at}");
                        assert_eq!(dots.len(), usize::from(item), "{at}");
                        for dot in dots {
                            let middle = rows[0].0 + h / 2.0;
                            assert!((dot - middle).abs() <= pixel / 2.0, "{dot}, {middle}; {at}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_built_in_changelog_has_this_versions_notes_when_present() {
        // Built without CHANGELOG.md the text is empty and there is nothing to show.
        if CHANGELOG.trim().is_empty() {
            assert_eq!(embedded_notes(VERSION), None);
        } else {
            assert!(
                embedded_notes(VERSION).is_some(),
                "CHANGELOG.md has no section for {VERSION}"
            );
        }
    }

    /// Buttons of any kind have one corner radius, at rest, under the mouse,
    /// pressed, disabled and with the keyboard: in every section of the
    /// settings, in the dialogs opened from there, in the window and in the
    /// export panel.
    #[test]
    fn every_button_has_the_same_corners() {
        use super::super::settings::{Confirm, Section};
        use super::super::uitest::Screen;
        use framecut_core::config::{ExportMode, UpdateNote};
        use framecut_core::i18n::Lang;

        /// Looks at the buttons there now; the names of those that were drawn.
        fn look(s: &Screen, state: &str, seen: &mut Vec<String>) {
            for (name, rect) in s.buttons() {
                for c in s.corners(rect, 0.0) {
                    let want = egui::CornerRadius::same(theme::R_BUTTON);
                    assert_eq!(c, want, "«{name}» {state}");
                    seen.push(name.clone());
                }
            }
        }
        /// The same with the mouse over each and with it held down there.
        fn try_all(s: &mut Screen, seen: &mut Vec<String>) {
            s.draw();
            look(s, "at rest", seen);
            for (_, rect) in s.buttons() {
                for down in [false, true] {
                    s.point(rect.center(), down);
                    look(s, if down { "pressed" } else { "hovered" }, seen);
                    s.leave(down);
                }
            }
        }

        i18n::scoped(Lang::Ru, || {
            let config = Config {
                mode: ExportMode::Precise,
                update_available: Some(UpdateNote {
                    version: "99.0.0".into(),
                    page: String::new(),
                }),
                ..Config::default()
            };
            let mut s = Screen::new(vec2(1600.0, 2400.0), config);
            s.open_video();
            let mut seen = Vec::new();
            try_all(&mut s, &mut seen);
            assert!(!seen.is_empty(), "{}", s.dump());

            s.app.settings_open = true;
            for section in Section::ALL {
                s.app.config.settings_section = section.id().into();
                try_all(&mut s, &mut seen);
                s.scroll_down(egui::pos2(900.0, 1200.0));
                try_all(&mut s, &mut seen);
            }
            s.app.config.settings_section = Section::Keys.id().into();
            s.app.settings_confirm = Some(Confirm::ResetKeys);
            try_all(&mut s, &mut seen);
            s.app.settings_confirm = None;

            s.app.config.settings_section = Section::About.id().into();
            s.draw();
            let of = |s: &Screen, key| s.one(egui::Role::Button, t(key)).rect;
            // Side by side: one height too, or the corners look different.
            let (check, now) = (of(&s, "about.check"), of(&s, "update.now"));
            assert_eq!(check.y_range(), now.y_range());

            // The keyboard's frame: 2 outside the button, round the same centre.
            let mut framed = 0;
            for _ in 0..60 {
                let Some(rect) = s.tab() else { continue };
                if s.buttons().iter().any(|(_, r)| *r == rect) {
                    for c in s.corners(rect, 2.0) {
                        assert_eq!(c, egui::CornerRadius::same(theme::R_BUTTON + 2));
                        framed += 1;
                    }
                    look(&s, "with the keyboard", &mut seen);
                }
            }
            assert!(framed > 0);

            s.app.updater.stage = Stage::Confirm { ready: false };
            try_all(&mut s, &mut seen);
            s.app.updater.stage = Stage::Available;
            s.app.updater.rollback_ask = true;
            try_all(&mut s, &mut seen);
            s.app.updater.rollback_ask = false;
            s.app.updater.notes = Some(Notes {
                version: "99.0.0".into(),
                notes: "- Новое".into(),
                at_start: false,
            });
            try_all(&mut s, &mut seen);
            for key in [
                "about.check",
                "update.now",
                "update.rollback",
                "keys.reset_all",
                "set.menu_add",
                "update.confirm",
                "update.rollback_go",
                "common.cancel",
                "common.close",
                "export.button",
            ] {
                assert!(seen.iter().any(|n| n == t(key)), "{key} not seen: {seen:?}");
            }
        });
    }

    /// Every card and list opened from the settings is over them, also when
    /// the press and its release come in one frame and it was open before.
    #[test]
    fn what_the_settings_open_is_over_them() {
        use super::super::settings::Section;
        use super::super::uitest::Screen;

        /// Whether the settings are the topmost of what is shown.
        fn settings_on_top(s: &Screen) -> bool {
            let settings = egui::Id::unique("settings-window");
            s.context().memory(|m| {
                let shown = |l: &egui::LayerId| {
                    l.order == egui::Order::Foreground && m.areas().is_visible(l)
                };
                m.layer_ids().filter(shown).last().map(|l| l.id) == Some(settings)
            })
        }
        type Set = fn(&mut App, bool);
        let notes: Set = |a, on| {
            a.updater.notes = on.then(|| Notes {
                version: "99.0.0".into(),
                notes: "- Новое".into(),
                at_start: false,
            });
        };
        let rollback: Set = |a, on| a.updater.rollback_ask = on;
        let confirm: Set = |a, on| {
            a.updater.stage = if on {
                Stage::Confirm { ready: false }
            } else {
                Stage::Idle
            };
        };
        let notice: Set = |a, on| a.notice = on.then(|| ("ok".into(), true, Instant::now()));

        let mut s = Screen::new(vec2(1200.0, 900.0), Config::default());
        // Seen before the settings were: egui remembers it below them.
        for set in [notes, rollback, confirm, notice] {
            set(&mut s.app, true);
            s.draw();
            set(&mut s.app, false);
            s.draw();
        }
        s.app.settings_open = true;
        s.app.config.settings_section = Section::About.id().into();
        s.draw();
        assert!(settings_on_top(&s));
        // In the settings, on nothing that can be pressed.
        let empty = egui::pos2(300.0, 640.0);
        for (k, set) in [notes, rollback, confirm, notice].into_iter().enumerate() {
            for time in 0..2 {
                s.pass(vec![egui::Event::PointerMoved(empty)]);
                set(&mut s.app, true);
                s.pass(vec![
                    Screen::button(empty, true),
                    Screen::button(empty, false),
                ]);
                assert!(!settings_on_top(&s), "window {k}, time {time}, at once");
                s.draw();
                assert!(!settings_on_top(&s), "window {k}, time {time}");
                set(&mut s.app, false);
                s.draw();
                s.tap(empty);
                assert!(settings_on_top(&s), "window {k} is gone");
            }
        }
        // The notice stays over them when they are pressed under it.
        notice(&mut s.app, true);
        s.draw();
        s.tap(empty);
        assert!(!settings_on_top(&s));
        notice(&mut s.app, false);

        // The lists and the colour picker.
        let mut opened = 0;
        for section in Section::ALL {
            s.app.config.settings_section = section.id().into();
            s.draw();
            let pick = format!("Button {}", t("set.accent_pick"));
            let find = |s: &Screen| -> Vec<(String, egui::Rect)> {
                let opens = |name: &str| name.starts_with("ComboBox") || name == pick;
                let mut places = s.places();
                places.retain(|(name, _)| opens(name));
                places
            };
            for k in 0..find(&s).len() {
                // Down to where it can be pressed.
                let below = find(&s)[k].1.bottom() - 600.0;
                if below > 0.0 {
                    s.scroll_by(egui::pos2(750.0, 640.0), below);
                }
                let (name, rect) = find(&s)[k].clone();
                for time in 0..2 {
                    s.tap(rect.center());
                    let ctx = s.context();
                    assert!(egui::Popup::is_any_open(&ctx), "{name} {rect:?}");
                    assert!(!settings_on_top(&s), "{name}, time {time}");
                    opened += 1;
                    egui::Popup::close_all(&ctx);
                    s.draw();
                    s.tap(empty);
                }
            }
        }
        assert_eq!(opened, 6, "two lists and the picker, twice each");
    }
}
