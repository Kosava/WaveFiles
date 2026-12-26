use super::*;

impl Ui {
    pub fn props_hash(&self) {
        let (path, stop) = {
            let local = self.local.borrow();
            let (Mode::Dialog(DialogAction::Info(stop)), Some((path, false, _))) =
                (&local.mode, &local.props_item)
            else {
                return;
            };
            if !local.props_data.meta.as_ref().is_some_and(|m| m.is_file()) {
                return;
            }
            (path.clone(), stop.clone())
        };
        if !self
            .with_win_ret(|w| {
                let g = w.global::<UiState>();
                if g.get_hashing() {
                    return false;
                }
                g.set_hashing(true);
                g.set_checksum("".into());
                g.set_checksum_error("".into());
                true
            })
            .unwrap_or(false)
        {
            return;
        }
        std::thread::spawn(move || {
            let result = fm_core::props::sha256(&path, &stop);
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let _ =
                slint::invoke_from_event_loop(move || with_ui(|ui| ui.finish_hash(&stop, result)));
        });
    }

    fn finish_hash(&self, stop: &Arc<AtomicBool>, result: std::io::Result<String>) {
        if !matches!(&self.local.borrow().mode,Mode::Dialog(DialogAction::Info(active)) if Arc::ptr_eq(stop,active))
        {
            return;
        }
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_hashing(false);
            match result {
                Ok(sum) => g.set_checksum(sum.into()),
                Err(err) => g.set_checksum_error(err.to_string().into()),
            }
        });
    }
    /// Properties window: what is known at once now; the recursive size, the free space of
    /// the drive and a picture's thumbnail once a worker has them (statvfs can block on a dead
    /// network mount, and a big folder takes a while to walk).
    pub fn properties_dialog(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() || !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut local = self.local.borrow_mut();
            local.mode = Mode::Dialog(DialogAction::Info(stop.clone()));
            local.props_open = None;
            local.props_item = None;
        }
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_props(PropsView {
                title: fm_core::i18n::text("Reading properties…", "Čitanje svojstava…").into(),
                ..Default::default()
            });
            g.set_props_apps(ModelRc::default());
            g.set_hashing(false);
            g.set_checksum("".into());
            g.set_checksum_error("".into());
            g.set_props_tab(0);
            g.set_dialog_kind(8);
        });
        std::thread::spawn(move || {
            let data = PropertyData::read(&paths, &stop);
            if stop.load(Ordering::Relaxed) {
                return;
            }
            // one file: offer to choose the program for every file of its type
            let open_with = match paths.as_slice() {
                [p] if p.is_file() && !fm_core::archive::is_inside(p) => {
                    let (mime, mut apps) = apps::apps_for_path(p);
                    let known: HashSet<String> = apps.iter().map(|a| a.id.clone()).collect();
                    apps.extend(
                        apps::all_apps()
                            .into_iter()
                            .filter(|a| !known.contains(&a.id)),
                    );
                    (!apps.is_empty()).then_some((mime, apps))
                }
                _ => None,
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if matches!(&ui.local.borrow().mode, Mode::Dialog(DialogAction::Info(a)) if Arc::ptr_eq(a,&stop))
                    {
                        ui.show_properties(paths, stop, data, open_with);
                    }
                })
            });
        });
    }
    pub(super) fn show_properties(
        &self,
        paths: Vec<PathBuf>,
        stop: Arc<AtomicBool>,
        data: PropertyData,
        open_with: Option<(String, Vec<App>)>,
    ) {
        let mime = open_with.as_ref().map(|(m, _)| m.clone());
        let (labels, kind) = match &open_with {
            Some((mime, apps)) => (
                apps.iter()
                    .map(|a| {
                        if a.is_default {
                            format!("{}  (current)", a.name)
                        } else {
                            a.name.clone()
                        }
                    })
                    .map(|s| slint::SharedString::from(s.as_str()))
                    .collect::<Vec<_>>(),
                format!(
                    "{} ({mime})",
                    data.entry
                        .as_ref()
                        .map(|e| e.type_label())
                        .unwrap_or_default()
                ),
            ),
            None => (Vec::new(), String::new()),
        };
        {
            let mut l = self.local.borrow_mut();
            l.props_open = open_with;
            l.props_item = match paths.as_slice() {
                [p] => data
                    .meta
                    .as_ref()
                    .filter(|m| !m.file_type().is_symlink())
                    .map(|m| {
                        use std::os::unix::fs::MetadataExt;
                        (p.clone(), m.is_dir(), m.mode() & 0o7777)
                    }),
                _ => None,
            };
            l.props_extra = PropsExtra::default();
            l.props_mime = mime;
            l.props_data = data;
        }
        let view = self.props_view(&paths);
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_props_apps(ModelRc::new(VecModel::from(labels)));
            g.set_props_app_index(0);
            g.set_props_kind(kind.as_str().into());
            g.set_props(view);
            g.set_props_tab(0);
        });

        std::thread::spawn(move || {
            let first = paths[0].clone();
            let thumb = match paths.as_slice() {
                [p] if p.is_file() && fm_core::thumbs::is_image_name(&p.to_string_lossy()) => {
                    let m = std::fs::metadata(p).ok();
                    let key = fm_core::thumbs::ThumbKey {
                        path: p.clone(),
                        mtime: m
                            .as_ref()
                            .and_then(|m| m.modified().ok())
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_secs() as i64),
                        size: m.as_ref().map_or(0, |m| m.len()),
                        px: fm_core::thumbs::THUMB_PX,
                    };
                    fm_core::thumbs::make_thumb(
                        &key,
                        fm_core::thumbs::default_cache_dir().as_deref(),
                    )
                }
                _ => None,
            };
            let disk = fm_core::loader::disk_space(&first);
            let deliver = |extra: PropsExtra, stop: Arc<AtomicBool>, paths: Vec<PathBuf>| {
                let _ = slint::invoke_from_event_loop(move || {
                    with_ui(|ui| {
                        let same = matches!(&ui.local.borrow().mode,
                            Mode::Dialog(DialogAction::Info(a)) if Arc::ptr_eq(a, &stop));
                        if same {
                            ui.local.borrow_mut().props_extra.merge(extra);
                            let v = ui.props_view(&paths);
                            ui.with_win(|w| w.global::<UiState>().set_props(v));
                        }
                    });
                });
            };
            // the quick parts first, the walk of a big folder after
            deliver(
                PropsExtra {
                    totals: None,
                    disk,
                    thumb: thumb.map(Arc::new),
                },
                stop.clone(),
                paths.clone(),
            );
            let t = fm_core::props::totals(&paths, 500_000, &stop);
            if stop.load(Ordering::Relaxed) {
                return;
            }
            deliver(
                PropsExtra {
                    totals: Some(t),
                    disk: None,
                    thumb: None,
                },
                stop,
                paths,
            );
        });
    }

    /// The Properties window's content from the paths and what the worker found so far.
    pub(super) fn props_view(&self, paths: &[PathBuf]) -> PropsView {
        use fm_core::fmt::{format_date, format_size, group_digits};
        use fm_core::props;
        let l = self.local.borrow();
        let extra = &l.props_extra;
        let data = &l.props_data;
        let size_line = |bytes: u64, partial: bool| {
            fm_core::local_format!(
                "{} ({} bytes){}",
                "{} (bajtova — {}){}",
                format_size(bytes),
                group_digits(bytes as usize),
                if partial {
                    fm_core::i18n::text(
                        " — at least (stopped early)",
                        " — najmanje (prekinuto ranije)",
                    )
                } else {
                    ""
                }
            )
        };
        let row = |label: &str, value: String| PropRow {
            label: label.into(),
            value: value.as_str().into(),
            kind: 0,
        };
        let line = || PropRow {
            label: "".into(),
            value: "".into(),
            kind: 2,
        };
        let mut rows: Vec<PropRow> = Vec::new();
        let mut v = PropsView::default();
        if let [p] = paths {
            let e = &data.entry;
            let md = data.meta.clone();
            v.can_hash = md.as_ref().is_some_and(|m| m.is_file());
            v.can_show_usage = md.as_ref().is_some_and(|m| m.is_dir());
            if let Some(t) = extra.totals.as_ref().filter(|_| v.can_show_usage) {
                v.usage_ready = true;
                v.usage_partial = t.partial;
                let mut usage = Vec::new();
                let mut add = |name: String, bytes: u64| {
                    let pct = bytes as f64 / t.disk_bytes.max(1) as f64;
                    usage.push(crate::UsageRow {
                        label: name.into(),
                        fraction: pct as f32,
                        amount: format!("{}  ·  {:.1}%", format_size(bytes), pct * 100.).into(),
                    });
                };
                for (name, bytes) in &t.largest {
                    add(
                        format!(
                            "{}/",
                            name.to_string_lossy().replace(['\n', '\r', '\t'], " ")
                        ),
                        *bytes,
                    );
                }
                if t.other_bytes != 0 {
                    add(
                        fm_core::i18n::text("Other folders", "Ostali folderi").into(),
                        t.other_bytes,
                    );
                }
                add(
                    fm_core::i18n::text("Files in this folder", "Fajlovi u ovom folderu").into(),
                    t.direct_bytes,
                );
                v.usage = ModelRc::new(VecModel::from(usage));
            }
            let is_dir = e.as_ref().is_some_and(|e| e.is_dir());
            v.title = name_of(p).as_str().into();
            v.is_dir = is_dir;
            let type_label = e.as_ref().map(|e| e.type_label()).unwrap_or_default();
            v.subtitle = match (&l.props_mime, extra.totals.as_ref()) {
                (_, Some(t)) if is_dir => fm_core::local_format!(
                    "Folder · {} files, {} folders · {}",
                    "Folder · fajlova {} · foldera {} · {}",
                    group_digits(t.files as usize),
                    group_digits(t.dirs.saturating_sub(1) as usize),
                    format_size(t.bytes)
                ),
                _ if is_dir => "Folder".into(),
                _ => format!(
                    "{type_label} · {}",
                    e.as_ref().map(|e| format_size(e.size)).unwrap_or_default()
                ),
            }
            .as_str()
            .into();
            if let Some(icon) = e.as_ref().and_then(|e| {
                crate::icons::image_for(&e.name, is_dir, !is_dir && e.mode & 0o111 != 0, 64)
            }) {
                v.icon = icon;
                v.has_icon = true;
            }
            if let Some(t) = &extra.thumb {
                let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    &t.rgba, t.width, t.height,
                );
                v.thumb = slint::Image::from_rgba8(buf);
                v.has_thumb = true;
            }
            rows.push(row(
                fm_core::i18n::text("Type", "Tip"),
                match &l.props_mime {
                    Some(m) => format!("{type_label} ({m})"),
                    None => type_label.clone(),
                },
            ));
            rows.push(PropRow {
                label: fm_core::i18n::text("Location", "Lokacija").into(),
                value: p
                    .parent()
                    .map(|d| d.display().to_string())
                    .unwrap_or_default()
                    .as_str()
                    .into(),
                kind: 1,
            });
            if e.as_ref().is_some_and(|e| e.is_symlink) {
                if let Some(t) = &data.link {
                    rows.push(row(
                        fm_core::i18n::text("Link to", "Veza ka"),
                        t.display().to_string(),
                    ));
                }
            }
            rows.push(line());
            match (is_dir, extra.totals.as_ref()) {
                (true, Some(t)) => {
                    rows.push(row(
                        fm_core::i18n::text("Size", "Veličina"),
                        size_line(t.bytes, t.partial),
                    ));
                    rows.push(row(
                        fm_core::i18n::text("Size on disk", "Veličina na disku"),
                        size_line(t.disk_bytes, t.partial),
                    ));
                    rows.push(row(
                        fm_core::i18n::text("Contains", "Sadrži"),
                        fm_core::local_format!(
                            "{} files, {} folders",
                            "Fajlova — {}, foldera — {}",
                            group_digits(t.files as usize),
                            group_digits(t.dirs.saturating_sub(1) as usize)
                        ),
                    ));
                }
                (true, None) => rows.push(row(
                    fm_core::i18n::text("Size", "Veličina"),
                    fm_core::i18n::text("calculating…", "računanje…").into(),
                )),
                (false, _) => {
                    if let Some(e) = e {
                        rows.push(row(
                            fm_core::i18n::text("Size", "Veličina"),
                            size_line(e.size, false),
                        ));
                    }
                    if let Some(m) = &md {
                        rows.push(row(
                            fm_core::i18n::text("Size on disk", "Veličina na disku"),
                            size_line(std::os::unix::fs::MetadataExt::blocks(m) * 512, false),
                        ));
                    }
                }
            }
            if !is_dir && fm_core::thumbs::is_image_name(&p.to_string_lossy()) {
                if let Some((w, h)) = data.dimensions {
                    rows.push(row(
                        fm_core::i18n::text("Dimensions", "Dimenzije"),
                        fm_core::local_format!("{w} × {h} pixels", "{w} × {h} piksela"),
                    ));
                }
                if let Some(t) = data.taken {
                    rows.push(row(
                        fm_core::i18n::text("Taken", "Snimljeno"),
                        format_date(t),
                    ));
                }
            }
            rows.push(line());
            if let Some(c) = e.as_ref().and_then(|e| e.created) {
                rows.push(row(
                    fm_core::i18n::text("Created", "Napravljeno"),
                    format_date(c),
                ));
            }
            if let Some(m) = e.as_ref().and_then(|e| e.modified) {
                rows.push(row(
                    fm_core::i18n::text("Modified", "Izmenjeno"),
                    format_date(m),
                ));
            }
            if let Some(a) = md.as_ref().map(std::os::unix::fs::MetadataExt::atime) {
                rows.push(row(
                    fm_core::i18n::text("Accessed", "Poslednji pristup"),
                    format_date(a),
                ));
            }
            // Permissions: one real file or folder (a link's own mode means nothing)
            if let (Some((_, dir, mode)), Some(m)) = (&l.props_item, &md) {
                use std::os::unix::fs::MetadataExt;
                let me = data.current_uid;
                let mine = me == Some(m.uid());
                v.perms = true;
                v.can_edit = mine || me == Some(0);
                v.owner = format!("{}{}", data.owner, if mine { "  (you)" } else { "" })
                    .as_str()
                    .into();
                v.group = data.group.as_str().into();
                v.owner_access = props::access_of(*mode, 0, *dir) as i32;
                v.group_access = props::access_of(*mode, 1, *dir) as i32;
                v.other_access = props::access_of(*mode, 2, *dir) as i32;
                let choices: &[&str] = if fm_core::i18n::sr() {
                    if *dir {
                        &[
                            "Bez pristupa",
                            "Samo lista fajlova",
                            "Pristup fajlovima",
                            "Pravljenje i brisanje fajlova",
                        ]
                    } else {
                        &["Bez pristupa", "Samo čitanje", "Čitanje i pisanje"]
                    }
                } else if *dir {
                    &props::DIR_ACCESS
                } else {
                    &props::FILE_ACCESS
                };
                v.access_choices = ModelRc::new(VecModel::from(
                    choices
                        .iter()
                        .map(|c| slint::SharedString::from(*c))
                        .collect::<Vec<_>>(),
                ));
                v.show_exec = !*dir;
                v.exec = props::is_executable(*mode);
                v.mode_text = format!(
                    "{}   ({:03o})",
                    fm_core::entry::perms_string(*mode),
                    mode & 0o777
                )
                .as_str()
                .into();
                v.perm_note = if !v.can_edit {
                    fm_core::local_format!("Only {} can change these.", "Samo {} može da menja dozvole.", data.owner)
                } else if *dir {
                    fm_core::i18n::text("List files only: see the names · Access files: also open them · Create and delete files: change what is inside.", "Prikaz liste otkriva nazive. Pristup omogućava i otvaranje. Pravljenje i brisanje omogućava promenu sadržaja.").into()
                } else {
                    String::new()
                }
                .as_str()
                .into();
            }
        } else {
            let dirs = data.dirs;
            v.title = fm_core::local_format!("{} items", "Broj stavki — {}", paths.len())
                .as_str()
                .into();
            v.subtitle = fm_core::local_format!(
                "{} files, {} folders",
                "Fajlova — {}, foldera — {}",
                data.files,
                dirs
            )
            .as_str()
            .into();
            v.is_dir = dirs > 0;
            let parent = paths[0].parent();
            if paths.iter().all(|p| p.parent() == parent) {
                rows.push(PropRow {
                    label: fm_core::i18n::text("Location", "Lokacija").into(),
                    value: parent
                        .map(|d| d.display().to_string())
                        .unwrap_or_default()
                        .as_str()
                        .into(),
                    kind: 1,
                });
                rows.push(line());
            }
            match extra.totals.as_ref() {
                Some(t) => {
                    rows.push(row(
                        fm_core::i18n::text("Total size", "Ukupna veličina"),
                        size_line(t.bytes, t.partial),
                    ));
                    rows.push(row(
                        fm_core::i18n::text("Size on disk", "Veličina na disku"),
                        size_line(t.disk_bytes, t.partial),
                    ));
                    rows.push(row(
                        fm_core::i18n::text("Contains", "Sadrži"),
                        fm_core::local_format!(
                            "{} files, {} folders",
                            "Fajlova — {}, foldera — {}",
                            group_digits(t.files as usize),
                            group_digits(t.dirs as usize)
                        ),
                    ));
                }
                None => rows.push(row(
                    fm_core::i18n::text("Total size", "Ukupna veličina"),
                    fm_core::i18n::text("calculating…", "računanje…").into(),
                )),
            }
        }
        if let Some(d) = &extra.disk {
            if d.total > 0 {
                v.has_disk = true;
                v.disk_usage = 1.0 - d.free as f32 / d.total as f32;
                let drive = fm_core::places::mount_of(&paths[0])
                    .map(|(_, name, _)| fm_core::local_format!(" on {name}", " na {name}"))
                    .unwrap_or_default();
                v.disk_text = fm_core::local_format!(
                    "{} free of {}{drive}  ·  {:.0} % used",
                    "{} slobodno od {}{drive}  ·  zauzeto {:.0} %",
                    format_size(d.free),
                    format_size(d.total),
                    v.disk_usage * 100.0
                )
                .as_str()
                .into();
            }
        }
        v.rows = ModelRc::new(VecModel::from(rows));
        v
    }

    /// A permission picked in the Properties window: chmod now (as Nemo and Dolphin do).
    pub(super) fn props_chmod(&self, change: impl FnOnce(u32, bool) -> u32) {
        let Some((path, dir, mode)) = self.local.borrow().props_item.clone() else {
            return;
        };
        let new = change(mode, dir);
        if new == mode {
            return;
        }
        if self.busy() {
            self.flash(fm_core::i18n::text(
                "Wait for the current operation",
                "Sačekaj završetak operacije",
            ));
            return;
        }
        self.local.borrow_mut().auxiliary_writes += 1;
        std::thread::spawn(move || {
            let result = fm_core::props::set_mode(&path, new);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    let active = {
                        let mut l = ui.local.borrow_mut();
                        l.auxiliary_writes -= 1;
                        let active = l.props_item.as_mut().filter(|it| it.0 == path);
                        if result.is_ok() {
                            if let Some(it) = active {
                                it.2 = new;
                            }
                        }
                        l.props_item.as_ref().is_some_and(|it| it.0 == path)
                            && matches!(l.mode, Mode::Dialog(DialogAction::Info(_)))
                    };
                    match result {
                        Ok(()) => {
                            ui.flash(&fm_core::local_format!(
                                "Permissions: {}",
                                "Dozvole — {}",
                                fm_core::entry::perms_string(new)
                            ));
                            if let Some(parent) = path.parent() {
                                ui.reload_dirs(&[parent.to_path_buf()]);
                            }
                        }
                        Err(e) => ui.flash(&fm_core::local_format!(
                            "Could not change the permissions: {e}",
                            "Ne mogu da promenim dozvole — {e}"
                        )),
                    }
                    if active {
                        let v = ui.props_view(std::slice::from_ref(&path));
                        ui.with_win(|w| w.global::<UiState>().set_props(v));
                    }
                })
            });
        });
    }

    pub fn props_access(&self, who: usize, level: usize) {
        self.props_chmod(|mode, dir| fm_core::props::with_access(mode, who, dir, level));
    }

    pub fn props_exec(&self, on: bool) {
        self.props_chmod(|mode, _| fm_core::props::with_exec(mode, on));
    }

    /// The Location line: open that folder with the item under the cursor.
    pub fn props_open_location(&self) {
        let Some(path) = self.local.borrow().props_item.as_ref().map(|i| i.0.clone()) else {
            return;
        };
        self.dialog_cancel();
        let pane = self.ws.borrow().active;
        self.ws.borrow_mut().panes[pane].tab_mut().reveal(&path);
        self.after_nav(pane);
    }

    /// "Apply" next to Opens with: that program for every file of the type, from now on.
    pub fn props_apply(&self) {
        let i = self
            .with_win_ret(|w| w.global::<UiState>().get_props_app_index())
            .unwrap_or(0);
        let pick = {
            let l = self.local.borrow();
            l.props_open.as_ref().and_then(|(mime, apps)| {
                usize::try_from(i)
                    .ok()
                    .and_then(|i| apps.get(i))
                    .map(|a| (mime.clone(), a.clone()))
            })
        };
        let Some((mime, app)) = pick else { return };
        match apps::set_default(&mime, &app.id) {
            Ok(_) => {
                // show the new choice as current in the list
                let labels: Vec<slint::SharedString> = {
                    let mut l = self.local.borrow_mut();
                    let Some((_, apps)) = l.props_open.as_mut() else {
                        return;
                    };
                    for a in apps.iter_mut() {
                        a.is_default = a.id == app.id;
                    }
                    apps.iter()
                        .map(|a| {
                            if a.is_default {
                                format!("{}  (current)", a.name)
                            } else {
                                a.name.clone()
                            }
                        })
                        .map(|s| s.as_str().into())
                        .collect()
                };
                self.with_win(|w| {
                    let g = w.global::<UiState>();
                    g.set_props_apps(ModelRc::new(VecModel::from(labels)));
                    g.set_props_app_index(i);
                });
                let kind = self
                    .with_win_ret(|w| w.global::<UiState>().get_props_kind().to_string())
                    .unwrap_or(mime);
                self.flash(&fm_core::local_format!(
                    "Every {kind} now opens with {}",
                    "Fajlovi tipa {kind} sada se otvaraju pomoću {}",
                    app.name
                ));
            }
            Err(e) => self.flash(&fm_core::local_format!(
                "Could not save the choice: {e}",
                "Ne mogu da sačuvam izbor — {e}"
            )),
        }
    }
}

#[cfg(all(test, slint_inspect))]
mod advanced_tests {
    use super::*;
    use i_slint_backend_testing::ElementHandle;
    fn setup() -> (MainWindow, Rc<Ui>) {
        i_slint_backend_testing::init_no_event_loop();
        let win = MainWindow::new().unwrap();
        let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
        win.show().unwrap();
        win.global::<UiState>().set_dialog_kind(8);
        (win, ui)
    }
    #[test]
    fn checksum_tab_rejects_stale_result() {
        let (win, ui) = setup();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let paths = [path];
        let stop = Arc::new(AtomicBool::new(false));
        ui.local.borrow_mut().mode = Mode::Dialog(DialogAction::Info(stop.clone()));
        ui.local.borrow_mut().props_data = PropertyData::read(&paths, &stop);
        let g = win.global::<UiState>();
        let view = ui.props_view(&paths);
        assert!(view.can_hash && !view.can_show_usage);
        g.set_props(view);
        ElementHandle::find_by_accessible_label(&win, "SHA-256")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(g.get_props_tab(), 3);
        g.set_hashing(true);
        ui.finish_hash(&Arc::new(AtomicBool::new(false)), Ok("stale".into()));
        assert!(g.get_checksum().is_empty() && g.get_hashing());
        let sum = fm_core::props::sha256(&paths[0], &stop).unwrap();
        ui.finish_hash(&stop, Ok(sum.clone()));
        assert_eq!(g.get_checksum().as_str(), sum);
        assert!(!g.get_hashing());
        assert!(ElementHandle::find_by_accessible_label(&win, "Copy")
            .next()
            .is_some());
    }
    #[test]
    fn space_tab_shows_allocated_share() {
        let (win, ui) = setup();
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().to_owned()];
        ui.local.borrow_mut().props_data = PropertyData::read(&paths, &AtomicBool::new(false));
        ui.local.borrow_mut().props_extra.totals = Some(fm_core::props::Totals {
            disk_bytes: 4096,
            largest: vec![("A".into(), 2048)],
            direct_bytes: 1024,
            other_bytes: 1024,
            partial: true,
            ..Default::default()
        });
        let g = win.global::<UiState>();
        let v = ui.props_view(&paths);
        assert!(v.can_show_usage && !v.can_hash && v.usage_ready && v.usage_partial);
        assert_eq!(v.usage.row_count(), 3);
        assert_eq!(v.usage.row_data(0).unwrap().fraction, 0.5);
        assert_eq!(v.usage.row_data(0).unwrap().label.as_str(), "A/");
        g.set_props(v);
        ElementHandle::find_by_accessible_label(&win, "Disk usage")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(g.get_props_tab(), 4);
    }
}
