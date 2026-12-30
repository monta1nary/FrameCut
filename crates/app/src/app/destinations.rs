//! The export folders and the name a file gets there.

use super::*;

/// How often the export folders are looked at again.
pub(super) const DIRS_RECHECK: std::time::Duration = std::time::Duration::from_secs(2);

impl App {
    /// «+ Добавить папку»: the system's folder picker; a folder already in the
    /// list is not added twice. True when a folder was added.
    pub(super) fn add_export_dir(&mut self) -> bool {
        let Some(dir) = self.pick_export_folder() else {
            return false;
        };
        let added = self.config.add_export_dir(dir.clone());
        if !added {
            self.notice = Some((
                tr!("folders.already", path = dir.display()),
                true,
                Instant::now(),
            ));
        }
        self.dirs_stale = true;
        added
    }

    /// The system's folder picker, at the folder exports go to.
    pub(super) fn pick_export_folder(&self) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new().set_title(t("folders.dialog_title"));
        if let Some(dir) = self
            .config
            .usable_export_dir()
            .or(self.config.open_dir.as_deref())
            .filter(|d| d.is_dir())
        {
            dialog = dialog.set_directory(dir);
        }
        dialog.pick_folder()
    }

    /// Unticks folders that are gone: looked at at once after a change, then
    /// every two seconds in the background, which wakes the window only when
    /// a folder went or came back.
    pub(super) fn refresh_export_dirs(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = self
            .config
            .export_dirs
            .iter()
            .map(|d| d.path.clone())
            .collect();
        if self.dirs_stale || paths != self.dirs_paths {
            self.dirs_stale = false;
            self.missing_dirs = self.config.untick_missing_dirs();
            self.dirs_paths = paths.clone();
            match &self.dirs_watch {
                Some(watch) => watch.set(paths, self.missing_dirs.clone()),
                None => {
                    let look = |paths: &Vec<PathBuf>| {
                        paths.iter().map(|d| !d.is_dir()).collect::<Vec<bool>>()
                    };
                    self.dirs_watch = Some(Watch::new(
                        ctx,
                        DIRS_RECHECK,
                        paths,
                        self.missing_dirs.clone(),
                        look,
                    ));
                }
            }
        } else if let Some(missing) = self.dirs_watch.as_ref().and_then(Watch::take) {
            for (dir, gone) in self.config.export_dirs.iter_mut().zip(&missing) {
                if *gone {
                    dir.selected = false;
                }
            }
            self.missing_dirs = missing;
        }
    }

    /// The ticked folders, as last looked at.
    pub(super) fn ticked_dirs(&self) -> Vec<PathBuf> {
        self.config
            .export_dirs
            .iter()
            .enumerate()
            .filter(|(k, d)| d.selected && !self.missing_dirs.get(*k).copied().unwrap_or(false))
            .map(|(_, d)| d.path.clone())
            .collect()
    }

    /// Export can go: a folder is ticked, or there is none yet (it is asked for).
    pub(super) fn folders_ready(&self) -> bool {
        self.config.export_dirs.is_empty() || !self.ticked_dirs().is_empty()
    }

    /// The template the next export is named with: the name typed into the
    /// export panel, else the setting's.
    pub(super) fn name_template(&self) -> &str {
        self.config
            .export_name
            .as_deref()
            .unwrap_or(&self.config.name_template)
    }

    /// What the next export's file is called, without its extension and
    /// the number a taken name gets: `typed` (the name window) or the
    /// template filled in, made fit for a file and, in `dir`, for its path.
    pub(super) fn planned_name(
        &self,
        doc: &Doc,
        typed: Option<&str>,
        dir: Option<&Path>,
        container: export::Container,
    ) -> export::CleanName {
        let template = typed.unwrap_or(self.name_template());
        let mut clean = export::render_fragment(
            template,
            &doc.media.info.path,
            doc.sel,
            (1, 1),
            &export::Stamp::now(),
        );
        if let Some(dir) = dir {
            clean.name = export::fit_length(&clean.name, dir, container);
        }
        clean
    }
}
