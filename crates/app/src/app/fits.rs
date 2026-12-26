//! Nothing cut off, nothing out of line: the screens drawn without a window
//! in every language, at the usual scales, down to the least window sizes.

use eframe::egui::{Rect, Role, Vec2, pos2, vec2};
use framecut_core::config::{ExportDir, OutputFormat};
use framecut_core::i18n::Lang;

use super::settings::Section;
use super::uitest::Screen;
use super::*;

const SCALES: [u32; 4] = [90, 100, 125, 150];

/// Every language at every scale.
fn everywhere(check: impl Fn(u32, &str)) {
    for lang in Lang::ALL {
        i18n::scoped(lang, || {
            for scale in SCALES {
                check(scale, &format!("{lang:?} {scale} %"));
            }
        });
    }
}

fn screen(panels: bool, scale: u32) -> Screen {
    let config = Config {
        show_panels: panels,
        ui_scale: scale,
        mode: ExportMode::Precise,
        export_dirs: vec![ExportDir {
            path: "D:\\Clips\\A folder with a long name\\2026".into(),
            selected: true,
        }],
        ..Config::default()
    };
    Screen::new(vec2(1920.0, 1000.0), config)
}

/// A window of the screen's pixels at `scale`.
fn window(width: f32, height: f32, scale: u32) -> Vec2 {
    vec2(width, height) * 100.0 / scale as f32
}

/// The screen's pixels across for both side panels to show at `scale`.
fn both_panels(scale: u32) -> f32 {
    (14.0 * scale as f32).max(1920.0)
}

/// Whole: nothing of the text is cut off at a side.
fn whole((_, rect, seen): &(String, Rect, Rect)) -> bool {
    seen.is_positive() && rect.width() - seen.width() < 1.0 && rect.height() - seen.height() < 1.0
}

fn text(s: &Screen, words: &str) -> Rect {
    let mut found = s.texts.iter().filter(|x| x.0 == words);
    let one = found.next().unwrap_or_else(|| panic!("no «{words}»"));
    assert!(whole(one), "{one:?}");
    one.1
}

fn near(a: f32, b: f32, about: &str) {
    assert!((a - b).abs() <= 1.0, "{about}: {a} {b}");
}

/// The export button is as far from both sides of its panel, as wide as the
/// settings over it.
#[test]
fn the_export_panel_has_equal_sides() {
    everywhere(|scale, about| {
        let mut s = screen(true, scale);
        s.open_video();
        s.resize(window(1920.0, 1000.0, scale));
        s.draw();
        let button = s.one(Role::Button, t("export.button")).rect;
        let panel = s.around(button, theme::R_CARD).expect(about);
        near(button.left() - panel.left(), theme::PAD_SIDE, about);
        near(panel.right() - button.right(), theme::PAD_SIDE, about);
        let formats: Vec<Rect> = (s.tabs().into_iter())
            .filter(|(name, _)| view::FORMATS.iter().any(|f| *name == t(f.1)))
            .map(|(_, r)| r)
            .collect();
        assert_eq!(formats.len(), 3, "{about}");
        let across = formats[0].union(formats[1]).union(formats[2]);
        near(across.center().x, button.center().x, about);
        assert!(
            button.width() - across.width() < 10.0,
            "{about}: {across} {button}"
        );
    });
}

/// The blocks of the export panel, whichever are shown: one line between two
/// of them, as far from both, none at the ends; everything in them is whole,
/// inside the panel and over nothing else.
#[test]
fn the_blocks_are_a_line_apart() {
    everywhere(|scale, about| {
        for (width, tracks) in [(0.0, 2), (520.0, 2), (0.0, 0)] {
            let mut s = screen(true, scale);
            s.app.config.panel_right_w = width;
            s.app.sizes.right_w = width;
            s.open_video();
            let doc = s.app.doc.as_mut().unwrap();
            Arc::make_mut(&mut doc.media.info).audio.truncate(tracks);
            doc.tracks.truncate(tracks);
            s.resize(vec2(window(1920.0, 0.0, scale).x, 2000.0));
            for format in [OutputFormat::Mp4, OutputFormat::WebM, OutputFormat::Gif] {
                for &(mode, ..) in view::modes_for(format) {
                    s.app.config.output_format = format;
                    s.app.config.mode = mode;
                    s.draw();
                    let about = format!("{about} {width} {tracks} tracks {format:?} {mode:?}");
                    let gif = format == OutputFormat::Gif;
                    let fields = match mode {
                        ExportMode::Fast => false,
                        ExportMode::Precise => !gif,
                        ExportMode::FitSize => true,
                    };
                    let sound = tracks > 0 && !gif;
                    let lines = 2 + usize::from(fields) + usize::from(sound);
                    let spare = (mode == ExportMode::FitSize).then_some(2);
                    blocks(&s, lines, spare, &about);
                }
            }
        }
    });
}

/// `spare`: the line under the notes about the limit, which keep room for what
/// another cut may need, so that nothing moves with the handles.
fn blocks(s: &Screen, lines: usize, spare: Option<usize>, about: &str) {
    let button = s.one(Role::Button, t("export.button")).rect;
    let panel = s.around(button, theme::R_CARD).expect(about);
    // The lines as wide as the button; the one over the summary is wider.
    let mut at: Vec<f32> = (s.lines.iter())
        .filter(|(p, color)| {
            *color == theme::LINE
                && (p[0].x - button.left()).abs() < 1.0
                && (p[1].x - button.right()).abs() < 1.0
        })
        .map(|(p, _)| p[0].y)
        .collect();
    at.sort_by(f32::total_cmp);
    assert_eq!(at.len(), lines, "{about}: {at:?}");
    let words: Vec<_> = (s.texts.iter())
        .filter(|x| panel.contains(x.1.center()) && x.2.is_positive())
        .collect();
    for (k, x) in words.iter().enumerate() {
        assert!(whole(x), "{about}: {x:?}");
        assert!(
            x.1.left() >= button.left() - 1.0 && x.1.right() <= button.right() + 1.0,
            "{about}: {x:?} {button}"
        );
        for y in &words[k + 1..] {
            assert!(!x.1.shrink(0.5).intersects(y.1), "{about}: {x:?} {y:?}");
        }
    }
    let solid = [
        "ComboBox",
        "TextInput",
        "SpinButton",
        "CheckBox",
        "Link",
        "Radio",
    ];
    let solid: Vec<_> = (s.places().into_iter())
        .filter(|(name, r)| panel.contains(r.center()) && solid.iter().any(|w| name.starts_with(w)))
        .collect();
    for (k, x) in solid.iter().enumerate() {
        for y in &solid[k + 1..] {
            assert!(!x.1.shrink(0.5).intersects(y.1), "{about}: {x:?} {y:?}");
        }
    }
    // What is nearest over and under each line: words, or a control's surface.
    let shapes = (s.rects.iter().map(|r| r.0)).filter(|r| r.height() < 60.0 && r.height() > 1.0);
    let all: Vec<Rect> = (words.iter().map(|x| x.1))
        .chain(shapes.filter(|r| panel.contains(r.center())))
        .collect();
    for (k, y) in at.into_iter().enumerate() {
        assert!(
            all.iter().all(|r| r.bottom() < y || r.top() > y),
            "{about}: something on the line at {y}"
        );
        let over = (all.iter().filter(|r| r.bottom() < y)).map(|r| y - r.bottom());
        let under = (all.iter().filter(|r| r.top() > y)).map(|r| r.top() - y);
        let (over, under) = (over.fold(1e9, f32::min), under.fold(1e9, f32::min));
        let most = if Some(k) == spare {
            16.0 + 2.0 * 16.0
        } else {
            17.0
        };
        assert!(
            (12.0..=most).contains(&over) && (12.0..=17.0).contains(&under),
            "{about}: {over} {under}"
        );
    }
}

/// The field, the slider and the buttons share a middle line; the field is as
/// high as the row's place for it. Above 4× nothing is written under it: the
/// sign is in the field, clear of the number.
#[test]
fn the_speed_is_level_with_the_buttons() {
    everywhere(|scale, about| {
        let mut s = screen(true, scale);
        s.open_video();
        s.resize(window(1920.0, 1000.0, scale));
        for speed in [0.25, 1.0, 5.25, 8.0, 10.0] {
            s.app.set_speed(speed);
            s.draw();
            let about = format!("{about} {speed}");
            let label = framecut_core::speed::label(speed);
            let slider = s.one(Role::Slider, &label).rect;
            let play = s.one(Role::Button, t("widget.play")).rect;
            let number = s
                .texts
                .iter()
                .find(|x| x.0 == label && (x.1.center().y - play.center().y).abs() < 12.0)
                .expect(&about);
            assert!(whole(number), "{about}: {number:?}");
            let field = s.around(number.1, theme::R).expect(&about);
            near(field.height(), theme::CONTROL_H, &about);
            near(field.center().y, play.center().y, &about);
            near(slider.center().y, play.center().y, &about);
            assert!(!s.texts.iter().any(|x| x.0 == t("speed.sound_off")));
            // The sign: 6 in, 13 across.
            assert!(
                number.1.left() >= field.left() + 19.0,
                "{about}: {number:?}"
            );
        }
    });
}

/// The long list goes down to the fragments, and they to the line over the
/// link: no empty room is left between them.
#[test]
fn the_file_list_takes_all_the_room_over_the_fragments() {
    everywhere(|scale, about| {
        let mut s = screen(true, scale);
        s.open_video();
        for height in [760.0, 1000.0] {
            s.resize(window(both_panels(scale), height, scale));
            s.app.browser.fill(300);
            s.draw();
            let about = format!("{about} {height}");
            let add = text(&s, t("panels.add_from_selection"));
            let link = text(&s, t("common.show_in_explorer"));
            // The line with 8 on each side, and the links' own heights.
            let gap = link.top() - add.bottom();
            assert!((10.0..40.0).contains(&gap), "{about}: {gap}");
            let panel = s.app.browser_rect.expect(&about);
            assert!(
                link.bottom() <= panel.bottom() - theme::PAD_SIDE + 1.0,
                "{about}"
            );
        }
        // No file: the list goes down to the line.
        let mut s = screen(true, scale);
        s.resize(window(both_panels(scale), 1000.0, scale));
        s.draw();
        let panel = s.app.browser_rect.expect(about);
        let link = text(&s, t("common.show_in_explorer"));
        assert!(panel.contains_rect(link), "{about}");
    });
}

/// «Открыть…» starts where the files panel's text does, the last icon ends
/// where the export panel's content does; the icons are alike, evenly apart.
#[test]
fn the_top_row_is_in_line_with_the_panels() {
    everywhere(|scale, about| {
        for panels in [true, false] {
            let mut s = screen(panels, scale);
            s.open_video();
            s.resize(window(both_panels(scale), 1000.0, scale));
            s.draw();
            let right = s.context().content_rect().right();
            let open = text(&s, t("view.open"));
            let icons: Vec<Rect> = s
                .buttons()
                .into_iter()
                .map(|(_, r)| r)
                .filter(|r| r.bottom() < view::ROW_H && r.left() > right / 2.0)
                .collect();
            assert_eq!(icons.len(), 3, "{about}: {icons:?}");
            let mut icons = icons;
            icons.sort_by(|a, b| a.left().total_cmp(&b.left()));
            for r in &icons {
                near(r.width(), widgets::TOOLBAR_BUTTON, about);
                near(r.height(), widgets::TOOLBAR_BUTTON, about);
            }
            near(icons[1].left() - icons[0].right(), 8.0, about);
            near(icons[2].left() - icons[1].right(), 8.0, about);
            let edge = icons[2].right() - 8.0;
            if panels {
                near(open.left(), text(&s, t("browser.title")).left(), about);
                let export = s.one(Role::Button, t("export.button")).rect;
                near(edge, export.right(), about);
            } else {
                near(open.left(), theme::PAD, about);
                near(edge, right - theme::PAD, about);
            }
        }
    });
}

#[test]
fn the_compact_window_shows_the_track_names_whole() {
    everywhere(|scale, about| {
        let mut s = screen(false, scale);
        s.open_video();
        s.app.mode = Mode::Compact;
        s.draw();
        let least = s.app.minimums().compact;
        for size in [least, vec2(1000.0, 640.0)] {
            s.resize(size);
            s.draw();
            let video = text(&s, t("timeline.video"));
            for n in [1, 2] {
                let name = text(&s, &tr!("probe.track", n = n));
                near(name.left(), video.left(), about);
            }
        }
    });
}

/// In the least window the bottom bar has its switch, the whole size, the
/// folder and «Экспорт», for every format and mode; so has the compact one.
#[test]
fn the_bottom_bar_is_whole_in_the_least_window() {
    everywhere(|scale, about| {
        let mut s = screen(false, scale);
        s.open_video();
        let least = s.app.minimums();
        s.resize(least.full);
        for format in [OutputFormat::Mp4, OutputFormat::WebM, OutputFormat::Gif] {
            for &(mode, ..) in view::modes_for(format) {
                for ticked in [true, false] {
                    s.app.config.output_format = format;
                    s.app.config.mode = mode;
                    s.app.config.export_dirs[0].selected = ticked;
                    s.draw();
                    let about = format!("{about} {format:?} {mode:?} {ticked}");
                    in_one_row(&s, t("export.button"), &about);
                }
            }
        }
        s.app.config.output_format = OutputFormat::Mp4;
        s.app.mode = Mode::Compact;
        s.resize(least.compact);
        for &(mode, ..) in &compact::MODES {
            s.app.config.mode = mode;
            s.draw();
            in_one_row(&s, t("compact.save"), &format!("{about} compact {mode:?}"));
        }
    });
}

/// Everything on the line of `button`: whole, inside the window, one after
/// the other; the expected size among it.
fn in_one_row(s: &Screen, button: &str, about: &str) {
    let button = s.one(Role::Button, button).rect;
    let window = s.context().content_rect();
    let mut row: Vec<_> = s
        .texts
        .iter()
        .filter(|x| (x.1.center().y - button.center().y).abs() < 8.0 && x.1.is_positive())
        .collect();
    row.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    assert!(row.iter().any(|x| x.0.contains('≈')), "{about}: {row:?}");
    for x in &row {
        assert!(whole(x) && window.contains_rect(x.1), "{about}: {x:?}");
    }
    for pair in row.windows(2) {
        assert!(pair[1].1.left() >= pair[0].1.right(), "{about}: {pair:?}");
    }
}

/// The settings from the least window up: every choice of a switch in full,
/// no control over a text.
#[test]
fn the_settings_are_whole_in_a_narrow_window() {
    everywhere(|scale, about| {
        let mut s = screen(false, scale);
        s.draw();
        let least = s.app.minimums().full;
        for width in [least.x, 900.0] {
            s.resize(vec2(width, 700.0));
            // What is behind the settings is not looked at.
            s.app.settings_open = false;
            s.draw();
            let behind: Vec<Rect> = (s.words().into_iter().map(|x| x.1))
                .chain(s.places().into_iter().map(|x| x.1))
                .collect();
            s.app.settings_open = true;
            for section in Section::ALL {
                s.app.config.settings_section = section.id().into();
                s.draw();
                // A page at a time, down to the end.
                let mut shown = Rect::NOTHING;
                for page in 0..12 {
                    let about = format!("{about} {width} {} page {page}", section.id());
                    let view = settings_view(&s, section);
                    settings_fit(&s, view, &behind, &about);
                    shown = shown.union(view);
                    let before = s.words();
                    s.scroll_by(view.center(), view.height() * 0.6);
                    if s.words() == before {
                        break;
                    }
                }
                s.scroll_by(shown.center(), -20_000.0);
            }
        }
    });
}

/// Where the rows of a section are seen: under its title, in the window.
fn settings_view(s: &Screen, section: Section) -> Rect {
    let nav = s.one(Role::Tab, Section::General.title()).rect;
    let frame = s.around(nav, 12).expect("the settings");
    let title = |x: &&(String, Rect, Rect)| x.0 == section.title() && x.1.left() > nav.right();
    let title = s.texts.iter().find(title).expect("a title").1;
    Rect::from_min_max(
        pos2(nav.right() + 13.0, title.bottom() + 14.0),
        frame.max - vec2(12.0, 13.0),
    )
}

fn settings_fit(s: &Screen, view: Rect, behind: &[Rect], about: &str) {
    // What is half scrolled away is looked at on the next page.
    let here = |r: &Rect| view.contains_rect(*r) && !behind.contains(r);
    let texts: Vec<_> = s
        .texts
        .iter()
        .filter(|x| here(&x.1) && x.2.is_positive())
        .collect();
    for tab in s.tabs().iter().filter(|x| here(&x.1)) {
        assert!(
            texts
                .iter()
                .any(|x| x.0 == tab.0 && tab.1.expand(1.0).contains_rect(x.1)),
            "{about}: {tab:?} is cut: {:?}",
            texts
                .iter()
                .filter(|x| tab.1.expand(1.0).intersects(x.1))
                .collect::<Vec<_>>()
        );
    }
    for (name, place) in s.places() {
        if !here(&place) || name.starts_with("Link") {
            continue;
        }
        for x in &texts {
            let over = place.shrink(1.0).intersect(x.1.shrink(1.0));
            assert!(
                !over.is_positive() || place.expand(2.0).contains_rect(x.1),
                "{about}: {name} {place} over {x:?}"
            );
        }
    }
}

/// The question about a failed export stays inside its card, the link to the
/// log on the line of «Подробности».
#[test]
fn a_failure_stays_in_its_card() {
    everywhere(|scale, about| {
        let mut s = screen(false, scale);
        s.open_video();
        s.app.mode = Mode::Compact;
        s.resize(s.app.minimums().compact);
        for leftover in [None, Some(PathBuf::from("D:\\Clips\\clip.part.mp4"))] {
            s.app.export = ExportState::Failed(Failure {
                message: "No room on the disk.".into(),
                log: Some("no such folder/ffmpeg.log".into()),
                cancelled: false,
                leftover: leftover.clone(),
                oversized: None,
            });
            s.draw();
            let link = s.one(Role::Link, t("export.open_log")).rect;
            let close = s.one(Role::Button, t("common.close")).rect;
            let details = s.one(Role::Link, t("export.details")).rect;
            near(link.center().y, details.center().y, about);
            let card = s.around(link.union(close), 12).expect(about);
            let inside = card.shrink(23.0);
            let mut row = vec![close, s.one(Role::Button, t("report.copy")).rect];
            if leftover.is_some() {
                row.push(s.one(Role::Button, t("common.show_in_folder")).rect);
            }
            for r in row.iter().chain([&link, &details]) {
                assert!(inside.contains_rect(*r), "{about}: {r} {card}");
            }
        }
    });
}

/// The question about a name that is taken, in the least compact window:
/// all of it in its card, the buttons in a row, long names too.
#[test]
fn a_taken_name_stays_in_its_card() {
    everywhere(|scale, about| {
        let mut s = screen(false, scale);
        s.open_video();
        s.app.mode = Mode::Compact;
        s.resize(s.app.minimums().compact);
        let source = s.app.doc.as_ref().unwrap().media.info.path.clone();
        let long = "A recording with quite a long name of its own ".repeat(3);
        for (base, own) in [("clip_cut", false), (long.trim(), true)] {
            let dirs = [r"D:\Clips", r"E:\A folder with a long name\2026"];
            s.app.taken_ask = Some(dialog::TakenAsk {
                base: base.into(),
                files: (dirs.iter())
                    .map(|d| Path::new(d).join(format!("{base}.mp4")))
                    .collect(),
                numbered: vec![format!("{base}_2.mp4"), format!("{base}_3.mp4")],
                own,
                source: source.clone(),
            });
            s.draw();
            let row = ["common.cancel", "name_ask.replace", "taken.add_number"]
                .map(|key| s.all(Role::Button, t(key)).last().expect(key).rect);
            let title = text(&s, t("taken.title"));
            let card = s.around(title.union(row[2]), 12).expect(about);
            let window = s.context().content_rect();
            assert!(window.contains_rect(card), "{about}: {card} {window}");
            for pair in row.windows(2) {
                near(pair[0].center().y, pair[1].center().y, about);
                assert!(pair[1].left() - pair[0].right() > 7.0, "{about}: {row:?}");
            }
            for r in &row {
                assert!(card.shrink(23.0).contains_rect(*r), "{about}: {r} {card}");
            }
            let mut last = s.texts.iter().filter(|x| x.0.contains("_3.mp4"));
            assert!(
                last.next_back().is_some_and(whole),
                "{about}: the number is seen"
            );
        }
    });
}

/// Buttons with a label, fields, lists and switches are all as high.
#[test]
fn controls_have_one_height() {
    let check = |s: &Screen, about: &str| {
        let mut seen = 0;
        for (name, r) in s.places() {
            let labelled = s
                .texts
                .iter()
                .any(|x| name == format!("Button {}", x.0) && r.contains_rect(x.1));
            if labelled || name.starts_with("ComboBox") || name.starts_with("TextInput") {
                near(r.height(), theme::CONTROL_H, &format!("{about}: {name}"));
                seen += 1;
            }
        }
        assert!(seen > 0, "{about}");
    };
    everywhere(|scale, about| {
        let mut s = screen(true, scale);
        s.resize(window(1920.0, 1080.0, scale));
        s.draw();
        check(&s, &format!("{about} empty"));
        s.open_video();
        check(&s, &format!("{about} panels"));
        s.app.config.show_panels = false;
        s.draw();
        check(&s, &format!("{about} bar"));
        s.app.settings_open = true;
        for section in Section::ALL {
            s.app.config.settings_section = section.id().into();
            s.draw();
            if section != Section::Keys && section != Section::Playback {
                check(&s, &format!("{about} {}", section.id()));
            }
        }
    });
}

/// Without ffmpeg the middle of the window says so, with the link to get it,
/// though no file is open (what is faded out is not drawn at all).
#[test]
fn the_missing_ffmpeg_is_seen() {
    for lang in Lang::ALL {
        i18n::scoped(lang, || {
            let mut s = screen(false, 100);
            s.app.tools = Err(vec!["ffmpeg", "ffprobe"]);
            s.draw();
            for words in [t("tools.how"), "ffmpeg.org/download.html"] {
                let text = s.texts.iter().find(|x| x.0 == words);
                assert!(whole(text.expect(words)), "{lang:?}: {words}");
            }
        });
    }
}

/// Tab goes from one thing to the next, and whatever has the keyboard is
/// seen to have it: a light line around it, or around its switch.
#[test]
fn what_has_the_keyboard_is_seen() {
    let walk = |s: &mut Screen, view: Option<Rect>, about: &str| {
        let mut seen = 0;
        if let Some(id) = s.context().memory(|m| m.focused()) {
            s.context().memory_mut(|m| m.surrender_focus(id));
        }
        for _ in 0..90 {
            let Some(rect) = s.tab() else { continue };
            s.pass(Vec::new());
            // A colour's circle gets a circle around it.
            let round = s.circles.iter().any(|(at, _, _, line, _)| {
                [theme::FOCUS, egui::Color32::WHITE].contains(&line.color)
                    && (*at - rect.center()).length() < 1.0
            });
            let lit = round
                || s.outlines.iter().any(|(r, line, shown)| {
                    line.color == theme::FOCUS
                        && shown.is_positive()
                        && r.expand(3.0).intersects(rect)
                        && r.expand(3.0).contains(rect.center())
                });
            let view = view.unwrap_or(s.context().content_rect());
            let visible = view.contains_rect(rect);
            let name = s
                .places()
                .into_iter()
                .find(|(_, r)| (r.center() - rect.center()).length() < 1.0);
            // The files, the tracks' names and the lanes are no buttons.
            if let Some((name, _)) = name.filter(|_| visible) {
                assert!(lit, "{about}: {name} {rect}");
                seen += 1;
            }
        }
        assert!(seen > 3, "{about}: {seen}");
    };
    let mut s = screen(true, 100);
    // Whether this computer has ffmpeg or not: both ways.
    s.app.tools = Err(vec!["ffmpeg", "ffprobe"]);
    walk(&mut s, None, "no ffmpeg");
    s.app.tools = Ok(FfTools {
        ffmpeg: "no-such-ffmpeg".into(),
        ffprobe: "no-such-ffprobe".into(),
    });
    walk(&mut s, None, "empty");
    s.open_video();
    s.resize(vec2(1920.0, 1400.0));
    walk(&mut s, None, "panels");
    s.app.config.show_panels = false;
    walk(&mut s, None, "bar");
    s.app.mode = Mode::Compact;
    walk(&mut s, None, "compact");
    s.app.mode = Mode::Full;
    s.app.settings_open = true;
    for section in Section::ALL {
        s.app.config.settings_section = section.id().into();
        s.draw();
        let view = settings_view(&s, section);
        walk(&mut s, Some(view), section.id());
    }
}
