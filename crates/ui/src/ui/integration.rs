use super::*;
use fm_core::{i18n::text, servers};

impl Ui {
    pub fn connect_dialog(&self) {
        self.open_dialog(
            DialogAction::Connect,1,
            text("Connect to Server", "Poveži se sa serverom"),
            text("smb://nas/share  ·  sftp://user@host/path\nEnter passwords only in the system login dialog.",
                 "smb://nas/share  ·  sftp://ime@server/putanja\nLozinku unesi samo u sistemski dijalog za prijavu."),
            "smb://",text("Connect", "Poveži se"),
        );
    }

    pub fn load_servers(&self) {
        self.update_servers(None);
    }
    pub fn remove_server(&self, uri: &str) {
        self.update_servers(Some((uri, false)));
    }

    fn update_servers(&self, change: Option<(&str, bool)>) -> bool {
        let Some(path) = tools::Settings::path().map(|p| p.with_file_name("servers.conf")) else {
            self.flash(text(
                "No configuration directory",
                "Nema foldera za podešavanja",
            ));
            return false;
        };
        match self.update_servers_at(&path, change) {
            Ok(()) => true,
            Err(e) => {
                self.flash(&fm_core::local_format!(
                    "Saved servers — {e}",
                    "Sačuvani serveri — {e}"
                ));
                false
            }
        }
    }

    fn update_servers_at(&self, path: &Path, change: Option<(&str, bool)>) -> std::io::Result<()> {
        let mut list = servers::load(path)?;
        if let Some((uri, add)) = change {
            if add {
                if !list.iter().any(|s| s == uri) {
                    list.push(uri.into())
                }
            } else {
                list.retain(|s| s != uri);
            }
            servers::save(path, &list)?;
        }
        let rows: Vec<slint::SharedString> = list.into_iter().map(Into::into).collect();
        self.with_win(|w| {
            w.global::<UiState>()
                .set_servers(ModelRc::new(VecModel::from(rows)))
        });
        Ok(())
    }

    pub(super) fn connect_to(&self, uri: String) {
        let save = self
            .with_win_ret(|w| {
                let g = w.global::<UiState>();
                g.set_dialog_value("".into());
                g.get_remember_server()
            })
            .unwrap_or(false);
        let Some(uri) = servers::address(&uri) else {
            self.info_dialog(
                text("Invalid address", "Neispravna adresa"),
                text(
                    "Use smb://nas/share or sftp://user@host/path without a password.",
                    "Unesi smb://nas/share ili sftp://ime@server/putanja bez lozinke.",
                ),
            );
            return;
        };
        if save {
            if !servers::supported(&uri) {
                self.info_dialog(
                    text("Saved servers", "Sačuvani serveri"),
                    text(
                        "Only SFTP and SMB addresses can be saved.",
                        "Možeš sačuvati samo SFTP i SMB adrese.",
                    ),
                );
                return;
            }
            if !self.update_servers(Some((&uri, true))) {
                return;
            }
        }
        self.open_server(uri);
    }

    pub fn open_server(&self, uri: String) {
        let (pane, tab, origin) = {
            let ws = self.ws.borrow();
            (ws.active, ws.tab().id(), ws.tab().path.clone())
        };
        let seq = {
            let mut l = self.local.borrow_mut();
            l.server_seq += 1;
            l.server_seq
        };
        self.flash(text("Connecting…", "Povezivanje…"));
        std::thread::spawn(move || {
            let res = volumes::mount_uri(&uri);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    ui.refresh_places();
                    if ui.local.borrow().server_seq != seq {
                        return;
                    }
                    let unchanged = {
                        let ws = ui.ws.borrow();
                        let t = ws.panes[pane].tab();
                        t.id() == tab && t.path == origin
                    };
                    match res {
                        Ok(dir) => {
                            ui.flash(text("Connected", "Veza je uspostavljena"));
                            if unchanged {
                                ui.navigate(pane, dir);
                            }
                        }
                        Err(e) if matches!(ui.local.borrow().mode, Mode::Normal) => {
                            ui.info_dialog(text("Could not connect", "Ne mogu da se povežem"), &e);
                        }
                        Err(e) => ui.flash(&e),
                    }
                })
            });
        });
    }

    /// Sidebar click on Network / Applications.
    pub fn open_place(&self, path: PathBuf) {
        let pane = self.ws.borrow().active;
        let seq = {
            let mut l = self.local.borrow_mut();
            l.place_seq += 1;
            l.place_seq
        };
        let origin = self.ws.borrow().panes[pane].tab().path.clone();
        std::thread::spawn(move || {
            let result = if path == fm_core::appmenu::tree_root() {
                fm_core::appmenu::refresh()
                    .map(|p| (p, false))
                    .map_err(|e| e.to_string())
            } else {
                if path == trashbin::files_dir() {
                    let _ = std::fs::create_dir_all(&path);
                }
                std::fs::metadata(&path)
                    .map(|m| (path.clone(), m.is_file()))
                    .map_err(|e| {
                        if path == volumes::gvfs_root() {
                            fm_core::i18n::text(
                                "No network mounts. Install gvfs and connect to a server.",
                                "Nema mrežnih diskova. Instaliraj gvfs i poveži se sa serverom.",
                            )
                            .into()
                        } else {
                            e.to_string()
                        }
                    })
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if ui.local.borrow().place_seq != seq
                        || ui.ws.borrow().panes[pane].tab().path != origin
                    {
                        return;
                    }
                    match result {
                        Ok((p, true)) => open_external(&p),
                        Ok((p, false)) => ui.navigate(pane, p),
                        Err(e) => ui.flash(&e),
                    }
                })
            });
        });
    }

    // ───────────────────────── drag & drop ─────────────────────────

    /// What a drag started *now* would carry. Slint arms a `DragArea` on press only when its
    /// data is non-empty, so this always holds at least a placeholder text; the paths make
    /// the drag meaningful to other applications too (skipped for huge selections).
    pub fn update_drag_data(&self) -> Vec<PathBuf> {
        let paths = self.ws.borrow().tab().target_paths();
        let mut data = slint::DataTransfer::default();
        let label = paths
            .first()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "wavefiles".into());
        data.set_plain_text(label.into());
        if !paths.is_empty() && paths.len() <= 1000 {
            data.set_file_paths(&paths);
        }
        self.with_win(|w| w.global::<UiState>().set_drag_data(data));
        paths
    }

    pub fn drag_started(&self, pane: usize) {
        if self.drag_timer.running() {
            self.drag_timer.set_interval(Duration::from_millis(8));
        }
        let paths = self.ws.borrow().panes[pane].tab().target_paths();
        let label = match paths.as_slice() {
            [p] => name_of(p),
            _ => fm_core::local_format!("{} items", "Broj stavki — {}", paths.len()),
        };
        let dirs_only = !paths.is_empty()
            && self.ws.borrow().panes[pane]
                .tab()
                .target_entries()
                .iter()
                .all(|e| e.is_dir());
        self.local.borrow_mut().drag = Some((pane, paths));
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_drag_label(label.as_str().into());
            g.set_dragging(true);
            g.set_drag_dirs(dirs_only);
        });
    }

    pub fn drag_ended(&self) {
        self.local.borrow_mut().drag = None;
        self.with_win(|w| w.global::<UiState>().set_dragging(false));
    }

    /// Drop of the drag in flight. `action`: 1 = copy (Ctrl held), anything else = move.
    /// Plain drops between panes / tabs / places ask "copy or move?"; Ctrl copies at once and a
    /// drop onto a folder of the pane it came from just moves.
    pub fn drop_on(&self, target: DropTarget, action: i32) {
        let Some((src_pane, srcs)) = self.local.borrow_mut().drag.take() else {
            self.flash(fm_core::i18n::text(
                "Dropping files from other applications is not supported yet",
                "Prevlačenje iz drugih programa nije podržano",
            ));
            return;
        };
        if matches!(target, DropTarget::Bookmarks) {
            self.add_bookmarks(&srcs);
            return;
        }
        let (dst, same_pane) = {
            let ws = self.ws.borrow();
            match &target {
                DropTarget::Pane(p) => (Some(ws.panes[*p].tab().path.clone()), *p == src_pane),
                DropTarget::Folder(p, row) => {
                    let t = ws.panes[*p].tab();
                    (
                        t.entry_at(*row)
                            .filter(|e| e.is_dir())
                            .map(|e| t.path_of(e)),
                        *p == src_pane,
                    )
                }
                DropTarget::Tab(p, i) => (ws.panes[*p].tabs.get(*i).map(|t| t.path.clone()), false),
                DropTarget::Path(p) => (Some(p.clone()), false),
                DropTarget::Bookmarks => (None, false),
            }
        };
        let Some(dst) = dst else { return };
        if dst == trashbin::files_dir() && matches!(target, DropTarget::Path(_)) {
            let srcs: Vec<PathBuf> = srcs
                .into_iter()
                .filter(|p| !trashbin::is_inside(p))
                .collect();
            if !srcs.is_empty() {
                self.run_op(Op::Trash(srcs));
            }
            return;
        }
        let on_bookmark_row =
            matches!(target, DropTarget::Path(_)) && self.place_cfg().is_user(&dst);
        let all_dirs: Vec<PathBuf> = if on_bookmark_row {
            let ws = self.ws.borrow();
            let tab = ws.panes[src_pane].tab();
            let dirs: HashSet<_> = tab
                .target_entries()
                .iter()
                .filter(|e| e.is_dir())
                .map(|e| tab.path_of(e))
                .collect();
            srcs.iter().filter(|p| dirs.contains(*p)).cloned().collect()
        } else {
            vec![]
        };
        if on_bookmark_row && !srcs.is_empty() && all_dirs.len() == srcs.len() {
            self.add_bookmarks(&all_dirs); // folders on a bookmark: a shortcut, never a move into it
            return;
        }
        // dropping onto the folder the items already live in (or onto themselves) is a no-op
        let srcs: Vec<PathBuf> = srcs
            .into_iter()
            .filter(|s| *s != dst && s.parent() != Some(dst.as_path()))
            .collect();
        if srcs.is_empty() {
            if on_bookmark_row && !all_dirs.is_empty() {
                self.add_bookmarks(&all_dirs);
            } else {
                self.flash(fm_core::i18n::text(
                    "Already in that folder",
                    "Već se nalazi u tom folderu",
                ));
            }
            return;
        }
        if fm_core::archive::is_inside(&dst) {
            return self.perform_drop(src_pane, srcs, dst, true);
        }
        if action == 1 || same_pane || self.settings().drop_no_ask {
            self.perform_drop(src_pane, srcs, dst, action == 1);
            return;
        }
        let name = dst
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| dst.display().to_string());
        let n = srcs.len();
        let what = if n == 1 {
            name_of(&srcs[0])
        } else {
            fm_core::local_format!("{n} items", "Broj stavki — {n}")
        };
        let mk = |copy| MenuAct::Drop {
            pane: src_pane,
            srcs: srcs.clone(),
            dst: dst.clone(),
            copy,
        };
        let mut items = vec![
            (
                fm_core::local_format!("Move {what} to “{name}”", "Premesti {what} u „{name}“"),
                Some(mk(false)),
            ),
            (
                fm_core::local_format!("Copy {what} to “{name}”", "Kopiraj {what} u „{name}“"),
                Some(mk(true)),
            ),
        ];
        if on_bookmark_row && !all_dirs.is_empty() {
            // the Bookmarks box is also where folders are *added*: dropping on one of its rows
            // would otherwise only ever move into that row's folder
            items.insert(
                0,
                (
                    fm_core::local_format!("Add {what} to Bookmarks", "Dodaj {what} u obeleživače"),
                    Some(MenuAct::AddBookmarks(all_dirs)),
                ),
            );
        }
        items.push(("-".into(), None));
        items.push((fm_core::i18n::text("Cancel", "Otkaži").into(), None));
        self.present_menu(items, -1.0, -1.0);
    }

    pub(super) fn perform_drop(
        &self,
        src_pane: usize,
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        copy: bool,
    ) {
        self.ws.borrow_mut().panes[src_pane]
            .tab_mut()
            .clear_selection();
        self.refresh_pane(src_pane);
        self.transfer(srcs, dst, !copy);
    }

    // ───────────────────────── thumbnails ─────────────────────────

    /// A worker finished a thumbnail (UI thread). Arrivals are bursty, so redraw the grids
    /// once per 60 ms instead of once per image.
    /// Thumbnails arrive one by one from the workers; every 60 ms the grid lines that show
    /// them are refreshed — only those. (A reset of the whole grid here made the Gallery
    /// rebuild every visible tile ~15 times a second while scrolling into new pictures.)
    pub fn thumb_arrived(
        &self,
        key: fm_core::thumbs::ThumbKey,
        thumb: Option<fm_core::thumbs::Thumb>,
    ) {
        self.local.borrow_mut().thumbs_new.push(key.path.clone());
        self.thumbs.insert(key, thumb);
        if self.local.borrow().thumb_timer.running() {
            return;
        }
        self.local.borrow().thumb_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(60),
            || {
                with_ui(|ui| {
                    let arrived = std::mem::take(&mut ui.local.borrow_mut().thumbs_new);
                    if arrived.is_empty() {
                        return;
                    }
                    let arrived: HashSet<PathBuf> = arrived.into_iter().collect();
                    for p in 0..2 {
                        let rows: Vec<usize> = {
                            let ws = ui.ws.borrow();
                            let pane = &ws.panes[p];
                            let t = pane.tab();
                            if !pane.view_mode.is_grid() && !fm_core::gallery::is_root(&t.path) {
                                continue;
                            }
                            t.view
                                .iter()
                                .enumerate()
                                .filter(|&(_, &i)| i & fm_core::tab::HEADER == 0)
                                .filter(|&(_, &i)| {
                                    arrived.contains(&t.path.join(t.entries[i as usize].os_name()))
                                })
                                .map(|(r, _)| r)
                                .collect()
                        };
                        if !rows.is_empty() {
                            ui.grids[p].changed(&rows);
                        }
                    }
                })
            },
        );
    }

    // ───────────────────────── open with ─────────────────────────

    /// Shift+Enter: look the applications up on a worker, then show the picker.
    pub fn open_with_dialog(&self) {
        let path = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            t.focused().map(|e| t.path_of(e))
        };
        let Some(path) = path else { return };
        std::thread::spawn(move || {
            let (mime, found) = apps::apps_for_path(&path);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| ui.show_open_with(path, mime, found));
            });
        });
    }

    pub(super) fn show_open_with(&self, path: PathBuf, mime: String, found: Vec<App>) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return; // the user already opened something else meanwhile
        }
        if found.is_empty() {
            self.flash(&fm_core::local_format!(
                "No application is registered for {mime}",
                "Nema registrovanog programa za {mime}"
            ));
            return;
        }
        let items: Vec<slint::SharedString> = found
            .iter()
            .map(|a| {
                if a.is_default {
                    format!("{}   (default)", a.name).into()
                } else {
                    a.name.as_str().into()
                }
            })
            .collect();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.open_dialog(
            DialogAction::OpenWith(path, found),
            3,
            fm_core::i18n::text("Open with", "Otvori pomoću"),
            &format!("{name}  ·  {mime}"),
            "",
            fm_core::i18n::text("Open", "Otvori"),
        );
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_items(ModelRc::new(VecModel::from(items)));
            g.set_dialog_index(0);
        });
    }

    pub(super) fn launch(&self, app: &App, path: &Path) {
        let (app, path) = (app.clone(), path.to_owned());
        std::thread::spawn(move || {
            if let Err(e) =
                Self::check_document(&path).and_then(|_| Self::start_application(&app, &path))
            {
                let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.flash(&e)));
            }
        });
    }
    pub(super) fn start_application(app: &App, path: &Path) -> Result<(), String> {
        let (prog, args) = apps::command_for(app, path).ok_or(fm_core::i18n::text(
            "Broken Exec line in the .desktop file",
            "Neispravan red Exec u fajlu .desktop",
        ))?;
        let spawned = Command::new(&prog)
            .args(&args)
            .current_dir(path.parent().unwrap_or(Path::new("/")))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => {
                return Err(fm_core::local_format!(
                    "Could not start {}: {e}",
                    "Ne mogu da pokrenem {} — {e}",
                    app.name
                ))
            }
        }
        Ok(())
    }
}

#[cfg(all(test, slint_inspect))]
mod server_tests {
    use super::*;
    use i_slint_backend_testing::ElementHandle;
    use std::cell::RefCell;

    fn setup() -> (MainWindow, Rc<Ui>) {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let ui = Ui::new(&w, Workspace::new("/left".into(), "/right".into(), false));
        crate::wire(&w, &ui);
        w.show().unwrap();
        (w, ui)
    }
    #[test]
    fn saved_row_reconnects_with_full_address() {
        let (w, ui) = setup();
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("servers.conf");
        let uri = "sftp://ana@example.invalid:2222/home/ana/photos";
        for _ in 0..2 {
            ui.update_servers_at(&p, Some((uri, true))).unwrap();
        }
        let g = w.global::<UiState>();
        g.set_servers(ModelRc::default());
        ui.update_servers_at(&p, None).unwrap();
        assert_eq!(g.get_servers().row_count(), 1);
        let opened = Rc::new(RefCell::new(String::new()));
        let result = opened.clone();
        g.on_open_server(move |s| *result.borrow_mut() = s.to_string());
        ElementHandle::find_by_accessible_label(&w, uri)
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*opened.borrow(), uri);
        let u = ui.clone();
        let file = p.clone();
        g.on_remove_server(move |s| {
            u.update_servers_at(&file, Some((s.as_str(), false)))
                .unwrap()
        });
        ElementHandle::find_by_accessible_label(&w, "Remove saved address")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(servers::load(&p).unwrap().is_empty());
        assert_eq!(g.get_servers().row_count(), 0);
    }
    #[test]
    fn remember_is_opt_in_and_invalid_uri_does_not_connect() {
        let (w, ui) = setup();
        ElementHandle::find_by_accessible_label(&w, "Connect to server…")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        let g = w.global::<UiState>();
        assert!(g.get_server_dialog() && !g.get_remember_server());
        ElementHandle::find_by_accessible_label(&w, "Save SFTP or SMB address in sidebar")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(g.get_remember_server());
        g.set_dialog_value("smb://user:secret@host/share".into());
        ui.dialog_accept();
        assert_eq!(ui.local.borrow().server_seq, 0);
        assert!(g.get_dialog_value().is_empty());
        assert!(!g.get_dialog_message().contains("secret"));
        ui.dialog_cancel();
        ui.connect_dialog();
        assert!(!g.get_remember_server());
    }
}
