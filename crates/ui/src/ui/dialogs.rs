use super::*;

impl Ui {
    // ───────────────────────── dialogs ─────────────────────────

    pub(super) fn open_dialog(
        &self,
        action: DialogAction,
        kind: i32,
        title: &str,
        message: &str,
        value: &str,
        ok: &str,
    ) {
        self.local.borrow_mut().mode = Mode::Dialog(action);
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_server_dialog(matches!(
                self.local.borrow().mode,
                Mode::Dialog(DialogAction::Connect)
            ));
            g.set_remember_server(false);
            g.set_find_dialog(matches!(
                self.local.borrow().mode,
                Mode::Dialog(DialogAction::FindFiles)
            ));
            g.set_index_home(false);
            g.set_rebuild_index(false);
            g.set_dialog_title(title.into());
            g.set_dialog_message(message.into());
            g.set_dialog_value(value.into());
            g.set_dialog_select_to(-1);
            g.set_dialog_ok_label(ok.into());
            g.set_dialog_kind(kind);
        });
    }

    pub(super) fn close_dialog(&self) -> Option<DialogAction> {
        let mode = std::mem::take(&mut self.local.borrow_mut().mode);
        self.with_win(|w| {
            w.global::<UiState>().set_dialog_kind(0);
            w.invoke_focus_main();
        });
        match mode {
            Mode::Dialog(a) => Some(a),
            _ => None,
        }
    }

    pub fn dialog_cancel(&self) {
        if let Some(DialogAction::Info(stop)) = self.close_dialog() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn dialog_accept(&self) {
        let settings = matches!(
            &self.local.borrow().mode,
            Mode::Dialog(DialogAction::Settings(..))
        );
        if settings && !self.commit_shortcuts() {
            return;
        }
        if matches!(&self.local.borrow().mode, Mode::Dialog(DialogAction::Palette(_,v)) if v.is_empty())
        {
            return;
        }
        let value = self
            .with_win_ret(|w| w.global::<UiState>().get_dialog_value().to_string())
            .unwrap_or_default();
        let Some(action) = self.close_dialog() else {
            return;
        };
        let name = value.trim();
        let valid_name = !name.is_empty() && name != "." && name != ".." && !name.contains('/');
        match action {
            DialogAction::Recovery(notice) => {
                std::thread::spawn(move || {
                    if let Err(e) = notice.acknowledge() {
                        let _ = slint::invoke_from_event_loop(move || {
                            with_ui(|ui| {
                                ui.flash(&format!(
                                    "{}: {e}",
                                    fm_core::i18n::text(
                                        "Could not dismiss warning",
                                        "Upozorenje nije sklonjeno"
                                    )
                                ))
                            })
                        });
                    }
                });
            }
            DialogAction::Palette(items, visible) => {
                let idx = self
                    .with_win_ret(|w| w.global::<UiState>().get_dialog_index())
                    .unwrap_or(-1);
                if let Some((_, act)) = visible.get(idx as usize).and_then(|i| items.get(*i)) {
                    self.run_menu(act.clone());
                }
            }
            DialogAction::SyncDirection(paths, hidden) => self.scan_sync(paths, hidden),
            DialogAction::Sync(plan) => self.run_op(Op::Sync(plan)),
            DialogAction::ArchiveEdit(dir, items, change) => self.write_archive(dir, items, change),
            DialogAction::ExternalMove(paths, dst) => self.transfer(paths, dst, true),
            DialogAction::BatchRename(paths) => {
                // `close_dialog` already ran: the fields still hold what was typed
                let rules = self.batch_rules();
                let plan = fm_core::batchrename::plan(&rules, &paths);
                if let Some(p) = plan.iter().find(|p| p.problem.is_some()) {
                    self.info_dialog(
                        fm_core::i18n::text("Rename", "Preimenuj"),
                        &fm_core::local_format!(
                            "Nothing was renamed: “{}” — {}",
                            "Ništa nije preimenovano. „{}“ — {}",
                            name_of(&p.to),
                            p.problem.clone().unwrap_or_default()
                        ),
                    );
                } else if !plan.is_empty() {
                    self.ws.borrow_mut().tab_mut().clear_selection();
                    self.run_op(Op::BatchRename(
                        plan.into_iter().map(|p| (p.from, p.to)).collect(),
                    ));
                }
            }
            DialogAction::Conflict { srcs, dst, is_move } => {
                let idx = self
                    .with_win_ret(|w| w.global::<UiState>().get_dialog_index())
                    .unwrap_or(0);
                let policy = match idx {
                    0 => OnConflict::Replace,
                    1 => OnConflict::Skip,
                    _ => OnConflict::KeepBoth,
                };
                self.start_transfer(srcs, dst, is_move, policy);
            }
            DialogAction::Run(path, what, choices) => {
                let idx = self
                    .with_win_ret(|w| w.global::<UiState>().get_dialog_index())
                    .unwrap_or(0);
                let c = usize::try_from(idx)
                    .ok()
                    .and_then(|i| choices.get(i).copied());
                self.run_choice(&path, what, c.unwrap_or(RunChoice::Cancel));
            }
            DialogAction::OpenWith(path, apps) => {
                let idx = self
                    .with_win_ret(|w| w.global::<UiState>().get_dialog_index())
                    .unwrap_or(0);
                if let Some(app) = usize::try_from(idx).ok().and_then(|i| apps.get(i)) {
                    self.launch(app, &path);
                }
            }
            DialogAction::PasteFile(dir, data) => match data.filename(name) {
                Ok(filename) => self.paste_name(dir, data, filename, true),
                Err(e) => self.paste_prompt(dir, data, name, e),
            },
            DialogAction::NewFolder(dir) => {
                if valid_name {
                    self.run_op(Op::Mkdir(dir.join(name)));
                } else {
                    self.flash(fm_core::i18n::text(
                        "Invalid folder name",
                        "Neispravan naziv foldera",
                    ));
                }
            }
            DialogAction::Rename(from) => {
                if valid_name {
                    self.run_op(Op::Rename {
                        to: from.with_file_name(name),
                        from,
                    });
                } else {
                    self.flash(fm_core::i18n::text("Invalid name", "Neispravan naziv"));
                }
            }
            DialogAction::Connect => self.connect_to(name.to_owned()),
            DialogAction::FindFiles => {
                if let Err(e) = fm_core::search::Query::parse(name) {
                    self.flash(&e);
                } else {
                    self.start_search(name.to_owned());
                }
            }
            DialogAction::PurgeTrash(p) => self.trash_task(
                fm_core::i18n::text("Deleting…", "Brisanje…"),
                move || {
                    trashbin::purge(&p).map(|n| {
                        fm_core::local_format!("Deleted {n} item(s)", "Obrisano stavki — {n}")
                    })
                },
            ),
            DialogAction::EmptyTrash => self.trash_task(
                fm_core::i18n::text("Emptying the trash…", "Pražnjenje kante…"),
                || {
                    trashbin::empty().map(|n| {
                        fm_core::local_format!(
                            "Trash emptied ({n} item(s))",
                            "Kanta je ispražnjena (stavki — {n})"
                        )
                    })
                },
            ),
            DialogAction::DeletePermanently(paths) => self.run_op(Op::Delete(paths)),
            DialogAction::Trash(paths) => {
                self.ws.borrow_mut().tab_mut().clear_selection();
                self.run_op(Op::Trash(paths));
            }
            DialogAction::Info(stop) => stop.store(true, Ordering::Relaxed),
            DialogAction::Menu(items) => {
                let idx = self
                    .with_win_ret(|w| w.global::<UiState>().get_dialog_index())
                    .unwrap_or(-1);
                if let Some(Some(act)) = usize::try_from(idx).ok().and_then(|i| items.get(i)) {
                    self.run_menu(act.clone());
                }
            }
            DialogAction::Settings(terms, archs, icon_sets) => {
                let g = self.with_win_ret(|w| {
                    let g = w.global::<UiState>();
                    (
                        g.get_settings_terminal_index(),
                        g.get_settings_terminal_custom().to_string(),
                        g.get_settings_archiver_index(),
                        g.get_settings_archiver_compress().to_string(),
                        g.get_settings_archiver_extract().to_string(),
                        g.get_settings_theme_index(),
                        g.get_settings_view_index(),
                        g.get_settings_icon_theme_index(),
                        g.get_settings_start_dual(),
                        g.get_settings_show_hidden(),
                        g.get_settings_drop_ask(),
                        g.get_settings_restore_tabs(),
                        g.get_settings_gallery_list()
                            .iter()
                            .map(|f| f.to_string())
                            .collect::<Vec<_>>()
                            .join("; "),
                        g.get_settings_sidebar_resizable(),
                        g.get_settings_sidebar_width().to_string(),
                        (
                            g.get_settings_date_index(),
                            g.get_settings_size_index(),
                            g.get_settings_confirm_trash(),
                            g.get_settings_thumbnails(),
                            g.get_settings_thumb_max().to_string(),
                            g.get_settings_hide_single_tab(),
                        ),
                    )
                });
                let Some((
                    ti,
                    tc,
                    ai,
                    ac,
                    ae,
                    thi,
                    vi,
                    ii,
                    dual,
                    hidden,
                    drop_ask,
                    restore,
                    gallery,
                    side_drag,
                    side_w,
                    more,
                )) = g
                else {
                    return;
                };
                let (di, si, confirm_trash, thumbs_on, thumb_max, hide_single_tab) = more;
                let pick = |v: &[tools::Choice], i: i32| {
                    usize::try_from(i)
                        .ok()
                        .and_then(|i| v.get(i))
                        .map(|c| c.id.clone())
                        .unwrap_or_default()
                };
                let s = tools::Settings {
                    actions: self.action_list(),
                    terminal: pick(&terms, ti),
                    terminal_custom: tc.trim().to_owned(),
                    archiver: pick(&archs, ai),
                    archiver_compress: ac.trim().to_owned(),
                    archiver_extract: ae.trim().to_owned(),
                    theme: THEMES
                        .get(thi.max(0) as usize)
                        .map(|t| t.0.to_owned())
                        .unwrap_or_default(),
                    default_view: VIEWS
                        .get(vi.max(0) as usize)
                        .map(|t| t.0.to_owned())
                        .unwrap_or_default(),
                    icon_theme: pick(&icon_sets, ii),
                    serbian: self
                        .with_win_ret(|w| w.global::<UiState>().get_settings_language() == 1)
                        .unwrap_or(false),
                    start_dual: dual,
                    show_hidden: hidden,
                    drop_no_ask: !drop_ask,
                    no_restore_tabs: !restore,
                    gallery_folders: gallery.trim().to_owned(),
                    // a typed width (empty = default); garbage keeps the current one
                    columns: self.draft_columns(),
                    sidebar_width: match side_w.trim() {
                        "" => 0,
                        t => t.parse().unwrap_or(self.settings().sidebar_width),
                    },
                    sidebar_fixed: !side_drag,
                    date_format: usize::try_from(di)
                        .ok()
                        .and_then(|i| fmt::DateStyle::ALL.get(i))
                        .map_or("", |d| d.1)
                        .to_owned(),
                    size_units: usize::try_from(si)
                        .ok()
                        .and_then(|i| fmt::SizeUnits::ALL.get(i))
                        .map_or("", |u| u.1)
                        .to_owned(),
                    confirm_trash,
                    no_thumbnails: !thumbs_on,
                    ui_scale: self
                        .with_win_ret(|w| {
                            w.global::<UiState>()
                                .get_settings_scale()
                                .trim()
                                .parse()
                                .unwrap_or(0)
                        })
                        .unwrap_or_default(),
                    tile_width: self
                        .with_win_ret(|w| {
                            w.global::<UiState>()
                                .get_settings_tile()
                                .trim()
                                .parse()
                                .unwrap_or(0)
                        })
                        .unwrap_or_default(),
                    thumb_max_mb: match thumb_max.trim() {
                        "" => 0,
                        t => t
                            .parse::<u32>()
                            .map(|n| n.clamp(1, 2048))
                            .unwrap_or(self.settings().thumb_max_mb),
                    },
                    hide_single_tab,
                };
                s.apply_globals();
                self.with_win(|w| {
                    let g = w.global::<UiState>();
                    g.set_columns(column_model(&s.columns));
                    g.set_sidebar_width(s.sidebar_px() as f32);
                    g.set_sidebar_resizable(!s.sidebar_fixed);
                    g.set_hide_single_tab(s.hide_single_tab);
                });
                crate::set_language(s.serbian);
                match s.save() {
                    Ok(()) => self.flash(fm_core::i18n::text(
                        "Settings saved",
                        "Podešavanja su sačuvana",
                    )),
                    Err(e) => self.flash(&fm_core::local_format!(
                        "Could not save settings: {e}",
                        "Ne mogu da sačuvam podešavanja — {e}"
                    )),
                }
                let theme = s.theme.clone();
                let icon_theme = s.icon_theme.clone();
                let gallery_setting = s.gallery_folders.clone();
                self.local.borrow_mut().settings = Some(s);
                self.apply_zoom();
                if !crate::icons::set_theme(&icon_theme) {
                    self.flash(fm_core::i18n::text(
                        "Icon theme not found — using the built-in icons",
                        "Tema ikona nije pronađena. Koriste se ugrađene ikone",
                    ));
                }
                if fm_core::gallery::current_folders()
                    != fm_core::gallery::folders(&gallery_setting)
                {
                    fm_core::gallery::set_setting(&gallery_setting);
                    for p in 0..2 {
                        if fm_core::gallery::is_root(&self.ws.borrow().panes[p].tab().path) {
                            self.load(p);
                        }
                    }
                }
                self.refresh_panes(); // rows pick up the new icons, dates and sizes
                self.refresh_places(); // the drives' "x free of y" too
                self.refresh_chrome();
                self.with_win(|w| {
                    crate::theme::load(
                        w,
                        Some(PathBuf::from(if theme.is_empty() {
                            "dark"
                        } else {
                            &theme
                        })),
                    )
                });
            }
        }
    }
}

impl Ui {
    fn paste_prompt(
        &self,
        dir: PathBuf,
        data: fm_core::paste::PasteFile,
        name: &str,
        message: &str,
    ) {
        let title = if data.extension() == "png" {
            fm_core::i18n::text(
                "Save clipboard image as PNG",
                "Sačuvaj sliku iz privremene memorije kao PNG",
            )
        } else {
            fm_core::i18n::text(
                "Save clipboard text as TXT",
                "Sačuvaj tekst iz privremene memorije kao TXT",
            )
        };
        self.open_dialog(
            DialogAction::PasteFile(dir, data),
            1,
            title,
            message,
            name,
            fm_core::i18n::text("Save", "Sačuvaj"),
        );
        let stem = fm_core::fmt::stem_len(name, false);
        self.with_win(|w| w.global::<UiState>().set_dialog_select_to(stem as i32));
    }
    pub(super) fn paste_name(
        &self,
        dir: PathBuf,
        data: fm_core::paste::PasteFile,
        name: String,
        confirmed: bool,
    ) {
        if self.busy() || !matches!(self.local.borrow().mode, Mode::Normal) {
            self.flash(fm_core::i18n::text(
                "Finish the current operation first",
                "Prvo završi tekuću operaciju",
            ));
            return;
        }
        let seq = {
            let mut l = self.local.borrow_mut();
            l.check_seq += 1;
            l.checking = true;
            l.check_seq
        };
        Timer::single_shot(Duration::from_secs(8), move || {
            with_ui(|ui| {
                let mut l = ui.local.borrow_mut();
                if l.checking && l.check_seq == seq {
                    l.checking = false;
                    drop(l);
                    ui.flash(fm_core::i18n::text(
                        "Folder check timed out",
                        "Provera foldera je istekla",
                    ));
                }
            })
        });
        std::thread::spawn(move || {
            let path = fm_core::ops::unique_dest(&dir, name.as_ref());
            let conflict = path != dir.join(&name);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    let mut l = ui.local.borrow_mut();
                    if !l.checking || l.check_seq != seq {
                        return;
                    }
                    l.checking = false;
                    if !matches!(l.mode, Mode::Normal) {
                        return;
                    }
                    drop(l);
                    if confirmed && !conflict {
                        ui.run_op(Op::PasteFile { path, data });
                    } else {
                        if ui.ws.borrow().tab().path != dir {
                            ui.flash(fm_core::i18n::text(
                                "Folder changed. Paste again in the destination folder.",
                                "Folder se promenio. Ponovo nalepi u odredišni folder.",
                            ));
                            return;
                        }
                        let msg = if conflict {
                            fm_core::i18n::text(
                                "Name already taken. Choose another name.",
                                "Naziv je zauzet. Izaberi drugi naziv.",
                            )
                        } else {
                            ""
                        };
                        ui.paste_prompt(dir, data, &name_of(&path), msg);
                    }
                })
            });
        });
    }
}
