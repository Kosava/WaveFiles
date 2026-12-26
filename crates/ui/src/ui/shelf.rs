use super::*;
use fm_core::i18n::text;

impl Ui {
    // Keep the original native paths. The strings in Slint are display labels only.
    fn refresh_shelf(&self) {
        let labels: Vec<slint::SharedString> = self
            .local
            .borrow()
            .shelf
            .iter()
            .map(|path| {
                path.to_string_lossy()
                    .replace(['\n', '\r', '\t'], " ")
                    .into()
            })
            .collect();
        self.with_win(|w| {
            w.global::<UiState>()
                .set_shelf(ModelRc::new(VecModel::from(labels)))
        });
    }

    pub fn shelf_add(&self) {
        let paths = self.ws.borrow().tab().target_paths();
        if paths.is_empty() {
            self.flash(text("Nothing selected", "Ništa nije označeno"));
            return;
        }
        let added = {
            let mut local = self.local.borrow_mut();
            let mut seen: HashSet<_> = local.shelf.iter().cloned().collect();
            let before = local.shelf.len();
            local
                .shelf
                .extend(paths.into_iter().filter(|path| seen.insert(path.clone())));
            local.shelf.len() - before
        };
        if added == 0 {
            self.flash(text("Already on the shelf", "Već je na polici"));
        } else {
            self.refresh_shelf();
            self.flash(&fm_core::local_format!(
                "Added to shelf: {}",
                "Dodato na policu — {}",
                added
            ));
        }
    }

    pub fn shelf_remove(&self, index: i32) {
        let mut local = self.local.borrow_mut();
        if (index as usize) < local.shelf.len() {
            local.shelf.remove(index as usize);
            drop(local);
            self.refresh_shelf();
        }
    }

    pub fn shelf_clear(&self) {
        self.local.borrow_mut().shelf.clear();
        self.refresh_shelf();
    }

    pub fn shelf_copy(&self) {
        let dst = self.ws.borrow().tab().path.clone();
        if fm_core::gallery::is_root(&dst)
            || fm_core::recent::is_root(&dst)
            || dst.starts_with(fm_core::appmenu::tree_root())
            || trashbin::is_root(&dst)
        {
            self.flash(text(
                "Choose a regular destination folder",
                "Izaberi običan odredišni folder",
            ));
            return;
        }
        let paths = self.local.borrow().shelf.clone();
        if paths.is_empty() {
            self.flash(text("Shelf is empty", "Polica je prazna"));
            return;
        }
        // Capture the batch now: editing the shelf must not change a queued copy.
        self.transfer(paths, dst, false);
    }
}

#[cfg(all(test, slint_inspect))]
#[test]
fn shelf_controls_for_multiple_selection() {
    use i_slint_backend_testing::ElementHandle;
    let dir = tempfile::tempdir().unwrap();
    i_slint_backend_testing::init_no_event_loop();
    let win = MainWindow::new().unwrap();
    let mut ws = Workspace::new(dir.path().into(), dir.path().into(), false);
    for name in ["prvi", "drugi"] {
        let p = dir.path().join(name);
        std::fs::write(&p, name).unwrap();
        ws.tab_mut()
            .entries
            .push(fm_core::FileEntry::from_path(&p).unwrap());
        ws.tab_mut().selection.insert(name.into());
    }
    ws.tab_mut().view = vec![0, 1];
    let ui = Ui::new(&win, ws);
    crate::wire(&win, &ui);
    win.show().unwrap();
    win.global::<UiState>().invoke_shelf_add();
    let click = |label: &str| {
        ElementHandle::find_by_accessible_label(&win, label)
            .next()
            .unwrap_or_else(|| panic!("missing {label}"))
            .invoke_accessible_default_action();
    };
    click("▸  Shelf  (2)");
    click("Remove");
    assert_eq!(ui.local.borrow().shelf, vec![dir.path().join("drugi")]);
    click("Clear");
    assert!(ui.local.borrow().shelf.is_empty());
    assert!(dir.path().join("prvi").is_file());
}
