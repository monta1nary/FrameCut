//! The look of the program: colors, corner radii, spacing and fonts, and the
//! egui style made from them. Everything that draws takes its values from here.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, Shadow, Stroke,
    Style, TextStyle, Theme, Visuals,
    epaint::text::{
        ByteIndex, FontData, FontDefinitions, FontsView, LayoutJob, LayoutSection, TextFormat,
    },
    pos2,
    style::WidgetVisuals,
};
use framecut_core::config::{DEFAULT_ACCENT, Rgb};

use crate::anim::mix;

// --- Colors. The greys are one ramp of tokens, darkest first; every other
// grey of the program is one of them under the name of what it is for.

/// Behind the picture while there is none.
pub const PREVIEW_BG: Color32 = Color32::from_rgb(0x0c, 0x0c, 0x0c);
/// The window.
pub const BG: Color32 = Color32::from_rgb(0x15, 0x15, 0x15);
/// Side panels, the bottom bar, cards.
pub const SIDE: Color32 = Color32::from_rgb(0x1a, 0x1a, 0x1a);
/// Under the tracks; fields and wells.
pub const TRACK: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
/// 1 px separators.
pub const LINE: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
/// Under the mouse: buttons, rows and tabs, one step lighter than [`TRACK`].
pub const HOVER: Color32 = LINE;
/// Chosen: a row, a segment, a pressed button.
pub const SELECTED: Color32 = Color32::from_rgb(0x32, 0x32, 0x32);
/// Edges of controls and lighter marks.
pub const EDGE: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
/// Keyboard focus and what is being dragged.
pub const FOCUS: Color32 = Color32::from_rgb(0x6a, 0x6a, 0x6a);
/// Only for secondary metadata, never for an action (about 4:1 on [`SIDE`]).
pub const DIM: Color32 = Color32::from_rgb(0x7a, 0x7a, 0x7a);
/// Secondary text: captions, notes, field names (5:1 on [`SIDE`]).
pub const MUTED: Color32 = Color32::from_rgb(0x8b, 0x8b, 0x8b);
pub const TEXT: Color32 = Color32::from_rgb(0xe9, 0xe9, 0xe9);

/// The system frame around the window, in the theme's colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TitleBar {
    /// Dark mode for the frame (the buttons and what the colours below miss).
    pub dark: bool,
    /// The title bar: the window's background, so it runs on into the window.
    pub caption: Color32,
    /// The title.
    pub text: Color32,
    /// The thin line around the window.
    pub border: Color32,
}

/// The frame of the current theme. There is one theme, dark; a light one
/// would answer here with its own colours.
pub const fn title_bar() -> TitleBar {
    TitleBar {
        dark: true,
        caption: BG,
        text: TEXT,
        border: LINE,
    }
}

/// Names in a list that are not chosen.
pub const TEXT_SOFT: Color32 = TEXT;
/// The selected row of a list.
pub const ROW_SEL: Color32 = SELECTED;
// Text that cannot be used now is [`MUTED`] at 0.45: a disabled `Ui` paints
// at egui's `disabled_alpha` (0.45, set below), so inside one draw [`MUTED`].

/// The accent when none was chosen; [`acc`] is the one in use.
pub const ACC_DEFAULT: Color32 = rgb(DEFAULT_ACCENT);
/// Text and marks on the accent, and on the white that stands for it
/// ([`Main`]): every accent is light enough for them ([`readable`]).
pub const ON_ACC: Color32 = BG;
/// Something to look at: a file that will be replaced, a value that cannot be
/// taken, a warning. A status, so it does not follow the accent.
pub const WARN: Color32 = Color32::from_rgb(0xe9, 0xb4, 0x4c);
/// Only for "fits in the limit".
pub const OK: Color32 = Color32::from_rgb(0x62, 0xc2, 0x7d);

pub const WAVE_GAME: Color32 = Color32::from_rgb(0xdc, 0xdc, 0xdc);
pub const WAVE_MIC: Color32 = Color32::from_rgb(0x8f, 0x8f, 0x8f);
/// Thin marks on a track where its sound reaches full scale (it will clip).
pub const CLIP: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);

/// The main action's button without the accent ([`Main::WHITE`]): the text
/// colour, white under the mouse.
pub const PRIMARY: Color32 = TEXT;
pub const PRIMARY_HOVER: Color32 = Color32::WHITE;

// Black and white over pictures and tracks.
/// Outside the selection on the tracks: black at 0.58.
pub const SHADE: Color32 = Color32::from_black_alpha(148);
/// Behind dialogs: black at 0.5.
pub const BACKDROP: Color32 = Color32::from_black_alpha(128);
/// Under the duration on a thumbnail: black at 0.7.
pub const BADGE: Color32 = Color32::from_black_alpha(179);
/// Notes over the picture (the frame at an end of the cut, an error, a file
/// dragged over).
pub const OVER_PICTURE: Color32 = Color32::from_black_alpha(170);
/// The seam between thumbnails on the picture row.
pub const SEAM: Color32 = Color32::from_black_alpha(120);
/// A keyframe's line over the thumbnails.
pub const KEY_MARK: Color32 = Color32::from_rgba_premultiplied(46, 46, 46, 46);
/// The soft shadow over the export panel's summary.
pub const LIFT: Color32 = Color32::from_black_alpha(46);

// What each part of the window uses, from the ramp above.
/// Outlines of inputs and secondary buttons.
pub const OUTLINE: Color32 = EDGE;
/// Filled controls: the chosen segment, a pressed button.
pub const CONTROL: Color32 = SELECTED;
/// Filled part of sliders without the accent.
pub const FILL: Color32 = MUTED;
/// Fragments that are not the selected one.
pub const FRAGMENT: Color32 = EDGE;
/// A hovered splitter; the edge of the chosen segment.
pub const EDGE_HOVER: Color32 = EDGE;
/// A hovered segment that is not chosen.
pub const TAB_HOVER: Color32 = HOVER;
/// Dialogs and the cards in them.
pub const CARD: Color32 = SIDE;
/// The edge of a card.
pub const CARD_EDGE: Color32 = LINE;
/// Inputs, drop-down lists and quiet buttons.
pub const FIELD: Color32 = TRACK;
pub const FIELD_HOVER: Color32 = HOVER;
pub const FIELD_EDGE: Color32 = SELECTED;
/// The edge of a field with the keyboard, or of an open list.
pub const FIELD_FOCUS: Color32 = FOCUS;
/// Height of fields and buttons in the export panel.
pub const FIELD_H: f32 = 34.0;
/// Every control one works with is as high as a field: buttons, switches,
/// lists, the speed. Only Play and the icons on squares of 32 are not.
pub const CONTROL_H: f32 = FIELD_H;
/// The key that reaches a field («Ctrl+F»), on its right while it is empty.
pub const KEY_HINT: Color32 = DIM;
/// Under a progress bar.
pub const BAR_BG: Color32 = LINE;
/// Scroll bar handle: idle, hovered, dragged.
pub const SCROLL: Color32 = EDGE;
pub const SCROLL_HOVER: Color32 = FOCUS;
pub const SCROLL_DRAG: Color32 = DIM;
/// The scroll bar is this wide, in a column this wide that content never enters.
pub const SCROLL_W: f32 = 6.0;
pub const SCROLL_COLUMN: f32 = 10.0;
/// The main button while it cannot be pressed: its fill and its text.
pub const BUTTON_OFF: Color32 = LINE;
pub const BUTTON_OFF_TEXT: Color32 = FOCUS;
/// The drop zone with no file open: its surface and dashed edge, and both
/// while a file is dragged over the window.
pub const DROP_BG: Color32 = BG;
pub const DROP_EDGE: Color32 = EDGE;
pub const DROP_BG_ACTIVE: Color32 = SIDE;
pub const DROP_EDGE_ACTIVE: Color32 = FOCUS;
/// The edge of the icon tile in the drop zone.
pub const TILE_EDGE: Color32 = SELECTED;
/// The edge of a keycap in the shortcut list.
pub const KEYCAP_EDGE: Color32 = SELECTED;
/// The track of a switch that is off.
pub const TOGGLE_OFF: Color32 = SELECTED;
/// The settings window's edge.
pub const MODAL_EDGE: Color32 = SELECTED;
/// A setting's description.
pub const DESC: Color32 = DIM;

/// Under the mouse: a grey surface becomes [`HOVER`] (one step up the ramp,
/// the same for every button, row and tab); a lighter grey or a colour gets
/// a little lighter.
pub fn hover(c: Color32) -> Color32 {
    if c.r() == c.g() && c.g() == c.b() && c.r() < HOVER.r() && c.a() == 255 {
        return HOVER;
    }
    let lift = |v: u8| v.saturating_add(((255 - v) as f32 * 0.05).round() as u8 + 2);
    Color32::from_rgb(lift(c.r()), lift(c.g()), lift(c.b()))
}

// --- The accent. [`acc`]: the frame of the cut, its handles outside, its part
// of the strip over the ruler, the plate with its length, the number of the
// selected fragment, the icons of «Цикл» and «Ключевые кадры» when on.
// [`main`]: the main controls, which a setting leaves white. Chosen in the
// settings; kept in egui's memory, so a change is seen with the next frame.

pub const fn rgb(c: Rgb) -> Color32 {
    let [r, g, b] = c.0;
    Color32::from_rgb(r, g, b)
}

/// The accents offered in the settings, by name, in their order there.
pub const ACCENTS: [(&str, Rgb); 24] = [
    ("color.amber", DEFAULT_ACCENT),
    ("color.yellow", Rgb([0xf2, 0xd1, 0x4b])),
    ("color.orange", Rgb([0xf0, 0x94, 0x45])),
    ("color.tangerine", Rgb([0xee, 0x74, 0x40])),
    ("color.coral", Rgb([0xea, 0x77, 0x64])),
    ("color.red", Rgb([0xe5, 0x58, 0x5c])),
    ("color.raspberry", Rgb([0xe2, 0x56, 0x7f])),
    ("color.pink", Rgb([0xea, 0x79, 0xae])),
    ("color.fuchsia", Rgb([0xd8, 0x69, 0xc9])),
    ("color.purple", Rgb([0xb8, 0x73, 0xdc])),
    ("color.violet", Rgb([0x9b, 0x7f, 0xe8])),
    ("color.lavender", Rgb([0xa9, 0xa4, 0xec])),
    ("color.indigo", Rgb([0x76, 0x86, 0xec])),
    ("color.blue", Rgb([0x5a, 0x95, 0xee])),
    ("color.sky", Rgb([0x5c, 0xb3, 0xea])),
    ("color.turquoise", Rgb([0x47, 0xc4, 0xd4])),
    ("color.sea", Rgb([0x40, 0xc2, 0xae])),
    ("color.mint", Rgb([0x6f, 0xd0, 0xa4])),
    ("color.green", Rgb([0x62, 0xc2, 0x7d])),
    ("color.light_green", Rgb([0x9c, 0xcc, 0x5f])),
    ("color.lime", Rgb([0xc5, 0xd6, 0x50])),
    ("color.sand", Rgb([0xd3, 0xb9, 0x8c])),
    ("color.gray", Rgb([0xa0, 0xa6, 0xae])),
    ("color.white", Rgb([0xe9, 0xe9, 0xe9])),
];

/// An accent has at least this contrast with [`BG`]: seen on it, and
/// [`ON_ACC`] is read on the accent.
pub const ACC_CONTRAST: f32 = 4.5;

/// The colours of the main controls: the main buttons, Play, the chosen cell
/// of a switch, what is switched on or ticked, sliders and progress bars.
/// Text and marks on them are in [`ON_ACC`], unless said otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Main {
    /// Buttons, switches, ticked boxes, the done part of a bar, the knob of
    /// a slider.
    pub fill: Color32,
    /// The same under the mouse.
    pub hover: Color32,
    /// Play while it is pressed.
    pub pressed: Color32,
    /// The filled part of a slider.
    pub slider: Color32,
    /// The chosen cell of a switch, its edge, its label and the small
    /// caption under that.
    pub cell: Color32,
    pub cell_edge: Color32,
    pub cell_text: Color32,
    pub cell_caption: Color32,
}

impl Main {
    /// Without the accent, which is on the timeline alone then.
    pub const WHITE: Main = Main {
        fill: PRIMARY,
        hover: PRIMARY_HOVER,
        pressed: FILL,
        slider: FILL,
        cell: CONTROL,
        cell_edge: EDGE_HOVER,
        cell_text: TEXT,
        cell_caption: MUTED,
    };

    /// In `accent`, which is a [`readable`] one: lighter under the mouse,
    /// pressed as much darker as [`ON_ACC`] is still read on it.
    pub fn of(accent: Color32) -> Main {
        let darker = (0..=25).rev().map(|k| mix(accent, BG, k as f32 / 100.0));
        let read = |c: &Color32| contrast(ON_ACC, *c) >= ACC_CONTRAST;
        Main {
            fill: accent,
            hover: mix(accent, Color32::WHITE, 0.2),
            pressed: darker.clone().find(read).unwrap_or(accent),
            slider: accent,
            cell: accent,
            cell_edge: accent,
            cell_text: ON_ACC,
            cell_caption: ON_ACC,
        }
    }

    /// Whether it is the accent, not the white.
    pub fn accented(&self) -> bool {
        *self != Main::WHITE
    }
}

/// What was chosen, and the colours made of it.
#[derive(Clone, Copy)]
struct Accent {
    chosen: (Rgb, bool),
    shown: Color32,
    main: Main,
}

impl Accent {
    fn of(chosen: Rgb, timeline_only: bool) -> Self {
        let shown = readable(rgb(chosen));
        Self {
            chosen: (chosen, timeline_only),
            shown,
            main: if timeline_only {
                Main::WHITE
            } else {
                Main::of(shown)
            },
        }
    }

    fn kept(ctx: &egui::Context) -> Option<Self> {
        ctx.data(|d| d.get_temp(egui::Id::unique("accent")))
    }
}

/// Set at the start of each frame: the accent as chosen, made lighter when
/// it is too dark, and whether it is on the timeline alone.
pub fn set_accent(ctx: &egui::Context, chosen: Rgb, timeline_only: bool) {
    if Accent::kept(ctx).is_none_or(|a| a.chosen != (chosen, timeline_only)) {
        let accent = Accent::of(chosen, timeline_only);
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique("accent"), accent));
    }
}

/// The accent itself: the cut's edges, the selected fragment, and «Цикл» and
/// «Ключевые кадры» when on, whatever the setting says.
pub fn acc(ctx: &egui::Context) -> Color32 {
    Accent::kept(ctx).map_or(ACC_DEFAULT, |a| a.shown)
}

/// The colours of the main controls.
pub fn main(ctx: &egui::Context) -> Main {
    Accent::kept(ctx).map_or(Main::WHITE, |a| a.main)
}

/// `c`, or when it is too dark to be seen on the window, the nearest lighter
/// one of its hue: brighter first, then paler.
pub fn readable(c: Color32) -> Color32 {
    let seen = |c: Color32| contrast(c, BG) >= ACC_CONTRAST;
    if seen(c) {
        return c;
    }
    let [h, s, v] = to_hsv(c);
    let steps = |from: f32, to: f32| (0..=255).map(move |k| from + (to - from) * k as f32 / 255.0);
    let brighter = steps(v, 1.0).map(|v| from_hsv([h, s, v]));
    let paler = steps(s, 0.0).map(|s| from_hsv([h, s, 1.0]));
    brighter
        .chain(paler)
        .find(|c| seen(*c))
        .unwrap_or(Color32::WHITE)
}

/// Hue, saturation and value of `c`, each 0 to 1.
pub fn to_hsv(c: Color32) -> [f32; 3] {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let d = most - least;
    if d <= 0.0 {
        return [0.0, 0.0, most];
    }
    let h = if most == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if most == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, d / most, most]
}

pub fn from_hsv([h, s, v]: [f32; 3]) -> Color32 {
    let channel = |n: f32| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        let v = v * (1.0 - s * k.min(4.0 - k).clamp(0.0, 1.0));
        (v * 255.0).round() as u8
    };
    Color32::from_rgb(channel(5.0), channel(3.0), channel(1.0))
}

/// WCAG contrast of `fg` over `bg` (`fg` blended over `bg` first).
pub fn contrast(fg: Color32, bg: Color32) -> f32 {
    let lin = |v: f32| {
        let v = v / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = |c: [f32; 3]| 0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2]);
    // Premultiplied: what shows is fg + bg * (1 - a).
    let a = fg.a() as f32 / 255.0;
    let shown = [fg.r(), fg.g(), fg.b()].map(f32::from);
    let under = [bg.r(), bg.g(), bg.b()].map(f32::from);
    let mixed = [0, 1, 2].map(|k| shown[k] + under[k] * (1.0 - a));
    let (l1, l2) = (lum(mixed), lum(under));
    (l1.max(l2) + 0.05) / (l1.min(l2) + 0.05)
}

// --- Corner radii: one system.

/// Every button, whatever its kind and state; the lists and fields egui
/// draws beside them.
pub const R_BUTTON: u8 = 6;
/// Tracks, the thumbnail strip, selected rows, the limit switch.
pub const R: u8 = 6;
/// The preview card and the side panels.
pub const R_CARD: u8 = 8;
/// Checkboxes.
pub const R_CHECK: u8 = 3;
/// Inner cell of the limit switch; audio rows of the compact window.
pub const R_INNER: u8 = 4;
/// Dialogs, the settings window and the big tile of the empty window.
pub const R_DIALOG: u8 = 12;
/// The frame around the cut: [`R`] of the tracks inside it and its line.
pub const R_CUT: u8 = 8;

// --- Grid.

/// From the window's edges.
pub const PAD: f32 = 24.0;
/// Inside side panels.
pub const PAD_SIDE: f32 = 20.0;
/// The side panels are rounded blocks: this far from the window's left, right
/// and bottom edges...
pub const PANEL_EDGE: f32 = 8.0;
/// ...and this far from the middle, the same on both sides.
pub const PANEL_GAP: f32 = 8.0;
/// In the compact window.
pub const PAD_MINI: f32 = 16.0;
/// Inside dialogs and the cards that stand over the window.
pub const PAD_DIALOG: f32 = 24.0;
/// Inside cards that are a part of a panel or of the settings, and from the
/// edges of a field, a list and an item of a side list to their text.
pub const PAD_CARD: f32 = 12.0;
/// Between tracks.
pub const TRACK_GAP: f32 = 8.0;
pub const BOTTOM_H_MINI: f32 = 68.0;
/// The middle column (picture, transport, timeline) keeps at least this
/// width with its margins, more if the transport's text needs it.
pub const CENTER_MIN_W: f32 = 560.0;
/// The picture keeps at least this height in the full window...
pub const PREVIEW_MIN_H: f32 = 200.0;
/// ...and this in the compact one.
pub const PREVIEW_MIN_H_MINI: f32 = 140.0;

// --- Room between things, from the least. Layout code takes these, never a
// number (see the test `rooms_come_from_the_grid`).

/// Between a line and the note under it.
pub const GAP_LINE: f32 = 2.0;
/// Between things that belong together.
pub const GAP_TIGHT: f32 = 4.0;
/// Between the rows of a block.
pub const GAP_ROW: f32 = 6.0;
/// The usual one.
pub const GAP: f32 = 8.0;
/// From a mark (a number, an icon, a switch) to its text.
pub const GAP_MARK: f32 = 10.0;
/// Between links and buttons in a row.
pub const GAP_WIDE: f32 = 12.0;
/// Between blocks.
pub const GAP_BLOCK: f32 = 16.0;
/// Over the title of a section.
pub const GAP_SECTION: f32 = 20.0;
/// At the end of what scrolls, over the buttons of a card.
pub const GAP_END: f32 = 24.0;

// --- Fonts: Onest in five sizes and two weights, Light for the time code.

/// The time code (Light) and the big file size.
pub const SIZE_TIMECODE: f32 = 24.0;
/// Titles of windows and dialogs (SemiBold).
pub const SIZE_TITLE: f32 = 20.0;
/// The main button (SemiBold).
pub const SIZE_BUTTON: f32 = 15.0;
/// Body text.
pub const SIZE_BODY: f32 = 13.0;
/// Captions, notes and hints.
pub const SIZE_CAPTION: f32 = 12.0;
/// The «бета» mark (SemiBold, in a frame): the one text below
/// [`MIN_TEXT`], a single short word.
pub const SIZE_BADGE: f32 = 11.0;
/// The least size of any text.
pub const MIN_TEXT: f32 = SIZE_CAPTION;
/// Every size there is, largest first.
pub const SIZES: [f32; 5] = [
    SIZE_TIMECODE,
    SIZE_TITLE,
    SIZE_BUTTON,
    SIZE_BODY,
    SIZE_CAPTION,
];

/// The size of the scale nearest to `size` (the smaller one when halfway):
/// no text is drawn at a size outside it.
pub fn on_scale(size: f32) -> f32 {
    let mut best = SIZE_CAPTION;
    for s in SIZES.iter().rev() {
        if (s - size).abs() < (best - size).abs() {
            best = *s;
        }
    }
    best
}

const SEMIBOLD: &str = "semibold";
const LIGHT: &str = "light";

/// Onest (SIL Open Font License 1.1, licenses/OFL.txt), built into the program.
const ONEST_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Onest-Regular.ttf");
const ONEST_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Onest-SemiBold.ttf");
const ONEST_LIGHT: &[u8] = include_bytes!("../../../assets/fonts/Onest-Light.ttf");

/// Body text: Onest Regular.
pub fn font(size: f32) -> FontId {
    FontId::proportional(on_scale(size))
}

/// Emphasis, the active tab, buttons: Onest SemiBold.
pub fn semibold(size: f32) -> FontId {
    FontId::new(on_scale(size), FontFamily::Name(SEMIBOLD.into()))
}

/// Big figures (time code, file size): Onest Light.
pub fn light(size: f32) -> FontId {
    FontId::new(on_scale(size), FontFamily::Name(LIGHT.into()))
}

/// Onest in three weights, each family falling back to egui's built-in fonts
/// for characters Onest does not have.
fn fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let builtin = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    for (key, bytes) in [
        ("onest-regular", ONEST_REGULAR),
        ("onest-semibold", ONEST_SEMIBOLD),
        ("onest-light", ONEST_LIGHT),
    ] {
        defs.font_data.insert(
            key.into(),
            std::sync::Arc::new(FontData::from_static(bytes)),
        );
    }
    let family = |first: &str| {
        std::iter::once(first.to_string())
            .chain(builtin.iter().cloned())
            .collect::<Vec<_>>()
    };
    defs.families
        .insert(FontFamily::Proportional, family("onest-regular"));
    defs.families
        .insert(FontFamily::Name(SEMIBOLD.into()), family("onest-semibold"));
    defs.families
        .insert(FontFamily::Name(LIGHT.into()), family("onest-light"));
    defs
}
/// `text` with every digit in a cell as wide as the widest digit, centred in it:
/// Onest's figures are proportional and egui cannot switch on `tnum`, so a
/// changing time code would jitter without this.
pub fn tabular_in(
    fonts: &mut FontsView<'_>,
    text: &str,
    font: FontId,
    color: Color32,
) -> LayoutJob {
    let widths: [f32; 10] =
        std::array::from_fn(|d| fonts.glyph_width(&font, char::from(b'0' + d as u8)));
    let cell = widths.iter().copied().fold(0.0, f32::max);
    let plain = TextFormat::simple(font.clone(), color);
    let mut job = LayoutJob::default();
    let push = |job: &mut LayoutJob, s: &str, pad: f32, format: TextFormat| {
        let start = job.text.len();
        job.text.push_str(s);
        job.sections.push(LayoutSection {
            leading_space: pad,
            ..LayoutSection::new(ByteIndex(start)..ByteIndex(job.text.len()), format)
        });
    };
    // Each digit gets half its padding before it; the other half goes before
    // whatever follows (letter spacing is not added after a section's last glyph).
    let mut run = String::new();
    let mut carry = 0.0;
    for c in text.chars() {
        match c.to_digit(10) {
            Some(d) => {
                if !run.is_empty() {
                    push(&mut job, &run, carry, plain.clone());
                    run.clear();
                    carry = 0.0;
                }
                let pad = (cell - widths[d as usize]) / 2.0;
                push(
                    &mut job,
                    c.encode_utf8(&mut [0; 4]),
                    carry + pad,
                    plain.clone(),
                );
                carry = pad;
            }
            None => run.push(c),
        }
    }
    if !run.is_empty() {
        push(&mut job, &run, carry, plain);
    } else if carry > 0.0
        && let Some(last) = job.sections.last_mut()
    {
        // Ends with a digit: it sits at the right of its cell.
        last.leading_space += carry;
    }
    job
}

/// [`tabular_in`] with the context's fonts.
pub fn tabular(ctx: &egui::Context, text: &str, font: FontId, color: Color32) -> LayoutJob {
    ctx.fonts_mut(|fonts| tabular_in(fonts, text, font, color))
}
fn widget(bg: Color32, fg: Color32) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::NONE,
        corner_radius: CornerRadius::same(R_BUTTON),
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    }
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.dark_mode = true;
    v.override_text_color = None;
    v.weak_text_color = Some(MUTED);
    v.widgets.noninteractive = WidgetVisuals {
        bg_stroke: Stroke::new(1.0, LINE),
        ..widget(SIDE, TEXT)
    };
    // Fields, lists and quiet buttons: one look, a thin edge that lights
    // with the keyboard or while a list is open.
    let edged = |bg: Color32, edge: Color32| WidgetVisuals {
        bg_stroke: Stroke::new(1.0, edge),
        ..widget(bg, TEXT)
    };
    v.widgets.inactive = edged(FIELD, FIELD_EDGE);
    v.widgets.hovered = edged(FIELD_HOVER, FIELD_EDGE);
    v.widgets.active = edged(FIELD_HOVER, FIELD_FOCUS);
    v.widgets.open = edged(FIELD_HOVER, FIELD_FOCUS);
    v.selection.bg_fill = EDGE;
    v.selection.stroke = Stroke::new(1.0, TEXT);
    v.hyperlink_color = MUTED;
    v.faint_bg_color = TRACK;
    v.extreme_bg_color = PREVIEW_BG;
    v.text_edit_bg_color = Some(TRACK);
    v.warn_fg_color = TEXT;
    v.error_fg_color = TEXT;
    v.window_corner_radius = CornerRadius::same(R_CARD);
    v.window_shadow = Shadow::NONE;
    v.popup_shadow = Shadow::NONE;
    v.window_fill = SIDE;
    v.window_stroke = Stroke::new(1.0, LINE);
    v.window_highlight_topmost = false;
    v.menu_corner_radius = CornerRadius::same(R);
    v.panel_fill = BG;
    v.text_cursor.stroke = Stroke::new(1.5, TEXT);
    v.button_frame = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.disabled_alpha = 0.45;
    v
}

/// The whole style: replaces egui's look, not only a few colors.
pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style: &mut Style| {
        style.visuals = visuals();
        style.override_text_valign = Some(Align::Center);
        style.text_styles = [
            (TextStyle::Small, font(MIN_TEXT)),
            (TextStyle::Body, font(SIZE_BODY)),
            (TextStyle::Button, font(SIZE_BODY)),
            (TextStyle::Heading, semibold(SIZE_BODY)),
            (TextStyle::Monospace, font(SIZE_CAPTION)),
        ]
        .into();
        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(GAP, GAP_ROW);
        s.button_padding = egui::vec2(PAD_CARD, 5.0);
        s.interact_size = egui::vec2(28.0, 28.0);
        s.window_margin = Margin::same(GAP_BLOCK as i8);
        s.menu_margin = Margin::same(GAP_ROW as i8);
        s.slider_rail_height = 3.0;
        s.icon_width = 14.0;
        s.icon_width_inner = 8.0;
        s.icon_spacing = 8.0;
        s.combo_height = 300.0;
        // egui's own scroll areas (long drop-down lists): a thin bar in a
        // column of its own, on a clear track. Ours draw their bar themselves
        // (`widgets::scroll_area`).
        s.scroll = egui::style::ScrollStyle {
            floating: true,
            bar_width: SCROLL_W,
            floating_width: SCROLL_W,
            floating_allocated_width: SCROLL_COLUMN,
            bar_inner_margin: 2.0,
            bar_outer_margin: 2.0,
            handle_min_length: 24.0,
            foreground_color: false,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 0.0,
            dormant_handle_opacity: 0.0,
            active_handle_opacity: 1.0,
            interact_handle_opacity: 1.0,
            ..egui::style::ScrollStyle::solid()
        };
        style.animation_time = ANIM_EGUI_S;
    });
}

// --- Motion: short, slowing down at the end, never repeating.

/// A switch's knob running across.
pub const ANIM_TOGGLE_MS: f32 = 120.0;
/// The plate of a segmented switch slides to the chosen cell.
pub const ANIM_TAB_MS: f32 = 150.0;
/// Windows, dialogs and notices come in (and the backdrop darkens)...
pub const ANIM_DIALOG_MS: f32 = 150.0;
/// ...and go out.
pub const ANIM_CLOSE_MS: f32 = 120.0;
/// How far a window or a notice rises while it comes in.
pub const ANIM_RISE: f32 = 8.0;
/// A block that opens («Подробности», the compressing list) grows to its height.
pub const ANIM_REVEAL_MS: f32 = 160.0;
/// A thumbnail shows over its placeholder.
pub const ANIM_THUMB_MS: f32 = 150.0;
/// The middle of the window when a file opens over the empty state.
pub const ANIM_VIEW_MS: f32 = 120.0;
/// «Экспорт» turns into the progress bar in its place.
pub const ANIM_SWAP_MS: f32 = 120.0;
/// The card of a finished export opens to its height...
pub const ANIM_OPEN_MS: f32 = 180.0;
/// ...and closes, the button coming back.
pub const ANIM_BACK_MS: f32 = 140.0;
/// Its lines come one after another this far apart, each in this long.
pub const ANIM_STEP_MS: f32 = 40.0;
pub const ANIM_ITEM_MS: f32 = 140.0;
/// Its tick is drawn.
pub const ANIM_TICK_MS: f32 = 300.0;
/// The timeline glides to where the wheel takes it (a setting).
pub const ANIM_SCROLL_MS: f32 = 120.0;
/// The handles of a narrow cut step out of its frame, and back in; a handle
/// grows under the mouse, and shrinks after it.
pub const ANIM_HANDLES_MS: f32 = 120.0;
/// egui's own fades (tooltips, menus, drop-down lists).
pub const ANIM_EGUI_S: f32 = 0.08;
/// The curve of every transition: fast at first, slowing to a stop.
pub fn ease(t: f32) -> f32 {
    egui::emath::easing::cubic_out(t.clamp(0.0, 1.0))
}

// --- Pixel-exact drawing.

/// The middle of the physical pixel nearest to `v`, so 1 px lines stay sharp.
pub fn crisp(ctx: &egui::Context, v: f32) -> f32 {
    let ppp = ctx.pixels_per_point();
    ((v * ppp).floor() + 0.5) / ppp
}

/// A rectangle with its edges on physical pixels.
pub fn snap(ctx: &egui::Context, r: Rect) -> Rect {
    let ppp = ctx.pixels_per_point();
    let s = |v: f32| (v * ppp).round() / ppp;
    Rect::from_min_max(pos2(s(r.min.x), s(r.min.y)), pos2(s(r.max.x), s(r.max.y)))
}

/// A 1 px horizontal line, sharp at any scaling.
pub fn hline(painter: &egui::Painter, x: impl Into<egui::Rangef>, y: f32, color: Color32) {
    let ppp = painter.ctx().pixels_per_point();
    painter.hline(x, crisp(painter.ctx(), y), Stroke::new(1.0 / ppp, color));
}

/// A 1 px vertical line, sharp at any scaling.
pub fn vline(painter: &egui::Painter, x: f32, y: impl Into<egui::Rangef>, color: Color32) {
    let ppp = painter.ctx().pixels_per_point();
    painter.vline(crisp(painter.ctx(), x), y, Stroke::new(1.0 / ppp, color));
}

/// Paints `bg` over the corners of `rect` outside a rounding of `r`: makes
/// anything drawn square (thumbnails, waveforms) look rounded on that background.
pub fn mask_corners(painter: &egui::Painter, rect: Rect, r: f32, bg: Color32) {
    let corners = [
        (
            rect.left_top(),
            Pos2::new(rect.left() + r, rect.top() + r),
            180.0_f32,
        ),
        (
            rect.right_top(),
            Pos2::new(rect.right() - r, rect.top() + r),
            270.0,
        ),
        (
            rect.right_bottom(),
            Pos2::new(rect.right() - r, rect.bottom() - r),
            0.0,
        ),
        (
            rect.left_bottom(),
            Pos2::new(rect.left() + r, rect.bottom() - r),
            90.0,
        ),
    ];
    let mut mesh = egui::Mesh::default();
    const STEPS: u32 = 6;
    for (corner, center, from) in corners {
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(corner, bg);
        for k in 0..=STEPS {
            let a = (from + 90.0 * k as f32 / STEPS as f32).to_radians();
            mesh.colored_vertex(center + egui::vec2(a.cos(), a.sin()) * r, bg);
        }
        for k in 0..STEPS {
            mesh.add_triangle(base, base + 1 + k, base + 2 + k);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// The program's fonts outside a window, for measuring what a window will
/// hold before there is one.
pub fn measuring_fonts() -> egui::epaint::text::Fonts {
    egui::epaint::text::Fonts::new(Default::default(), fonts())
}

#[cfg(test)]
pub use measuring_fonts as test_fonts;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_is_one_step_up_the_ramp() {
        // Every grey surface gets the same hover.
        for c in [BG, SIDE, TRACK, FIELD] {
            assert_eq!(hover(c), HOVER);
        }
        assert_eq!(HOVER, Color32::from_rgb(0x2a, 0x2a, 0x2a));
        assert_eq!(SELECTED, Color32::from_rgb(0x32, 0x32, 0x32));
        // Lighter greys and colours only get a little lighter.
        let h = hover(EDGE);
        assert!(h.r() > EDGE.r() && h.r() < EDGE.r() + 20);
        assert_eq!(hover(Color32::WHITE), Color32::WHITE);
    }

    #[test]
    fn the_greys_are_one_ramp() {
        let ramp = [
            PREVIEW_BG, BG, SIDE, TRACK, LINE, SELECTED, EDGE, FOCUS, DIM, MUTED, TEXT,
        ];
        assert!(
            ramp.windows(2).all(|w| w[0].r() < w[1].r()),
            "darkest first"
        );
        assert!(ramp.iter().all(|c| c.r() == c.g() && c.g() == c.b()));
        // Every role is one of them.
        for role in [
            OUTLINE,
            CONTROL,
            FRAGMENT,
            EDGE_HOVER,
            TAB_HOVER,
            CARD,
            CARD_EDGE,
            FIELD,
            FIELD_HOVER,
            FIELD_EDGE,
            FIELD_FOCUS,
            KEY_HINT,
            BAR_BG,
            SCROLL,
            SCROLL_HOVER,
            SCROLL_DRAG,
            BUTTON_OFF,
            BUTTON_OFF_TEXT,
            DROP_BG,
            DROP_EDGE,
            DROP_BG_ACTIVE,
            DROP_EDGE_ACTIVE,
            TILE_EDGE,
            KEYCAP_EDGE,
            TOGGLE_OFF,
            MODAL_EDGE,
            DESC,
            TEXT_SOFT,
            ROW_SEL,
            ON_ACC,
            FILL,
        ] {
            assert!(ramp.contains(&role), "{role:?} is off the ramp");
        }
    }

    #[test]
    fn five_sizes_and_nothing_between() {
        assert_eq!(SIZES, [24.0, 20.0, 15.0, 13.0, 12.0]);
        for (asked, got) in [
            (8.5, 12.0),
            (12.5, 12.0),
            (14.0, 13.0),
            (16.0, 15.0),
            (18.0, 20.0),
            (22.0, 20.0),
            (26.0, 24.0),
        ] {
            assert_eq!(on_scale(asked), got, "{asked}");
        }
        for s in SIZES {
            assert_eq!(on_scale(s), s);
            assert_eq!(font(s).size, s);
            assert_eq!(semibold(s).size, s);
        }
    }

    /// The room between things and inside cards is a constant of the grid, not
    /// a number, in every file (the tests of a file aside).
    #[test]
    fn rooms_come_from_the_grid() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        for dir in [src.clone(), src.join("app")] {
            for path in std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()) {
                if path.extension().is_none_or(|x| x != "rs") || path.ends_with("theme.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text
                    .lines()
                    .take_while(|l| !(l.starts_with("mod ") && l.ends_with('{')));
                for (n, line) in code.enumerate() {
                    for call in [
                        "add_space(",
                        "item_spacing.x = ",
                        "item_spacing.y = ",
                        "Margin::same(",
                        "Margin::symmetric(",
                    ] {
                        let Some(at) = line.find(call) else { continue };
                        let rest = &line[at + call.len()..];
                        let number = rest.starts_with(|c: char| ('1'..='9').contains(&c));
                        if number {
                            bad.push(format!("{}:{}: {line}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "numbers for room:\n{}", bad.join("\n"));
    }

    /// No size is written as a number where text is drawn: only the scale.
    #[test]
    fn sizes_come_from_the_scale() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![dir.clone()];
        let mut bad = Vec::new();
        while let Some(path) = files.pop() {
            if path.is_dir() {
                files.extend(
                    std::fs::read_dir(&path)
                        .unwrap()
                        .flatten()
                        .map(|e| e.path()),
                );
                continue;
            }
            if path.extension().is_none_or(|x| x != "rs") || path.ends_with("theme.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                for call in [
                    "theme::font(",
                    "theme::semibold(",
                    "theme::light(",
                    "link_sized(",
                ] {
                    for (at, _) in line.match_indices(call) {
                        let args = &line[at + call.len()..];
                        let args = &args[..args.find(')').unwrap_or(args.len())];
                        let last = args.rsplit(',').next().unwrap_or("").trim();
                        if last.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                            bad.push(format!("{}:{}: {line}", path.display(), n + 1));
                        }
                        // Light is for the time code only.
                        if call == "theme::light(" && last != "theme::SIZE_TIMECODE" {
                            bad.push(format!("{}:{}: light {line}", path.display(), n + 1));
                        }
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "sizes outside the scale:\n{}",
            bad.join("\n")
        );
    }

    /// At 100 %, 125 %, 150 % and 200 % a 1 px line covers one row of the
    /// screen's pixels exactly, and snapped edges land on pixel edges.
    #[test]
    fn thin_lines_sit_on_the_pixel_grid() {
        for ppp in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            // The scale holds from the next frame.
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .textures_delta
                .clear();
            assert_eq!(ctx.pixels_per_point(), ppp);
            for k in 0..200 {
                let v = k as f32 * 0.37 + 3.1;
                let centre = crisp(&ctx, v) * ppp;
                assert!(
                    (centre - centre.floor() - 0.5).abs() < 1e-3,
                    "{ppp}: {v} -> {centre}"
                );
                let r = snap(
                    &ctx,
                    Rect::from_min_size(pos2(v, v * 0.5), egui::vec2(v, 7.3)),
                );
                for e in [r.min.x, r.min.y, r.max.x, r.max.y] {
                    assert!(
                        (e * ppp - (e * ppp).round()).abs() < 1e-3,
                        "{ppp}: edge {e}"
                    );
                }
            }
        }
    }

    /// Each Onest weight alone, without the fallback fonts.
    fn onest_only() -> egui::epaint::text::Fonts {
        let mut defs = fonts();
        for (family, key) in [
            (FontFamily::Proportional, "onest-regular"),
            (FontFamily::Name(SEMIBOLD.into()), "onest-semibold"),
            (FontFamily::Name(LIGHT.into()), "onest-light"),
        ] {
            defs.families.insert(family, vec![key.to_string()]);
        }
        egui::epaint::text::Fonts::new(Default::default(), defs)
    }

    #[test]
    fn onest_has_cyrillic_latin_and_our_signs() {
        let mut fonts = onest_only();
        let mut view = fonts.with_pixels_per_point(1.0);
        let text = "АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯабвгдеёжзийклмнопрстуфхцчшщъыьэюя\
                    ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789\
                    ≈–—−…×·«»№%:.,()[]{}/\\_-+=!?'\"";
        for font in [font(SIZE_BODY), semibold(SIZE_BODY), light(SIZE_TIMECODE)] {
            for c in text.chars() {
                assert!(
                    view.has_glyph(&font, c),
                    "{c:?} missing in {:?}",
                    font.family
                );
            }
        }
    }

    #[test]
    fn fonts_are_onest_with_egui_as_fallback() {
        let defs = fonts();
        for family in [
            FontFamily::Proportional,
            FontFamily::Name(SEMIBOLD.into()),
            FontFamily::Name(LIGHT.into()),
        ] {
            let list = &defs.families[&family];
            assert!(list[0].starts_with("onest-"), "{family:?}: {list:?}");
            assert!(list.len() > 1, "{family:?} has no fallback");
        }
        assert!(
            defs.font_data
                .keys()
                .all(|k| !k.to_lowercase().contains("segoe"))
        );
    }

    #[test]
    fn every_accent_is_seen_and_read_on() {
        for (name, c) in ACCENTS {
            assert_eq!(readable(rgb(c)), rgb(c), "{name} is shown as it is");
        }
        // Any colour at all, by its steps of 15.
        let level = |k: u32| (k * 15) as u8;
        for k in 0..18 * 18 * 18 {
            let c = Color32::from_rgb(level(k % 18), level(k / 18 % 18), level(k / 324));
            let shown = readable(c);
            assert!(contrast(shown, BG) >= ACC_CONTRAST, "{c:?} {shown:?}");
            assert!(contrast(ON_ACC, shown) >= ACC_CONTRAST, "{c:?} {shown:?}");
            assert!(contrast(ON_ACC, hover(shown)) >= ACC_CONTRAST);
            // The main controls too, also on their way between two states.
            let m = Main::of(shown);
            assert!(m.accented());
            for on in [m.fill, m.hover, m.pressed, m.slider, m.cell] {
                assert!(contrast(ON_ACC, on) >= ACC_CONTRAST, "{c:?} {m:?}");
            }
            let half = mix(m.fill, m.hover, 0.5);
            assert!(contrast(ON_ACC, half) >= ACC_CONTRAST, "{c:?}");
            assert!(contrast(m.pressed, BG) <= contrast(m.fill, BG));
            if contrast(c, BG) >= ACC_CONTRAST {
                assert_eq!(shown, c);
            }
        }
        // A dark one keeps its hue; black has none.
        let [hue, ..] = to_hsv(readable(Color32::from_rgb(0, 0, 0x40)));
        assert!((hue - 2.0 / 3.0).abs() < 0.01);
        let gray = readable(Color32::BLACK);
        assert!(gray.r() == gray.g() && gray.g() == gray.b());
        // The statuses do not follow it.
        let ctx = egui::Context::default();
        assert_eq!((acc(&ctx), main(&ctx)), (ACC_DEFAULT, Main::WHITE));
        set_accent(&ctx, Rgb([0x5a, 0x95, 0xee]), false);
        let blue = Color32::from_rgb(0x5a, 0x95, 0xee);
        assert_eq!((acc(&ctx), main(&ctx)), (blue, Main::of(blue)));
        // Kept on the timeline: there as before, the main controls white.
        set_accent(&ctx, Rgb([0x5a, 0x95, 0xee]), true);
        assert_eq!((acc(&ctx), main(&ctx)), (blue, Main::WHITE));
        set_accent(&ctx, Rgb([0x5a, 0x95, 0xee]), false);
        assert_eq!(main(&ctx), Main::of(blue));
        // Every one offered, the white one too, is an accent of its own.
        for (name, c) in ACCENTS {
            assert!(Main::of(rgb(c)).accented(), "{name}");
        }
        assert_eq!(WARN, Color32::from_rgb(0xe9, 0xb4, 0x4c));
        assert_eq!(OK, Color32::from_rgb(0x62, 0xc2, 0x7d));
        assert_eq!(CLIP, Color32::from_rgb(0xe5, 0x48, 0x4d));
    }

    #[test]
    fn colours_go_to_hsv_and_back() {
        for k in 0..18 * 18 * 18_u32 {
            let level = |k: u32| (k * 15) as u8;
            let c = Color32::from_rgb(level(k % 18), level(k / 18 % 18), level(k / 324));
            assert_eq!(from_hsv(to_hsv(c)), c);
        }
        assert_eq!(from_hsv([1.0, 1.0, 1.0]), Color32::from_rgb(255, 0, 0));
    }

    #[test]
    fn text_contrast() {
        for bg in [BG, SIDE, CARD, ROW_SEL] {
            assert!(
                contrast(TEXT, bg) >= 7.0,
                "TEXT on {bg:?}: {}",
                contrast(TEXT, bg)
            );
            assert!(
                contrast(TEXT_SOFT, bg) >= 7.0,
                "TEXT_SOFT on {bg:?}: {}",
                contrast(TEXT_SOFT, bg)
            );
        }
        assert!(
            contrast(MUTED, SIDE) >= 4.5,
            "MUTED: {}",
            contrast(MUTED, SIDE)
        );
        let dim = contrast(DIM, SIDE);
        assert!((3.8..4.5).contains(&dim), "DIM: {dim}");
        assert_eq!(DIM, Color32::from_rgb(0x7a, 0x7a, 0x7a));
        // Disabled text (MUTED in a disabled Ui) still reads, a step under DIM.
        assert_eq!(visuals().disabled_alpha, 0.45);
        let off = contrast(MUTED.gamma_multiply(0.45), SIDE);
        assert!((1.8..contrast(DIM, SIDE)).contains(&off), "disabled: {off}");
        println!(
            "TEXT/SIDE {:.1}, TEXT/BG {:.1}, TEXT_SOFT/SIDE {:.1}, MUTED/SIDE {:.1}, DIM/SIDE {:.1}, DISABLED/SIDE {:.1}, BUTTON_OFF_TEXT/BUTTON_OFF {:.1}",
            contrast(TEXT, SIDE),
            contrast(TEXT, BG),
            contrast(TEXT_SOFT, SIDE),
            contrast(MUTED, SIDE),
            dim,
            off,
            contrast(BUTTON_OFF_TEXT, BUTTON_OFF)
        );
    }

    #[test]
    fn shade_is_black_at_058() {
        assert_eq!(SHADE.a(), (0.58_f32 * 255.0).round() as u8);
        assert_eq!((SHADE.r(), SHADE.g(), SHADE.b()), (0, 0, 0));
    }

    #[test]
    fn tabular_digits_keep_the_width() {
        let mut fonts = onest_only();
        let mut view = fonts.with_pixels_per_point(1.0);
        for font in [font(SIZE_BODY), semibold(SIZE_BODY), light(SIZE_TIMECODE)] {
            let widths: Vec<f32> = ["00:00.000", "11:11.111", "07:41.859", "1:02:03.456"]
                .iter()
                .map(|t| {
                    let job = tabular_in(&mut view, t, font.clone(), TEXT);
                    view.layout_job(job).size().x
                })
                .collect();
            assert!((widths[0] - widths[1]).abs() < 0.01, "{widths:?}");
            assert!((widths[0] - widths[2]).abs() < 0.01, "{widths:?}");
            // Plain layout would differ: "1" is much narrower than "0".
            let plain_1 = view
                .layout_no_wrap("11:11.111".into(), font.clone(), TEXT)
                .size()
                .x;
            assert!(plain_1 < widths[1] - 5.0, "{plain_1} vs {widths:?}");
        }
    }
}
