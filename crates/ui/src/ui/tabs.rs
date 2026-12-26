use super::*;

impl Ui {
    // ───────────────────────── tabs ─────────────────────────

    pub fn new_tab(&self, pane: usize) {
        {
            let mut ws = self.ws.borrow_mut();
            let path = ws.panes[pane].tab().path.clone();
            ws.panes[pane].new_tab(path);
        }
        self.set_active(pane);
        self.after_nav(pane);
    }

    pub fn close_tab(&self, pane: usize, idx: usize) {
        let (last, dual) = {
            let ws = self.ws.borrow();
            (ws.panes[pane].tabs.len() <= 1, ws.dual)
        };
        if last {
            if dual {
                // the last tab of one side of the split: close that side, the other fills the window
                {
                    let mut ws = self.ws.borrow_mut();
                    ws.dual = false;
                    ws.active = 1 - pane;
                }
                self.refresh_all();
                self.with_win(|w| w.invoke_focus_main());
                self.flash(fm_core::i18n::text(
                    "Second pane closed",
                    "Drugi panel je zatvoren.",
                ));
            } else {
                self.flash(fm_core::i18n::text(
                    "This is the last tab",
                    "Ovo je poslednja kartica",
                ));
            }
            return;
        }
        let closed = self.ws.borrow_mut().panes[pane].close_tab(idx);
        if closed {
            self.load(pane); // refresh whatever tab became active
            self.refresh_pane(pane);
            self.refresh_chrome();
            self.sync_watches();
        }
    }

    /// Middle click on a folder: a new tab right after the current one, which stays in front.
    pub fn open_in_background_tab(&self, pane: usize, row: usize) {
        let dir = {
            let ws = self.ws.borrow();
            let t = ws.panes[pane].tab();
            t.entry_at(row).filter(|e| e.is_dir()).map(|e| t.path_of(e))
        };
        let Some(dir) = dir else { return };
        let title = name_of(&dir);
        {
            let mut ws = self.ws.borrow_mut();
            let p = &mut ws.panes[pane];
            let keep = p.active;
            p.new_tab(dir);
            p.active = keep;
        }
        // the shown tab stays as it is; the new one loads when it is opened.
        // The tab strip lives in the pane's meta: rebuild it.
        self.refresh_pane(pane);
        self.refresh_chrome();
        self.flash(&fm_core::local_format!(
            "Opened “{title}” in a new tab",
            "„{title}“ je otvoreno u novoj kartici"
        ));
    }

    pub fn reopen_tab(&self) {
        let p = self.ws.borrow().active;
        if self.ws.borrow_mut().panes[p].reopen_closed() {
            self.after_nav(p);
        } else {
            self.flash(fm_core::i18n::text(
                "No closed tab to reopen",
                "Nema zatvorenih kartica za vraćanje",
            ));
        }
    }

    pub fn activate_tab(&self, pane: usize, idx: usize) {
        self.set_active(pane);
        if self.ws.borrow_mut().panes[pane].set_active(idx) {
            self.after_nav(pane);
        }
    }

    pub fn cycle_tab(&self, next: bool) {
        let p = self.ws.borrow().active;
        {
            let mut ws = self.ws.borrow_mut();
            if next {
                ws.panes[p].next_tab()
            } else {
                ws.panes[p].prev_tab()
            }
        }
        self.after_nav(p);
    }

    // ───────────────────────── cursor / selection ─────────────────────────

    /// Mouse or keyboard moved the cursor in `pane`.
    pub fn after_cursor_move(&self, pane: usize) {
        self.refresh_pane(pane);
        self.refresh_chrome();
        self.follow_preview();
    }

    // ───────────────────────── path bar & filter ─────────────────────────

    pub fn start_path_edit(&self, pane: usize) {
        self.set_active(pane);
        let path = self.ws.borrow().panes[pane].tab().path.clone();
        // the Applications tree and the trash are shown by their address, not their folder
        let text = fm_core::appmenu::uri_of(&path)
            .or_else(|| trashbin::uri_of(&path))
            .or_else(|| fm_core::gallery::is_root(&path).then(|| fm_core::gallery::URI.to_owned()))
            .or_else(|| fm_core::recent::is_root(&path).then(|| fm_core::recent::URI.to_owned()))
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.local.borrow_mut().mode = Mode::PathEdit(pane);
        self.clear_completions();
        self.with_win(|w| {
            w.global::<UiState>()
                .set_path_edit_text(text.as_str().into())
        });
        self.refresh_pane(pane);
    }

    // ── address-bar completion ──

    pub(super) fn clear_completions(&self) {
        {
            let mut l = self.local.borrow_mut();
            l.comp = None;
            l.comp_seq += 1; // an answer still on its way is stale now
        }
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_completions(ModelRc::new(VecModel::<slint::SharedString>::default()));
            g.set_comp_index(-1);
        });
    }

    /// The text of the path box changed: look up the folders that continue it (worker thread,
    /// a network mount can be slow); only the newest answer is shown.
    pub fn path_edited(&self, text: String) {
        let pane = match self.local.borrow().mode {
            Mode::PathEdit(p) => p,
            _ => return,
        };
        let base = self.ws.borrow().panes[pane].tab().path.clone();
        let home = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .unwrap_or_default();
        let seq = {
            let mut l = self.local.borrow_mut();
            l.comp_seq += 1;
            l.comp_seq
        };
        std::thread::spawn(move || {
            let c = fm_core::pathcomp::complete(&text, &base, &home);
            let _ =
                slint::invoke_from_event_loop(move || with_ui(|ui| ui.completions_ready(seq, c)));
        });
    }

    pub(super) fn completions_ready(&self, seq: u64, c: fm_core::pathcomp::Completion) {
        if self.local.borrow().comp_seq != seq
            || !matches!(self.local.borrow().mode, Mode::PathEdit(_))
        {
            return;
        }
        let names: Vec<slint::SharedString> = c.names.iter().map(|n| n.as_str().into()).collect();
        self.local.borrow_mut().comp = Some(c);
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_completions(ModelRc::new(VecModel::from(names)));
            g.set_comp_index(-1);
        });
    }

    /// Put the suggestion into the box (ending in `/`, so the next level is offered at once).
    pub(super) fn apply_completion(&self, name: &str) {
        let Some(text) = self.local.borrow().comp.as_ref().map(|c| c.apply(name)) else {
            return;
        };
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_path_edit_text(text.as_str().into());
            g.set_path_caret_tick(g.get_path_caret_tick() + 1);
        });
        self.path_edited(text);
    }

    pub fn completion_picked(&self, i: i32) {
        let name = {
            let l = self.local.borrow();
            usize::try_from(i)
                .ok()
                .and_then(|i| l.comp.as_ref()?.names.get(i).cloned())
        };
        if let Some(n) = name {
            self.apply_completion(&n);
        }
    }

    /// Tab / Up / Down inside the path box (`key`: "tab", "up", "down").
    pub fn path_key(&self, key: &str) {
        let (names, common, prefix_len) = {
            let l = self.local.borrow();
            match &l.comp {
                Some(c) if !c.names.is_empty() => {
                    (c.names.clone(), c.common_prefix(), c.prefix.len())
                }
                _ => return,
            }
        };
        let cur = self
            .with_win_ret(|w| w.global::<UiState>().get_comp_index())
            .unwrap_or(-1);
        let last = names.len() as i32 - 1;
        let set = |i: i32| {
            self.with_win(|w| w.global::<UiState>().set_comp_index(i));
        };
        match key {
            "down" => set(if cur >= last { last } else { cur + 1 }),
            "up" => set((cur - 1).max(-1)),
            _ => {
                if let Some(n) = usize::try_from(cur).ok().and_then(|i| names.get(i)) {
                    // a highlighted suggestion: take it
                    self.apply_completion(n);
                } else if names.len() == 1 {
                    self.apply_completion(&names[0]);
                } else if common.len() > prefix_len {
                    // several matches: extend to what they share (like a shell), keep the list
                    let text = self
                        .local
                        .borrow()
                        .comp
                        .as_ref()
                        .map(|c| format!("{}{}", c.dir_text, common));
                    if let Some(text) = text {
                        self.with_win(|w| {
                            let g = w.global::<UiState>();
                            g.set_path_edit_text(text.as_str().into());
                            g.set_path_caret_tick(g.get_path_caret_tick() + 1);
                        });
                        self.path_edited(text);
                    }
                } else {
                    set(0); // nothing more to extend: start walking the list
                }
            }
        }
    }

    pub fn end_path_edit(&self) {
        let pane = match self.local.borrow().mode {
            Mode::PathEdit(p) => Some(p),
            _ => None,
        };
        if let Some(p) = pane {
            self.local.borrow_mut().mode = Mode::Normal;
            self.clear_completions();
            self.refresh_pane(p);
            self.with_win(|w| w.invoke_focus_main());
        }
    }

    pub fn submit_path(&self, pane: usize, text: &str) {
        // Enter on a highlighted suggestion goes to that folder
        let picked = {
            let i = self
                .with_win_ret(|w| w.global::<UiState>().get_comp_index())
                .unwrap_or(-1);
            let l = self.local.borrow();
            usize::try_from(i).ok().and_then(|i| {
                let c = l.comp.as_ref()?;
                Some(c.apply(c.names.get(i)?))
            })
        };
        self.clear_completions();
        let text = picked.as_deref().unwrap_or(text).trim();
        if let Some(p) = fm_core::appmenu::path_of_uri(text) {
            self.end_path_edit();
            self.set_active(pane);
            if p == fm_core::appmenu::tree_root() {
                self.open_place(p); // rebuilt first
            } else {
                let _ = fm_core::appmenu::refresh();
                self.navigate(pane, p);
            }
            self.with_win(|w| w.invoke_focus_main());
            return;
        }
        if text.trim_end_matches('/') == fm_core::recent::URI.trim_end_matches('/')
            || text == "recent:"
        {
            self.end_path_edit();
            self.navigate(pane, fm_core::recent::root());
            self.with_win(|w| w.invoke_focus_main());
            return;
        }
        if text.trim_end_matches('/') == fm_core::gallery::URI.trim_end_matches('/')
            || text == "gallery:"
        {
            self.end_path_edit();
            self.navigate(pane, fm_core::gallery::root());
            self.with_win(|w| w.invoke_focus_main());
            return;
        }
        if let Some(p) = trashbin::path_of_uri(text) {
            self.end_path_edit();
            let _ = std::fs::create_dir_all(trashbin::files_dir());
            self.navigate(pane, p);
            self.with_win(|w| w.invoke_focus_main());
            return;
        }
        let expanded = if text == "~" || text.starts_with("~/") {
            let home = directories::BaseDirs::new()
                .map(|b| b.home_dir().to_path_buf())
                .unwrap_or_default();
            home.join(text.trim_start_matches('~').trim_start_matches('/'))
        } else {
            PathBuf::from(text)
        };
        let base = self.ws.borrow().panes[pane].tab().path.clone();
        let abs = if expanded.is_absolute() {
            expanded
        } else {
            base.join(expanded)
        };
        // lexical clean-up only (no I/O): drops trailing '/', '.' and resolves '..'
        let mut clean = PathBuf::new();
        for c in abs.components() {
            match c {
                std::path::Component::ParentDir => {
                    clean.pop();
                }
                std::path::Component::CurDir => {}
                c => clean.push(c),
            }
        }
        self.local.borrow_mut().mode = Mode::Normal;
        self.navigate(pane, clean);
        self.with_win(|w| w.invoke_focus_main());
    }

    pub fn focus_filter(&self) {
        self.with_win(|w| w.invoke_focus_filter());
    }

    /// A letter typed in the file list: append it to the filter and continue typing there.
    pub fn type_to_filter(&self, ch: char) {
        let mut text = self.ws.borrow().tab().filter.clone();
        text.push(ch);
        self.with_win(|w| {
            w.global::<UiState>().set_filter_text(text.as_str().into());
            w.invoke_focus_filter_end();
        });
        self.apply_filter(&text);
    }

    pub fn apply_filter(&self, text: &str) {
        let p = self.ws.borrow().active;
        self.ws.borrow_mut().tab_mut().set_filter(text);
        self.refresh_pane(p);
        self.refresh_chrome();
    }

    // ───────────────────────── view toggles ─────────────────────────

    pub fn toggle_dual(&self) {
        {
            let mut ws = self.ws.borrow_mut();
            ws.dual = !ws.dual;
        }
        self.refresh_chrome();
    }

    /// The sidebar's edge was dragged (`px`), or double-clicked (`< 0`: back to the default).
    pub fn sidebar_resized(&self, px: f32) {
        let mut s = self.settings();
        s.sidebar_width = if px < 0.0 { 0 } else { px.round() as u32 };
        let shown = s.sidebar_px();
        self.with_win(|w| w.global::<UiState>().set_sidebar_width(shown as f32));
        if let Err(e) = s.save() {
            self.flash(&fm_core::local_format!(
                "Could not save the sidebar width: {e}",
                "Ne mogu da sačuvam širinu bočne trake — {e}"
            ));
        }
        self.local.borrow_mut().settings = Some(s);
    }

    pub fn toggle_sidebar(&self) {
        {
            let mut ws = self.ws.borrow_mut();
            ws.sidebar = !ws.sidebar;
        }
        self.refresh_chrome();
    }

    /// Ctrl+Shift+G: next view mode (details → list → icons → thumbnails).
    pub fn toggle_view(&self) {
        let next = match self.ws.borrow().pane().view_mode {
            ViewMode::Details => ViewMode::List,
            ViewMode::List => ViewMode::Icons,
            ViewMode::Icons => ViewMode::Grid,
            ViewMode::Grid => ViewMode::Details,
        };
        self.apply_view(next);
    }

    /// Toolbar buttons: 0 details, 1 thumbnails, 2 icons, 3 compact list.
    pub fn set_view(&self, code: i32) {
        self.apply_view(match code {
            1 => ViewMode::Grid,
            2 => ViewMode::Icons,
            3 => ViewMode::List,
            _ => ViewMode::Details,
        });
    }

    pub(super) fn apply_view(&self, mode: ViewMode) {
        self.ws.borrow_mut().pane_mut().view_mode = mode;
        self.local
            .borrow_mut()
            .folder_views
            .remember(self.ws.borrow().pane());
        self.refresh_all();
    }

    pub fn toggle_hidden(&self) {
        {
            let mut ws = self.ws.borrow_mut();
            let new = !ws.tab().show_hidden;
            for pane in ws.panes.iter_mut() {
                for t in pane.tabs.iter_mut() {
                    if t.show_hidden != new {
                        t.toggle_hidden();
                    }
                }
            }
        }
        self.refresh_all();
    }

    pub fn sort_by(&self, pane: usize, col: i32) {
        self.ws.borrow_mut().panes[pane]
            .tab_mut()
            .toggle_sort(SortKey::from_index(col));
        self.local
            .borrow_mut()
            .folder_views
            .remember(&self.ws.borrow().panes[pane]);
        self.refresh_pane(pane);
    }

    pub fn set_grid_cols(&self, pane: usize, cols: usize) {
        if self.grids[pane].cols() != cols {
            self.grids[pane].set_cols(cols);
            self.refresh_pane(pane);
        }
    }
}
