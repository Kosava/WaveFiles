use super::*;
use fm_core::{
    archive::{self, Change, Update},
    i18n::text,
};

fn remap(path: &mut PathBuf, u: &Update) {
    if let Ok(rel) = path.strip_prefix(&u.old) {
        let mut dst = u.new.clone();
        if !rel.as_os_str().is_empty() {
            dst.push(rel);
        }
        while dst != u.new && !dst.is_dir() {
            if !dst.pop() {
                break;
            }
        }
        *path = dst;
    }
}

impl Ui {
    pub(super) fn request_archive_edit(&self, dir: PathBuf, items: Vec<PathBuf>, change: Change) {
        if items.is_empty() || !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        if self.busy() {
            return self.flash(text("Operation in progress", "Operacija je u toku"));
        }
        let Some((file, root)) = archive::source_of(&dir) else {
            return;
        };
        let target = file.join(dir.strip_prefix(root).unwrap_or(Path::new("")));
        let what = if items.len() == 1 {
            name_of(&items[0])
        } else {
            fm_core::local_format!("{} items", "Broj stavki — {}", items.len())
        };
        let (title, note, ok) = match change {
            Change::Add => (
                text("Add to archive?", "Dodati u arhivu?"),
                text(
                    "Original files will stay in place.",
                    "Originali ostaju na mestu.",
                ),
                text("Add", "Dodaj"),
            ),
            Change::Remove => (
                text("Remove from archive?", "Ukloniti iz arhive?"),
                text(
                    "This bypasses Trash and cannot be undone.",
                    "Stavke ne idu u kantu. Brisanje se ne može poništiti.",
                ),
                text("Remove", "Ukloni"),
            ),
        };
        self.open_dialog(
            DialogAction::ArchiveEdit(dir, items, change),
            2,
            title,
            &format!("{what}\n{}\n{note}", target.display()),
            "",
            ok,
        );
    }
    pub(super) fn write_archive(&self, dir: PathBuf, items: Vec<PathBuf>, change: Change) {
        if self.busy() {
            return self.flash(text("Operation in progress", "Operacija je u toku"));
        }
        self.local.borrow_mut().auxiliary_writes += 1;
        self.flash(text("Updating archive…", "Ažuriranje arhive…"));
        std::thread::spawn(move || {
            let result = archive::edit(&dir, &items, change);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    ui.local.borrow_mut().auxiliary_writes -= 1;
                    match result {
                        Ok(update) => ui.archive_updated(update),
                        Err(e) => {
                            if matches!(ui.local.borrow().mode, Mode::Normal) {
                                ui.info_dialog(
                                    text("Archive unchanged", "Arhiva nije izmenjena"),
                                    &e,
                                )
                            } else {
                                ui.flash(&e)
                            }
                        }
                    }
                })
            });
        });
    }
    fn archive_updated(&self, u: Update) {
        let mut dirs = vec![u.archive.parent().unwrap().to_owned()];
        for pane in &mut self.ws.borrow_mut().panes {
            for tab in &mut pane.tabs {
                for path in tab.back.iter_mut().chain(tab.forward.iter_mut()) {
                    remap(path, &u);
                }
                if tab.path.starts_with(&u.old) {
                    remap(&mut tab.path, &u);
                    tab.clear_selection();
                    dirs.push(tab.path.clone());
                }
            }
        }
        self.reload_dirs(&dirs);
        self.sync_watches();
        self.follow_preview();
        self.flash(text("Archive updated", "Arhiva je ažurirana"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn drop_and_delete_require_confirmation() {
        i_slint_backend_testing::init_no_event_loop();
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(archive::cache_root()).unwrap();
        let cache = tempfile::tempdir_in(archive::cache_root()).unwrap();
        let root = cache.path().join("content");
        fs::create_dir(&root).unwrap();
        fs::write(
            cache.path().join("source"),
            temp.path().join("example.zip").to_str().unwrap(),
        )
        .unwrap();
        let member = root.join("member");
        fs::write(&member, "keep").unwrap();
        let win = MainWindow::new().unwrap();
        let ui = Ui::new(&win, Workspace::new(root.clone(), temp.path().into(), true));
        let input = temp.path().join("input");
        fs::write(&input, "copy").unwrap();
        ui.perform_drop(1, vec![input.clone()], root.clone(), false);
        assert!(
            matches!(ui.close_dialog(),Some(DialogAction::ArchiveEdit(_,items,Change::Add)) if items==[input.clone()])
        );
        {
            let mut ws = ui.ws.borrow_mut();
            let tab = ws.tab_mut();
            tab.path = root;
            tab.entries = vec![fm_core::FileEntry::from_path(&member).unwrap()];
            tab.view = vec![0];
            tab.cursor_shown = true;
        }
        ui.trash_selected();
        assert!(
            matches!(ui.close_dialog(),Some(DialogAction::ArchiveEdit(_,items,Change::Remove)) if items==[member.clone()])
        );
        assert!(input.exists() && member.exists());
    }
    #[test]
    fn removed_subdirectory_falls_back_to_parent() {
        let temp = tempfile::tempdir().unwrap();
        let update = Update {
            archive: temp.path().join("example.zip"),
            old: temp.path().join("old"),
            new: temp.path().join("new"),
        };
        fs::create_dir_all(update.new.join("parent")).unwrap();
        let mut path = update.old.join("parent/deleted/sub");
        remap(&mut path, &update);
        assert_eq!(path, update.new.join("parent"));
    }
}
