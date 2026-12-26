use super::*;

impl Ui {
    // ───────────────────────── navigation ─────────────────────────

    pub fn set_active(&self, pane: usize) {
        if self.ws.borrow().active != pane {
            self.ws.borrow_mut().active = pane;
            self.refresh_chrome();
            self.follow_preview();
        }
    }

    pub fn navigate(&self, pane: usize, path: PathBuf) {
        self.ws.borrow_mut().panes[pane].tab_mut().navigate(path);
        self.after_nav(pane);
    }

    /// After the active tab of `pane` changed directory.
    pub fn after_nav(&self, pane: usize) {
        self.load(pane);
        self.refresh_pane(pane);
        self.refresh_chrome();
        self.sync_watches();
        self.follow_preview();
    }

    pub fn nav_history(&self, back: bool) {
        let p = self.ws.borrow().active;
        let moved = {
            let mut ws = self.ws.borrow_mut();
            let t = ws.tab_mut();
            if back {
                t.go_back()
            } else {
                t.go_forward()
            }
        };
        if moved {
            self.after_nav(p);
        }
    }

    pub fn nav_up(&self) {
        let p = self.ws.borrow().active;
        let moved = self.ws.borrow_mut().tab_mut().go_up();
        if moved {
            self.after_nav(p);
        }
    }

    /// Mouse press on a row. Double-click is detected here, not in Slint: a click re-renders the
    /// list, which recreates the row widgets, so a per-widget double-click never sees pair up.
    pub fn mouse_press(&self, pane: usize, row: usize, ctrl: bool, shift: bool) {
        self.set_active(pane);
        let now = Instant::now();
        let double = {
            let mut l = self.local.borrow_mut();
            let d = !ctrl
                && !shift
                && matches!(l.last_click, Some((p, r, t)) if p == pane && r == row && now.duration_since(t) < Duration::from_millis(450));
            l.last_click = if d { None } else { Some((pane, row, now)) };
            d
        };
        if double {
            self.open_row(pane, row);
        } else {
            let changed = {
                let mut ws = self.ws.borrow_mut();
                let t = ws.panes[pane].tab_mut();
                let before = (t.cursor, t.selection.clone());
                // pressing a row that is already part of a multi-selection keeps it, so
                // the press can become a drag of the whole selection
                let keeps = !ctrl && !shift && t.selection.len() > 1 && {
                    t.entry_at(row)
                        .is_some_and(|e| t.selection.contains(&e.name))
                };
                if keeps {
                    t.cursor = row;
                    t.cursor_shown = true;
                } else {
                    t.click(row, ctrl, shift);
                }
                changed_rows(t, &before)
            };
            self.refresh_light(pane, changed);
            let paths = self.update_drag_data();
            crate::native_drag::row_pressed(self, paths);
        }
    }

    /// Cursor/selection changed but the listing did not: update the chrome and repaint just
    /// the affected rows (`None` = too many to be worth diffing → full reset).
    pub(super) fn refresh_light(&self, pane: usize, changed: Option<Vec<usize>>) {
        let Some(rows) = changed else {
            return self.after_cursor_move(pane);
        };
        let lay = self.grids[pane].lines();
        let meta = {
            let ws = self.ws.borrow();
            build_meta(&ws, pane, None, Some(&lay))
        };
        self.meta.set_row_data(pane, meta);
        self.rows[pane].changed(&rows);
        self.grids[pane].changed(&rows);
        self.refresh_chrome();
        self.follow_preview();
    }

    pub fn open_row(&self, pane: usize, row: usize) {
        if self.ws.borrow().panes[pane].tab().header_at(row).is_some() {
            return self.toggle_group(pane, row);
        }
        let target = {
            let mut ws = self.ws.borrow_mut();
            let t = ws.panes[pane].tab_mut();
            t.set_cursor(row, false);
            t.current().map(|e| (t.path_of(e), e.is_dir()))
        };
        match target {
            Some((p, true)) => self.navigate(pane, p),
            Some((p, false)) => match fm_core::appmenu::launcher_at(&p) {
                Some(l) => self.launch_app(&l),
                None if p
                    .file_name()
                    .is_some_and(|n| fm_core::archive::is_browsable(&n.to_string_lossy())) =>
                {
                    self.open_archive(pane, p)
                }
                None => self.open_or_ask(&p),
            },
            None => {}
        }
    }

    /// Open a file, unless opening would start it (a program, a script, a .desktop file):
    /// then ask first. A downloaded file must never run just because it was double-clicked.
    pub(super) fn open_or_ask(&self, p: &Path) {
        let p = p.to_owned();
        std::thread::spawn(move || {
            let what = fm_core::runguard::classify(&p);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if matches!(ui.local.borrow().mode, Mode::Normal) {
                        match what {
                            Some(kind) => ui.ask_launch(&p, kind),
                            None => ui.open_file(&p),
                        }
                    }
                })
            });
        });
    }
    pub(super) fn ask_launch(&self, p: &Path, what: fm_core::runguard::Runnable) {
        use fm_core::runguard::Runnable;
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (title, msg, choices) = match &what {
            Runnable::Program => (
                fm_core::i18n::text("Run program?", "Pokrenuti program?"),
                fm_core::local_format!(
                    "“{name}” is a program. Run it only if you trust where it came from.",
                    "„{name}“ je program. Pokreni ga samo ako veruješ izvoru."
                ),
                vec![RunChoice::Cancel, RunChoice::Run, RunChoice::Terminal],
            ),
            Runnable::Script(interp) => (
                fm_core::i18n::text("Run script?", "Pokrenuti skriptu?"),
                fm_core::local_format!(
                    "“{name}” is a script ({interp}). Run it only if you trust where it came from.",
                    "„{name}“ je skripta ({interp}). Pokreni je samo ako veruješ izvoru."
                ),
                vec![
                    RunChoice::Cancel,
                    RunChoice::Text,
                    RunChoice::Run,
                    RunChoice::Terminal,
                ],
            ),
            Runnable::Desktop(Some(l)) => (
                fm_core::i18n::text("Start application?", "Pokrenuti aplikaciju?"),
                fm_core::local_format!(
                    "“{name}” is an application launcher, not a document.\nName: {}\nRuns: {}",
                    "„{name}“ je pokretač aplikacije.\nNaziv: {}\nPokreće: {}",
                    l.name,
                    l.exec
                ),
                vec![RunChoice::Cancel, RunChoice::Text, RunChoice::Run],
            ),
            Runnable::Desktop(None) => (
                fm_core::i18n::text("Launcher file", "Pokretač aplikacije"),
                fm_core::local_format!(
                    "“{name}” is a launcher (.desktop) file that does not start a program here.",
                    "„{name}“ je fajl pokretača (.desktop) koji ovde ne pokreće program."
                ),
                vec![RunChoice::Cancel, RunChoice::Text],
            ),
        };
        let labels: Vec<slint::SharedString> = choices
            .iter()
            .map(|c| match c {
                RunChoice::Run => fm_core::i18n::text("Run", "Pokreni"),
                RunChoice::Terminal => {
                    fm_core::i18n::text("Run in terminal", "Pokreni u terminalu")
                }
                RunChoice::Text => fm_core::i18n::text("Open as text", "Otvori kao tekst"),
                RunChoice::Cancel => fm_core::i18n::text("Cancel", "Otkaži"),
            })
            .map(Into::into)
            .collect();
        self.open_dialog(
            DialogAction::Run(p.to_path_buf(), what, choices),
            3,
            title,
            &msg,
            "",
            "OK",
        );
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_items(ModelRc::new(VecModel::from(labels)));
            g.set_dialog_index(0); // Enter alone cancels
        });
    }

    pub(super) fn run_choice(
        &self,
        p: &Path,
        what: fm_core::runguard::Runnable,
        choice: RunChoice,
    ) {
        use fm_core::runguard::Runnable;
        let dir = p.parent().unwrap_or(Path::new("/")).to_path_buf();
        let file = p.to_string_lossy().into_owned();
        match (choice, what) {
            (RunChoice::Cancel, _) => {}
            (RunChoice::Text, _) => match apps::apps_for_mime("text/plain").into_iter().next() {
                Some(app) => self.launch(&app, p),
                None => self.flash(fm_core::i18n::text(
                    "No text editor found for text/plain (set one in Properties → Open with)",
                    "Nema uređivača za text/plain. Izaberi ga u Svojstva → Otvori pomoću",
                )),
            },
            (RunChoice::Run, Runnable::Desktop(Some(l))) => self.launch_app(&l),
            (RunChoice::Run, _) => {
                self.spawn_detached(
                    &tools::Cmd {
                        prog: file,
                        args: vec![],
                    },
                    &dir,
                );
            }
            (RunChoice::Terminal, _) => {
                self.run_in_terminal(&[file], &dir);
            }
        }
    }

    /// Open a file with the program chosen for its type (mimeapps.list); xdg-open when none
    /// is chosen.
    pub(super) fn open_file(&self, p: &Path) {
        let path = p.to_owned();
        std::thread::spawn(move || {
            let r = Self::check_document(&path).and_then(|_| {
                fm_core::recent::record(&path);
                let (_, apps) = apps::apps_for_path(&path);
                if let Some(app) = apps.into_iter().find(|a| a.is_default) {
                    Self::start_application(&app, &path)
                } else {
                    open_external(&path);
                    Ok(())
                }
            });
            if let Err(e) = r {
                let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.flash(&e)));
            }
        });
    }

    pub(super) fn check_document(p: &Path) -> Result<(), String> {
        let m = std::fs::metadata(p).map_err(|e| e.to_string())?;
        if m.is_file() || m.is_dir() {
            Ok(())
        } else {
            Err(fm_core::local_format!(
                "Cannot open special file: {}",
                "Ne mogu da otvorim poseban fajl — {}",
                name_of(p)
            ))
        }
    }

    /// Enter on a zip / tar / 7z: unpack it (once) into the cache on a worker and show it.
    pub(super) fn open_archive(&self, pane: usize, archive: PathBuf) {
        self.flash(fm_core::i18n::text("Opening archive…", "Otvaranje arhive…"));
        std::thread::spawn(move || {
            let res = fm_core::archive::open(&archive);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| match res {
                    Ok(dir) => ui.navigate(pane, dir),
                    Err(e) => {
                        ui.info_dialog(fm_core::i18n::text("Open archive", "Otvori arhivu"), &e)
                    }
                })
            });
        });
    }

    /// Opened archives are shown read-only: say so instead of failing with "permission denied".
    pub(super) fn refuse_in_archive(&self, dir: &Path) -> bool {
        if fm_core::archive::is_inside(dir) {
            self.flash(fm_core::i18n::text(
                "Only adding and removing files in ZIP and TAR is supported",
                "U ZIP i TAR arhivama možeš samo da dodaš i ukloniš stavke.",
            ));
            true
        } else {
            false
        }
    }

    /// Nothing is written into the trash folder directly: items there need their .trashinfo
    /// (and its name), or Restore cannot put them back.
    pub(super) fn refuse_in_trash(&self, dir: &Path) -> bool {
        if fm_core::gallery::is_root(dir) {
            self.flash(fm_core::i18n::text(
                "Gallery only shows pictures from your folders — open a folder to add files",
                "Galerija prikazuje slike iz tvojih foldera. Za dodavanje fajlova otvori folder.",
            ));
            return true;
        }
        if fm_core::recent::is_root(dir) {
            self.flash(fm_core::i18n::text(
                "Recent only lists the files you used — open a folder to add files",
                "Nedavno prikazuje korišćene fajlove. Za dodavanje fajlova otvori folder.",
            ));
            return true;
        }
        if trashbin::is_inside(dir) {
            self.flash(fm_core::i18n::text(
                "The trash only takes items through Delete — use Restore to take them out",
                "Za slanje u kantu koristi Delete, a za vraćanje izaberi Vrati.",
            ));
            true
        } else {
            false
        }
    }

    /// Start an application from the Applications tree.
    pub(super) fn launch_app(&self, l: &fm_core::appmenu::Launcher) {
        let Some((prog, args)) = fm_core::appmenu::launch_args(&l.exec) else {
            return;
        };
        let home = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/"));
        let ok = if l.terminal {
            // console programs (htop, …) run inside the chosen terminal
            let mut full = vec![prog];
            full.extend(args);
            self.run_in_terminal(&full, &home)
        } else {
            self.spawn_detached(&tools::Cmd { prog, args }, &home)
        };
        if ok {
            self.flash(&fm_core::local_format!(
                "Starting {}…",
                "Pokretanje {}…",
                l.name
            ));
        } else {
            self.flash(&fm_core::local_format!(
                "Could not start {}",
                "Ne mogu da pokrenem {}",
                l.name
            ));
        }
    }

    pub fn open_current(&self) {
        let (pane, row) = {
            let ws = self.ws.borrow();
            (ws.active, ws.tab().cursor)
        };
        self.open_row(pane, row);
    }

    /// Ctrl+Enter: a folder opens in a new tab of the active pane, a file opens normally.
    pub fn open_current_in_new_tab(&self) {
        let (pane, dir) = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            (
                ws.active,
                t.focused().filter(|e| e.is_dir()).map(|e| t.path_of(e)),
            )
        };
        match dir {
            Some(path) => {
                self.ws.borrow_mut().panes[pane].new_tab(path);
                self.set_active(pane);
                self.after_nav(pane);
            }
            None => self.open_current(),
        }
    }
}
