//! The main window: the editor with its optional side panels, the compact
//! window and the compressing list. Drawing is split into `view` (the editor),
//! `panels` (side panels) and `compact` (the compact window).

mod compact;
mod dialog;
mod empty;
mod files;
#[cfg(test)]
mod fits;
mod info;
mod minimums;
mod outcome;
mod panels;
mod settings;
#[cfg(test)]
mod uitest;
pub(crate) mod updater;
mod view;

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

/// How long the playhead must rest while the mouse still holds it before
/// the exact frame is decoded instead of the nearest keyframe.
const SCRUB_REST: std::time::Duration = std::time::Duration::from_millis(200);
/// Decoded pictures kept for going back and forth, at most this much memory.
const PREVIEW_CACHE_BYTES: usize = 256 * 1024 * 1024;
/// A new preview size is taken once the panel stays that size this long.
const PREVIEW_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);
/// After this long minimized without input or work, what can be made again is let go.
const IDLE_UNLOAD: std::time::Duration = if cfg!(test) {
    std::time::Duration::from_millis(300)
} else {
    std::time::Duration::from_secs(5 * 60)
};

/// A thread that wakes the window once, some time ([`IDLE_UNLOAD`]) after the
/// last input (or since it was minimized), so that it can let go of what it
/// holds. The window itself asks for no frames while idle; the thread sleeps
/// until then, and after waking it until the window is used again.
struct IdleTimer {
    shared: Arc<(Mutex<LastUse>, std::sync::Condvar)>,
}

struct LastUse {
    at: Instant,
    /// The window was woken for it.
    woken: bool,
}

impl IdleTimer {
    fn start(ctx: &egui::Context, after: std::time::Duration) -> Self {
        let last = LastUse {
            at: Instant::now(),
            woken: false,
        };
        let shared = Arc::new((Mutex::new(last), std::sync::Condvar::new()));
        let (state, ctx) = (Arc::downgrade(&shared), ctx.clone());
        let _ = std::thread::Builder::new()
            .name("idle timer".into())
            .spawn(move || {
                // Ends with the window: the timer is dropped with the app.
                while let Some(shared) = state.upgrade() {
                    let (last, wake) = &*shared;
                    // Held from the look at it to the wait, so that no use of
                    // the window in between is missed.
                    let mut last = lock(last);
                    if last.woken {
                        // Woken already: sleep until the window is used again.
                        let _ = wake.wait_timeout(last, std::time::Duration::from_secs(3600));
                        continue;
                    }
                    let left = after.saturating_sub(last.at.elapsed());
                    if !left.is_zero() {
                        let _ = wake.wait_timeout(last, left);
                        continue;
                    }
                    last.woken = true;
                    drop(last);
                    ctx.request_repaint();
                }
            });
        Self { shared }
    }

    /// Input or work at `at`: the time counts from there.
    fn active(&self, at: Instant) {
        let was_woken = {
            let mut last = lock(&self.shared.0);
            last.at = at;
            std::mem::replace(&mut last.woken, false)
        };
        // Otherwise it wakes up by itself in time.
        if was_woken {
            self.shared.1.notify_all();
        }
    }
}
const PREVIEW_CACHE: usize = 12;
/// Least sizes of the windows until the first frame measures their content
/// (see [`minimums`]).
pub const COMPACT_MIN: [f32; 2] = [600.0, 440.0];
pub const FULL_MIN: [f32; 2] = [960.0, 600.0];
/// The compressing list cannot get smaller than this.
const JOBS_MIN: [f32; 2] = [360.0, 160.0];

fn ms(t: f64) -> i64 {
    (t * 1000.0).round() as i64
}

/// The open file and what the user did with it.
struct Doc {
    media: Media,
    tracks: Vec<TrackSetting>,
    cursor: f64,
    sel: (f64, f64),
    timeline: Timeline,
    /// Show this time instead of the cursor (a handle was moved).
    override_time: Option<f64>,
    scrubbing: bool,
    texture: Option<TextureHandle>,
    shown: Option<(i64, Seek)>,
    requested: Option<(i64, Seek)>,
    pictures: VecDeque<(i64, Seek, Picture)>,
    still_size: (u32, u32),
    /// The size the preview asks for now, and since when; `still_size`
    /// follows once it settles (see [`PREVIEW_SETTLE`]).
    size_wanted: Option<((u32, u32), Instant)>,
    /// Where Play would start (the cursor, or outside the cut its start) and
    /// since when; playback is prepared there once it has stayed a moment.
    settled: player::Settle,
    /// Where the playback under way stops.
    play_to: PlayTo,
    /// Playing backward (J) at this speed: stills, no sound.
    reverse: Option<f64>,
    /// Playback was under way when the playhead was moved: it goes on from
    /// the new place once the playhead has rested since this moment (and the
    /// mouse is let go), see [`RESUME_AFTER`].
    resume: Option<Instant>,
    /// Where the playhead last stopped while dragged, and since when: after
    /// [`SCRUB_REST`] there the exact frame is decoded.
    rest: (i64, Instant),
    /// «Качество предпросмотра» the pictures kept were decoded with.
    quality: config::PreviewQuality,
    /// Where «Авто» stands while playing.
    auto: preview::AutoQuality,
}

/// What is kept of a file left for another one in this run.
#[derive(Clone, Debug, PartialEq)]
struct Kept {
    cursor: f64,
    sel: (f64, f64),
    tracks: Vec<TrackSetting>,
}

impl Kept {
    /// What `doc` has chosen.
    fn of(doc: &Doc) -> Self {
        Kept {
            cursor: doc.cursor,
            sel: doc.sel,
            tracks: doc.tracks.clone(),
        }
    }

    /// Put back in a file `duration` long with `tracks` audio tracks: the cut
    /// and the playhead within it, the tracks when they are still as many.
    /// `None` when it no longer fits (the file was changed meanwhile).
    fn fitted(&self, duration: f64, tracks: usize) -> Option<Kept> {
        let (a, b) = self.sel;
        if !(0.0..=duration + 1e-6).contains(&a) || b > duration + 1e-6 || b <= a {
            return None;
        }
        Some(Kept {
            cursor: self.cursor.clamp(0.0, duration),
            sel: (a, b.min(duration)),
            tracks: if self.tracks.len() == tracks {
                self.tracks.clone()
            } else {
                vec![TrackSetting::default(); tracks]
            },
        })
    }
}

/// How long the playhead rests after a move before playback goes on there:
/// holding ← or dragging only shows pictures, without sound.
const RESUME_AFTER: std::time::Duration = std::time::Duration::from_millis(120);

/// Backward at 1× the stills are this far apart (beyond that, keyframes).
const REVERSE_GRID: f64 = 0.25;

/// J or L pressed: which way, how fast, and when the cursor last moved.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shuttle {
    forward: bool,
    speed: f64,
    last: Instant,
}

/// The next speed of L or J: the next step of the speed scale
/// (1×, 1,5×, 2×, 4×, 10×), and 10× stays.
fn faster(speed: f64) -> f64 {
    framecut_core::speed::step_up(speed)
}

/// Where playback stops (or goes round with «Цикл»).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PlayTo {
    /// At the end of the cut.
    CutEnd,
    /// At the end of the file: started past the cut with «С текущей позиции».
    FileEnd,
}

/// Where Play starts, and where it stops. «Цикл» always goes round to the
/// cut's start. On the cut's end (where playback stops) or on its last frame
/// counts as outside it, as the file's end always did. With «Воспроизводить
/// выделенную область» off (`selection` false) the whole file plays: from the
/// playhead to the file's end, at the end from the start.
fn play_start(
    cursor: f64,
    sel: (f64, f64),
    duration: f64,
    frame: f64,
    how: PlayStart,
    selection: bool,
) -> (f64, PlayTo) {
    if !selection {
        let from = if cursor < duration - frame - 1e-6 {
            cursor
        } else {
            0.0
        };
        return (from, PlayTo::FileEnd);
    }
    let before_end = cursor < sel.1 - frame - 1e-6;
    let inside = cursor >= sel.0 - 1e-6 && before_end;
    match how {
        PlayStart::Auto if inside => (cursor, PlayTo::CutEnd),
        PlayStart::Auto | PlayStart::CutStart => (sel.0, PlayTo::CutEnd),
        // Before the cut or in it: on through it, to its end.
        PlayStart::Playhead if before_end => (cursor, PlayTo::CutEnd),
        // Past it: on to the file's end; at the file's end, the cut again.
        PlayStart::Playhead if cursor < duration - frame - 1e-6 => (cursor, PlayTo::FileEnd),
        PlayStart::Playhead => (sel.0, PlayTo::CutEnd),
    }
}

/// Where playback stops when it goes on from `t` after the playhead was
/// moved while playing: before the cut's end it plays into the cut and stops
/// at its end; past it (or with the whole file played) on to the file's end,
/// with nothing in the way.
fn resume_to(t: f64, sel: (f64, f64), frame: f64, selection: bool) -> PlayTo {
    if selection && t < sel.1 - frame - 1e-6 {
        PlayTo::CutEnd
    } else {
        PlayTo::FileEnd
    }
}

impl Doc {
    /// The preview is `wanted` pixels now. The first size is taken at once;
    /// later ones once the panel has stayed that size for [`PREVIEW_SETTLE`],
    /// and then the picture at the cursor is decoded again at that size.
    fn resize_preview(&mut self, ctx: &egui::Context, wanted: (u32, u32), playing: bool) {
        if wanted == self.still_size {
            self.size_wanted = None;
            return;
        }
        if self.still_size == (0, 0) {
            self.still_size = wanted;
            return;
        }
        match self.size_wanted {
            Some((size, since)) if size == wanted => {
                let left = PREVIEW_SETTLE.saturating_sub(since.elapsed());
                if !left.is_zero() {
                    ctx.request_repaint_after(left);
                    return;
                }
            }
            _ => {
                self.size_wanted = Some((wanted, Instant::now()));
                ctx.request_repaint_after(PREVIEW_SETTLE);
                return;
            }
        }
        self.still_size = wanted;
        self.size_wanted = None;
        // The pictures kept are of the old size: the one at the cursor is
        // made again (while playing, the next playback takes the new size).
        self.pictures.clear();
        if !playing {
            self.requested = None;
            self.shown = None;
        }
    }

    /// The preview area in the screen's pixels, as far as it is known.
    fn area(&self) -> (u32, u32) {
        if self.still_size == (0, 0) {
            (1920, 1920)
        } else {
            self.still_size
        }
    }

    /// How pictures are decoded while playing: see [`preview::play_out`].
    fn play_out(&self) -> decode::Out {
        preview::play_out(self.quality, self.auto.step, &self.media.info, self.area())
    }

    /// How the picture on pause is decoded: see [`preview::still_out`].
    fn still_out(&self) -> decode::Out {
        preview::still_out(self.quality, &self.media.info, self.area())
    }

    /// Where the playback under way stops, and with «Цикл» where it goes on
    /// from: the cut's start, or the file's when the whole file plays.
    fn bounds(&self, looping: bool, selection: bool) -> Bounds {
        Bounds {
            until: match self.play_to {
                PlayTo::CutEnd => self.sel.1,
                PlayTo::FileEnd => self.media.info.duration,
            },
            again: looping.then_some(if selection { self.sel.0 } else { 0.0 }),
        }
    }

    fn gains(&self) -> Vec<f32> {
        self.tracks
            .iter()
            .map(|t| if t.enabled { t.volume } else { 0.0 })
            .collect()
    }

    fn show_picture(&mut self, ctx: &egui::Context, picture: &Picture) {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [picture.width as usize, picture.height as usize],
            &picture.rgba,
        );
        match &mut self.texture {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("preview", image, TextureOptions::LINEAR)),
        }
    }
}

/// A file chosen and being probed.
struct Opening {
    path: PathBuf,
    /// The answer with the number of the file it is about (see
    /// [`probecache::Openings`]): one about another file is dropped.
    rx: mpsc::Receiver<(u64, anyhow::Result<MediaInfo>)>,
    /// When it was chosen: the performance log counts from here.
    requested: Instant,
    /// Its version on disk, to keep ffprobe's answer for this run.
    key: Option<probecache::FileKey>,
}

enum ExportState {
    Idle,
    Running {
        cancel: CancelToken,
        rx: mpsc::Receiver<ExportMsg>,
        thread: JoinHandle<()>,
        stage: Stage,
        /// The share of its bar in the full window.
        climb: outcome::Climb,
        file: String,
        mode: ExportMode,
        /// When it started and how long it was thought to take.
        started: Instant,
        estimate: Option<timing::Estimate>,
    },
    Failed(Failure),
}

/// «Около 40 с»: recomputed once the settings have rested a moment.
#[derive(Default)]
struct TimeLine {
    /// What it was last computed from, and since when that is so.
    job: Option<timing::Job>,
    since: Option<Instant>,
    shown: Option<timing::Estimate>,
}

/// Settings changing this quickly (a slider dragged) do not recompute the time.
const TIME_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

/// What is being dragged over the window, if anything: `Some(true)` for
/// a video (or a row of the file list), `Some(false)` for any other file.
fn dragged_over(ctx: &egui::Context) -> Option<bool> {
    if egui::DragAndDrop::has_payload_of_type::<DraggedVideo>(ctx) {
        return Some(true);
    }
    ctx.input(|i| {
        let files = &i.raw.hovered_files;
        // No path known (not every system tells): taken for a video.
        (!files.is_empty()).then(|| {
            files
                .iter()
                .any(|f| f.path.as_deref().is_none_or(browse::is_video))
        })
    })
}

/// The name of a file, without its folder.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// "9,7" in Russian, "9.7" in English.
fn mb_text(bytes: u64) -> String {
    i18n::decimal(bytes as f64 / sizefit::MB, 1)
}

/// "18,4 МБ", "0,35 МБ", "245 МБ", "1,8 ГБ" (in English "18.4 MB").
fn size_text(bytes: u64) -> String {
    i18n::size(bytes)
}

/// "40:12": a length without milliseconds.
fn short_time(seconds: f64) -> String {
    tick_label(seconds, 1.0)
}

/// "18,7 с" ("18.7 s").
fn seconds_text(seconds: f64) -> String {
    i18n::seconds(seconds)
}

/// «Выбрано»: "12,3 с (295 кадров)", or "12,3 с" in milliseconds.
fn length_text(seconds: f64) -> String {
    framecut_core::timefmt::length_text(seconds)
}

/// The longest texts «Выбрано» can show for a file of `duration` seconds
/// with frames of `frame`,
/// with the number of frames and without. All digits are drawn as wide, so
/// only how many there are and the word's form matter: the last 21 numbers
/// have every form with the most digits.
fn longest_chosen(duration: f64, frame: f64) -> (Vec<String>, String) {
    let with_frames = (0..=20)
        .map(|k| (duration - f64::from(k) * frame).max(0.0))
        .map(|s| chosen_text(s, true))
        .collect();
    (with_frames, chosen_text(duration, false))
}

/// Width of «Выбрано …» with the number of frames and without, whatever is
/// chosen in a file of `duration` seconds.
fn chosen_widths(ui: &Ui, duration: f64, frame: f64) -> [f32; 2] {
    let width = |t: &String| widgets::tabular_width(ui, t, theme::font(theme::SIZE_BODY));
    let (with_frames, bare) = longest_chosen(duration, frame);
    let bare = width(&bare).ceil();
    let full = with_frames.iter().map(width).fold(bare, f32::max).ceil();
    [full, bare]
}

/// «Выбрано 43,9 с (2633 кадра)», or without the frames.
fn chosen_text(seconds: f64, frames: bool) -> String {
    let time = if frames {
        length_text(seconds)
    } else {
        seconds_text(seconds)
    };
    tr!("view.selected", time = time)
}

/// «Проверить обновления»: not asked yet, the request on its way, or its answer.
enum UpdateCheck {
    Idle,
    Running(mpsc::Receiver<Result<update::Outcome, update::Error>>),
    Done(Result<update::Outcome, update::Error>),
}

/// The background update check, when it is due: one request to GitHub, the
/// same as «Проверить обновления» sends. `None` when switched off, not due
/// or no repository is set.
fn background_update_check(
    ctx: &egui::Context,
    config: &Config,
) -> Option<mpsc::Receiver<Result<update::Outcome, update::Error>>> {
    if !update::due(
        config.check_updates,
        config.update_checked,
        update::now_secs(),
    ) {
        return None;
    }
    let repository = update::repository()?;
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    process::spawn_background("update check", move || {
        let _ = tx.send(update::check(&repository, env!("CARGO_PKG_VERSION")));
        ctx.request_repaint();
    });
    Some(rx)
}

/// Whether two paths name the same program file (they may differ in case or form).
fn same_program(a: &Path, b: &Path) -> bool {
    a == b
        || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// The expected size: "≈ 18,4 МБ", a remark ("уточняется…", "приблизительно")
/// and what it is based on.
fn estimate_text(e: Option<&Estimate>, refining: bool) -> (String, &'static str, String) {
    let Some(e) = e else {
        return (
            t("estimate.unknown").into(),
            "",
            t("estimate.unknown_hint").into(),
        );
    };
    let size = format!("≈ {}", size_text(e.bytes));
    match e.accuracy {
        Accuracy::Packets => (size, "", tr!("estimate.packets", start = timecode(e.start))),
        Accuracy::Average if refining => (
            size,
            t("estimate.refining"),
            t("estimate.refining_hint").into(),
        ),
        Accuracy::Average => (size, "", t("estimate.average").into()),
        Accuracy::Target => (size, "", t("size.fit_mode_hint").into()),
        Accuracy::Bitrate => (size, "", t("estimate.bitrate").into()),
        Accuracy::Rough => (size, t("estimate.rough"), t("estimate.rough_hint").into()),
    }
}

/// The size line under the timeline and in the export panel.
struct SizeStatus {
    /// The green dot: the file fits the limit.
    fits: bool,
    /// "≈ 18,4 МБ".
    size: String,
    /// Muted, before the limit: "· влезает в".
    before: String,
    /// The limit, "25 МБ"; a click on it changes the limit. `None` when the
    /// limit is not shown.
    limit: Option<String>,
    /// Muted, after the limit: " на 3,4 МБ", "· уточняется…".
    after: String,
    hover: String,
    /// Expected size / limit, for the bar in the export panel.
    used: Option<f64>,
    /// Bytes left under the limit; negative over it.
    spare: Option<f64>,
    /// "Подогнать под лимит": shown with `Ok`, disabled with the reason in `Err`.
    fit_link: Option<Result<(), String>>,
    /// Bitrate, size and frame rate of "fit to size".
    plan: Option<String>,
    /// What was lowered for it: «Частота снижена до 30 к/с.»
    plan_notes: String,
    /// Said under the size: a fragment not even "fit to size" can help.
    warning: Option<String>,
    can_export: bool,
    /// About the codec, whatever is cut: AV1 that takes long or cannot be
    /// encoded here. The others come and go with the cut (`warning`).
    codec_warning: Option<String>,
}

/// "20", "50", "100": the presets of the limit switch.
fn limit_labels() -> Vec<String> {
    PRESETS
        .iter()
        .map(|p| export::format_mb(p.limit_mb))
        .collect()
}

/// «FrameCut», or «FrameCut — Настройки» with the dialog `dialog` open.
fn title_with(dialog: Option<&str>) -> String {
    match dialog {
        Some(name) => tr!("window.title_with", app = APP_NAME, name = name),
        None => APP_NAME.to_string(),
    }
}

/// Cells of the limit switch: the presets with their captions, and «Свой».
fn limit_tabs(labels: &[String]) -> Vec<widgets::Tab<'_>> {
    let mut tabs: Vec<widgets::Tab> = PRESETS
        .iter()
        .zip(labels)
        .map(|(p, label)| widgets::Tab {
            label,
            caption: p.label,
            hint: "",
        })
        .collect();
    tabs.push(widgets::Tab::new(t("limit.custom"), t("limit.custom_hint")));
    tabs
}

/// The limit switch: the presets and «Свой»; «Свой» shows a field for any
/// value. A limit that is no preset (an older version's 10 or 25) is «Свой».
fn limit_switch(ui: &mut Ui, config: &mut Config, custom: &mut bool, width: f32, height: f32) {
    let labels = limit_labels();
    let tabs = limit_tabs(&labels);
    let current = config::preset_of(config.size_limit_mb);
    let mut k = if *custom { None } else { current }.unwrap_or(PRESETS.len());
    if widgets::segmented(ui, &mut k, &tabs, Some(width), height).changed() {
        if k < PRESETS.len() {
            config.size_limit_mb = PRESETS[k].limit_mb;
            *custom = false;
        } else {
            *custom = true;
        }
    }
    if *custom || current.is_none() {
        ui.horizontal(|ui| {
            widgets::text(
                ui,
                t("limit.custom_label"),
                theme::font(theme::SIZE_CAPTION),
                theme::MUTED,
            );
            let number = widgets::Number {
                min: 0.1,
                max: 100_000.0,
                decimals: 1,
                step: 1.0,
                suffix: t("unit.mb_suffix").trim(),
            };
            widgets::number_field(ui, "custom-limit", &mut config.size_limit_mb, 110.0, number)
                .on_hover_text(t("limit.custom_field_hint"));
        });
    }
}

/// "D:\…\Clips": a path that fits, losing the folders in its middle first,
/// then the middle of its last name.
pub(crate) fn short_path(path: &Path, fits: impl Fn(&str) -> bool) -> String {
    let full = path.display().to_string();
    if fits(&full) {
        return full;
    }
    let parts: Vec<&str> = full.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    let Some((last, _)) = parts.split_last() else {
        return full;
    };
    let head = if full.starts_with("\\\\") {
        format!("\\\\{}", parts[0])
    } else {
        parts[0].to_string()
    };
    let mut candidate = full.clone();
    if parts.len() > 2 {
        for keep in (1..parts.len() - 1).rev() {
            candidate = format!("{head}\\…\\{}", parts[parts.len() - keep..].join("\\"));
            if fits(&candidate) {
                return candidate;
            }
        }
    }
    // The last name itself is too long: cut its middle.
    let prefix = if parts.len() > 2 {
        format!("{head}\\…\\")
    } else if parts.len() == 2 {
        format!("{head}\\")
    } else {
        String::new()
    };
    let chars: Vec<char> = last.chars().collect();
    for keep in (2..chars.len()).rev() {
        let front: String = chars[..keep.div_ceil(2)].iter().collect();
        let back: String = chars[chars.len() - keep / 2..].iter().collect();
        candidate = format!("{prefix}{front}…{back}");
        if fits(&candidate) {
            return candidate;
        }
    }
    candidate
}

/// "1 папка", "2 папки", "5 папок" ("1 folder", "2 folders").
fn folders(n: usize) -> String {
    trn!("unit.folders", n as u64, count = n)
}

/// How often the export folders are looked at again.
const DIRS_RECHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// "в 1 папку", "в 3 папки", "в 5 папок" ("to 3 folders").
fn into_folders(n: usize) -> String {
    trn!("unit.into_folders", n as u64, count = n)
}

/// "из 1 папки", "из 3 папок" ("of 3 folders").
fn of_folders(n: usize) -> String {
    trn!("unit.of_folders", n as u64, count = n)
}

/// An export whose copies did not all reach their folders.
struct CopyReport {
    saved: usize,
    total: usize,
    failed: Vec<(PathBuf, String)>,
}

impl CopyReport {
    /// `None` when every folder got the file.
    fn of(copies: &[Copied]) -> Option<Self> {
        let failed: Vec<(PathBuf, String)> = copies
            .iter()
            .filter_map(|c| c.result.as_ref().err().map(|e| (c.dir.clone(), e.clone())))
            .collect();
        let total = 1 + copies.len();
        (!failed.is_empty()).then(|| Self {
            saved: total - failed.len(),
            total,
            failed,
        })
    }
}

/// Who asked for a copy to the clipboard, so who says that it worked.
#[derive(Clone, Copy, PartialEq)]
enum Copy {
    /// A notice says so.
    Notice,
    /// «Копировать» of the finished export's card turns to «Скопировано».
    Card,
}

enum ExportMsg {
    Stage(Stage),
    Finished(Result<Done, Failure>),
}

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

/// Sizes of the editor's panels while they are dragged.
#[derive(Clone, Copy, PartialEq, Debug)]
struct PanelSizes {
    left_w: f32,
    right_w: f32,
    bottom_h: f32,
    timeline_h: Option<f32>,
}

impl PanelSizes {
    fn of(config: &Config) -> Self {
        Self {
            left_w: config.panel_left_w,
            right_w: config.panel_right_w,
            bottom_h: config.bottom_h,
            timeline_h: config.timeline_h,
        }
    }

    /// Widths of both side panels in a window `window_w` wide: what was set,
    /// but narrower when the middle would get less than its minimum, never
    /// under what their content needs. The set widths stay for a wider window.
    fn side_widths(&self, window_w: f32, mins: &minimums::Minimums) -> (f32, f32) {
        let (ls, rs) = (mins.left_span(), mins.right_span());
        let (l, r) = (ls.clamp(self.left_w), rs.clamp(self.right_w));
        let room = (window_w - mins.beside(true, true)).max(ls.min + rs.min);
        if l + r <= room {
            return (l, r);
        }
        // Each gives up the same share of what it has above its minimum.
        let (sl, sr) = (l - ls.min, r - rs.min);
        let k = ((l + r - room) / (sl + sr)).min(1.0);
        ((l - sl * k).round(), (r - sr * k).round())
    }

    /// Width of the export panel shown without the left one.
    fn right_alone(&self, window_w: f32, mins: &minimums::Minimums) -> f32 {
        let rs = mins.right_span();
        rs.clamp(self.right_w)
            .min((window_w - mins.beside(false, true)).max(rs.min))
            .round()
    }
}

/// Thumbnails are asked for once sizes stop changing for this long.
const RESIZE_SETTLE: std::time::Duration = std::time::Duration::from_millis(200);
/// Settings are written once they have not changed for this long.
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_millis(400);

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
        if let Some(root) = config::cache_root() {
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

    /// At start: menu sizes edited by another run follow silently; a menu that
    /// opens a program which is no longer there (the folder was moved or
    /// renamed) is offered to be pointed here. A menu of another copy that
    /// still exists is left alone.
    fn refresh_shell_menu(&mut self) {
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

    fn look_up_shell_menu(&mut self, exe: &Path) {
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
    fn change_shell_menu(&mut self, add: bool) -> Result<String, String> {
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

    /// Switches the interface to `lang` at once and keeps the choice. Explorer's
    /// menu, when it opens this copy, is written again in the new language;
    /// the least window sizes are measured anew on the next frame (their
    /// content names the language).
    pub(crate) fn set_language(&mut self, lang: i18n::Lang) {
        if self.config.language == Some(lang) && i18n::current() == lang {
            return;
        }
        i18n::set(lang);
        self.config.language = Some(lang);
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let ours =
            shellmenu::registered_exe(shellmenu::CLASSES).is_some_and(|t| same_program(&t, &exe));
        if ours
            && let Err(e) =
                shellmenu::register(shellmenu::CLASSES, &exe, &config::menu_sizes(&self.config))
        {
            self.notice = Some((e, false, Instant::now()));
        }
        self.look_up_shell_menu(&exe);
    }

    /// The offer to point a stale menu at this copy, over the window.
    fn menu_prompt(&mut self, ui: &mut Ui) {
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
                    .inner_margin(egui::Margin::symmetric(pad as i8, 8)),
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
                    ui.add_space(8.0);
                    if widgets::link(ui, t("menu.update_items"), true)
                        .on_hover_text(t("menu.update_items_hint"))
                        .clicked()
                    {
                        choice = Some(Some(true));
                    }
                    if widgets::link(ui, t("menu.remove"), false).clicked() {
                        choice = Some(Some(false));
                    }
                    if widgets::link(ui, t("menu.not_now"), false).clicked() {
                        choice = Some(None);
                    }
                });
                let r = ui.max_rect();
                theme::hline(ui.painter(), r.x_range(), r.bottom() + 8.0, theme::LINE);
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

    /// What a launch asked for: the first one's command line, or a later one's.
    fn handle_command(&mut self, ctx: &egui::Context, command: Command) {
        trace!("ui: command {command:?}");
        match command {
            Command::Focus => {}
            Command::Open(paths) => {
                self.set_mode(ctx, Mode::Full);
                self.take_files(ctx, paths, true);
            }
            Command::Quick(paths) => {
                if self.mode == Mode::Jobs {
                    self.set_mode(ctx, Mode::Compact);
                }
                // In the editor a file opens at once, as when dropped; in the
                // compact window the one being cut is finished first.
                let now = self.mode == Mode::Full || !self.has_file();
                self.take_files(ctx, paths, now);
            }
            Command::Compress { limit_mb, paths } => {
                self.jobs.add(&paths, limit_mb);
                self.jobs_hidden = false;
                self.jobs_close_at = None;
            }
            Command::Remux(paths) => self.convert_to_mp4(&paths),
        }
        self.bring_up(ctx);
    }

    fn bring_up(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    /// The window's title: «FrameCut», with the dialog that is open
    /// («FrameCut — Настройки»); the jobs window's own in that mode.
    fn window_title(&self) -> String {
        if self.mode == Mode::Jobs {
            return self.jobs.window_title().to_string();
        }
        let dialog = if self.settings_open {
            Some(t("settings.title"))
        } else if self.info_open {
            Some(t("info.title"))
        } else {
            None
        };
        title_with(dialog)
    }

    /// Sends the title when it changed (a dialog, the mode, the language).
    fn update_title(&mut self, ctx: &egui::Context) {
        let title = self.window_title();
        if title != self.title_sent {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title_sent = title;
        }
    }

    /// «Конвертировать в MP4»: into the background list, which shows over
    /// the editor (or alone, when started from Explorer).
    pub(super) fn convert_to_mp4(&mut self, paths: &[PathBuf]) {
        self.jobs.add_remux(paths);
        self.jobs_hidden = false;
        self.jobs_folded = false;
        self.jobs_close_at = None;
    }

    fn has_file(&self) -> bool {
        self.doc.is_some() || self.opening.is_some()
    }

    /// Opens the first file (when allowed) and queues the rest.
    fn take_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, open_now: bool) {
        let mut paths = paths.into_iter();
        if open_now
            && self.can_open()
            && self.tools.is_ok()
            && let Some(first) = paths.next()
        {
            self.open(ctx, first);
        }
        self.queue.extend(paths);
    }

    fn open_next_in_queue(&mut self, ctx: &egui::Context) -> bool {
        match self.queue.pop_front() {
            Some(next) => {
                self.open(ctx, next);
                true
            }
            None => false,
        }
    }

    fn set_mode(&mut self, ctx: &egui::Context, mode: Mode) {
        if self.mode == mode {
            return;
        }
        trace!("ui: mode {:?} -> {mode:?}", self.mode);
        self.mode = mode;
        // It belongs to the file list.
        self.rename_ask = None;
        self.size_seen = None;
        self.mode_changed = Some(Instant::now());
        match mode {
            Mode::Full => {
                self.send_min_size(ctx);
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            Mode::Compact => {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                self.send_min_size(ctx);
                let size = egui::Vec2::from(self.config.compact_size).max(self.minimums().compact);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            }
            Mode::Jobs => {
                self.player.stop();
                self.doc = None;
                self.opening = None;
                // A file still being probed is given up.
                let _ = self.openings.next();
                self.queue.clear();
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                self.send_min_size(ctx);
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(JOBS_SIZE.into()));
            }
        }
    }

    /// Closes the window, unless files are still being compressed: then only
    /// their list stays.
    fn close_window(&mut self, ctx: &egui::Context) {
        self.done_notice = None;
        if !self.held.is_empty() {
            // It is coming up for another launch's files.
            return;
        }
        if self.mode != Mode::Jobs && self.jobs.needs_window() {
            // A minimized window does not take a new size: once it is back.
            if self.hidden {
                self.close_due = true;
            } else {
                self.set_mode(ctx, Mode::Jobs);
            }
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// Opens `path`: ffprobe in the background (or its answer from earlier
    /// in this run), the window goes on. A file chosen before that is still
    /// being probed is given up, its ffprobe ended.
    fn open(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !self.can_open() {
            // The export's result is about the open file.
            if matches!(self.export, ExportState::Running { .. }) {
                self.notice = Some((t("result.wait").into(), true, Instant::now()));
            }
            return;
        }
        // Being renamed or removed: it is not read meanwhile.
        if self
            .file_work
            .as_ref()
            .is_some_and(|w| trash::same_written(w.path(), &path))
        {
            return;
        }
        let Ok(tools) = &self.tools else { return };
        let requested = Instant::now();
        crate::perf::log(format_args!("open: open_requested {}", path.display()));
        self.error = None;
        let (generation, cancel) = self.openings.next();
        let (tx, rx) = mpsc::channel();
        let key = probecache::FileKey::of(&path);
        if let Some(info) = key.as_ref().and_then(|k| self.probed.get(k)) {
            crate::perf::log("open: probe_done in 0 ms (mode: memory, cache_hits 1)");
            let _ = tx.send((generation, Ok(info.clone())));
            ctx.request_repaint();
        } else {
            let (tools, p, ctx2) = (tools.clone(), path.clone(), ctx.clone());
            std::thread::spawn(move || {
                crate::perf::log("open: probe_started");
                let started = Instant::now();
                let result = probe::probe(&tools, &p, &cancel);
                if cancel.is_cancelled() {
                    crate::perf::log("open: probe cancelled, another file was chosen");
                    return;
                }
                crate::perf::log(format_args!(
                    "open: probe_done in {:.0} ms (mode: {}, cache_misses 1)",
                    started.elapsed().as_secs_f64() * 1000.0,
                    match &result {
                        Ok(info) if info.duration_from_packets =>
                            "streams+format, length from packets",
                        Ok(_) => "streams+format",
                        Err(_) => "failed",
                    }
                ));
                let _ = tx.send((generation, result));
                ctx2.request_repaint();
            });
        }
        self.opening = Some(Opening {
            path,
            rx,
            requested,
            key,
        });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title(t("open.dialog_title"))
            .add_filter(t("open.filter_video"), &browse::VIDEO_EXTENSIONS)
            .add_filter(t("open.filter_all"), &["*"]);
        let start = if self.config.open_last_folder {
            self.config.open_dir.clone()
        } else {
            browse::default_dir()
        };
        if let Some(dir) = start.filter(|d| d.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.open(ctx, path);
        }
    }

    fn poll_opening(&mut self, ctx: &egui::Context) {
        let Some(opening) = &self.opening else {
            return;
        };
        let (generation, result) = match opening.rx.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.opening = None;
                return;
            }
        };
        let Some(Opening {
            path,
            requested,
            key,
            ..
        }) = self.opening.take()
        else {
            return;
        };
        if !self.openings.is_current(generation) {
            return;
        }
        self.openings.settle();
        if let (Some(key), Ok(info)) = (key, &result) {
            self.probed.insert(key, info.clone());
        }
        let result = result.map_err(|e| e.to_string());
        let (Ok(_), Ok(info)) = (&self.tools, &result) else {
            // ffprobe's own words say the most: an unfinished MP4, a codec it
            // does not know.
            let reason = match (&self.tools, &result) {
                (Err(_), _) => t("open.no_ffmpeg").to_string(),
                (Ok(_), Err(e)) if !e.trim().is_empty() => e.clone(),
                _ => t("open.unreadable").to_string(),
            };
            framecut_core::applog::warn(format_args!(
                "could not open {}: {reason}",
                path.display()
            ));
            self.error = Some(tr!("open.failed", path = path.display(), reason = reason));
            return;
        };
        let info = info.clone();
        if info.duration_from_packets {
            self.notice = Some((t("probe.duration_guessed").into(), false, Instant::now()));
        }
        trace!("ui: file probed: {}", path.display());
        self.player.stop();
        // The file left behind is found as it was when it is opened again.
        if let Some(doc) = &self.doc {
            self.kept.insert(doc.media.info.path.clone(), Kept::of(doc));
        }
        self.config
            .remember_recent(config::RecentFile::of(&path, info.duration));
        self.recent_missing = None;
        self.config.open_dir = path.parent().map(Path::to_path_buf);
        if let Some(folder) = path.parent()
            && self.browser.dir() != Some(folder)
        {
            self.browser.go(Some(folder.to_path_buf()));
        }
        let duration = info.duration;
        let tracks = vec![TrackSetting::default(); info.audio.len()];
        // A file is open: the first-start hint has done its job for this run.
        self.onboarding_hidden = true;
        self.forget_outcome();
        let Ok(tools) = &self.tools else { return };
        self.doc = Some(Doc {
            media: Media::new(tools, info, ctx, cache_limit(&self.config), requested),
            tracks,
            cursor: 0.0,
            sel: (0.0, duration),
            timeline: Timeline::new(duration),
            override_time: None,
            scrubbing: false,
            texture: None,
            shown: None,
            requested: None,
            pictures: VecDeque::new(),
            still_size: (0, 0),
            size_wanted: None,
            settled: player::Settle::default(),
            play_to: PlayTo::CutEnd,
            reverse: None,
            resume: None,
            rest: (-1, Instant::now()),
            quality: self.config.preview_quality,
            auto: preview::AutoQuality::default(),
        });
        // Opened before in this run: the cut, the playhead and the tracks as
        // they were left.
        if let Some(doc) = &mut self.doc
            && let Some(kept) = self
                .kept
                .get(&path)
                .and_then(|k| k.fitted(duration, doc.tracks.len()))
        {
            doc.cursor = kept.cursor;
            doc.sel = kept.sel;
            doc.tracks = kept.tracks;
            doc.timeline.follow(doc.cursor);
        }
        self.read_siblings_later(ctx);
        // Every file starts at 1×.
        self.speed = 1.0;
        self.shuttle = None;
        self.player.set_speed(1.0);
    }

    /// Reads the open file's folder for «Предыдущий/Следующий файл».
    fn read_siblings(&mut self) {
        self.siblings_order = self.config.file_order;
        self.siblings = self
            .doc
            .as_ref()
            .and_then(|d| d.media.info.path.parent().map(Path::to_path_buf))
            .map(|dir| framecut_core::siblings::list(&dir, self.config.file_order))
            .unwrap_or_default();
    }

    /// [`Self::read_siblings`] in the background: opening a file does not
    /// wait for its folder to be read.
    fn read_siblings_later(&mut self, ctx: &egui::Context) {
        self.siblings_order = self.config.file_order;
        let Some(dir) = self
            .doc
            .as_ref()
            .and_then(|d| d.media.info.path.parent().map(Path::to_path_buf))
        else {
            self.siblings.clear();
            self.siblings_rx = None;
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (order, ctx) = (self.config.file_order, ctx.clone());
        let _ = std::thread::Builder::new()
            .name("siblings".into())
            .spawn(move || {
                let _ = tx.send(framecut_core::siblings::list(&dir, order));
                ctx.request_repaint();
            });
        self.siblings_rx = Some(rx);
    }

    /// Takes the folder read by [`Self::read_siblings_later`] once it is there.
    fn poll_siblings(&mut self) {
        let Some(rx) = &self.siblings_rx else { return };
        match rx.try_recv() {
            Ok(list) => {
                self.siblings = list;
                self.siblings_rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => self.siblings_rx = None,
        }
    }

    /// The videos before and after the open one in its folder, as last read.
    pub(super) fn neighbours(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        match &self.doc {
            Some(doc) if self.opening.is_none() => {
                framecut_core::siblings::around(&self.siblings, &doc.media.info.path)
            }
            _ => (None, None),
        }
    }

    /// Opens the video before (or after) this one: the folder is read again
    /// first, so files added or removed meanwhile count.
    fn switch_file(&mut self, ctx: &egui::Context, forward: bool) {
        if self.opening.is_some() {
            return;
        }
        self.siblings_rx = None;
        self.read_siblings();
        let (before, after) = self.neighbours();
        if let Some(path) = if forward { after } else { before } {
            trace!("ui: switching to {}", path.display());
            self.open(ctx, path);
        }
    }

    /// Whether the export copies the packets (cut on keyframes): only MP4 does.
    fn fast(&self) -> bool {
        self.encoding_mode() == ExportMode::Fast
    }

    /// The mode as the export works: WebM and GIF always encode, so their
    /// first mode («Как исходник», «Обычный») is an encoding like «Точный».
    fn encoding_mode(&self) -> ExportMode {
        match (self.config.output_format, self.config.mode) {
            (config::OutputFormat::Mp4, mode) | (_, mode @ ExportMode::FitSize) => mode,
            _ => ExportMode::Precise,
        }
    }

    /// How positions are written for the open file: in its frames (a
    /// constant frame rate and «Формат времени» → «Кадры»), else milliseconds.
    fn clock(&self) -> framecut_core::timefmt::Clock {
        framecut_core::timefmt::Clock {
            rate: self
                .doc
                .as_ref()
                .and_then(|d| d.media.info.video.frame_grid()),
            style: self.config.time_format,
            hours: self
                .doc
                .as_ref()
                .is_some_and(|d| d.media.info.duration >= 3600.0),
        }
    }

    /// Moves the cursor. Playback under way stops; with «Продолжать
    /// воспроизведение после перемотки» it goes on from the new place once
    /// the playhead rests (see [`Self::update_resume`]).
    fn seek(&mut self, t: f64) {
        let resume = self.config.resume_after_seek;
        let Some(doc) = &mut self.doc else { return };
        if self.player.is_playing() {
            self.player.stop();
            if resume {
                doc.resume = Some(Instant::now());
            }
        } else if doc.resume.is_some() {
            // Still moving: the rest starts again.
            doc.resume = Some(Instant::now());
        }
        doc.cursor = t.clamp(0.0, doc.media.info.duration);
        doc.override_time = None;
        doc.media.need_index(doc.cursor - 5.0, doc.cursor + 5.0);
        doc.timeline.follow(doc.cursor);
    }

    fn step(&mut self, frames: isize) {
        let Some(doc) = &self.doc else { return };
        let fd = doc.media.info.video.frame_duration();
        let base = doc.override_time.unwrap_or(doc.cursor);
        let t = lock(&doc.media.index)
            .step(base, frames)
            .unwrap_or(base + frames as f64 * fd);
        self.seek(t);
    }

    /// How many frames «Кадр назад» and «Кадр вперёд» move (Settings → Playback).
    fn frame_step(&self) -> isize {
        self.config.frame_step.clamp(1, 100) as isize
    }

    /// Space or the play button: at the switch's speed, whatever L did.
    pub(super) fn toggle_play(&mut self) {
        self.stop_shuttle();
        // Playback waiting to go on after a move counts as playing: paused.
        if let Some(doc) = &mut self.doc
            && doc.resume.take().is_some()
        {
            return;
        }
        if !self.player.is_playing() {
            self.player.set_speed(self.speed);
        }
        self.play_pause();
    }

    /// The speed playback goes at: L's, else the switch's.
    pub(super) fn play_speed(&self) -> f64 {
        match self.shuttle {
            Some(s) if s.forward => s.speed,
            _ => self.speed,
        }
    }

    /// Backward (J) at this speed, if so.
    pub(super) fn reverse_speed(&self) -> Option<f64> {
        self.shuttle.filter(|s| !s.forward).map(|s| s.speed)
    }

    /// The slider or the field: 0.1×–10×. Playing goes on at once at the new speed.
    pub(super) fn set_speed(&mut self, speed: f64) {
        self.speed = framecut_core::speed::fit(speed);
        self.stop_shuttle();
        self.apply_speed();
    }

    /// Ends J or L; playback in progress keeps going at the switch's speed.
    fn stop_shuttle(&mut self) {
        self.shuttle = None;
        if let Some(doc) = &mut self.doc {
            doc.reverse = None;
        }
    }

    /// Playback goes on at [`Self::play_speed`]: a playing session at another
    /// speed is replaced where it stands.
    fn apply_speed(&mut self) {
        let speed = self.play_speed();
        if self.player.speed() == speed {
            return;
        }
        self.player.set_speed(speed);
        self.replay();
    }

    /// Playback under way goes on where it stands with a new decoder: at
    /// the player's speed and the preview's size and quality as they are now.
    fn replay(&mut self) {
        if !self.player.is_playing() || self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Ok(tools) = &self.tools else { return };
        if let Some(t) = self.player.pause() {
            doc.cursor = t.min(doc.media.info.duration);
        }
        let info = doc.media.info.clone();
        let out = doc.play_out();
        let bounds = doc.bounds(self.config.loop_playback, self.config.play_selection);
        self.player
            .play(tools, &info, doc.cursor, out, &doc.gains(), Some(bounds));
    }

    /// «Качество предпросмотра» changed, or «Авто» stepped: the pictures
    /// kept are of the old size and go; the one at the cursor is decoded
    /// again, and playback under way goes on there at the new size.
    fn follow_preview_quality(&mut self) {
        let quality = self.config.preview_quality;
        let playing = self.player.is_playing();
        let Some(doc) = &mut self.doc else { return };
        if doc.quality == quality {
            return;
        }
        trace!("ui: preview quality {:?} -> {quality:?}", doc.quality);
        doc.quality = quality;
        doc.auto = preview::AutoQuality::default();
        doc.pictures.clear();
        if !playing {
            doc.requested = None;
            doc.shown = None;
        }
        self.replay();
    }

    /// L: forward, one step of the speed scale faster with each press while
    /// it plays (1×, 1,5×, 2×, 4×, 10×); playing at the slider's speed, the
    /// step above it.
    fn shuttle_forward(&mut self) {
        if let Some(doc) = &mut self.doc
            && doc.resume.take().is_some()
        {
            // Waiting to go on after a move: L goes on at once.
            let t = doc.cursor;
            self.play_from(t);
        }
        let speed = match self.shuttle {
            Some(s) if s.forward && self.player.is_playing() => faster(s.speed),
            None if self.player.is_playing() => faster(self.speed),
            _ => 1.0,
        };
        if let Some(doc) = &mut self.doc {
            doc.reverse = None;
        }
        self.shuttle = Some(Shuttle {
            forward: true,
            speed,
            last: Instant::now(),
        });
        if self.player.is_playing() {
            self.apply_speed();
        } else {
            self.player.set_speed(speed);
            self.play_pause();
        }
    }

    /// J: backward, faster with each press, as stills without sound.
    fn shuttle_backward(&mut self) {
        if let Some(doc) = &mut self.doc {
            doc.resume = None;
        }
        let speed = match self.shuttle {
            Some(s) if !s.forward => faster(s.speed),
            _ => 1.0,
        };
        if self.player.is_playing() {
            self.play_pause();
        }
        let Some(doc) = &mut self.doc else { return };
        if doc.cursor <= 0.0 {
            return;
        }
        doc.reverse = Some(speed);
        self.shuttle = Some(Shuttle {
            forward: false,
            speed,
            last: Instant::now(),
        });
    }

    /// K: pause, and J or L are over.
    fn pause_shuttle(&mut self) {
        self.stop_shuttle();
        if let Some(doc) = &mut self.doc {
            doc.resume = None;
        }
        if self.player.is_playing() {
            self.play_pause();
        }
        self.player.set_speed(self.speed);
    }

    /// Backward playback: the cursor moves back with the clock and stops at
    /// the file's start.
    fn update_reverse(&mut self, ctx: &egui::Context) {
        let Some(sh) = self.shuttle.filter(|s| !s.forward) else {
            return;
        };
        let Some(doc) = &mut self.doc else {
            self.shuttle = None;
            return;
        };
        if self.player.is_playing() || doc.scrubbing || doc.timeline.drag != timeline::Drag::None {
            self.stop_shuttle();
            return;
        }
        let now = Instant::now();
        let back = now.duration_since(sh.last).as_secs_f64() * sh.speed;
        doc.cursor = (doc.cursor - back).max(0.0);
        doc.override_time = None;
        doc.media.need_index(doc.cursor - 10.0, doc.cursor + 1.0);
        doc.timeline.follow(doc.cursor);
        if doc.cursor <= 0.0 {
            self.stop_shuttle();
        } else {
            self.shuttle = Some(Shuttle { last: now, ..sh });
            ctx.request_repaint_after(anim::frame_interval(ctx));
        }
    }

    /// Plays or pauses at the player's speed as it is.
    fn play_pause(&mut self) {
        trace!("ui: play/pause pressed");
        if self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        if self.player.is_playing() {
            if let Some(t) = self.player.pause() {
                doc.cursor = t.min(doc.media.info.duration);
            }
            // The picture stays: it is the frame at the cursor already. When
            // it was decoded smaller for playback, the same frame is decoded
            // again at the preview's full size; the small one shows meanwhile.
            let key = lock(&doc.media.index)
                .frame_at(doc.cursor)
                .map_or(ms(doc.cursor), ms);
            let still = doc.still_out().size;
            let full = doc.texture.as_ref().is_some_and(|t| {
                let [w, h] = t.resolution();
                (w as u32, h as u32) == still
            });
            doc.shown = full.then_some((key, Seek::Exact));
            doc.requested = doc.shown;
            return;
        }
        let Ok(tools) = &self.tools else { return };
        let info = doc.media.info.clone();
        // Outside the cut (or on its end) from its start; the cut's end stops it.
        let (from, to) = play_start(
            doc.cursor,
            doc.sel,
            info.duration,
            info.video.frame_duration(),
            self.config.play_start,
            self.config.play_selection,
        );
        doc.cursor = from;
        doc.play_to = to;
        doc.override_time = None;
        doc.timeline.follow(from);
        let out = doc.play_out();
        let bounds = doc.bounds(self.config.loop_playback, self.config.play_selection);
        self.player
            .play(tools, &info, from, out, &doc.gains(), Some(bounds));
    }

    /// Playback from `t`, where the playhead was moved to while playing: it
    /// does not jump to the cut's start, and stops where [`resume_to`] says.
    fn play_from(&mut self, t: f64) {
        if self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Ok(tools) = &self.tools else { return };
        let info = doc.media.info.clone();
        let t = t.clamp(0.0, info.duration);
        doc.cursor = t;
        doc.play_to = resume_to(
            t,
            doc.sel,
            info.video.frame_duration(),
            self.config.play_selection,
        );
        doc.override_time = None;
        doc.timeline.follow(t);
        let out = doc.play_out();
        let bounds = doc.bounds(self.config.loop_playback, self.config.play_selection);
        self.player.stop();
        self.player
            .play(tools, &info, t, out, &doc.gains(), Some(bounds));
    }

    /// Playback that was under way when the playhead moved goes on from
    /// there once the playhead has rested [`RESUME_AFTER`] and the mouse is
    /// let go (while dragging, pictures without sound).
    fn update_resume(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.doc else { return };
        let Some(since) = doc.resume else { return };
        if !self.config.resume_after_seek {
            doc.resume = None;
            return;
        }
        if doc.scrubbing || doc.timeline.drag == timeline::Drag::Scrub {
            doc.resume = Some(Instant::now());
            ctx.request_repaint_after(RESUME_AFTER);
            return;
        }
        let left = RESUME_AFTER.saturating_sub(since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        doc.resume = None;
        let t = doc.cursor;
        self.play_from(t);
        ctx.request_repaint();
    }

    /// Starts decoding where the cursor rests, so that Play needs no wait.
    fn prepare_playback(&mut self, ctx: &egui::Context) {
        if self.file_held() {
            return;
        }
        let Some(doc) = &mut self.doc else { return };
        let Ok(tools) = &self.tools else { return };
        // While the cursor moves nothing is prepared: it would be replaced at once.
        let busy = doc.scrubbing || doc.timeline.drag != timeline::Drag::None;
        // Also without focus or behind another window: the first click on
        // Play often is the one that brings the window forward. Only after a
        // long time minimized is nothing held (see `unload_when_idle`).
        if self.player.is_playing() || busy || self.unloaded {
            doc.settled.reset();
            return;
        }
        // Where Play will start: outside the cut that is the cut's start (it
        // moves with «[»), not the cursor.
        let info = &doc.media.info;
        let (from, _) = play_start(
            doc.cursor,
            doc.sel,
            info.duration,
            info.video.frame_duration(),
            self.config.play_start,
            self.config.play_selection,
        );
        let left = doc.settled.left(from, Instant::now());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return;
        }
        // The decoder kept warm for Play starts after the first picture, so
        // as not to hold it up (at most [`media::AFTER_FIRST_FRAME`] later).
        let waited = doc.media.opened.elapsed();
        if !doc.media.first_frame.is_open() && waited < media::AFTER_FIRST_FRAME {
            ctx.request_repaint_after(media::AFTER_FIRST_FRAME - waited);
            return;
        }
        let out = doc.play_out();
        let _kept = self.player.prepare(tools, info, from, out, &doc.gains());
    }

    fn set_in(&mut self) {
        let fast = self.fast();
        let Some(doc) = &mut self.doc else { return };
        let (duration, fd) = (
            doc.media.info.duration,
            doc.media.info.video.frame_duration(),
        );
        let mut s = doc.cursor;
        if fast {
            doc.media.need_index(s - 10.0, s + 1.0);
            if let Some(k) = lock(&doc.media.index).keyframe_at_or_before(s) {
                s = k;
            }
        }
        doc.sel.0 = s;
        if doc.sel.1 < s + fd {
            doc.sel.1 = duration;
        }
        // Snapped to an earlier keyframe: show where the cut really begins.
        doc.override_time = (s < doc.cursor).then_some(s);
    }

    fn set_out(&mut self) {
        let Some(doc) = &mut self.doc else { return };
        let fd = doc.media.info.video.frame_duration();
        let e = doc.cursor;
        if e < doc.sel.0 + fd {
            doc.sel.0 = 0.0;
        }
        doc.sel.1 = e.max(doc.sel.0 + fd).min(doc.media.info.duration);
        doc.override_time = None;
    }

    /// Whether a shortcut does something now: in this window, with a file. In
    /// the compact window not while exporting (except closing it, which stops
    /// the export); in the full one only what needs the export to be over waits.
    fn action_allowed(&self, action: Action) -> bool {
        let idle = matches!(self.export, ExportState::Idle);
        let doc = self.doc.is_some();
        match action {
            // Behind a card of the update nothing is pressed.
            _ if self.updater.wants_card() || self.updater.notes_up => false,
            // Nor behind a question about a file of the list or before an export.
            _ if self.list_asks() || self.export_asks() => false,
            Action::CompactClose => self.mode == Mode::Compact,
            Action::CompactSave => self.mode == Mode::Compact && idle && doc,
            _ if self.mode == Mode::Jobs => false,
            _ if !idle && self.mode == Mode::Compact => false,
            Action::Export if !self.can_start_export() => false,
            Action::OpenFile | Action::PrevFile | Action::NextFile if !self.can_open() => false,
            Action::OpenSettings => self.mode == Mode::Full,
            // Behind the settings window nothing else is pressed.
            _ if self.settings_open => false,
            Action::TogglePanels => self.mode == Mode::Full,
            Action::OpenFile => self.tools.is_ok(),
            _ => doc,
        }
    }

    /// Every shortcut goes through here. None works while a new one is being
    /// recorded or while a text field has the keyboard.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        // A segmented switch with the keyboard keeps only ← and → for itself.
        let tabs = widgets::tabs_have_focus(ctx);
        if self.recording.is_some()
            || self.mode == Mode::Jobs
            || (ctx.egui_wants_keyboard_input() && !tabs)
        {
            return;
        }
        let binds = &self.config.keybinds;
        let for_tabs = |a: Action| tabs && binds.get(a).is_some_and(keys::is_plain_arrow);
        let presses = keys::take(ctx, binds, |a| self.action_allowed(a) && !for_tabs(a));
        for press in presses {
            if press.with_pause {
                // K held with L or J: one frame on or back, repeating while held.
                self.stop_shuttle();
                self.step(if press.action == Action::PlayForward {
                    1
                } else {
                    -1
                });
            } else {
                self.run_action(ctx, press.action);
            }
        }
    }

    fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        let cursor = self.doc.as_ref().map_or(0.0, |d| d.cursor);
        let sel = self.doc.as_ref().map_or((0.0, 0.0), |d| d.sel);
        match action {
            Action::PlayPause => self.toggle_play(),
            Action::PlayForward => self.shuttle_forward(),
            Action::PlayBackward => self.shuttle_backward(),
            Action::Pause => self.pause_shuttle(),
            Action::FileInfo => self.info_open = !self.info_open,
            Action::PrevFile => self.switch_file(ctx, false),
            Action::NextFile => self.switch_file(ctx, true),
            Action::PrevFrame => self.step(-self.frame_step()),
            Action::NextFrame => self.step(self.frame_step()),
            Action::JumpBack => self.seek(cursor - self.config.jump_seconds),
            Action::JumpForward => self.seek(cursor + self.config.jump_seconds),
            Action::SetStart => self.set_in(),
            Action::SetEnd => self.set_out(),
            Action::GoToStart => self.seek(sel.0),
            Action::GoToEnd => self.seek(sel.1),
            Action::Loop => self.config.loop_playback = !self.config.loop_playback,
            Action::Export => self.start_export(ctx),
            Action::OpenFile => self.open_dialog(ctx),
            Action::TogglePanels => self.config.show_panels = !self.config.show_panels,
            Action::OpenSettings => self.settings_open = !self.settings_open,
            Action::MuteGame => self.toggle_track(0),
            Action::MuteMic => self.toggle_track(1),
            Action::CompactSave => {
                if self.done_notice.is_none() && self.compact_can_save() {
                    self.start_export(ctx);
                }
            }
            Action::CompactClose => match &self.export {
                ExportState::Running { .. } => self.escape_export(),
                ExportState::Failed(_) => {}
                ExportState::Idle => self.close_window(ctx),
            },
        }
    }

    /// Switches an audio track off or on, as a click on its name does.
    fn toggle_track(&mut self, k: usize) {
        let Some(doc) = &mut self.doc else { return };
        let Some(track) = doc.tracks.get_mut(k) else {
            return;
        };
        track.enabled = !track.enabled;
        let label = doc
            .media
            .info
            .audio
            .get(k)
            .map(|s| s.label(k))
            .unwrap_or_default();
        let state = if track.enabled {
            t("track.on")
        } else {
            t("track.off")
        };
        self.notice = Some((format!("{label}: {state}"), true, Instant::now()));
        self.player.set_gains(&doc.gains());
    }

    /// "Играть или пауза (Пробел)": a hover text with the current shortcut.
    pub(super) fn hint(&self, text: &str, action: Action) -> String {
        keys::hint(text, &self.config.keybinds, action)
    }

    /// While a shortcut is being recorded, the next key press is it.
    fn record_keybind(&mut self, ctx: &egui::Context) {
        let Some(action) = self.recording else { return };
        // The shortcut rows are on screen: in their section, or found by the search.
        let shown = self.settings_section() == settings::Section::Keys
            || !self.settings_query.trim().is_empty();
        if !self.settings_open || self.mode != Mode::Full || !shown {
            self.recording = None;
            return;
        }
        let Some(recorded) = keys::record(ctx) else {
            // Only modifiers held: the field shows them, «Shift + …».
            self.recording_held = keys::held(ctx);
            return;
        };
        self.recording = None;
        self.recording_held = None;
        match recorded {
            keys::Recorded::Cancel => {}
            keys::Recorded::Clear => self.config.keybinds.set(action, None),
            keys::Recorded::Bind(bind) => match self.config.keybinds.holder(&bind, action) {
                Some(other) => self.bind_conflict = Some((action, bind, other)),
                None => self.config.keybinds.set(action, Some(bind)),
            },
        }
    }
    /// A file dropped anywhere on the window opens, if it is a video.
    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        let Some(path) = dropped.into_iter().next() else {
            return;
        };
        if !browse::is_video(&path) {
            self.notice = Some((
                tr!("open.unsupported", name = file_name(&path)),
                false,
                Instant::now(),
            ));
        } else {
            self.open(ctx, path);
        }
    }

    /// Keeps the still preview showing the right frame.
    fn update_still(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.doc else { return };
        let playing = self.player.is_playing();
        while let Some(result) = doc.media.frames.try_recv() {
            let r = result.request;
            let current = doc.requested == Some((r.key, r.seek));
            let moving =
                doc.scrubbing || doc.timeline.drag != timeline::Drag::None || doc.reverse.is_some();
            if !playing && (current || moving) {
                trace!("ui: still frame shown ({:?})", r.seek);
                doc.show_picture(ctx, &result.picture);
                doc.shown = Some((r.key, r.seek));
                doc.media.first_frame_shown();
            }
            doc.pictures.retain(|(k, s, _)| (*k, *s) != (r.key, r.seek));
            doc.pictures.push_back((r.key, r.seek, result.picture));
            while doc.pictures.len() > PREVIEW_CACHE
                || doc
                    .pictures
                    .iter()
                    .map(|(_, _, p)| p.rgba.len())
                    .sum::<usize>()
                    > PREVIEW_CACHE_BYTES
            {
                doc.pictures.pop_front();
            }
        }
        // Not before the preview has measured itself: its size is unknown.
        if playing || doc.still_size == (0, 0) {
            return;
        }

        let t = doc.override_time.unwrap_or(doc.cursor);
        let held = doc.scrubbing || doc.timeline.drag.moves_cut();
        // Keyframes while the mouse moves; the exact frame once it has rested
        // 200 ms in one place, still held.
        if doc.rest.0 != ms(t) {
            doc.rest = (ms(t), Instant::now());
        }
        let rested = doc.rest.1.elapsed();
        let dragging = held && rested < SCRUB_REST;
        if dragging {
            ctx.request_repaint_after(SCRUB_REST - rested);
        }
        let (key, seek, at) = {
            let index = lock(&doc.media.index);
            if let Some(speed) = doc.reverse
                && speed < 2.0
            {
                // Backward at 1×: exact frames on a coarse grid.
                let g = (t / REVERSE_GRID).floor() * REVERSE_GRID;
                match index.frame_at(g) {
                    Some(f) => (ms(f), Seek::Exact, (f - 0.0005).max(0.0)),
                    None => (ms(g), Seek::Exact, g),
                }
            } else if dragging || doc.reverse.is_some() {
                // While the mouse moves, keyframes: they decode many times faster.
                match index.keyframe_at_or_before(t) {
                    // Just before the keyframe: Keyframe seeks give the first one at or after.
                    Some(k) => (ms(k), Seek::Keyframe, (k - 0.0005).max(0.0)),
                    None => (ms(t), Seek::Keyframe, t),
                }
            } else {
                match index.frame_at(t) {
                    // Just before the frame's timestamp, so rounding cannot skip it.
                    Some(f) => (ms(f), Seek::Exact, (f - 0.0005).max(0.0)),
                    None => (ms(t), Seek::Exact, t),
                }
            }
        };
        if doc.shown == Some((key, seek))
            || (seek == Seek::Keyframe && doc.shown == Some((key, Seek::Exact)))
        {
            return;
        }
        let cached = doc
            .pictures
            .iter()
            .position(|(k, s, _)| *k == key && (*s == seek || *s == Seek::Exact));
        if let Some(i) = cached {
            let (k, s, picture) = doc.pictures.remove(i).expect("index is valid");
            doc.show_picture(ctx, &picture);
            doc.shown = Some((k, s));
            doc.pictures.push_back((k, s, picture));
            return;
        }
        if doc.requested != Some((key, seek)) {
            doc.requested = Some((key, seek));
            let out = doc.still_out();
            if !doc.media.first_frame.is_open() && doc.requested.is_none() {
                crate::perf::log(format_args!(
                    "open: first_frame_requested at {:.0} ms, {}x{} ({:?})",
                    doc.media.opened.elapsed().as_secs_f64() * 1000.0,
                    out.size.0,
                    out.size.1,
                    seek
                ));
            }
            doc.media.frames.request(FrameRequest {
                key,
                t: at,
                seek,
                out,
            });
        }
    }

    fn update_playback(&mut self, ctx: &egui::Context) {
        let hidden = self.hidden;
        let Some(doc) = &mut self.doc else { return };
        if self.player.is_playing() {
            // The cut or «Цикл» may change while it plays.
            self.player.set_bounds(Some(
                doc.bounds(self.config.loop_playback, self.config.play_selection),
            ));
        }
        let duration = doc.media.info.duration;
        let tick = if hidden {
            self.player.tick_unseen(duration)
        } else {
            self.player.tick(duration)
        };
        let Some(tick) = tick else {
            doc.auto.pause();
            return;
        };
        if hidden {
            // Whether pictures would have come in time is not known.
            doc.auto.pause();
        } else if doc.quality == config::PreviewQuality::Auto
            && !tick.ended
            && doc.auto.update(tick.late, Instant::now())
        {
            let out = doc.play_out();
            framecut_core::applog::info(format_args!(
                "preview: frames {}, playback now at {}x{} ({:?})",
                if tick.late { "late" } else { "keep up" },
                out.size.0,
                out.size.1,
                doc.auto.step
            ));
            crate::perf::log(format_args!(
                "preview quality auto: {:?}, {}x{}",
                doc.auto.step, out.size.0, out.size.1
            ));
            doc.pictures.clear();
            self.replay();
            ctx.request_repaint();
            return;
        }
        if tick.wrapped {
            // «Цикл» went round to the cut's start: from now on the cut's end
            // stops it (the file's, when the whole file plays).
            doc.play_to = if self.config.play_selection {
                PlayTo::CutEnd
            } else {
                PlayTo::FileEnd
            };
        }
        doc.cursor = tick.position;
        doc.timeline.follow(doc.cursor);
        if let Some(picture) = tick.picture {
            doc.show_picture(ctx, &picture);
            doc.media.first_frame_shown();
        }
        let (start, end) = doc.sel;
        if !tick.ended {
            ctx.request_repaint_after(if hidden {
                anim::PROGRESS_EVERY
            } else {
                anim::frame_interval(ctx)
            });
        } else if self.config.loop_playback && end > start {
            // «Цикл», but the next round was not ready (it is decoded ahead,
            // so only when decoding failed): start the cut anew.
            self.player.stop();
            doc.cursor = if self.config.play_selection {
                start
            } else {
                0.0
            };
            doc.shown = None;
            self.play_pause();
            ctx.request_repaint();
        } else {
            // Stopped at the end of the cut: the playhead stays on it, and
            // the next Play starts the cut again (at the switch's speed).
            self.player.stop();
            self.shuttle = None;
            self.player.set_speed(self.speed);
            if doc.play_to == PlayTo::CutEnd {
                doc.cursor = end;
            }
            doc.shown = None;
        }
    }

    /// The encoder for the next export: the panel's choice, else the default.
    pub(super) fn encoder_choice(&self) -> EncoderChoice {
        self.encoder_override.unwrap_or(self.config.encoder)
    }

    /// What the next export will encode with, and whether a chosen video card is missing.
    pub(super) fn resolved_encoder(&self) -> encoders::Resolved {
        // Copying encodes nothing; WebM and GIF are encoded by the processor.
        if self.config.mode == ExportMode::Fast
            || self.config.output_format != config::OutputFormat::Mp4
        {
            return encoders::Resolved {
                encoder: Encoder::Cpu,
                missing: None,
            };
        }
        encoders::resolve(
            self.encoder_choice(),
            self.config.codec,
            lock(&self.encoders).as_ref(),
        )
    }

    /// Whether the next export encodes video with the codec of the settings:
    /// not «Быстрый» (it copies), not WebM or GIF (their own codecs).
    pub(super) fn uses_codec(&self) -> bool {
        self.config.mode != ExportMode::Fast
            && self.config.output_format == config::OutputFormat::Mp4
    }

    /// AV1 asked for, and neither the video card nor this ffmpeg encodes it.
    pub(super) fn codec_missing(&self) -> bool {
        self.uses_codec()
            && !encoders::codec_available(self.config.codec, lock(&self.encoders).as_ref())
    }

    /// AV1 on the processor: slower (SVT-AV1) or very slow (libaom). `Some`
    /// with whether it is libaom.
    pub(super) fn av1_on_cpu(&self) -> Option<bool> {
        if !self.uses_codec()
            || self.config.codec != VideoCodec::Av1
            || self.resolved_encoder().encoder != Encoder::Cpu
            || self.codec_missing()
        {
            return None;
        }
        let known = lock(&self.encoders);
        Some(known.as_ref().and_then(|k| k.cpu_av1()) == Some(encoders::CPU_AV1_FALLBACK))
    }

    /// The NVIDIA driver too old for NVENC, when that is why NVENC is not
    /// used here: its version, to say so.
    pub(super) fn nvidia_too_old(&self) -> Option<String> {
        if !self.uses_codec() {
            return None;
        }
        let known = lock(&self.encoders);
        encoders::nvidia_driver_problem(known.as_ref()).map(framecut_core::nvidia::shown_version)
    }

    /// Checks the encoders again (Settings → Export → «Определить заново»).
    pub(super) fn detect_encoders_again(&mut self, ctx: &egui::Context) {
        if let Ok(tools) = &self.tools {
            *lock(&self.encoders) = None;
            look_up_encoders(ctx, tools, &self.encoders, true);
        }
    }

    /// A video card encoder failed an export: «Авто» leaves it from now on
    /// (until the next check), and the file says so.
    fn remember_failed_encoder(&mut self, codec: VideoCodec, encoder: Encoder) {
        let mut known = lock(&self.encoders);
        let Some(known) = known.as_mut() else { return };
        if !known.failed.contains(&(codec, encoder)) {
            known.failed.push((codec, encoder));
            if let Some(path) = known_path() {
                let _ = encoders::save_known(&path, known);
            }
        }
    }

    fn export_settings(&self, doc: &Doc) -> Settings {
        Settings {
            format: self.config.output_format,
            gif: export::GifOptions {
                fps: self.config.gif_fps,
                width: self.config.gif_width,
            },
            mode: self.config.mode,
            codec: self.config.codec,
            precise: self.config.precise,
            encoder: self.resolved_encoder().encoder,
            tuning: {
                let encoder = self.resolved_encoder().encoder;
                Tuning::for_encoder(
                    self.config.gpu_quality,
                    lock(&self.encoders).as_ref(),
                    self.config.codec,
                    encoder,
                )
            },
            fallback: self.config.hw_fallback,
            audio_mode: self.config.audio_mode,
            tracks: doc.tracks.clone(),
            size_limit_mb: self.config.size_limit_mb,
        }
    }

    /// Puts a file on the clipboard in the background; the outcome shows as a notice.
    fn copy_to_clipboard(&self, ctx: &egui::Context, path: PathBuf) {
        self.copy_files(ctx, vec![path], Copy::Notice);
    }

    fn copy_files_to_clipboard(&self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        self.copy_files(ctx, paths, Copy::Notice);
    }

    /// The finished export's own «Копировать»: the button says that it worked.
    fn copy_from_card(&self, ctx: &egui::Context, path: PathBuf) {
        self.copy_files(ctx, vec![path], Copy::Card);
    }

    fn copy_files(&self, ctx: &egui::Context, paths: Vec<PathBuf>, by: Copy) {
        let (tx, ctx) = (self.clip_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send((by, clipboard::copy_files(&paths).map(|()| paths)));
            ctx.request_repaint();
        });
    }

    fn poll_clipboard(&mut self) {
        while let Ok((by, result)) = self.clip_rx.try_recv() {
            if by == Copy::Card
                && result.is_ok()
                && let Some(view) = &mut self.done_view
            {
                view.copied_at = Some(Instant::now());
                continue;
            }
            self.notice = Some(match result {
                Ok(paths) if paths.len() == 1 => {
                    let name = paths[0]
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    (tr!("clip.copied_one", name = name), true, Instant::now())
                }
                Ok(paths) => (
                    tr!("clip.copied_many", count = paths.len()),
                    true,
                    Instant::now(),
                ),
                Err(e) => {
                    // The card said «Скопировано в буфер»: no longer true.
                    if let Some(view) = &mut self.done_view {
                        view.copied = false;
                    }
                    if let Some((_, _, copied)) = &mut self.done_notice {
                        *copied = false;
                    }
                    (e, false, Instant::now())
                }
            });
        }
    }

    /// The background check's answer: a newer release is remembered for the
    /// link in the bottom row; failures go to the journal only.
    fn poll_auto_update(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.auto_update else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.auto_update = None;
                return;
            }
        };
        self.auto_update = None;
        match result {
            Ok(outcome) => {
                applog::info(format_args!(
                    "update check: latest release {}",
                    outcome.release().version
                ));
                self.note_check(outcome, ctx);
            }
            // Offline, rate limited: quietly, and again at the next start.
            Err(e) => applog::warn(format_args!("update check failed: {e}")),
        }
    }

    fn show_notice(&mut self, ctx: &egui::Context) {
        let Some((text, ok, at)) = &self.notice else {
            return;
        };
        let at = *at;
        let lasts = if *ok { 4.0 } else { 8.0 };
        if at.elapsed().as_secs_f64() > lasts {
            self.notice = None;
            return;
        }
        // A problem stays longer and says so; good news is plain.
        let text = if *ok {
            text.clone()
        } else {
            tr!("common.error", error = text)
        };
        let key = egui::Id::unique("notice");
        let shown = egui::Area::new(key)
            .order(egui::Order::Foreground)
            .fade_in(false)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 52.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::SIDE)
                    .stroke(egui::Stroke::new(1.0, theme::OUTLINE))
                    .corner_radius(theme::R)
                    .inner_margin(egui::Margin::symmetric(14, 9))
                    .show(ui, |ui| {
                        ui.set_max_width(640.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(text)
                                    .font(theme::font(theme::SIZE_BODY))
                                    .color(TEXT),
                            )
                            .selectable(false),
                        );
                    })
            });
        anim::layer(ctx, key, shown.response.layer_id, false);
        if shown.response.clicked() {
            self.notice = None;
        }
        // Woken to take it away, not before.
        ctx.request_repaint_after(
            std::time::Duration::from_secs_f64(lasts).saturating_sub(at.elapsed()),
        );
    }

    /// «+ Добавить папку»: the system's folder picker; a folder already in the
    /// list is not added twice. True when a folder was added.
    pub(super) fn add_export_dir(&mut self) -> bool {
        let Some(dir) = self.pick_export_folder() else {
            return false;
        };
        let added = self.config.add_export_dir(dir.clone());
        if !added {
            self.notice = Some((
                tr!("folders.already", path = dir.display()),
                true,
                Instant::now(),
            ));
        }
        self.dirs_stale = true;
        added
    }

    /// The system's folder picker, at the folder exports go to.
    fn pick_export_folder(&self) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new().set_title(t("folders.dialog_title"));
        if let Some(dir) = self
            .config
            .usable_export_dir()
            .or(self.config.open_dir.as_deref())
            .filter(|d| d.is_dir())
        {
            dialog = dialog.set_directory(dir);
        }
        dialog.pick_folder()
    }

    /// Unticks folders that are gone: looked at at once after a change, then
    /// every two seconds in the background, which wakes the window only when
    /// a folder went or came back.
    fn refresh_export_dirs(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = self
            .config
            .export_dirs
            .iter()
            .map(|d| d.path.clone())
            .collect();
        if self.dirs_stale || paths != self.dirs_paths {
            self.dirs_stale = false;
            self.missing_dirs = self.config.untick_missing_dirs();
            self.dirs_paths = paths.clone();
            match &self.dirs_watch {
                Some(watch) => watch.set(paths, self.missing_dirs.clone()),
                None => {
                    let look = |paths: &Vec<PathBuf>| {
                        paths.iter().map(|d| !d.is_dir()).collect::<Vec<bool>>()
                    };
                    self.dirs_watch = Some(Watch::new(
                        ctx,
                        DIRS_RECHECK,
                        paths,
                        self.missing_dirs.clone(),
                        look,
                    ));
                }
            }
        } else if let Some(missing) = self.dirs_watch.as_ref().and_then(Watch::take) {
            for (dir, gone) in self.config.export_dirs.iter_mut().zip(&missing) {
                if *gone {
                    dir.selected = false;
                }
            }
            self.missing_dirs = missing;
        }
    }

    /// The ticked folders, as last looked at.
    pub(super) fn ticked_dirs(&self) -> Vec<PathBuf> {
        self.config
            .export_dirs
            .iter()
            .enumerate()
            .filter(|(k, d)| d.selected && !self.missing_dirs.get(*k).copied().unwrap_or(false))
            .map(|(_, d)| d.path.clone())
            .collect()
    }

    /// Export can go: a folder is ticked, or there is none yet (it is asked for).
    pub(super) fn folders_ready(&self) -> bool {
        self.config.export_dirs.is_empty() || !self.ticked_dirs().is_empty()
    }

    /// The template the next export is named with: the name typed into the
    /// export panel, else the setting's.
    fn name_template(&self) -> &str {
        self.config
            .export_name
            .as_deref()
            .unwrap_or(&self.config.name_template)
    }

    /// What the next export's file is called, without its extension and
    /// the number a taken name gets: `typed` (the name window) or the
    /// template filled in, made fit for a file and, in `dir`, for its path.
    fn planned_name(
        &self,
        doc: &Doc,
        typed: Option<&str>,
        dir: Option<&Path>,
        container: export::Container,
    ) -> export::CleanName {
        let template = typed.unwrap_or(self.name_template());
        let mut clean = export::render_fragment(
            template,
            &doc.media.info.path,
            doc.sel,
            (1, 1),
            &export::Stamp::now(),
        );
        if let Some(dir) = dir {
            clean.name = export::fit_length(&clean.name, dir, container);
        }
        clean
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        self.export_named(ctx, None);
    }

    /// Exports the cut. `named`: the name settled in a window; `None` asks
    /// for it first when «Спрашивать имя перед экспортом» is on, else takes
    /// the template, and asks only when there is such a file.
    pub(super) fn export_named(&mut self, ctx: &egui::Context, named: Option<outcome::Named>) {
        if !self.can_start_export() || self.doc.is_none() || self.file_held() {
            return;
        }
        let Ok(tools) = self.tools.clone() else {
            return;
        };
        // A key pressed with «Экспорт» greyed out: the reason, not a failure.
        if let Some(why) = self.range_problem() {
            self.notice = Some((why, false, Instant::now()));
            return;
        }
        if self.codec_missing() {
            self.notice = Some((t("av1.unavailable").into(), false, Instant::now()));
            return;
        }
        // The first export: ask where to.
        if self.config.export_dirs.is_empty() && !self.add_export_dir() {
            return;
        }
        self.dirs_stale = true;
        self.refresh_export_dirs(ctx);
        let mut dirs = self.config.selected_export_dirs().into_iter();
        let Some(dir) = dirs.next() else {
            self.folder_warning = Some(Instant::now());
            self.notice = Some((t("folders.pick_export_dot").into(), false, Instant::now()));
            return;
        };
        let copy_to: Vec<PathBuf> = dirs.collect();
        let Some(doc) = &self.doc else { return };
        let settings = self.export_settings(doc);
        let container = export::container_for(&doc.media.info, &settings);
        if named.is_none() && self.config.ask_name_before_export {
            let name = self.planned_name(doc, None, Some(&dir), container).name;
            self.name_ask = Some(dialog::NameAsk::new(name));
            return;
        }
        let base = match &named {
            Some(n) if n.asked.is_some() => n.text.clone(),
            _ => {
                let typed = named.as_ref().map(|n| n.text.as_str());
                self.planned_name(doc, typed, Some(&dir), container).name
            }
        };
        let file = format!("{base}.{}", container.extension());
        let from_window = named.as_ref().is_some_and(|n| n.asked.is_none());
        if !from_window {
            let taken: Vec<PathBuf> = std::iter::once(&dir)
                .chain(&copy_to)
                .map(|d| d.join(&file))
                .filter(|f| f.is_file())
                .collect();
            let asked = named.as_ref().and_then(|n| n.asked.as_deref());
            if taken.iter().any(|f| !asked.unwrap_or_default().contains(f)) {
                let source = doc.media.info.path.clone();
                let mut numbered: Vec<String> = Vec::new();
                for d in taken.iter().filter_map(|f| f.parent()) {
                    let free = export::output_path_base(d, &base, container, Path::exists);
                    let name = file_name(&free);
                    if !numbered.contains(&name) {
                        numbered.push(name);
                    }
                }
                self.taken_ask = Some(dialog::TakenAsk {
                    own: taken.iter().any(|f| trash::same_file(f, &source)),
                    base,
                    files: taken,
                    numbered,
                    source,
                });
                ctx.request_repaint();
                return;
            }
        }
        let replace = match &named {
            Some(n) if n.overwrite => n.asked.clone().unwrap_or_else(|| vec![dir.join(&file)]),
            _ => Vec::new(),
        };
        let again = outcome::Again {
            named: named.clone(),
            encoder: self.encoder_override,
            dir: dir.clone(),
            cut: doc.sel,
            took: None,
            key: None,
        };
        self.player.stop();
        let Some(doc) = &self.doc else { return };
        // For «Скопировать отчёт»: what the export encodes with.
        framecut_core::report::set_encoder(&match settings.format {
            config::OutputFormat::Mp4 if settings.mode == ExportMode::Fast => "copy".to_string(),
            config::OutputFormat::Mp4 => format!("{:?} {:?}", settings.encoder, settings.codec),
            config::OutputFormat::WebM => "libvpx-vp9".to_string(),
            config::OutputFormat::Gif => "gif".to_string(),
        });
        let job = Job {
            info: (*doc.media.info).clone(),
            start: doc.sel.0,
            end: doc.sel.1,
            settings,
            dir,
            log_dir: self.log_dir.clone(),
            work_dir: std::env::temp_dir(),
            suffix: export::CUT_SUFFIX.into(),
            name: Some(base),
            copy_to,
            replace,
        };
        let file = doc
            .media
            .info
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        let (token, ctx2) = (cancel.clone(), ctx.clone());
        let thread = std::thread::spawn(move || {
            let progress_tx = tx.clone();
            let progress_ctx = ctx2.clone();
            let started = Instant::now();
            let result = export::run(&tools, &job, &token, move |stage| {
                let _ = progress_tx.send(ExportMsg::Stage(stage));
                anim::progress_came(&progress_ctx);
            });
            crate::perf::log(format_args!(
                "export {:?} with {:?}, {:.1} s of video: {:.2} s, {}",
                job.settings.mode,
                job.settings.encoder,
                job.end - job.start,
                started.elapsed().as_secs_f64(),
                if result.is_ok() { "done" } else { "failed" }
            ));
            let _ = tx.send(ExportMsg::Finished(result));
            ctx2.request_repaint();
        });
        // Stopped halfway, the line about the file before comes back.
        match &mut self.done_view {
            Some(view) => view.fold(),
            None => self.last_done = None,
        }
        self.again = Some(again);
        self.trash_note = None;
        self.log_view = None;
        self.cancel_confirm = false;
        let estimate = self
            .time_job()
            .and_then(|j| timing::estimate(&j, &self.config.encode_speeds));
        // The panel's encoder was for this export only.
        self.encoder_override = None;
        self.export = ExportState::Running {
            cancel,
            rx,
            thread,
            stage: Stage::Preparing,
            climb: outcome::Climb::default(),
            file,
            mode: self.encoding_mode(),
            started: Instant::now(),
            estimate,
        };
    }

    /// What the next export's time is estimated from; `None` when there is
    /// nothing to go by.
    pub(super) fn time_job(&self) -> Option<timing::Job> {
        let doc = self.doc.as_ref()?;
        let (start, end) = doc.sel;
        if end <= start {
            return None;
        }
        let info = &doc.media.info;
        let settings = self.export_settings(doc);
        let source = (info.video.width, info.video.height, info.video.fps());
        let mode = self.encoding_mode();
        let output = match self.config.mode {
            ExportMode::Fast => source,
            ExportMode::Precise => {
                let o = export::precise_out(info, &settings);
                (o.width, o.height, o.fps)
            }
            ExportMode::FitSize => {
                let plan = self.fit_plan()?.ok()?;
                (
                    plan.width,
                    plan.height,
                    if plan.fps_reduced {
                        sizefit::REDUCED_FPS
                    } else {
                        source.2
                    },
                )
            }
        };
        let bytes = if mode == ExportMode::Fast {
            self.current_estimate().0?.bytes
        } else {
            0
        };
        Some(timing::Job {
            mode,
            encoder: settings.encoder,
            codec: settings.codec,
            seconds: end - start,
            source,
            output,
            bytes,
            two_pass: mode == ExportMode::FitSize && settings.encoder == Encoder::Cpu,
        })
    }

    /// «Около 40 с · кодирует NVIDIA», recomputed [`TIME_DEBOUNCE`] after the
    /// settings last changed; `None` when there is nothing to estimate.
    pub(super) fn time_text(&mut self, ctx: &egui::Context) -> Option<String> {
        let job = self.time_job();
        let line = &mut self.time_line;
        if line.job != job {
            line.job = job;
            line.since = Some(Instant::now());
        }
        let job = line.job?;
        if let Some(since) = line.since {
            let left = TIME_DEBOUNCE.saturating_sub(since.elapsed());
            if left.is_zero() {
                line.shown = timing::estimate(&job, &self.config.encode_speeds);
                line.since = None;
            } else {
                ctx.request_repaint_after(left);
            }
        }
        let estimate = line.shown.as_ref()?;
        Some(timing::line(estimate, job.mode, job.encoder))
    }

    fn poll_export(&mut self, ctx: &egui::Context) {
        let ExportState::Running {
            rx,
            stage,
            climb,
            started,
            estimate,
            ..
        } = &mut self.export
        else {
            return;
        };
        let (started, estimate) = (*started, estimate.clone());
        let mut finished = None;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ExportMsg::Stage(s) => {
                    climb.to(jobs::stage_fraction(&s));
                    *stage = s;
                }
                ExportMsg::Finished(result) => finished = Some(result),
            }
        }
        // Copying is not stopped halfway: nothing to ask about either.
        if matches!(stage, Stage::Copying { .. }) {
            self.cancel_confirm = false;
        }
        if finished.is_some() {
            self.cancel_confirm = false;
            let key = self.export_key();
            if let Some(again) = &mut self.again {
                again.took = Some(started.elapsed().as_secs_f64());
                again.key = key;
            }
        }
        match finished {
            Some(Ok(done)) => {
                if let Some(encoder) = done.failed_encoder {
                    self.remember_failed_encoder(self.config.codec, encoder);
                }
                // How long it really took corrects the next estimates of its
                // kind; not when another encoder took over halfway.
                if let Some(estimate) = &estimate
                    && !done.fell_back
                {
                    timing::learn(
                        &mut self.config.encode_speeds,
                        estimate,
                        started.elapsed().as_secs_f64(),
                    );
                    self.time_line = TimeLine::default();
                }
                self.tell_finished(ctx, std::slice::from_ref(&done.path), None);
                // The full window's card says it itself.
                if let Some(warning) = &done.warning
                    && self.mode != Mode::Full
                {
                    self.notice = Some((warning.clone(), false, Instant::now()));
                }
                // Only the finished file, under its final name.
                if self.config.auto_copy_to_clipboard {
                    self.copy_to_clipboard(ctx, done.path.clone());
                }
                let saved = done.path.clone();
                let report = CopyReport::of(&done.copies);
                // «Убрать исходник в корзину»: only when every folder has the
                // file, it is as long as asked for, and it is not the source.
                if let Some(source) = self.doc.as_ref().map(|d| d.media.info.path.clone()) {
                    let results: Vec<PathBuf> = std::iter::once(done.path.clone())
                        .chain(
                            done.copies
                                .iter()
                                .filter_map(|c| c.result.as_ref().ok().cloned()),
                        )
                        .collect();
                    let made_lately = self.config.recent_outputs.clone();
                    let check = trash::Check {
                        enabled: self.config.trash_source_after_export,
                        source: &source,
                        results: &results,
                        all_folders: report.is_none(),
                        duration_ok: done.length_ok,
                        made_lately: &made_lately,
                    };
                    for made in &results {
                        self.config.remember_output(made);
                    }
                    self.dispose_source(check, dialog::TrashFrom::Export);
                }
                if self.mode == Mode::Full {
                    let mut view = outcome::DoneView::of(&done, &self.config, self.again.as_ref());
                    // The question about the source is asked in the card too.
                    view.ask = self
                        .trash_asks
                        .iter()
                        .position(|a| a.from == dialog::TrashFrom::Export)
                        .and_then(|k| self.trash_asks.remove(k));
                    self.done_view = Some(view);
                } else {
                    // A failed folder has its own card, else there is «Готово».
                    self.copy_report = report;
                }
                self.last_done = Some(done);
                self.export = ExportState::Idle;
                // With a failed folder the compact window stays to say so;
                // with the trash question up, it waits for the answer.
                if self.mode == Mode::Compact && self.copy_report.is_none() {
                    if self.trash_asks.is_empty() {
                        self.after_compact_save(ctx, saved);
                    } else {
                        self.after_trash = Some(saved);
                    }
                }
            }
            Some(Err(failure)) if failure.cancelled => self.export = ExportState::Idle,
            Some(Err(failure)) => {
                self.tell_finished(ctx, &[], Some(&failure.message));
                self.export = ExportState::Failed(failure);
            }
            None => {}
        }
    }

    /// Files are made (or one failed): with the window in the background the
    /// taskbar button blinks and a system notification says so (Settings →
    /// Export → «Уведомлять»); the sound, when on, plays either way.
    fn tell_finished(&mut self, ctx: &egui::Context, made: &[PathBuf], failed: Option<&str>) {
        if failed.is_none() && self.config.sound_on_export {
            self.taskbar.beep();
        }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if !self.config.notify_on_export || focused {
            return;
        }
        self.taskbar.flash();
        let (title, text) = match (made, failed) {
            ([path], None) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let size = std::fs::metadata(path).map_or(0, |m| m.len());
                let dir = path
                    .parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default();
                (tr!("notify.done", name = name, size = size_text(size)), dir)
            }
            (made, None) => {
                let size: u64 = made
                    .iter()
                    .filter_map(|p| std::fs::metadata(p).ok())
                    .map(|m| m.len())
                    .sum();
                (
                    trn!("notify.done_many", made.len() as u64, count = made.len()),
                    size_text(size),
                )
            }
            (_, Some(reason)) => (
                t("notify.failed").to_string(),
                reason.lines().next().unwrap_or_default().to_string(),
            ),
        };
        self.taskbar.notify(&title, &text);
        ctx.request_repaint();
    }

    /// The source of a finished export or conversion: to the Recycle Bin when
    /// every condition holds (asking first, unless told not to), otherwise
    /// kept, and the result says why.
    fn dispose_source(&mut self, check: trash::Check, from: dialog::TrashFrom) {
        match trash::verdict(&check, trash::bin_available) {
            Ok(()) => {
                let ask = dialog::TrashAsk {
                    source: check.source.to_path_buf(),
                    size: std::fs::metadata(check.source).map_or(0, |m| m.len()),
                    from,
                };
                if self.config.trash_confirm {
                    self.trash_asks.push_back(ask);
                } else {
                    self.trash_now(ask);
                }
            }
            Err(keep) => self.set_trash_note(from, keep.note()),
        }
    }

    fn set_trash_note(&mut self, from: dialog::TrashFrom, note: Option<String>) {
        let Some(note) = note else { return };
        match from {
            dialog::TrashFrom::Export => self.trash_note = Some(note),
            // Said by itself (see files.rs).
            dialog::TrashFrom::List => {}
            dialog::TrashFrom::Job(k) => {
                if let Some(item) = self.jobs.items.get_mut(k) {
                    item.note = Some(match item.note.take() {
                        Some(before) => format!("{before}\n{note}"),
                        None => note,
                    });
                }
            }
        }
    }

    /// Moves the source to the Recycle Bin. When it was open, it closes; its
    /// card in «Недавние» then shows it gone.
    fn trash_now(&mut self, ask: dialog::TrashAsk) {
        let note = match trash::move_to_trash(&ask.source) {
            Ok(()) => {
                self.file_gone(&ask.source);
                t("trash.moved").to_string()
            }
            Err(reason) => tr!("trash.failed", reason = reason),
        };
        self.set_trash_note(ask.from, Some(note));
    }

    /// The taskbar button shows how far the export or the compressing is.
    fn taskbar_upkeep(&mut self, ctx: &egui::Context) {
        let progress = match &self.export {
            ExportState::Running { climb, .. } => Some(climb.shown),
            _ => self.jobs.progress(),
        };
        self.taskbar
            .progress(progress.filter(|_| self.config.notify_on_export));
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if let Some(after) = self.taskbar.upkeep(focused) {
            ctx.request_repaint_after(after);
        }
    }

    /// A row of the file panel let go outside the panel opens that video.
    fn drop_dragged_row(&mut self, ctx: &egui::Context) {
        browser::paint_drag(ctx);
        if !ctx.input(|i| i.pointer.any_released()) {
            return;
        }
        let outside = ctx
            .pointer_latest_pos()
            .is_some_and(|p| !self.browser_rect.is_some_and(|r| r.contains(p)));
        if let Some(dragged) = egui::DragAndDrop::take_payload::<DraggedVideo>(ctx)
            && outside
            && self.tools.is_ok()
        {
            self.open(ctx, dragged.0.clone());
        }
    }

    /// A cut was saved in the compact window: the next file, or done.
    fn after_compact_save(&mut self, ctx: &egui::Context, saved: PathBuf) {
        let name = saved
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if self.open_next_in_queue(ctx) {
            self.notice = Some((tr!("queue.saved_next", name = name), true, Instant::now()));
            return;
        }
        match self.config.after_save {
            AfterSave::Close => self.close_window(ctx),
            AfterSave::Notice => {
                let lasts =
                    std::time::Duration::from_secs_f32(self.config.notice_seconds.clamp(1.0, 60.0));
                self.done_notice = Some((
                    saved,
                    Instant::now() + lasts,
                    self.config.auto_copy_to_clipboard,
                ));
            }
        }
    }

    fn set_export_mode(&mut self, mode: ExportMode) {
        if mode == self.config.mode {
            return;
        }
        self.config.mode = mode;
        if self.fast()
            && let Some(doc) = &mut self.doc
            && let Some(k) = lock(&doc.media.index).keyframe_at_or_before(doc.sel.0)
        {
            doc.sel.0 = k;
        }
    }

    fn fit_plan(&self) -> Option<Result<sizefit::Plan, sizefit::Refusal>> {
        let doc = self.doc.as_ref()?;
        // A GIF fits a size by its own steps (see `gif_fit_status`).
        let gif = self.config.output_format == config::OutputFormat::Gif;
        (self.config.mode == ExportMode::FitSize && !gif).then(|| {
            let settings = Settings {
                mode: ExportMode::FitSize,
                encoder: Encoder::Cpu,
                ..self.export_settings(doc)
            };
            export::fit_plan(&doc.media.info, &settings, doc.sel.0, doc.sel.1)
        })
    }

    /// The expected size of the current selection with the current settings,
    /// and whether it is still being refined.
    fn current_estimate(&self) -> (Option<Estimate>, bool) {
        let Some(doc) = self.doc.as_ref() else {
            return (None, false);
        };
        let settings = self.export_settings(doc);
        let sizes = doc.media.sizes.get();
        let est = estimate::estimate(&estimate::Input {
            info: &doc.media.info,
            settings: &settings,
            start: doc.sel.0,
            end: doc.sel.1,
            sizes,
            keyframe: lock(&doc.media.index).keyframe_at_or_before(doc.sel.0),
        });
        let refining = sizes.is_none()
            && !doc
                .media
                .sizes_failed
                .load(std::sync::atomic::Ordering::Relaxed);
        (est, refining)
    }

    fn compact_can_save(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.sel.1 > d.sel.0)
            && self.folders_ready()
            && matches!(self.export, ExportState::Idle)
            && !matches!(self.fit_plan(), Some(Err(_)))
    }

    fn handle_job_actions(&mut self, ctx: &egui::Context, actions: Vec<jobs::Action>) {
        for action in actions {
            match action {
                jobs::Action::Reveal(p) => {
                    let _ = process::reveal_in_file_manager(&p);
                }
                jobs::Action::Open(p) => {
                    let _ = process::open_with_default_app(&p);
                }
                jobs::Action::Copy(paths) => self.copy_files_to_clipboard(ctx, paths),
                jobs::Action::OpenPrecise(path) => {
                    self.set_mode(ctx, Mode::Full);
                    self.set_export_mode(ExportMode::Precise);
                    self.open(ctx, path);
                }
                jobs::Action::Dismiss => {
                    if self.mode == Mode::Jobs {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    } else {
                        self.jobs = Jobs::default();
                    }
                }
            }
        }
    }

    /// The compressing list over the editor.
    fn jobs_window(&mut self, ctx: &egui::Context) {
        if self.jobs.is_empty() || self.jobs_hidden {
            return;
        }
        let mut actions = Vec::new();
        let mut open = true;
        let shown = egui::Window::new(self.jobs.title())
            .title_bar(false)
            .fade_in(false)
            .fade_out(false)
            // Top right, clear of the timeline and the save button.
            .anchor(
                egui::Align2::RIGHT_TOP,
                [
                    -16.0,
                    if self.mode == Mode::Compact {
                        48.0
                    } else {
                        56.0
                    },
                ],
            )
            .resizable(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                ui.set_width(380.0 - 2.0 * f32::from(ui.style().spacing.window_margin.left));
                open = !widgets::window_header(ui, self.jobs.title(), Some(&mut self.jobs_folded));
                let jobs = &mut self.jobs;
                if let Some(a) =
                    anim::reveal(ui, egui::Id::unique("jobs-list"), !self.jobs_folded, |ui| {
                        jobs.ui(ui, 220.0)
                    })
                {
                    actions = a;
                }
            });
        if let Some(shown) = shown {
            anim::layer(
                ctx,
                egui::Id::unique("jobs-window"),
                shown.response.layer_id,
                false,
            );
        }
        if !open {
            // Hidden only; the work goes on and the list comes back with new files.
            self.jobs_hidden = true;
        }
        self.handle_job_actions(ctx, actions);
    }

    /// The whole window when only compressing.
    fn jobs_panel(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.jobs.is_empty() {
            widgets::text(ui, t("jobs.none"), theme::font(theme::SIZE_BODY), MUTED);
            return;
        }
        if let Some(at) = self.jobs_close_at {
            let left = at.saturating_duration_since(Instant::now());
            ui.horizontal(|ui| {
                widgets::text(
                    ui,
                    tr!("jobs.closing_in", seconds = left.as_secs() + 1),
                    theme::font(theme::SIZE_BODY),
                    TEXT,
                );
                if widgets::link(ui, t("jobs.keep_open"), false).clicked() {
                    self.jobs_close_at = None;
                }
            });
        }
        let actions = self.jobs.ui(ui, ui.available_height() - 36.0);
        self.handle_job_actions(&ctx, actions);
    }

    /// Moves the compressing on, and closes its window once everything is done.
    fn poll_jobs(&mut self, ctx: &egui::Context) {
        let Ok(tools) = self.tools.clone() else {
            if self.jobs.busy() {
                self.jobs.cancel_all();
                self.notice = Some((t("jobs.no_ffmpeg").into(), false, Instant::now()));
            }
            return;
        };
        let known = lock(&self.encoders).clone();
        let was_busy = self.jobs.busy();
        let finished = self.jobs.poll(&tools, &self.config, known.as_ref(), ctx);
        // Every file failed: nothing to put on the clipboard, but it is told.
        if was_busy && !self.jobs.busy() && finished.is_none() && self.jobs.any_failed() {
            self.tell_finished(ctx, &[], Some(t("jobs.some_failed")));
        }
        for (codec, encoder) in std::mem::take(&mut self.jobs.failed_encoders) {
            self.remember_failed_encoder(codec, encoder);
        }
        // «Убрать MKV после конвертации»: the same conditions and question.
        for c in std::mem::take(&mut self.jobs.converted) {
            let results = [c.made.clone()];
            let made_lately = self.config.recent_outputs.clone();
            let check = trash::Check {
                enabled: self.config.trash_source_after_remux,
                source: &c.source,
                results: &results,
                all_folders: true,
                duration_ok: c.warning.is_none(),
                made_lately: &made_lately,
            };
            self.config.remember_output(&c.made);
            self.dispose_source(check, dialog::TrashFrom::Job(c.index));
        }
        if let Some(finished) = finished {
            for made in &finished {
                self.config.remember_output(made);
            }
            let failed = self
                .jobs
                .any_failed()
                .then(|| t("jobs.some_failed").to_string());
            self.tell_finished(ctx, &finished, failed.as_deref());
            if self.config.auto_copy_to_clipboard {
                self.copy_files_to_clipboard(ctx, finished);
            }
        }
        if self.mode == Mode::Jobs
            && !self.jobs.is_empty()
            && !self.jobs.needs_window()
            && !self.jobs.any_failed()
            && self.trash_asks.is_empty()
        {
            if self.jobs_close_at.is_none() {
                let lasts =
                    std::time::Duration::from_secs_f32(self.config.notice_seconds.clamp(1.0, 60.0));
                self.jobs_close_at = Some(Instant::now() + lasts);
            }
            if let Some(at) = self.jobs_close_at {
                let left = at.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                ctx.request_repaint_after(next_second(left));
            }
        }
    }

    /// The window's ✕ while files are compressed elsewhere keeps their list open.
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.mode != Mode::Jobs
            && self.jobs.needs_window()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.hidden {
                // Closed from the taskbar: the list comes up, to say why.
                self.bring_up(ctx);
            }
            self.close_window(ctx);
        }
    }

    /// Keeps the compact window's size for the next time, once it settles.
    /// Least sizes of the window and panels for what is open; until the first
    /// frame has measured them, the old fixed ones.
    fn minimums(&self) -> minimums::Minimums {
        self.mins.map_or(
            minimums::Minimums {
                left_w: config::PANEL_LEFT_W.default,
                right_w: config::PANEL_RIGHT_W.default,
                center_w: theme::CENTER_MIN_W,
                bar_w: FULL_MIN[0],
                full: FULL_MIN.into(),
                compact: COMPACT_MIN.into(),
            },
            |(_, m)| m,
        )
    }

    /// Measures what the open file needs (once per kind of file), raises panel
    /// widths saved under it and tells the system the window's least size.
    fn update_minimums(&mut self, ctx: &egui::Context) {
        let content = self
            .doc
            .as_ref()
            .map_or_else(minimums::Content::default, |doc| minimums::Content {
                hours: doc.media.info.duration >= 3600.0,
                audio_tracks: doc.media.info.audio.len(),
                lang: i18n::current(),
            });
        if self.mins.is_none_or(|(seen, _)| seen != content) {
            let m = ctx.fonts_mut(|fonts| minimums::Minimums::measure(fonts, content));
            trace!("ui: least sizes {m:?}");
            self.mins = Some((content, m));
            // A width saved narrower than its panel's content now needs grows to it.
            self.config.panel_left_w = self.config.panel_left_w.max(m.left_w);
            self.config.panel_right_w = self.config.panel_right_w.max(m.right_w);
            self.sizes.left_w = self.sizes.left_w.max(m.left_w);
            self.sizes.right_w = self.sizes.right_w.max(m.right_w);
        }
        self.send_min_size(ctx);
    }

    /// The window's least size for its mode, told to the system when it changed.
    fn send_min_size(&mut self, ctx: &egui::Context) {
        let m = self.minimums();
        let least = match self.mode {
            Mode::Full => m.full,
            Mode::Compact => m.compact,
            Mode::Jobs => JOBS_MIN.into(),
        };
        if self.min_sent != Some(least) {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(least));
            self.min_sent = Some(least);
            // The system keeps the least size only while the edges are
            // dragged: a window opened smaller (a size saved by an older
            // version) grows to it here.
            let (inner, maximized) = ctx.input(|i| {
                (
                    i.viewport().inner_rect,
                    i.viewport().maximized.unwrap_or(false),
                )
            });
            if let Some(inner) = inner
                && !maximized
                && (inner.width() < least.x || inner.height() < least.y)
            {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(inner.size().max(least)));
            }
        }
    }

    /// After [`IDLE_UNLOAD`] minimized, with no input, no playback and no
    /// export: the decoding prepared ahead (its ffmpeg processes), the
    /// pictures kept in memory and the thumbnails' textures go. A window in
    /// view keeps them, so that Play starts at once. Once it is back, they
    /// are made again: playback is prepared in the background before Play.
    fn unload_when_idle(&mut self, ctx: &egui::Context) {
        // A minimized window gets no input: egui still has the events of the
        // last frame shown, which say nothing.
        let input = ctx.input(|i| i.viewport().minimized != Some(true));
        let working = self.player.is_playing()
            || matches!(self.export, ExportState::Running { .. })
            || self.jobs.busy()
            || self.doc.as_ref().is_some_and(|d| d.reverse.is_some());
        if input || working {
            self.last_active = Instant::now();
            self.idle_timer.active(self.last_active);
            if self.unloaded {
                // Back: playback is prepared again from the next frame, in the background.
                self.unloaded = false;
                ctx.request_repaint();
            }
        }
        let idle = self.last_active.elapsed();
        if self.unloaded || idle < IDLE_UNLOAD {
            return;
        }
        trace!(
            "ui: idle for {} s, letting the decoders and pictures go",
            idle.as_secs()
        );
        self.unloaded = true;
        self.player.stop();
        if let Some(doc) = &mut self.doc {
            doc.pictures.clear();
            doc.settled.reset();
            doc.media.thumbs.unload();
        }
        self.list_thumbs.forget();
    }

    /// The window was just minimized: from now on only what must not wait
    /// for it goes on (see [`eframe::App::logic`]).
    fn hide(&mut self) {
        trace!("ui: minimized");
        self.hidden = true;
        // Time without a frame counts from here, not from the last input.
        self.last_active = Instant::now();
        self.idle_timer.active(self.last_active);
        // Playing backward shows pictures only: nobody sees them.
        if self.shuttle.is_some_and(|s| !s.forward) {
            self.stop_shuttle();
        }
    }

    /// The window is back: what waited for it.
    fn unhide(&mut self, ctx: &egui::Context) {
        trace!("ui: back from minimized");
        self.hidden = false;
        // What was said meanwhile is there to read.
        if let Some((_, _, since)) = &mut self.notice {
            *since = Instant::now();
        }
        if std::mem::take(&mut self.close_due) {
            self.close_window(ctx);
        }
        for command in std::mem::take(&mut self.held) {
            self.handle_command(ctx, command);
        }
    }

    /// Minimized: closes the window when it was to close by itself, as it
    /// does in view.
    fn close_hidden(&mut self, ctx: &egui::Context) {
        if let Some((_, until, _)) = &self.done_notice {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.close_window(ctx);
            } else {
                ctx.request_repaint_after(left);
            }
        }
        // The files it stayed for are done; a failed one waits to be read.
        if self.close_due && !self.jobs.needs_window() && !self.jobs.any_failed() {
            self.close_due = false;
            self.close_window(ctx);
        }
    }

    /// Keeps where the window is, for the next start: in the full and the
    /// compact mode each its own place.
    fn remember_place(&mut self) {
        const SETTLE: std::time::Duration = std::time::Duration::from_millis(600);
        let Some(hwnd) = self.hwnd else { return };
        if self.mode_changed.is_some_and(|t| t.elapsed() < SETTLE) {
            return;
        }
        let Some((now, maximized, minimized)) = crate::winframe::read(hwnd) else {
            return;
        };
        let slot = match self.mode {
            Mode::Full => &mut self.config.window_full,
            Mode::Compact => &mut self.config.window_compact,
            Mode::Jobs => return,
        };
        let next = crate::winframe::remembered(*slot, now, maximized, minimized);
        if next != *slot {
            *slot = next;
        }
    }

    fn remember_compact_size(&mut self, ctx: &egui::Context) {
        if self.mode != Mode::Compact {
            return;
        }
        let (rect, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (
                v.inner_rect,
                v.maximized.unwrap_or(false),
                v.minimized.unwrap_or(false),
            )
        });
        let Some(rect) = rect.filter(|_| !maximized && !minimized) else {
            return;
        };
        let size = [rect.width().round(), rect.height().round()];
        let least = self.minimums().compact;
        if size[0] < least.x.floor()
            || size[1] < least.y.floor()
            || size == self.config.compact_size
        {
            self.size_seen = None;
            return;
        }
        match self.size_seen {
            Some((seen, since)) if seen == size => {
                if since.elapsed() > std::time::Duration::from_millis(700) {
                    self.config.compact_size = size;
                    self.size_seen = None;
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
            }
            _ => {
                self.size_seen = Some((size, Instant::now()));
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
    }

    /// What the settings window keeps going around it: the Explorer menu in
    /// step with the «Сжать до» sizes, the menu's state and the update check.
    fn settings_upkeep(&mut self, ctx: &egui::Context, sizes_before: &[f64]) {
        let exe = std::env::current_exe();
        if config::menu_sizes(&self.config) != sizes_before
            && self.shell_state == Some(shellmenu::State::Current)
        {
            self.menu_dirty = true;
        }
        // The menu shows the sizes: keep it in step, once the value is set.
        if self.menu_dirty
            && !ctx.input(|i| i.pointer.any_down())
            && let Ok(exe) = &exe
        {
            self.menu_dirty = false;
            let _ = shellmenu::register(shellmenu::CLASSES, exe, &config::menu_sizes(&self.config));
            self.shell_state = None;
        }
        if self.shell_state.is_none()
            && let Ok(exe) = &exe
        {
            self.look_up_shell_menu(exe);
        }
    }

    /// What the program's caches take on disk (looked up once per opening of the settings).
    /// What the disk cache takes; `None` while it is being counted.
    fn cache_bytes(&mut self, ctx: &egui::Context) -> Option<u64> {
        if self.cache_clearing.is_some() {
            return None;
        }
        let used = self.cache_used.get_or_insert_with(|| {
            let slot = Arc::new(OnceLock::new());
            let (out, ctx) = (slot.clone(), ctx.clone());
            process::spawn_background("cache size", move || {
                let _ = out.set(config::cache_root().map_or(0, |root| cache::total(&root)));
                ctx.request_repaint();
            });
            slot
        });
        used.get().copied()
    }

    /// Empties the disk cache but for the open video's folder; it is all made
    /// again when needed.
    fn clear_caches(&mut self, ctx: &egui::Context) {
        let Some(root) = config::cache_root() else {
            return;
        };
        self.list_thumbs.forget();
        let keep = self.doc.as_ref().and_then(|d| d.media.cache_dir.clone());
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        process::spawn_background("cache clear", move || {
            let _ = tx.send(cache::clear(&root, keep.as_deref()));
            ctx.request_repaint();
        });
        self.cache_clearing = Some(rx);
    }

    /// The end of «Очистить», and a new limit from the settings.
    fn cache_upkeep(&mut self) {
        if let Some(rx) = &self.cache_clearing {
            match rx.try_recv() {
                Ok(freed) => {
                    self.cache_clearing = None;
                    self.cache_used = None;
                    self.notice = Some((
                        tr!("set.cache_cleared", size = size_text(freed)),
                        true,
                        Instant::now(),
                    ));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cache_clearing = None;
                    self.notice =
                        Some((tr!("set.cache_failed", error = "?"), false, Instant::now()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.config.cache_limit_mb != self.cache_limit_applied {
            self.cache_limit_applied = self.config.cache_limit_mb;
            let limit = cache_limit(&self.config);
            self.list_thumbs.set_limit(limit);
            if let Some(root) = config::cache_root() {
                let keep = self.doc.as_ref().and_then(|d| d.media.cache_dir.clone());
                process::spawn_background("cache limit", move || {
                    cache::enforce_limit(&root, limit, keep.as_deref());
                });
            }
            self.cache_used = None;
        }
    }
    /// The window or a panel is being resized: no new thumbnails yet. Wakes
    /// up when they may be asked for.
    fn thumbs_held(&self, ctx: &egui::Context) -> bool {
        if self.splitting {
            return true;
        }
        match self.resized_at.map(|t| t.elapsed()) {
            Some(since) if since < RESIZE_SETTLE => {
                ctx.request_repaint_after(RESIZE_SETTLE - since);
                true
            }
            _ => false,
        }
    }

    /// What may move this frame (see [`anim`]). `cpu`: how long the last
    /// frame took; a long run of slow ones turns the transitions off until
    /// the next start, and says so in the log.
    fn set_motion(&mut self, ctx: &egui::Context, cpu: Option<f32>) {
        let busy = self.player.is_playing()
            || matches!(self.export, ExportState::Running { .. })
            || self.jobs.busy();
        let (focused, minimized) = ctx.input(|i| {
            (
                i.viewport().focused.unwrap_or(true),
                i.viewport().minimized.unwrap_or(false),
            )
        });
        let mut enabled = self.config.animations && !self.anim_watch.tripped;
        if focused && !self.anim_front {
            self.system_anim = anim::system_allows();
        }
        self.anim_front = focused;
        let mut gate = anim::Gate::of(enabled, focused && !minimized, busy);
        gate.cards &= self.system_anim;
        if gate.ui && self.anim_watch.frame(cpu, ctx.input(|i| i.time)) {
            enabled = false;
            // Seconds since 1970, as the export logs name themselves.
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let line = format!(
                "[{stamp}] interface animations off until restart: frames over {:.0} ms for {:.0} s in a row",
                anim::SLOW_FRAME * 1000.0,
                anim::SLOW_FOR
            );
            trace!("ui: {line}");
            let dir = config::log_dir();
            let _ = std::fs::create_dir_all(&dir);
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("interface.log"))
            {
                use std::io::Write;
                let _ = writeln!(f, "{line}");
            }
        }
        anim::set_gate(ctx, if enabled { gate } else { anim::Gate::default() });
        // egui's own fades (tooltips, menus) follow the setting.
        if self.egui_anim != Some(enabled) {
            self.egui_anim = Some(enabled);
            let time = if enabled { theme::ANIM_EGUI_S } else { 0.0 };
            ctx.style_mut_of(egui::Theme::Dark, |s| s.animation_time = time);
        }
    }

    /// Writes the settings once they settle: a slider dragged or a name
    /// typed is one write, not one per frame.
    fn save_config(&mut self, ctx: &egui::Context) {
        if self.config == self.saved_config {
            self.config_pending = None;
            return;
        }
        let since = match &self.config_pending {
            Some((pending, at)) if *pending == self.config => at.elapsed(),
            _ => {
                self.config_pending = Some((self.config.clone(), Instant::now()));
                std::time::Duration::ZERO
            }
        };
        if since < SAVE_AFTER {
            ctx.request_repaint_after(SAVE_AFTER - since);
            return;
        }
        self.write_config();
    }

    /// Writes the settings now, if they changed.
    fn write_config(&mut self) {
        if self.config == self.saved_config {
            return;
        }
        if let Some(path) = &self.config_path {
            let _ = self.config.save(path);
        }
        self.saved_config = self.config.clone();
        self.config_pending = None;
    }
}

/// Where the encoders of this ffmpeg are remembered.
fn known_path() -> Option<PathBuf> {
    Some(config::cache_root()?.join(encoders::KNOWN_FILE))
}

/// Fills `slot` in the background: what is remembered about the encoders of
/// this ffmpeg build, or (new build, or `again`) a fresh check.
fn look_up_encoders(
    ctx: &egui::Context,
    tools: &FfTools,
    slot: &Arc<Mutex<Option<Known>>>,
    again: bool,
) {
    let (tools, slot, ctx) = (tools.clone(), slot.clone(), ctx.clone());
    std::thread::spawn(move || {
        let started = Instant::now();
        let known = encoders::known(&tools, known_path().as_deref(), again, &CancelToken::new());
        crate::perf::log(format_args!(
            "encoders known in {:.0} ms ({})",
            started.elapsed().as_secs_f64() * 1000.0,
            known.version
        ));
        *lock(&slot) = Some(known);
        ctx.request_repaint();
    });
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
        theme::set_accent(&ctx, self.config.accent);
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
        self.esc_free = self.nothing_takes_esc(&ctx);
        // A panic in a background thread: the window lives on; say so once.
        self.poll_auto_update(&ctx);
        self.update_upkeep(&ctx);
        if crate::crash::take_background().is_some() {
            self.notice = Some((t("error.background").into(), false, Instant::now()));
        }
        self.show_notice(&ctx);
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

/// Until a countdown of whole seconds shows the next number.
fn next_second(left: std::time::Duration) -> std::time::Duration {
    match left.subsec_nanos() {
        0 => std::time::Duration::from_secs(1),
        n => std::time::Duration::from_nanos(n as u64 + 1_000_000),
    }
}
/// Bytes the disk cache may take, from Settings → General → Data.
fn cache_limit(config: &Config) -> u64 {
    config.cache_limit_mb as u64 * 1024 * 1024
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
        };
        assert_eq!(kept.fitted(60.0, 2), Some(kept.clone()));
        // The tracks are not as many now: the cut stays, the tracks as new.
        let other = kept.fitted(60.0, 3).unwrap();
        assert_eq!(other.sel, (10.0, 20.0));
        assert_eq!(other.tracks, vec![TrackSetting::default(); 3]);
        // The file got shorter than the cut: opened as new.
        assert_eq!(kept.fitted(15.0, 2), None);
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
