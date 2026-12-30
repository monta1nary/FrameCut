//! Files to the clipboard, and what is said of the copies in other folders.

use super::*;

/// An export whose copies did not all reach their folders.
pub(super) struct CopyReport {
    pub(super) saved: usize,
    pub(super) total: usize,
    pub(super) failed: Vec<(PathBuf, String)>,
}

impl CopyReport {
    /// `None` when every folder got the file.
    pub(super) fn of(copies: &[Copied]) -> Option<Self> {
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
pub(super) enum Copy {
    /// A notice says so.
    Notice,
    /// «Копировать» of the finished export's card turns to «Скопировано».
    Card,
}

impl App {
    /// Puts a file on the clipboard in the background; the outcome shows as a notice.
    pub(super) fn copy_to_clipboard(&self, ctx: &egui::Context, path: PathBuf) {
        self.copy_files(ctx, vec![path], Copy::Notice);
    }

    pub(super) fn copy_files_to_clipboard(&self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        self.copy_files(ctx, paths, Copy::Notice);
    }

    /// The finished export's own «Копировать»: the button says that it worked.
    pub(super) fn copy_from_card(&self, ctx: &egui::Context, path: PathBuf) {
        self.copy_files(ctx, vec![path], Copy::Card);
    }

    pub(super) fn copy_files(&self, ctx: &egui::Context, paths: Vec<PathBuf>, by: Copy) {
        let (tx, ctx) = (self.clip_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send((by, clipboard::copy_files(&paths).map(|()| paths)));
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_clipboard(&mut self) {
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
}
