//! The main window: the editor with its optional side panels, the compact
//! window and the compressing list. Drawing is split into `view` (the editor),
//! `panels` (side panels) and `compact` (the compact window).

mod compact;
mod copying;
mod destinations;
mod dialog;
mod doc;
mod empty;
mod encoding;
mod exporting;
mod files;
#[cfg(test)]
mod fits;
mod history;
mod info;
mod input;
mod jobswindow;
mod menu;
mod minimums;
mod opening;
mod outcome;
mod panels;
mod playback;
mod settings;
mod texts;
#[cfg(test)]
mod uitest;
pub(crate) mod updater;
mod upkeep;
mod view;
mod window;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

use eframe::egui::{self, RichText, TextureHandle, TextureOptions, Ui, ViewportCommand};
use framecut_core::config::{
    self, AfterSave, CompressTarget, Config, EncoderChoice, ExportMode, PRESETS, PlayStart,
    VideoCodec,
};
use framecut_core::decode::{self, Picture, Seek};
use framecut_core::encoders::{self, Encoder, Known, Tuning};
use framecut_core::estimate::{self, Accuracy, Estimate, Verdict};
use framecut_core::export::{
    self, Copied, Done, Failure, Job, Pass, Settings, Stage, TrackSetting,
};
use framecut_core::i18n::{self, t};
use framecut_core::instance::Command;
use framecut_core::keybinds::{self, Action, KeyBind};
use framecut_core::process::{self, lock};
use framecut_core::timefmt::{tick_label, timecode};
use framecut_core::{
    CancelToken, FfTools, MediaInfo, browse, clipboard, probe, sizefit, timing, tr, trash, trn,
};
use framecut_core::{applog, cache, preview, shellmenu, update};

use crate::jobs::{self, Jobs};
use crate::keys;
use crate::{APP_NAME, JOBS_SIZE, Mode};

use crate::anim;
use crate::browser::{self, Browser, DraggedVideo};
use crate::listthumbs::ListThumbs;
use crate::media::{self, FrameRequest, Media};
use crate::player::{self, Bounds, Player};
use crate::probecache;
use crate::taskbar::Taskbar;
use crate::theme::{self, MUTED, TEXT};
use crate::timeline::{self, Timeline};
use crate::trace::trace;
use crate::watch::Watch;
use crate::widgets;

use copying::*;
use doc::*;
use encoding::*;
use exporting::*;
use input::*;
use jobswindow::*;
use menu::*;
use opening::*;
use playback::*;
pub(crate) use texts::*;
use upkeep::*;
use window::*;

/// Least sizes of the windows until the first frame measures their content
/// (see [`minimums`]).
pub const COMPACT_MIN: [f32; 2] = [600.0, 440.0];
pub const FULL_MIN: [f32; 2] = [960.0, 600.0];

pub struct App {
    tools: Result<FfTools, Vec<&'static str>>,
    config: Config,
    saved_config: Config,
    config_path: Option<PathBuf>,
    /// Where exports leave what ffmpeg said.
    log_dir: PathBuf,
    /// The video card encoders of this ffmpeg; `None` while being checked.
    encoders: Arc<Mutex<Option<Known>>>,
    /// The encoder chosen in the export panel for the next export only.
    encoder_override: Option<EncoderChoice>,
    /// «Подробнее» about video card encoding is open in the settings.
    encoder_info_open: bool,
    /// The file being probed; see [`Opening`].
    opening: Option<Opening>,
    /// The files chosen, numbered: another choice cancels the one before.
    openings: probecache::Openings,
    /// ffprobe's answers of this run.
    probed: probecache::ProbeCache,
    error: Option<String>,
    doc: Option<Doc>,
    player: Player,
    export: ExportState,
    last_done: Option<Done>,
    browser: Browser,
    /// Thumbnails of the file list and of «Недавние».
    list_thumbs: ListThumbs,
    /// The progress on the taskbar button, the blink and the notification.
    taskbar: Taskbar,
    /// What the disk cache takes, counted in the background when the
    /// settings open; `None` until asked for.
    cache_used: Option<Arc<OnceLock<u64>>>,
    /// «Очистить» is removing; the bytes freed come here.
    cache_clearing: Option<mpsc::Receiver<u64>>,
    /// The limit the cache was last held to, in MB.
    cache_limit_applied: u32,
    /// A card of «Недавние» whose file is gone was clicked: «Файл не найден».
    recent_missing: Option<PathBuf>,
    /// The first-start hint was closed («Понятно», the cross, Esc) or a file
    /// was opened: it stays away until the next start.
    onboarding_hidden: bool,
    /// Slow frames turn the transitions off until the next start.
    anim_watch: anim::Watch,
    /// Whether Windows shows animations: asked each time the window comes to
    /// the front (`anim_front`: it was there on the frame before).
    system_anim: bool,
    anim_front: bool,
    /// Whether egui's own fades are on, as last set.
    egui_anim: Option<bool>,
    /// Where the file panel was drawn; a row dropped elsewhere is opened.
    browser_rect: Option<egui::Rect>,
    /// A short message at the top of the window, whether it is good news, and
    /// when it appeared.
    notice: Option<(String, bool, Instant)>,
    /// Results of clipboard copies, made off the UI thread.
    clip_tx: mpsc::Sender<(Copy, Result<Vec<PathBuf>, String>)>,
    clip_rx: mpsc::Receiver<(Copy, Result<Vec<PathBuf>, String>)>,
    /// The search over all settings.
    settings_query: String,
    /// The section and the search whose rows were drawn last.
    settings_shown: Option<(settings::Section, String)>,
    /// A «Сбросить всё» waiting for its yes.
    settings_confirm: Option<settings::Confirm>,
    /// Settings changed but not yet written, and when they last changed:
    /// they are written once they have stayed the same for [`SAVE_AFTER`].
    config_pending: Option<(Config, Instant)>,
    /// The interface scale last given to egui, percent.
    zoom_applied: Option<u32>,
    /// The shortcut waiting for its new keys.
    recording: Option<Action>,
    /// While recording: the modifiers held so far, «Shift + …».
    recording_held: Option<String>,
    /// The time code turned into a field (a click on it): what is typed, and
    /// whether it was opened this frame.
    time_entry: Option<(String, bool)>,
    /// The videos of the open file's folder, in «Порядок переключения
    /// файлов»: read when a file opens and again before each switch.
    siblings: Vec<framecut_core::siblings::Sibling>,
    /// The order they were read in: read again when the setting changes.
    siblings_order: framecut_core::siblings::Order,
    /// The folder being read for them in the background (see
    /// [`App::read_siblings_later`]).
    siblings_rx: Option<mpsc::Receiver<Vec<framecut_core::siblings::Sibling>>>,
    /// What was chosen in each file opened in this run (the cut, the
    /// playhead, the tracks): coming back to a file finds it as it was left.
    kept: std::collections::HashMap<PathBuf, Kept>,
    /// A new shortcut already in use: for which action, the keys, and whose they are.
    bind_conflict: Option<(Action, KeyBind, Action)>,
    /// Which export folders were missing when last looked, and when.
    missing_dirs: Vec<bool>,
    /// The export folders are looked at again at the next frame.
    dirs_stale: bool,
    /// The folders last looked at, and the watch over them.
    dirs_paths: Vec<PathBuf>,
    dirs_watch: Option<Watch<Vec<PathBuf>, Vec<bool>>>,
    /// The last ticked folder was about to be unticked: «Выберите хотя бы одну папку».
    folder_warning: Option<Instant>,
    /// Folders the last export could not be saved to.
    copy_report: Option<CopyReport>,
    mode: Mode,
    /// Commands from later launches of the program (the Explorer menu).
    inbox: mpsc::Receiver<Command>,
    /// Files waiting to be cut after the current one.
    queue: VecDeque<PathBuf>,
    /// "Compress to N MB" from the Explorer menu.
    jobs: Jobs,
    /// The compressing list over the editor was closed by the user.
    jobs_hidden: bool,
    /// The compressing list shows its title only.
    jobs_folded: bool,
    /// When the compressing window closes by itself.
    jobs_close_at: Option<Instant>,
    /// The compact window's "Done", with the saved file, when it closes and
    /// whether the file went to the clipboard by itself.
    done_notice: Option<(PathBuf, Instant, bool)>,
    /// The full window's card about the finished file, until closed; once
    /// something is changed, the line under «Экспорт».
    done_view: Option<outcome::DoneView>,
    /// The export last started: «Повторить», and what its result says.
    again: Option<outcome::Again>,
    /// At the end of the last frame nothing else would have taken Esc.
    esc_free: bool,
    /// Esc or «Отмена» late in an export: asking whether to stop it.
    cancel_confirm: bool,
    /// A failed export's log file and the end of it, read once.
    log_view: Option<(PathBuf, String)>,
    /// «Подробности» of a failure are open.
    log_open: bool,
    /// Sources waiting for «В корзину» or «Отмена», the first one asked about.
    trash_asks: VecDeque<dialog::TrashAsk>,
    /// «Больше не спрашивать» is ticked in the question shown.
    trash_dont_ask: bool,
    /// «Спрашивать имя перед экспортом»: the window asking for the name.
    name_ask: Option<dialog::NameAsk>,
    /// The name is taken: asked before the export too.
    taken_ask: Option<dialog::TakenAsk>,
    /// «Переименовать» of the file list: the window asking for the name.
    rename_ask: Option<files::RenameAsk>,
    /// A file of the list being renamed or removed.
    file_work: Option<files::FileWork>,
    /// The export panel's «Имя файла» as shown or being typed.
    name_edit: String,
    /// What became of the last export's source, for its result card.
    trash_note: Option<String>,
    /// The compact window's next step waits for the trash question: the saved file.
    after_trash: Option<PathBuf>,
    /// The speed switch: 0.5×, 1× or 2×. Not kept: every file starts at 1×.
    speed: f64,
    /// J or L under way.
    shuttle: Option<Shuttle>,
    /// «Инфо о файле» is open.
    info_open: bool,
    /// How long the next export will take.
    time_line: TimeLine,
    /// A dialog card was drawn in the last frame.
    card_up: bool,
    settings_open: bool,
    /// Whether the Explorer menu is there; `None` until looked up.
    shell_state: Option<shellmenu::State>,
    shell_message: Option<(String, bool)>,
    /// Items of the program's old name (QuickCut) are still in the menu.
    shell_legacy: bool,
    /// The program the menu opens, when that is not this copy.
    shell_target: Option<PathBuf>,
    /// The menu opens a program that is no longer there (the folder was moved
    /// or renamed): the window offers to point it at this copy.
    menu_stale: Option<PathBuf>,
    /// «Проверить обновления».
    update: UpdateCheck,
    /// Self-update: the download, the confirmation, «Что нового».
    updater: updater::Updater,
    /// The start-up check (once in three days), until it answers.
    auto_update: Option<mpsc::Receiver<Result<update::Outcome, update::Error>>>,
    /// The compact window's size and since when it has not changed.
    size_seen: Option<([f32; 2], Instant)>,
    /// The native window, to read where it is (Windows).
    hwnd: Option<isize>,
    /// Since the window last changed modes: its place is not taken until it settles.
    mode_changed: Option<Instant>,
    /// The last input or work, or the last frame the window was not
    /// minimized in; after [`IDLE_UNLOAD`] minimized without any, the
    /// decoders and pictures in memory are let go.
    last_active: Instant,
    /// Wakes the window once when that time is up (see [`IdleTimer`]).
    idle_timer: IdleTimer,
    /// They were let go and nothing has happened since.
    unloaded: bool,
    /// The window is minimized: only [`eframe::App::logic`] runs.
    hidden: bool,
    /// What other launches asked for meanwhile, for when it is back.
    held: Vec<Command>,
    /// It was to become the list of files being compressed meanwhile.
    close_due: bool,
    /// The menu's sizes were edited and the menu is to be rewritten.
    menu_dirty: bool,
    first_frame_traced: bool,
    /// «Свой» is chosen in the limit switch: the field for any value shows.
    custom_limit: bool,
    /// «Сжать до» in the settings: a size being typed in after «+ Добавить».
    menu_draft: Option<String>,
    /// The precise frame rate is typed in rather than picked.
    custom_fps: bool,
    /// The name typed into «+» of the precise presets.
    preset_name: String,
    /// Panel sizes as dragged; written to the settings when let go.
    sizes: PanelSizes,
    /// A splitter was dragged last frame.
    splitting: bool,
    /// When the window or a panel last changed size: thumbnails wait a little.
    resized_at: Option<Instant>,
    last_window: egui::Vec2,
    /// The window's title as last sent, so it is sent only when it changes.
    title_sent: String,
    /// Least sizes for what is open, and what they were measured for.
    mins: Option<(minimums::Content, minimums::Minimums)>,
    /// The window's least size as last told to the system.
    min_sent: Option<egui::Vec2>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mut config: Config,
        mode: Mode,
        command: Command,
        inbox: mpsc::Receiver<Command>,
        migrated: bool,
    ) -> Self {
        trace!("ui: window created");
        crate::perf::log(format_args!(
            "startup: window_created at {:.0} ms",
            crate::perf::since_start() * 1000.0
        ));
        let ctx = cc.egui_ctx.clone();
        theme::apply(&ctx);
        crate::perf::log(format_args!(
            "startup: fonts_loaded at {:.0} ms (Onest, 3 weights, once)",
            crate::perf::since_start() * 1000.0
        ));
        export::set_load(config.export_low_priority, config.export_threads);
        let config_path = config::default_path();
        let tools = FfTools::locate();

        let encoders = Arc::new(Mutex::new(None));
        if let Ok(tools) = &tools {
            look_up_encoders(&ctx, tools, &encoders, false);
        }

        // The last folder, or (Settings → General) the system's Videos folder.
        let last = config
            .open_last_folder
            .then(|| {
                config
                    .browse_dir
                    .clone()
                    .or_else(|| config.open_dir.clone())
            })
            .flatten();
        let browser = Browser::new(last);
        let list_thumbs = ListThumbs::new(tools.as_ref().ok().cloned(), cache_limit(&config));
        // Unfinished files of exports that never ended (a crash, the power):
        // in the background, in the export folders.
        let dirs: Vec<PathBuf> = config.export_dirs.iter().map(|d| d.path.clone()).collect();
        process::spawn_background("leftovers", move || {
            let removed = export::remove_leftovers(&dirs);
            if removed > 0 {
                trace!("startup: {removed} unfinished files of old exports removed");
            }
        });
        // The cache of 0.4 and earlier goes, and what is over the limit; in
        // the background, after the window is up.
        if let Some(root) = crate::cache_root() {
            let limit = cache_limit(&config);
            process::spawn_background("cache upkeep", move || {
                let old = cache::remove_old_layout(&root);
                let over = cache::enforce_limit(&root, limit, None);
                crate::perf::log(format_args!(
                    "cache: {old} bytes of the old layout and {over} over the limit removed"
                ));
            });
        }
        let updater = updater::Updater::new(&mut config);
        let auto_update = background_update_check(&ctx, &config);
        let (clip_tx, clip_rx) = mpsc::channel();
        let mut app = Self {
            mode,
            inbox,
            queue: VecDeque::new(),
            jobs: Jobs::default(),
            jobs_hidden: false,
            jobs_folded: false,
            jobs_close_at: None,
            done_notice: None,
            done_view: None,
            again: None,
            esc_free: false,
            cancel_confirm: false,
            log_view: None,
            log_open: false,
            trash_asks: VecDeque::new(),
            trash_dont_ask: false,
            name_ask: None,
            taken_ask: None,
            rename_ask: None,
            file_work: None,
            name_edit: String::new(),
            trash_note: None,
            after_trash: None,
            speed: 1.0,
            shuttle: None,
            info_open: false,
            time_line: TimeLine::default(),
            card_up: false,
            settings_open: false,
            shell_state: None,
            shell_message: None,
            shell_legacy: false,
            shell_target: None,
            menu_stale: None,
            update: UpdateCheck::Idle,
            updater,
            auto_update,
            size_seen: None,
            hwnd: crate::winframe::handle(cc),
            mode_changed: None,
            last_active: Instant::now(),
            idle_timer: IdleTimer::start(&ctx, IDLE_UNLOAD),
            unloaded: false,
            hidden: false,
            held: Vec::new(),
            close_due: false,
            menu_dirty: false,
            first_frame_traced: false,
            custom_limit: false,
            menu_draft: None,
            custom_fps: false,
            preset_name: String::new(),
            sizes: PanelSizes::of(&config),
            splitting: false,
            resized_at: None,
            last_window: egui::Vec2::ZERO,
            title_sent: String::new(),
            mins: None,
            min_sent: None,
            notice: None,
            clip_tx,
            clip_rx,
            settings_query: String::new(),
            settings_shown: None,
            settings_confirm: None,
            config_pending: None,
            zoom_applied: None,
            recording: None,
            recording_held: None,
            time_entry: None,
            siblings: Vec::new(),
            siblings_rx: None,
            siblings_order: Default::default(),
            kept: std::collections::HashMap::new(),
            bind_conflict: None,
            missing_dirs: Vec::new(),
            dirs_stale: true,
            dirs_paths: Vec::new(),
            dirs_watch: None,
            folder_warning: None,
            copy_report: None,
            browser,
            list_thumbs,
            cache_used: None,
            cache_clearing: None,
            cache_limit_applied: config.cache_limit_mb,
            recent_missing: None,
            onboarding_hidden: false,
            anim_watch: anim::Watch::default(),
            system_anim: true,
            anim_front: false,
            egui_anim: None,
            browser_rect: None,
            tools,
            saved_config: config.clone(),
            config,
            config_path,
            log_dir: config::log_dir(),
            encoders,
            encoder_override: None,
            encoder_info_open: false,
            opening: None,
            openings: probecache::Openings::default(),
            probed: probecache::ProbeCache::default(),
            error: None,
            doc: None,
            player: Player::new(),
            export: ExportState::Idle,
            last_done: None,
            taskbar: Taskbar::new(cc),
        };
        app.refresh_shell_menu();
        if migrated {
            app.notice = Some((t("migrate.done").into(), true, Instant::now()));
        }
        app.handle_command(&ctx, command);
        app
    }
}

/// Traces the time from its creation to its end.
struct FrameTimer(Instant);

impl FrameTimer {
    fn start() -> Self {
        Self(Instant::now())
    }
}

impl Drop for FrameTimer {
    fn drop(&mut self) {
        trace!(
            "ui: frame while dragging {:.2} ms",
            self.0.elapsed().as_secs_f64() * 1000.0
        );
    }
}

impl eframe::App for App {
    /// The wheel over a gliding timeline goes to the timeline alone.
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(doc) = &mut self.doc {
            doc.timeline.take_wheel(ctx, input);
        }
    }

    /// Under everything, and what shows while the window is resized: the
    /// window's background, as the title bar above it (winframe.rs).
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BG.to_normalized_gamma_f32()
    }

    /// eframe calls this before every [`Self::ui`], and alone while the
    /// window is minimized: `ui` does not run then. In view everything is
    /// done there, in its order; here is what must not wait for the window:
    /// a finished export, the files being compressed, the taskbar button,
    /// another launch, closing, the end of playback, letting go of memory.
    /// Nothing may be drawn, and of the input only the window's state is new.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !anim::unseen(ctx) {
            return;
        }
        if !self.hidden {
            self.hide();
        }
        while let Ok(command) = self.inbox.try_recv() {
            self.held.push(command);
            self.bring_up(ctx);
        }
        self.poll_export(ctx);
        self.poll_clipboard();
        self.poll_file_work(ctx);
        self.poll_jobs(ctx);
        self.taskbar_upkeep(ctx);
        self.handle_close_request(ctx);
        self.close_hidden(ctx);
        self.update_playback(ctx);
        self.unload_when_idle(ctx);
        self.save_config(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.zoom_applied != Some(self.config.ui_scale) {
            self.zoom_applied = Some(self.config.ui_scale);
            ctx.set_zoom_factor(self.config.ui_scale.clamp(50, 200) as f32 / 100.0);
        }
        self.set_motion(&ctx, frame.info().cpu_usage);
        theme::set_accent(&ctx, self.config.accent, self.config.accent_timeline_only);
        // How long frames take while something is dragged (sliders, handles).
        let dragging = crate::trace::on() && ctx.input(|i| i.pointer.any_down());
        let _frame_timer = dragging.then(FrameTimer::start);
        if !self.first_frame_traced {
            self.first_frame_traced = true;
            trace!("ui: first frame");
            crate::perf::log(format_args!(
                "startup: first_frame_painted at {:.0} ms (built; the window shows it next)",
                crate::perf::since_start() * 1000.0
            ));
            // The next frame opens the sound device, with the window up.
            ctx.request_repaint();
        } else {
            self.player.open_audio();
        }
        if self.hidden {
            self.unhide(&ctx);
        }
        while let Ok(command) = self.inbox.try_recv() {
            self.handle_command(&ctx, command);
        }
        self.update_title(&ctx);
        self.player.set_hw_decode(self.config.hw_preview_decode);
        crate::perf::set_enabled(self.config.perf_log);
        export::set_load(self.config.export_low_priority, self.config.export_threads);
        // Positions are written in the open file's frames, or milliseconds.
        framecut_core::timefmt::set_clock(self.clock());
        if self.doc.is_some() && self.siblings_order != self.config.file_order {
            self.read_siblings_later(&ctx);
        }
        // Before anything is drawn, so no widget sees the keys being recorded.
        self.record_keybind(&ctx);
        self.refresh_export_dirs(&ctx);
        let window = ctx.content_rect().size();
        if window != self.last_window {
            self.last_window = window;
            self.resized_at = Some(Instant::now());
        }
        let frame_started = Instant::now();
        self.list_thumbs.poll(&ctx);
        self.poll_opening(&ctx);
        self.poll_file_work(&ctx);
        self.poll_siblings();
        self.follow_preview_quality();
        self.poll_export(&ctx);
        self.poll_clipboard();
        self.poll_jobs(&ctx);
        self.cache_upkeep();
        self.taskbar_upkeep(&ctx);
        self.handle_close_request(&ctx);
        self.update_minimums(&ctx);
        let card_shown = self.wants_card();

        match self.mode {
            Mode::Jobs => {
                egui::CentralPanel::default()
                    .frame(view::frame(
                        theme::BG,
                        theme::PAD_MINI,
                        theme::PAD_MINI,
                        theme::PAD_MINI,
                    ))
                    .show(ui, |ui| self.jobs_panel(ui));
                self.trash_dialog(&ctx);
            }
            Mode::Compact => {
                self.handle_drops(&ctx);
                self.handle_keys(&ctx);
                if let Some(doc) = &mut self.doc {
                    doc.media.thumbs.poll(&ctx);
                }
                self.menu_prompt(ui);
                self.compact(ui);
                self.export_dialogs(&ctx);
                self.update_cards(&ctx);
                self.info_window(&ctx);
                self.jobs_window(&ctx);
                self.done_notice_ui(&ctx);
                self.remember_compact_size(&ctx);
            }
            Mode::Full => {
                self.handle_drops(&ctx);
                self.handle_keys(&ctx);
                if let Some(doc) = &mut self.doc {
                    doc.media.thumbs.poll(&ctx);
                }
                self.menu_prompt(ui);
                self.full(ui);
                self.drop_dragged_row(&ctx);
                self.outcome_escape(&ctx);
                self.outcome_upkeep(&ctx);
                self.full_dialogs(&ctx);
                self.info_window(&ctx);
                self.jobs_window(&ctx);
                self.settings_window(&ctx);
                // Over the settings: the confirmation is asked from there.
                self.update_cards(&ctx);
            }
        }
        // egui keeps a dialog's hold on clicks for the frame after it was
        // last drawn: a frame more once it is gone, or the next click is lost.
        if (card_shown || self.card_up) && !self.wants_card() {
            ctx.request_repaint();
        }
        self.card_up = card_shown;
        self.note_cut();
        self.esc_free = self.nothing_takes_esc(&ctx);
        // A panic in a background thread: the window lives on; say so once.
        self.poll_auto_update(&ctx);
        self.update_upkeep(&ctx);
        if crate::crash::take_background().is_some() {
            self.notice = Some((t("error.background").into(), false, Instant::now()));
        }
        self.show_notice(&ctx);
        settings::keep_over_settings(&ctx);
        anim::pointer_on_clickables(&ctx);
        self.remember_place();
        self.unload_when_idle(&ctx);
        anim::end_frame(&ctx);
        self.list_thumbs.flush(&ctx);
        self.save_config(&ctx);
        trace!(
            "frame built in {:.1} ms; asked by {:?}",
            frame_started.elapsed().as_secs_f64() * 1000.0,
            ctx.repaint_causes()
        );

        // Background work (thumbnails, waveforms) repaints on arrival; a slow
        // timer keeps status texts fresh.
        if !anim::unseen(&ctx)
            && self
                .doc
                .as_ref()
                .is_some_and(|d| !lock(&d.media.status).is_empty())
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.player.stop();
        // Let a running export clean up its partial file before the process ends.
        if let ExportState::Running { cancel, .. } = &self.export {
            cancel.cancel();
        }
        self.jobs.cancel_all();
        match std::mem::replace(&mut self.export, ExportState::Idle) {
            ExportState::Running { thread, .. } => {
                let _ = thread.join();
            }
            // Closed without choosing: an over-the-limit result is not kept.
            ExportState::Failed(Failure {
                oversized: Some(o), ..
            }) => {
                export::discard_oversized(&o);
            }
            _ => {}
        }
        self.jobs.shut_down();
        self.doc = None;
        self.write_config();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uitest::Screen;

    fn screen() -> Screen {
        let mut s = Screen::new(egui::vec2(1600.0, 900.0), Config::default());
        s.open_video();
        s
    }

    fn picture() -> Picture {
        Picture {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        }
    }

    /// An export under way; what is sent comes from its thread.
    fn exporting(s: &mut Screen) -> mpsc::Sender<ExportMsg> {
        let (tx, rx) = mpsc::channel();
        s.app.export = ExportState::Running {
            cancel: CancelToken::new(),
            rx,
            thread: std::thread::spawn(|| {}),
            stage: Stage::Preparing,
            climb: outcome::Climb::default(),
            file: String::new(),
            mode: ExportMode::Fast,
            started: Instant::now(),
            estimate: None,
        };
        tx
    }

    #[test]
    fn a_minimized_window_lets_go_of_its_memory() {
        let mut s = screen();
        // The last frame in view had input: egui keeps it while minimized.
        s.point(egui::pos2(300.0, 300.0), false);
        std::thread::sleep(IDLE_UNLOAD);
        let doc = s.app.doc.as_mut().unwrap();
        doc.pictures.push_back((0, Seek::Exact, picture()));
        // However long nothing was done before, the time counts from here.
        s.minimized(&[]);
        assert!(!s.app.unloaded);
        std::thread::sleep(IDLE_UNLOAD);
        s.minimized(&[]);
        assert!(s.app.unloaded);
        assert!(s.app.doc.as_ref().unwrap().pictures.is_empty());
        // Back: everything as before.
        s.draw();
        assert!(!s.app.unloaded && !s.app.hidden);
    }

    #[test]
    fn a_minimized_window_that_works_keeps_its_memory() {
        let mut s = screen();
        let _export = exporting(&mut s);
        s.minimized(&[]);
        std::thread::sleep(IDLE_UNLOAD);
        s.minimized(&[]);
        assert!(!s.app.unloaded);
    }

    #[test]
    fn an_export_ends_while_the_window_is_minimized() {
        let mut s = screen();
        let tx = exporting(&mut s);
        s.minimized(&[]);
        assert!(matches!(s.app.export, ExportState::Running { .. }));
        let done = Done {
            path: "no such folder/made.mp4".into(),
            start: 0.0,
            encoder: None,
            fell_back: false,
            failed_encoder: None,
            log: PathBuf::new(),
            fit: None,
            copies: Vec::new(),
            length_ok: false,
            warning: Some("shorter".into()),
        };
        tx.send(ExportMsg::Finished(Ok(done))).unwrap();
        s.minimized(&[]);
        assert!(matches!(s.app.export, ExportState::Idle));
        assert!(s.app.last_done.is_some());
        // Its warning is there to read whenever the window comes back.
        s.draw();
        let view = s.app.done_view.as_ref().unwrap();
        assert_eq!(view.warning.as_deref(), Some("shorter"));
        assert_eq!(s.app.face(), outcome::Face::Done);
    }

    #[test]
    fn another_launch_brings_a_minimized_window_up() {
        let mut s = screen();
        assert!(
            !s.minimized(&[])
                .contains(&ViewportCommand::Minimized(false))
        );
        s.commands
            .send(Command::Quick(vec!["a.mp4".into()]))
            .unwrap();
        let sent = s.minimized(&[]);
        assert!(sent.contains(&ViewportCommand::Minimized(false)));
        assert!(sent.contains(&ViewportCommand::Focus));
        assert!(s.app.opening.is_none(), "opened once it is up");
        s.pass(Vec::new());
        assert!(s.app.held.is_empty());
        assert!(s.app.opening.is_some());
    }

    #[test]
    fn closing_a_minimized_window_keeps_the_files_being_compressed() {
        let close = [egui::ViewportEvent::Close];
        let mut s = screen();
        assert!(!s.minimized(&close).contains(&ViewportCommand::CancelClose));

        let mut s = screen();
        s.app.jobs.add(&["no such folder/big.mp4".into()], 8.0);
        let sent = s.minimized(&close);
        assert!(sent.contains(&ViewportCommand::CancelClose));
        assert!(sent.contains(&ViewportCommand::Minimized(false)));
        assert_eq!(s.app.mode, Mode::Full, "a new size only once it is up");
        s.pass(Vec::new());
        assert_eq!(s.app.mode, Mode::Jobs);
    }

    #[test]
    fn the_compact_window_closes_by_itself_while_minimized() {
        let mut s = screen();
        s.app.done_notice = Some(("made.mp4".into(), Instant::now(), false));
        assert!(s.minimized(&[]).contains(&ViewportCommand::Close));
    }

    #[test]
    fn the_idle_timer_wakes_the_window_after_every_use() {
        let ctx = egui::Context::default();
        let (tx, woken) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = tx.send(Instant::now());
        });
        let after = std::time::Duration::from_millis(60);
        let timer = IdleTimer::start(&ctx, after);
        let long = std::time::Duration::from_secs(10);
        for _ in 0..3 {
            let used = Instant::now();
            timer.active(used);
            let at = woken.recv_timeout(long).expect("woken");
            assert!(at.duration_since(used) >= after);
            // Once only, until it is used again.
            assert!(woken.recv_timeout(after * 3).is_err());
            // egui tells of a new wish only after a frame, and asks for one
            // more frame itself after each.
            for _ in 0..2 {
                let _ = ctx.run_logic(&egui::RawInput::default(), |_| {});
            }
            while woken.try_recv().is_ok() {}
        }
    }

    #[test]
    fn play_starts_in_the_cut() {
        let (sel, duration, frame) = ((10.0, 20.0), 60.0, 0.04);
        let at = |cursor: f64, how| play_start(cursor, sel, duration, frame, how, true);
        // Outside the cut, or on its end: from its start, to its end.
        for cursor in [0.0, 9.99, 20.0, 19.96, 35.0, 60.0] {
            assert_eq!(
                at(cursor, PlayStart::Auto),
                (10.0, PlayTo::CutEnd),
                "{cursor}"
            );
        }
        // Inside: on from the playhead.
        for cursor in [10.0, 12.5, 19.9] {
            assert_eq!(
                at(cursor, PlayStart::Auto),
                (cursor, PlayTo::CutEnd),
                "{cursor}"
            );
        }
        // «Всегда с «[»».
        assert_eq!(at(12.5, PlayStart::CutStart), (10.0, PlayTo::CutEnd));
        // «С текущей позиции»: through the cut to its end, past it to the file's end.
        assert_eq!(at(3.0, PlayStart::Playhead), (3.0, PlayTo::CutEnd));
        assert_eq!(at(12.5, PlayStart::Playhead), (12.5, PlayTo::CutEnd));
        assert_eq!(at(35.0, PlayStart::Playhead), (35.0, PlayTo::FileEnd));
        assert_eq!(at(60.0, PlayStart::Playhead), (10.0, PlayTo::CutEnd));
        // The cut untouched (the whole file): as before, from the playhead,
        // at the end from the start.
        let whole = |cursor: f64| {
            play_start(
                cursor,
                (0.0, duration),
                duration,
                frame,
                PlayStart::Auto,
                true,
            )
        };
        assert_eq!(whole(25.0), (25.0, PlayTo::CutEnd));
        assert_eq!(whole(60.0), (0.0, PlayTo::CutEnd));
        assert_eq!(whole(59.96), (0.0, PlayTo::CutEnd));
    }

    #[test]
    fn j_and_l_go_up_the_speed_scale() {
        assert_eq!(faster(1.0), 1.5);
        assert_eq!(faster(1.5), 2.0);
        assert_eq!(faster(2.0), 4.0);
        assert_eq!(faster(4.0), 10.0);
        assert_eq!(faster(10.0), 10.0, "10× stays");
        assert_eq!(faster(3.0), 4.0, "a typed speed goes to the next step");
    }

    #[test]
    fn a_file_comes_back_as_it_was_left_when_it_still_fits() {
        let kept = Kept {
            cursor: 12.0,
            sel: (10.0, 20.0),
            tracks: vec![
                TrackSetting {
                    volume: 0.5,
                    ..TrackSetting::default()
                };
                2
            ],
            history: history::History::new((10.0, 20.0)),
        };
        assert_eq!(kept.fitted(60.0, 2), Some(kept.clone()));
        // The tracks are not as many now: the cut stays, the tracks as new.
        let other = kept.fitted(60.0, 3).unwrap();
        assert_eq!(other.sel, (10.0, 20.0));
        assert_eq!(other.tracks, vec![TrackSetting::default(); 3]);
        // The file got shorter than the cut: opened as new.
        assert_eq!(kept.fitted(15.0, 2), None);
        // Shorter, but the cut still fits: the changes stay only when each
        // of them does.
        let mut steps = history::History::new((0.0, 60.0));
        steps.note((10.0, 20.0));
        let kept = Kept {
            history: steps.clone(),
            ..kept
        };
        assert_eq!(kept.fitted(60.0, 2).unwrap().history, steps);
        let shorter = kept.fitted(30.0, 2).unwrap();
        assert_eq!(shorter.history, history::History::new((10.0, 20.0)));
    }

    #[test]
    fn the_whole_file_plays_with_the_selection_off() {
        let (sel, duration, frame) = ((10.0, 20.0), 60.0, 0.04);
        let at = |cursor: f64| play_start(cursor, sel, duration, frame, PlayStart::Auto, false);
        assert_eq!(at(3.0), (3.0, PlayTo::FileEnd));
        assert_eq!(at(15.0), (15.0, PlayTo::FileEnd));
        assert_eq!(at(35.0), (35.0, PlayTo::FileEnd));
        assert_eq!(
            at(60.0),
            (0.0, PlayTo::FileEnd),
            "at the end: from the start"
        );
    }

    #[test]
    fn playback_moved_while_playing_stops_at_the_end_of_the_cut_only_from_before_it() {
        let (sel, frame) = ((10.0, 20.0), 0.04);
        // Before the cut: plays into it, stops at its end.
        assert_eq!(resume_to(3.0, sel, frame, true), PlayTo::CutEnd);
        // Inside it: on to its end.
        assert_eq!(resume_to(15.0, sel, frame, true), PlayTo::CutEnd);
        // On its end or past it: nothing in the way.
        assert_eq!(resume_to(20.0, sel, frame, true), PlayTo::FileEnd);
        assert_eq!(resume_to(35.0, sel, frame, true), PlayTo::FileEnd);
        // The whole file plays: never stopped at the cut.
        assert_eq!(resume_to(15.0, sel, frame, false), PlayTo::FileEnd);
    }

    #[test]
    fn a_dragged_file_is_told_video_or_not() {
        let over = |paths: &[Option<&str>]| {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                hovered_files: paths
                    .iter()
                    .map(|p| egui::HoveredFile {
                        path: p.map(PathBuf::from),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            };
            let mut seen = None;
            let mut out = ctx.run_ui(input, |ui| seen = Some(dragged_over(ui.ctx())));
            // The font atlas of the first frame: no painter takes it here.
            out.textures_delta.clear();
            seen.unwrap()
        };
        assert_eq!(over(&[]), None);
        assert_eq!(over(&[Some(r"D:\клипы\Финал.MKV")]), Some(true));
        assert_eq!(over(&[Some(r"D:\клипы\заметки.txt")]), Some(false));
        assert_eq!(
            over(&[Some(r"D:\клипы\обложка.png"), Some(r"D:\клипы\игра.mp4")]),
            Some(true)
        );
        // The system did not say which file: let it come, the drop decides.
        assert_eq!(over(&[None]), Some(true));
    }

    #[test]
    fn side_panels_give_way_to_the_picture() {
        let mins = minimums::Minimums {
            left_w: 220.0,
            right_w: 380.0,
            center_w: 560.0,
            bar_w: 900.0,
            full: egui::vec2(900.0, 600.0),
            compact: egui::vec2(600.0, 440.0),
        };
        let wide = PanelSizes {
            left_w: 480.0,
            right_w: 480.0,
            bottom_h: 60.0,
            timeline_h: None,
        };
        assert_eq!(wide.side_widths(2560.0, &mins), (480.0, 480.0));
        // 1400 wide: the middle keeps 560 with its margins (the panels' gaps
        // and edges stand for them, 8 less on each side), both panels give up
        // the same share of what they have above their content.
        assert_eq!(wide.side_widths(1400.0, &mins), (405.0, 451.0));
        let narrow = PanelSizes {
            left_w: 100.0,
            right_w: 100.0,
            ..wide
        };
        assert_eq!(
            narrow.side_widths(900.0, &mins),
            (220.0, 380.0),
            "never below what the content needs"
        );
        let broken = PanelSizes {
            left_w: f32::NAN,
            right_w: 9000.0,
            ..wide
        };
        assert_eq!(broken.side_widths(2560.0, &mins), (280.0, 520.0));
        // The export panel alone.
        assert_eq!(wide.right_alone(1000.0, &mins), 448.0);
        assert_eq!(wide.right_alone(900.0, &mins), 380.0);
    }

    #[test]
    fn long_paths_lose_their_middle() {
        let fits = |n: usize| move |t: &str| t.chars().count() <= n;
        let p = Path::new(r"D:\Видео\Нарезки\2026\Valorant\Clips");
        assert_eq!(
            short_path(p, fits(100)),
            r"D:\Видео\Нарезки\2026\Valorant\Clips"
        );
        assert_eq!(short_path(p, fits(20)), r"D:\…\Valorant\Clips");
        assert_eq!(short_path(p, fits(10)), r"D:\…\Clips");
        let cut = short_path(Path::new(r"D:\Очень длинное имя папки"), fits(12));
        assert!(
            cut.starts_with(r"D:\") && cut.contains('…') && cut.chars().count() <= 12,
            "{cut}"
        );
        assert!(cut.ends_with("пки"), "{cut}");
        assert_eq!(
            short_path(Path::new(r"\\nas\share\video\clips"), fits(16)),
            r"\\nas\…\clips"
        );
    }

    #[test]
    fn folder_counts_in_both_languages() {
        i18n::scoped(i18n::Lang::Ru, || {
            assert_eq!(folders(1), "1 папка");
            assert_eq!(folders(2), "2 папки");
            assert_eq!(folders(5), "5 папок");
            assert_eq!(folders(12), "12 папок");
            assert_eq!(folders(22), "22 папки");
            assert_eq!(into_folders(1), "в 1 папку");
            assert_eq!(into_folders(3), "в 3 папки");
            assert_eq!(of_folders(3), "из 3 папок");
            assert_eq!(of_folders(21), "из 21 папки");
        });
        i18n::scoped(i18n::Lang::En, || {
            assert_eq!(folders(1), "1 folder");
            assert_eq!(folders(12), "12 folders");
            assert_eq!(into_folders(3), "to 3 folders");
            assert_eq!(of_folders(21), "of 21 folders");
        });
    }

    #[test]
    fn the_title_is_the_name_with_the_open_dialog() {
        i18n::scoped(i18n::Lang::Ru, || {
            assert_eq!(title_with(None), "FrameCut");
            assert_eq!(
                title_with(Some(t("settings.title"))),
                "FrameCut — Настройки"
            );
            assert_eq!(title_with(Some(t("info.title"))), "FrameCut — Инфо о файле");
        });
        i18n::scoped(i18n::Lang::En, || {
            assert_eq!(title_with(Some(t("settings.title"))), "FrameCut — Settings");
            assert_eq!(title_with(Some(t("info.title"))), "FrameCut — File info");
        });
    }

    #[test]
    fn a_report_only_when_a_folder_failed() {
        let ok = Copied {
            dir: "B".into(),
            result: Ok("B\\x.mp4".into()),
        };
        assert!(CopyReport::of(std::slice::from_ref(&ok)).is_none());
        let bad = Copied {
            dir: "C".into(),
            result: Err("Нет прав на запись в папку.".into()),
        };
        let r = CopyReport::of(&[ok, bad]).unwrap();
        assert_eq!((r.saved, r.total), (2, 3));
        assert_eq!(
            r.failed,
            [(
                PathBuf::from("C"),
                "Нет прав на запись в папку.".to_string()
            )]
        );
    }
}
