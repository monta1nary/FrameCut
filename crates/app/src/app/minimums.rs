//! The least room the window and its panels need for what they show,
//! measured in the fonts they are drawn with: a new font or label moves the
//! minimums along without touching a number here.

use eframe::egui::epaint::text::FontsView;
use eframe::egui::{FontId, Vec2, vec2};

use super::view::{self, BUTTONS_W, EDITOR_FIXED_H, EXPORT_W, ROW_H};
use super::{compact, config, limit_labels, limit_tabs, panels, timeline, widgets};
use crate::icons;
use crate::theme::{self, PAD, PAD_MINI, PAD_SIDE, TEXT};
use framecut_core::i18n::{self, Lang};
use framecut_core::tr;

/// Least sizes, in points.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Minimums {
    /// The files panel: «Фрагменты» and a fragment's times.
    pub left_w: f32,
    /// The export panel: the mode switch.
    pub right_w: f32,
    /// The picture, the transport and the timeline, with their margins.
    pub center_w: f32,
    /// The bottom bar once it has dropped all it may: the switch, the size,
    /// «D:\…» and «Экспорт».
    pub bar_w: f32,
    /// The full window with the side panels hidden.
    pub full: Vec2,
    /// The compact window.
    pub compact: Vec2,
}

/// What of the open file changes the minimums.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Content {
    /// Times are written with hours: "1:02:03.456".
    pub hours: bool,
    pub audio_tracks: usize,
    /// The labels are measured in this language: another one is measured anew.
    pub lang: Lang,
}

impl Default for Content {
    /// No file yet: room for a short clip with one sound track.
    fn default() -> Self {
        Self {
            hours: false,
            audio_tracks: 1,
            lang: i18n::current(),
        }
    }
}

impl Minimums {
    /// What a window needs beside the panels shown on its left and right:
    /// the middle, and the gaps and edges of the panels, which take the
    /// place of its margin on their side.
    pub fn beside(&self, left: bool, right: bool) -> f32 {
        let panels = f32::from(u8::from(left) + u8::from(right));
        self.center_w + panels * (theme::PANEL_EDGE + theme::PANEL_GAP - PAD)
    }

    /// Window width from which the export panel fits next to the middle.
    pub fn right_from(&self) -> f32 {
        self.beside(false, true) + self.right_w
    }

    /// Window width from which both side panels fit.
    pub fn both_from(&self) -> f32 {
        self.beside(true, true) + self.left_w + self.right_w
    }

    /// Which side panels fit a window `width` wide, (left, right): the left
    /// one gives way first.
    pub fn panels_fit(&self, width: f32) -> (bool, bool) {
        let right = width >= self.right_from();
        (right && width >= self.both_from(), right)
    }

    /// A side panel's range: what its content needs, up to the usual maximum.
    pub fn span(least: f32, usual: config::Span) -> config::Span {
        config::Span {
            min: least,
            max: usual.max.max(least),
            default: usual.default.max(least),
        }
    }

    pub fn left_span(&self) -> config::Span {
        Self::span(self.left_w, config::PANEL_LEFT_W)
    }

    pub fn right_span(&self) -> config::Span {
        Self::span(self.right_w, config::PANEL_RIGHT_W)
    }

    /// Measures everything in `fonts`.
    pub fn measure(fonts: &mut FontsView<'_>, content: Content) -> Self {
        let mut m = Measure { fonts };
        // Tabular digits make every time as wide as zeros.
        let time = if content.hours {
            "0:00:00.000"
        } else {
            "00:00.000"
        };
        let lang = content.lang;
        let tl = |key: &'static str| i18n::t_in(lang, key);
        let seconds = i18n::scoped(lang, || {
            tr!(
                "unit.s",
                value = i18n::decimal(if content.hours { 9999.9 } else { 999.9 }, 1)
            )
        });
        let big_size = i18n::scoped(lang, || {
            format!("≈ {}", tr!("unit.mb", value = i18n::decimal(999.9, 1)))
        });
        let selected = i18n::scoped(lang, || tr!("view.selected", time = seconds));

        // Left: the titles, a fragment's card (12 inside on each side), the links.
        let left_inner = [
            m.plain(tl("panels.files"), theme::semibold(theme::SIZE_BODY))
                + 16.0
                + m.plain(tl("folders.folder"), theme::font(theme::SIZE_CAPTION)),
            m.plain(tl("panels.fragments"), theme::semibold(theme::SIZE_BODY))
                + 8.0
                + m.plain("1", theme::font(theme::SIZE_BODY)),
            24.0 + m.plain("1", theme::semibold(theme::SIZE_BODY))
                + 10.0
                + m.tabular(&format!("{time} – {time}"), theme::font(theme::SIZE_BODY)),
            24.0 + m.tabular(
                &format!("{seconds} · {big_size}"),
                theme::font(theme::SIZE_CAPTION),
            ),
            24.0 + 14.0 + 8.0 + m.plain(tl("panels.include"), theme::font(theme::SIZE_BODY)),
            m.plain(
                tl("panels.add_from_selection"),
                theme::font(theme::SIZE_BODY),
            ),
            m.plain(tl("common.show_in_explorer"), theme::font(theme::SIZE_BODY)),
        ];
        let left_w = (max(&left_inner) + 2.0 * PAD_SIDE).ceil();

        // Right: the widest row and the panel's margins, the scroll bar in the
        // right one.
        // The mode switch of each format: MP4, WebM and GIF name their modes apart.
        let mode_tabs = i18n::scoped(lang, || {
            [
                &view::MODES[..],
                &view::WEBM_MODES[..],
                &view::GIF_MODES[..],
            ]
            .iter()
            .map(|modes| widgets::tabs_width_in(m.fonts, &view::mode_tab_list(modes)))
            .fold(0.0, f32::max)
        });
        let labels = i18n::scoped(lang, limit_labels);
        let limit_tabs = i18n::scoped(lang, || {
            widgets::tabs_width_in(m.fonts, &limit_tabs(&labels))
        });
        let format_tabs = i18n::scoped(lang, || {
            widgets::tabs_width_in(m.fonts, &view::format_tab_list())
        });
        // GIF widths: «Оригинал» beside three numbers.
        let gif_widths = i18n::scoped(lang, || {
            let cells =
                ["320", "480", "640", tl("gif.original")].map(|label| widgets::Tab::new(label, ""));
            widgets::tabs_width_in(m.fonts, &cells)
        });
        let right_rows = [
            mode_tabs,
            limit_tabs,
            format_tabs,
            gif_widths,
            14.0 + 8.0 + m.plain(tl("set.auto_copy"), theme::font(theme::SIZE_BODY)),
            // Over the two columns of the video's fields: in the right one the
            // name of the frame rate and «Как у исходника».
            2.0 * (m
                .plain(tl("precise.fps"), theme::font(theme::SIZE_CAPTION))
                .ceil()
                + 12.0
                + m.plain(tl("precise.reset"), theme::font(theme::SIZE_CAPTION))
                    .ceil())
                + panels::GAP,
            // A track: its name, a slider of at least 60 and the value.
            80.0 + 8.0 + 60.0 + 36.0,
        ];
        let right_w = (max(&right_rows) + 2.0 * PAD_SIDE).ceil();

        // Middle: the time, the buttons, the two toggles, the speed folded to
        // its field and «Выбрано …», their gaps at the least; «/ total» goes
        // when it does not fit.
        let transport = m.tabular(time, theme::light(theme::SIZE_TIMECODE))
            + view::TIGHT_GAP
            + BUTTONS_W
            + view::TOGGLE_GAP
            + view::TOGGLES_W
            + view::TOGGLE_GAP
            + view::SPEED_FOLDED_W
            + view::TIGHT_GAP
            + m.tabular(&selected, theme::font(theme::SIZE_BODY));
        let center_w = (transport + 2.0 * PAD).max(theme::CENTER_MIN_W).ceil();

        // The bottom bar: the size with its dot, «D:\…» with its arrow (or
        // «Папка…», «6 папок», which do not get shorter).
        let big_gb = i18n::scoped(lang, || {
            format!("≈ {}", tr!("unit.gb", value = i18n::decimal(99.9, 1)))
        });
        let size_w = view::DOT_W
            + [
                big_size.as_str(),
                big_gb.as_str(),
                tl("size.wont_fit"),
                tl("size.empty"),
                tl("size.past_end"),
            ]
            .iter()
            .map(|t| m.tabular(t, theme::semibold(view::BAR_SIZE)))
            .fold(0.0, f32::max);
        let many = i18n::scoped(lang, || super::folders(6));
        let folder_w = ["D:\\…", tl("folders.folder"), many.as_str()]
            .iter()
            .map(|t| m.plain(t, theme::font(theme::SIZE_BODY)))
            .fold(0.0, f32::max)
            + 20.0;
        let bar_w = (2.0 * PAD
            + mode_tabs
            + super::view::MODES_TO_SIZE
            + size_w
            + 16.0
            + folder_w
            + 12.0
            + EXPORT_W)
            .ceil();
        // The row over the picture: «Открыть…», the file, «i», the gear, the panels.
        let top_w = 2.0 * PAD
            + m.plain(tl("view.open"), theme::font(theme::SIZE_BODY))
            + 16.0
            + m.plain(
                if content.hours {
                    "3840×2160 · 59.94 fps · 0:00:00"
                } else {
                    "3840×2160 · 59.94 fps · 00:00"
                },
                theme::font(theme::SIZE_BODY),
            )
            + view::TOP_ICON_GAP
            + view::TOP_ICONS_W;

        // Heights: the row, the picture, the editor at its least, the bar.
        let look = |compact, fragments| timeline::Look {
            compact,
            keyframes: true,
            fragments,
            height: None,
            hold_thumbs: false,
            wave: Default::default(),
            volume_unit: Default::default(),
            smooth: false,
        };
        let (timeline_low, _) = timeline::heights(look(false, false), content.audio_tracks);
        let (editor_low, _) = view::editor_range(EDITOR_FIXED_H + timeline_low, f32::INFINITY);
        let full = vec2(
            center_w.max(bar_w).max(top_w).ceil(),
            (ROW_H + theme::PREVIEW_MIN_H + editor_low + config::BOTTOM_H.min).ceil(),
        );

        // The compact window: its bottom row whole, its top row whole.
        let mini_tabs = i18n::scoped(lang, || {
            widgets::tabs_width_in(m.fonts, &view::mode_tab_list(&compact::MODES))
        });
        let (small_size, limit) = i18n::scoped(lang, || {
            (
                format!("≈ {}", tr!("unit.mb", value = i18n::decimal(99.9, 1))),
                tr!("unit.mb", value = 100),
            )
        });
        let mini_size = 16.0
            + m.tabular(&small_size, theme::semibold(theme::SIZE_BODY))
            + m.plain(tl("size.fits_in"), theme::font(theme::SIZE_BODY))
            + m.plain(&limit, theme::font(theme::SIZE_BODY));
        let mini_bar = 2.0 * PAD_MINI
            + mini_tabs
            + 20.0
            + mini_size
            + 16.0
            + m.plain(tl("common.cancel"), theme::font(theme::SIZE_BODY))
            + 20.0
            + compact::SAVE_W;
        let mini_header = 2.0 * PAD_MINI
            + icons::STEP_HIT
            + compact::COMPACT_GAP
            + 2.0 * compact::COMPACT_PLAY_R
            + compact::COMPACT_GAP
            + icons::STEP_HIT
            + compact::COMPACT_GAP
            + 6.0
            + m.tabular(time, theme::light(theme::SIZE_TIMECODE))
            + 8.0
            + m.tabular(&format!("/ {time}"), theme::font(theme::SIZE_CAPTION))
            + 16.0
            + m.tabular(&selected, theme::font(theme::SIZE_BODY))
            + 16.0
            + m.plain(tl("compact.full"), theme::font(theme::SIZE_BODY));
        let (_, mini_timeline) = timeline::heights(look(true, false), content.audio_tracks);
        let compact = vec2(
            mini_bar.max(mini_header).ceil(),
            // 6: egui's spacing between the timeline and the hint row.
            (compact::HEADER_H
                + theme::PREVIEW_MIN_H_MINI
                + 10.0
                + mini_timeline
                + 6.0
                + view::HINT_H
                + theme::BOTTOM_H_MINI)
                .ceil(),
        );

        Self {
            left_w,
            right_w,
            center_w,
            bar_w,
            full,
            compact,
        }
    }
}

fn max(widths: &[f32]) -> f32 {
    widths.iter().copied().fold(0.0, f32::max)
}

/// Text widths in the program's fonts.
struct Measure<'a, 'b> {
    fonts: &'a mut FontsView<'b>,
}

impl Measure<'_, '_> {
    fn plain(&mut self, text: &str, font: FontId) -> f32 {
        self.fonts
            .layout_no_wrap(text.to_string(), font, TEXT)
            .size()
            .x
    }

    /// As [`widgets::tabular_text`] draws it: digits all as wide as "0".
    fn tabular(&mut self, text: &str, font: FontId) -> f32 {
        let job = theme::tabular_in(self.fonts, text, font, TEXT);
        self.fonts.layout_job(job).size().x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(content: Content) -> Minimums {
        let mut fonts = theme::test_fonts();
        let mut view = fonts.with_pixels_per_point(1.0);
        Minimums::measure(&mut view, content)
    }

    #[test]
    fn minimums_follow_the_content() {
        let short = measure(Content::default());
        println!("{short:?}");
        println!(
            "with both panels from {} px, the export panel alone from {} px",
            short.both_from(),
            short.right_from()
        );
        // The mode switch with 16 on each side of every label fits the export panel.
        assert!(short.right_w >= 3.0 * 32.0 + 2.0 * 4.0 + 2.0 * 4.0 + 2.0 * PAD_SIDE);
        assert!(short.center_w >= theme::CENTER_MIN_W);
        assert!(short.full.x >= short.center_w && short.full.x >= short.bar_w);
        assert!(
            short.full.y
                >= ROW_H + theme::PREVIEW_MIN_H + config::BOTTOM_H.min + config::TIMELINE_H_MIN
        );
        // Hours make times wider; more tracks make the timeline taller.
        let long = measure(Content {
            hours: true,
            audio_tracks: 3,
            ..Content::default()
        });
        println!("{long:?}");
        assert!(long.left_w > short.left_w);
        assert!(long.full.y > short.full.y);
        assert!(long.compact.y > short.compact.y);
    }

    #[test]
    fn each_language_is_measured_in_its_own_words() {
        let ru = measure(Content {
            lang: Lang::Ru,
            ..Content::default()
        });
        let en = measure(Content {
            lang: Lang::En,
            ..Content::default()
        });
        // Other labels, other widths; both still at least the fixed parts.
        assert_ne!(ru, en);
        for m in [ru, en] {
            assert!(m.center_w >= theme::CENTER_MIN_W);
            assert!(m.full.x >= m.bar_w);
        }
    }

    #[test]
    fn the_left_panel_goes_before_the_right_one() {
        let m = measure(Content::default());
        assert_eq!(m.panels_fit(m.both_from()), (true, true));
        assert_eq!(m.panels_fit(m.both_from() - 1.0), (false, true));
        assert_eq!(m.panels_fit(m.right_from()), (false, true));
        assert_eq!(m.panels_fit(m.right_from() - 1.0), (false, false));
    }

    #[test]
    fn a_saved_width_under_the_content_is_raised() {
        let span = Minimums::span(377.0, config::PANEL_RIGHT_W);
        assert_eq!(span.clamp(240.0), 377.0);
        assert_eq!(span.default, 377.0);
        assert_eq!(span.clamp(1000.0), config::PANEL_RIGHT_W.max);
    }
}
