use super::*;

impl Ui {
    pub fn settings_dialog(&self) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        let cur = self.settings();
        let terms = tools::terminal_choices(&cur.terminal, &tools::on_path);
        let archs = tools::archiver_choices(&cur.archiver, &tools::on_path);
        let icon_sets = icon_choices(&cur.icon_theme);
        let labels = |v: &[tools::Choice]| -> ModelRc<slint::SharedString> {
            ModelRc::new(VecModel::from(
                v.iter()
                    .map(|c| slint::SharedString::from(c.label.as_str()))
                    .collect::<Vec<_>>(),
            ))
        };
        let (tl, al, il) = (labels(&terms), labels(&archs), labels(&icon_sets));
        let names = |v: &[(&str, &str)]| -> ModelRc<slint::SharedString> {
            ModelRc::new(VecModel::from(
                v.iter()
                    .map(|t| {
                        slint::SharedString::from(if fm_core::i18n::sr() {
                            match t.1 {
                                "Dark (default)" => "Tamna (početna)",
                                "Light" => "Svetla",
                                "Details" => "Detalji",
                                "Compact list" => "Sažeta lista",
                                "Thumbnails" => "Sličice",
                                other => other,
                            }
                        } else {
                            t.1
                        })
                    })
                    .collect::<Vec<_>>(),
            ))
        };
        // the date choices show what a date looks like in each style
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let dates: Vec<slint::SharedString> = fmt::DateStyle::ALL
            .iter()
            .map(|(d, _)| fmt::format_date_in(now, *d).as_str().into())
            .collect();
        let sizes: Vec<slint::SharedString> = fmt::SizeUnits::ALL
            .iter()
            .map(|(u, _)| {
                let ex = fmt::format_size_in(1_572_864, *u);
                match u {
                    fmt::SizeUnits::Binary => format!("{ex}  (1024)"),
                    fmt::SizeUnits::Decimal => format!("{ex}  (1000)"),
                    fmt::SizeUnits::Windows => fm_core::local_format!(
                        "{ex}  (1024, like Windows)",
                        "{ex}  (1024, kao Windows)"
                    ),
                }
                .as_str()
                .into()
            })
            .collect();
        let config = tools::Settings::path()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let crash = directories::ProjectDirs::from("", "", "slintcommander")
            .map(|d| d.cache_dir().join("crash.log"))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_settings_terminals(tl);
            g.set_settings_archivers(al);
            g.set_settings_icon_themes(il);
            g.set_settings_themes(names(THEMES));
            g.set_settings_views(names(VIEWS));
            g.set_settings_date_formats(ModelRc::new(VecModel::from(dates)));
            g.set_settings_size_units(ModelRc::new(VecModel::from(sizes)));
            g.set_settings_version(env!("CARGO_PKG_VERSION").into());
            g.set_settings_config_path(config.as_str().into());
            g.set_settings_crash_path(crash.as_str().into());
            g.set_settings_gallery_new("".into());
        });
        self.shortcut_draft(false);
        self.settings_fill(&cur, &terms, &archs, &icon_sets);
        self.local.borrow_mut().mode =
            Mode::Dialog(DialogAction::Settings(terms, archs, icon_sets));
        self.measure_thumb_cache();
        self.with_win(|w| w.global::<UiState>().set_dialog_kind(5));
    }

    /// Put `cur` into the Settings window's fields (opening it, and "Reset").
    pub(super) fn settings_fill(
        &self,
        cur: &tools::Settings,
        terms: &[tools::Choice],
        archs: &[tools::Choice],
        icons: &[tools::Choice],
    ) {
        let at =
            |v: &[tools::Choice], id: &str| v.iter().position(|c| c.id == id).unwrap_or(0) as i32;
        let gallery: Vec<slint::SharedString> = cur
            .gallery_folders
            .split(';')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(Into::into)
            .collect();
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_settings_action_new("".into());
            g.set_settings_actions(ModelRc::new(VecModel::from(
                cur.actions
                    .iter()
                    .map(|s| slint::SharedString::from(s.as_str()))
                    .collect::<Vec<_>>(),
            )));
            g.set_column_draft(column_model(&cur.columns));
            g.set_settings_terminal_index(at(terms, &cur.terminal));
            g.set_settings_terminal_custom(cur.terminal_custom.as_str().into());
            g.set_settings_archiver_index(at(archs, &cur.archiver));
            g.set_settings_archiver_compress(cur.archiver_compress.as_str().into());
            g.set_settings_archiver_extract(cur.archiver_extract.as_str().into());
            g.set_settings_theme_index(
                THEMES.iter().position(|t| t.0 == cur.theme).unwrap_or(0) as i32
            );
            g.set_settings_icon_theme_index(at(icons, &cur.icon_theme));
            g.set_settings_view_index(
                VIEWS
                    .iter()
                    .position(|t| t.0 == cur.default_view)
                    .unwrap_or(0) as i32,
            );
            g.set_settings_language(i32::from(cur.serbian));
            g.set_settings_start_dual(cur.start_dual);
            g.set_settings_restore_tabs(!cur.no_restore_tabs);
            g.set_settings_show_hidden(cur.show_hidden);
            g.set_settings_drop_ask(!cur.drop_no_ask);
            g.set_settings_gallery_list(ModelRc::new(VecModel::from(gallery)));
            g.set_settings_sidebar_resizable(!cur.sidebar_fixed);
            g.set_settings_sidebar_width(
                if cur.sidebar_width == 0 {
                    String::new()
                } else {
                    cur.sidebar_px().to_string()
                }
                .as_str()
                .into(),
            );
            let di = fmt::DateStyle::ALL
                .iter()
                .position(|(d, _)| *d == fmt::DateStyle::from_id(&cur.date_format));
            g.set_settings_date_index(di.unwrap_or(0) as i32);
            let si = fmt::SizeUnits::ALL
                .iter()
                .position(|(u, _)| *u == fmt::SizeUnits::from_id(&cur.size_units));
            g.set_settings_size_index(si.unwrap_or(0) as i32);
            g.set_settings_confirm_trash(cur.confirm_trash);
            g.set_settings_scale(cur.scale_percent().to_string().into());
            g.set_settings_tile(cur.tile_px().to_string().into());
            g.set_settings_thumbnails(!cur.no_thumbnails);
            g.set_settings_thumb_max(
                if cur.thumb_max_mb == 0 {
                    String::new()
                } else {
                    cur.thumb_max_mb.to_string()
                }
                .as_str()
                .into(),
            );
            g.set_settings_hide_single_tab(cur.hide_single_tab);
        });
    }

    /// "Reset…" on the About page: the defaults into the window (saved only with Save).
    pub fn settings_reset(&self) {
        let choices = match &self.local.borrow().mode {
            Mode::Dialog(DialogAction::Settings(t, a, i)) => {
                Some((t.clone(), a.clone(), i.clone()))
            }
            _ => None,
        };
        if let Some((t, a, i)) = choices {
            self.shortcut_draft(true);
            self.settings_fill(&tools::Settings::default(), &t, &a, &i);
            self.flash(fm_core::i18n::text(
                "Default settings filled in — press Save to keep them",
                "Vraćene su početne vrednosti. Pritisni Sačuvaj da ih zadržiš.",
            ));
        }
    }

    pub(super) fn action_list(&self) -> Vec<String> {
        self.with_win_ret(|w| {
            w.global::<UiState>()
                .get_settings_actions()
                .iter()
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default()
    }

    pub fn change_action(&self, index: i32, line: &str) {
        let mut list = self.action_list();
        if index < 0 {
            let line = line.trim();
            let Some((name, _)) = tools::action_parts(line) else {
                self.flash(fm_core::i18n::text(
                    "Use Name = program %f or %d",
                    "Unesi Naziv = program %f ili %d",
                ));
                return;
            };
            if list
                .iter()
                .any(|a| tools::action_parts(a).is_some_and(|(n, _)| n == name))
            {
                self.flash(fm_core::i18n::text(
                    "Name already in use",
                    "Naziv već postoji",
                ));
                return;
            }
            list.push(line.to_owned());
        } else if (index as usize) < list.len() {
            list.remove(index as usize);
        }
        self.with_win(|w| {
            let g = w.global::<UiState>();
            if index < 0 {
                g.set_settings_action_new("".into());
            }
            g.set_settings_actions(ModelRc::new(VecModel::from(
                list.iter()
                    .map(|s| slint::SharedString::from(s.as_str()))
                    .collect::<Vec<_>>(),
            )));
        });
    }

    pub(super) fn gallery_list(&self) -> Vec<String> {
        self.with_win_ret(|w| {
            w.global::<UiState>()
                .get_settings_gallery_list()
                .iter()
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default()
    }

    pub(super) fn set_gallery_list(&self, v: Vec<String>) {
        let m: Vec<slint::SharedString> = v.iter().map(|s| s.as_str().into()).collect();
        self.with_win(|w| {
            w.global::<UiState>()
                .set_settings_gallery_list(ModelRc::new(VecModel::from(m)))
        });
    }

    /// "Add" under the Gallery folders: a typed folder (`~` allowed) that exists.
    pub fn settings_gallery_add(&self, text: &str) {
        let t = text.trim().trim_end_matches('/');
        if t.is_empty() {
            return;
        }
        let full = fm_core::gallery::folders(t).into_iter().next();
        let t = t.to_string();
        std::thread::spawn(move || {
            let verified = full.filter(|p| p.is_dir());
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if matches!(
                        ui.local.borrow().mode,
                        Mode::Dialog(DialogAction::Settings(..))
                    ) {
                        ui.gallery_add_checked(verified, t);
                    }
                })
            });
        });
    }
    fn gallery_add_checked(&self, full: Option<PathBuf>, t: String) {
        match full {
            Some(p) => {
                let mut v = self.gallery_list();
                if !v
                    .iter()
                    .any(|f| fm_core::gallery::folders(f).first() == Some(&p))
                {
                    v.push(tilde(&p));
                    self.set_gallery_list(v);
                }
                self.with_win(|w| w.global::<UiState>().set_settings_gallery_new("".into()));
            }
            _ => self.flash(&fm_core::local_format!(
                "“{t}” is not a folder",
                "„{t}“ nije folder"
            )),
        }
    }

    /// "Add the open folder": the active pane's folder (a real one, not Gallery / Trash …).
    pub fn settings_gallery_add_current(&self) {
        let here = self.ws.borrow().tab().path.clone();
        let virtual_view = fm_core::gallery::is_root(&here)
            || fm_core::recent::is_root(&here)
            || trashbin::is_root(&here)
            || fm_core::archive::is_inside(&here);
        if virtual_view {
            self.flash(fm_core::i18n::text(
                "Open a normal folder first",
                "Prvo otvori običan folder",
            ));
            return;
        }
        self.settings_gallery_add(&here.display().to_string());
    }

    pub fn settings_gallery_remove(&self, i: usize) {
        let mut v = self.gallery_list();
        if i < v.len() {
            v.remove(i);
            self.set_gallery_list(v);
        }
    }

    /// The thumbnail cache's size, measured on a worker (it can hold many thousand files).
    pub(super) fn measure_thumb_cache(&self) {
        self.with_win(|w| {
            w.global::<UiState>()
                .set_settings_thumb_cache(fm_core::i18n::text("Measuring…", "Računanje…").into())
        });
        std::thread::spawn(|| {
            let (bytes, files) = fm_core::thumbs::cache_usage();
            let text = if files == 0 {
                fm_core::i18n::text("Empty", "Prazno").to_owned()
            } else {
                fm_core::local_format!(
                    "{} in {} files — made again when needed",
                    "{} u {} fajlova — prave se ponovo po potrebi",
                    fmt::format_size(bytes),
                    fmt::group_digits(files)
                )
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    ui.with_win(|w| {
                        w.global::<UiState>()
                            .set_settings_thumb_cache(text.as_str().into())
                    })
                })
            });
        });
    }

    pub fn settings_clear_thumbs(&self) {
        self.with_win(|w| {
            w.global::<UiState>()
                .set_settings_thumb_cache(fm_core::i18n::text("Clearing…", "Čišćenje…").into())
        });
        std::thread::spawn(|| {
            let r = fm_core::thumbs::clear_cache();
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if let Err(e) = r {
                        ui.flash(&fm_core::local_format!(
                            "Could not clear the cache: {e}",
                            "Ne mogu da očistim keš — {e}"
                        ));
                    }
                    ui.measure_thumb_cache();
                })
            });
        });
    }

    /// "Open" next to the settings folder: in a new tab of the active pane (the dialog closes).
    pub fn settings_open_config(&self) {
        let Some(dir) = tools::Settings::path().and_then(|p| p.parent().map(Path::to_path_buf))
        else {
            return;
        };
        self.dialog_cancel();
        let pane = self.ws.borrow().active;
        std::thread::spawn(move || {
            let result = std::fs::create_dir_all(&dir);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if let Err(e) = result {
                        return ui.flash(&e.to_string());
                    }
                    ui.ws.borrow_mut().panes[pane].new_tab(dir);
                    ui.after_nav(pane);
                })
            });
        });
    }

    pub(super) fn with_win_ret<T>(&self, f: impl FnOnce(&MainWindow) -> T) -> Option<T> {
        self.win.upgrade().map(|w| f(&w))
    }
}

impl Ui {
    pub fn apply_zoom(&self) {
        use slint::platform::WindowEvent;
        let settings = self.settings();
        let tile = settings.tile_px() as f32;
        for p in 0..2 {
            if self.grids[p].tile_width.replace(tile) != tile {
                self.refresh_pane(p);
            }
        }
        self.with_win(|w| {
            w.global::<UiState>().set_tile_width(tile);
            let win = w.window();
            let base = std::env::var("SLINT_SCALE_FACTOR")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .filter(|v| v.is_finite() && *v > 0.)
                .unwrap_or_else(|| crate::native_scale(win));
            let scale_factor = base * settings.scale_percent() as f32 / 100.;
            if (win.scale_factor() - scale_factor).abs() > 0.001 {
                let size = win.size().to_logical(scale_factor);
                win.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
                win.dispatch_event(WindowEvent::Resized { size });
                win.request_redraw();
            }
        });
    }
    pub fn zoom(&self, delta: f32) {
        let mut s = self.settings();
        {
            let mut l = self.local.borrow_mut();
            if l.zoom_delta * delta < 0. {
                l.zoom_delta = 0.;
            }
            l.zoom_delta += delta;
            if l.zoom_delta.abs() < 20. {
                return;
            }
            l.zoom_delta = 0.;
            let width =
                (s.tile_px() as i32 + if delta > 0. { 16 } else { -16 }).clamp(80, 224) as u32;
            if width == s.tile_px() {
                return;
            }
            s.tile_width = width;
            l.settings = Some(s);
            l.zoom_save.start(
                slint::TimerMode::SingleShot,
                std::time::Duration::from_millis(400),
                || with_ui(|ui| ui.save_zoom()),
            );
        }
        self.apply_zoom();
    }
    fn save_zoom(&self) {
        if let Err(e) = self.settings().save() {
            self.flash(&fm_core::local_format!(
                "Could not save zoom: {e}",
                "Ne mogu da sačuvam veličinu — {e}"
            ));
        }
    }
    pub fn flush_zoom(&self) {
        if self.local.borrow().zoom_save.running() {
            self.save_zoom();
        }
    }
}

#[cfg(test)]
#[test]
fn custom_action_draft_and_menu() {
    i_slint_backend_testing::init_no_event_loop();
    let win = MainWindow::new().unwrap();
    let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
    ui.change_action(-1, "Folder = code %d");
    ui.change_action(-1, "Edit = kate %f");
    ui.change_action(1, "");
    assert_eq!(ui.action_list(), ["Folder = code %d"]);
    let settings = tools::Settings {
        actions: ui.action_list(),
        ..Default::default()
    };
    ui.local.borrow_mut().settings = Some(settings);
    ui.show_menu(false, 0., 0.);
    let items = win.global::<UiState>().get_dialog_items();
    assert!(items.iter().any(|s| s.as_str() == "Folder"));
    assert!(!items.iter().any(|s| s.as_str() == "Edit"));
}

pub(crate) fn column_model(columns: &fm_core::columns::Columns) -> ModelRc<crate::DetailColumn> {
    ModelRc::new(VecModel::from(
        columns
            .layout()
            .map(|(c, needed)| crate::DetailColumn {
                key: c.id.into(),
                pixels: c.pixels.into(),
                shown: c.shown,
                needed: needed.into(),
            })
            .collect::<Vec<_>>(),
    ))
}

impl Ui {
    pub(super) fn draft_columns(&self) -> fm_core::columns::Columns {
        self.with_win_ret(|w| {
            let draft = w.global::<UiState>().get_column_draft();
            let mut cols = fm_core::columns::Columns::default();
            for (slot, item) in cols.0.iter_mut().zip(draft.iter()) {
                slot.id = item.key as u8;
                slot.pixels = item.pixels.clamp(64, 320) as u16;
                slot.shown = item.shown;
            }
            cols
        })
        .unwrap_or_default()
    }
    pub fn move_column(&self, index: i32, delta: i32) {
        let mut cols = self.draft_columns();
        let target = index.saturating_add(delta);
        if (0..4).contains(&index) && (0..4).contains(&target) {
            cols.0.swap(index as usize, target as usize);
            self.with_win(|w| w.global::<UiState>().set_column_draft(column_model(&cols)));
        }
    }
    pub fn reset_columns(&self) {
        self.with_win(|w| {
            w.global::<UiState>()
                .set_column_draft(column_model(&Default::default()))
        });
    }
}

#[cfg(all(test, slint_inspect))]
#[test]
fn details_edit_move_and_reset() {
    use i_slint_backend_testing::ElementHandle;
    i_slint_backend_testing::init_no_event_loop();
    let win = MainWindow::new().unwrap();
    let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
    let g = win.global::<UiState>();
    g.set_columns(column_model(&Default::default()));
    ui.reset_columns();
    let u = ui.clone();
    g.on_move_column(move |i, d| u.move_column(i, d));
    let u = ui.clone();
    g.on_reset_columns(move || u.reset_columns());
    win.show().unwrap();
    g.set_settings_page(1);
    g.set_dialog_kind(5);
    let check = || {
        ElementHandle::find_by_accessible_label(&win, "Size")
            .find(|h| h.accessible_checked().is_some())
            .expect("Size checkbox")
    };
    let width = || {
        ElementHandle::find_by_accessible_label(&win, "Size (px)")
            .next()
            .expect("Size width")
    };
    check().invoke_accessible_default_action();
    width().set_accessible_value("160");
    let c = ui.draft_columns().0[0];
    assert!(!c.shown);
    assert_eq!(c.pixels, 160);
    ElementHandle::find_by_accessible_label(&win, "↓")
        .next()
        .unwrap()
        .invoke_accessible_default_action();
    assert_eq!(ui.draft_columns().0[1], c);
    assert_eq!(check().accessible_checked(), Some(false));
    assert_eq!(width().accessible_value().unwrap().as_str(), "160");
    assert_eq!(g.get_columns().row_data(0).unwrap().pixels, 84);
    ElementHandle::find_by_accessible_label(&win, "Reset columns")
        .next()
        .unwrap()
        .invoke_accessible_default_action();
    assert_eq!(ui.draft_columns(), Default::default());
    assert_eq!(check().accessible_checked(), Some(true));
    assert_eq!(width().accessible_value().unwrap().as_str(), "84");
}

#[cfg(all(test, slint_inspect))]
#[test]
fn reordered_header_sorts_by_original_key() {
    use i_slint_backend_testing::ElementHandle;
    use std::cell::Cell;
    i_slint_backend_testing::init_no_event_loop();
    let win = MainWindow::new().unwrap();
    let g = win.global::<UiState>();
    g.set_dual(false);
    g.set_sidebar(false);
    g.set_panes(ModelRc::new(VecModel::from(vec![PaneMeta::default(); 2])));
    let cols = fm_core::columns::Columns::parse("type:128,size:110,-modified:130,-permissions:84")
        .unwrap();
    g.set_columns(column_model(&cols));
    let sorted = Rc::new(Cell::new(0));
    let result = sorted.clone();
    g.on_sort_clicked(move |_, key| result.set(key));
    win.show().unwrap();
    win.window().set_size(slint::LogicalSize::new(1120., 740.));
    let header = |s: &str| {
        ElementHandle::find_by_accessible_label(&win, s)
            .next()
            .unwrap()
    };
    let kind = header("Sort by Type");
    let size = header("Sort by Size");
    assert_eq!(kind.size().width, 128.);
    assert_eq!(size.size().width, 110.);
    assert_eq!(
        size.absolute_position().x - kind.absolute_position().x,
        136.
    );
    kind.invoke_accessible_default_action();
    assert_eq!(sorted.get(), 3);
}
