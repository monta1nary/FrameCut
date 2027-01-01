//! «Переименовать» and «В корзину» of the file list. Whatever of the program
//! reads the file lets go of it first (the player, the preview, the
//! thumbnails, the waves: ffmpeg does not let a file it reads be moved); the
//! rest is waited for in the background, a few seconds at most. The open
//! file goes on under its new name with its cut and playhead.

use eframe::egui::{Key, Modifiers, vec2};
use framecut_core::{rename, tr};

use super::dialog::{
    TrashAsk, TrashFrom, buttons, card_sized, file_line, fresh_field, main_button_if, select_all,
    title,
};
use super::*;

/// The window of «Переименовать».
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RenameAsk {
    pub path: PathBuf,
    /// The name being typed, without the extension.
    pub text: String,
    /// Just opened: the field takes the keyboard with its text selected.
    pub fresh: bool,
    /// Enter was pressed on a name that is not taken: the keyboard stays in
    /// the field.
    refocus: bool,
}

impl RenameAsk {
    fn new(path: PathBuf) -> Self {
        let text = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            path,
            text,
            fresh: true,
            refocus: false,
        }
    }
}

/// What is done to a file of the list.
#[derive(Debug, Clone, PartialEq)]
enum Work {
    Rename { from: PathBuf, to: PathBuf },
    Trash(PathBuf),
}

impl Work {
    fn path(&self) -> &Path {
        match self {
            Work::Rename { from, .. } => from,
            Work::Trash(path) => path,
        }
    }
}

/// A file being renamed or removed.
pub(super) struct FileWork {
    work: Work,
    /// The reason in words when it failed. For [`Work::Trash`] the file is
    /// only free by then.
    rx: mpsc::Receiver<Result<(), String>>,
    /// It is the open one, which has let go of it.
    open: bool,
    /// It was being opened.
    opening: bool,
}

impl FileWork {
    pub fn path(&self) -> &Path {
        self.work.path()
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The height of the line under the name in a window `width` wide inside,
/// whatever it says and in any language.
fn note_height(ui: &Ui, width: f32) -> f32 {
    let height = |text: String| {
        let font = theme::font(theme::SIZE_CAPTION);
        ui.painter().layout(text, font, MUTED, width).size().y
    };
    i18n::Lang::ALL
        .into_iter()
        .flat_map(|lang| {
            // The longest device name is four letters.
            let reserved = i18n::t_in(lang, "rename.reserved");
            [
                "rename.ext_stays",
                "rename.empty",
                "rename.bad_chars",
                "rename.too_long",
                "rename.taken",
            ]
            .map(|key| i18n::t_in(lang, key).to_string())
            .into_iter()
            .chain([i18n::fill(reserved, &[("name", &"COM8")])])
        })
        .map(height)
        .fold(0.0, f32::max)
}

fn is_same(a: &Path, b: &Path) -> bool {
    a == b || trash::same_written(a, b)
}

impl App {
    /// The files being exported, compressed or converted, or renamed or
    /// removed already: neither is offered for them.
    pub(super) fn files_in_work(&self) -> Vec<PathBuf> {
        let exported = matches!(self.export, ExportState::Running { .. })
            .then(|| self.doc.as_ref().map(|d| d.media.info.path.clone()))
            .flatten();
        let jobs = self
            .jobs
            .items
            .iter()
            .filter(|i| matches!(i.state, jobs::State::Waiting | jobs::State::Running(_)))
            .map(|i| i.path.clone());
        let here = self.file_work.iter().map(|w| w.work.path().to_path_buf());
        exported.into_iter().chain(jobs).chain(here).collect()
    }

    /// Whether `path` may be renamed or removed now; says why not.
    fn file_free(&mut self, path: &Path) -> bool {
        // One at a time: the next one is a click later.
        let free =
            self.file_work.is_none() && !self.files_in_work().iter().any(|p| is_same(p, path));
        if !free {
            self.notice = Some((t("browser.in_work").into(), false, Instant::now()));
        }
        free
    }

    /// The open file is let go of: nothing starts reading it again.
    pub(super) fn file_held(&self) -> bool {
        self.file_work.as_ref().is_some_and(|w| w.open)
    }

    /// Whether a window of the file list («Переименовать», «В корзину») asks.
    pub(super) fn list_asks(&self) -> bool {
        self.rename_ask.is_some()
            || self
                .trash_asks
                .front()
                .is_some_and(|a| a.from == TrashFrom::List)
    }

    /// «Переименовать» in the list's menu.
    pub(super) fn ask_rename(&mut self, path: PathBuf) {
        if self.file_free(&path) {
            self.rename_ask = Some(RenameAsk::new(path));
        }
    }

    /// «В корзину» in the list's menu: always asked, whatever is chosen for
    /// the sources of exports.
    pub(super) fn ask_trash(&mut self, path: PathBuf) {
        if !self.file_free(&path) {
            return;
        }
        if let Err(reason) = trash::bin_available(&path) {
            self.trash_failed(&path, &reason);
            self.browser.reread();
            return;
        }
        self.trash_asks.push_front(TrashAsk {
            size: std::fs::metadata(&path).map_or(0, |m| m.len()),
            source: path,
            from: TrashFrom::List,
        });
    }

    /// The name without its extension, all selected, and why it is not taken
    /// under it; «Переименовать» (Enter) and «Отмена» (Esc).
    pub(super) fn rename_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.rename_ask.take() else {
            return;
        };
        let ext = ask
            .path
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        let field_id = egui::Id::unique("rename-ask");
        let mut answer = None;
        card_sized(ctx, "rename", 480.0, |ui, w| {
            title(ui, t("rename.title"));
            file_line(ui, &name_of(&ask.path), &ask.path.display().to_string(), w);
            let check = |typed: &str| {
                rename::target(&ask.path, typed, |to| rename::is_taken(&ask.path, to))
            };
            // The edge says it in the same frame as the line below, but for
            // the frame of a key press.
            let wrong = check(&ask.text).is_err();
            let fresh = std::mem::take(&mut ask.fresh);
            if fresh {
                fresh_field(ui.ctx(), field_id);
            }
            widgets::text_field(
                ui,
                &mut ask.text,
                w,
                widgets::Field {
                    suffix: &ext,
                    focus: fresh || ask.refocus,
                    id: Some(field_id),
                    error: wrong,
                    ..widgets::Field::default()
                },
            );
            ask.refocus = false;
            if fresh {
                select_all(ui.ctx(), field_id, &ask.text);
            }
            let target = check(&ask.text);
            let (line, color) = match &target {
                Ok(_) => (t("rename.ext_stays").to_string(), MUTED),
                Err(bad) => (bad.text(), theme::WARN),
            };
            // As high as the longest of them: nothing under it moves.
            let room = vec2(w, note_height(ui, w));
            let (rect, _) = ui.allocate_exact_size(room, egui::Sense::hover());
            // Not a part of the layout: a shorter line would draw what follows up.
            let mut note = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            widgets::text(&mut note, line, theme::font(theme::SIZE_CAPTION), color);
            buttons(ui, w, |ui| {
                let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                let pressed = main_button_if(ui, t("browser.rename"), target.is_ok())
                    .on_hover_text("Enter")
                    .clicked();
                if pressed || enter {
                    match target {
                        Ok(to) => answer = Some(Some(to)),
                        Err(_) => ask.refocus = true,
                    }
                }
                if widgets::secondary_button(ui, t("common.cancel"))
                    .on_hover_text("Esc")
                    .clicked()
                {
                    answer = Some(None);
                }
            });
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                answer = Some(None);
            }
        });
        if ask.refocus {
            ctx.request_repaint();
        }
        match answer {
            None => self.rename_ask = Some(ask),
            Some(None) => {}
            // The name it has.
            Some(Some(to)) if to == ask.path => {}
            Some(Some(to)) => self.start_file_work(ctx, Work::Rename { from: ask.path, to }),
        }
    }

    /// «В корзину» was confirmed for a file of the list.
    pub(super) fn trash_from_list(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.start_file_work(ctx, Work::Trash(path));
    }

    fn start_file_work(&mut self, ctx: &egui::Context, work: Work) {
        let path = work.path().to_path_buf();
        // An export or a conversion may have begun while the window was up.
        if !self.file_free(&path) {
            return;
        }
        let open = self
            .doc
            .as_ref()
            .is_some_and(|d| is_same(&d.media.info.path, &path));
        if open {
            self.player.stop();
            self.stop_shuttle();
            if let Some(doc) = &mut self.doc {
                doc.resume = None;
                doc.media.release();
            }
        }
        let opening = self
            .opening
            .as_ref()
            .is_some_and(|o| is_same(&o.path, &path));
        if opening {
            // Its ffprobe is stopped.
            let _ = self.openings.next();
            self.openings.settle();
            self.opening = None;
        }
        self.list_thumbs.hold(&path);
        crate::hwdecode::let_go(&path);
        let (tx, rx) = mpsc::channel();
        let (task, ctx) = (work.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = match &task {
                Work::Rename { from, to } => rename::rename(from, to),
                Work::Trash(path) => rename::wait_free(path),
            };
            let _ = tx.send(result.map_err(|e| rename::reason(&e)));
            ctx.request_repaint();
        });
        self.file_work = Some(FileWork {
            work,
            rx,
            open,
            opening,
        });
    }

    pub(super) fn poll_file_work(&mut self, ctx: &egui::Context) {
        let Some(at) = &self.file_work else { return };
        let result = match at.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(t("error.background").to_string()),
        };
        let Some(FileWork {
            work,
            open,
            opening,
            ..
        }) = self.file_work.take()
        else {
            return;
        };
        self.list_thumbs.release();
        match work {
            Work::Rename { from, to } => {
                let now = match &result {
                    Ok(()) => &to,
                    Err(_) => &from,
                };
                if open {
                    self.read_again(ctx, now);
                }
                match result {
                    Ok(()) => {
                        applog::info(format_args!(
                            "renamed {} to {}",
                            from.display(),
                            to.display()
                        ));
                        self.file_renamed(ctx, &from, &to);
                    }
                    Err(reason) => {
                        applog::warn(format_args!(
                            "could not rename {} to {}: {reason}",
                            from.display(),
                            to.display()
                        ));
                        let text = tr!("rename.failed", name = name_of(&from), reason = reason);
                        self.notice = Some((text, false, Instant::now()));
                        self.browser.reread();
                    }
                }
                if opening {
                    let path = if to.is_file() { to } else { from };
                    self.open(ctx, path);
                }
            }
            Work::Trash(path) => match result.and_then(|()| trash::move_to_trash(&path)) {
                Ok(()) => {
                    applog::info(format_args!("moved to the bin: {}", path.display()));
                    self.file_gone(&path);
                    let text = tr!("trash.file_moved", name = name_of(&path));
                    self.notice = Some((text, true, Instant::now()));
                }
                Err(reason) => {
                    if open {
                        self.read_again(ctx, &path);
                    }
                    self.trash_failed(&path, &reason);
                    self.browser.reread();
                    if opening {
                        self.open(ctx, path);
                    }
                }
            },
        }
        ctx.request_repaint();
    }

    fn trash_failed(&mut self, path: &Path, reason: &str) {
        applog::warn(format_args!(
            "could not move {} to the bin: {reason}",
            path.display()
        ));
        let text = tr!("trash.file_failed", name = name_of(path), reason = reason);
        self.notice = Some((text, false, Instant::now()));
    }

    /// The open file, let go of before, is read again, now as `path`; the
    /// cut, the playhead, the tracks and the picture stay.
    fn read_again(&mut self, ctx: &egui::Context, path: &Path) {
        let limit = cache_limit(&self.config);
        let (Some(doc), Ok(tools)) = (&mut self.doc, &self.tools) else {
            return;
        };
        // What the disk cache has of it goes along to the new name.
        if doc.media.info.path != path
            && let (Some(root), Some(dir)) = (crate::cache_root(), &doc.media.cache_dir)
        {
            let _ = cache::follow_renamed(&root, dir, path);
        }
        let mut info = (*doc.media.info).clone();
        info.path = path.to_path_buf();
        let mut media = Media::new(tools, info, ctx, limit, Instant::now());
        media.take_over(&mut doc.media);
        doc.media = media;
        // Asked for while nothing answered.
        doc.requested = doc.shown;
        doc.settled.reset();
    }

    /// Everything that remembers `from` knows it as `to`.
    fn file_renamed(&mut self, ctx: &egui::Context, from: &Path, to: &Path) {
        let follow = |p: &mut PathBuf| {
            if is_same(p, from) {
                *p = to.to_path_buf();
            }
        };
        self.queue.iter_mut().for_each(follow);
        self.siblings.iter_mut().for_each(|s| follow(&mut s.path));
        self.config
            .recent
            .iter_mut()
            .for_each(|r| follow(&mut r.path));
        self.config.recent_outputs.iter_mut().for_each(follow);
        self.trash_asks
            .iter_mut()
            .for_each(|a| follow(&mut a.source));
        if let Some(kept) = self.kept.remove(from) {
            self.kept.insert(to.to_path_buf(), kept);
        }
        for item in &mut self.jobs.items {
            follow(&mut item.path);
            if let jobs::State::Done { path, .. } = &mut item.state {
                follow(path);
            }
        }
        if let Some(done) = &mut self.last_done {
            follow(&mut done.path);
        }
        if let Some(view) = &mut self.done_view {
            view.follow(&follow, self.last_done.as_ref());
        }
        self.list_thumbs.renamed(from, to);
        self.browser.renamed(from, to);
        if self.doc.is_some() {
            self.read_siblings_later(ctx);
        }
    }

    /// `path` went to the bin: when it was open, the window is empty; its
    /// card in «Недавние» then shows it gone.
    pub(super) fn file_gone(&mut self, path: &Path) {
        if self
            .doc
            .as_ref()
            .is_some_and(|d| trash::same_file(&d.media.info.path, path))
        {
            self.player.stop();
            self.stop_shuttle();
            self.doc = None;
        }
        self.queue.retain(|p| !trash::same_file(p, path));
        self.siblings.retain(|s| !is_same(&s.path, path));
        self.trash_asks.retain(|a| !is_same(&a.source, path));
        self.kept.remove(path);
        // The card about a finished file that is no more.
        if self
            .done_view
            .as_ref()
            .is_some_and(|v| is_same(&v.path, path))
        {
            self.done_view = None;
        }
        if self
            .last_done
            .as_ref()
            .is_some_and(|d| is_same(&d.path, path))
        {
            self.last_done = None;
        }
        if let Some(view) = &mut self.done_view
            && view.ask.as_ref().is_some_and(|a| is_same(&a.source, path))
        {
            view.ask = None;
        }
        self.browser.removed(path);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use framecut_core::i18n::{self, Lang};

    use super::super::uitest::Screen;
    use super::*;
    use eframe::egui::accesskit::Role;
    use eframe::egui::{Event, PointerButton};

    const SIZE: egui::Vec2 = vec2(1920.0, 1080.0);

    /// A window over a folder with two real files, the list shown.
    struct Folder {
        dir: tempfile::TempDir,
        s: Screen,
    }

    /// The cache on this computer is left as it was.
    impl Drop for Folder {
        fn drop(&mut self) {
            if let Some(doc) = self.s.app.doc.take()
                && let Some(cache) = doc.media.cache_dir.clone()
            {
                drop(doc);
                std::thread::sleep(Duration::from_millis(100));
                let _ = std::fs::remove_dir_all(cache);
            }
        }
    }

    impl Folder {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for name in ["матч.mp4", "финал.mp4"] {
                std::fs::write(dir.path().join(name), name).unwrap();
            }
            Self::of(dir)
        }

        fn of(dir: tempfile::TempDir) -> Self {
            let mut s = Screen::new(SIZE, Config::default());
            s.app.browser.go(Some(dir.path().to_path_buf()));
            let mut f = Self { dir, s };
            f.until("the list is read", |f| f.names().len() == 2);
            f
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        /// The files of the list, as it shows them.
        fn names(&self) -> Vec<String> {
            let texts = self.s.words();
            let mut names: Vec<String> = texts
                .into_iter()
                // Not the title over the picture.
                .filter(|(_, r)| self.s.app.browser_rect.is_some_and(|b| b.contains_rect(*r)))
                .map(|(t, _)| t)
                .filter(|t| t.ends_with(".mp4"))
                .collect();
            names.sort();
            names.dedup();
            names
        }

        fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
            let started = Instant::now();
            while !done(self) {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "{what}: {:?}",
                    self.s.words()
                );
                std::thread::sleep(Duration::from_millis(5));
                self.s.pass(Vec::new());
            }
            self.s.draw();
        }

        fn worked(&mut self) {
            self.until("the work ends", |f| f.s.app.file_work.is_none());
        }

        fn open(&mut self, name: &str) {
            self.s.open_video();
            let path = self.path(name);
            let doc = self.s.app.doc.as_mut().unwrap();
            let mut info = (*doc.media.info).clone();
            info.path = path;
            doc.media.info = Arc::new(info);
            self.s.app.browser.go(Some(self.dir.path().to_path_buf()));
            self.until("the list is read again", |f| f.names().len() >= 2);
        }

        fn menu(&mut self, name: &str) {
            let found = self.s.words().into_iter().find(|(t, _)| t == name);
            let (_, at) = found.unwrap_or_else(|| panic!("{name}: {:?}", self.s.words()));
            let at = at.center();
            self.s.pass(vec![Event::PointerMoved(at)]);
            for pressed in [true, false] {
                self.s.pass(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            self.s.draw();
        }

        /// The dialog's text of the name replaced: what was selected goes.
        fn typed(&mut self, name: &str) {
            self.s.pass(vec![Event::Text(name.into())]);
            self.s.draw();
        }

        fn shows(&self, text: &str) -> bool {
            self.s.words().iter().any(|(t, _)| t.contains(text))
        }
    }

    fn running(app: &mut App) -> mpsc::Sender<ExportMsg> {
        let (tx, rx) = mpsc::channel();
        app.export = ExportState::Running {
            cancel: CancelToken::new(),
            rx,
            thread: std::thread::spawn(|| {}),
            stage: Stage::Preparing,
            climb: outcome::Climb::default(),
            file: String::new(),
            mode: app.encoding_mode(),
            started: Instant::now(),
            estimate: None,
        };
        tx
    }

    #[test]
    fn the_menu_has_both_items_in_their_places() {
        for lang in [Lang::Ru, Lang::En] {
            i18n::scoped(lang, || {
                let mut f = Folder::new();
                f.s.app.tools = Ok(framecut_core::FfTools {
                    ffmpeg: "no-such-ffmpeg".into(),
                    ffprobe: "no-such-ffprobe".into(),
                });
                f.s.draw();
                f.menu("матч.mp4");
                let labels = [
                    t("common.open"),
                    t("browser.copy_file"),
                    t("common.show_in_explorer"),
                    t("browser.rename"),
                    t("trash.to_bin"),
                ];
                // The menu's own column; the panel has a link of the same name.
                let x = f.s.one(Role::Button, t("browser.rename")).rect.left();
                let mut tops = Vec::new();
                for label in labels {
                    let at: Vec<_> =
                        f.s.all(Role::Button, label)
                            .into_iter()
                            .filter(|b| (b.rect.left() - x).abs() < 1.0)
                            .collect();
                    assert_eq!(at.len(), 1, "{label}");
                    assert!(at[0].enabled, "{label}");
                    tops.push(at[0].rect.top());
                }
                assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
                // The line before «В корзину».
                let step = tops[3] - tops[2];
                assert!(tops[4] - tops[3] > step + 3.0, "{tops:?}");
            });
        }
    }

    /// Every item has its icon at the left, muted, lighter under the mouse;
    /// «В корзину» is red with its icon; the texts start on one line and are
    /// whole at every scale, also when the file is at the window's bottom.
    #[test]
    fn the_menu_has_icons_in_line() {
        for lang in Lang::ALL {
            i18n::scoped(lang, || {
                for scale in [90, 100, 125, 150] {
                    let about = format!("{lang:?} {scale} %");
                    let dir = tempfile::tempdir().unwrap();
                    for name in ["матч.mp4", "финал.mp4", "запись.mkv"] {
                        std::fs::write(dir.path().join(name), name).unwrap();
                    }
                    let mut f = Folder::of(dir);
                    f.s.app.config.ui_scale = scale;
                    f.s.app.tools = Ok(framecut_core::FfTools {
                        ffmpeg: "no-such-ffmpeg".into(),
                        ffprobe: "no-such-ffprobe".into(),
                    });
                    // Wide enough for both panels at any scale.
                    f.s.resize(vec2(2100.0, 1080.0) * 100.0 / scale as f32);
                    f.s.draw();
                    f.menu("запись.mkv");
                    let window = f.s.context().content_rect();
                    let x = f.s.one(Role::Button, t("browser.rename")).rect.left();
                    let labels = [
                        t("common.open"),
                        t("browser.copy_file"),
                        t("menu.remux"),
                        t("common.show_in_explorer"),
                        t("browser.rename"),
                        t("trash.to_bin"),
                    ];
                    // The item, where its text starts, its icon.
                    let item = |f: &Folder, label: &str| {
                        let rect = (f.s.all(Role::Button, label).into_iter())
                            .map(|b| b.rect)
                            .find(|r| (r.left() - x).abs() < 1.0)
                            .unwrap_or_else(|| panic!("{about}: {label}"));
                        let text = (f.s.texts.iter())
                            .find(|t| t.0 == label && rect.contains(t.1.center()))
                            .unwrap_or_else(|| panic!("{about}: {label}"));
                        assert!(text.2.width() > text.1.width() - 1.0, "{about}: {label}");
                        assert!(rect.contains_rect(text.1), "{about}: {label}");
                        assert!(window.contains_rect(rect), "{about}: {label}");
                        (rect, text.1, f.s.icon_in(rect))
                    };
                    let all = labels.map(|label| item(&f, label));
                    for (k, (rect, text, (icon, color))) in all.iter().enumerate() {
                        let about = format!("{about}: {}", labels[k]);
                        // Letters start a little apart from their place.
                        assert!((text.left() - all[0].1.left()).abs() < 2.0, "{about}");
                        assert!(icon.right() + 8.0 <= text.left(), "{about}");
                        assert!(
                            (icon.center().x - rect.left() - 10.0).abs() < 1.0,
                            "{about}"
                        );
                        assert!((icon.center().y - rect.center().y).abs() < 1.0, "{about}");
                        assert_eq!(rect.width(), all[0].0.width(), "{about}");
                        let want = if k == 5 { theme::CLIP } else { theme::MUTED };
                        assert_eq!(*color, want, "{about}");
                    }
                    // Under the mouse.
                    for (k, want) in [(1, theme::TEXT), (5, theme::CLIP)] {
                        f.s.point(all[k].0.center(), false);
                        assert_eq!(item(&f, labels[k]).2.1, want, "{about}");
                        assert_eq!(item(&f, labels[4]).2.1, theme::MUTED, "{about}");
                    }
                }
            });
        }
    }

    /// An item that cannot be used fades with its icon, red or not, and does
    /// not light up under the mouse.
    #[test]
    fn a_disabled_item_fades_with_its_icon() {
        let mut f = Folder::new();
        f.open("матч.mp4");
        let _tx = running(&mut f.s.app);
        f.s.draw();
        f.menu("матч.mp4");
        for (key, color) in [
            ("browser.rename", theme::MUTED),
            ("trash.to_bin", theme::CLIP),
        ] {
            let item = f.s.one(Role::Button, t(key));
            assert!(!item.enabled);
            f.s.point(item.rect.center(), false);
            let (_, seen) = f.s.icon_in(item.rect);
            assert_eq!(seen, color.gamma_multiply(0.45), "{key}");
        }
    }

    #[test]
    fn neither_is_offered_for_a_file_being_worked_on() {
        let off = |f: &Folder| {
            [t("browser.rename"), t("trash.to_bin")]
                .map(|label| !f.s.one(Role::Button, label).enabled)
        };
        let mut f = Folder::new();
        f.open("матч.mp4");
        let _tx = running(&mut f.s.app);
        f.s.draw();
        f.menu("матч.mp4");
        assert_eq!(off(&f), [true, true], "being exported");
        f.s.key(Key::Escape);
        f.s.draw();
        f.menu("финал.mp4");
        assert_eq!(off(&f), [false, false], "another file");
        // The bar goes on, and a window that is up already is not obeyed.
        assert!(matches!(f.s.app.export, ExportState::Running { .. }));
        let path = f.path("матч.mp4");
        f.s.app.ask_rename(path.clone());
        assert!(f.s.app.rename_ask.is_none());
        f.s.app.trash_from_list(&f.s.context(), path.clone());
        assert!(f.s.app.file_work.is_none() && path.is_file());

        // Waiting to be compressed or converted.
        let mut f = Folder::new();
        f.s.app.tools = Err(Vec::new());
        let path = f.path("финал.mp4");
        f.s.app.jobs.add_remux(std::slice::from_ref(&path));
        assert_eq!(f.s.app.files_in_work(), [path]);
        f.s.app.jobs.items[0].state = jobs::State::Cancelled;
        assert!(f.s.app.files_in_work().is_empty());
    }

    #[test]
    fn a_file_is_renamed_with_enter_and_esc_leaves_it() {
        let mut f = Folder::new();
        f.menu("матч.mp4");
        let item = f.s.one(Role::Button, t("browser.rename")).rect;
        f.s.click(item.center());
        assert_eq!(f.s.app.rename_ask.as_ref().unwrap().text, "матч");
        assert!(f.shows(t("rename.title")) && f.shows(t("rename.ext_stays")));
        f.s.key(Key::Escape);
        f.s.draw();
        assert!(f.s.app.rename_ask.is_none());
        assert!(f.path("матч.mp4").is_file());

        f.s.app.ask_rename(f.path("матч.mp4"));
        f.s.draw();
        // All of the name was selected.
        f.typed("полуфинал");
        assert_eq!(f.s.app.rename_ask.as_ref().unwrap().text, "полуфинал");
        f.s.key(Key::Enter);
        f.worked();
        assert!(f.s.app.rename_ask.is_none());
        assert_eq!(
            std::fs::read_to_string(f.path("полуфинал.mp4")).unwrap(),
            "матч.mp4"
        );
        assert!(!f.path("матч.mp4").exists());
        assert_eq!(f.names(), ["полуфинал.mp4", "финал.mp4"]);
        assert!(f.s.app.notice.is_none());
    }

    #[test]
    fn a_name_that_cannot_be_is_said_to_be_so_and_stays() {
        for lang in [Lang::Ru, Lang::En] {
            i18n::scoped(lang, || {
                let mut f = Folder::new();
                for (typed, why) in [
                    ("a?b", t("rename.bad_chars").to_string()),
                    ("nul", tr!("rename.reserved", name = "nul")),
                    (" ", t("rename.empty").to_string()),
                    ("ФИНАЛ", t("rename.taken").to_string()),
                ] {
                    // On a disk that tells the case of letters it is free.
                    if typed == "ФИНАЛ" && !f.path("ФИНАЛ.mp4").exists() {
                        continue;
                    }
                    f.s.app.ask_rename(f.path("матч.mp4"));
                    f.s.draw();
                    f.typed(typed);
                    assert!(f.shows(&why), "{typed}: {why}");
                    assert!(!f.s.one(Role::Button, t("browser.rename")).enabled);
                    f.s.key(Key::Enter);
                    f.s.draw();
                    let ask = f.s.app.rename_ask.as_ref();
                    assert_eq!(ask.unwrap().text, typed, "the window stays");
                    assert!(f.s.context().egui_wants_keyboard_input(), "{typed}");
                    f.s.key(Key::Escape);
                    f.s.draw();
                    assert!(f.s.app.rename_ask.is_none());
                }
                assert_eq!(f.names(), ["матч.mp4", "финал.mp4"]);
            });
        }
    }

    #[test]
    fn the_open_file_stays_open_under_its_new_name() {
        let mut f = Folder::new();
        f.open("матч.mp4");
        let from = f.path("матч.mp4");
        let app = &mut f.s.app;
        let doc = app.doc.as_mut().unwrap();
        (doc.sel, doc.cursor) = ((10.0, 25.0), 17.5);
        let kept = Kept::of(doc);
        app.config
            .remember_recent(config::RecentFile::of(&from, 60.0));
        app.queue.push_back(from.clone());
        app.ask_rename(from.clone());
        f.s.draw();
        f.typed("новый");
        f.s.key(Key::Enter);
        f.worked();
        let to = f.path("новый.mp4");
        assert!(to.is_file() && !from.exists());
        let app = &f.s.app;
        let doc = app.doc.as_ref().unwrap();
        assert_eq!(doc.media.info.path, to);
        assert_eq!(Kept::of(doc), kept);
        assert_eq!(app.config.recent[0].path, to);
        assert_eq!(app.queue, [to]);
        assert!(!app.file_held());
    }

    #[test]
    fn a_file_that_could_not_be_renamed_is_told_and_stays_open() {
        let mut f = Folder::new();
        f.open("матч.mp4");
        f.s.app.doc.as_mut().unwrap().sel = (10.0, 25.0);
        f.s.app.ask_rename(f.path("матч.mp4"));
        f.s.draw();
        f.typed("новый");
        // Gone between the window and Enter.
        std::fs::remove_file(f.path("матч.mp4")).unwrap();
        f.s.key(Key::Enter);
        f.worked();
        let (text, good, _) = f.s.app.notice.clone().unwrap();
        assert!(!good && text.contains("матч.mp4"), "{text}");
        assert!(text.contains(t("trash.no_file")), "{text}");
        let doc = f.s.app.doc.as_ref().unwrap();
        assert_eq!(doc.media.info.path, f.path("матч.mp4"));
        assert_eq!(doc.sel, (10.0, 25.0));
        f.until("the list is read again", |f| f.names() == ["финал.mp4"]);
    }

    #[test]
    fn a_file_of_the_list_is_always_asked_about() {
        for confirm in [true, false] {
            let mut f = Folder::new();
            f.s.app.config.trash_confirm = confirm;
            f.s.app.config.trash_source_after_export = !confirm;
            let before = f.s.app.config.clone();
            let ask = || TrashAsk {
                source: f.path("матч.mp4"),
                size: 5_000_000,
                from: TrashFrom::List,
            };
            f.s.app.trash_asks.push_front(ask());
            f.s.draw();
            assert!(f.shows(t("trash.ask_title_file")) && f.shows("матч.mp4"));
            assert!(!f.shows(t("trash.dont_ask")));
            // Shortcuts do nothing behind it.
            assert!(!f.s.app.action_allowed(Action::OpenFile));
            f.s.key(Key::Escape);
            f.s.draw();
            assert!(f.s.app.trash_asks.is_empty());
            assert!(f.path("матч.mp4").is_file());
            assert_eq!(f.s.app.config.trash_confirm, before.trash_confirm);
            assert_eq!(
                f.s.app.config.trash_source_after_export,
                before.trash_source_after_export
            );
            // Also while another file is exported; Esc does not stop that.
            f.open("финал.mp4");
            let _tx = running(&mut f.s.app);
            let source = f.path("матч.mp4");
            f.s.app.trash_asks.push_front(TrashAsk {
                source,
                size: 1,
                from: TrashFrom::List,
            });
            f.s.draw();
            assert!(f.shows(t("trash.ask_title_file")));
            f.s.key(Key::Escape);
            f.s.draw();
            assert!(f.s.app.trash_asks.is_empty());
            assert!(!f.s.app.cancel_confirm);
            let ExportState::Running { cancel, .. } = &f.s.app.export else {
                panic!("still exported");
            };
            assert!(!cancel.is_cancelled());
        }
    }

    #[test]
    fn a_file_gone_to_the_bin_leaves_an_empty_window() {
        let mut f = Folder::new();
        f.open("матч.mp4");
        let path = f.path("матч.mp4");
        f.s.app.queue.push_back(path.clone());
        std::fs::remove_file(&path).unwrap();
        f.s.app.file_gone(&path);
        f.s.draw();
        assert!(f.s.app.doc.is_none() && f.s.app.queue.is_empty());
        f.until("the row goes", |f| f.names() == ["финал.mp4"]);
        // It cannot go there twice: told, not asked.
        f.s.app.ask_trash(path);
        assert!(f.s.app.trash_asks.is_empty());
        assert!(!f.s.app.notice.as_ref().unwrap().1);
    }

    /// With everything reading the file at once: ffmpeg lets go of it in
    /// time, and goes on reading it under the new name.
    #[test]
    fn a_file_ffmpeg_is_reading_is_let_go_of() {
        let Ok(tools) = framecut_core::FfTools::locate() else {
            eprintln!("ffmpeg/ffprobe not found, skipping");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("матч.mp4");
        let source = "testsrc2=size=1280x720:rate=60:duration=60";
        let sound = "sine=frequency=440:duration=60";
        let made = process::command(&tools.ffmpeg, process::Priority::Normal)
            .args(["-v", "error", "-f", "lavfi", "-i", source])
            .args(["-f", "lavfi", "-i", sound])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
            .arg(&from)
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::write(dir.path().join("финал.mp4"), "x").unwrap();
        let mut f = Folder::of(dir);
        f.s.app.tools = Ok(tools);
        f.s.app.config.list_thumbs = true;
        f.s.app.list_thumbs = ListThumbs::new(None, 1 << 20);
        let ctx = f.s.context();
        f.s.app.open(&ctx, from.clone());
        f.until("it opens", |f| f.s.app.doc.is_some());
        f.until("its first picture", |f| {
            f.s.app.doc.as_ref().unwrap().shown.is_some()
        });
        let doc = f.s.app.doc.as_mut().unwrap();
        (doc.sel, doc.cursor) = ((10.0, 25.0), 17.5);
        for name in ["один.mp4", "два.mp4"] {
            // Playback is prepared and the file is read all over.
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(10));
                f.s.pass(Vec::new());
            }
            let started = Instant::now();
            let now = f.s.app.doc.as_ref().unwrap().media.info.path.clone();
            let to = f.path(name);
            let work = Work::Rename {
                from: now.clone(),
                to: to.clone(),
            };
            f.s.app.start_file_work(&ctx, work);
            f.worked();
            eprintln!("renamed in {:?}", started.elapsed());
            assert_eq!(f.s.app.notice.as_ref().map(|n| &n.0), None);
            assert!(to.is_file() && !now.exists());
            let doc = f.s.app.doc.as_mut().unwrap();
            assert_eq!(doc.media.info.path, to);
            assert_eq!((doc.sel, doc.cursor), ((10.0, 25.0), 17.5));
            // Another place: the picture comes from the renamed file.
            (doc.shown, doc.requested) = (None, None);
            doc.pictures.clear();
            f.until("a picture of it", |f| {
                f.s.app.doc.as_ref().unwrap().shown.is_some()
            });
        }
        // Free for the bin as well.
        let path = f.path("два.mp4");
        f.s.app.doc.as_ref().unwrap().media.release();
        f.s.app.player.stop();
        f.s.app.list_thumbs.hold(&path);
        assert!(rename::wait_free(&path).is_ok());
    }

    /// The card on the screen, if one is.
    fn card(s: &Screen) -> Option<egui::Rect> {
        let round = egui::CornerRadius::same(12);
        let window = s.context().content_rect();
        // The last one: over the rounded blocks of the window behind.
        s.rects
            .iter()
            .filter(|(r, c)| *c == round && (r.center().x - window.center().x).abs() < 1.0)
            .map(|(r, _)| *r)
            .next_back()
    }

    /// Where the words are that stay the same whatever is typed.
    fn fixed(s: &Screen) -> Vec<(String, egui::Rect)> {
        let labels = [
            t("rename.title"),
            "матч.mp4",
            t("browser.rename"),
            t("common.cancel"),
        ];
        let card = card(s).unwrap();
        s.words()
            .into_iter()
            .filter(|(text, r)| labels.contains(&text.as_str()) && card.contains_rect(*r))
            .collect()
    }

    /// From its first frame, while it fades in, while a name is typed and
    /// refused, and while the list behind it is read again.
    #[test]
    fn the_rename_window_does_not_move() {
        for (lang, scale, size) in [
            (Lang::Ru, 100, SIZE),
            (Lang::En, 125, vec2(1537.0, 865.0)),
            (Lang::Ru, 150, vec2(1281.0, 777.0)),
            // So narrow that the line under the name takes two.
            (Lang::Ru, 200, vec2(330.0, 500.0)),
        ] {
            i18n::scoped(lang, || {
                let mut f = Folder::new();
                f.s.app.config.animations = true;
                f.s.app.config.ui_scale = scale;
                f.s.resize(size);
                f.s.draw();
                let at = f.path("матч.mp4");
                // The second time egui remembers it from the first.
                for time in 1..=2 {
                    f.s.app.ask_rename(at.clone());
                    let mut place = None;
                    let mut heights = std::collections::HashSet::new();
                    let typed = ["", "", "", "a?b", "ФИНАЛ", "nul", " ", "ю", "матч"];
                    for (step, name) in typed.into_iter().enumerate() {
                        if !name.is_empty() {
                            f.s.app.rename_ask.as_mut().unwrap().text = name.into();
                        }
                        if step == 5 {
                            // Something behind it changes.
                            std::fs::write(f.path("ещё.mp4"), "x").unwrap();
                            f.s.app.browser.reread();
                        }
                        for frame in 0..6 {
                            let events = match (step, frame) {
                                (7, 0..4) => vec![Event::Text("ю".repeat(40))],
                                _ => Vec::new(),
                            };
                            f.s.frame_after(1.0 / 60.0, events);
                            let about =
                                format!("{lang:?} {scale} % time {time} step {step} frame {frame}");
                            let card = card(&f.s).expect(&about);
                            let now = (card, fixed(&f.s));
                            assert_eq!(now.1.len(), 4, "{about}: {:?}", now.1);
                            let window = f.s.context().content_rect();
                            let off = (card.center() - window.center()).abs();
                            assert!(off.max_elem() <= 1.0, "{about}: {card} in {window}");
                            assert_eq!(*place.get_or_insert(now.clone()), now, "{about}");
                            heights.insert(card.height().to_bits());
                        }
                    }
                    assert_eq!(heights.len(), 1);
                    f.s.key(Key::Escape);
                    f.s.draw();
                    assert!(f.s.app.rename_ask.is_none());
                    std::fs::remove_file(f.path("ещё.mp4")).unwrap();
                }
            });
        }
    }

    /// The keyboard and the selection come into the field with the window:
    /// nothing is laid out anew or scrolled for them, in it or behind it,
    /// also with a name longer than the field.
    #[test]
    fn the_focus_and_the_selection_move_nothing() {
        let mut f = Folder::new();
        f.s.app.config.animations = true;
        let long = f.path(&format!("{}.mp4", "запись экрана ".repeat(9).trim()));
        std::fs::write(&long, "x").unwrap();
        for k in 0..60 {
            std::fs::write(f.path(&format!("a{k}.mp4")), "x").unwrap();
        }
        f.s.app.browser.reread();
        f.until("the list is read again", |f| f.names().len() > 5);
        let short = f.path("матч.mp4");
        // Again too: egui remembers where the field was scrolled.
        for path in [&short, &long, &long, &short] {
            let behind = f.s.words();
            f.s.app.ask_rename(path.clone());
            let mut first = None;
            for frame in 0..15 {
                f.s.frame_after(1.0 / 60.0, Vec::new());
                let now = f.s.words();
                assert!(behind.iter().all(|w| now.contains(w)), "frame {frame}");
                let first: &Vec<_> = first.get_or_insert(now.clone());
                let moved: Vec<_> = now.iter().filter(|w| !first.contains(w)).collect();
                assert!(moved.is_empty(), "frame {frame}: {moved:?} of {first:?}");
            }
            assert!(f.s.context().egui_wants_keyboard_input());
            f.s.key(Key::End);
            f.s.key(Key::Escape);
            f.s.draw();
        }
    }

    /// The other cards too: also when the same one opens again with another
    /// text in it.
    #[test]
    fn a_card_is_in_the_middle_from_its_first_frame() {
        let mut f = Folder::new();
        f.s.app.config.animations = true;
        f.s.draw();
        let mut heights = Vec::new();
        for from in [TrashFrom::Export, TrashFrom::List, TrashFrom::Export] {
            f.s.app.trash_asks.push_front(TrashAsk {
                source: f.path("матч.mp4"),
                size: 5_000_000,
                from,
            });
            let mut place = None;
            for frame in 0..12 {
                f.s.frame_after(1.0 / 60.0, Vec::new());
                let card = card(&f.s).unwrap_or_else(|| panic!("{from:?} frame {frame}"));
                let off = (card.center() - f.s.context().content_rect().center()).abs();
                assert!(off.max_elem() <= 1.0, "{from:?} frame {frame}: {card}");
                assert_eq!(*place.get_or_insert(card), card, "{from:?} frame {frame}");
            }
            heights.push(place.unwrap().height());
            f.s.key(Key::Escape);
            f.s.draw();
        }
        assert!(heights[1] < heights[0], "{heights:?}: without the tick box");
    }
}
