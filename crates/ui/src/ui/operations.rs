use super::*;

#[derive(Clone)]
pub(super) struct Transfer {
    srcs: Vec<PathBuf>,
    dst: PathBuf,
    is_move: bool,
}

impl Local {
    fn remove_transfer(&mut self, index: usize) {
        if index == 0 && self.checking_transfer {
            self.checking_transfer = false;
            self.checking = false;
        }
        self.queue.remove(index);
    }

    fn begin_transfer_check(&mut self) -> Option<(u64, Transfer)> {
        if self.busy() || !matches!(self.mode, Mode::Normal) {
            return None;
        }
        let transfer = self.queue.front()?.clone();
        self.checking_transfer = true;
        self.checking = true;
        self.check_seq += 1;
        Some((self.check_seq, transfer))
    }
    fn busy(&self) -> bool {
        self.job.is_some() || self.checking || self.auxiliary_writes != 0
    }
}

impl Ui {
    fn sync_queue(&self) {
        let l = self.local.borrow();
        let labels: Vec<slint::SharedString> = l
            .queue
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let action = if t.is_move {
                    fm_core::i18n::text("Move", "Premesti")
                } else {
                    fm_core::i18n::text("Copy", "Kopiraj")
                };
                let state = if i == 0 && l.checking_transfer {
                    fm_core::i18n::text("Checking", "Provera")
                } else {
                    fm_core::i18n::text("Queued", "Na čekanju")
                };
                let name = t.srcs.first().map(|p| name_of(p)).unwrap_or_default();
                format!(
                    "{state}  ·  {action}  {}  ({})  →  {}",
                    name,
                    t.srcs.len(),
                    t.dst.display()
                )
                .into()
            })
            .collect();
        if labels.is_empty() {
            l.queue_timer.stop();
        } else if !l.queue_timer.running() {
            l.queue_timer
                .start(TimerMode::Repeated, Duration::from_millis(180), || {
                    with_ui(|ui| ui.pump_queue())
                });
        }
        drop(l);
        self.with_win(|w| {
            w.global::<UiState>()
                .set_queued(ModelRc::new(VecModel::from(labels)))
        });
    }
    pub fn cancel_queued(&self, index: usize) {
        self.local.borrow_mut().remove_transfer(index);
        self.sync_queue();
    }
    pub fn toggle_pause(&self) {
        let mut l = self.local.borrow_mut();
        let paused = !l.paused;
        let Some(job) = &l.job else { return };
        job.set_paused(paused);
        l.paused = paused;
        drop(l);
        self.with_win(|w| w.global::<UiState>().set_job_paused(paused));
    }

    // ───────────────────────── file operations ─────────────────────────

    pub(crate) fn busy(&self) -> bool {
        self.local.borrow().busy()
    }

    pub fn run_op(&self, op: Op) {
        if self.busy() {
            self.flash(fm_core::i18n::text(
                "Another operation is still running",
                "Druga operacija je u toku",
            ));
            return;
        }
        if let Op::Move { srcs, .. } = &op {
            if self
                .ws
                .borrow()
                .clipboard
                .as_ref()
                .is_some_and(|c| c.cut && c.paths == *srcs)
            {
                self.local.borrow_mut().cut_in_flight = srcs.clone();
            }
        }
        let pausable = matches!(op, Op::Sync(_) | Op::Copy { .. } | Op::Move { .. });
        let handle = jobs::spawn(op, |ev| {
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.on_job_event(ev)));
        });
        self.local.borrow_mut().job = Some(handle);
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_job_pausable(pausable);
            g.set_job_paused(false);
            g.set_job_active(true);
            g.set_job_progress(0.0);
            g.set_job_label(fm_core::i18n::text("Working…", "Obrada…").into());
        });
    }

    pub fn on_job_event(&self, ev: JobEvent) {
        match ev {
            JobEvent::Progress(id, p) => {
                if self.local.borrow().job.as_ref().map(|j| j.id) != Some(id) {
                    return;
                }
                let label = if p.items_total > 1 {
                    format!("{}  ({}/{})", p.label, p.items_done, p.items_total)
                } else {
                    p.label.clone()
                };
                self.with_win(|w| {
                    let g = w.global::<UiState>();
                    g.set_job_progress(p.fraction());
                    g.set_job_label(label.as_str().into());
                });
            }
            JobEvent::Finished(id, o) => {
                if self.local.borrow().job.as_ref().map(|j| j.id) != Some(id) {
                    return;
                }
                self.local.borrow_mut().job = None;
                self.local.borrow_mut().paused = false;
                let cut = std::mem::take(&mut self.local.borrow_mut().cut_in_flight);
                if !cut.is_empty() {
                    let mut ws = self.ws.borrow_mut();
                    if let Some(c) = ws.clipboard.as_mut().filter(|c| c.cut && c.paths == cut) {
                        c.paths.retain(|p| !o.completed_moves.contains(p));
                        if c.paths.is_empty() {
                            ws.clipboard = None;
                        }
                    }
                }
                self.with_win(|w| w.global::<UiState>().set_job_active(false));
                if let Some(u) = o.undo {
                    self.ws.borrow_mut().undo.push(u);
                }
                match &o.error {
                    Some(e) => self.flash(&fm_core::local_format!("Error: {e}", "Greška — {e}")),
                    None => self.flash(&o.summary),
                }
                self.reload_dirs(&o.dirs);
                self.refresh_places();
            }
        }
    }

    pub fn cancel_job(&self) {
        if let Some(j) = self.local.borrow().job.as_ref() {
            j.cancel();
            self.with_win(|w| w.global::<UiState>().set_job_pausable(false));
        }
    }

    /// F5 / F6: act on the selection, destination = directory of the other pane.
    pub fn copy_move_to_other(&self, cut: bool) {
        let (srcs, dst, dual) = {
            let ws = self.ws.borrow();
            (ws.tab().target_paths(), ws.opposite_dir(), ws.dual)
        };
        if !dual {
            self.flash(fm_core::i18n::text(
                "Open the second pane or use Copy and Paste",
                "Otvori drugi panel ili koristi Kopiraj i Nalepi",
            ));
            return;
        }
        if srcs.is_empty() {
            self.flash(fm_core::i18n::text(
                "Nothing selected",
                "Ništa nije označeno",
            ));
            return;
        }
        self.ws.borrow_mut().tab_mut().clear_selection();
        let p = self.ws.borrow().active;
        self.refresh_pane(p);
        self.transfer(srcs, dst, cut);
    }

    /// Copy (or move) into `dst`; when names are already taken there, ask first.
    pub fn transfer(&self, srcs: Vec<PathBuf>, dst: PathBuf, is_move: bool) {
        if fm_core::archive::is_inside(&dst) {
            return self.request_archive_edit(dst, srcs, fm_core::archive::Change::Add);
        }
        if self.refuse_in_trash(&dst) {
            return;
        }
        // moving *out of* the trash would leave its .trashinfo behind: copy (Restore moves)
        let is_move = is_move && !srcs.iter().any(|s| trashbin::is_inside(s));
        // moving out of an archive would mean deleting inside it: copy instead
        let is_move = is_move && !srcs.iter().any(|s| fm_core::archive::is_inside(s));
        if srcs.is_empty() {
            return;
        }
        self.local
            .borrow_mut()
            .queue
            .push_back(Transfer { srcs, dst, is_move });
        self.sync_queue();
        self.pump_queue();
    }
    fn pump_queue(&self) {
        let Some((seq, Transfer { srcs, dst, is_move })) =
            self.local.borrow_mut().begin_transfer_check()
        else {
            return;
        };
        self.sync_queue();
        Timer::single_shot(Duration::from_secs(8), move || {
            with_ui(|ui| {
                let l = ui.local.borrow();
                if l.checking && l.check_seq == seq {
                    drop(l);
                    ui.cancel_queued(0);
                    ui.flash(fm_core::i18n::text(
                        "Destination check timed out. No transfer started.",
                        "Provera odredišta je istekla. Prenos nije pokrenut.",
                    ));
                }
            })
        });
        std::thread::spawn(move || {
            let taken = fm_core::ops::conflicts(&srcs, &dst);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    {
                        let mut l = ui.local.borrow_mut();
                        if !l.checking || l.check_seq != seq {
                            return;
                        }
                        l.checking = false;
                        l.checking_transfer = false;
                    }
                    if !matches!(ui.local.borrow().mode, Mode::Normal) || ui.busy() {
                        ui.sync_queue();
                        return;
                    }
                    ui.cancel_queued(0);
                    ui.confirm_transfer(srcs, dst, is_move, taken);
                })
            });
        });
    }
    pub(super) fn confirm_transfer(
        &self,
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        is_move: bool,
        taken: Vec<PathBuf>,
    ) {
        if taken.is_empty() {
            self.start_transfer(srcs, dst, is_move, OnConflict::KeepBoth);
            return;
        }
        let names: Vec<String> = taken
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        let shown = names.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
        let more = if names.len() > 4 {
            fm_core::local_format!(" and {} more", " i još {}", names.len() - 4)
        } else {
            String::new()
        };
        let folder = dst
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| dst.display().to_string());
        let title = if names.len() == 1 {
            fm_core::local_format!(
                "“{}” is already in “{folder}”",
                "„{}“ već postoji u folderu „{folder}“",
                names[0]
            )
        } else {
            fm_core::local_format!(
                "{} items are already in “{folder}”",
                "Broj postojećih stavki u folderu „{folder}“ — {}",
                names.len()
            )
        };
        let items: Vec<slint::SharedString> = vec![
            fm_core::i18n::text(
                "Replace   — merge folders, old files go to the trash",
                "Zameni — spoji foldere i pošalji stare fajlove u kantu",
            )
            .into(),
            fm_core::i18n::text(
                "Skip   — leave these where they are",
                "Preskoči — ostavi stavke na mestu",
            )
            .into(),
            fm_core::i18n::text(
                "Keep both   — the new ones get “(copy)” in their name",
                "Zadrži oba — novim fajlovima dodaj „(copy)“",
            )
            .into(),
        ];
        self.open_dialog(
            DialogAction::Conflict { srcs, dst, is_move },
            3,
            &title,
            &format!("{shown}{more}"),
            "",
            if is_move {
                fm_core::i18n::text("Move", "Premesti")
            } else {
                fm_core::i18n::text("Copy", "Kopiraj")
            },
        );
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_items(ModelRc::new(VecModel::from(items)));
            g.set_dialog_index(0);
        });
    }

    pub(super) fn start_transfer(
        &self,
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        is_move: bool,
        on_conflict: OnConflict,
    ) {
        self.run_op(if is_move {
            Op::Move {
                srcs,
                dst,
                on_conflict,
            }
        } else {
            Op::Copy {
                srcs,
                dst,
                on_conflict,
            }
        });
    }

    pub fn clipboard_set(&self, cut: bool) {
        let paths = self.ws.borrow().tab().target_paths();
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        {
            crate::file_clipboard::publish(paths.clone(), cut, |ok| {
                if !ok {
                    let _ = slint::invoke_from_event_loop(|| {
                        with_ui(|ui| {
                            ui.flash(fm_core::i18n::text(
                                "System clipboard unavailable. Internal clipboard only.",
                                "Sistemska privremena memorija nije dostupna. Koristi se interna.",
                            ))
                        })
                    });
                }
            });
        }
        self.ws.borrow_mut().clipboard = Some(Clipboard { paths, cut });
        self.flash(&fm_core::local_format!(
            "{} item(s) {}",
            "Broj stavki — {} ({})",
            n,
            if cut {
                fm_core::i18n::text("cut", "isečeno")
            } else {
                fm_core::i18n::text("copied", "kopirano")
            }
        ));
    }

    /// "Copy as path": the full paths as text, one per line, quoted when they need it.
    ///
    /// wl-copy / xclip when installed (the text stays after SlintCommander closes), otherwise
    /// the window's own clipboard — it used to do nothing but show a hint then.
    pub(super) fn copy_as_path(&self, paths: &[PathBuf]) {
        use std::io::Write;
        if paths.is_empty() {
            return;
        }
        let body = tools::paths_as_text(paths);
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        // the window first: right away, whatever is installed; the tool (if any) then takes over
        self.with_win(|w| w.invoke_copy_text(body.as_str().into()));
        if let Some(cmd) = tools::text_clipboard_cmd(&tools::on_path, wayland) {
            if let Ok(mut child) = Command::new(&cmd.prog)
                .args(&cmd.args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                let text = body.clone();
                std::thread::spawn(move || {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(text.as_bytes());
                    }
                    let _ = child.wait();
                });
            }
        }
        let shown = if body.chars().count() > 60 {
            format!("{}…", body.chars().take(60).collect::<String>())
        } else {
            body.clone()
        };
        self.flash(&match paths.len() {
            1 => fm_core::local_format!("Copied: {shown}", "Kopirano — {shown}"),
            n => fm_core::local_format!(
                "{n} paths copied, one per line",
                "Kopirane putanje — {n}, svaka u novom redu"
            ),
        });
    }

    pub fn clipboard_paste(&self) {
        use crate::file_clipboard::Content;
        let (clip, dst) = {
            let ws = self.ws.borrow();
            (ws.clipboard.clone(), ws.tab().path.clone())
        };
        if self.local.borrow().checking {
            self.flash(fm_core::i18n::text(
                "Please wait for the current check",
                "Sačekaj da se provera završi",
            ));
            return;
        }
        let seq = {
            let mut l = self.local.borrow_mut();
            l.check_seq += 1;
            l.checking = true;
            l.check_seq
        };
        Timer::single_shot(Duration::from_secs(5), move || {
            with_ui(|ui| {
                let mut l = ui.local.borrow_mut();
                if l.checking && l.check_seq == seq {
                    l.checking = false;
                    drop(l);
                    ui.flash(fm_core::i18n::text(
                        "Clipboard timed out",
                        "Čitanje privremene memorije je isteklo",
                    ));
                }
            })
        });
        crate::file_clipboard::fetch(move |result| {
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    let mut l = ui.local.borrow_mut();
                    if !l.checking || l.check_seq != seq {
                        return;
                    }
                    l.checking = false;
                    drop(l);
                    match result {
                        Ok(Some(Content::New(data))) => {
                            if ui.refuse_in_archive(&dst) || ui.refuse_in_trash(&dst) {
                                return;
                            }
                            if dst.starts_with(fm_core::appmenu::tree_root()) {
                                ui.flash(fm_core::i18n::text(
                                    "Choose a regular folder before pasting",
                                    "Pre lepljenja izaberi običan folder",
                                ));
                                return;
                            }
                            let name = data.suggested();
                            ui.paste_name(dst, data, name, false);
                        }
                        Ok(Some(Content::Files(c)))
                            if c.cut && !fm_core::archive::is_inside(&dst) =>
                        {
                            if !matches!(ui.local.borrow().mode, Mode::Normal) {
                                ui.flash(fm_core::i18n::text(
                                    "Close the dialog before pasting",
                                    "Zatvori dijalog pre lepljenja",
                                ));
                                return;
                            }
                            let names = c
                                .paths
                                .iter()
                                .take(4)
                                .map(|p| format!("{p:?}"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            let msg=fm_core::local_format!("Another application requested moving {} item(s) to {dst:?}. Originals will leave their current location.\n{names}{}", "Druga aplikacija traži premeštanje stavki ({}) u {dst:?}. Originali će biti uklonjeni sa trenutne lokacije.\n{names}{}",c.paths.len(),if c.paths.len()>4{"\n…"}else{""});
                            ui.open_dialog(
                                DialogAction::ExternalMove(c.paths, dst),
                                2,
                                fm_core::i18n::text(
                                    "Move files from clipboard?",
                                    "Premestiti fajlove iz privremene memorije?",
                                ),
                                &msg,
                                "",
                                fm_core::i18n::text("Move", "Premesti"),
                            );
                        }
                        Ok(Some(Content::Files(c))) => ui.transfer(c.paths, dst, false),
                        Ok(None) => {
                            if let Some(c) = clip {
                                ui.transfer(c.paths, dst, c.cut)
                            } else {
                                ui.flash(fm_core::i18n::text(
                                    "Clipboard is empty",
                                    "Privremena memorija je prazna",
                                ))
                            }
                        }
                        Err(e) => ui.flash(e),
                    }
                })
            });
        });
    }

    pub fn trash_selected(&self) {
        let paths = self.ws.borrow().tab().target_paths();
        if paths.is_empty() {
            self.flash(fm_core::i18n::text(
                "Nothing is selected",
                "Ništa nije označeno",
            ));
            return;
        }
        let here = self.ws.borrow().tab().path.clone();
        if fm_core::archive::is_inside(&here) {
            return self.request_archive_edit(here, paths, fm_core::archive::Change::Remove);
        }
        if paths.first().is_some_and(|p| self.refuse_in_archive(p)) {
            return;
        }
        if fm_core::recent::is_root(&self.ws.borrow().tab().path) {
            // Delete in Recent takes the file off the list; Move to trash is in the menu
            return self.remove_from_recent(paths);
        }
        if paths.iter().any(|p| trashbin::is_inside(p)) {
            // nothing goes "to the trash" from the trash: delete for good, after asking
            self.delete_permanently_dialog();
            return;
        }
        if self.settings().confirm_trash {
            let what = match paths.as_slice() {
                [p] => format!("“{}”", name_of(p)),
                v => fm_core::local_format!("{} items", "Broj stavki — {}", v.len()),
            };
            self.open_dialog(
                DialogAction::Trash(paths),
                2,
                fm_core::i18n::text("Move to the trash?", "Premestiti u kantu?"),
                &fm_core::local_format!("{what} will be moved to the trash. Undo or Restore in Trash brings it back.", "U kantu će biti premešteno — {what}. Za vraćanje koristi Poništi ili Vrati u kanti."
                ),
                "",
                fm_core::i18n::text("Move to trash", "Premesti u kantu"),
            );
            return;
        }
        self.ws.borrow_mut().tab_mut().clear_selection();
        self.run_op(Op::Trash(paths));
    }

    pub fn delete_permanently_dialog(&self) {
        let here = self.ws.borrow().tab().path.clone();
        if fm_core::archive::is_inside(&here) {
            return self.trash_selected();
        }
        let paths = self.ws.borrow().tab().target_paths();
        if paths.is_empty() {
            self.flash(fm_core::i18n::text(
                "Nothing is selected",
                "Ništa nije označeno",
            ));
            return;
        }
        let msg = fm_core::local_format!(
            "{} item(s) will be erased for good. This cannot be undone.",
            "Broj stavki za trajno brisanje — {}. Ova radnja se ne može opozvati.",
            paths.len()
        );
        if paths.iter().all(|p| trashbin::is_top_item(p)) {
            self.open_dialog(
                DialogAction::PurgeTrash(paths),
                2,
                fm_core::i18n::text("Delete permanently?", "Trajno obrisati?"),
                &msg,
                "",
                fm_core::i18n::text("Delete", "Obriši"),
            );
            return;
        }
        self.open_dialog(
            DialogAction::DeletePermanently(paths),
            2,
            fm_core::i18n::text("Delete permanently?", "Trajno obrisati?"),
            &msg,
            "",
            fm_core::i18n::text("Delete", "Obriši"),
        );
    }

    pub fn empty_trash_dialog(&self) {
        let n = trashbin::count();
        if n == 0 {
            self.flash(fm_core::i18n::text("The trash is empty", "Kanta je prazna"));
            return;
        }
        self.open_dialog(
            DialogAction::EmptyTrash,
            2,
            fm_core::i18n::text("Empty the trash?", "Isprazniti kantu?"),
            &fm_core::local_format!("{n} item(s) in the trash (and the trash of plugged-in drives) will be erased for good. This cannot be undone.", "Trajno će biti obrisane sve stavke ({n}) iz kante, uključujući priključene diskove. Ova radnja se ne može opozvati."),
            "",
            fm_core::i18n::text("Empty trash", "Isprazni kantu"),
        );
    }

    /// Restore / purge / empty on a worker (big folders take a while), then refresh.
    pub(super) fn trash_task(
        &self,
        busy: &str,
        f: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        self.local.borrow_mut().auxiliary_writes += 1;
        self.flash(busy);
        std::thread::spawn(move || {
            let res = f();
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    ui.local.borrow_mut().auxiliary_writes -= 1;
                    match res {
                        Ok(msg) => ui.flash(&msg),
                        Err(e) => ui.info_dialog(fm_core::i18n::text("Trash", "Kanta"), &e),
                    }
                    for pane in 0..2 {
                        ui.load(pane);
                    }
                })
            });
        });
    }

    pub fn new_folder_dialog(&self) {
        let here = self.ws.borrow().tab().path.clone();
        if self.refuse_in_archive(&here) || self.refuse_in_trash(&here) {
            return;
        }
        let dir = self.ws.borrow().tab().path.clone();
        self.open_dialog(
            DialogAction::NewFolder(dir),
            1,
            fm_core::i18n::text("New folder", "Novi folder"),
            "",
            fm_core::i18n::text("New folder", "Novi folder"),
            fm_core::i18n::text("Create", "Napravi"),
        );
    }

    /// F2 with several items selected: Multi-Rename with a live preview.
    pub fn batch_rename_dialog(&self, paths: Vec<PathBuf>) {
        let n = paths.len();
        self.open_dialog(
            DialogAction::BatchRename(paths),
            7,
            &fm_core::local_format!("Rename {n} items", "Preimenuj stavke ({n})"),
            "",
            "",
            fm_core::i18n::text("Rename", "Preimenuj"),
        );
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_br_pattern("[N].[E]".into());
            g.set_br_find("".into());
            g.set_br_replace("".into());
            g.set_br_start("1".into());
            g.set_br_digits("1".into());
        });
        self.batch_rename_preview();
    }

    pub(super) fn batch_rules(&self) -> fm_core::batchrename::Rules {
        self.with_win_ret(|w| {
            let g = w.global::<UiState>();
            fm_core::batchrename::Rules {
                pattern: g.get_br_pattern().to_string(),
                find: g.get_br_find().to_string(),
                replace: g.get_br_replace().to_string(),
                start: g.get_br_start().trim().parse().unwrap_or(1),
                digits: g.get_br_digits().trim().parse().unwrap_or(1),
            }
        })
        .unwrap_or_default()
    }

    /// Recompute the preview while the fields are typed in.
    pub fn batch_rename_preview(&self) {
        let paths = match &self.local.borrow().mode {
            Mode::Dialog(DialogAction::BatchRename(p)) => p.clone(),
            _ => return,
        };
        let rules = self.batch_rules();
        let plan = fm_core::batchrename::plan(&rules, &paths);
        let first_problem = plan
            .iter()
            .find_map(|p| p.problem.clone().map(|e| (name_of(&p.to), e)));
        let rows: Vec<crate::RenameRow> = plan
            .iter()
            .take(500)
            .map(|p| crate::RenameRow {
                old: name_of(&p.from).as_str().into(),
                new: match &p.problem {
                    Some(e) => format!("{}   ⚠ {e}", name_of(&p.to)).as_str().into(),
                    None => name_of(&p.to).as_str().into(),
                },
                problem: p.problem.is_some(),
            })
            .collect();
        let err = match (&first_problem, plan.is_empty()) {
            (Some((name, e)), _) => fm_core::local_format!(
                "Cannot rename: “{name}” — {e}",
                "Ne mogu da preimenujem „{name}“ — {e}"
            ),
            (None, true) => fm_core::i18n::text(
                "Nothing changes with this pattern",
                "Ovaj obrazac ne menja nazive",
            )
            .to_owned(),
            _ => String::new(),
        };
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_br_preview(ModelRc::new(VecModel::from(rows)));
            g.set_br_error(err.as_str().into());
        });
    }

    /// Ctrl+Shift+F: search below the folder of the active tab.
    pub fn indexed_dialog(&self) {
        self.find_files_dialog();
        self.with_win(|w| w.global::<UiState>().set_index_home(true));
    }

    pub fn find_files_dialog(&self) {
        let (dir, last) = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            (t.path.clone(), t.search.clone())
        };
        let last = last.unwrap_or_else(|| self.local.borrow().last_search.clone());
        self.open_dialog(
            DialogAction::FindFiles,
            1,
            &fm_core::local_format!("Find in “{}”", "Pronađi u „{}“", name_of(&dir)),
            fm_core::i18n::text("Name words (* ? work) · ext:pdf,docx · size:>10M · type:dir · newer:7d · older:1y · text:\"inside the file\"", "Reči iz naziva (* ?) · ext:pdf,docx · size:>10M · type:dir · newer:7d · older:1y · text:\"tekst u fajlu\""),
            &last,
            fm_core::i18n::text("Find", "Pronađi"),
        );
    }

    pub(super) fn start_search(&self, query: String) {
        let pane = self.ws.borrow().active;
        self.local.borrow_mut().last_search = query.clone();
        let (indexed, refresh) = self
            .with_win_ret(|w| {
                let g = w.global::<UiState>();
                (g.get_index_home(), g.get_rebuild_index())
            })
            .unwrap_or_default();
        if indexed {
            if !self
                .ws
                .borrow_mut()
                .tab_mut()
                .start_indexed_search(&query, refresh)
            {
                self.flash(fm_core::i18n::text(
                    "Home folder unavailable",
                    "Home folder nije dostupan",
                ));
                return;
            }
        } else {
            self.ws.borrow_mut().tab_mut().start_search(&query);
        }
        self.after_nav(pane);
        self.flash(if indexed {
            fm_core::i18n::text(
                "Searching Home… Building the first index may take a while. Esc cancels.",
                "Pretražujem Home… Prva izrada indeksa može potrajati. Esc prekida.",
            )
        } else {
            fm_core::i18n::text(
                "Searching… (Esc or Backspace returns to the folder)",
                "Pretraga… (Esc ili Backspace vraća u folder)",
            )
        });
    }

    pub fn stop_search(&self) {
        let pane = self.ws.borrow().active;
        if self.ws.borrow_mut().panes[pane].tab_mut().stop_search() {
            self.after_nav(pane);
        }
    }

    pub fn rename_dialog(&self) {
        let here = self.ws.borrow().tab().path.clone();
        // (a Gallery picture can be renamed where it lives)
        let listed = fm_core::gallery::is_root(&here) || fm_core::recent::is_root(&here);
        if self.refuse_in_archive(&here) || (!listed && self.refuse_in_trash(&here)) {
            return;
        }
        let targets = self.ws.borrow().tab().target_paths();
        if targets.len() > 1 {
            self.batch_rename_dialog(targets);
            return;
        }
        let cur = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            // the file name only (a search result's name is a relative path)
            t.focused().map(|e| {
                let p = t.path_of(e);
                let n = name_of(&p);
                (p, n, e.is_dir())
            })
        };
        if let Some((path, name, is_dir)) = cur {
            self.open_dialog(
                DialogAction::Rename(path),
                1,
                fm_core::i18n::text("Rename", "Preimenuj"),
                "",
                &name,
                fm_core::i18n::text("Rename", "Preimenuj"),
            );
            // like other file managers: the extension is not selected, typing keeps it
            let stem = fm_core::fmt::stem_len(&name, is_dir);
            self.with_win(|w| w.global::<UiState>().set_dialog_select_to(stem as i32));
        }
    }

    pub fn undo(&self) {
        if self.busy() {
            self.flash(fm_core::i18n::text(
                "Wait for the current operation before Undo",
                "Sačekaj završetak operacije pre opoziva",
            ));
            return;
        }
        let rec = self.ws.borrow_mut().undo.pop();
        match rec {
            Some(r) => self.run_op(Op::Undo(r)),
            None => self.flash(fm_core::i18n::text(
                "Nothing to undo",
                "Nema radnji za opoziv",
            )),
        }
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;
    #[test]
    fn queue_keeps_order_and_invalidates_cancelled_checks() {
        let mut local = Local::default();
        for name in ["a", "b", "c"] {
            local.queue.push_back(Transfer {
                srcs: vec![name.into()],
                dst: "/dest".into(),
                is_move: false,
            });
        }
        let (seq, first) = local.begin_transfer_check().unwrap();
        assert_eq!(first.srcs[0], Path::new("a"));
        local.remove_transfer(1);
        assert!(local.begin_transfer_check().is_none());
        local.remove_transfer(0);
        let (next, last) = local.begin_transfer_check().unwrap();
        assert_ne!(next, seq);
        assert_eq!(last.srcs[0], Path::new("c"));
        local.remove_transfer(0);
        assert!(local.begin_transfer_check().is_none());
        assert!(!local.busy());
    }
}

#[cfg(test)]
mod shelf_tests {
    use super::*;
    use std::fs;

    fn setup() -> (tempfile::TempDir, MainWindow, Rc<Ui>) {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("output");
        fs::create_dir(&dst).unwrap();
        let win = MainWindow::new().unwrap();
        let ui = Ui::new(&win, Workspace::new(dir.path().into(), dst, true));
        // Hold the worker while tests inspect the exact queued batch.
        ui.local.borrow_mut().checking = true;
        (dir, win, ui)
    }

    fn focus(ui: &Ui, path: &Path) {
        let mut ws = ui.ws.borrow_mut();
        let tab = ws.tab_mut();
        tab.path = path.parent().unwrap().into();
        tab.entries = vec![fm_core::FileEntry::from_path(path).unwrap()];
        tab.view = vec![0];
        tab.cursor_shown = true;
    }

    #[test]
    fn five_folders_one_copy_and_undo() {
        let (dir, win, ui) = setup();
        let mut expected = Vec::new();
        for i in 0..5 {
            let folder = dir.path().join(format!("folder-{i}"));
            fs::create_dir(&folder).unwrap();
            // Two different files have the same basename.
            let path = folder.join(format!("fajl-{}.txt", i.min(3)));
            fs::write(&path, i.to_string()).unwrap();
            focus(&ui, &path);
            assert!(ui.on_key("c", true, true, false));
            ui.shelf_add();
            expected.push(path);
        }
        assert_eq!(win.global::<UiState>().get_shelf().row_count(), 5);
        ui.ws.borrow_mut().active = 1;
        assert!(ui.on_key("v", true, true, false));
        assert_eq!(ui.local.borrow().queue.len(), 1);
        assert_eq!(ui.local.borrow().shelf, expected);
        ui.shelf_clear();
        let batch = ui.local.borrow_mut().queue.pop_front().unwrap();
        assert!(!batch.is_move);
        assert_eq!(batch.srcs, expected);
        let dst = dir.path().join("output");
        assert_eq!(batch.dst, dst);
        assert!(fm_core::ops::conflicts(&batch.srcs, &dst).is_empty());
        let run = |op| jobs::run(op, &AtomicBool::new(false), &mut |_| {});
        let out = run(Op::Copy {
            srcs: batch.srcs,
            dst: dst.clone(),
            on_conflict: OnConflict::KeepBoth,
        });
        assert_eq!(out.error, None);
        let mut data: Vec<_> = fs::read_dir(&dst)
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        data.sort();
        assert_eq!(data, ["0", "1", "2", "3", "4"]);
        assert_eq!(run(Op::Undo(out.undo.unwrap())).error, None);
        assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
        assert!(expected.iter().all(|p| p.exists()));
    }

    #[test]
    fn remove_and_clear_leave_clipboard_and_originals_intact() {
        let (dir, win, ui) = setup();
        let src = dir.path().join("Čačak");
        fs::write(&src, b"original").unwrap();
        ui.ws.borrow_mut().clipboard = Some(Clipboard {
            paths: vec![src.clone()],
            cut: true,
        });
        focus(&ui, &src);
        ui.shelf_add();
        ui.shelf_remove(-1);
        assert_eq!(ui.local.borrow().shelf.len(), 1);
        ui.shelf_remove(0);
        assert_eq!(win.global::<UiState>().get_shelf().row_count(), 0);
        ui.shelf_add();
        ui.shelf_clear();
        ui.shelf_copy();
        assert!(ui.local.borrow().queue.is_empty());
        let clip = ui.ws.borrow().clipboard.clone().unwrap();
        assert!(clip.cut);
        assert_eq!(clip.paths, std::slice::from_ref(&src));
        assert_eq!(fs::read(src).unwrap(), b"original");
    }

    #[test]
    fn virtual_destinations_do_not_enqueue() {
        let (dir, _win, ui) = setup();
        focus(&ui, &dir.path().join("output"));
        ui.shelf_add();
        for path in [
            fm_core::gallery::root(),
            fm_core::recent::root(),
            fm_core::appmenu::tree_root(),
            trashbin::files_dir(),
        ] {
            ui.ws.borrow_mut().tab_mut().path = path;
            ui.shelf_copy();
        }
        assert!(ui.local.borrow().queue.is_empty());
        assert_eq!(ui.local.borrow().shelf.len(), 1);
    }
}

#[cfg(all(test, slint_inspect))]
#[test]
fn indexed_search_shortcut_and_refresh_are_opt_in() {
    use i_slint_backend_testing::ElementHandle;
    i_slint_backend_testing::init_no_event_loop();
    let win = MainWindow::new().unwrap();
    let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
    crate::wire(&win, &ui);
    win.show().unwrap();
    let g = win.global::<UiState>();
    assert!(ui.on_key("i", true, true, false));
    assert!(g.get_find_dialog() && g.get_index_home() && !g.get_rebuild_index());
    ElementHandle::find_by_accessible_label(&win, "Refresh index before searching")
        .next()
        .unwrap()
        .invoke_accessible_default_action();
    assert!(g.get_rebuild_index());
    ui.dialog_cancel();
    assert!(ui.on_key("f", true, true, false));
    assert!(g.get_find_dialog() && !g.get_index_home() && !g.get_rebuild_index());
    assert_eq!(ui.ws.borrow().tab().path, Path::new("/left"));
}
