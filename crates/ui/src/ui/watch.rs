use super::*;

impl Ui {
    // ───────────────────────── live updates (inotify) ─────────────────────────

    pub(super) fn init_watcher(&self) {
        use notify::EventKind::{Create, Modify, Remove};
        let w = notify::recommended_watcher(|res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if !matches!(ev.kind, Create(_) | Remove(_) | Modify(_)) {
                return;
            }
            let mut dirs: Vec<PathBuf> = Vec::new();
            for p in &ev.paths {
                dirs.push(p.clone());
                if let Some(par) = p.parent() {
                    dirs.push(par.to_path_buf());
                }
            }
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.on_fs_event(dirs)));
        });
        match w {
            Ok(mut w) => {
                let (tx, rx) = std::sync::mpsc::channel::<HashSet<PathBuf>>();
                self.local.borrow_mut().watcher = Some(tx);
                std::thread::spawn(move || {
                    use notify::{RecursiveMode, Watcher};
                    let mut have = HashSet::<PathBuf>::new();
                    while let Ok(mut want) = rx.recv() {
                        for newer in rx.try_iter() {
                            want = newer;
                        }
                        for p in have.difference(&want) {
                            let _ = w.unwatch(p);
                        }
                        have.retain(|p| want.contains(p));
                        for p in want {
                            if !have.contains(&p)
                                && w.watch(&p, RecursiveMode::NonRecursive).is_ok()
                            {
                                have.insert(p);
                            }
                        }
                    }
                });
            }
            Err(e) => eprintln!("file watching disabled: {e}"),
        }
    }

    /// Watch exactly the directories that are currently on screen.
    pub fn sync_watches(&self) {
        let want: HashSet<PathBuf> = {
            let ws = self.ws.borrow();
            let mut w: HashSet<PathBuf> = ws.panes.iter().map(|p| p.tab().path.clone()).collect();
            if ws.panes.iter().any(|p| trashbin::is_root(&p.tab().path)) {
                w.extend(trashbin::all_files_dirs());
            }
            w
        };
        let mut l = self.local.borrow_mut();
        if let Some(tx) = &l.watcher {
            let _ = tx.send(want.clone());
        }
        l.watched = want;
    }

    pub fn on_fs_event(&self, dirs: Vec<PathBuf>) {
        let mut l = self.local.borrow_mut();
        for d in dirs {
            if l.watched.contains(&d) {
                l.pending_reload.insert(d);
            }
        }
        if l.pending_reload.is_empty() {
            return;
        }
        // debounce: a burst of events (big copy, git checkout …) causes one reload
        l.fs_timer
            .start(TimerMode::SingleShot, Duration::from_millis(350), || {
                with_ui(|ui| {
                    let dirs: Vec<PathBuf> = ui.local.borrow_mut().pending_reload.drain().collect();
                    if !dirs.is_empty() {
                        ui.reload_dirs(&dirs);
                    }
                })
            });
    }

    pub fn allow_close(&self) -> bool {
        let l = self.local.borrow();
        if !l.queue.is_empty() {
            drop(l);
            self.flash(fm_core::i18n::text(
                "Finish or cancel queued transfers before closing",
                "Završi ili otkaži prenose na čekanju pre zatvaranja",
            ));
            return false;
        }
        if !self.busy() {
            return true;
        }
        drop(l);
        self.flash(fm_core::i18n::text(
            "Operation still active. Wait or press Cancel, then close after it finishes.",
            "Operacija je u toku. Sačekaj ili je otkaži, pa zatvori prozor.",
        ));
        false
    }

    pub fn quit(&self) {
        if self.allow_close() {
            let _ = slint::quit_event_loop();
        }
    }

    // ───────────────────────── groups (Today / Yesterday … / months) ─────────────────────────

    /// Collapse or expand the group whose header is at `row`.
    pub fn toggle_group(&self, pane: usize, row: usize) {
        if self.ws.borrow_mut().panes[pane].tab_mut().toggle_group(row) {
            self.after_cursor_move(pane);
        }
    }

    /// A click on a group header: the arrow collapses / expands, the rest selects the group.
    pub fn group_clicked(&self, pane: usize, row: usize, arrow: bool, ctrl: bool) {
        self.set_active(pane);
        if arrow {
            return self.toggle_group(pane, row);
        }
        let now = Instant::now();
        let double = {
            let mut l = self.local.borrow_mut();
            let d = matches!(l.last_click, Some((p, r, t)) if p == pane && r == row && now.duration_since(t) < Duration::from_millis(450));
            l.last_click = if d { None } else { Some((pane, row, now)) };
            d
        };
        if double {
            return self.toggle_group(pane, row);
        }
        self.ws.borrow_mut().panes[pane]
            .tab_mut()
            .select_group(row, ctrl);
        self.after_cursor_move(pane);
        self.update_drag_data();
    }

    /// Group by date on/off for the active pane's folder (remembered per folder).
    pub fn set_grouping(&self, by: fm_core::grouping::GroupBy) {
        let pane = self.ws.borrow().active;
        self.ws.borrow_mut().tab_mut().set_group_by(by);
        self.after_cursor_move(pane);
    }

    /// Collapse (`true`) or expand every group of the active pane.
    pub fn collapse_all_groups(&self, collapse: bool) {
        let pane = self.ws.borrow().active;
        {
            let mut ws = self.ws.borrow_mut();
            let t = ws.tab_mut();
            let gids: Vec<u32> = (0..t.view.len())
                .filter_map(|r| t.header_at(r))
                .map(|h| h.gid)
                .collect();
            if collapse {
                t.collapsed.extend(gids);
            } else {
                t.collapsed.clear();
            }
            t.rebuild_view(true);
            t.set_cursor(0, false);
        }
        self.after_cursor_move(pane);
    }

    /// Grid view: the row ↑/↓ (`d` lines) lands on, keeping the column where possible.
    /// `None` when the pane is not grouped (plain `cols` steps do the job then).
    pub fn grid_line_target(&self, pane: usize, d: isize) -> Option<usize> {
        use crate::model::Line;
        let lay = self.grids[pane].lines();
        let ws = self.ws.borrow();
        let t = ws.panes[pane].tab();
        let gallery = fm_core::gallery::is_root(&t.path);
        if (!t.is_grouped() && !gallery) || lay.lines.is_empty() {
            return None;
        }
        let gap = if gallery {
            crate::model::GALLERY_GAP
        } else {
            0.0
        };
        let li = crate::model::line_of(&lay.lines, t.cursor)?;
        // the middle of the cursor's tile; the target line's tile under it wins
        let x =
            lay.x_of(li, t.cursor, gap) + lay.widths.get(t.cursor).copied().unwrap_or(0.0) / 2.0;
        let to = (li as isize + d).clamp(0, lay.lines.len() as isize - 1) as usize;
        Some(match lay.lines[to] {
            Line::Header(r) => r,
            Line::Cells(a, b) => (a..b)
                .find(|&i| lay.x_of(to, i, gap) + lay.widths[i] + gap / 2.0 >= x)
                .unwrap_or(b - 1),
        })
    }

    /// The Gallery pane's width changed: its justified rows are laid out again.
    /// The grid of `pane` scrolled to `top` (px) with `h` px visible.
    pub fn grid_scrolled(&self, pane: usize, top: f32, h: f32) {
        if pane < 2 {
            self.grids[pane].scrolled(top, h);
        }
    }

    pub fn set_grid_width(&self, pane: usize, px: f32) {
        if pane < 2 {
            self.grids[pane].set_width(px);
            let lay = self.grids[pane].lines();
            let meta = {
                let ws = self.ws.borrow();
                build_meta(&ws, pane, None, Some(&lay))
            };
            self.meta.set_row_data(pane, meta);
        }
    }

    /// `Some(columns)` when the active pane is in grid view.
    pub fn grid_cols_of_active(&self) -> Option<usize> {
        let ws = self.ws.borrow();
        (ws.pane().view_mode.is_grid() || fm_core::gallery::is_root(&ws.tab().path))
            .then(|| self.grids[ws.active].cols())
    }
}
