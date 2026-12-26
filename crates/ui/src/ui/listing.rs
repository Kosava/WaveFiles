use super::*;

impl Ui {
    // ───────────────────────── refreshing the view ─────────────────────────

    pub fn refresh_pane(&self, p: usize) {
        let editing = match self.local.borrow().mode {
            Mode::PathEdit(i) => Some(i),
            _ => None,
        };
        self.rows[p].reset();
        self.grids[p].reset();
        let lay = self.grids[p].lines();
        let meta = {
            let ws = self.ws.borrow();
            build_meta(&ws, p, editing, Some(&lay))
        }; // borrow released *before* Slint is poked
        self.meta.set_row_data(p, meta);
    }

    pub fn refresh_panes(&self) {
        self.refresh_pane(0);
        self.refresh_pane(1);
    }

    pub fn refresh_all(&self) {
        self.refresh_panes();
        self.refresh_chrome();
    }

    /// Toolbar state + status bar for the active pane.
    pub fn refresh_chrome(&self) {
        struct S {
            dual: bool,
            sidebar: bool,
            active: i32,
            can_back: bool,
            can_forward: bool,
            can_up: bool,
            hidden: bool,
            view_mode: i32,
            filter: String,
            path: String,
            left: String,
            disk: String,
        }
        let s = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            let total = t.item_count();
            let items = if fm_core::i18n::sr() {
                format!(
                    "{} {}",
                    fmt::group_digits(total),
                    fm_core::i18n::items(total)
                )
            } else {
                format!(
                    "{} item{}",
                    fmt::group_digits(total),
                    if total == 1 { "" } else { "s" }
                )
            };
            // like Explorer / OpenXplorer: "90 items  |  1 item selected  2.30 MB";
            // with nothing selected, the item under the cursor counts as the selection
            let mut left = if !t.selection.is_empty() {
                let (n, bytes) = t.selection_summary();
                let size = if bytes > 0 {
                    format!("  {}", fmt::format_size(bytes))
                } else {
                    String::new()
                };
                if fm_core::i18n::sr() {
                    format!("{items}   |   Označeno — {}{size}", fmt::group_digits(n))
                } else {
                    format!(
                        "{items}   |   {} item{} selected{size}",
                        fmt::group_digits(n),
                        if n == 1 { "" } else { "s" }
                    )
                }
            } else if let Some(e) = t.focused() {
                let what = if e.is_dir() {
                    "1 folder"
                } else {
                    fm_core::i18n::text("1 item", "1 stavka")
                };
                let size = if e.is_dir() {
                    String::new()
                } else {
                    format!("  {}", fmt::format_size(e.size))
                };
                fm_core::local_format!(
                    "{items}   |   {what} selected{size}",
                    "{items}   |   Označeno — {what}{size}"
                )
            } else {
                items
            };
            if t.loading {
                left.push_str(fm_core::i18n::text("  · loading…", "  · učitavanje…"));
            }
            S {
                dual: ws.dual,
                sidebar: ws.sidebar,
                active: ws.active as i32,
                can_back: !t.back.is_empty(),
                can_forward: !t.forward.is_empty(),
                can_up: t.path.parent().is_some(),
                hidden: t.show_hidden,
                view_mode: view_code(ws.pane().view_mode),
                filter: t.filter.clone(),
                path: t.path.to_string_lossy().into_owned(),
                left,
                disk: t
                    .disk
                    .map(|d| {
                        fm_core::local_format!(
                            "{} free of {}",
                            "{} slobodno od {}",
                            fmt::format_size(d.free),
                            fmt::format_size(d.total)
                        )
                    })
                    .unwrap_or_default(),
            }
        };
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dual(s.dual);
            g.set_sidebar(s.sidebar);
            g.set_active_pane(s.active);
            g.set_can_back(s.can_back);
            g.set_can_forward(s.can_forward);
            g.set_can_up(s.can_up);
            g.set_show_hidden(s.hidden);
            g.set_view_mode(s.view_mode);
            if g.get_filter_text().as_str() != s.filter {
                g.set_filter_text(s.filter.as_str().into());
            }
            g.set_active_path(s.path.as_str().into());
            g.set_status_left(s.left.as_str().into());
            g.set_status_disk(s.disk.as_str().into());
        });
    }

    pub fn flash(&self, msg: &str) {
        self.with_win(|w| w.global::<UiState>().set_status_msg(msg.into()));
        self.local.borrow().status_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(6),
            || {
                with_ui(|ui| ui.with_win(|w| w.global::<UiState>().set_status_msg("".into())));
            },
        );
    }

    // ───────────────────────── loading ─────────────────────────

    /// (Re)load the active tab of `pane` on a worker thread.
    pub fn load(&self, pane: usize) {
        let idx = self.ws.borrow().panes[pane].active;
        self.load_tab(pane, idx);
    }

    pub fn load_tab(&self, pane: usize, tab: usize) {
        let mut ws = self.ws.borrow_mut();
        if ws.panes[pane].active == tab {
            let default = ViewMode::from_name(&self.settings().default_view);
            self.local
                .borrow()
                .folder_views
                .restore(&mut ws.panes[pane], default);
        }
        if timing_on() {
            let id = ws.panes[pane].tabs[tab].id();
            self.local
                .borrow_mut()
                .load_started
                .insert(id, std::time::Instant::now());
        }
        ws.panes[pane].tabs[tab].begin_load(|id, ev| {
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.on_load_event(id, ev)));
        });
        let t = &ws.panes[pane].tabs[tab];
        if t.search.is_none()
            && (t.path.starts_with(volumes::gvfs_root())
                || matches!(
                    places::mount_of(&t.path),
                    Some((
                        _,
                        _,
                        PlaceKind::Network | PlaceKind::Device | PlaceKind::Drive
                    ))
                ))
        {
            Self::read_deadline(t.id(), t.generation(), t.entries.len(), false);
        }
    }

    fn read_deadline(id: u64, gen: u64, count: usize, warned: bool) {
        Timer::single_shot(Duration::from_secs(if warned { 7 } else { 1 }), move || {
            with_ui(|ui| {
                let mut ws = ui.ws.borrow_mut();
                let Some((p, t)) = ws.locate(id) else { return };
                let active = ws.panes[p].active == t;
                let tab = &mut ws.panes[p].tabs[t];
                if !tab.loading || tab.generation() != gen {
                    return;
                }
                let next = tab.entries.len();
                let stalled = count == next;
                let expired = warned && stalled && tab.expire_read(gen);
                drop(ws);
                if !expired {
                    Self::read_deadline(id, gen, next, stalled);
                }
                if active && stalled {
                    ui.refresh_pane(p);
                    ui.refresh_chrome();
                    ui.flash(if expired {
                        fm_core::i18n::text(
                            "Storage read timed out. Refresh to retry.",
                            "Čitanje diska je isteklo. Osveži prikaz za novi pokušaj.",
                        )
                    } else {
                        fm_core::i18n::text("Waiting for storage…", "Čekanje na disk…")
                    });
                }
            })
        });
    }

    pub fn on_load_event(&self, id: u64, ev: LoadEvent) {
        let failed = matches!(ev, LoadEvent::Failed { .. });
        let done = matches!(ev, LoadEvent::Done { .. });
        let mut search_done: Option<usize> = None;
        let refresh = {
            let mut ws = self.ws.borrow_mut();
            let Some((p, t)) = ws.locate(id) else { return };
            let changed = ws.panes[p].tabs[t].apply(ev);
            let visible = ws.panes[p].active == t;
            let tab = &ws.panes[p].tabs[t];
            if done && changed && visible && tab.search.is_some() && !tab.loading {
                search_done = Some(tab.item_count());
            }
            (changed && visible).then_some((p, p == ws.active))
        };
        if failed && refresh.is_some() {
            let (path, gen) = {
                let ws = self.ws.borrow();
                let (p, t) = ws.locate(id).unwrap();
                let tab = &ws.panes[p].tabs[t];
                (tab.path.clone(), tab.generation())
            };
            std::thread::spawn(move || {
                if let Some(up) = nearest_existing(&path) {
                    let _ = slint::invoke_from_event_loop(move || {
                        with_ui(|ui| {
                            let mut ws = ui.ws.borrow_mut();
                            let Some((p, t)) = ws.locate(id) else { return };
                            let tab = &mut ws.panes[p].tabs[t];
                            if tab.generation() != gen || tab.path != path {
                                return;
                            }
                            tab.navigate(up);
                            drop(ws);
                            ui.load_tab(p, t);
                            ui.refresh_pane(p);
                            ui.sync_watches();
                        })
                    });
                }
            });
        }
        if (done || failed) && timing_on() {
            if let Some(t0) = self.local.borrow_mut().load_started.remove(&id) {
                let n = self
                    .ws
                    .borrow()
                    .locate(id)
                    .map_or(0, |(p, t)| self.ws.borrow().panes[p].tabs[t].item_count());
                eprintln!(
                    "[timing] listed and shown {n} items in {:.0} ms",
                    t0.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
        if let Some(n) = search_done {
            self.flash(&match n {
                0 => fm_core::i18n::text(
                    "No results — Esc returns to the folder",
                    "Nema rezultata — Esc vraća u folder",
                )
                .to_owned(),
                n if n >= fm_core::search::MAX_RESULTS => {
                    fm_core::local_format!(
                        "Stopped at {n} results — narrow the search",
                        "Pretraga je zaustavljena na {n} rezultata. Suzi pretragu."
                    )
                }
                n => fm_core::local_format!(
                    "Found {n} — Esc returns to the folder",
                    "Pronađeno — {n}. Esc vraća u folder"
                ),
            });
        }
        if let Some((p, is_active)) = refresh {
            self.refresh_pane(p);
            if is_active {
                self.refresh_chrome();
            }
        }
    }

    /// Reload every tab (any pane) that shows one of `dirs`.
    pub fn reload_dirs(&self, dirs: &[PathBuf]) {
        // the Gallery is a view of many folders: only the pictures of `dirs` are looked at again
        let mut shown_now = Vec::new();
        {
            let mut ws = self.ws.borrow_mut();
            for (p, pane) in ws.panes.iter_mut().enumerate() {
                let active = pane.active;
                for (t, tab) in pane.tabs.iter_mut().enumerate() {
                    if fm_core::gallery::is_root(&tab.path)
                        && !tab.loading
                        && tab.gallery_update(dirs)
                        && t == active
                    {
                        shown_now.push(p);
                    }
                }
            }
        }
        for p in shown_now {
            self.refresh_pane(p);
        }
        let trash_dirs = trashbin::all_files_dirs();
        let targets: Vec<(usize, usize)> = {
            let ws = self.ws.borrow();
            let mut v = vec![];
            for (p, pane) in ws.panes.iter().enumerate() {
                for (t, tab) in pane.tabs.iter().enumerate() {
                    // the Trash view lists the trash of every drive
                    let trash_view =
                        trashbin::is_root(&tab.path) && dirs.iter().any(|d| trash_dirs.contains(d));
                    // Recent lists files from everywhere: any change may concern it (cheap to read)
                    let recent_view = fm_core::recent::is_root(&tab.path) && !dirs.is_empty();
                    if dirs.contains(&tab.path) || trash_view || recent_view {
                        v.push((p, t));
                    }
                }
            }
            v
        };
        for (p, t) in targets {
            self.load_tab(p, t);
            if self.ws.borrow().panes[p].active == t {
                self.refresh_pane(p);
            }
        }
        self.refresh_chrome();
    }
}
