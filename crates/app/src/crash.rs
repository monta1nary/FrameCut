//! A crash: what the program does when its own code fails.
//!
//! The panic hook writes the message, the place and the backtrace to the
//! journal. A failure on the window's thread ends the program: before it goes,
//! every ffmpeg it started is ended, their unfinished files are deleted, a
//! report is written next to the journal and a small window is started (the
//! same program, `--crash-report <file>`) that says what happened and offers
//! «Скопировать отчёт», «Открыть папку журналов» and «Закрыть». A failure in
//! a background task (a thumbnail, the cache) loses only that task: it is
//! written down and mentioned once, and the program goes on.

use std::backtrace::Backtrace;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use eframe::egui::epaint::text::FontsView;
use eframe::egui::{self, Align, Layout, Margin, vec2};
use framecut_core::config::Config;
use framecut_core::i18n::t;
use framecut_core::{applog, process, report};

use crate::theme::{self, BG, MUTED, TEXT};
use crate::widgets;

/// The last background task that failed, for the window to mention once.
static BACKGROUND: Mutex<Option<String>> = Mutex::new(None);

/// A background failure since the last call, if any.
pub fn take_background() -> Option<String> {
    BACKGROUND.try_lock().ok()?.take()
}

pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        handle(info);
        // The usual message on the console, for a debug build.
        default(info);
    }));
}

fn message(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(no message)".into())
}

fn handle(info: &PanicHookInfo<'_>) {
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("unnamed").to_string();
    let place = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_default();
    let what = message(info);
    let backtrace = Backtrace::force_capture();
    applog::error(format_args!(
        "panic in thread '{name}' at {place}: {what}\n{backtrace}"
    ));
    if name != "main" {
        if let Ok(mut slot) = BACKGROUND.try_lock() {
            *slot = Some(format!("{what} ({place})"));
        }
        applog::flush(Duration::from_secs(1));
        return;
    }
    process::clean_up_after_crash();
    let text = report::text(&report::facts(Some(format!(
        "panic in thread '{name}' at {place}: {what}"
    ))));
    if let Some(file) = write_report(&text) {
        applog::info(format_args!("crash report: {}", file.display()));
        show_window(&file);
    }
    applog::flush(Duration::from_secs(2));
}

/// `crash-<time>.txt` in the journal's folder (the temporary folder failing that).
fn write_report(text: &str) -> Option<PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let name = format!("crash-{stamp}.txt");
    let dirs = applog::dir().into_iter().chain([std::env::temp_dir()]);
    dirs.map(|dir| dir.join(&name)).find(|path| {
        path.parent()
            .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
            && std::fs::write(path, text).is_ok()
    })
}

/// Starts the program again to show the report: this one is going.
fn show_window(report: &Path) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if let Err(e) = std::process::Command::new(exe)
        .arg(CRASH_FLAG)
        .arg(report)
        .spawn()
    {
        applog::warn(format_args!("the crash window did not start: {e}"));
    }
}

/// The command line of the window that shows a report.
pub const CRASH_FLAG: &str = "--crash-report";

/// «Произошла ошибка»: the window of `--crash-report <file>`, its button in
/// the accent of `config`.
pub fn show(report: PathBuf, config: &Config) -> eframe::Result {
    let (accent, timeline_only) = (config.accent, config.accent_timeline_only);
    let text = std::fs::read_to_string(&report).unwrap_or_default();
    let mut fonts = theme::measuring_fonts();
    let width = window_width(button_widths(&mut fonts.with_pixels_per_point(1.0)));
    let viewport = egui::ViewportBuilder::default()
        .with_title(crate::APP_NAME)
        .with_inner_size([width, WINDOW_H])
        .with_resizable(false)
        .with_minimize_button(false)
        .with_maximize_button(false);
    #[cfg(windows)]
    let viewport = viewport.with_icon(std::sync::Arc::new(egui::IconData::default()));
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "FrameCut crash",
        options,
        Box::new(move |cc| {
            crate::winicon::apply(cc);
            crate::winframe::apply(cc);
            theme::apply(&cc.egui_ctx);
            theme::set_accent(&cc.egui_ctx, accent, timeline_only);
            Ok(Box::new(CrashWindow {
                text,
                copied: false,
            }))
        }),
    )
}

struct CrashWindow {
    text: String,
    copied: bool,
}

/// The window of a crash: its margin, the room between its buttons, its
/// height and the least width (the buttons may need more).
const WINDOW_PAD: f32 = theme::PAD;
const BUTTON_GAP: f32 = 10.0;
const WINDOW_H: f32 = 250.0;
const WINDOW_MIN_W: f32 = 500.0;

/// «Скопировать отчёт», «Открыть папку журналов» and «Закрыть», each as wide
/// as its label needs.
fn button_widths(fonts: &mut FontsView<'_>) -> [f32; 3] {
    let mut width = |label: &str, size: f32, sides: f32| {
        let font = theme::semibold(size);
        let galley = fonts.layout_no_wrap(label.to_string(), font, TEXT);
        (galley.size().x + sides).ceil()
    };
    [
        width(t("report.copy"), theme::SIZE_BUTTON, 40.0),
        width(t("report.open_logs"), theme::SIZE_BODY, 32.0),
        width(t("crash.close"), theme::SIZE_BODY, 32.0),
    ]
}

/// Wide enough for the three buttons in one row.
fn window_width(buttons: [f32; 3]) -> f32 {
    let row = buttons.iter().sum::<f32>() + 2.0 * BUTTON_GAP;
    (row + 2.0 * WINDOW_PAD).ceil().max(WINDOW_MIN_W)
}

impl eframe::App for CrashWindow {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl CrashWindow {
    fn draw(&mut self, ui: &mut egui::Ui) {
        let [copy_w, logs_w, close_w] = ui.fonts_mut(button_widths);
        let size = |w: f32| vec2(w, widgets::BUTTON_H);
        let frame = egui::Frame::new()
            .fill(BG)
            .inner_margin(Margin::same(WINDOW_PAD as i8));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = theme::GAP_MARK;
            widgets::text(
                ui,
                t("crash.title"),
                theme::semibold(theme::SIZE_TITLE),
                TEXT,
            );
            widgets::text(ui, t("crash.body"), theme::font(theme::SIZE_BODY), MUTED);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                // As high as the buttons, else they would hang under the margin.
                let row = vec2(ui.available_width(), widgets::BUTTON_H);
                ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = BUTTON_GAP;
                    let copy = widgets::primary_button(
                        ui,
                        t("report.copy"),
                        size(copy_w),
                        !self.text.is_empty(),
                    )
                    .on_hover_text(t("report.copy_hint"));
                    if copy.clicked() {
                        ui.ctx().copy_text(self.text.clone());
                        self.copied = true;
                    }
                    let logs = t("report.open_logs");
                    if widgets::secondary_button_sized(ui, logs, Some(size(logs_w)))
                        .on_hover_text(t("report.open_logs_hint"))
                        .clicked()
                    {
                        open_logs();
                    }
                    let close = t("crash.close");
                    if widgets::secondary_button_sized(ui, close, Some(size(close_w))).clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                if self.copied {
                    widgets::text(ui, t("report.copied"), theme::font(theme::SIZE_BODY), MUTED);
                }
            });
        });
    }
}

/// «Скопировать отчёт» of an export's failure or of «О программе».
pub fn report_text(problem: Option<String>) -> String {
    report::text(&report::facts(problem))
}

/// Opens `%APPDATA%\FrameCut\logs` in Explorer.
pub fn open_logs() {
    let Some(dir) = applog::dir() else { return };
    let _ = std::fs::create_dir_all(&dir);
    if let Err(e) = process::open_with_default_app(&dir) {
        applog::warn(format_args!("could not open {}: {e}", dir.display()));
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Rect, Shape};
    use framecut_core::i18n::{self, Lang};

    use super::*;

    /// The three buttons in one row between the margins, their labels inside
    /// them, the words above not cut, at each scale.
    #[test]
    fn the_window_is_as_wide_as_its_buttons_need() {
        for (lang, scale) in Lang::ALL
            .into_iter()
            .flat_map(|l| [0.9, 1.0, 1.25].map(|s| (l, s)))
        {
            i18n::scoped(lang, || {
                let about = format!("{lang:?} {scale}");
                let mut fonts = theme::measuring_fonts();
                let widths = button_widths(&mut fonts.with_pixels_per_point(1.0));
                let size = vec2(window_width(widths), WINDOW_H);
                let ctx = egui::Context::default();
                theme::apply(&ctx);
                let mut window = CrashWindow {
                    text: "report".into(),
                    copied: true,
                };
                let input = || {
                    let mut input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    };
                    let root = input.viewports.entry(egui::ViewportId::ROOT);
                    root.or_default().native_pixels_per_point = Some(scale);
                    input
                };
                let mut draw = || {
                    let mut out = ctx.run_ui(input(), |ui| window.draw(ui));
                    out.textures_delta.clear();
                    out
                };
                draw();
                let out = draw();
                let place = Rect::from_min_size(egui::Pos2::ZERO, size).shrink(WINDOW_PAD - 1.0);
                let (mut buttons, mut texts) = (Vec::new(), Vec::new());
                for s in &out.shapes {
                    match &s.shape {
                        Shape::Rect(r) if (r.rect.height() - widgets::BUTTON_H).abs() < 1.0 => {
                            buttons.push(r.rect);
                        }
                        Shape::Text(t) => texts.push(t.visual_bounding_rect()),
                        _ => {}
                    }
                }
                buttons.sort_by(|a, b| a.left().total_cmp(&b.left()));
                assert_eq!(buttons.len(), 3, "{about}: {buttons:?}");
                assert_eq!(texts.len(), 6, "{about}: {texts:?}");
                for r in buttons.iter().chain(&texts) {
                    assert!(place.contains_rect(*r), "{about}: {r} {place}");
                }
                for pair in buttons.windows(2) {
                    assert!(pair[1].left() - pair[0].right() > 8.0, "{about}: {pair:?}");
                }
                for t in &texts {
                    let on = buttons.iter().filter(|b| b.intersects(*t));
                    assert!(on.clone().all(|b| b.contains_rect(*t)), "{about}: {t}");
                }
            });
        }
    }
}
