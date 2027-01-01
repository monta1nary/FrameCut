//! The file panel: a folder's videos, to open with a click or by dragging them
//! onto the picture.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Role, Sense, Ui, WidgetInfo,
};
use framecut_core::browse::{self, Entry, Problem};
use framecut_core::i18n::t;
use framecut_core::listthumbs::Size;
use framecut_core::tr;

use crate::anim;
use crate::icons::{self, Icon};
use crate::listthumbs::{self, ListThumbs, Shown};
use crate::theme::{self, MUTED, TEXT};
use crate::watch::Watch;
use crate::widgets::{self, MenuItem};

/// A file's row and a folder's.
pub const FILE_ROW_H: f32 = 60.0;
const DIR_ROW_H: f32 = 30.0;
/// The same in a compact list.
const FILE_ROW_H_COMPACT: f32 = 44.0;
const DIR_ROW_H_COMPACT: f32 = 26.0;
const THUMB_COMPACT: egui::Vec2 = egui::vec2(48.0, 27.0);
const ROW_GAP: f32 = 2.0;
/// The highlight of a row stops this far from the panel's edges.
const ROW_INSET: f32 = 12.0;
/// A file's thumbnail in its row.
pub const THUMB: egui::Vec2 = egui::vec2(64.0, 36.0);

/// The folder is read again this often (in the background), so new
/// recordings and exports appear.
const RESCAN: Duration = Duration::from_secs(2);

/// The row of folders over the list: how high it is, the room left and right
/// of a name within its plate, and the place of the chevron between two.
const CRUMB_H: f32 = 24.0;
const CRUMB_PAD: f32 = 4.0;
const CRUMB_GAP: f32 = 10.0;

/// A folder's entries, or why it could not be read.
type Listing = Result<Vec<Entry>, Problem>;

/// What is in `dir`; the drives for `None`.
fn list(dir: &Option<PathBuf>) -> Listing {
    match dir {
        None => Ok(browse::roots()
            .into_iter()
            .map(|path| Entry {
                name: path.display().to_string(),
                path,
                is_dir: true,
                size: 0,
                modified: None,
            })
            .collect()),
        Some(dir) => browse::list(dir).map_err(|e| Problem::of(&e)),
    }
}

/// The folder for the performance log.
fn shown_dir(dir: &Option<PathBuf>) -> String {
    dir.as_ref()
        .map_or_else(|| "(drives)".to_string(), |d| d.display().to_string())
}

/// What a dragged row carries.
pub struct DraggedVideo(pub PathBuf);

/// What the user asked for in the panel.
pub enum Action {
    Open(PathBuf),
    /// Put the file on the clipboard (from a row's context menu).
    Copy(PathBuf),
    /// «Конвертировать в MP4» (from a row's context menu).
    Remux(PathBuf),
    /// «Переименовать»: ask for the new name.
    Rename(PathBuf),
    /// «В корзину»: ask whether it is to go.
    Trash(PathBuf),
}

pub struct Browser {
    /// `None` lists the drives.
    dir: Option<PathBuf>,
    entries: Vec<Entry>,
    error: Option<Problem>,
    /// The folder was read since it was chosen.
    listed: bool,
    /// It is read again with its rows left in place (see [`Self::reread`]).
    keep_rows: bool,
    /// The first reading of a newly chosen folder, in the background: a slow
    /// or network folder does not hold up the window. The number tells the
    /// folders apart, so a reading of one left meanwhile is dropped.
    reading: Option<(u64, std::sync::mpsc::Receiver<Listing>)>,
    readings: u64,
    watch: Option<Watch<Option<PathBuf>, Listing>>,
    filter: String,
    /// The drives for the computer's menu: read in the background before it
    /// is opened first, and again each time it is.
    drives: Vec<PathBuf>,
    drives_rx: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    drives_asked: bool,
    /// Lower rows and smaller thumbnails (Settings → Appearance).
    pub compact: bool,
    /// A thumbnail and length for each video; without them nothing is decoded.
    pub thumbs: bool,
}

impl Browser {
    pub fn new(dir: Option<PathBuf>) -> Self {
        let dir = dir.filter(|d| d.is_dir()).or_else(browse::default_dir);
        Self {
            dir,
            entries: Vec::new(),
            error: None,
            listed: false,
            keep_rows: false,
            reading: None,
            readings: 0,
            watch: None,
            filter: String::new(),
            drives: Vec::new(),
            drives_rx: None,
            drives_asked: false,
            compact: false,
            thumbs: true,
        }
    }

    /// `n` videos instead of what is in the folder.
    #[cfg(test)]
    pub fn fill(&mut self, n: usize) {
        self.entries = (0..n)
            .map(|k| Entry {
                path: format!("no such folder/{k}.mp4").into(),
                name: format!("{k}.mp4"),
                is_dir: false,
                size: 1,
                modified: None,
            })
            .collect();
    }

    /// The folder's list is on its way.
    #[cfg(test)]
    pub fn loading(&self) -> bool {
        self.reading.is_some()
    }

    /// The drives in the computer's menu.
    #[cfg(test)]
    pub fn drives(&self) -> &[PathBuf] {
        &self.drives
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub fn go(&mut self, dir: Option<PathBuf>) {
        if self.dir != dir {
            self.dir = dir;
            self.filter.clear();
            self.listed = false;
            self.keep_rows = false;
        }
    }

    /// Reads the folder again now, its rows staying until then.
    pub fn reread(&mut self) {
        self.keep_rows = true;
        self.listed = false;
    }

    /// `from` is called `to` now: its row says so at once.
    pub fn renamed(&mut self, from: &Path, to: &Path) {
        for e in self.entries.iter_mut().filter(|e| e.path == from) {
            e.path = to.to_path_buf();
            if let Some(name) = to.file_name() {
                e.name = name.to_string_lossy().into_owned();
            }
        }
        self.reread();
    }

    /// `path` is gone: so is its row, at once.
    pub fn removed(&mut self, path: &Path) {
        self.entries.retain(|e| e.path != path);
        self.reread();
    }

    /// The folder's files: read when the folder changes, then watched in the
    /// background; the window wakes only when something came or went.
    fn rescan(&mut self, ctx: &egui::Context) {
        if !self.listed {
            self.listed = true;
            self.readings += 1;
            let (tx, rx) = std::sync::mpsc::channel();
            let (dir, ctx2) = (self.dir.clone(), ctx.clone());
            let started = std::time::Instant::now();
            crate::perf::log(format_args!("open: file_list_started {}", shown_dir(&dir)));
            let _ = std::thread::Builder::new()
                .name("folder".into())
                .spawn(move || {
                    let listing = list(&dir);
                    crate::perf::log(format_args!(
                        "open: file_list_ready in {:.0} ms, {} entries",
                        started.elapsed().as_secs_f64() * 1000.0,
                        listing.as_ref().map_or(0, Vec::len)
                    ));
                    let _ = tx.send(listing);
                    ctx2.request_repaint();
                });
            self.reading = Some((self.readings, rx));
            // The old folder's rows go at once; the new ones come shortly.
            if !std::mem::take(&mut self.keep_rows) {
                self.entries.clear();
                self.error = None;
            }
        }
        if let Some((n, rx)) = &self.reading {
            match rx.try_recv() {
                Ok(listing) if *n == self.readings => {
                    self.reading = None;
                    self.show(listing.clone());
                    match &self.watch {
                        Some(watch) => watch.set(self.dir.clone(), listing),
                        None => {
                            self.watch =
                                Some(Watch::new(ctx, RESCAN, self.dir.clone(), listing, list));
                        }
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                _ => self.reading = None,
            }
            return;
        }
        if let Some(listing) = self.watch.as_ref().and_then(Watch::take) {
            self.show(listing);
        }
    }

    fn show(&mut self, listing: Listing) {
        match listing {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(e);
            }
        }
    }

    /// Reads the drives in the background; the ones known stay until then.
    fn read_drives(&mut self, ctx: &egui::Context) {
        self.drives_asked = true;
        if self.drives_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new()
            .name("drives".into())
            .spawn(move || {
                let _ = tx.send(browse::roots());
                ctx.request_repaint();
            });
        self.drives_rx = started.is_ok().then_some(rx);
    }

    fn poll_drives(&mut self, ctx: &egui::Context) {
        if !self.drives_asked {
            self.read_drives(ctx);
        }
        if let Some(rx) = &self.drives_rx {
            match rx.try_recv() {
                Ok(drives) => {
                    self.drives = drives;
                    self.drives_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.drives_rx = None,
            }
        }
    }

    /// The computer with its menu, and the folders of the path, each to open:
    /// the drive, as many of the last folders as there is room for, the
    /// current one. A drag of the panel changes how many.
    fn path_row(&mut self, ui: &mut Ui, export_dir: Option<&Path>) {
        self.poll_drives(ui.ctx());
        let (row, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), CRUMB_H), Sense::hover());
        // The icon itself, not its plate, is in line with the text below.
        let side = (CRUMB_H - icons::SIZE) / 2.0;
        let place =
            egui::Rect::from_min_size(row.min - egui::vec2(side, 0.0), egui::Vec2::splat(CRUMB_H));
        let computer = self.computer(ui, place);
        let mut go = self.computer_menu(ui, &computer, export_dir);

        let left = place.right();
        // The last plate may reach past the content, its name may not.
        let room = row.right() + CRUMB_PAD - left;
        let font = theme::font(theme::SIZE_BODY);
        let crumbs = self.dir.as_deref().map(browse::crumbs).unwrap_or_default();
        if crumbs.is_empty() {
            // All the drives, listed below.
            let name = widgets::fit_end(ui, t("browser.drives"), &font, room - 2.0 * CRUMB_PAD);
            let at = egui::pos2(left + CRUMB_PAD, row.center().y);
            ui.painter()
                .text(at, Align2::LEFT_CENTER, name, font.clone(), TEXT);
        }
        let widths: Vec<f32> = crumbs
            .iter()
            .map(|c| {
                let name = ui
                    .painter()
                    .layout_no_wrap(c.name.clone(), font.clone(), TEXT);
                (name.size().x + 2.0 * CRUMB_PAD).ceil()
            })
            .collect();
        let fit = browse::fit_crumbs(&widths, CRUMB_GAP, room);
        let current = crumbs.len().saturating_sub(1);
        let mut x = left;
        for (k, crumb) in crumbs.iter().enumerate() {
            if k > 0 && k < fit.from {
                continue;
            }
            if k > 0 {
                icons::paint(
                    ui.painter(),
                    Icon::ChevronRight,
                    egui::pos2(x + CRUMB_GAP / 2.0, row.center().y),
                    CRUMB_GAP,
                    theme::DIM,
                );
                x += CRUMB_GAP;
            }
            let width = match k {
                0 => fit.first,
                k if k == current => fit.last,
                k => widths[k],
            };
            let rect =
                egui::Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(width, CRUMB_H));
            x += width;
            let name = if width < widths[k] {
                widgets::fit_end(ui, &crumb.name, &font, width - 2.0 * CRUMB_PAD)
            } else {
                crumb.name.clone()
            };
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("crumb", &crumb.path)),
                Sense::click(),
            );
            resp.widget_info(|| WidgetInfo::labeled(Role::Link, true, &crumb.name));
            let lit = plate(ui, &resp, rect);
            let color = if k == current {
                TEXT
            } else {
                anim::mix(MUTED, TEXT, lit)
            };
            ui.painter().text(
                egui::pos2(rect.left() + CRUMB_PAD, rect.center().y),
                Align2::LEFT_CENTER,
                name,
                font.clone(),
                color,
            );
            if resp
                .on_hover_text(crumb.path.display().to_string())
                .clicked()
            {
                go = Some(crumb.path.clone());
            }
        }
        if let Some(dir) = go {
            if self.dir.as_ref() == Some(&dir) {
                self.reread();
            } else {
                self.go(Some(dir));
            }
        }
    }

    /// The computer's icon, the button of its menu.
    fn computer(&self, ui: &mut Ui, rect: egui::Rect) -> egui::Response {
        let resp = ui.interact(rect, ui.scope_id().with("computer"), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, t("browser.places")));
        let lit = plate(ui, &resp, rect);
        icons::paint(
            ui.painter(),
            Icon::Computer,
            rect.center(),
            icons::SIZE,
            anim::mix(MUTED, TEXT, lit),
        );
        resp.on_hover_text(t("browser.places"))
    }

    /// «Видео», «Нарезки», the drives. Returns the folder chosen.
    fn computer_menu(
        &mut self,
        ui: &Ui,
        computer: &egui::Response,
        export_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        if computer.clicked() {
            self.read_drives(ui.ctx());
        }
        let mut chosen = None;
        egui::Popup::menu(computer)
            .gap(theme::GAP_TIGHT)
            .show(|ui| {
                let mut item = |ui: &mut Ui, label: &str, dir: &Path| {
                    let button = ui.button(label);
                    if button.on_hover_text(dir.display().to_string()).clicked() {
                        chosen = Some(dir.to_path_buf());
                    }
                };
                if let Some(videos) = browse::default_dir() {
                    item(ui, t("browser.videos"), &videos);
                }
                if let Some(export) = export_dir {
                    item(ui, t("browser.cuts"), export);
                }
                ui.separator();
                // As many as letters there are: they scroll in a low window.
                let room = (ui.ctx().content_rect().height() * 0.5).max(120.0);
                egui::ScrollArea::vertical()
                    .max_height(room)
                    .show(ui, |ui| {
                        for drive in &self.drives {
                            for root in browse::crumbs(drive) {
                                item(ui, &root.name, drive);
                            }
                        }
                    });
            });
        chosen
    }

    /// Draws the list of files down to `room_below` above the bottom of the
    /// space. `in_work`: whether a file is being exported or converted, so
    /// that it is not renamed or removed (asked for a row whose menu is open).
    /// Returns what to do with a video that was clicked.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        thumbs: &mut ListThumbs,
        current: Option<&Path>,
        export_dir: Option<&Path>,
        can_open: bool,
        in_work: &dyn Fn(&Path) -> bool,
        room_below: f32,
    ) -> Option<Action> {
        self.rescan(ui.ctx());
        let mut open = None;

        ui.horizontal(|ui| {
            widgets::text(
                ui,
                t("browser.title"),
                theme::semibold(theme::SIZE_BODY),
                TEXT,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::link_sized(ui, t("browser.folder"), theme::SIZE_CAPTION)
                    .on_hover_text(t("browser.folder_hint"))
                    .clicked()
                {
                    let mut dialog = rfd::FileDialog::new().set_title(t("browser.folder_dialog"));
                    if let Some(dir) = &self.dir {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(dir) = dialog.pick_folder() {
                        self.go(Some(dir));
                    }
                }
            });
        });
        self.path_row(ui, export_dir);
        let width = ui.available_width();
        widgets::text_field(
            ui,
            &mut self.filter,
            width,
            widgets::Field {
                hint: t("browser.search"),
                ..widgets::Field::default()
            },
        );
        ui.add_space(theme::GAP_TIGHT);

        let filter = self.filter.to_lowercase();
        let now = SystemTime::now();
        let mut go = None;
        // The highlight of a row reaches 12 from the panel's edges, past the
        // content's margins (and under the scroll bar's column).
        let content_x = ui.max_rect().x_range();
        let plaque_x = egui::Rangef::new(
            content_x.min - (theme::PAD_SIDE - ROW_INSET),
            content_x.max + (theme::PAD_SIDE - ROW_INSET),
        );
        let list_height = ui.available_height() - room_below;
        let area = egui::ScrollArea::vertical()
            .max_height(list_height.max(60.0))
            .auto_shrink([false, true]);
        widgets::scroll_area(ui, "files", area, theme::SIDE, |ui, width| {
            ui.spacing_mut().item_spacing.y = ROW_GAP;
            if let Some(err) = &self.error {
                widgets::text(ui, err.text(), theme::font(theme::SIZE_CAPTION), TEXT);
            }
            // Wider than the content: `with_clip_rect` could only narrow it.
            let mut painter = ui.painter().clone();
            painter.set_clip_rect(egui::Rect::from_x_y_ranges(
                plaque_x,
                ui.clip_rect().y_range(),
            ));
            let mut any_video = false;
            for e in self
                .entries
                .iter()
                .filter(|e| filter.is_empty() || e.name.to_lowercase().contains(&filter))
            {
                any_video |= !e.is_dir;
                let height = match (e.is_dir, self.compact) {
                    (true, false) => DIR_ROW_H,
                    (true, true) => DIR_ROW_H_COMPACT,
                    (false, false) => FILE_ROW_H,
                    (false, true) => FILE_ROW_H_COMPACT,
                };
                // Rows off screen take their room and nothing more: no
                // drawing, no thumbnail, whatever the length of the list.
                let rect = ui.allocate_space(egui::vec2(width, height)).1;
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let resp = ui.interact(
                    rect,
                    ui.scope_id().with(("file-row", &e.path)),
                    Sense::click_and_drag(),
                );
                let selected = current == Some(e.path.as_path());
                let plaque = egui::Rect::from_x_y_ranges(plaque_x, rect.y_range());
                let lit = anim::hover(ui.ctx(), resp.id, resp.hovered() && !selected);
                if selected {
                    painter.rect_filled(plaque, CornerRadius::same(theme::R), theme::ROW_SEL);
                } else if lit > 0.0 {
                    painter.rect_filled(
                        plaque,
                        CornerRadius::same(theme::R),
                        theme::TRACK.gamma_multiply(lit),
                    );
                }
                if e.is_dir {
                    let name = format!("{}\\", e.name.trim_end_matches('\\'));
                    let shown =
                        widgets::fit_end(ui, &name, &theme::font(theme::SIZE_BODY), rect.width());
                    painter.text(
                        rect.left_center(),
                        Align2::LEFT_CENTER,
                        shown,
                        theme::font(theme::SIZE_BODY),
                        anim::mix(MUTED, TEXT, lit),
                    );
                    if resp.clicked() {
                        go = Some(e.path.clone());
                    }
                    continue;
                }
                let size = if self.compact { THUMB_COMPACT } else { THUMB };
                let (duration, text_x) = if self.thumbs {
                    let thumb = thumbs.get(&listthumbs::Key::new(
                        &e.path,
                        e.size,
                        e.modified,
                        Size::List,
                    ));
                    let pic = egui::Rect::from_min_size(
                        egui::pos2(rect.left(), rect.center().y - size.y / 2.0),
                        size,
                    );
                    paint_thumb(&painter, theme::snap(ui.ctx(), pic), thumb, 4);
                    (thumb.duration, pic.right() + 12.0)
                } else {
                    (None, rect.left())
                };
                let room = (rect.right() - text_x).max(0.0);
                let name_font = if selected {
                    theme::semibold(theme::SIZE_BODY)
                } else {
                    theme::font(theme::SIZE_BODY)
                };
                let name = widgets::fit_end(ui, &e.name, &name_font, room);
                let age = e
                    .modified
                    .and_then(|m| now.duration_since(m).ok())
                    .map(browse::age_text)
                    .unwrap_or_default();
                let mut meta = vec![browse::size_text(e.size)];
                if let Some(d) = duration {
                    meta.insert(0, browse::duration_text(d));
                }
                if !age.is_empty() {
                    meta.push(age);
                }
                let meta = widgets::fit_end(
                    ui,
                    &meta.join(" · "),
                    &theme::font(theme::SIZE_CAPTION),
                    room,
                );
                let cy = rect.center().y;
                painter.text(
                    egui::pos2(text_x, cy - 1.0),
                    Align2::LEFT_BOTTOM,
                    name,
                    name_font,
                    if selected {
                        TEXT
                    } else {
                        anim::mix(theme::TEXT_SOFT, TEXT, lit)
                    },
                );
                painter.text(
                    egui::pos2(text_x, cy + 2.0),
                    Align2::LEFT_TOP,
                    meta,
                    theme::font(theme::SIZE_CAPTION),
                    MUTED,
                );

                resp.context_menu(|ui| {
                    let open_it = MenuItem::new(Icon::Film, t("common.open"));
                    if ui.add_enabled(can_open, open_it).clicked() {
                        open = Some(Action::Open(e.path.clone()));
                    }
                    if ui
                        .add(MenuItem::new(Icon::Copy, t("browser.copy_file")))
                        .on_hover_text(t("browser.copy_file_hint"))
                        .clicked()
                    {
                        open = Some(Action::Copy(e.path.clone()));
                    }
                    if framecut_core::remux::offered_for(&e.path)
                        && ui
                            .add(MenuItem::new(Icon::Convert, t("menu.remux")))
                            .on_hover_text(t("remux.hint"))
                            .clicked()
                    {
                        open = Some(Action::Remux(e.path.clone()));
                    }
                    let show = MenuItem::new(Icon::Folder, t("common.show_in_explorer"));
                    if ui.add(show).clicked() {
                        let _ = framecut_core::process::reveal_in_file_manager(&e.path);
                    }
                    let free = !in_work(&e.path);
                    let item = |ui: &mut Ui, item: MenuItem| {
                        ui.add_enabled(free, item)
                            .on_disabled_hover_text(t("browser.in_work"))
                            .clicked()
                    };
                    if item(ui, MenuItem::new(Icon::Pencil, t("browser.rename"))) {
                        open = Some(Action::Rename(e.path.clone()));
                    }
                    ui.separator();
                    if item(ui, MenuItem::new(Icon::Bin, t("trash.to_bin")).danger()) {
                        open = Some(Action::Trash(e.path.clone()));
                    }
                });
                if can_open {
                    resp.dnd_set_drag_payload(DraggedVideo(e.path.clone()));
                }
                let resp = resp.on_hover_text(tr!("browser.row_hint", name = e.name));
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if can_open && resp.clicked() && !selected {
                    open = Some(Action::Open(e.path.clone()));
                }
            }
            if self.dir.is_some() && !any_video && self.error.is_none() {
                ui.add_space(theme::GAP);
                widgets::text(
                    ui,
                    if self.reading.is_some() {
                        t("browser.reading")
                    } else if filter.is_empty() {
                        t("browser.no_videos")
                    } else {
                        t("common.nothing_found")
                    },
                    theme::font(theme::SIZE_CAPTION),
                    MUTED,
                );
            }
        });
        if let Some(dir) = go {
            self.go(Some(dir));
        }
        open
    }
}

/// Under a folder of the path, or the computer: a light plate with the mouse
/// over it, a ring with the keyboard on it. Returns how lit it is.
fn plate(ui: &Ui, resp: &egui::Response, rect: egui::Rect) -> f32 {
    let lit = anim::hover(ui.ctx(), resp.id, resp.hovered());
    if lit > 0.0 {
        ui.painter().rect_filled(
            theme::snap(ui.ctx(), rect),
            CornerRadius::same(theme::R_BUTTON),
            theme::HOVER.gamma_multiply(lit),
        );
    }
    widgets::focus_ring(ui, resp, rect.shrink(1.0), theme::R_BUTTON);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    lit
}

/// A thumbnail in `rect` with its corners rounded by `radius`, or the
/// placeholder (a film on a quiet surface) while there is none; the length
/// in a dark badge at the bottom right.
pub fn paint_thumb(painter: &egui::Painter, rect: egui::Rect, thumb: Shown, radius: u8) {
    // The placeholder stays under a picture that is still coming in.
    if thumb.texture.is_none() || thumb.fade < 1.0 {
        painter.rect_filled(rect, CornerRadius::same(radius), theme::TRACK);
        let size = (rect.height() * 0.45).clamp(16.0, 28.0);
        icons::paint(painter, Icon::Film, rect.center(), size, theme::DIM);
    }
    if let Some(texture) = thumb.texture {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let tint = Color32::WHITE.gamma_multiply(thumb.fade);
        painter.add(
            egui::epaint::RectShape::filled(rect, CornerRadius::same(radius), tint)
                .with_texture(texture, uv),
        );
    }
    if let Some(d) = thumb.duration {
        let g = painter.layout_no_wrap(
            browse::duration_text(d),
            theme::font(theme::SIZE_CAPTION),
            TEXT,
        );
        let pad = egui::vec2(4.0, 1.0);
        let badge = egui::Rect::from_min_max(
            rect.right_bottom() - g.size() - 2.0 * pad - egui::vec2(4.0, 4.0),
            rect.right_bottom() - egui::vec2(4.0, 4.0),
        );
        painter.rect_filled(badge, CornerRadius::same(3), theme::BADGE);
        painter.galley(badge.min + pad, g, TEXT);
    }
}

/// While a row is dragged: its name next to the pointer.
pub fn paint_drag(ctx: &egui::Context) {
    let Some(dragged) = egui::DragAndDrop::payload::<DraggedVideo>(ctx) else {
        return;
    };
    let Some(pos) = ctx.pointer_latest_pos() else {
        return;
    };
    let name = dragged
        .0
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    egui::Area::new(egui::Id::unique("dragged-video"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos + egui::vec2(14.0, 10.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                widgets::text(ui, name, theme::font(theme::SIZE_BODY), TEXT);
            });
        });
}
