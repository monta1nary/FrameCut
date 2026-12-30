//! The middle of the full window while no file is open: a zone to drop a
//! video on with «Открыть файл…», and under it the files opened lately.

use eframe::egui::{
    Align2, CornerRadius, Frame, Id, Margin, Order, Rect, Sense, Stroke, StrokeKind, UiBuilder,
    pos2, vec2,
};
use framecut_core::config::RecentFile;
use framecut_core::listthumbs::Size;

use super::*;
use crate::listthumbs::Key;

/// The drop zone keeps at least this height; «Недавние» goes first.
const ZONE_MIN_H: f32 = 250.0;
const ZONE_R: u8 = 12;
/// Between the zone and «Недавние», and between the cards.
const RECENT_GAP: f32 = 24.0;
const CARD_GAP: f32 = 20.0;
/// «Недавние» and «Очистить», and the room under them.
const RECENT_HEAD_H: f32 = 20.0;
const RECENT_HEAD_GAP: f32 = 12.0;
/// Under a card's picture: a gap, the name, a gap, the line about the file.
const NAME_GAP: f32 = 10.0;
const NAME_H: f32 = 18.0;
const META_GAP: f32 = 2.0;
const META_H: f32 = 16.0;
const CARD_TEXT_H: f32 = NAME_GAP + NAME_H + META_GAP + META_H;
/// Cards shown; more are remembered.
const CARDS: usize = 3;
/// Below this the cards' pictures are too small to help: «Недавние» hides.
const PREVIEW_MIN_H: f32 = 48.0;
/// The open button of the zone.
const OPEN_SIZE: egui::Vec2 = vec2(160.0, widgets::BUTTON_H);
/// A card whose file is gone.
const MISSING_OPACITY: f32 = 0.45;

/// The first-start hint: a card over the drop zone, at least this wide
/// (wider when its buttons need it), with these margins and corners.
const HINT_W: f32 = 460.0;
const HINT_PAD: f32 = theme::PAD_DIALOG;
const HINT_R: u8 = theme::R_DIALOG;
/// A step's number in its circle, and the room from it to the step's text.
const STEP_DOT: f32 = 28.0;
const STEP_TEXT_GAP: f32 = 14.0;
/// Between two steps: the thin line that ties their circles runs across it.
const STEP_GAP: f32 = 14.0;
/// «Понятно».
const HINT_BUTTON_H: f32 = widgets::BUTTON_H;
const HINT_BUTTON_MIN_W: f32 = 120.0;
/// The three steps: what to do, and a line about how.
const STEPS: [(&str, &str); 3] = [
    ("onboarding.step1", "onboarding.step1_desc"),
    ("onboarding.step2", "onboarding.step2_desc"),
    ("onboarding.step3", "onboarding.step3_desc"),
];

/// Whether the first-start hint shows: never after «Больше не показывать»,
/// not again in this run once closed or once a file was opened, and never
/// over an open file.
pub(super) fn hint_shown(dismissed: bool, hidden: bool, file_open: bool) -> bool {
    !dismissed && !hidden && !file_open
}

/// What was pressed on the hint.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HintPress {
    /// «Понятно», the cross or Esc: gone until the next start.
    Close,
    /// «Больше не показывать».
    Never,
}

/// The inside of the hint card, `inner` wide: the title with the cross, the
/// steps tied by a thin line, the two buttons.
fn hint_card(ui: &mut Ui, inner: f32) -> Option<HintPress> {
    let ctx = ui.ctx().clone();
    let mut press = None;

    // «Как это работает», the cross in the corner.
    let (head, _) = ui.allocate_exact_size(vec2(inner, crate::icons::HIT), Sense::hover());
    let p = ui.painter().clone();
    p.text(
        head.left_center(),
        Align2::LEFT_CENTER,
        t("onboarding.title"),
        theme::semibold(theme::SIZE_TITLE),
        TEXT,
    );
    let cross = Rect::from_min_size(
        pos2(head.right() - crate::icons::HIT + 6.0, head.top() - 6.0),
        egui::Vec2::splat(crate::icons::HIT),
    );
    if widgets::icon_button(
        &mut ui.new_child(UiBuilder::new().max_rect(cross)),
        widgets::Icon::Close,
        crate::icons::HIT,
        t("common.close"),
    )
    .clicked()
    {
        press = Some(HintPress::Close);
    }
    ui.add_space(theme::GAP_BLOCK);

    // The steps: a number in a circle, what to do, how.
    let text_w = inner - STEP_DOT - STEP_TEXT_GAP;
    let mut above: Option<f32> = None;
    for (k, (what, how)) in STEPS.iter().enumerate() {
        if k > 0 {
            ui.add_space(STEP_GAP);
        }
        let what_g = p.layout(
            t(what).to_string(),
            theme::font(theme::SIZE_BODY),
            TEXT,
            text_w,
        );
        let how_g = p.layout(
            t(how).to_string(),
            theme::font(theme::SIZE_CAPTION),
            theme::DIM,
            text_w,
        );
        // The first line of the step's text sits level with its circle.
        let first_row = what_g
            .rows
            .first()
            .map_or(what_g.size().y, |r| r.rect().height());
        let what_top = (STEP_DOT - first_row) / 2.0;
        let h = (what_top + what_g.size().y + 2.0 + how_g.size().y).max(STEP_DOT);
        let (row, _) = ui.allocate_exact_size(vec2(inner, h), Sense::hover());
        let dot = theme::snap(
            &ctx,
            Rect::from_min_size(row.min, egui::Vec2::splat(STEP_DOT)),
        );
        if let Some(bottom) = above {
            // Tied to the step above: a thin line between the two circles.
            if dot.top() - 4.0 > bottom + 4.0 {
                theme::vline(
                    &p,
                    dot.center().x,
                    egui::Rangef::new(bottom + 4.0, dot.top() - 4.0),
                    theme::LINE,
                );
            }
        }
        above = Some(dot.bottom());
        p.circle_filled(dot.center(), STEP_DOT / 2.0, theme::ROW_SEL);
        p.circle_stroke(
            dot.center(),
            STEP_DOT / 2.0 - 0.5,
            Stroke::new(1.0, theme::OUTLINE),
        );
        p.text(
            dot.center(),
            Align2::CENTER_CENTER,
            (k + 1).to_string(),
            theme::semibold(theme::SIZE_BODY),
            TEXT,
        );
        let x = row.left() + STEP_DOT + STEP_TEXT_GAP;
        let what_h = what_g.size().y;
        p.galley(pos2(x, row.top() + what_top), what_g, TEXT);
        p.galley(
            pos2(x, row.top() + what_top + what_h + 2.0),
            how_g,
            theme::DIM,
        );
    }
    ui.add_space(theme::GAP_END);

    // «Больше не показывать» on the left, «Понятно» on the right.
    let (buttons, _) = ui.allocate_exact_size(vec2(inner, HINT_BUTTON_H), Sense::hover());
    let mut left = ui.new_child(
        UiBuilder::new()
            .max_rect(buttons)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    if widgets::link_sized(&mut left, t("onboarding.never"), theme::SIZE_BODY).clicked() {
        press = Some(HintPress::Never);
    }
    let got = t("onboarding.got_it");
    let got_w = (p
        .layout_no_wrap(got.to_string(), theme::semibold(theme::SIZE_BUTTON), TEXT)
        .size()
        .x
        + 40.0)
        .max(HINT_BUTTON_MIN_W);
    let at = Rect::from_min_size(
        pos2(buttons.right() - got_w, buttons.top()),
        vec2(got_w, HINT_BUTTON_H),
    );
    if widgets::primary_button(
        &mut ui.new_child(UiBuilder::new().max_rect(at)),
        got,
        at.size(),
        true,
    )
    .clicked()
    {
        press = Some(HintPress::Close);
    }
    press
}

/// The drop zone above, the cards below: where each goes in `area`, and
/// each card's picture height. `None` for the cards when there are none or
/// no room for them.
fn layout(area: Rect, cards: usize) -> (Rect, Option<(Rect, f32, f32)>) {
    let card_w = ((area.width() - CARD_GAP * (CARDS - 1) as f32) / CARDS as f32).floor();
    let fixed = RECENT_GAP + RECENT_HEAD_H + RECENT_HEAD_GAP + CARD_TEXT_H;
    let preview_h = (card_w * 9.0 / 16.0)
        .floor()
        .min(area.height() - ZONE_MIN_H - fixed);
    if cards == 0 || preview_h < PREVIEW_MIN_H {
        return (area, None);
    }
    let recent_top = area.bottom() - (fixed - RECENT_GAP + preview_h);
    let zone = Rect::from_min_max(area.min, pos2(area.right(), recent_top - RECENT_GAP));
    (
        zone,
        Some((
            Rect::from_min_max(pos2(area.left(), recent_top), area.max),
            card_w,
            preview_h,
        )),
    )
}

impl App {
    pub(super) fn empty_state(&mut self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        if area.width() < 40.0 || area.height() < 40.0 {
            return;
        }
        let recent: Vec<RecentFile> = self.config.recent.iter().take(CARDS).cloned().collect();
        let (zone, cards) = layout(area, recent.len());
        self.drop_zone(ui, zone);
        if let Some((rect, card_w, preview_h)) = cards {
            self.recent_cards(ui, rect, &recent, card_w, preview_h);
        }
        self.onboarding(ui, zone);
        // The room is taken without a widget over the cards and the button.
        ui.advance_cursor_after_rect(area);
    }

    /// The dashed zone; solid and lighter while a file is dragged over the window.
    fn drop_zone(&mut self, ui: &mut Ui, zone: Rect) {
        let ctx = ui.ctx().clone();
        let zone = theme::snap(&ctx, zone);
        let dragged = dragged_over(&ctx);
        let p = ui.painter().clone();
        let r = CornerRadius::same(ZONE_R);
        match dragged {
            Some(_) => {
                p.rect_filled(zone, r, theme::DROP_BG_ACTIVE);
                p.rect_stroke(
                    zone,
                    r,
                    Stroke::new(1.5, theme::DROP_EDGE_ACTIVE),
                    StrokeKind::Inside,
                );
            }
            None => {
                p.rect_filled(zone, r, theme::DROP_BG);
                widgets::dashed_rounded_rect(
                    &p,
                    zone.shrink(0.75),
                    f32::from(ZONE_R) - 0.75,
                    Stroke::new(1.5, theme::DROP_EDGE),
                    7.0,
                    6.0,
                );
            }
        }
        let title = match dragged {
            Some(true) => t("drop.release"),
            Some(false) => t("drop.unsupported"),
            None => t("empty.drop"),
        };
        let shortcut = self
            .config
            .keybinds
            .get(Action::OpenFile)
            .map(|b| format!(" · {}", b.label()))
            .unwrap_or_default();
        let note = format!("MP4, MKV, MOV, WebM, AVI{shortcut}");
        let wrap = (zone.width() - 48.0).max(40.0);
        let title_g = p.layout(
            title.to_string(),
            theme::semibold(theme::SIZE_TITLE),
            TEXT,
            wrap,
        );
        let sub_g = p.layout(
            t("empty.or_pick").to_string(),
            theme::font(theme::SIZE_BODY),
            MUTED,
            wrap,
        );
        let note_g = p.layout(note, theme::font(theme::SIZE_CAPTION), theme::DIM, wrap);
        let error_g = self
            .error
            .as_ref()
            .map(|e| p.layout(e.clone(), theme::font(theme::SIZE_BODY), TEXT, wrap));
        let block_h = 52.0
            + 16.0
            + title_g.size().y
            + 6.0
            + sub_g.size().y
            + 20.0
            + OPEN_SIZE.y
            + 14.0
            + note_g.size().y
            + error_g.as_ref().map_or(0.0, |g| 12.0 + g.size().y);
        let cx = zone.center().x;
        let mut y = (zone.center().y - block_h / 2.0).max(zone.top() + 16.0);

        // The icon on its tile.
        let tile = theme::snap(
            &ctx,
            Rect::from_min_size(pos2(cx - 26.0, y), vec2(52.0, 52.0)),
        );
        p.rect_filled(tile, CornerRadius::same(theme::R_DIALOG), theme::TRACK);
        p.rect_stroke(
            tile,
            CornerRadius::same(theme::R_DIALOG),
            Stroke::new(1.0, theme::TILE_EDGE),
            StrokeKind::Inside,
        );
        // The line width of every icon, grown with the arrow.
        crate::icons::arrow_down(
            &p,
            tile.center(),
            22.0,
            crate::icons::STROKE * 22.0 / 16.0,
            theme::TEXT_SOFT,
        );
        y = tile.bottom() + 16.0;

        let centred = |g: std::sync::Arc<egui::Galley>, y: &mut f32, gap: f32| {
            let h = g.size().y;
            p.galley(pos2(cx - g.size().x / 2.0, *y), g, TEXT);
            *y += h + gap;
        };
        centred(title_g, &mut y, 6.0);
        centred(sub_g, &mut y, 20.0);
        let button = Rect::from_min_size(pos2(cx - OPEN_SIZE.x / 2.0, y), OPEN_SIZE);
        let can_open = self.tools.is_ok() && self.can_open();
        let mut child = ui.new_child(UiBuilder::new().max_rect(button));
        let open = widgets::primary_button(&mut child, t("empty.open"), OPEN_SIZE, can_open)
            .on_hover_text(self.hint(t("action.open_file"), Action::OpenFile))
            .clicked();
        y += OPEN_SIZE.y + 14.0;
        centred(note_g, &mut y, 12.0);
        if let Some(g) = error_g {
            centred(g, &mut y, 0.0);
        }
        if open {
            self.open_dialog(&ctx);
        }
    }

    /// «Как это работает»: three steps on a card over the drop zone. The
    /// window around it keeps working: keys, dropped files, «Недавние».
    fn onboarding(&mut self, ui: &Ui, zone: Rect) {
        let ctx = ui.ctx().clone();
        // Out of the way while a file is carried over the window.
        if !hint_shown(
            self.config.onboarding_dismissed,
            self.onboarding_hidden,
            self.doc.is_some(),
        ) || dragged_over(&ctx).is_some()
        {
            return;
        }
        let p = ui.painter();
        let never_w = p
            .layout_no_wrap(
                t("onboarding.never").to_string(),
                theme::font(theme::SIZE_BODY),
                MUTED,
            )
            .size()
            .x;
        let got_w =
            (p.layout_no_wrap(
                t("onboarding.got_it").to_string(),
                theme::semibold(theme::SIZE_BUTTON),
                TEXT,
            )
            .size()
            .x + 40.0)
                .max(HINT_BUTTON_MIN_W);
        let title_w = p
            .layout_no_wrap(
                t("onboarding.title").to_string(),
                theme::semibold(theme::SIZE_TITLE),
                TEXT,
            )
            .size()
            .x;
        // As wide as asked, wider if a language needs it for one line of
        // buttons or the title, never wider than the zone.
        let need =
            (never_w + 24.0 + got_w).max(title_w + crate::icons::HIT + 12.0) + 2.0 * HINT_PAD;
        let width = HINT_W.max(need).min((zone.width() - 32.0).max(280.0));
        let inner = width - 2.0 * HINT_PAD;
        let id = Id::unique("onboarding");
        let mut press = None;
        let shown = egui::Area::new(id)
            .order(Order::Middle)
            .pivot(Align2::CENTER_CENTER)
            .fixed_pos(
                theme::snap(&ctx, Rect::from_center_size(zone.center(), vec2(2.0, 2.0))).center(),
            )
            .show(&ctx, |ui| {
                Frame::new()
                    .fill(theme::CARD)
                    .stroke(Stroke::new(1.0, theme::FIELD_EDGE))
                    .corner_radius(CornerRadius::same(HINT_R))
                    .inner_margin(Margin::same(HINT_PAD as i8))
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        press = hint_card(ui, inner);
                    });
            });
        crate::anim::layer(&ctx, id, shown.response.layer_id, false);
        // Esc is the settings' and the dialogs' while they are up.
        if press.is_none()
            && !self.settings_open
            && !self.wants_card()
            && self.recent_missing.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            press = Some(HintPress::Close);
        }
        match press {
            Some(HintPress::Close) => self.onboarding_hidden = true,
            Some(HintPress::Never) => {
                self.config.onboarding_dismissed = true;
                self.onboarding_hidden = true;
            }
            None => {}
        }
    }

    /// «Недавние» with «Очистить», and up to three cards in a row.
    fn recent_cards(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        recent: &[RecentFile],
        card_w: f32,
        preview_h: f32,
    ) {
        let ctx = ui.ctx().clone();
        let head = Rect::from_min_size(rect.min, vec2(rect.width(), RECENT_HEAD_H));
        ui.painter().text(
            head.left_center(),
            Align2::LEFT_CENTER,
            t("empty.recent"),
            theme::semibold(theme::SIZE_CAPTION),
            MUTED,
        );
        let mut clear_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(head)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let clear = widgets::link_sized(&mut clear_ui, t("empty.clear"), theme::SIZE_CAPTION)
            .on_hover_text(t("empty.clear_hint"))
            .clicked();

        let can_open = self.tools.is_ok() && self.can_open();
        let now = std::time::SystemTime::now();
        let top = head.bottom() + RECENT_HEAD_GAP;
        let mut open = None;
        let mut missing_clicked = None;
        for (k, file) in recent.iter().enumerate() {
            let x = rect.left() + k as f32 * (card_w + CARD_GAP);
            let card = Rect::from_min_size(pos2(x, top), vec2(card_w, preview_h + CARD_TEXT_H));
            let exists = file.path.is_file();
            let resp = ui.interact(
                card,
                Id::unique(("recent-card", &file.path)),
                Sense::click(),
            );
            let mut p = ui.painter().clone();
            if !exists {
                p.multiply_opacity(MISSING_OPACITY);
            }
            let pic = theme::snap(
                &ctx,
                Rect::from_min_size(
                    card.min,
                    vec2(card_w.min(preview_h * 16.0 / 9.0), preview_h),
                ),
            );
            let mut shown = self.list_thumbs.get(&Key::new(
                &file.path,
                file.size,
                file.modified(),
                Size::Card,
            ));
            shown.duration = shown.duration.or(file.duration);
            browser::paint_thumb(&p, pic, shown, theme::R_CARD);
            let lit = crate::anim::hover(&ctx, resp.id, resp.hovered());
            if lit > 0.0 {
                p.rect_stroke(
                    pic,
                    CornerRadius::same(theme::R_CARD),
                    Stroke::new(1.0, theme::FOCUS.gamma_multiply(lit)),
                    StrokeKind::Inside,
                );
            }
            widgets::focus_ring(ui, &resp, pic, theme::R_CARD);
            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let name = file_name(&file.path);
            let name_font = theme::semibold(theme::SIZE_BODY);
            let name_y = pic.bottom() + NAME_GAP;
            p.text(
                pos2(x, name_y),
                Align2::LEFT_TOP,
                widgets::fit_end(ui, &name, &name_font, card_w),
                name_font,
                crate::anim::mix(theme::TEXT_SOFT, TEXT, lit),
            );
            let mut meta = Vec::new();
            if let Some(d) = file.duration {
                meta.push(browse::duration_text(d));
            }
            if file.size > 0 {
                meta.push(browse::size_text(file.size));
            }
            if !exists {
                meta.push(t("empty.missing_lower").to_string());
            } else if let Some(age) = file.modified().and_then(|m| now.duration_since(m).ok()) {
                meta.push(browse::age_text(age));
            }
            let meta_font = theme::font(theme::SIZE_CAPTION);
            p.text(
                pos2(x, name_y + NAME_H + META_GAP),
                Align2::LEFT_TOP,
                widgets::fit_end(ui, &meta.join(" · "), &meta_font, card_w),
                meta_font,
                theme::DIM,
            );
            let about = if exists {
                format!("{}\n{}", file.path.display(), t("empty.click_to_open"))
            } else {
                format!("{}\n{}", file.path.display(), t("empty.missing"))
            };
            let resp = resp.on_hover_text(about);
            if resp.clicked() {
                if exists {
                    if can_open {
                        open = Some(file.path.clone());
                    }
                } else {
                    missing_clicked = Some((file.path.clone(), card));
                }
            }
            if self.recent_missing.as_ref() == Some(&file.path) {
                self.missing_popup(ui, card, &file.path);
            }
        }
        if let Some((path, _)) = missing_clicked {
            self.recent_missing = if self.recent_missing.as_ref() == Some(&path) {
                None
            } else {
                Some(path)
            };
        }
        if clear {
            self.config.recent.clear();
            self.recent_missing = None;
        }
        if let Some(path) = open {
            self.recent_missing = None;
            self.open(&ctx, path);
        }
    }

    /// «Файл не найден» over a card whose file is gone (the cards sit at the
    /// bottom of the window), with the offer to take it out of the list.
    fn missing_popup(&mut self, ui: &mut Ui, card: Rect, path: &Path) {
        let ctx = ui.ctx().clone();
        let mut remove = false;
        let mut close = false;
        let shown = egui::Area::new(Id::unique("recent-missing"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(card.left(), card.top() - 6.0))
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.spacing_mut().item_spacing.y = theme::GAP_ROW;
                    widgets::text(
                        ui,
                        t("empty.missing"),
                        theme::semibold(theme::SIZE_BODY),
                        TEXT,
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(path.display().to_string())
                                .font(theme::font(theme::SIZE_CAPTION))
                                .color(MUTED),
                        )
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::GAP;
                        remove = widgets::button(ui, t("empty.remove")).clicked();
                        close = widgets::button(ui, t("common.close")).clicked();
                    });
                });
            });
        // A click anywhere else closes it, as a menu would.
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx
                .pointer_interact_pos()
                .is_some_and(|p| !shown.response.rect.contains(p) && !card.contains(p));
        if remove {
            self.config.forget_recent(path);
        }
        if remove || close || outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.recent_missing = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hint_shows_only_on_an_empty_window_until_put_away() {
        // First start, nothing open: shown.
        assert!(hint_shown(false, false, false));
        // A file open: never over it.
        assert!(!hint_shown(false, false, true));
        // Closed with «Понятно», the cross or Esc, or a file was opened in this run.
        assert!(!hint_shown(false, true, false));
        // «Больше не показывать»: not even at the next start.
        assert!(!hint_shown(true, false, false));
    }

    #[test]
    fn the_hint_has_its_words_in_both_languages() {
        use framecut_core::i18n::{self, Lang, t_in};
        let mut keys = vec!["onboarding.title", "onboarding.never", "onboarding.got_it"];
        keys.extend(STEPS.iter().flat_map(|(a, b)| [*a, *b]));
        keys.extend([
            "about.onboarding",
            "about.onboarding_desc",
            "about.onboarding_show",
            "about.onboarding_later",
        ]);
        for lang in Lang::ALL {
            let known = i18n::keys(lang);
            for key in &keys {
                assert!(known.contains(key), "{lang:?} has no {key}");
                assert!(
                    !t_in(lang, key).trim().is_empty(),
                    "{lang:?}: {key} is empty"
                );
            }
        }
    }

    #[test]
    fn the_zone_keeps_its_height_and_cards_share_the_width() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(712.0, 700.0));
        let (zone, cards) = layout(area, 3);
        let (recent, card_w, preview_h) = cards.unwrap();
        assert_eq!(card_w, ((712.0 - 40.0) / 3.0_f32).floor());
        assert_eq!(preview_h, (card_w * 9.0 / 16.0).floor());
        assert!(zone.height() >= ZONE_MIN_H);
        assert_eq!(recent.top() - zone.bottom(), RECENT_GAP);
        assert_eq!(recent.bottom(), area.bottom());
        assert!(
            RECENT_HEAD_H + RECENT_HEAD_GAP + preview_h + CARD_TEXT_H <= recent.height() + 0.01
        );

        // No files, or no room: the zone takes everything.
        assert_eq!(layout(area, 0), (area, None));
        let low = Rect::from_min_size(pos2(0.0, 0.0), vec2(712.0, 340.0));
        assert_eq!(layout(low, 3), (low, None));
        // Short of height, the pictures get lower before the zone does.
        let mid = Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 480.0));
        let (zone, cards) = layout(mid, 2);
        let (_, card_w, preview_h) = cards.unwrap();
        assert!(preview_h < card_w * 9.0 / 16.0);
        assert!(
            (zone.height() - ZONE_MIN_H).abs() < 1.0,
            "{}",
            zone.height()
        );
    }
}
