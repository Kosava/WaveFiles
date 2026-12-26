use super::*;

impl Ui {
    // ───────────────────────── context menu, terminal, archives, settings ─────────────────────────

    pub(super) fn settings(&self) -> tools::Settings {
        self.local
            .borrow_mut()
            .settings
            .get_or_insert_with(tools::Settings::load)
            .clone()
    }

    /// Right click on a row (`row = Some`) or on empty list space. Coordinates are window pixels.
    pub fn context_menu(&self, pane: usize, row: Option<usize>, x: f32, y: f32) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        self.set_active(pane);
        if let Some(row) = row {
            // right-clicking inside the selection keeps it; elsewhere it selects that row
            let changed = {
                let mut ws = self.ws.borrow_mut();
                let t = ws.panes[pane].tab_mut();
                let before = (t.cursor, t.selection.clone());
                let inside = t
                    .entry_at(row)
                    .is_some_and(|e| t.selection.contains(&e.name));
                if inside {
                    t.cursor = row;
                    t.cursor_shown = true;
                } else {
                    t.click(row, false, false);
                }
                changed_rows(t, &before)
            };
            self.refresh_light(pane, changed);
            self.update_drag_data();
        }
        self.show_menu(row.is_some(), x, y);
    }

    /// Menu / Shift+F10: menu for the cursor row, centred.
    pub fn context_menu_at_cursor(&self) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        let has_row = self.ws.borrow().tab().focused().is_some();
        self.show_menu(has_row, -1.0, -1.0);
    }

    pub(super) fn show_menu(&self, on_row: bool, x: f32, y: f32) {
        self.present_menu(self.menu_items(on_row), x, y);
    }

    pub(super) fn menu_items(&self, on_row: bool) -> Vec<(String, Option<MenuAct>)> {
        let (here, targets, single_dir, all_archives, has_current) = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            let targets = if on_row { t.target_paths() } else { Vec::new() };
            let single_dir = if on_row && targets.len() == 1 {
                t.current().filter(|e| e.is_dir()).map(|e| t.path_of(e))
            } else {
                None
            };
            let all_archives = !targets.is_empty()
                && t.target_entries()
                    .iter()
                    .all(|e| !e.is_dir() && tools::is_archive_name(&e.name));
            (
                t.path.clone(),
                targets,
                single_dir,
                all_archives,
                t.current().is_some(),
            )
        };
        let (group_by, grouped, in_search) = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            (t.group_by, t.is_grouped(), t.search.is_some())
        };
        let action_targets = targets.clone();
        let inside = fm_core::archive::is_inside(&here);
        let paste = if inside {
            fm_core::i18n::text("Paste into archive…", "Nalepi u arhivu…")
        } else {
            fm_core::i18n::text("Paste", "Nalepi")
        };
        let here_props = here.clone();
        let mut m: Vec<(&str, Option<MenuAct>)> = Vec::new();
        let sep = || ("-", None);
        use fm_core::grouping::GroupBy;
        let group_items = |m: &mut Vec<(&str, Option<MenuAct>)>| {
            if in_search {
                return;
            }
            m.push(("-", None));
            if group_by == GroupBy::Date {
                m.push((
                    fm_core::i18n::text("Don't group", "Bez grupisanja"),
                    Some(MenuAct::Group(GroupBy::None)),
                ));
            } else if group_by == GroupBy::None {
                m.push((
                    fm_core::i18n::text("Group by date", "Grupiši po datumu"),
                    Some(MenuAct::Group(GroupBy::Date)),
                ));
            }
            if grouped {
                m.push((
                    fm_core::i18n::text("Collapse all groups", "Skupi sve grupe"),
                    Some(MenuAct::GroupsAll(true)),
                ));
                m.push((
                    fm_core::i18n::text("Expand all groups", "Proširi sve grupe"),
                    Some(MenuAct::GroupsAll(false)),
                ));
            }
        };
        if fm_core::recent::is_root(&here) {
            if on_row && has_current {
                m.push((fm_core::i18n::text("Open", "Otvori"), Some(MenuAct::Open)));
                m.push((
                    fm_core::i18n::text("Open with…", "Otvori pomoću…"),
                    Some(MenuAct::OpenWith),
                ));
                if let [f] = targets.as_slice() {
                    m.push((
                        fm_core::i18n::text("Open file location", "Otvori lokaciju fajla"),
                        Some(MenuAct::OpenLocation(f.clone())),
                    ));
                }
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Remove from Recent", "Ukloni iz nedavnih"),
                    Some(MenuAct::RecentRemove(targets.clone())),
                ));
                m.push(sep());
                m.push((fm_core::i18n::text("Copy", "Kopiraj"), Some(MenuAct::Copy)));
                m.push((
                    fm_core::i18n::text(
                        "Add to shelf   Ctrl+Shift+C",
                        "Dodaj na policu   Ctrl+Shift+C",
                    ),
                    Some(MenuAct::Command(Ui::shelf_add)),
                ));
                m.push((
                    fm_core::i18n::text("Copy as path", "Kopiraj putanju"),
                    Some(MenuAct::CopyPath(targets.clone())),
                ));
                m.push((
                    fm_core::i18n::text("Rename", "Preimenuj"),
                    Some(MenuAct::Rename),
                ));
                m.push((
                    fm_core::i18n::text("Move to trash", "Premesti u kantu"),
                    Some(MenuAct::TrashFiles(targets.clone())),
                ));
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Properties", "Svojstva"),
                    Some(MenuAct::Properties(targets)),
                ));
            } else {
                m.push((
                    fm_core::i18n::text("Refresh", "Osveži"),
                    Some(MenuAct::Refresh),
                ));
                let all = self
                    .ws
                    .borrow()
                    .tab()
                    .entries
                    .iter()
                    .map(|e| PathBuf::from(e.os_name()))
                    .collect::<Vec<_>>();
                if !all.is_empty() {
                    m.push((
                        fm_core::i18n::text(
                            "Clear the Recent list",
                            "Očisti listu nedavnih fajlova",
                        ),
                        Some(MenuAct::RecentRemove(all)),
                    ));
                }
                group_items(&mut m);
            }
            let m = m.into_iter().map(|(l, a)| (l.to_owned(), a)).collect();
            return m;
        }
        if fm_core::gallery::is_root(&here) {
            if on_row && has_current {
                m.push((fm_core::i18n::text("Open", "Otvori"), Some(MenuAct::Open)));
                m.push((
                    fm_core::i18n::text("Open with…", "Otvori pomoću…"),
                    Some(MenuAct::OpenWith),
                ));
                if let [f] = targets.as_slice() {
                    m.push((
                        fm_core::i18n::text("Open file location", "Otvori lokaciju fajla"),
                        Some(MenuAct::OpenLocation(f.clone())),
                    ));
                }
                m.push(sep());
                m.push((fm_core::i18n::text("Copy", "Kopiraj"), Some(MenuAct::Copy)));
                m.push((
                    fm_core::i18n::text(
                        "Add to shelf   Ctrl+Shift+C",
                        "Dodaj na policu   Ctrl+Shift+C",
                    ),
                    Some(MenuAct::Command(Ui::shelf_add)),
                ));
                m.push((
                    fm_core::i18n::text("Copy as path", "Kopiraj putanju"),
                    Some(MenuAct::CopyPath(targets.clone())),
                ));
                m.push((
                    fm_core::i18n::text("Rename", "Preimenuj"),
                    Some(MenuAct::Rename),
                ));
                m.push((
                    fm_core::i18n::text("Move to trash", "Premesti u kantu"),
                    Some(MenuAct::Trash),
                ));
                m.push((
                    fm_core::i18n::text("Drag out to another app…", "Prevuci u drugi program…"),
                    Some(MenuAct::DragOut(targets.clone())),
                ));
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Properties", "Svojstva"),
                    Some(MenuAct::Properties(targets)),
                ));
            } else {
                m.push((
                    fm_core::i18n::text("Gallery folders…", "Folderi galerije…"),
                    Some(MenuAct::Settings),
                ));
                m.push((
                    fm_core::i18n::text("Refresh", "Osveži"),
                    Some(MenuAct::Refresh),
                ));
                group_items(&mut m);
            }
            let m = m.into_iter().map(|(l, a)| (l.to_owned(), a)).collect();
            return m;
        }
        if trashbin::is_inside(&here) {
            let top = here == trashbin::files_dir();
            if on_row && has_current {
                m.push((fm_core::i18n::text("Open", "Otvori"), Some(MenuAct::Open)));
                m.push(sep());
                if top {
                    m.push((
                        fm_core::i18n::text("Restore", "Vrati"),
                        Some(MenuAct::TrashRestore(targets.clone())),
                    ));
                }
                m.push((fm_core::i18n::text("Copy", "Kopiraj"), Some(MenuAct::Copy)));
                m.push((
                    fm_core::i18n::text(
                        "Add to shelf   Ctrl+Shift+C",
                        "Dodaj na policu   Ctrl+Shift+C",
                    ),
                    Some(MenuAct::Command(Ui::shelf_add)),
                ));
                if top {
                    m.push((
                        fm_core::i18n::text("Delete permanently", "Trajno obriši"),
                        Some(MenuAct::TrashPurge),
                    ));
                }
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Properties", "Svojstva"),
                    Some(MenuAct::Properties(targets)),
                ));
            } else {
                m.push((
                    fm_core::i18n::text("Empty trash", "Isprazni kantu"),
                    Some(MenuAct::TrashEmpty),
                ));
                m.push((
                    fm_core::i18n::text("Refresh", "Osveži"),
                    Some(MenuAct::Refresh),
                ));
            }
            let m = m.into_iter().map(|(l, a)| (l.to_owned(), a)).collect();
            return m;
        }
        if on_row && has_current {
            m.push((fm_core::i18n::text("Open", "Otvori"), Some(MenuAct::Open)));
            if single_dir.is_some() {
                m.push((
                    fm_core::i18n::text("Open in new tab", "Otvori u novoj kartici"),
                    Some(MenuAct::NewTab),
                ));
            } else {
                m.push((
                    fm_core::i18n::text("Open with…", "Otvori pomoću…"),
                    Some(MenuAct::OpenWith),
                ));
            }
            m.push(sep());
            match single_dir.clone() {
                Some(d) => m.push((
                    fm_core::i18n::text(
                        "Open terminal in this folder",
                        "Otvori terminal u ovom folderu",
                    ),
                    Some(MenuAct::Terminal(d)),
                )),
                None => m.push((
                    fm_core::i18n::text("Open terminal here", "Otvori terminal ovde"),
                    Some(MenuAct::Terminal(here.clone())),
                )),
            }
            m.push(sep());
            m.push((fm_core::i18n::text("Copy", "Kopiraj"), Some(MenuAct::Copy)));
            m.push((
                fm_core::i18n::text(
                    "Add to shelf   Ctrl+Shift+C",
                    "Dodaj na policu   Ctrl+Shift+C",
                ),
                Some(MenuAct::Command(Ui::shelf_add)),
            ));
            m.push((
                fm_core::i18n::text("Copy as path", "Kopiraj putanju"),
                Some(MenuAct::CopyPath(targets.clone())),
            ));
            if !inside {
                m.push((fm_core::i18n::text("Cut", "Iseci"), Some(MenuAct::Cut)));
            }
            m.push((paste, Some(MenuAct::Paste)));
            if !self.local.borrow().shelf.is_empty() {
                m.push((
                    fm_core::i18n::text(
                        "Copy shelf here   Ctrl+Shift+V",
                        "Kopiraj sa police ovde   Ctrl+Shift+V",
                    ),
                    Some(MenuAct::Command(Ui::shelf_copy)),
                ));
            }
            if !inside {
                m.push((
                    fm_core::i18n::text("Rename", "Preimenuj"),
                    Some(MenuAct::Rename),
                ));
            }
            m.push((
                if inside {
                    fm_core::i18n::text("Remove from archive…", "Ukloni iz arhive…")
                } else {
                    fm_core::i18n::text("Move to trash", "Premesti u kantu")
                },
                Some(MenuAct::Trash),
            ));
            m.push(sep());
            match (&single_dir, targets.as_slice()) {
                (Some(d), _) => m.push((
                    fm_core::i18n::text("Add to Places", "Dodaj u mesta"),
                    Some(MenuAct::AddToPlaces(d.clone())),
                )),
                (None, [f]) => m.push((
                    fm_core::i18n::text("Add to Bookmarks", "Dodaj u obeleživače"),
                    Some(MenuAct::AddToPlaces(f.clone())),
                )),
                _ => {}
            }
            m.push((
                fm_core::i18n::text("Drag out to another app…", "Prevuci u drugi program…"),
                Some(MenuAct::DragOut(targets.clone())),
            ));
            m.push((
                fm_core::i18n::text("Compress…", "Spakuj…"),
                Some(MenuAct::Compress(targets.clone())),
            ));
            if all_archives {
                m.push((
                    fm_core::i18n::text("Extract here", "Raspakuj ovde"),
                    Some(MenuAct::Extract(targets.clone())),
                ));
            }
            m.push(sep());
            m.push((
                fm_core::i18n::text("Properties", "Svojstva"),
                Some(MenuAct::Properties(targets)),
            ));
        } else {
            m.push((
                fm_core::i18n::text("Open terminal here", "Otvori terminal ovde"),
                Some(MenuAct::Terminal(here.clone())),
            ));
            m.push(sep());
            m.push((paste, Some(MenuAct::Paste)));
            if !self.local.borrow().shelf.is_empty() {
                m.push((
                    fm_core::i18n::text(
                        "Copy shelf here   Ctrl+Shift+V",
                        "Kopiraj sa police ovde   Ctrl+Shift+V",
                    ),
                    Some(MenuAct::Command(Ui::shelf_copy)),
                ));
            }
            if !inside {
                m.push((
                    fm_core::i18n::text("New folder…", "Novi folder…"),
                    Some(MenuAct::NewFolder),
                ));
            }
            m.push((
                fm_core::i18n::text("Refresh", "Osveži"),
                Some(MenuAct::Refresh),
            ));
            group_items(&mut m);
            m.push(sep());
            m.push((
                fm_core::i18n::text("Add this folder to Places", "Dodaj ovaj folder u mesta"),
                Some(MenuAct::AddToPlaces(here.clone())),
            ));
            m.push(sep());
            m.push((
                fm_core::i18n::text("Properties", "Svojstva"),
                Some(MenuAct::Properties(vec![here_props])),
            ));
        }

        if self.ws.borrow().dual {
            m.push(sep());
            m.push((
                fm_core::i18n::text(
                    "Compare folders…   Ctrl+Shift+M",
                    "Uporedi foldere…   Ctrl+Shift+M",
                ),
                Some(MenuAct::Compare),
            ));
            m.push((
                fm_core::i18n::text(
                    "Sync folders…   Ctrl+Shift+S",
                    "Sinhronizuj foldere…   Ctrl+Shift+S",
                ),
                Some(MenuAct::SyncFolders),
            ));
        }
        let mut items: Vec<_> = m.into_iter().map(|(l, a)| (self.key_label(l), a)).collect();
        let mut first = true;
        for line in self.settings().actions {
            if let Some((name, cmd)) = tools::action_command(&line, &here, &action_targets) {
                if first {
                    items.push(("-".into(), None));
                    first = false;
                }
                items.push((name.into(), Some(MenuAct::Custom(cmd, here.clone()))));
            }
        }
        items
    }

    /// Show a popup menu; `("-", None)` is a separator, any other `None` action only closes it.
    pub(super) fn present_menu(&self, m: Vec<(String, Option<MenuAct>)>, x: f32, y: f32) {
        let labels: Vec<slint::SharedString> = m.iter().map(|(l, _)| l.as_str().into()).collect();
        let acts: Vec<Option<MenuAct>> = m.into_iter().map(|(_, a)| a).collect();
        self.local.borrow_mut().mode = Mode::Dialog(DialogAction::Menu(acts));
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_items(ModelRc::new(VecModel::from(labels)));
            g.set_dialog_index(0);
            g.set_menu_x(x);
            g.set_menu_y(y);
            g.set_dialog_kind(4);
        });
    }

    /// A plain message window (errors that need more than a flash).
    pub fn info_dialog(&self, title: &str, text: &str) {
        let stop = Arc::new(AtomicBool::new(false));
        self.local.borrow_mut().mode = Mode::Dialog(DialogAction::Info(stop));
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_title(title.into());
            g.set_dialog_message(text.into());
            g.set_dialog_ok_label(fm_core::i18n::text("Close", "Zatvori").into());
            g.set_dialog_kind(6);
        });
    }

    pub fn compare_folders(&self) {
        use fm_core::{
            compare::{differences, Difference::*},
            i18n::text,
        };
        let ws = self.ws.borrow();
        if !ws.dual {
            self.flash(text("Open both panels first", "Prvo otvori oba panela"));
            return;
        }
        let a = ws.panes[0].tab();
        let b = ws.panes[1].tab();
        for t in [a, b] {
            if t.loading
                || t.error.is_some()
                || t.search.is_some()
                || fm_core::gallery::is_root(&t.path)
                || fm_core::recent::is_root(&t.path)
                || fm_core::trashbin::is_root(&t.path)
                || t.path.starts_with(fm_core::appmenu::tree_root())
            {
                self.flash(text(
                    "Open two fully loaded folders",
                    "Otvori dva potpuno učitana foldera",
                ));
                return;
            }
            if !t.filter.is_empty() || !t.collapsed.is_empty() {
                self.flash(text(
                    "Clear filters and expand groups first",
                    "Prvo ukloni filtere i proširi grupe",
                ));
                return;
            }
        }
        if a.show_hidden != b.show_hidden {
            self.flash(text(
                "Match hidden file settings in both panes",
                "Uskladi prikaz skrivenih fajlova u oba panela",
            ));
            return;
        }
        let hidden = a.show_hidden;
        let rows: Vec<slint::SharedString> = differences(&a.entries, &b.entries, hidden)
            .into_iter()
            .map(|(d, name)| {
                let status = match d {
                    LeftOnly => text("Only on left", "Samo levo"),
                    RightOnly => text("Only on right", "Samo desno"),
                    LeftNewer => text("Newer on left", "Novije levo"),
                    RightNewer => text("Newer on right", "Novije desno"),
                    Size => text("Different sizes", "Različite veličine"),
                    Kind => text("Different types", "Različiti tipovi"),
                    Unverified => text("Unverified", "Neprovereno"),
                };
                let name = name.replace(char::is_control, "�");
                format!("{status}   ·   {name}").into()
            })
            .collect();
        drop(ws);
        let n = rows.len();
        let title = if n == 0 {
            text("No differences found", "Nema uočenih razlika").to_owned()
        } else {
            fm_core::local_format!("Compare folders ({n})", "Poređenje foldera ({n})")
        };
        let message=text("Current level only. Comparing names, types, file sizes and modification times. Contents are not checked.",
        "Samo trenutni nivo. Porede se nazivi, tipovi, veličine fajlova i vreme izmene. Sadržaj se ne proverava.");
        let visibility = if hidden {
            text("Hidden files included.", "Uključeni su skriveni fajlovi.")
        } else {
            text(
                "Hidden files excluded.",
                "Skriveni fajlovi su izostavljeni.",
            )
        };
        self.local.borrow_mut().mode =
            Mode::Dialog(DialogAction::Info(Arc::new(AtomicBool::new(false))));
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_title(title.into());
            g.set_dialog_message(format!("{message} {visibility}").into());
            g.set_dialog_items(ModelRc::new(VecModel::from(rows)));
            g.set_dialog_ok_label(text("Close", "Zatvori").into());
            g.set_dialog_kind(9);
        });
    }

    pub(super) fn run_menu(&self, act: MenuAct) {
        match act {
            MenuAct::Command(f) => f(self),
            MenuAct::Open => self.open_current(),
            MenuAct::NewTab => self.open_current_in_new_tab(),
            MenuAct::OpenWith => self.open_with_dialog(),
            MenuAct::Custom(cmd, dir) => {
                self.spawn_detached(&cmd, &dir);
            }
            MenuAct::Terminal(dir) => self.open_terminal(&dir),
            MenuAct::DragOut(files) => self.drag_out(files),
            MenuAct::Copy => self.clipboard_set(false),
            MenuAct::Cut => self.clipboard_set(true),
            MenuAct::Paste => self.clipboard_paste(),
            MenuAct::Rename => self.rename_dialog(),
            MenuAct::Trash => self.trash_selected(),
            MenuAct::TrashFiles(paths) => {
                self.ws.borrow_mut().tab_mut().clear_selection();
                self.run_op(Op::Trash(paths));
            }
            MenuAct::RecentRemove(paths) => self.remove_from_recent(paths),
            MenuAct::Compress(paths) => self.compress(paths),
            MenuAct::Extract(paths) => self.extract(paths),
            MenuAct::NewFolder => self.new_folder_dialog(),
            MenuAct::SyncFolders => self.sync_folders(),
            MenuAct::Compare => self.compare_folders(),
            MenuAct::Refresh => {
                let p = self.ws.borrow().active;
                self.load(p);
            }
            MenuAct::Properties(paths) => self.properties_dialog(paths),
            MenuAct::AddToPlaces(p) => self.add_bookmarks(&[p]),
            MenuAct::Connect => self.connect_dialog(),
            MenuAct::AddBookmarks(d) => self.add_bookmarks(&d),
            MenuAct::TrashRestore(p) => self.trash_task(
                fm_core::i18n::text("Restoring…", "Vraćanje…"),
                move || {
                    trashbin::restore(&p).map(|n| {
                        fm_core::local_format!("Restored {n} item(s)", "Vraćeno stavki — {n}")
                    })
                },
            ),
            MenuAct::TrashPurge => self.delete_permanently_dialog(),
            MenuAct::CopyPath(p) => self.copy_as_path(&p),
            MenuAct::TrashEmpty => self.empty_trash_dialog(),
            MenuAct::OpenPath(p) => self.open_place(p),
            MenuAct::GoTo(p) => {
                let pane = self.ws.borrow().active;
                self.navigate(pane, p);
            }
            MenuAct::NewTabAt(p) => {
                let pane = self.ws.borrow().active;
                self.ws.borrow_mut().panes[pane].new_tab(p);
                self.set_active(pane);
                self.after_nav(pane);
            }
            MenuAct::PlaceRemove(p) => {
                let mut cfg = self.place_cfg();
                cfg.remove(&p);
                self.save_place_cfg(cfg);
            }
            MenuAct::PlaceMount(d) => self.mount_device(d),
            MenuAct::PlaceEject(d, p) => self.eject_device(d, p),
            MenuAct::PlacesRestore => {
                let mut cfg = self.place_cfg();
                cfg.restore_defaults();
                self.save_place_cfg(cfg);
            }
            MenuAct::Group(by) => self.set_grouping(by),
            MenuAct::GroupsAll(c) => self.collapse_all_groups(c),
            MenuAct::Settings => self.settings_dialog(),
            MenuAct::OpenLocation(p) => {
                let pane = self.ws.borrow().active;
                self.ws.borrow_mut().panes[pane].tab_mut().reveal(&p);
                self.after_nav(pane);
            }
            MenuAct::Drop {
                pane,
                srcs,
                dst,
                copy,
            } => self.perform_drop(pane, srcs, dst, copy),
        }
    }

    /// Start a program and forget it (a thread reaps it so no zombie stays behind).
    /// "Drag out to another app…": a helper window with the files that other programs accept.
    pub(super) fn drag_out(&self, files: Vec<PathBuf>) {
        match tools::dragout_cmd(&files, tools::on_path) {
            Some(cmd) => {
                let cwd = self.ws.borrow().tab().path.clone();
                if !self.spawn_detached(&cmd, &cwd) {
                    self.flash(fm_core::i18n::text("Could not start the drag helper", "Ne mogu da pokrenem pomoćni program za prevlačenje"));
                }
            }
            None => self.info_dialog(
                fm_core::i18n::text("Drag out to another app", "Prevuci u drugi program"),
                fm_core::i18n::text("Dragging straight from this window into other programs (Firefox, a player…) is not possible yet: the toolkit (Slint) cannot start such a drag.\n\nInstall a small helper and this menu item opens a window with your files that you can drop anywhere:\n\n    yay -S ripdrag        (or: dragon-drop)\n\nMeanwhile: Copy, then paste in the other program, or use its own “Open file…” dialog.", "Za otvaranje zasebnog prozora za prevlačenje instaliraj ripdrag ili dragon-drop.\n\nMožeš i da kopiraš fajlove i nalepiš ih u drugi program."),
            ),
        }
    }

    pub(super) fn spawn_detached(&self, cmd: &tools::Cmd, cwd: &Path) -> bool {
        let spawned = Command::new(&cmd.prog)
            .args(&cmd.args)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                true
            }
            Err(e) => {
                self.flash(&fm_core::local_format!(
                    "Could not start {}: {e}",
                    "Ne mogu da pokrenem {} — {e}",
                    cmd.prog
                ));
                false
            }
        }
    }

    pub fn open_terminal(&self, dir: &Path) {
        let env = std::env::var("TERMINAL").ok();
        match tools::terminal_command(&self.settings(), dir, env.as_deref(), &tools::on_path) {
            Ok(cmd) => {
                self.spawn_detached(&cmd, dir);
            }
            Err(e) => self.flash(&e),
        }
    }

    pub(super) fn run_in_terminal(&self, program: &[String], dir: &Path) -> bool {
        let env = std::env::var("TERMINAL").ok();
        match tools::terminal_command(&self.settings(), dir, env.as_deref(), &tools::on_path) {
            Ok(term) => self.spawn_detached(&tools::terminal_running(term, program), dir),
            Err(e) => {
                self.flash(&e);
                false
            }
        }
    }

    pub fn open_terminal_here(&self) {
        let dir = self.ws.borrow().tab().path.clone();
        self.open_terminal(&dir);
    }

    pub fn compress(&self, paths: Vec<PathBuf>) {
        let Some(dir) = paths
            .first()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
        else {
            return;
        };
        match tools::compress_plan(&self.settings(), &paths, &tools::on_path) {
            Ok(tools::Plan::Gui(cmd)) => {
                self.spawn_detached(&cmd, &dir);
            }
            Ok(tools::Plan::Builtin) => {
                self.local.borrow_mut().auxiliary_writes += 1;
                self.flash(fm_core::i18n::text("Compressing…", "Pakovanje…"));
                std::thread::spawn(move || {
                    let r = tools::builtin_compress(&paths);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_ui(|ui| {
                            ui.after_archive_job(
                                &dir,
                                r.map(|p| {
                                    fm_core::local_format!(
                                        "Created {}",
                                        "Napravljeno — {}",
                                        name_of(&p)
                                    )
                                }),
                            )
                        });
                    });
                });
            }
            Err(e) => self.flash(&e),
        }
    }

    pub fn extract(&self, archives: Vec<PathBuf>) {
        let settings = self.settings();
        let mut builtin = Vec::new();
        for a in archives {
            let dir = a.parent().unwrap_or(Path::new("/")).to_path_buf();
            match tools::extract_plan(&settings, &a, &dir, &tools::on_path) {
                Ok(tools::Plan::Gui(cmd)) => {
                    if !self.spawn_detached(&cmd, &dir) {
                        return;
                    }
                }
                Ok(tools::Plan::Builtin) => builtin.push(a),
                Err(e) => return self.flash(&e),
            }
        }
        if builtin.is_empty() {
            return;
        }
        self.local.borrow_mut().auxiliary_writes += builtin.len();
        self.flash(fm_core::i18n::text("Extracting…", "Raspakivanje…"));
        std::thread::spawn(move || {
            for a in builtin {
                let dir = a.parent().unwrap_or(Path::new("/")).to_path_buf();
                let r = tools::builtin_extract(&a).map(|p| {
                    fm_core::local_format!("Extracted to {}", "Raspakovano u {}", name_of(&p))
                });
                let _ = slint::invoke_from_event_loop(move || {
                    with_ui(|ui| ui.after_archive_job(&dir, r));
                });
            }
        });
    }

    pub(super) fn after_archive_job(&self, dir: &Path, r: Result<String, String>) {
        self.local.borrow_mut().auxiliary_writes -= 1;
        match r {
            Ok(m) => self.flash(&m),
            Err(e) => self.flash(&fm_core::local_format!(
                "Archive error: {e}",
                "Greška u arhivi — {e}"
            )),
        }
        self.reload_dirs(&[dir.to_path_buf()]);
    }

    /// Click on empty list space: drop the selection (Ctrl keeps it).
    /// Rubber band over the list area. Coordinates are relative to the area's top-left; `scroll`
    /// is the list's content offset (<= 0). Rows / cells that the rectangle touches are selected.
    pub fn band_select(&self, b: crate::Band) {
        let pane = b.pane.max(0) as usize;
        if pane > 1 {
            return;
        }
        let lay = self.grids[pane].lines(); // before the workspace is borrowed mutably
        let changed = {
            let mut ws = self.ws.borrow_mut();
            let t = ws.panes[pane].tab_mut();
            if b.first {
                self.local.borrow_mut().band_base = if b.ctrl {
                    t.selection.clone()
                } else {
                    HashSet::new()
                };
            }
            let (xa, xb) = (b.x0.min(b.x1), b.x0.max(b.x1));
            let (ya, yb) = (b.y0.min(b.y1), b.y0.max(b.y1));
            let n = t.view.len();
            let mut hit: Vec<usize> = Vec::new();
            if b.cell_w > 0.0 {
                // grid / Gallery: lines of tiles (group headers between), as laid out in Rust
                let gallery = fm_core::gallery::is_root(&t.path);
                let gap = if gallery {
                    crate::model::GALLERY_GAP
                } else {
                    0.0
                };
                let (cy0, cy1) = (ya - b.scroll, yb - b.scroll);
                let mut top = 0.0f32;
                for (li, l) in lay.lines.iter().enumerate() {
                    let h = lay.heights[li];
                    if top > cy1 {
                        break;
                    }
                    if let crate::model::Line::Cells(a, e) = *l {
                        if top + h >= cy0 && top + 2.0 <= cy1 {
                            let mut x = crate::model::GRID_PAD_X;
                            for (i, &w) in lay.widths.iter().enumerate().take(e.min(n)).skip(a) {
                                if x + w >= xa && x <= xb {
                                    hit.push(i);
                                }
                                x += w + gap;
                            }
                        }
                    }
                    top += h;
                }
            } else if b.row_h > 0.0 {
                let y0 = ya - b.scroll;
                let y1 = yb - b.scroll;
                if y1 >= 0.0 {
                    let r0 = (y0.max(0.0) / b.row_h).floor() as usize;
                    let r1 = (y1 / b.row_h).floor() as usize;
                    hit.extend(r0..=r1.min(n.saturating_sub(1)));
                    hit.retain(|i| *i < n);
                }
            }
            let before = (t.cursor, t.selection.clone());
            let mut sel = self.local.borrow().band_base.clone();
            for i in &hit {
                if let Some(e) = t.entry_at(*i) {
                    sel.insert(e.name.clone());
                }
            }
            if sel == before.1 {
                return;
            }
            t.selection = sel;
            changed_rows(t, &before)
        };
        self.refresh_light(pane, changed);
        self.update_drag_data();
    }

    pub fn area_clicked(&self, pane: usize, ctrl: bool) {
        self.set_active(pane);
        if ctrl {
            return;
        }
        let changed = {
            let mut ws = self.ws.borrow_mut();
            let t = ws.panes[pane].tab_mut();
            if t.selection.is_empty() && !t.cursor_shown {
                return;
            }
            let before = (t.cursor, t.selection.clone());
            t.deselect_all();
            changed_rows(t, &before)
        };
        self.refresh_light(pane, changed);
        self.update_drag_data();
    }

    /// Take files off the Recent list; the files themselves stay where they are.
    pub(super) fn remove_from_recent(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        match fm_core::recent::remove(&paths) {
            Ok(()) => {
                self.flash(&fm_core::local_format!(
                    "Removed {} from Recent — the files stay where they are",
                    "Uklonjeno iz nedavnih — {}. Fajlovi su ostali na mestu.",
                    paths.len()
                ));
                self.ws.borrow_mut().tab_mut().deselect_all();
                for p in 0..2 {
                    if fm_core::recent::is_root(&self.ws.borrow().panes[p].tab().path) {
                        self.load(p);
                    }
                }
            }
            Err(e) => self.flash(&fm_core::local_format!(
                "Could not change the Recent list: {e}",
                "Ne mogu da promenim listu nedavnih fajlova — {e}"
            )),
        }
    }
}
