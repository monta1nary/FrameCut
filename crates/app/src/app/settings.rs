//! The settings window: a dialog over the editor with its sections on the
//! left and their settings on the right. Everything it shows comes from one
//! list of row descriptors, [`rows`]: the sections, the search and every
//! «Сбросить» read it, so a setting is added in one place.

use std::sync::OnceLock;

use eframe::egui::{
    Align, Align2, CornerRadius, Frame, Key, Layout, Margin, Modifiers, Rect, Sense, Stroke,
    UiBuilder, pos2, vec2,
};
use framecut_core::config::{
    CACHE_LIMITS, ExportThreads, FRAME_STEPS, HwDecode, JUMP_STEPS, ListDensity, PreviewQuality,
    UI_SCALES, WaveMode,
};
use framecut_core::i18n::Lang;
use framecut_core::nvidia;

use super::*;
use crate::colorpick;
use crate::icons::{self, Icon};

/// The window's size, and the least it shrinks to in a small window.
const SIZE: egui::Vec2 = egui::vec2(960.0, 640.0);
const MIN_SIZE: egui::Vec2 = egui::vec2(760.0, 520.0);
const HEADER_H: f32 = 48.0;
const NAV_W: f32 = 230.0;
const NAV_PAD: f32 = theme::PAD_CARD;
const NAV_ITEM_H: f32 = 36.0;
/// From one side item to the next.
const NAV_STEP: f32 = 40.0;
const SEARCH_H: f32 = 34.0;
const CONTENT_PAD: f32 = 36.0;

// --- How every row is laid out, in one place, so the rows line up: the
// controls end at the rows' right edge (no margin), «Сбросить» has its slot
// left of each control whether shown or not, the text takes the rest.

/// A row is at least this high: its name, its description and its control.
const ROW_H: f32 = 60.0;
/// Room above and below a row's text and control.
const ROW_PAD: f32 = theme::PAD_CARD;
/// A row is a whole number of these high.
const ROW_GRID: f32 = 4.0;
/// Between a row's text and the «Сбросить» slot.
const TEXT_GAP: f32 = 16.0;
/// The text keeps at least this much: a wider control gets narrower.
const TEXT_MIN_W: f32 = 180.0;
/// From the text to a control that goes under it for want of room.
const UNDER_GAP: f32 = 8.0;
/// «Сбросить»'s slot left of every control, and from the slot to the control.
pub(super) const RESET_SLOT_W: f32 = 72.0;
const RESET_GAP: f32 = 12.0;
/// Controls of the window: segmented switches, fields, chips, buttons.
const CONTROL_H: f32 = theme::CONTROL_H;
/// A row that only matters with the one above: moved in, a line on its left.
const NEST_INDENT: f32 = 16.0;
/// A drop-down list in a row.
const LIST_W: f32 = 240.0;
/// The field of «Закрыть окно через».
const SECONDS_W: f32 = 96.0;
/// «Сжать до»: a chip, the gap between chips, at most this many in a line.
const CHIP_W: f32 = 112.0;
const CHIP_GAP: f32 = 8.0;
const CHIPS_PER_LINE: usize = 3;
/// The accents offered: circles this wide, this far apart, so many in a line
/// (fewer where there is no room).
const SWATCH: f32 = 26.0;
const SWATCH_STEP: f32 = 38.0;
const SWATCHES_PER_LINE: usize = 12;
/// The white ring around the chosen one: from the circle to it, and its line.
const RING_GAP: f32 = 2.0;
const RING: f32 = 2.0;
/// The button of «Свой цвет».
const SWATCH_BUTTON: egui::Vec2 = egui::vec2(56.0, CONTROL_H);
/// The fade under the section's title, over the rows scrolled up to it.
const TITLE_FADE_H: f32 = 12.0;

/// Room a row's control may take in a row `width` wide: what it asks for,
/// leaving the text its least width, the slot and the gaps.
fn control_room(width: f32, wanted: f32) -> f32 {
    wanted
        .min(width - RESET_SLOT_W - RESET_GAP - TEXT_GAP - TEXT_MIN_W)
        .max(0.0)
}

/// Whether a control that wants `wanted` goes under the text of a row `width`
/// wide: beside it, it would be squeezed and its labels cut.
fn goes_under(width: f32, wanted: f32) -> bool {
    control_room(width, wanted) + 0.5 < wanted
}

/// Width of the row's text: what the control, the slot and the gaps leave.
fn text_room(width: f32, control: f32, indent: f32) -> f32 {
    (width - indent - control - RESET_GAP - RESET_SLOT_W - TEXT_GAP).max(120.0)
}

/// «Сбросить»'s slot: left of `control`, on the same middle line. `control`
/// is what the row's layout reports, which is as tall as the row (egui counts
/// the whole height a widget is centred in), so its top says nothing.
fn reset_slot(control: Rect) -> Rect {
    let right = control.left() - RESET_GAP;
    Rect::from_center_size(
        pos2(right - RESET_SLOT_W / 2.0, control.center().y),
        vec2(RESET_SLOT_W, CONTROL_H),
    )
}

/// How many accents go in a line `width` wide.
fn swatches_per_line(width: f32) -> usize {
    let more = ((width - SWATCH) / SWATCH_STEP).floor().max(0.0) as usize;
    (more + 1).min(SWATCHES_PER_LINE)
}

/// What the chosen accent is called.
fn accent_name(config: &Config) -> String {
    let known = theme::ACCENTS.iter().find(|(_, c)| *c == config.accent);
    t(known.map_or("set.accent_custom", |(name, _)| name)).to_string()
}

/// `h` up to a whole number of [`ROW_GRID`].
fn on_grid(h: f32) -> f32 {
    (h / ROW_GRID).ceil() * ROW_GRID
}

/// The sections, in the order of the side list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Section {
    General,
    Export,
    Playback,
    Keys,
    Appearance,
    About,
}

impl Section {
    pub const ALL: [Section; 6] = [
        Section::General,
        Section::Export,
        Section::Playback,
        Section::Keys,
        Section::Appearance,
        Section::About,
    ];

    /// The name it is remembered under in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Section::General => "general",
            Section::Export => "export",
            Section::Playback => "playback",
            Section::Keys => "keys",
            Section::Appearance => "appearance",
            Section::About => "about",
        }
    }

    /// The section remembered as `id`; the first one for anything else.
    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.id() == id)
            .unwrap_or(Section::General)
    }

    /// Beside its name in the side list.
    fn icon(self) -> Icon {
        match self {
            Section::General => Icon::Gear,
            Section::Export => Icon::Export,
            Section::Playback => Icon::Playback,
            Section::Keys => Icon::Keyboard,
            Section::Appearance => Icon::Looks,
            Section::About => Icon::Info,
        }
    }

    pub fn title(self) -> &'static str {
        t(match self {
            Section::General => "settings.section.general",
            Section::Export => "settings.section.export",
            Section::Playback => "settings.section.playback",
            Section::Keys => "settings.section.keys",
            Section::Appearance => "settings.section.appearance",
            Section::About => "settings.section.about",
        })
    }
}

/// One setting: where it is, what it is called and how it is changed.
pub(super) struct Row {
    pub section: Section,
    /// A heading over this row and the ones after it in its section.
    pub group: Option<&'static str>,
    /// Keys of its name and description in the language tables.
    pub name: &'static str,
    pub desc: &'static str,
    pub control: Control,
    /// Under the description: notes about the current state, `width` wide.
    pub extra: Option<fn(&mut App, &mut Ui, f32)>,
    /// Shown only when this holds: a row that depends on the one above it,
    /// drawn moved in.
    pub when: Option<fn(&Config) -> bool>,
    /// «бета» after the name.
    pub beta: bool,
    /// What is chosen now, against the rows' right edge: for a row whose
    /// control is under it.
    pub value: Option<fn(&Config) -> String>,
    /// How wide its control is in the room given to it, when only the window
    /// knows; without it a control with no room goes under the text.
    pub measure: Option<fn(&Ui, f32) -> f32>,
}

/// How a setting is changed.
pub(super) enum Control {
    /// A switch.
    Toggle {
        get: fn(&Config) -> bool,
        set: fn(&mut Config, bool),
    },
    /// One of `labels`: a segmented switch, or with `list` a drop-down list
    /// (for long labels).
    Choice {
        labels: fn() -> Vec<String>,
        list: bool,
        get: fn(&Config) -> usize,
        set: fn(&mut Config, usize),
    },
    /// Drawn by the window right of the name, `width` wide.
    Custom {
        draw: fn(&mut App, &mut Ui),
        width: f32,
        reset: Option<Reset>,
    },
    /// Drawn by the window under the name, across the row.
    Block {
        draw: fn(&mut App, &mut Ui, f32),
        reset: Option<Reset>,
    },
    /// A shortcut, as keycaps; a click records a new one.
    Shortcut(Action),
}

/// How a setting drawn by the window compares with its default and goes back to it.
#[derive(Clone, Copy)]
pub(super) struct Reset {
    pub same: fn(&Config, &Config) -> bool,
    pub take: fn(&mut Config, &Config),
}

/// The default settings, once.
fn defaults() -> &'static Config {
    static DEFAULTS: OnceLock<Config> = OnceLock::new();
    DEFAULTS.get_or_init(Config::default)
}

/// The gap before «бета» and how big it is with the text `g`.
const MARK_GAP: f32 = 8.0;
fn mark_size(g: &egui::Galley) -> egui::Vec2 {
    g.size() + vec2(12.0, 4.0)
}

/// «бета»: a small muted word in a thin frame, from `at` on, the middle of
/// its left side.
fn beta_mark(p: &egui::Painter, at: egui::Pos2, g: Arc<egui::Galley>) {
    let rect = Align2::LEFT_CENTER.anchor_size(at, mark_size(&g));
    let rect = theme::snap(p.ctx(), rect);
    p.rect_stroke(
        rect,
        CornerRadius::same(theme::R_INNER),
        Stroke::new(1.0, theme::LINE),
        egui::StrokeKind::Inside,
    );
    p.galley(rect.center() - g.size() / 2.0, g, MUTED);
}

impl Row {
    /// Whether it has a default to go back to.
    pub fn resettable(&self) -> bool {
        match &self.control {
            Control::Toggle { .. } | Control::Choice { .. } | Control::Shortcut(_) => true,
            Control::Custom { reset, .. } | Control::Block { reset, .. } => reset.is_some(),
        }
    }

    /// Whether `config` has this setting at its default (true for one without).
    pub fn is_default(&self, config: &Config) -> bool {
        let d = defaults();
        match &self.control {
            Control::Toggle { get, .. } => get(config) == get(d),
            Control::Choice { get, .. } => get(config) == get(d),
            Control::Custom { reset, .. } | Control::Block { reset, .. } => {
                reset.is_none_or(|r| (r.same)(config, d))
            }
            Control::Shortcut(action) => config.keybinds.is_default(*action),
        }
    }

    /// Sets it back to its default. A shortcut whose default another action
    /// holds now is the window's business (it asks first).
    pub fn reset(&self, config: &mut Config) {
        let d = defaults();
        match &self.control {
            Control::Toggle { get, set } => set(config, get(d)),
            Control::Choice { get, set, .. } => set(config, get(d)),
            Control::Custom { reset: Some(r), .. } | Control::Block { reset: Some(r), .. } => {
                (r.take)(config, d)
            }
            Control::Custom { reset: None, .. } | Control::Block { reset: None, .. } => {}
            Control::Shortcut(action) => config.keybinds.reset(*action),
        }
    }

    /// Whether the search `query` finds it: in its name or description, in
    /// the current language, case aside; a shortcut also by its keys.
    pub fn matches(&self, query: &str, config: &Config) -> bool {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return true;
        }
        let has = |key: &'static str| !key.is_empty() && t(key).to_lowercase().contains(&q);
        let keys = match &self.control {
            Control::Shortcut(action) => config
                .keybinds
                .get(*action)
                .is_some_and(|b| b.label().to_lowercase().contains(&q)),
            _ => false,
        };
        has(self.name) || has(self.desc) || keys
    }
}

/// A row with a switch.
fn toggle(
    section: Section,
    name: &'static str,
    desc: &'static str,
    get: fn(&Config) -> bool,
    set: fn(&mut Config, bool),
) -> Row {
    Row {
        section,
        group: None,
        name,
        desc,
        control: Control::Toggle { get, set },
        extra: None,
        when: None,
        beta: false,
        value: None,
        measure: None,
    }
}

/// A row with a choice.
fn choice(
    section: Section,
    name: &'static str,
    desc: &'static str,
    labels: fn() -> Vec<String>,
    list: bool,
    get: fn(&Config) -> usize,
    set: fn(&mut Config, usize),
) -> Row {
    Row {
        section,
        group: None,
        name,
        desc,
        control: Control::Choice {
            labels,
            list,
            get,
            set,
        },
        extra: None,
        when: None,
        beta: false,
        value: None,
        measure: None,
    }
}

/// A row the window draws itself.
fn custom(
    section: Section,
    name: &'static str,
    desc: &'static str,
    draw: fn(&mut App, &mut Ui),
    width: f32,
    reset: Option<Reset>,
) -> Row {
    Row {
        section,
        group: None,
        name,
        desc,
        control: Control::Custom { draw, width, reset },
        extra: None,
        when: None,
        beta: false,
        value: None,
        measure: None,
    }
}

impl Row {
    fn group(mut self, key: &'static str) -> Self {
        self.group = Some(key);
        self
    }

    fn extra(mut self, extra: fn(&mut App, &mut Ui, f32)) -> Self {
        self.extra = Some(extra);
        self
    }

    /// A control the window draws as wide as `measure` says for the room it is given.
    fn measured(mut self, measure: fn(&Ui, f32) -> f32) -> Self {
        self.measure = Some(measure);
        self
    }

    /// Marked as not settled yet: «бета».
    fn beta(mut self) -> Self {
        self.beta = true;
        self
    }

    /// Shown only while `when` holds, moved in under the row above.
    fn depends(mut self, when: fn(&Config) -> bool) -> Self {
        self.when = Some(when);
        self
    }

    /// Whether it is shown with these settings.
    pub fn shown(&self, config: &Config) -> bool {
        self.when.is_none_or(|w| w(config))
    }

    /// Drawn moved in under the row above.
    pub fn nested(&self) -> bool {
        self.when.is_some()
    }
}

/// Where `value` is in `list`; the first place when it is not there.
/// "500 МБ", "1 ГБ": a cache limit as the choice shows it.
fn cache_limit_label(mb: u32) -> String {
    if mb >= 1000 {
        tr!("unit.gb", value = mb / 1000)
    } else {
        tr!("unit.mb", value = mb)
    }
}

fn index_of<T: PartialEq>(list: &[T], value: &T) -> usize {
    list.iter().position(|v| v == value).unwrap_or(0)
}

/// The choices of «Аппаратное декодирование превью» and their labels.
/// «Качество предпросмотра»: the level, its name and what it does.
const PREVIEW_QUALITY: [(PreviewQuality, &str, &str); 4] = [
    (
        PreviewQuality::Auto,
        "set.preview_auto",
        "set.preview_auto_note",
    ),
    (
        PreviewQuality::High,
        "set.preview_high",
        "set.preview_high_note",
    ),
    (
        PreviewQuality::Medium,
        "set.preview_medium",
        "set.preview_medium_note",
    ),
    (
        PreviewQuality::Low,
        "set.preview_low",
        "set.preview_low_note",
    ),
];

const HW_DECODE: [(HwDecode, &str); 3] = [
    (HwDecode::Auto, "set.hw_auto"),
    (HwDecode::On, "set.hw_on"),
    (HwDecode::Off, "set.hw_off"),
];

/// The choices of «Потоки экспорта» and their labels.
const THREADS: [(ExportThreads, &str); 3] = [
    (ExportThreads::Auto, "set.threads_auto"),
    (ExportThreads::Half, "set.threads_half"),
    (ExportThreads::All, "set.threads_all"),
];

/// Every setting, section by section, in the order shown.
pub(super) fn rows() -> Vec<Row> {
    use Section::*;
    let mut rows = vec![
        // General.
        custom(
            General,
            "lang.name",
            "lang.desc",
            App::language_control,
            0.0,
            None,
        )
        .measured(|ui, _| widgets::tabs_width(ui, &language_tabs())),
        toggle(
            General,
            "set.open_last",
            "set.open_last_desc",
            |c| c.open_last_folder,
            |c, v| c.open_last_folder = v,
        ),
        custom(
            General,
            "set.explorer",
            "set.explorer_desc",
            App::explorer_control,
            40.0,
            None,
        )
        .extra(App::explorer_notes),
        toggle(
            General,
            "set.animations",
            "set.animations_desc",
            |c| c.animations,
            |c, v| c.animations = v,
        )
        .extra(App::animation_notes),
        toggle(
            General,
            "set.auto_copy",
            "set.auto_copy_desc",
            |c| c.auto_copy_to_clipboard,
            |c, v| c.auto_copy_to_clipboard = v,
        ),
        choice(
            General,
            "set.hw_preview",
            "set.hw_preview_desc",
            || {
                HW_DECODE
                    .iter()
                    .map(|(_, key)| t(key).to_string())
                    .collect()
            },
            false,
            |c| {
                HW_DECODE
                    .iter()
                    .position(|(v, _)| *v == c.hw_preview_decode)
                    .unwrap_or(0)
            },
            |c, k| c.hw_preview_decode = HW_DECODE[k.min(HW_DECODE.len() - 1)].0,
        )
        .group("settings.group.performance"),
        choice(
            General,
            "set.preview_quality",
            "set.preview_quality_desc",
            || {
                PREVIEW_QUALITY
                    .iter()
                    .map(|(_, key, _)| t(key).to_string())
                    .collect()
            },
            false,
            |c| {
                PREVIEW_QUALITY
                    .iter()
                    .position(|(v, _, _)| *v == c.preview_quality)
                    .unwrap_or(0)
            },
            |c, k| c.preview_quality = PREVIEW_QUALITY[k.min(PREVIEW_QUALITY.len() - 1)].0,
        )
        .extra(App::preview_quality_notes),
        toggle(
            General,
            "set.low_priority",
            "set.low_priority_desc",
            |c| c.export_low_priority,
            |c, v| c.export_low_priority = v,
        ),
        toggle(
            General,
            "set.perf_log",
            "set.perf_log_desc",
            |c| c.perf_log,
            |c, v| c.perf_log = v,
        ),
        choice(
            General,
            "set.threads",
            "set.threads_desc",
            || THREADS.iter().map(|(_, key)| t(key).to_string()).collect(),
            false,
            |c| {
                THREADS
                    .iter()
                    .position(|(v, _)| *v == c.export_threads)
                    .unwrap_or(0)
            },
            |c, k| c.export_threads = THREADS[k.min(THREADS.len() - 1)].0,
        ),
        custom(
            General,
            "set.cache",
            "set.cache_desc",
            App::cache_control,
            0.0,
            None,
        )
        .group("settings.group.data")
        .extra(App::cache_notes),
        choice(
            General,
            "set.cache_limit",
            "set.cache_limit_desc",
            || {
                CACHE_LIMITS
                    .iter()
                    .map(|mb| cache_limit_label(*mb))
                    .collect()
            },
            false,
            |c| index_of(&CACHE_LIMITS, &c.cache_limit_mb),
            |c, k| c.cache_limit_mb = CACHE_LIMITS[k.min(CACHE_LIMITS.len() - 1)],
        ),
        custom(
            General,
            "set.reset_all",
            "set.reset_all_desc",
            App::reset_all_control,
            0.0,
            None,
        )
        .extra(App::reset_all_notes),
        // Export.
        Row {
            section: Export,
            group: None,
            name: "folders.title",
            desc: "set.folders_desc",
            control: Control::Block {
                draw: App::folders_block,
                reset: None,
            },
            extra: None,
            when: None,
            beta: false,
            value: None,
            measure: None,
        },
        custom(
            Export,
            "set.template",
            "set.template_desc",
            App::template_control,
            LIST_W,
            Some(Reset {
                same: |a, b| a.name_template == b.name_template,
                take: |c, d| c.name_template = d.name_template.clone(),
            }),
        )
        .extra(App::template_notes),
        toggle(
            Export,
            "set.ask_name",
            "set.ask_name_desc",
            |c| c.ask_name_before_export,
            |c, v| c.ask_name_before_export = v,
        ),
        custom(
            Export,
            "set.limit",
            "set.limit_desc",
            App::limit_control,
            300.0,
            Some(Reset {
                same: |a, b| a.size_limit_mb == b.size_limit_mb,
                take: |c, d| c.size_limit_mb = d.size_limit_mb,
            }),
        ),
        toggle(
            Export,
            "size.compare",
            "set.compare_desc",
            |c| c.show_size_limit,
            |c, v| c.show_size_limit = v,
        ),
    ];
    rows.extend(encoder_rows());
    rows.extend([
        toggle(
            Export,
            "set.notify",
            "set.notify_desc",
            |c| c.notify_on_export,
            |c, v| c.notify_on_export = v,
        ),
        toggle(
            Export,
            "set.sound",
            "set.sound_desc",
            |c| c.sound_on_export,
            |c, v| c.sound_on_export = v,
        ),
        toggle(
            Export,
            "set.trash_source",
            "set.trash_source_desc",
            |c| c.trash_source_after_export,
            |c, v| c.trash_source_after_export = v,
        )
        .group("settings.group.source"),
        toggle(
            Export,
            "set.trash_confirm",
            "set.trash_confirm_desc",
            |c| c.trash_confirm,
            |c, v| c.trash_confirm = v,
        ),
        toggle(
            Export,
            "set.remux_aac",
            "set.remux_aac_desc",
            |c| c.remux_audio_to_aac,
            |c, v| c.remux_audio_to_aac = v,
        )
        .group("settings.group.remux"),
        toggle(
            Export,
            "set.remux_trash",
            "set.remux_trash_desc",
            |c| c.trash_source_after_remux,
            |c, v| c.trash_source_after_remux = v,
        ),
        choice(
            Export,
            "set.after_save",
            "set.after_save_desc",
            || vec![t("set.after_close").into(), t("set.after_notice").into()],
            false,
            |c| usize::from(c.after_save == AfterSave::Notice),
            |c, k| {
                c.after_save = if k == 1 {
                    AfterSave::Notice
                } else {
                    AfterSave::Close
                }
            },
        )
        .group("settings.group.compact"),
        custom(
            Export,
            "set.notice_seconds",
            "set.notice_seconds_desc",
            App::notice_seconds_control,
            SECONDS_W,
            Some(Reset {
                same: |a, b| a.notice_seconds == b.notice_seconds,
                take: |c, d| c.notice_seconds = d.notice_seconds,
            }),
        )
        .depends(|c| c.after_save == AfterSave::Notice),
        custom(
            Export,
            "set.menu_sizes",
            "set.menu_sizes_desc",
            App::menu_sizes_control,
            CHIPS_PER_LINE as f32 * (CHIP_W + CHIP_GAP) - CHIP_GAP,
            Some(Reset {
                same: |a, b| a.menu_sizes == b.menu_sizes,
                take: |c, d| c.menu_sizes = d.menu_sizes.clone(),
            }),
        )
        .group("settings.group.compress"),
        choice(
            Export,
            "set.compress_target",
            "set.compress_target_desc",
            || vec![t("set.target_next").into(), t("set.target_export").into()],
            false,
            |c| usize::from(c.compress_target == CompressTarget::ExportDir),
            |c, k| {
                c.compress_target = if k == 1 {
                    CompressTarget::ExportDir
                } else {
                    CompressTarget::NextToSource
                }
            },
        ),
        // Playback.
        toggle(
            Playback,
            "set.play_selection",
            "set.play_selection_desc",
            |c| c.play_selection,
            |c, v| c.play_selection = v,
        ),
        choice(
            Playback,
            "set.play_start",
            "set.play_start_desc",
            || {
                vec![
                    t("set.play_auto").into(),
                    t("set.play_cut").into(),
                    t("set.play_head").into(),
                ]
            },
            true,
            |c| {
                index_of(
                    &[PlayStart::Auto, PlayStart::CutStart, PlayStart::Playhead],
                    &c.play_start,
                )
            },
            |c, k| {
                c.play_start = [PlayStart::Auto, PlayStart::CutStart, PlayStart::Playhead][k.min(2)]
            },
        )
        .depends(|c| c.play_selection),
        toggle(
            Playback,
            "set.resume_after_seek",
            "set.resume_after_seek_desc",
            |c| c.resume_after_seek,
            |c, v| c.resume_after_seek = v,
        ),
        toggle(
            Playback,
            "set.loop",
            "view.loop_hint",
            |c| c.loop_playback,
            |c, v| c.loop_playback = v,
        ),
        choice(
            Playback,
            "set.frame_step",
            "set.frame_step_desc",
            || FRAME_STEPS.iter().map(u32::to_string).collect(),
            false,
            |c| index_of(&FRAME_STEPS, &c.frame_step),
            |c, k| c.frame_step = FRAME_STEPS[k.min(FRAME_STEPS.len() - 1)],
        ),
        choice(
            Playback,
            "set.jump",
            "set.jump_desc",
            || {
                JUMP_STEPS
                    .iter()
                    .map(|s| tr!("unit.s", value = s))
                    .collect()
            },
            false,
            |c| index_of(&JUMP_STEPS, &c.jump_seconds),
            |c, k| c.jump_seconds = JUMP_STEPS[k.min(JUMP_STEPS.len() - 1)],
        ),
        toggle(
            Playback,
            "view.keyframes",
            "view.keyframes_hint",
            |c| c.show_keyframes,
            |c, v| c.show_keyframes = v,
        ),
        choice(
            Playback,
            "set.file_order",
            "set.file_order_desc",
            || {
                vec![
                    t("set.file_order_name").into(),
                    t("set.file_order_date").into(),
                ]
            },
            false,
            |c| usize::from(c.file_order == framecut_core::siblings::Order::Modified),
            |c, k| {
                c.file_order = if k == 1 {
                    framecut_core::siblings::Order::Modified
                } else {
                    framecut_core::siblings::Order::Name
                }
            },
        ),
        choice(
            Playback,
            "set.time_format",
            "set.time_format_desc",
            || vec![t("set.time_frames").into(), t("set.time_millis").into()],
            false,
            |c| usize::from(c.time_format == framecut_core::timefmt::Style::Millis),
            |c, k| {
                c.time_format = if k == 1 {
                    framecut_core::timefmt::Style::Millis
                } else {
                    framecut_core::timefmt::Style::Frames
                }
            },
        ),
        choice(
            Playback,
            "set.volume_unit",
            "set.volume_unit_desc",
            || vec![t("set.volume_db").into(), t("set.volume_percent").into()],
            false,
            |c| usize::from(c.volume_unit == framecut_core::gain::Unit::Percent),
            |c, k| {
                c.volume_unit = if k == 1 {
                    framecut_core::gain::Unit::Percent
                } else {
                    framecut_core::gain::Unit::Db
                }
            },
        ),
    ]);
    // Shortcuts: one row per action.
    rows.extend(Action::ALL.into_iter().map(|action| Row {
        section: Keys,
        group: None,
        name: action.title_key(),
        desc: "",
        control: Control::Shortcut(action),
        extra: None,
        when: None,
        beta: false,
        value: None,
        measure: None,
    }));
    rows.extend([
        // Appearance.
        choice(
            Appearance,
            "set.scale",
            "set.scale_desc",
            || {
                UI_SCALES
                    .iter()
                    .map(|s| tr!("unit.percent", value = s))
                    .collect()
            },
            false,
            |c| index_of(&UI_SCALES, &c.ui_scale),
            |c, k| c.ui_scale = UI_SCALES[k.min(UI_SCALES.len() - 1)],
        ),
        choice(
            Appearance,
            "set.density",
            "set.density_desc",
            || {
                vec![
                    t("set.density_normal").into(),
                    t("set.density_compact").into(),
                ]
            },
            false,
            |c| usize::from(c.list_density == ListDensity::Compact),
            |c, k| {
                c.list_density = if k == 1 {
                    ListDensity::Compact
                } else {
                    ListDensity::Comfortable
                }
            },
        ),
        toggle(
            Appearance,
            "set.list_thumbs",
            "set.list_thumbs_desc",
            |c| c.list_thumbs,
            |c, v| c.list_thumbs = v,
        ),
        choice(
            Appearance,
            "set.wave",
            "set.wave_desc",
            || vec![t("set.wave_normalized").into(), t("set.wave_normal").into()],
            false,
            |c| usize::from(c.wave_mode == WaveMode::Normal),
            |c, k| {
                c.wave_mode = if k == 1 {
                    WaveMode::Normal
                } else {
                    WaveMode::Normalized
                }
            },
        ),
        toggle(
            Appearance,
            "set.smooth_timeline",
            "set.smooth_timeline_desc",
            |c| c.smooth_timeline,
            |c, v| c.smooth_timeline = v,
        )
        .beta(),
        Row {
            section: Appearance,
            group: None,
            name: "set.accent",
            desc: "",
            control: Control::Block {
                draw: App::accent_block,
                reset: Some(Reset {
                    same: |c, d| c.accent == d.accent,
                    take: |c, d| c.accent = d.accent,
                }),
            },
            extra: None,
            when: None,
            beta: false,
            value: Some(accent_name),
            measure: None,
        },
        custom(
            Appearance,
            "set.accent_custom",
            "set.accent_custom_desc",
            App::accent_control,
            SWATCH_BUTTON.x,
            None,
        ),
        toggle(
            Appearance,
            "set.accent_timeline_only",
            "set.accent_timeline_only_desc",
            |c| c.accent_timeline_only,
            |c, v| c.accent_timeline_only = v,
        ),
        // About.
        custom(
            About,
            "about.version",
            "about.desc",
            App::version_control,
            0.0,
            None,
        )
        .extra(App::version_notes),
        Row {
            section: About,
            group: None,
            name: "about.updates",
            desc: "about.updates_desc",
            control: Control::Block {
                draw: App::updates_block,
                reset: None,
            },
            extra: None,
            when: None,
            beta: false,
            value: None,
            measure: None,
        },
        toggle(
            About,
            "about.auto_check",
            "about.auto_check_desc",
            |c| c.check_updates,
            |c, v| c.check_updates = v,
        ),
        toggle(
            About,
            "about.auto_download",
            "about.auto_download_desc",
            |c| c.auto_download_updates,
            |c, v| c.auto_download_updates = v,
        ),
        custom(
            About,
            "about.report",
            "about.report_desc",
            App::report_control,
            0.0,
            None,
        )
        .measured(report_width),
        custom(
            About,
            "about.onboarding",
            "about.onboarding_desc",
            App::onboarding_control,
            0.0,
            None,
        ),
        custom(
            About,
            "about.licenses",
            "about.licenses_desc",
            App::licenses_control,
            0.0,
            None,
        ),
        custom(
            About,
            "about.github",
            "about.github_desc",
            App::github_control,
            0.0,
            None,
        ),
    ]);
    rows
}

/// What a confirmation under a row asks about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Confirm {
    ResetAll,
    ResetKeys,
}

/// `full` points across, but no more than `most` and no less than `least`
/// (when the window leaves room for that).
fn fit(full: f32, least: f32, most: f32) -> f32 {
    most.min(full - 48.0).max(least.min(full - 16.0)).max(100.0)
}

fn window_id() -> egui::Id {
    egui::Id::unique("settings-window")
}

/// Keeps every window, list and notice that opened over the settings above
/// them. Call once everything of the frame is shown.
///
/// egui raises a window when it opens, but also the one just pressed: a
/// press and its release within one frame raise the settings and what they
/// open together, and those two keep the order they had before. Something
/// opened for the second time then came up behind the settings.
pub(super) fn keep_over_settings(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        let settings = egui::LayerId::new(egui::Order::Foreground, window_id());
        // Only just open, they come over what was there.
        if !m.areas().visible_last_frame(&settings) {
            return;
        }
        let order: Vec<egui::LayerId> = m.layer_ids().collect();
        let place = |layer: &egui::LayerId| order.iter().position(|l| l == layer);
        let over: Vec<egui::LayerId> = m
            .areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|l| l.order == settings.order && *l != settings)
            .filter(|l| !m.areas().visible_last_frame(l) || place(l) > place(&settings))
            .collect();
        for layer in over {
            m.areas_mut().set_sublayer(settings, layer);
        }
    });
}

/// A wrapped note in a row, `color`.
pub(super) fn note(ui: &mut Ui, text: impl Into<String>, color: egui::Color32) -> egui::Response {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .font(theme::font(theme::SIZE_CAPTION))
                .color(color),
        )
        .wrap()
        .selectable(false),
    )
}

impl App {
    /// The section shown when the window opens: the one left last time.
    pub(super) fn settings_section(&self) -> Section {
        Section::from_id(&self.config.settings_section)
    }

    fn set_settings_section(&mut self, section: Section) {
        self.config.settings_section = section.id().to_string();
    }

    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            self.settings_confirm = None;
            self.settings_query.clear();
            self.settings_shown = None;
            // Looked up afresh at the next opening.
            self.cache_used = None;
            return;
        }
        // Esc lets go of what is going on, else closes. A shortcut being
        // recorded took its keys before anything was drawn.
        if self.recording.is_none()
            && !self.updater.wants_card()
            && !self.updater.notes_up
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            if egui::Popup::is_any_open(ctx) {
                egui::Popup::close_all(ctx);
            } else if self.bind_conflict.is_some() {
                self.bind_conflict = None;
            } else if self.settings_confirm.is_some() {
                self.settings_confirm = None;
            } else {
                self.settings_open = false;
                return;
            }
        }
        let find = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F));
        let sizes_before = config::menu_sizes(&self.config);
        let avail = ctx.content_rect().size();
        let size = vec2(
            fit(avail.x, MIN_SIZE.x, SIZE.x),
            fit(avail.y, MIN_SIZE.y, SIZE.y),
        );
        let id = window_id();
        let shown = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).fade_in(false))
            .backdrop_color(theme::BACKDROP)
            .frame(
                Frame::new()
                    .fill(theme::BG)
                    .stroke(Stroke::new(1.0, theme::MODAL_EDGE))
                    .corner_radius(CornerRadius::same(theme::R_DIALOG))
                    .inner_margin(Margin::ZERO),
            )
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                self.settings_frame(ui, rect, find)
            });
        crate::anim::layer(ctx, id, shown.response.layer_id, true);
        if shown.inner {
            self.settings_open = false;
        }
        self.settings_upkeep(ctx, &sizes_before);
    }

    /// The header, the side list and the section. True when ✕ was clicked.
    fn settings_frame(&mut self, ui: &mut Ui, rect: Rect, find: bool) -> bool {
        let p = ui.painter().clone();
        // Header: the title and ✕.
        let header = Rect::from_min_size(rect.min, vec2(rect.width(), HEADER_H));
        p.text(
            pos2(header.left() + 20.0, header.center().y),
            Align2::LEFT_CENTER,
            t("settings.title"),
            theme::semibold(theme::SIZE_BODY),
            TEXT,
        );
        let close_rect = Rect::from_center_size(
            pos2(header.right() - 12.0 - icons::HIT / 2.0, header.center().y),
            egui::Vec2::splat(icons::HIT),
        );
        let close = widgets::icon_button(
            &mut ui.new_child(UiBuilder::new().max_rect(close_rect)),
            Icon::Close,
            icons::HIT,
            t("common.close"),
        )
        .clicked();
        theme::hline(&p, rect.x_range(), header.bottom() - 0.5, theme::LINE);
        // The side list on its own surface, the window's corner rounded with it.
        let nav = Rect::from_min_max(
            pos2(rect.left(), header.bottom()),
            pos2(rect.left() + NAV_W, rect.bottom()),
        );
        p.rect_filled(
            nav.shrink2(vec2(0.5, 0.0)),
            CornerRadius {
                sw: 12,
                ..Default::default()
            },
            theme::SIDE,
        );
        theme::vline(&p, nav.right() - 0.5, nav.y_range(), theme::LINE);
        self.settings_nav(ui, nav, find);
        let content = Rect::from_min_max(pos2(nav.right(), header.bottom()), rect.max);
        self.settings_content(ui, content);
        close
    }

    /// The search, the sections and the footer.
    fn settings_nav(&mut self, ui: &mut Ui, nav: Rect, find: bool) {
        let inner = nav.shrink(NAV_PAD);
        let mut col = ui.new_child(
            UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        col.add_space(theme::GAP_TIGHT);
        let mut query = std::mem::take(&mut self.settings_query);
        widgets::search_field(
            &mut col,
            &mut query,
            t("settings.search"),
            "Ctrl+F",
            inner.width(),
            find,
        );
        if query != self.settings_query && !query.trim().is_empty() {
            self.settings_confirm = None;
        }
        self.settings_query = query;
        col.add_space(theme::GAP_WIDE);
        let searching = !self.settings_query.trim().is_empty();
        let current = self.settings_section();
        let mut chosen = None;
        let mut nav_focused = false;
        for (k, section) in Section::ALL.into_iter().enumerate() {
            let top = inner.top() + 4.0 + SEARCH_H + 12.0 + k as f32 * NAV_STEP;
            let item =
                Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), NAV_ITEM_H));
            let mut slot = col.new_child(UiBuilder::new().max_rect(item));
            let r = widgets::nav_item(
                &mut slot,
                section.icon(),
                section.title(),
                !searching && section == current,
                inner.width(),
                NAV_ITEM_H,
            );
            nav_focused |= r.has_focus();
            if r.clicked() {
                chosen = Some(section);
            }
        }
        // ↑ and ↓ go through the sections, unless something else has the keyboard.
        let free = ui.ctx().memory(|m| m.focused()).is_none() || nav_focused;
        if free && !searching && self.recording.is_none() {
            let (up, down) = ui.input_mut(|i| {
                (
                    i.count_and_consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.count_and_consume_key(Modifiers::NONE, Key::ArrowDown),
                )
            });
            if up + down > 0 {
                let k = index_of(&Section::ALL, &current);
                let next = (k + down).saturating_sub(up).min(Section::ALL.len() - 1);
                chosen = Some(Section::ALL[next]);
            }
        }
        if let Some(section) = chosen {
            self.settings_query.clear();
            self.settings_confirm = None;
            self.set_settings_section(section);
        }
        // Footer.
        let p = ui.painter();
        let version = tr!("settings.version", version = env!("CARGO_PKG_VERSION"));
        p.text(
            pos2(inner.left() + 4.0, inner.bottom()),
            Align2::LEFT_BOTTOM,
            version,
            theme::font(theme::SIZE_CAPTION),
            theme::DIM,
        );
        p.text(
            pos2(inner.left() + 4.0, inner.bottom() - 18.0),
            Align2::LEFT_BOTTOM,
            widgets::fit_end(
                ui,
                t("settings.applied"),
                &theme::font(theme::SIZE_CAPTION),
                inner.width() - 4.0,
            ),
            theme::font(theme::SIZE_CAPTION),
            theme::DIM,
        );
    }

    /// The section's title and its rows, or what the search found. The
    /// title stays put; the rows scroll under a thin line and a short fade.
    fn settings_content(&mut self, ui: &mut Ui, content: Rect) {
        let inner = Rect::from_min_max(
            pos2(content.left() + CONTENT_PAD, content.top() + 28.0),
            pos2(content.right() - 12.0, content.bottom() - 12.0),
        );
        let mut col = ui.new_child(
            UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        let all = rows();
        let query = self.settings_query.trim().to_string();
        let section = self.settings_section();
        let title = if query.is_empty() {
            section.title().to_string()
        } else {
            t("settings.results").to_string()
        };
        widgets::text(&mut col, title, theme::semibold(theme::SIZE_TITLE), TEXT);
        col.add_space(theme::GAP_WIDE);
        let rows_top = col.cursor().min.y;
        // The rows end CONTENT_PAD before the window's edge; the scroll bar sits in that margin.
        let width = (inner.width() - (CONTENT_PAD - 12.0)).max(200.0);
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        // Another section, another search or the window opened again: from the top.
        let shown = Some((section, query.clone()));
        if self.settings_shown != shown {
            self.settings_shown = shown;
            area = area.vertical_scroll_offset(0.0);
        }
        widgets::scroll_area(&mut col, "settings-rows", area, theme::BG, |ui, _| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // Room under the line, so the first row starts clear of the fade.
            ui.add_space(theme::GAP_TIGHT);
            if query.is_empty() {
                if section == Section::Keys {
                    self.keys_info(ui, width);
                }
                let mut first = true;
                for row in all.iter().filter(|r| r.section == section) {
                    if !row.shown(&self.config) {
                        continue;
                    }
                    if let Some(group) = row.group {
                        ui.add_space(theme::GAP_SECTION);
                        widgets::text(ui, t(group), theme::semibold(theme::SIZE_BODY), MUTED);
                        ui.add_space(theme::GAP_TIGHT);
                        first = true;
                    }
                    self.setting_row(ui, row, width, first);
                    first = false;
                }
                self.section_footer(ui, section, width);
            } else {
                let mut any = false;
                for s in Section::ALL {
                    let found: Vec<&Row> = all
                        .iter()
                        .filter(|r| {
                            r.section == s
                                && r.shown(&self.config)
                                && r.matches(&query, &self.config)
                        })
                        .collect();
                    if found.is_empty() {
                        continue;
                    }
                    any = true;
                    ui.add_space(theme::GAP_WIDE);
                    widgets::text(ui, s.title(), theme::semibold(theme::SIZE_BODY), MUTED);
                    ui.add_space(theme::GAP_TIGHT);
                    for (k, row) in found.into_iter().enumerate() {
                        self.setting_row(ui, row, width, k == 0);
                    }
                }
                if !any {
                    ui.add_space(theme::GAP);
                    widgets::text(
                        ui,
                        t("common.nothing_found"),
                        theme::font(theme::SIZE_BODY),
                        MUTED,
                    );
                }
            }
            ui.add_space(theme::GAP_END);
        });
        // Over the rows: the line under the title and the fade under it.
        let p = ui.painter();
        let x = inner.left()..=inner.left() + width;
        let fade = Rect::from_min_max(
            pos2(inner.left(), rows_top),
            pos2(inner.left() + width, rows_top + TITLE_FADE_H),
        );
        let mut mesh = egui::Mesh::default();
        let clear = egui::Color32::TRANSPARENT;
        for (pos, color) in [
            (fade.left_top(), theme::BG),
            (fade.right_top(), theme::BG),
            (fade.right_bottom(), clear),
            (fade.left_bottom(), clear),
        ] {
            mesh.colored_vertex(pos, color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        p.add(mesh);
        theme::hline(p, x, rows_top + 0.5, theme::LINE);
    }

    /// How wide a row's control would like to be in a row `width` wide.
    fn control_width(&self, ui: &Ui, row: &Row, width: f32) -> f32 {
        if let Some(measure) = row.measure {
            return measure(ui, control_room(width, f32::INFINITY));
        }
        match &row.control {
            Control::Toggle { .. } => 40.0,
            Control::Choice { list: true, .. } => LIST_W,
            Control::Choice { labels, .. } => {
                let labels = labels();
                let tabs: Vec<widgets::Tab> =
                    labels.iter().map(|l| widgets::Tab::new(l, "")).collect();
                widgets::tabs_width(ui, &tabs)
            }
            Control::Custom { width, .. } => *width,
            Control::Block { .. } => 0.0,
            Control::Shortcut(action) => {
                widgets::keycaps_width(ui, &self.shortcut_parts(*action)) + 12.0
            }
        }
    }

    /// One setting: its name and description on the left; its control
    /// against the rows' right edge, centred on the row; «Сбросить» in its
    /// slot left of the control, on the control's middle line, when the
    /// setting differs from its default; notes under the description.
    /// A control that does not fit beside the text goes under it, «Сбросить»
    /// then on the line of the name.
    /// A thin line above all but the first. A row that depends on the one
    /// above is moved in, with a line on its left.
    fn setting_row(&mut self, ui: &mut Ui, row: &Row, width: f32, first: bool) {
        let left = ui.max_rect().left();
        let top = ui.cursor().min.y;
        let p = ui.painter().clone();
        if !first {
            theme::hline(&p, left..=left + width, top + 0.5, theme::LINE);
        }
        let indent = if row.nested() { NEST_INDENT } else { 0.0 };
        let text_left = left + indent;
        let block = matches!(row.control, Control::Block { .. });
        let changed = row.resettable() && !row.is_default(&self.config);
        let wanted = self.control_width(ui, row, width);
        // A control with no width of its own (0) takes what it needs, up to half the row.
        let sized = matches!(row.control, Control::Choice { .. } | Control::Custom { .. });
        let under = sized && row.measure.is_none() && goes_under(width - indent, wanted);
        let control_w = if block {
            0.0
        } else if under {
            wanted.min(width - indent)
        } else if row.measure.is_some() {
            wanted
        } else if wanted > 0.0 {
            control_room(width, wanted)
        } else {
            control_room(width, width * 0.5)
        };
        let value = row.value.map(|value| {
            let font = theme::font(theme::SIZE_BODY);
            p.layout_no_wrap(value(&self.config), font, MUTED)
        });
        let value_w = value.as_ref().map_or(0.0, |g| g.size().x);
        let text_w = if under {
            width - indent - RESET_GAP - RESET_SLOT_W
        } else {
            text_room(width, control_w + value_w, indent)
        };
        let mark = row.beta.then(|| {
            let font = theme::semibold(theme::SIZE_BADGE);
            p.layout_no_wrap(t("set.beta").to_string(), font, MUTED)
        });
        let mark_w = mark.as_ref().map_or(0.0, |g| MARK_GAP + mark_size(g).x);
        let name_g = p.layout(
            t(row.name).to_string(),
            theme::font(theme::SIZE_BODY),
            TEXT,
            text_w - mark_w,
        );
        let desc_g = (!row.desc.is_empty()).then(|| {
            p.layout(
                t(row.desc).to_string(),
                theme::font(theme::SIZE_CAPTION),
                theme::DESC,
                text_w,
            )
        });
        let text_h = name_g.size().y + desc_g.as_ref().map_or(0.0, |g| 3.0 + g.size().y);
        let base_h = on_grid((text_h + 2.0 * ROW_PAD).max(ROW_H));
        // The control: against the right edge, in the middle of the row.
        // Or under the text, from the text's left edge.
        let right = if under {
            let min = pos2(text_left, top + ROW_PAD + text_h + UNDER_GAP);
            Rect::from_min_size(min, vec2(control_w, CONTROL_H))
        } else {
            Rect::from_min_max(
                pos2(left + width - control_w, top + ROW_PAD),
                pos2(left + width, top + base_h - ROW_PAD),
            )
        };
        let mut c = ui.new_child(
            UiBuilder::new()
                .max_rect(right)
                .layout(Layout::right_to_left(Align::Center)),
        );
        if !block {
            self.row_control(&mut c, row, control_w);
        }
        let control = if block {
            Rect::from_min_max(
                pos2(left + width - value_w, top + ROW_PAD),
                pos2(left + width, top + base_h - ROW_PAD),
            )
        } else {
            c.min_rect()
        };
        let mut h = on_grid(base_h.max(control.bottom() - top + ROW_PAD));
        // «Сбросить»: its slot is kept whether it shows or not.
        let slot = if under {
            let name = pos2(
                left + width - RESET_SLOT_W / 2.0,
                top + ROW_PAD + name_g.size().y / 2.0,
            );
            Rect::from_center_size(name, vec2(RESET_SLOT_W, CONTROL_H))
        } else {
            reset_slot(control)
        };
        let mut reset = false;
        if changed {
            let mut s = ui.new_child(
                UiBuilder::new()
                    .max_rect(slot)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            reset = widgets::link_sized(&mut s, t("common.reset"), theme::SIZE_CAPTION)
                .on_hover_text(t("settings.reset_hint"))
                .clicked();
        }
        // The text: in the middle of the row, or level with a tall control's first line.
        let text_top = if under {
            top + ROW_PAD
        } else if h > base_h {
            (control.top() + (CONTROL_H - name_g.size().y) / 2.0).max(top + ROW_PAD)
        } else {
            top + (base_h - text_h) / 2.0
        };
        let name_h = name_g.size().y;
        if let Some(g) = value {
            let at = pos2(control.left(), text_top + (name_h - g.size().y) / 2.0);
            p.galley(at, g, MUTED);
        }
        if let Some(g) = mark {
            let left = text_left + name_g.size().x + MARK_GAP;
            beta_mark(&p, pos2(left, text_top + name_h / 2.0), g);
        }
        p.galley(pos2(text_left, text_top), name_g, TEXT);
        if let Some(g) = desc_g {
            p.galley(pos2(text_left, text_top + name_h + 3.0), g, theme::DESC);
        }
        let mut bottom = if under {
            control.bottom()
        } else {
            text_top + text_h
        };
        let below = |app: &mut App,
                     ui: &mut Ui,
                     at: f32,
                     w: f32,
                     add: &dyn Fn(&mut App, &mut Ui, f32)|
         -> f32 {
            let mut c = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(pos2(text_left, at), vec2(w, 4000.0)))
                    .layout(Layout::top_down(Align::Min)),
            );
            c.spacing_mut().item_spacing.y = theme::GAP_TIGHT;
            add(app, &mut c, w);
            c.min_rect().height()
        };
        if let Some(extra) = row.extra {
            let eh = below(self, ui, bottom + 6.0, text_w, &|app, ui, w| {
                extra(app, ui, w)
            });
            if eh > 1.0 {
                bottom += 6.0 + eh;
            }
        }
        if let Control::Shortcut(action) = row.control
            && self
                .bind_conflict
                .as_ref()
                .is_some_and(|(target, _, _)| *target == action)
        {
            let eh = below(self, ui, bottom + 6.0, width - indent, &|app, ui, _| {
                app.conflict_notes(ui)
            });
            bottom += 6.0 + eh;
        }
        if let Control::Block { draw, .. } = row.control {
            let eh = below(self, ui, bottom + 12.0, width - indent, &|app, ui, w| {
                draw(app, ui, w)
            });
            bottom += 12.0 + eh;
        }
        h = on_grid(h.max(bottom - top + ROW_PAD));
        if row.nested() {
            theme::vline(&p, left + 0.5, (top + 8.0)..=(top + h - 8.0), theme::LINE);
        }
        ui.allocate_rect(
            Rect::from_min_size(pos2(left, top), vec2(width, h)),
            Sense::hover(),
        );
        if reset {
            self.reset_row(row);
        }
    }
    /// Sets one row back to its default; a shortcut another action holds
    /// asks first.
    fn reset_row(&mut self, row: &Row) {
        if let Control::Shortcut(action) = row.control {
            self.bind_conflict = None;
            self.recording = None;
            if let Some(bind) = action.default_bind()
                && let Some(holder) = self.config.keybinds.holder(&bind, action)
            {
                self.bind_conflict = Some((action, bind, holder));
                return;
            }
        }
        row.reset(&mut self.config);
    }

    /// The control of a row, right to left from its right edge, at most `width` wide.
    fn row_control(&mut self, ui: &mut Ui, row: &Row, width: f32) {
        match &row.control {
            Control::Toggle { get, set } => {
                let mut on = get(&self.config);
                if widgets::toggle(ui, &mut on, t(row.name)).changed() {
                    set(&mut self.config, on);
                }
            }
            Control::Choice {
                labels,
                list,
                get,
                set,
            } => {
                let labels = labels();
                let last = labels.len().saturating_sub(1);
                let mut k = get(&self.config).min(last);
                let before = k;
                if *list {
                    ui.spacing_mut().interact_size.y = CONTROL_H;
                    egui::ComboBox::from_id_salt(row.name)
                        .icon(widgets::combo_icon)
                        .width(width.min(LIST_W))
                        .truncate()
                        .selected_text(labels.get(k).cloned().unwrap_or_default())
                        .show_ui(ui, |ui| {
                            for (i, label) in labels.iter().enumerate() {
                                if ui.selectable_label(i == k, label).clicked() {
                                    k = i;
                                }
                            }
                        });
                } else {
                    let tabs: Vec<widgets::Tab> =
                        labels.iter().map(|l| widgets::Tab::new(l, "")).collect();
                    widgets::segmented(ui, &mut k, &tabs, Some(width), CONTROL_H);
                }
                if k != before {
                    set(&mut self.config, k);
                }
            }
            Control::Custom { draw, .. } => draw(self, ui),
            Control::Block { .. } => {}
            Control::Shortcut(action) => self.shortcut_control(ui, *action),
        }
    }

    /// Under the last row of a section: what concerns the whole section.
    fn section_footer(&mut self, ui: &mut Ui, section: Section, width: f32) {
        match section {
            Section::Keys => {
                ui.add_space(theme::GAP_BLOCK);
                let all_default = Action::ALL
                    .iter()
                    .all(|&a| self.config.keybinds.is_default(a));
                if self.settings_confirm == Some(Confirm::ResetKeys) {
                    note(ui, t("keys.reset_all_q"), TEXT);
                    ui.add_space(theme::GAP);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::GAP;
                        if widgets::secondary_button(ui, t("keys.reset_all")).clicked() {
                            self.config.keybinds = keybinds::Keybinds::default();
                            self.bind_conflict = None;
                            self.recording = None;
                            self.settings_confirm = None;
                        }
                        if widgets::link(ui, t("common.cancel")).clicked() {
                            self.settings_confirm = None;
                        }
                    });
                } else if ui
                    .add_enabled_ui(!all_default, |ui| {
                        widgets::secondary_button(ui, t("keys.reset_all"))
                    })
                    .inner
                    .on_hover_text(t("keys.reset_all_hint"))
                    .clicked()
                {
                    self.settings_confirm = Some(Confirm::ResetKeys);
                }
            }
            Section::About => {
                ui.add_space(theme::GAP_SECTION);
                let (r, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
                ui.painter().text(
                    r.left_center(),
                    Align2::LEFT_CENTER,
                    t("about.made"),
                    theme::font(theme::SIZE_CAPTION),
                    theme::DIM,
                );
            }
            _ => {}
        }
    }

    /// The note at the top of «Горячие клавиши».
    fn keys_info(&mut self, ui: &mut Ui, width: f32) {
        Frame::new()
            .fill(theme::SIDE)
            .stroke(Stroke::new(1.0, theme::LINE))
            .corner_radius(CornerRadius::same(theme::R_CARD))
            .inner_margin(Margin::same(theme::PAD_CARD as i8))
            .show(ui, |ui| {
                // Less the card's margins and its edge.
                ui.set_width(width - 2.0 * theme::PAD_CARD - 2.0);
                note(ui, t("keys.info"), MUTED);
            });
        ui.add_space(theme::GAP);
    }

    /// The keys of `action` as keycaps, or what recording shows.
    fn shortcut_parts(&self, action: Action) -> Vec<String> {
        if self.recording == Some(action) {
            return vec![
                self.recording_held
                    .clone()
                    .unwrap_or_else(|| t("keys.press").to_string()),
            ];
        }
        match self.config.keybinds.get(action) {
            Some(bind) => bind.parts(),
            None => vec!["—".to_string()],
        }
    }

    fn shortcut_control(&mut self, ui: &mut Ui, action: Action) {
        let waiting = self.recording == Some(action);
        let parts = self.shortcut_parts(action);
        let hint = if waiting {
            t("keys.esc_cancel")
        } else {
            t("keys.click_to_change")
        };
        let r = widgets::keycaps(ui, &parts, waiting, action.title()).on_hover_text(hint);
        if r.clicked() {
            self.bind_conflict = None;
            self.recording = if waiting { None } else { Some(action) };
            self.recording_held = None;
            r.surrender_focus();
        }
    }

    /// «Ctrl+E уже используется: Экспорт» with «Заменить» and «Отмена».
    fn conflict_notes(&mut self, ui: &mut Ui) {
        let Some((action, bind, holder)) = self.bind_conflict.clone() else {
            return;
        };
        let mut replace = false;
        let mut keep = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP_WIDE;
            widgets::text(
                ui,
                tr!("keys.in_use", keys = bind.label(), action = holder.title()),
                theme::font(theme::SIZE_CAPTION),
                TEXT,
            );
            replace = widgets::link_sized(ui, t("keys.replace"), theme::SIZE_CAPTION)
                .on_hover_text(tr!("keys.replace_hint", action = holder.title()))
                .clicked();
            keep = widgets::link_sized(ui, t("common.cancel"), theme::SIZE_CAPTION).clicked();
        });
        if replace {
            self.config.keybinds.assign(action, bind);
            self.bind_conflict = None;
        } else if keep {
            self.bind_conflict = None;
        }
    }

    // The settings the window draws itself. Each is given the row's right part
    // (right to left) or, for notes, the room under its description.

    fn language_control(&mut self, ui: &mut Ui) {
        let tabs = language_tabs();
        let mut k = index_of(&Lang::ALL, &i18n::current());
        let width = widgets::tabs_width(ui, &tabs).min(ui.max_rect().width());
        if widgets::segmented(ui, &mut k, &tabs, Some(width), CONTROL_H).changed() {
            self.set_language(Lang::ALL[k]);
        }
    }

    /// «Цвет акцента»: the accents offered, the chosen one in a white ring.
    fn accent_block(&mut self, ui: &mut Ui, width: f32) {
        let per_line = swatches_per_line(width);
        let lines = theme::ACCENTS.len().div_ceil(per_line);
        let across = |n: usize| (n - 1) as f32 * SWATCH_STEP + SWATCH;
        let size = vec2(across(per_line), across(lines));
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        // The ring of the first one reaches out of the rows' left edge.
        let out = RING_GAP + RING;
        let clip = ui.clip_rect().expand2(vec2(out, 0.0));
        let p = ui.painter().with_clip_rect(clip);
        for (k, (name, color)) in theme::ACCENTS.into_iter().enumerate() {
            let place = vec2((k % per_line) as f32, (k / per_line) as f32);
            let min = area.min + place * SWATCH_STEP;
            let rect = Rect::from_min_size(min, egui::Vec2::splat(SWATCH));
            // Not egui's own id: «Сбросить» coming above would change it, and
            // the keyboard would leave the one just chosen.
            let r = ui.interact(rect, egui::Id::unique(name), Sense::click());
            let chosen = self.config.accent == color;
            r.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, t(name))
            });
            let (middle, radius) = (rect.center(), SWATCH / 2.0);
            p.circle_filled(middle, radius, theme::rgb(color));
            let ring = if chosen {
                Some(egui::Color32::WHITE)
            } else {
                r.has_focus().then_some(theme::FOCUS)
            };
            if let Some(ring) = ring {
                let at = radius + RING_GAP + RING / 2.0;
                p.circle_stroke(middle, at, Stroke::new(RING, ring));
            }
            if r.clicked() {
                self.set_accent(ui.ctx(), color);
            }
            r.on_hover_text(t(name));
        }
    }

    /// «Свой цвет»: a button in the accent as it is shown, with the picker.
    fn accent_control(&mut self, ui: &mut Ui) {
        let shown = theme::readable(theme::rgb(self.config.accent));
        let name = t("set.accent_pick");
        let id = egui::Id::unique("accent-button");
        let r = colorpick::button(ui, id, SWATCH_BUTTON, shown, name);
        egui::Popup::from_toggle_button_response(&r)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .align(egui::RectAlign::BOTTOM_END)
            .gap(6.0)
            .show(|ui| {
                let mut color = self.config.accent;
                if colorpick::show(ui, egui::Id::unique("accent-picker"), &mut color) {
                    self.set_accent(ui.ctx(), color);
                }
            });
        r.on_hover_text(name);
    }

    fn set_accent(&mut self, ctx: &egui::Context, color: framecut_core::config::Rgb) {
        self.config.accent = color;
        // What was drawn before this is in the old one.
        ctx.request_repaint();
    }

    fn explorer_control(&mut self, ui: &mut Ui) {
        let added = matches!(
            self.shell_state,
            Some(shellmenu::State::Current | shellmenu::State::Outdated)
        );
        let mut on = added;
        if widgets::toggle(ui, &mut on, t("set.explorer")).changed() {
            let result = self.change_shell_menu(on);
            self.shell_message = Some(match result {
                Ok(text) => (text, true),
                Err(e) => (e, false),
            });
        }
    }

    fn explorer_notes(&mut self, ui: &mut Ui, _width: f32) {
        if self.shell_state == Some(shellmenu::State::Outdated) && self.shell_target.is_none() {
            ui.horizontal_wrapped(|ui| {
                widgets::text(
                    ui,
                    t("set.explorer_outdated"),
                    theme::font(theme::SIZE_CAPTION),
                    TEXT,
                );
                if widgets::link_sized(ui, t("menu.update"), theme::SIZE_CAPTION).clicked() {
                    let result = self.change_shell_menu(true);
                    self.shell_message = Some(match result {
                        Ok(text) => (text, true),
                        Err(e) => (e, false),
                    });
                }
            });
        }
        if let Some(target) = &self.shell_target {
            let text = if target.exists() {
                tr!("set.explorer_other", path = target.display())
            } else {
                tr!("set.explorer_missing", path = target.display())
            };
            note(ui, text, TEXT);
            if widgets::link_sized(ui, t("menu.update_items"), theme::SIZE_CAPTION)
                .on_hover_text(t("menu.update_items_hint"))
                .clicked()
            {
                let result = self.change_shell_menu(true);
                self.shell_message = Some(match result {
                    Ok(text) => (text, true),
                    Err(e) => (e, false),
                });
            }
        }
        if self.shell_legacy {
            note(ui, t("set.explorer_legacy"), TEXT);
        }
        if let Some((text, ok)) = &self.shell_message {
            let text = if *ok {
                text.clone()
            } else {
                tr!("common.error", error = text)
            };
            note(ui, text, if *ok { MUTED } else { TEXT });
        }
        if matches!(
            self.shell_state,
            Some(shellmenu::State::Current | shellmenu::State::Outdated)
        ) {
            note(ui, t("set.explorer_uninstall"), theme::DIM);
        }
    }

    fn animation_notes(&mut self, ui: &mut Ui, _width: f32) {
        if self.config.animations && self.anim_watch.tripped {
            note(ui, t("set.anim_tripped"), MUTED);
        }
    }

    fn cache_control(&mut self, ui: &mut Ui) {
        let used = self.cache_bytes(ui.ctx());
        if ui
            .add_enabled_ui(used.is_some_and(|u| u > 0), |ui| {
                widgets::secondary_button(ui, t("set.cache_clear"))
            })
            .inner
            .on_hover_text(t("set.cache_clear_hint"))
            .clicked()
        {
            self.clear_caches(ui.ctx());
        }
    }

    fn cache_notes(&mut self, ui: &mut Ui, _width: f32) {
        let text = match self.cache_bytes(ui.ctx()) {
            _ if self.cache_clearing.is_some() => t("set.cache_clearing").to_string(),
            Some(used) => tr!(
                "set.cache_used",
                size = size_text(used),
                limit = cache_limit_label(self.config.cache_limit_mb)
            ),
            None => t("set.cache_counting").to_string(),
        };
        let place = crate::cache_root().map_or(String::new(), |d| d.display().to_string());
        note(ui, text, MUTED).on_hover_text(place);
    }
    fn reset_all_control(&mut self, ui: &mut Ui) {
        if widgets::secondary_button(ui, t("set.reset_all")).clicked() {
            self.settings_confirm = Some(Confirm::ResetAll);
        }
    }

    fn reset_all_notes(&mut self, ui: &mut Ui, _width: f32) {
        if self.settings_confirm != Some(Confirm::ResetAll) {
            return;
        }
        note(ui, t("set.reset_all_q"), TEXT);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::GAP_WIDE;
            if widgets::link_sized(ui, t("set.reset_all_yes"), theme::SIZE_CAPTION).clicked() {
                self.reset_all_settings();
            }
            if widgets::link_sized(ui, t("common.cancel"), theme::SIZE_CAPTION).clicked() {
                self.settings_confirm = None;
            }
        });
    }

    /// Every setting of the window back to its default, shortcuts included.
    /// What is the user's own stays: the language, export folders, presets,
    /// recent files, the export panel's choices, the folders last used and
    /// the window's sizes.
    fn reset_all_settings(&mut self) {
        reset_all(&mut self.config);
        self.custom_limit = false;
        self.custom_fps = false;
        self.recording = None;
        self.bind_conflict = None;
        self.settings_confirm = None;
        self.notice = Some((t("set.reset_all_done").into(), true, Instant::now()));
    }

    fn folders_block(&mut self, ui: &mut Ui, width: f32) {
        self.folders_ui(ui, width.min(560.0));
    }

    fn template_control(&mut self, ui: &mut Ui) {
        let hint = framecut_core::config::DEFAULT_NAME_TEMPLATE;
        widgets::text_field(
            ui,
            &mut self.config.name_template,
            LIST_W,
            widgets::Field {
                hint,
                ..widgets::Field::default()
            },
        );
    }

    /// What the chosen «Качество предпросмотра» does.
    fn preview_quality_notes(&mut self, ui: &mut Ui, _width: f32) {
        let key = PREVIEW_QUALITY
            .iter()
            .find(|(q, _, _)| *q == self.config.preview_quality)
            .map_or(PREVIEW_QUALITY[0].2, |(_, _, note)| note);
        note(ui, t(key), MUTED);
    }

    fn template_notes(&mut self, ui: &mut Ui, _width: f32) {
        let (source, start, end) = match &self.doc {
            Some(doc) => (doc.media.info.path.clone(), doc.sel.0, doc.sel.1),
            None => (PathBuf::from("clip.mp4"), 12.3, 45.6),
        };
        let name = export::render_name(
            &self.config.name_template,
            &source,
            start,
            end,
            &export::Stamp::now(),
        );
        note(
            ui,
            tr!("set.template_example", file = format!("{name}.mp4")),
            TEXT,
        );
        note(
            ui,
            tr!(
                "set.template_fields",
                fields = export::field_list(false),
                other = export::field_list(true)
            ),
            MUTED,
        );
    }

    fn limit_control(&mut self, ui: &mut Ui) {
        // As high as a plain control: it starts level with the row's name and grows down.
        let width = ui.max_rect().width().min(300.0);
        ui.allocate_ui_with_layout(vec2(width, CONTROL_H), Layout::top_down(Align::Max), |ui| {
            ui.spacing_mut().item_spacing.y = theme::GAP;
            limit_switch(
                ui,
                &mut self.config,
                &mut self.custom_limit,
                width,
                CONTROL_H,
            );
        });
    }

    /// «Закрыть окно через»: seconds, the number against the unit.
    fn notice_seconds_control(&mut self, ui: &mut Ui) {
        let mut seconds = f64::from(self.config.notice_seconds);
        let number = widgets::Number {
            min: 1.0,
            max: 60.0,
            decimals: 0,
            step: 1.0,
            suffix: t("unit.s_suffix").trim(),
        };
        let look = widgets::Field {
            right: true,
            ..widgets::Field::default()
        };
        if widgets::number_field_with(ui, "notice-seconds", &mut seconds, SECONDS_W, number, look)
            .changed()
        {
            self.config.notice_seconds = seconds as f32;
        }
    }

    /// «Сжать до»: the sizes as chips of equal width, a cross on each, in
    /// lines of up to three left to right, «+ Добавить» last; the block
    /// against the rows' right edge. At least one size, at most six, each
    /// once, smallest first.
    fn menu_sizes_control(&mut self, ui: &mut Ui) {
        let room = ui.max_rect().width();
        let count = self.config.menu_sizes.len() + usize::from(self.menu_draft.is_some());
        let can_add =
            self.menu_draft.is_none() && self.config.menu_sizes.len() < config::MAX_MENU_SIZES;
        let cells = count + usize::from(can_add);
        let (per_line, block) = chip_grid(room, cells);
        let mb = t("unit.mb_suffix").trim();
        let number = widgets::Number {
            min: 0.1,
            max: 100_000.0,
            decimals: 1,
            step: 1.0,
            suffix: mb,
        };
        let can_remove = config::can_remove_menu_size(&self.config.menu_sizes);
        let mut remove = None;
        let mut any_focus = false;
        ui.allocate_ui_with_layout(
            vec2(block.x, CONTROL_H),
            Layout::top_down(Align::Min),
            |ui| {
                let (area, _) = ui.allocate_exact_size(block, Sense::hover());
                let cell = |i: usize| {
                    let (line, col) = (i / per_line, i % per_line);
                    Rect::from_min_size(
                        area.min
                            + vec2(
                                col as f32 * (CHIP_W + CHIP_GAP),
                                line as f32 * (CONTROL_H + CHIP_GAP),
                            ),
                        vec2(CHIP_W, CONTROL_H),
                    )
                };
                for k in 0..self.config.menu_sizes.len() {
                    let mut c = ui.new_child(UiBuilder::new().max_rect(cell(k)));
                    // Typed into a copy: a size the list has already is marked and not taken.
                    let mut value = self.config.menu_sizes[k];
                    let id = c.make_persistent_id(("menu-size", k));
                    let typed: Option<String> = c.data(|d| d.get_temp(id.with("typed")));
                    let duplicate = typed
                        .as_deref()
                        .and_then(widgets::parse_number)
                        .is_some_and(|v| {
                            config::check_menu_size(&self.config.menu_sizes, v, Some(k))
                                == Err(config::MenuSizeRefusal::Duplicate)
                        });
                    let look = widgets::Field {
                        right: true,
                        reserve: CHIP_CROSS,
                        error: duplicate,
                        ..widgets::Field::default()
                    };
                    let r = widgets::number_field_with(
                        &mut c,
                        ("menu-size", k),
                        &mut value,
                        CHIP_W,
                        number,
                        look,
                    );
                    let r = if duplicate {
                        r.on_hover_text(t("set.menu_duplicate"))
                    } else {
                        r
                    };
                    any_focus |= r.has_focus();
                    if r.changed()
                        && config::check_menu_size(&self.config.menu_sizes, value, Some(k)).is_ok()
                    {
                        self.config.menu_sizes[k] = value;
                    }
                    let hint = if can_remove {
                        t("set.menu_remove")
                    } else {
                        t("set.menu_last")
                    };
                    if chip_cross(&mut c, cell(k), can_remove, hint) {
                        remove = Some(k);
                    }
                }
                let mut next = self.config.menu_sizes.len();
                if let Some(mut text) = self.menu_draft.take() {
                    let rect = cell(next);
                    let mut c = ui.new_child(UiBuilder::new().max_rect(rect));
                    let value = widgets::parse_number(&text);
                    let refusal =
                        value.map(|v| config::check_menu_size(&self.config.menu_sizes, v, None));
                    let wrong = matches!(refusal, Some(Err(_)));
                    let look = widgets::Field {
                        right: true,
                        reserve: CHIP_CROSS,
                        error: wrong,
                        suffix: mb,
                        ..widgets::Field::default()
                    };
                    let id = c.make_persistent_id("menu-draft");
                    let first = c.data(|d| d.get_temp::<bool>(id.with("asked"))).is_none();
                    let r = widgets::text_field(
                        &mut c,
                        &mut text,
                        CHIP_W,
                        widgets::Field {
                            focus: first,
                            id: Some(id),
                            ..look
                        },
                    );
                    c.data_mut(|d| d.insert_temp(id.with("asked"), true));
                    let r = match refusal {
                        Some(Err(config::MenuSizeRefusal::Duplicate)) => {
                            r.on_hover_text(t("set.menu_duplicate"))
                        }
                        Some(Err(config::MenuSizeRefusal::Full)) => {
                            r.on_hover_text(tr!("set.menu_full", count = config::MAX_MENU_SIZES))
                        }
                        _ => r,
                    };
                    any_focus |= r.has_focus();
                    let cancel = chip_cross(&mut c, rect, true, t("common.cancel"));
                    let left = r.lost_focus();
                    if cancel || (left && text.trim().is_empty()) {
                        c.data_mut(|d| d.remove::<bool>(id.with("asked")));
                    } else if left && let (Some(v), Some(Ok(()))) = (value, refusal) {
                        self.config.menu_sizes.push(v);
                        c.data_mut(|d| d.remove::<bool>(id.with("asked")));
                    } else {
                        self.menu_draft = Some(text);
                    }
                    next += 1;
                }
                if can_add {
                    let mut c = ui.new_child(UiBuilder::new().max_rect(cell(next)));
                    if widgets::secondary_button_sized(
                        &mut c,
                        t("set.menu_add"),
                        Some(vec2(CHIP_W, CONTROL_H)),
                    )
                    .on_hover_text(t("set.menu_add_hint"))
                    .clicked()
                    {
                        self.menu_draft = Some(String::new());
                    }
                }
            },
        );
        if let Some(k) = remove {
            self.config.menu_sizes.remove(k);
        }
        // Smallest first, once nothing is being typed.
        if !any_focus && self.menu_draft.is_none() {
            config::tidy_menu_sizes(&mut self.config.menu_sizes);
        }
    }
    fn encoder_notes(&mut self, ui: &mut Ui, _width: f32) {
        let codec = self.config.codec;
        let known = lock(&self.encoders).clone();
        let resolved = encoders::resolve(self.config.encoder, codec, known.as_ref());
        if known.is_some() {
            let text = match resolved.missing {
                Some(missing) => tr!("panels.encoder_cpu_instead", name = missing.label()),
                None => tr!(
                    "set.encoder_now",
                    name = super::panels::encoder_name(resolved.encoder)
                ),
            };
            note(
                ui,
                text,
                if resolved.missing.is_some() {
                    TEXT
                } else {
                    MUTED
                },
            );
        }
    }

    fn detect_control(&mut self, ui: &mut Ui) {
        let checking = lock(&self.encoders).is_none();
        if checking {
            widgets::spinner(ui);
        }
        let r = ui
            .add_enabled_ui(!checking && self.tools.is_ok(), |ui| {
                widgets::secondary_button(ui, t("set.detect_again"))
            })
            .inner;
        if r.on_hover_text(t("set.detect_hint")).clicked() {
            self.detect_encoders_again(ui.ctx());
        }
    }

    fn detect_notes(&mut self, ui: &mut Ui, _width: f32) {
        let known = lock(&self.encoders).clone();
        match &known {
            None => {
                note(ui, t("panels.checking_gpu"), MUTED);
            }
            Some(k) => {
                let mut found: Vec<String> = Vec::new();
                for e in Encoder::HARDWARE {
                    let codecs: Vec<&str> = encoders::CODECS
                        .into_iter()
                        .filter(|c| k.detection.has(*c, e))
                        .map(codec_label)
                        .collect();
                    if !codecs.is_empty() {
                        found.push(format!("{} ({})", e.label(), codecs.join(", ")));
                    }
                }
                let found = if found.is_empty() {
                    t("set.detect_none").to_string()
                } else {
                    found.join(" · ")
                };
                note(ui, tr!("set.detect_found", list = found), TEXT);
                for line in &k.detection.notes {
                    note(ui, line.as_str(), TEXT);
                }
                if !k.failed.is_empty() {
                    let failed: Vec<String> = k
                        .failed
                        .iter()
                        .map(|(c, e)| format!("{} {}", e.label(), codec_label(*c)))
                        .collect();
                    note(
                        ui,
                        tr!("set.detect_failed", list = failed.join(", ")),
                        MUTED,
                    );
                }
                if !k.version.is_empty() {
                    note(ui, k.version.as_str(), theme::DIM);
                }
                self.nvidia_card(ui, k);
            }
        }
        let label = if self.encoder_info_open {
            t("set.gpu_info_hide")
        } else {
            t("set.gpu_info_show")
        };
        if widgets::link_sized(ui, label, theme::SIZE_CAPTION).clicked() {
            self.encoder_info_open = !self.encoder_info_open;
        }
        if self.encoder_info_open {
            Frame::new()
                .fill(theme::SIDE)
                .stroke(Stroke::new(1.0, theme::LINE))
                .corner_radius(CornerRadius::same(theme::R_CARD))
                .inner_margin(Margin::same(theme::PAD_CARD as i8))
                .show(ui, |ui| {
                    note(ui, t("set.gpu_info"), MUTED);
                });
        }
    }

    /// «NVIDIA»: the driver, its NVENC API, and each codec with a reason
    /// when it is not there.
    fn nvidia_card(&mut self, ui: &mut Ui, k: &Known) {
        let d = &k.detection;
        let nv = &d.nvidia;
        if !nv.present() {
            note(ui, t("nvidia.none"), MUTED);
            return;
        }
        let mut again = false;
        Frame::new()
            .fill(theme::SIDE)
            .stroke(Stroke::new(1.0, theme::LINE))
            .corner_radius(CornerRadius::same(theme::R_CARD))
            .inner_margin(Margin::same(theme::PAD_CARD as i8))
            .show(ui, |ui| {
                widgets::text(ui, "NVIDIA", theme::semibold(theme::SIZE_BODY), TEXT);
                let api = nv.api.map(nvidia::api_text).unwrap_or_else(|| "?".into());
                note(
                    ui,
                    tr!(
                        "nvidia.versions",
                        driver = nvidia::shown_version(nv),
                        api = api
                    ),
                    TEXT,
                );
                for codec in encoders::CODECS {
                    let line = if d.has(codec, Encoder::Nvenc) {
                        let basic = d.basic.contains(&(codec, Encoder::Nvenc));
                        if basic {
                            format!("{} \u{2713} {}", codec_label(codec), t("nvidia.basic"))
                        } else {
                            format!("{} \u{2713}", codec_label(codec))
                        }
                    } else {
                        format!("{} \u{2717} {}", codec_label(codec), nvenc_reason(d, codec))
                    };
                    note(ui, line, TEXT);
                }
                if !nv.new_enough() {
                    note(
                        ui,
                        tr!(
                            "nvidia.driver_old",
                            version = nvidia::shown_version(nv),
                            needed = nvidia::needed_driver()
                        ),
                        MUTED,
                    );
                }
                let checking = lock(&self.encoders).is_none();
                again = ui
                    .add_enabled_ui(!checking && self.tools.is_ok(), |ui| {
                        widgets::secondary_button(ui, t("nvidia.check_again"))
                    })
                    .inner
                    .on_hover_text(t("nvidia.check_again_hint"))
                    .clicked();
            });
        if again {
            self.detect_encoders_again(ui.ctx());
        }
    }

    fn version_control(&mut self, ui: &mut Ui) {
        widgets::tabular_text(
            ui,
            format!("FrameCut {}", env!("CARGO_PKG_VERSION")),
            theme::semibold(theme::SIZE_BODY),
            MUTED,
        );
    }

    /// «Скопировать отчёт» and «Открыть папку журналов»: side by side, or
    /// one under the other, as wide, where there is no room for both.
    fn report_control(&mut self, ui: &mut Ui) {
        let [copy_w, logs_w] = report_buttons(ui);
        let width = ui.max_rect().width();
        let beside = copy_w + CHIP_GAP + logs_w <= width + 0.5;
        let (size, layout) = if beside {
            (None, Layout::right_to_left(Align::Center))
        } else {
            // It starts level with the row's name and grows down.
            let size = vec2(copy_w.max(logs_w), CONTROL_H);
            (Some(size), Layout::top_down(Align::Max))
        };
        let (copy, logs) = ui
            .allocate_ui_with_layout(vec2(width, CONTROL_H), layout, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(CHIP_GAP);
                (
                    widgets::secondary_button_sized(ui, t("report.copy"), size),
                    widgets::secondary_button_sized(ui, t("report.open_logs"), size),
                )
            })
            .inner;
        if copy.on_hover_text(t("report.copy_hint")).clicked() {
            ui.ctx().copy_text(crate::crash::report_text(None));
            self.notice = Some((t("report.copied").into(), true, Instant::now()));
        }
        if logs.on_hover_text(t("report.open_logs_hint")).clicked() {
            crate::crash::open_logs();
        }
    }

    /// «Показать подсказку снова»: «Больше не показывать» is forgotten and the
    /// hint comes back, at once over an empty window (the settings close so
    /// it is seen), else once no file is open.
    fn onboarding_control(&mut self, ui: &mut Ui) {
        if widgets::secondary_button(ui, t("about.onboarding_show")).clicked() {
            self.config.onboarding_dismissed = false;
            self.onboarding_hidden = false;
            if self.doc.is_none() {
                self.settings_open = false;
            } else {
                self.notice = Some((t("about.onboarding_later").into(), true, Instant::now()));
            }
        }
    }

    fn licenses_control(&mut self, ui: &mut Ui) {
        let folder = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("licenses")))
            .filter(|d| d.is_dir());
        let r = ui
            .add_enabled_ui(folder.is_some(), |ui| {
                widgets::secondary_button(ui, t("about.open"))
            })
            .inner;
        let r = if folder.is_none() {
            r.on_disabled_hover_text(t("about.no_licenses"))
        } else {
            r
        };
        if r.clicked()
            && let Some(folder) = folder
        {
            let _ = process::open_with_default_app(&folder);
        }
    }

    fn github_control(&mut self, ui: &mut Ui) {
        let repository = update::repository();
        let label = repository.as_ref().map_or_else(
            || t("about.open").to_string(),
            |r| format!("github.com/{r}"),
        );
        let r = ui
            .add_enabled_ui(repository.is_some(), |ui| widgets::link(ui, &label))
            .inner;
        let r = if repository.is_none() {
            r.on_disabled_hover_text(t("about.no_repo"))
        } else {
            r
        };
        if r.clicked()
            && let Some(repository) = repository
            && let Err(e) = process::open_url(&repository.home_page())
        {
            self.notice = Some((tr!("error.browser", error = e), false, Instant::now()));
        }
    }
}

fn language_tabs() -> Vec<widgets::Tab<'static>> {
    let names = Lang::ALL.iter().map(|l| l.native_name());
    names.map(|name| widgets::Tab::new(name, "")).collect()
}

/// Widths of «Скопировать отчёт» and «Открыть папку журналов».
fn report_buttons(ui: &Ui) -> [f32; 2] {
    [t("report.copy"), t("report.open_logs")].map(|label| widgets::secondary_width(ui, label))
}

/// What the two take in `room`: both side by side, or the wider one alone.
fn report_width(ui: &Ui, room: f32) -> f32 {
    let [copy, logs] = report_buttons(ui);
    let both = copy + CHIP_GAP + logs;
    if both <= room { both } else { copy.max(logs) }
}

/// Room kept in a chip's field for its cross.
const CHIP_CROSS: f32 = 20.0;

/// Chips of «Сжать до» in `room`: how many go in a line (up to
/// [`CHIPS_PER_LINE`], no more than there are) and the block they make.
fn chip_grid(room: f32, cells: usize) -> (usize, egui::Vec2) {
    let fit = ((room + CHIP_GAP) / (CHIP_W + CHIP_GAP)).floor().max(1.0) as usize;
    let per_line = fit.min(CHIPS_PER_LINE).min(cells.max(1));
    let lines = cells.max(1).div_ceil(per_line);
    let size = vec2(
        per_line as f32 * (CHIP_W + CHIP_GAP) - CHIP_GAP,
        lines as f32 * (CONTROL_H + CHIP_GAP) - CHIP_GAP,
    );
    (per_line, size)
}

/// The small cross inside a chip, on its right: 16 across, always shown,
/// lit under the mouse; dim and inert when `enabled` is false. True when clicked.
fn chip_cross(ui: &mut Ui, chip: Rect, enabled: bool, hint: &str) -> bool {
    let rect = Rect::from_center_size(
        pos2(chip.right() - 8.0 - 8.0, chip.center().y),
        egui::Vec2::splat(16.0),
    );
    let id = ui.make_persistent_id(("chip-cross", chip.min.x as i32, chip.min.y as i32));
    let resp = ui
        .interact(
            rect,
            id,
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        )
        .on_hover_text(hint);
    let lit = resp.hovered() && enabled;
    let p = ui.painter();
    if lit {
        p.rect_filled(rect, CornerRadius::same(theme::R_BUTTON), theme::TAB_HOVER);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if lit {
        TEXT
    } else if enabled {
        MUTED
    } else {
        MUTED.gamma_multiply(0.45)
    };
    icons::paint(p, Icon::Close, rect.center(), 12.0, color);
    widgets::focus_ring(ui, &resp, rect, theme::R_INNER);
    enabled && resp.clicked()
}

/// Every row back to its default (see [`App::reset_all_settings`]).
fn reset_all(config: &mut Config) {
    for row in rows() {
        row.reset(config);
    }
}

/// The encoder: which one, how a video card is driven, what happens when it fails.
fn encoder_rows() -> Vec<Row> {
    use framecut_core::config::{EncoderChoice, GpuQuality};
    vec![
        choice(
            Section::Export,
            "set.encoder",
            "set.encoder_desc",
            || {
                EncoderChoice::ALL
                    .iter()
                    .map(|&c| choice_name(c).to_string())
                    .collect()
            },
            true,
            |c| index_of(&EncoderChoice::ALL, &c.encoder),
            |c, k| c.encoder = EncoderChoice::ALL[k.min(EncoderChoice::ALL.len() - 1)],
        )
        .group("settings.group.encoding")
        .extra(App::encoder_notes),
        choice(
            Section::Export,
            "set.gpu_quality",
            "set.gpu_quality_desc",
            || {
                vec![
                    t("set.gpu_faster").into(),
                    t("set.gpu_balanced").into(),
                    t("set.gpu_better").into(),
                ]
            },
            false,
            |c| index_of(&GpuQuality::ALL, &c.gpu_quality),
            |c, k| c.gpu_quality = GpuQuality::ALL[k.min(GpuQuality::ALL.len() - 1)],
        ),
        toggle(
            Section::Export,
            "set.hw_fallback",
            "set.hw_fallback_desc",
            |c| c.hw_fallback,
            |c, v| c.hw_fallback = v,
        ),
        custom(
            Section::Export,
            "set.detect",
            "set.detect_desc",
            App::detect_control,
            0.0,
            None,
        )
        .extra(App::detect_notes),
    ]
}

/// An encoder choice by name, without what «Авто» stands for now.
fn choice_name(choice: framecut_core::config::EncoderChoice) -> &'static str {
    match Encoder::of(choice) {
        None => t("enc.auto"),
        Some(e) => super::panels::encoder_name(e),
    }
}

/// «H.264», «H.265», «AV1».
fn codec_label(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "H.264",
        VideoCodec::H265 => "H.265",
        VideoCodec::Av1 => "AV1",
    }
}

/// Why NVENC does not do `codec` here, in a few words.
fn nvenc_reason(d: &encoders::Detection, codec: VideoCodec) -> String {
    use nvidia::ProblemKind::*;
    let kind = d.problem(codec, Encoder::Nvenc).map_or(Other, |c| c.kind);
    // H.264 works, AV1 does not: a card older than the RTX 40.
    let card_too_old = codec == VideoCodec::Av1
        && d.has(VideoCodec::H264, Encoder::Nvenc)
        && matches!(kind, CodecNotSupported | NoDevice | Other);
    if card_too_old {
        return t("nvidia.need_rtx40").into();
    }
    match kind {
        DriverTooOld => tr!("nvidia.need_driver", needed = nvidia::needed_driver()),
        NoDriver => t("nvidia.no_driver").into(),
        NoDevice => t("nvidia.no_device").into(),
        CodecNotSupported => t("nvidia.codec_unsupported").into(),
        NotInBuild => t("nvidia.not_in_build").into(),
        Other => t("nvidia.failed").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_after_shows_only_with_the_done_window() {
        let names = |config: &Config| -> Vec<&'static str> {
            rows()
                .into_iter()
                .filter(|r| r.shown(config))
                .map(|r| r.name)
                .collect()
        };
        let close = Config {
            after_save: AfterSave::Close,
            ..Config::default()
        };
        let notice = Config {
            after_save: AfterSave::Notice,
            ..Config::default()
        };
        assert!(!names(&close).contains(&"set.notice_seconds"));
        let shown = names(&notice);
        let at = shown
            .iter()
            .position(|n| *n == "set.notice_seconds")
            .expect("shown with «Готово»");
        // Right under «После сохранения», moved in.
        assert_eq!(shown[at - 1], "set.after_save");
        let row = rows()
            .into_iter()
            .find(|r| r.name == "set.notice_seconds")
            .unwrap();
        assert!(row.nested() && row.resettable());
    }

    #[test]
    fn rows_line_up_and_keep_the_reset_slot() {
        // However wide a control asks to be, the text keeps its least width.
        for width in [460.0, 600.0, 700.0] {
            for wanted in [40.0, 240.0, 352.0, 900.0] {
                let control = control_room(width, wanted);
                assert!(control <= wanted);
                assert!(
                    width - control - RESET_GAP - RESET_SLOT_W - TEXT_GAP >= TEXT_MIN_W - 0.01,
                    "{width} {wanted}"
                );
                assert!(
                    text_room(width, control, 0.0) + TEXT_GAP + RESET_SLOT_W + RESET_GAP + control
                        <= width + 0.01
                );
            }
        }
        assert_eq!(on_grid(60.0), 60.0);
        assert_eq!(on_grid(61.0), 64.0);
        assert_eq!(on_grid(ROW_H) % ROW_GRID, 0.0);
    }

    /// «Сбросить» is on the middle line of its control, at one distance from
    /// it, however long the description on the left is.
    #[test]
    fn the_smooth_timeline_is_a_beta_and_off() {
        for lang in [Lang::Ru, Lang::En] {
            i18n::scoped(lang, || {
                let mut s = super::uitest::Screen::new(vec2(900.0, 1200.0), Config::default());
                assert!(!s.app.config.smooth_timeline);
                s.app.settings_open = true;
                s.app.config.settings_section = Section::Appearance.id().into();
                s.draw();
                let find = |key| {
                    let mut all = s.texts.iter().filter(|(text, ..)| text == t(key));
                    let (_, rect, shown) = all.next().expect(key);
                    assert!(all.next().is_none(), "{key} once");
                    assert!((shown.area() - rect.area()).abs() < 0.1, "{key} whole");
                    *rect
                };
                let (name, mark) = (find("set.smooth_timeline"), find("set.beta"));
                assert!(mark.left() > name.right() && mark.left() < name.right() + 24.0);
                // The letters' own middles: some reach below the line.
                let off = mark.center().y - name.center().y;
                assert!(off.abs() < 4.0, "{off}");
                let level = |c: &&Rect| (c.center().y - name.center().y).abs() < 30.0;
                for c in s.controls().iter().filter(level) {
                    assert!(
                        c.right() < name.left()
                            || c.left() > mark.right() + 6.0
                            || c.contains_rect(mark)
                    );
                }
            });
        }
    }

    fn appearance(size: egui::Vec2) -> super::uitest::Screen {
        let mut s = super::uitest::Screen::new(size, Config::default());
        s.app.settings_open = true;
        s.app.config.settings_section = Section::Appearance.id().into();
        s.draw();
        s
    }

    /// The accents as they are on the screen, in their order.
    fn swatches(s: &super::uitest::Screen) -> Vec<Rect> {
        theme::ACCENTS
            .iter()
            .map(|(name, _)| s.one(egui::Role::RadioButton, t(name)).rect)
            .collect()
    }

    fn near(a: egui::Pos2, b: egui::Pos2) -> bool {
        (a - b).length() < 0.6
    }

    #[test]
    fn an_accent_is_chosen_by_its_swatch() {
        let mut s = appearance(vec2(1280.0, 1200.0));
        let all = swatches(&s);
        assert_eq!(all.len(), 24);
        for (k, r) in all.iter().enumerate() {
            assert!((r.size() - vec2(26.0, 26.0)).length() < 0.1);
            let place = vec2((k % 12) as f32, (k / 12) as f32) * 38.0;
            assert!(near(r.min, all[0].min + place), "{k}");
            let drawn = |(at, radius, fill, _, _): &&uitest::Circle| {
                near(*at, r.center()) && *radius == 13.0 && *fill == theme::rgb(theme::ACCENTS[k].1)
            };
            assert_eq!(s.circles.iter().filter(drawn).count(), 1, "{k}");
        }
        // The white ring is around the chosen one alone, whole, also at the
        // left edge of the rows.
        let ring = |s: &super::uitest::Screen| {
            let white = |c: &&uitest::Circle| c.3.color == egui::Color32::WHITE;
            let mut found = s.circles.iter().filter(white);
            let &(at, radius, _, line, clip) = found.next().expect("a ring");
            assert!(found.next().is_none());
            assert!(radius - line.width / 2.0 > 13.0, "outside the colour");
            let out = egui::Vec2::splat(2.0 * (radius + line.width / 2.0));
            assert!(clip.contains_rect(Rect::from_center_size(at, out)));
            at
        };
        assert!(near(ring(&s), all[0].center()));
        // Its name is at the rows' right edge, level with the row's own.
        let named = |s: &super::uitest::Screen, key: &'static str| {
            let mut found = s.texts.iter().filter(|(text, ..)| text == t(key));
            let rect = found.next().map(|(_, r, _)| *r);
            assert!(found.next().is_none());
            rect
        };
        let (row, name) = (named(&s, "set.accent"), named(&s, "color.amber"));
        let (row, name) = (row.unwrap(), name.unwrap());
        assert!((row.center().y - name.center().y).abs() < 4.0);
        let button = s.one(egui::Role::Button, t("set.accent_pick")).rect;
        assert!((name.right() - button.right()).abs() < 2.0);
        assert!(name.bottom() < all[0].top() && all[12].bottom() < button.top());
        // The hand and the name under the mouse.
        s.point(all[13].center(), false);
        assert_eq!(s.cursor, egui::CursorIcon::PointingHand);
        for _ in 0..20 {
            s.pass(Vec::new());
        }
        assert!(named(&s, "color.blue").is_some(), "its name");
        // Clicked: at once, and with «Сбросить» back to amber.
        s.click(all[13].center());
        assert_eq!(s.app.config.accent, theme::ACCENTS[13].1);
        assert_eq!(theme::acc(&s.context()), theme::rgb(theme::ACCENTS[13].1));
        assert!(near(ring(&s), all[13].center()));
        assert!(named(&s, "color.blue").is_some() && named(&s, "color.amber").is_none());
        let level = |r: &uitest::Shown| (r.rect.center().y - row.center().y).abs() < 4.0;
        let resets = s.all(egui::Role::Link, t("common.reset"));
        let reset = resets.into_iter().find(level).expect("level").rect;
        s.click(reset.center());
        assert_eq!(s.app.config, {
            let kept = s.app.config.clone();
            Config {
                accent: Config::default().accent,
                ..kept
            }
        });
        assert_eq!(theme::acc(&s.context()), theme::ACC_DEFAULT);
    }

    /// «Акцент только на таймлайне»: under the colour and «Свой цвет», on at
    /// first. Only turned off it lets the accent on the main controls, with
    /// the next frame; «Сбросить» turns it on again.
    #[test]
    fn the_accent_stays_on_the_timeline_until_it_is_let_out() {
        let mut s = appearance(vec2(1280.0, 1400.0));
        let name = t("set.accent_timeline_only");
        let order: Vec<_> = rows().iter().map(|r| r.name).collect();
        let at = |name| order.iter().position(|n| *n == name).unwrap();
        assert_eq!(at("set.accent_timeline_only"), at("set.accent_custom") + 1);
        assert_eq!(at("set.accent_custom"), at("set.accent") + 1);
        s.scroll_down(pos2(700.0, 700.0));
        let switch = s.one(egui::Role::CheckBox, name).rect;
        let button = s.one(egui::Role::Button, t("set.accent_pick")).rect;
        assert!(switch.top() > button.bottom());
        assert!(s.app.config.accent_timeline_only);
        // Another switch that is on, on the same page.
        let other = s.one(egui::Role::CheckBox, t("set.smooth_timeline"));
        s.app.config.smooth_timeline = true;
        s.draw();
        let track = |s: &super::uitest::Screen| {
            let same = |r: &Rect| (r.center() - other.rect.center()).length() < 1.0;
            let mut found = s.fills.iter().filter(|(r, _)| same(r));
            found.next().expect("its track").1
        };
        assert_eq!(track(&s), theme::PRIMARY);
        // Another colour changes nothing but the timeline.
        let blue = theme::ACCENTS[13].1;
        s.app.config.accent = blue;
        s.pass(Vec::new());
        assert_eq!(track(&s), theme::PRIMARY);
        assert_eq!(theme::acc(&s.context()), theme::rgb(blue));
        s.press(switch.center());
        assert!(!s.app.config.accent_timeline_only);
        s.pass(Vec::new());
        assert_eq!(track(&s), theme::rgb(blue), "with the next frame");
        s.app.config.accent = theme::ACCENTS[18].1;
        s.pass(Vec::new());
        assert_eq!(track(&s), theme::rgb(theme::ACCENTS[18].1));
        s.click(switch.center());
        assert!(s.app.config.accent_timeline_only);
        assert_eq!(track(&s), theme::PRIMARY);
        // «Сбросить» is there only while it is off.
        let reset = |s: &super::uitest::Screen| {
            let level = |r: &uitest::Shown| (r.rect.center().y - switch.center().y).abs() < 4.0;
            let all = s.all(egui::Role::Link, t("common.reset"));
            all.into_iter().find(level)
        };
        assert!(reset(&s).is_none());
        s.click(switch.center());
        let link = reset(&s).expect("turned off").rect;
        s.click(link.center());
        assert!(s.app.config.accent_timeline_only);
        assert_eq!(track(&s), theme::PRIMARY);
    }

    #[test]
    fn the_swatches_go_on_in_another_line() {
        assert_eq!(swatches_per_line(444.0), 12);
        assert_eq!(swatches_per_line(443.0), 11);
        assert_eq!(swatches_per_line(2000.0), 12);
        assert_eq!(swatches_per_line(10.0), 1);
        // Narrower than the smallest window: still all of them in the row; the
        // button of «Свой цвет» is under its text there.
        let mut s = appearance(vec2(560.0, 1200.0));
        s.draw();
        let all = swatches(&s);
        let line = all.iter().filter(|r| r.top() == all[0].top()).count();
        assert!(line < 12, "{line}");
        for (k, r) in all.iter().enumerate() {
            let place = vec2((k % line) as f32, (k / line) as f32) * 38.0;
            assert!(near(r.min, all[0].min + place), "{k}");
        }
        let button = s.one(egui::Role::Button, t("set.accent_pick")).rect;
        assert!(all[23].bottom() < button.top());
        let (_, name, _) = s.texts.iter().find(|x| x.0 == t("color.amber")).unwrap();
        assert!(all[line - 1].right() <= name.right() + 0.5);
    }

    #[test]
    fn any_colour_can_be_picked_and_a_dark_one_is_made_lighter() {
        use framecut_core::config::Rgb;
        let mut s = appearance(vec2(1280.0, 1200.0));
        s.scroll_down(pos2(700.0, 700.0));
        let button = s.one(egui::Role::Button, t("set.accent_pick")).rect;
        assert!(s.all(egui::Role::Slider, t("set.accent_hue")).is_empty());
        s.click(button.center());
        let shades = s.one(egui::Role::Slider, t("set.accent_shades")).rect;
        let hues = s.one(egui::Role::Slider, t("set.accent_hue")).rect;
        // Blue by its hue; the full colour is in the upper right corner.
        s.click(hues.lerp_inside(vec2(2.0 / 3.0, 0.5)));
        s.click(shades.right_top() + vec2(-0.1, 0.1));
        let near_blue = s.app.config.accent.0;
        let blue = near_blue[0] < 6 && near_blue[1] < 6 && near_blue[2] > 250;
        assert!(blue, "{near_blue:?} {shades:?} {hues:?}");
        // Kept as chosen; shown lighter, still blue.
        let shown = theme::acc(&s.context());
        assert!(theme::contrast(shown, theme::BG) >= theme::ACC_CONTRAST);
        assert!(shown.b() > shown.r() && shown.b() > shown.g());
        assert!(
            s.fills
                .iter()
                .any(|(r, c)| button.contains_rect(*r) && *c == shown)
        );
        assert!(
            s.texts
                .iter()
                .any(|(x, r, _)| x == t("set.accent_custom") && r.left() > 700.0)
        );
        // The square dragged to black and back keeps the hue.
        s.point(shades.right_bottom() - vec2(0.1, 0.1), true);
        assert_eq!(s.app.config.accent, Rgb([0, 0, 0]));
        s.pass(vec![egui::Event::PointerMoved(shades.right_top())]);
        assert_eq!(s.app.config.accent.0[2], 255);
        assert!(s.app.config.accent.0[0] < 6, "{}", s.app.config.accent);
        s.pass(vec![uitest::Screen::button(shades.right_top(), false)]);
        s.draw();
        // Typed: half a code changes nothing, a whole one is taken.
        let before = s.app.config.accent;
        let code = shades.left_bottom() + vec2(40.0, 10.0 + hues.height() + 10.0 + 17.0);
        s.click(code);
        let all = egui::Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        s.pass(vec![all, egui::Event::Text("#62c2".into())]);
        assert_eq!(s.app.config.accent, before);
        s.pass(vec![egui::Event::Text("7d".into())]);
        assert_eq!(s.app.config.accent, Rgb([0x62, 0xc2, 0x7d]));
        s.draw();
        // One of those offered: its name and its ring.
        assert!(s.texts.iter().any(|(x, ..)| x == t("color.green")));
        // Esc closes the picker, not the settings; the next one does.
        s.key(Key::Escape);
        s.draw();
        assert!(s.app.settings_open);
        assert!(s.all(egui::Role::Slider, t("set.accent_hue")).is_empty());
        s.key(Key::Escape);
        assert!(!s.app.settings_open);
        assert_eq!(s.app.config.accent, Rgb([0x62, 0xc2, 0x7d]));
    }

    #[test]
    fn reset_is_level_with_its_control() {
        use eframe::egui::Role;
        i18n::scoped(Lang::Ru, || {
            let config = Config {
                wave_mode: WaveMode::Normal,
                encoder: framecut_core::config::EncoderChoice::Cpu,
                hw_fallback: false,
                ..Config::default()
            };
            let mut screen = super::uitest::Screen::new(vec2(1280.0, 2400.0), config);
            screen.app.settings_open = true;
            for (section, least) in [(Section::Export, 2), (Section::Appearance, 1)] {
                screen.app.config.settings_section = section.id().into();
                screen.draw();
                let resets = screen.all(Role::Link, t("common.reset"));
                assert!(resets.len() >= least, "{section:?}\n{}", screen.dump());
                let mut controls = screen.controls();
                controls.retain(|c| c.width() > 1.0);
                for r in resets {
                    // A switch's cells begin 4 inside its edge.
                    let near = controls
                        .iter()
                        .filter(|c| (c.left() - r.rect.right() - RESET_GAP).abs() <= 5.0)
                        .map(|c| (c.center().y - r.rect.center().y).abs())
                        .fold(f32::MAX, f32::min);
                    assert!(near <= 1.0, "{section:?}: {near} off, {r:?}\n{controls:?}");
                }
            }
        });
    }

    #[test]
    fn compress_chips_go_up_to_three_in_a_line() {
        let (per_line, size) = chip_grid(400.0, 7);
        assert_eq!(per_line, 3);
        assert_eq!(
            size,
            vec2(
                3.0 * CHIP_W + 2.0 * CHIP_GAP,
                3.0 * CONTROL_H + 2.0 * CHIP_GAP
            )
        );
        let (per_line, size) = chip_grid(240.0, 3);
        assert_eq!(per_line, 2);
        assert_eq!(size.y, 2.0 * CONTROL_H + CHIP_GAP);
        // Two chips: as wide as two.
        assert_eq!(chip_grid(400.0, 2).0, 2);
        assert_eq!(chip_grid(50.0, 4).0, 1);
    }

    #[test]
    fn every_row_goes_back_to_its_default() {
        // A settings file with every setting changed.
        let mut changed = Config {
            open_last_folder: false,
            animations: false,
            auto_copy_to_clipboard: false,
            name_template: "{date} {name}".into(),
            size_limit_mb: 50.0,
            show_size_limit: false,
            notify_on_export: false,
            sound_on_export: true,
            after_save: AfterSave::Close,
            notice_seconds: 9.0,
            menu_sizes: vec![8.0],
            compress_target: CompressTarget::ExportDir,
            play_start: PlayStart::Playhead,
            loop_playback: true,
            frame_step: 5,
            jump_seconds: 30.0,
            show_keyframes: false,
            ui_scale: 150,
            list_density: ListDensity::Compact,
            list_thumbs: false,
            wave_mode: WaveMode::Normal,
            smooth_timeline: true,
            accent: framecut_core::config::Rgb([0, 0, 0x80]),
            accent_timeline_only: false,
            encoder: framecut_core::config::EncoderChoice::Nvidia,
            gpu_quality: framecut_core::config::GpuQuality::Better,
            hw_fallback: false,
            cache_limit_mb: 2000,
            trash_source_after_export: true,
            trash_confirm: false,
            remux_audio_to_aac: false,
            trash_source_after_remux: true,
            hw_preview_decode: HwDecode::Off,
            perf_log: true,
            preview_quality: PreviewQuality::Low,
            ask_name_before_export: true,
            export_low_priority: false,
            export_threads: ExportThreads::Half,
            check_updates: false,
            auto_download_updates: true,
            volume_unit: framecut_core::gain::Unit::Percent,
            time_format: framecut_core::timefmt::Style::Millis,
            file_order: framecut_core::siblings::Order::Modified,
            resume_after_seek: false,
            play_selection: false,
            ..Config::default()
        };
        for a in Action::ALL {
            changed.keybinds.set(a, None);
        }
        for row in rows() {
            if !row.resettable() {
                continue;
            }
            assert!(
                !row.is_default(&changed),
                "{} was not changed by the test",
                row.name
            );
            row.reset(&mut changed);
            assert!(row.is_default(&changed), "{} did not go back", row.name);
        }
        // Everything a row covers is back: the rest of the file stays as it was.
        assert_eq!(changed, Config::default());
    }

    #[test]
    fn reset_all_keeps_what_is_the_users_own() {
        let dir = framecut_core::config::ExportDir {
            path: PathBuf::from(r"D:\cuts"),
            selected: true,
        };
        let mut config = Config {
            language: Some(Lang::En),
            export_dirs: vec![dir.clone()],
            mode: ExportMode::Precise,
            panel_left_w: 300.0,
            settings_section: "keys".into(),
            frame_step: 10,
            animations: false,
            accent_timeline_only: false,
            ..Config::default()
        };
        config.keybinds.set(Action::Export, None);
        reset_all(&mut config);
        assert!(config.accent_timeline_only, "on again");
        assert_eq!(config.language, Some(Lang::En));
        assert_eq!(config.export_dirs, vec![dir]);
        assert_eq!(config.mode, ExportMode::Precise);
        assert_eq!(config.panel_left_w, 300.0);
        assert_eq!(config.settings_section, "keys");
        assert_eq!(config.frame_step, 1);
        assert!(config.animations);
        assert!(config.keybinds.is_default(Action::Export));
    }

    #[test]
    fn every_row_has_words_in_both_languages() {
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                for row in rows() {
                    assert_ne!(t(row.name), row.name, "{lang:?}: {} has no name", row.name);
                    if !row.desc.is_empty() {
                        assert_ne!(
                            t(row.desc),
                            row.desc,
                            "{lang:?}: {} has no description",
                            row.desc
                        );
                    }
                    if let Some(group) = row.group {
                        assert_ne!(t(group), group);
                    }
                    if let Control::Choice { labels, .. } = &row.control {
                        assert!(labels().iter().all(|l| !l.is_empty()));
                    }
                }
                for s in Section::ALL {
                    assert!(!s.title().starts_with("settings."));
                }
            });
        }
    }

    #[test]
    fn search_finds_settings_by_name_description_and_keys() {
        let config = Config::default();
        let found = |q: &str| -> Vec<&'static str> {
            rows()
                .into_iter()
                .filter(|r| r.matches(q, &config))
                .map(|r| r.name)
                .collect()
        };
        i18n::scoped(Lang::Ru, || {
            assert!(found("анимац").contains(&"set.animations"));
            // A word of the description only.
            assert!(found("ВИДЕОФАЙЛАХ").contains(&"set.explorer"));
            // A shortcut by its keys.
            assert!(found("ctrl+e").contains(&Action::Export.title_key()));
            assert_eq!(found("цвет акц"), ["set.accent"]);
            assert!(found("свой цвет").contains(&"set.accent_custom"));
            assert_eq!(found("только на тайм"), ["set.accent_timeline_only"]);
            assert!(found("акцент").contains(&"set.accent_timeline_only"));
            assert!(found("ползунки").contains(&"set.accent_timeline_only"));
            assert!(found("zzzz").is_empty());
            assert_eq!(found("  ").len(), rows().len());
        });
        i18n::scoped(Lang::En, || {
            assert!(found("animation").contains(&"set.animations"));
            assert!(found("accent").contains(&"set.accent"));
            assert_eq!(found("timeline only"), ["set.accent_timeline_only"]);
            assert!(!found("анимац").contains(&"set.animations"));
        });
    }

    #[test]
    fn sections_are_remembered_by_name() {
        for s in Section::ALL {
            assert_eq!(Section::from_id(s.id()), s);
        }
        assert_eq!(Section::from_id(""), Section::General);
        assert_eq!(Section::from_id("from-a-newer-version"), Section::General);
        // Every section has something in it.
        let all = rows();
        for s in Section::ALL {
            assert!(all.iter().any(|r| r.section == s), "{s:?} is empty");
        }
    }

    /// Every section and a search, in both languages and two window sizes,
    /// drawn for a few frames: nothing panics and nothing changes by itself.
    #[test]
    fn every_section_draws() {
        use eframe::App as _;
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let (_tx, rx) = mpsc::channel();
        // No file list: nothing is read from the disk or decoded. Nor from
        // the network: the answer would change the settings halfway.
        let config = Config {
            show_browser: false,
            list_thumbs: false,
            check_updates: false,
            ..Config::default()
        };
        let mut app = App::new(
            &cc,
            config,
            crate::Mode::Full,
            framecut_core::instance::Command::Focus,
            rx,
            false,
        );
        app.config_path = None;
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = |app: &mut App, size: egui::Vec2| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            out.textures_delta.clear();
        };
        // The editor settles first (its panels, the folder of the file list).
        for size in [vec2(1280.0, 800.0), vec2(780.0, 540.0)] {
            draw(&mut app, size);
        }
        app.settings_open = true;
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                for size in [vec2(1280.0, 800.0), vec2(780.0, 540.0)] {
                    for (section, query) in Section::ALL
                        .into_iter()
                        .map(|s| (s, ""))
                        .chain([(Section::General, "ctrl"), (Section::General, "zzzz")])
                    {
                        app.config.settings_section = section.id().into();
                        app.settings_query = query.into();
                        let before = app.config.clone();
                        for _ in 0..3 {
                            draw(&mut app, size);
                        }
                        assert!(app.settings_open, "{lang:?} {section:?} closed by itself");
                        assert_eq!(app.config, before, "{lang:?} {section:?} {query:?}");
                    }
                }
            });
        }
    }

    /// Nothing going on, nothing drawn: the window sleeps until something
    /// happens (the file list and the export folders are watched in the
    /// background and wake it only when they change).
    #[test]
    fn an_idle_window_does_not_wake_itself() {
        use eframe::App as _;
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let (_tx, rx) = mpsc::channel();
        let dir = tempfile::tempdir().unwrap();
        // No look for updates: an answer from the network would come at any
        // moment and change the settings.
        let mut config = Config {
            list_thumbs: false,
            check_updates: false,
            ..Config::default()
        };
        config.add_export_dir(dir.path().to_path_buf());
        config.browse_dir = Some(dir.path().to_path_buf());
        let mut app = App::new(
            &cc,
            config,
            crate::Mode::Full,
            framecut_core::instance::Command::Focus,
            rx,
            false,
        );
        app.config_path = None;
        let mut frame = eframe::Frame::_new_kittest();
        let mut delay = std::time::Duration::ZERO;
        let mut causes = Vec::new();
        // Ten seconds of frames: what starts up (fades, the first look at the
        // folders) is over by then. The timers that go by the clock (the
        // settings written 0.4 s after a change, thumbnails held while the
        // window is resized) get real time halfway.
        for k in 0..100 {
            if k == 50 {
                std::thread::sleep(std::time::Duration::from_millis(800));
            }
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 800.0))),
                time: Some(k as f64 * 0.1),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            out.textures_delta.clear();
            delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            causes = ctx.repaint_causes();
        }
        assert!(
            delay > std::time::Duration::from_secs(3600),
            "woken after {delay:?} by {causes:?}"
        );
    }

    /// A section scrolled down leaves the others, and itself the next time,
    /// at the top; so do another search and the window opened again.
    #[test]
    fn every_section_opens_at_the_top() {
        i18n::scoped(Lang::Ru, || {
            let mut s = super::uitest::Screen::new(vec2(1200.0, 800.0), Config::default());
            s.app.settings_open = true;
            // Where the section's rows are, by its first texts under the title.
            let look = |s: &super::uitest::Screen| -> Vec<(String, Rect)> {
                s.words()
                    .into_iter()
                    .filter(|(_, r)| r.left() > 480.0 && r.top() > 150.0)
                    .collect()
            };
            let rows = pos2(750.0, 450.0);
            let mut at_top = Vec::new();
            for section in Section::ALL {
                s.app.set_settings_section(section);
                s.draw();
                at_top.push(look(&s));
            }
            let mut scrolled = 0;
            for (k, section) in Section::ALL.into_iter().enumerate() {
                s.app.set_settings_section(section);
                s.draw();
                assert_eq!(look(&s), at_top[k], "{section:?} after another");
                s.scroll_down(rows);
                scrolled += usize::from(look(&s) != at_top[k]);
                // Stays where it was scrolled to while it is shown.
                let there = look(&s);
                s.draw();
                assert_eq!(look(&s), there, "{section:?}");
            }
            assert!(scrolled >= 4, "{scrolled} sections scroll");
            let last = Section::ALL.len() - 1;
            assert_ne!(look(&s), at_top[last]);
            s.app.settings_open = false;
            s.draw();
            s.app.settings_open = true;
            s.draw();
            assert_eq!(look(&s), at_top[last], "opened again");
            // What a search finds is shown from its first line too.
            s.app.settings_query = "а".into();
            s.draw();
            let found = look(&s);
            s.scroll_down(rows);
            assert_ne!(look(&s), found);
            s.app.settings_query = "аа".into();
            s.draw();
            s.app.settings_query = "а".into();
            s.draw();
            assert_eq!(look(&s), found);
        });
    }

    #[test]
    fn the_window_fits_small_windows() {
        assert_eq!(fit(1920.0, 760.0, 960.0), 960.0);
        assert_eq!(fit(900.0, 760.0, 960.0), 852.0);
        assert_eq!(fit(780.0, 760.0, 960.0), 760.0);
        assert_eq!(fit(600.0, 760.0, 960.0), 584.0);
    }
}
