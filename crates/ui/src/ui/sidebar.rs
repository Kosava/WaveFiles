use super::*;

impl Ui {
    // ───────────────────────── preview (Space) ─────────────────────────

    pub fn toggle_preview(&self) {
        let open = !self.local.borrow().preview_open;
        self.local.borrow_mut().preview_open = open;
        self.with_win(|w| w.global::<UiState>().set_preview_open(open));
        if open {
            self.request_preview();
        }
    }

    pub fn close_preview(&self) {
        self.local.borrow_mut().preview_open = false;
        self.with_win(|w| w.global::<UiState>().set_preview_open(false));
    }

    /// Cursor moved while the drawer is open → preview the new item.
    pub fn follow_preview(&self) {
        if self.local.borrow().preview_open {
            self.request_preview();
        }
    }

    pub(super) fn request_preview(&self) {
        let path = {
            let ws = self.ws.borrow();
            let t = ws.tab();
            t.focused().map(|e| t.path_of(e))
        };
        let seq = {
            let mut l = self.local.borrow_mut();
            l.preview_seq += 1;
            l.preview_seq
        };
        let Some(path) = path else {
            self.with_win(|w| {
                let g = w.global::<UiState>();
                g.set_preview_title("".into());
                g.set_preview_info("".into());
                g.set_preview_text(
                    fm_core::i18n::text("Nothing selected", "Ništa nije označeno").into(),
                );
                g.set_preview_has_image(false);
            });
            return;
        };
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_preview_title(title.as_str().into());
            g.set_preview_info(fm_core::i18n::text("Loading…", "Učitavanje…").into());
        });
        std::thread::spawn(move || {
            let data = preview::build(&path);
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.on_preview(seq, data)));
        });
    }

    pub fn on_preview(&self, seq: u64, data: PreviewData) {
        {
            let l = self.local.borrow();
            if !l.preview_open || l.preview_seq != seq {
                return; // stale: the cursor has moved on
            }
        }
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_preview_title(data.title.as_str().into());
            g.set_preview_info(data.info.as_str().into());
            match data.body {
                PreviewBody::Text {
                    mut text,
                    truncated,
                } => {
                    if truncated {
                        text.push_str(fm_core::i18n::text(
                            "\n\n… (truncated at 64 KiB)",
                            "\n\n… (skraćeno na 64 KiB)",
                        ));
                    }
                    g.set_preview_has_image(false);
                    g.set_preview_text(text.as_str().into());
                }
                PreviewBody::Image {
                    width,
                    height,
                    rgba,
                } => {
                    let buf =
                        SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, width, height);
                    g.set_preview_image(Image::from_rgba8(buf));
                    g.set_preview_has_image(true);
                    g.set_preview_text("".into());
                }
                PreviewBody::None => {
                    g.set_preview_has_image(false);
                    g.set_preview_text("".into());
                }
                PreviewBody::Error(e) => {
                    g.set_preview_has_image(false);
                    g.set_preview_text(
                        fm_core::local_format!(
                            "Cannot preview: {e}",
                            "Pregled nije dostupan — {e}"
                        )
                        .as_str()
                        .into(),
                    );
                }
            }
        });
    }

    // ───────────────────────── sidebar ─────────────────────────

    pub(super) fn place_cfg(&self) -> PlaceConfig {
        self.local
            .borrow_mut()
            .place_cfg
            .get_or_insert_with(PlaceConfig::load)
            .clone()
    }

    pub(super) fn save_place_cfg(&self, cfg: PlaceConfig) {
        if let Err(e) = cfg.save() {
            self.flash(&fm_core::local_format!(
                "Could not save places: {e}",
                "Ne mogu da sačuvam mesta — {e}"
            ));
        }
        self.local.borrow_mut().place_cfg = Some(cfg);
        self.refresh_places();
    }

    pub fn refresh_places(&self) {
        let initial = {
            let mut l = self.local.borrow_mut();
            if l.scanning_places {
                l.rescan_places = true;
                return;
            }
            l.scanning_places = true;
            !std::mem::replace(&mut l.places_started, true)
        };
        let cfg = self.place_cfg();
        std::thread::spawn(move || {
            let main = places::bookmarks(&cfg);
            let user = places::user_bookmarks(&cfg);
            let remote = places::remote_places(&cfg);
            if initial {
                let cached = places::cached_devices();
                let groups = (main.clone(), user.clone(), remote.clone());
                let _ = slint::invoke_from_event_loop(move || {
                    with_ui(|ui| ui.set_places(groups.0, cached, groups.1, groups.2))
                });
            }
            let drives = places::drives(); // statvfs: may block, hence the worker
            let extra = places::devices(&drives); // lsblk / gio, bounded by timeouts
            let mut devices = drives;
            devices.extend(extra);
            places::save_devices(&devices);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    let again = {
                        let mut l = ui.local.borrow_mut();
                        l.scanning_places = false;
                        std::mem::take(&mut l.rescan_places)
                    };
                    ui.set_places(main, devices, user, remote);
                    if again {
                        ui.refresh_places()
                    }
                })
            });
        });
    }

    pub(super) fn place_item(p: Place) -> PlaceItem {
        let (free_text, usage) = match (p.free, p.total) {
            (Some(f), Some(t)) if t > 0 => (
                fm_core::local_format!(
                    "{} free of {}",
                    "{} slobodno od {}",
                    fmt::format_size(f),
                    fmt::format_size(t)
                ),
                1.0 - f as f32 / t as f32,
            ),
            _ => (p.note.clone().unwrap_or_default(), 0.0),
        };
        PlaceItem {
            label: p.label.as_str().into(),
            path: p.path.to_string_lossy().as_ref().into(),
            kind: match p.kind {
                PlaceKind::Home => 0,
                PlaceKind::Folder => 1,
                PlaceKind::Root => 2,
                PlaceKind::Drive => 3,
                PlaceKind::Unmounted => 4,
                PlaceKind::Device => 5,
                PlaceKind::Network => 6,
                PlaceKind::Apps => 7,
                PlaceKind::File => 8,
                PlaceKind::Trash => 9,
                PlaceKind::Gallery => 10,
                PlaceKind::Recent => 11,
            },
            free_text: free_text.as_str().into(),
            usage,
            device: p.device.clone().unwrap_or_default().as_str().into(),
            ejectable: p.ejectable,
            eject_tip: match p.kind {
                PlaceKind::Device | PlaceKind::Network => {
                    fm_core::i18n::text("Disconnect", "Prekini vezu")
                }
                _ if p
                    .device
                    .as_deref()
                    .is_some_and(fm_core::volumes::is_removable) =>
                {
                    fm_core::i18n::text("Eject", "Izbaci")
                }
                _ => fm_core::i18n::text("Unmount", "Demontiraj"),
            }
            .into(),
        }
    }

    pub(super) fn set_places(
        &self,
        main: Vec<Place>,
        devices: Vec<Place>,
        user: Vec<Place>,
        remote: Vec<Place>,
    ) {
        self.remotes
            .set_vec(remote.into_iter().map(Self::place_item).collect::<Vec<_>>());
        self.places
            .set_vec(main.into_iter().map(Self::place_item).collect::<Vec<_>>());
        self.devices.set_vec(
            devices
                .into_iter()
                .map(Self::place_item)
                .collect::<Vec<_>>(),
        );
        self.bookmarks
            .set_vec(user.into_iter().map(Self::place_item).collect::<Vec<_>>());
    }

    pub fn add_bookmarks(&self, dirs: &[PathBuf]) {
        let dirs = dirs.to_vec();
        std::thread::spawn(move || {
            let dirs: Vec<_> = dirs.into_iter().filter(|p| p.exists()).collect();
            let defaults: Vec<PathBuf> = places::default_places()
                .into_iter()
                .map(|p| p.path)
                .collect();
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| ui.commit_bookmarks(dirs, defaults))
            });
        });
    }
    fn commit_bookmarks(&self, dirs: Vec<PathBuf>, defaults: Vec<PathBuf>) {
        let mut cfg = self.place_cfg();
        let n = dirs.iter().filter(|d| cfg.add(d, &defaults)).count();
        if n == 0 {
            self.flash(fm_core::i18n::text("Already in Places", "Već je u mestima"));
        } else {
            self.flash(fm_core::i18n::text("Added to Places", "Dodato u mesta"));
            self.save_place_cfg(cfg);
        }
    }

    /// The › after a folder of the address bar: its subfolders, to jump into.
    pub fn crumb_menu(&self, pane: usize, idx: usize, x: f32, y: f32) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        self.set_active(pane);
        let (dir, hidden, next) = {
            let ws = self.ws.borrow();
            let t = ws.panes[pane].tab();
            let crumbs = breadcrumbs(&t.path);
            let Some((_, dir)) = crumbs.get(idx).cloned() else {
                return;
            };
            // the folder of the path that continues from here: shown first
            (dir, t.show_hidden, crumbs.get(idx + 1).map(|c| c.1.clone()))
        };
        let origin = self.ws.borrow().panes[pane].tab().id();
        std::thread::spawn(move || {
            let mut dirs: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| e.path().is_dir())
                        .map(|e| (fm_core::entry::display_name(&e.file_name()).0, e.path()))
                        .filter(|(n, _)| hidden || !n.starts_with('.'))
                        .collect()
                })
                .unwrap_or_default();
            dirs.sort_by(|a, b| {
                fm_core::sort::natural_cmp(&a.0.to_lowercase(), &b.0.to_lowercase())
            });
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if matches!(ui.local.borrow().mode, Mode::Normal)
                        && ui.ws.borrow().panes[pane].tab().id() == origin
                    {
                        ui.show_crumbs(dirs, next, x, y);
                    }
                })
            });
        });
    }
    fn show_crumbs(&self, mut dirs: Vec<(String, PathBuf)>, next: Option<PathBuf>, x: f32, y: f32) {
        const MAX: usize = 60;
        let total = dirs.len();
        let mut m: Vec<(String, Option<MenuAct>)> = Vec::new();
        if let Some(n) = next
            .as_ref()
            .and_then(|n| dirs.iter().position(|d| &d.1 == n))
        {
            let (name, p) = dirs.remove(n);
            m.push((name, Some(MenuAct::GoTo(p))));
            if !dirs.is_empty() {
                m.push(("-".into(), None));
            }
        }
        for (name, p) in dirs.into_iter().take(MAX) {
            m.push((name, Some(MenuAct::GoTo(p))));
        }
        if total > MAX + 1 {
            m.push((
                fm_core::local_format!(
                    "… {} more — type the name in the address bar",
                    "… još {} — unesi naziv u traku adrese",
                    total - MAX - 1
                ),
                None,
            ));
        }
        if m.is_empty() {
            m.push((
                fm_core::i18n::text("No folders here", "Ovde nema foldera").into(),
                None,
            ));
        }
        self.present_menu(m, x, y);
    }

    /// Right click in the sidebar: `kind` is -1 for the empty space.
    pub fn place_context(&self, path: String, device: String, kind: i32, x: f32, y: f32) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        let p = PathBuf::from(&path);
        let mut m: Vec<(String, Option<MenuAct>)> = Vec::new();
        let sep = || ("-".to_owned(), None);
        let folder_items = |m: &mut Vec<(String, Option<MenuAct>)>| {
            m.push((
                fm_core::i18n::text("Open", "Otvori").into(),
                Some(MenuAct::GoTo(p.clone())),
            ));
            m.push((
                fm_core::i18n::text("Open in new tab", "Otvori u novoj kartici").into(),
                Some(MenuAct::NewTabAt(p.clone())),
            ));
            m.push((
                fm_core::i18n::text("Open terminal here", "Otvori terminal ovde").into(),
                Some(MenuAct::Terminal(p.clone())),
            ));
        };
        match kind {
            0..=2 => {
                folder_items(&mut m);
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Remove from Places", "Ukloni iz mesta").into(),
                    Some(MenuAct::PlaceRemove(p.clone())),
                ));
            }
            6 => {
                folder_items(&mut m);
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Connect to Server…", "Poveži se sa serverom…").into(),
                    Some(MenuAct::Connect),
                ));
                m.push((
                    fm_core::i18n::text("Remove from Places", "Ukloni iz mesta").into(),
                    Some(MenuAct::PlaceRemove(p.clone())),
                ));
            }
            9 => {
                m.push((
                    fm_core::i18n::text("Open", "Otvori").into(),
                    Some(MenuAct::GoTo(p.clone())),
                ));
                m.push((
                    fm_core::i18n::text("Open in new tab", "Otvori u novoj kartici").into(),
                    Some(MenuAct::NewTabAt(p.clone())),
                ));
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Empty trash", "Isprazni kantu").into(),
                    Some(MenuAct::TrashEmpty),
                ));
            }
            8 => {
                m.push((
                    fm_core::i18n::text("Open", "Otvori").into(),
                    Some(MenuAct::OpenPath(p.clone())),
                ));
                if let Some(parent) = p.parent() {
                    m.push((
                        fm_core::i18n::text("Open containing folder", "Otvori matični folder")
                            .into(),
                        Some(MenuAct::GoTo(parent.to_path_buf())),
                    ));
                }
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Remove from Places", "Ukloni iz mesta").into(),
                    Some(MenuAct::PlaceRemove(p.clone())),
                ));
            }
            7 => {
                m.push((
                    fm_core::i18n::text("Open", "Otvori").into(),
                    Some(MenuAct::GoTo(p.clone())),
                ));
                m.push((
                    fm_core::i18n::text("Open in new tab", "Otvori u novoj kartici").into(),
                    Some(MenuAct::NewTabAt(p.clone())),
                ));
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Remove from Places", "Ukloni iz mesta").into(),
                    Some(MenuAct::PlaceRemove(p.clone())),
                ));
            }
            3 | 5 if !path.is_empty() => {
                folder_items(&mut m);
                m.push(sep());
                m.push((
                    fm_core::i18n::text("Unmount / eject", "Demontiraj / izbaci").into(),
                    Some(MenuAct::PlaceEject(device, p.clone())),
                ));
            }
            3..=5 => m.push((
                fm_core::i18n::text("Mount", "Montiraj").into(),
                Some(MenuAct::PlaceMount(device)),
            )),
            _ => {
                m.push((
                    fm_core::i18n::text("Connect to Server…", "Poveži se sa serverom…").into(),
                    Some(MenuAct::Connect),
                ));
                m.push((
                    fm_core::i18n::text("Restore default places", "Vrati početna mesta").into(),
                    Some(MenuAct::PlacesRestore),
                ));
            }
        }
        self.present_menu(m, x, y);
    }

    /// Sidebar click on a device that is not mounted: mount on a worker (udisksctl / gio can
    /// take seconds, or ask polkit), then open it in the active pane.
    pub fn mount_device(&self, device: String) {
        self.flash(fm_core::i18n::text("Mounting…", "Montiranje…"));
        std::thread::spawn(move || {
            let res = volumes::mount(&device);
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.mount_done(res)));
        });
    }

    pub(super) fn mount_done(&self, res: Result<PathBuf, String>) {
        match res {
            Ok(path) => {
                self.flash(fm_core::i18n::text("Mounted", "Montirano"));
                let pane = self.ws.borrow().active;
                self.navigate(pane, path);
            }
            Err(e) => self.info_dialog(
                fm_core::i18n::text("Could not mount", "Ne mogu da montiram"),
                &e,
            ),
        }
        self.refresh_places();
    }

    /// Eject button next to a mounted drive / phone.
    pub fn eject_device(&self, device: String, mount_path: PathBuf) {
        self.flash(fm_core::i18n::text("Unmounting…", "Demontiranje…"));
        std::thread::spawn(move || {
            let res = volumes::unmount(&device).map(|_| mount_path);
            let _ = slint::invoke_from_event_loop(move || with_ui(|ui| ui.eject_done(res)));
        });
    }

    pub(super) fn eject_done(&self, res: Result<PathBuf, String>) {
        match res {
            Ok(mount) => {
                self.flash(fm_core::i18n::text(
                    "Safe to remove",
                    "Bezbedno je ukloniti uređaj",
                ));
                // no tab may be left standing inside a mount that is gone
                let home = directories::BaseDirs::new()
                    .map(|b| b.home_dir().to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("/"));
                for pane in 0..2 {
                    let inside = self.ws.borrow().panes[pane].tab().path.starts_with(&mount);
                    if inside {
                        self.navigate(pane, home.clone());
                    }
                }
            }
            Err(e) => self.info_dialog(
                fm_core::i18n::text("Could not unmount", "Ne mogu da demontiram"),
                &e,
            ),
        }
        self.refresh_places();
    }
}
