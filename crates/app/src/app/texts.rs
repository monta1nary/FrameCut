//! Sizes, times, paths and counts as they are said, and the switch of the size
//! limit.

use super::*;

/// The name of a file, without its folder.
pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// "9,7" in Russian, "9.7" in English.
pub(super) fn mb_text(bytes: u64) -> String {
    i18n::decimal(bytes as f64 / sizefit::MB, 1)
}

/// "18,4 МБ", "0,35 МБ", "245 МБ", "1,8 ГБ" (in English "18.4 MB").
pub(super) fn size_text(bytes: u64) -> String {
    i18n::size(bytes)
}

/// "40:12": a length without milliseconds.
pub(super) fn short_time(seconds: f64) -> String {
    tick_label(seconds, 1.0)
}

/// "18,7 с" ("18.7 s").
pub(super) fn seconds_text(seconds: f64) -> String {
    i18n::seconds(seconds)
}

/// «Выбрано»: "12,3 с (295 кадров)", or "12,3 с" in milliseconds.
pub(super) fn length_text(seconds: f64) -> String {
    framecut_core::timefmt::length_text(seconds)
}

/// The longest texts «Выбрано» can show for a file of `duration` seconds
/// with frames of `frame`,
/// with the number of frames and without. All digits are drawn as wide, so
/// only how many there are and the word's form matter: the last 21 numbers
/// have every form with the most digits.
pub(super) fn longest_chosen(duration: f64, frame: f64) -> (Vec<String>, String) {
    let with_frames = (0..=20)
        .map(|k| (duration - f64::from(k) * frame).max(0.0))
        .map(|s| chosen_text(s, true))
        .collect();
    (with_frames, chosen_text(duration, false))
}

/// Width of «Выбрано …» with the number of frames and without, whatever is
/// chosen in a file of `duration` seconds.
pub(super) fn chosen_widths(ui: &Ui, duration: f64, frame: f64) -> [f32; 2] {
    let width = |t: &String| widgets::tabular_width(ui, t, theme::font(theme::SIZE_BODY));
    let (with_frames, bare) = longest_chosen(duration, frame);
    let bare = width(&bare).ceil();
    let full = with_frames.iter().map(width).fold(bare, f32::max).ceil();
    [full, bare]
}

/// «Выбрано 43,9 с (2633 кадра)», or without the frames.
pub(super) fn chosen_text(seconds: f64, frames: bool) -> String {
    let time = if frames {
        length_text(seconds)
    } else {
        seconds_text(seconds)
    };
    tr!("view.selected", time = time)
}

/// The expected size: "≈ 18,4 МБ", a remark ("уточняется…", "приблизительно")
/// and what it is based on.
pub(super) fn estimate_text(
    e: Option<&Estimate>,
    refining: bool,
) -> (String, &'static str, String) {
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
pub(super) struct SizeStatus {
    /// The green dot: the file fits the limit.
    pub(super) fits: bool,
    /// "≈ 18,4 МБ".
    pub(super) size: String,
    /// Muted, before the limit: "· влезает в".
    pub(super) before: String,
    /// The limit, "25 МБ"; a click on it changes the limit. `None` when the
    /// limit is not shown.
    pub(super) limit: Option<String>,
    /// Muted, after the limit: " на 3,4 МБ", "· уточняется…".
    pub(super) after: String,
    pub(super) hover: String,
    /// Expected size / limit, for the bar in the export panel.
    pub(super) used: Option<f64>,
    /// Bytes left under the limit; negative over it.
    pub(super) spare: Option<f64>,
    /// "Подогнать под лимит": shown with `Ok`, disabled with the reason in `Err`.
    pub(super) fit_link: Option<Result<(), String>>,
    /// Bitrate, size and frame rate of "fit to size".
    pub(super) plan: Option<String>,
    /// What was lowered for it: «Частота снижена до 30 к/с.»
    pub(super) plan_notes: String,
    /// Said under the size: a fragment not even "fit to size" can help.
    pub(super) warning: Option<String>,
    pub(super) can_export: bool,
    /// About the codec, whatever is cut: AV1 that takes long or cannot be
    /// encoded here. The others come and go with the cut (`warning`).
    pub(super) codec_warning: Option<String>,
}

/// "20", "50", "100": the presets of the limit switch.
pub(super) fn limit_labels() -> Vec<String> {
    PRESETS
        .iter()
        .map(|p| export::format_mb(p.limit_mb))
        .collect()
}

/// Cells of the limit switch: the presets with their captions, and «Свой».
pub(super) fn limit_tabs(labels: &[String]) -> Vec<widgets::Tab<'_>> {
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
pub(super) fn limit_switch(
    ui: &mut Ui,
    config: &mut Config,
    custom: &mut bool,
    width: f32,
    height: f32,
) {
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
pub(super) fn folders(n: usize) -> String {
    trn!("unit.folders", n as u64, count = n)
}

/// "в 1 папку", "в 3 папки", "в 5 папок" ("to 3 folders").
pub(super) fn into_folders(n: usize) -> String {
    trn!("unit.into_folders", n as u64, count = n)
}

/// "из 1 папки", "из 3 папок" ("of 3 folders").
pub(super) fn of_folders(n: usize) -> String {
    trn!("unit.of_folders", n as u64, count = n)
}

/// Until a countdown of whole seconds shows the next number.
pub(super) fn next_second(left: std::time::Duration) -> std::time::Duration {
    match left.subsec_nanos() {
        0 => std::time::Duration::from_secs(1),
        n => std::time::Duration::from_nanos(n as u64 + 1_000_000),
    }
}
