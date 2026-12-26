use super::*;
use fm_core::{
    i18n::text,
    ops::sync::{self, Direction, Plan},
};

impl Ui {
    pub fn sync_folders(&self) {
        let ws = self.ws.borrow();
        if !ws.dual {
            self.flash(text("Open both panels first", "Prvo otvori oba panela"));
            return;
        }
        if self.busy() || !self.local.borrow().queue.is_empty() {
            self.flash(text(
                "Wait for transfers to finish",
                "Sačekaj da se prenosi završe",
            ));
            return;
        }
        let (a, b) = (ws.panes[0].tab(), ws.panes[1].tab());
        for t in [a, b] {
            if t.loading
                || t.error.is_some()
                || t.search.is_some()
                || !t.filter.is_empty()
                || fm_core::gallery::is_root(&t.path)
                || fm_core::recent::is_root(&t.path)
                || fm_core::trashbin::is_inside(&t.path)
                || t.path.starts_with(fm_core::appmenu::tree_root())
                || t.path.starts_with(fm_core::archive::cache_root())
            {
                self.flash(text(
                    "Open two folders without filters or searches",
                    "Otvori dva foldera bez filtera ili pretrage",
                ));
                return;
            }
        }
        if a.show_hidden != b.show_hidden {
            self.flash(text(
                "Match hidden file settings in both panes",
                "Uskladi prikaz skrivenih fajlova u oba panela",
            ));
            return;
        }
        let paths = [a.path.clone(), b.path.clone()];
        let hidden = a.show_hidden;
        drop(ws);
        let items: Vec<slint::SharedString> = vec![
            text("Both ways", "Oba smera").into(),
            text("Left → Right", "Levo → Desno").into(),
            text("Right → Left", "Desno → Levo").into(),
        ];
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_items(ModelRc::new(VecModel::from(items)));
            g.set_dialog_index(0);
        });
        self.open_dialog(DialogAction::SyncDirection(paths,hidden),3,
            text("Sync folders","Sinhronizacija foldera"),
            text("Include subfolders. Copy missing files and update older ones. No deletions.",
                 "Uključi podfoldere. Kopiraj fajlove koji nedostaju i ažuriraj starije. Bez brisanja."),
            "",text("Preview","Pregled"));
    }

    pub(super) fn scan_sync(&self, paths: [PathBuf; 2], hidden: bool) {
        let direction = match self.with_win_ret(|w| w.global::<UiState>().get_dialog_index()) {
            Some(0) => Direction::Both,
            Some(1) => Direction::ToRight,
            Some(2) => Direction::ToLeft,
            _ => return,
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.open_dialog(
            DialogAction::Info(stop.clone()),
            6,
            text("Sync folders", "Sinhronizacija foldera"),
            text("Scanning folders…", "Pregledam foldere…"),
            "",
            text("Cancel", "Otkaži"),
        );
        std::thread::spawn(move || {
            let result = sync::preview(paths, direction, hidden, &stop);
            let _ = slint::invoke_from_event_loop(move || {
                with_ui(|ui| {
                    if !matches!(&ui.local.borrow().mode,Mode::Dialog(DialogAction::Info(token)) if Arc::ptr_eq(token,&stop))
                    {
                        return;
                    }
                    ui.close_dialog();
                    match result {
                        Err(e) => {
                            ui.info_dialog(text("Sync folders", "Sinhronizacija foldera"), &e)
                        }
                        Ok(plan) => ui.show_sync(plan, hidden),
                    }
                })
            });
        });
    }

    pub(super) fn show_sync(&self, plan: Plan, hidden: bool) {
        let n = plan.count();
        let skip = plan.skipped();
        let title = fm_core::local_format!(
            "Sync • {n} changes, {skip} skipped",
            "Sinhronizacija • promena {n}, preskočeno {skip}"
        );
        let message = if hidden {
            text(
                "Includes hidden items. Older versions go to Trash.",
                "Uključene su skrivene stavke. Starije verzije idu u kantu.",
            )
        } else {
            text(
                "Hidden items excluded. Older versions go to Trash.",
                "Skrivene stavke su izostavljene. Starije verzije idu u kantu.",
            )
        };
        let rows: Vec<slint::SharedString> = plan
            .roots()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let label = if i == 0 {
                    text("Left", "Levo")
                } else {
                    text("Right", "Desno")
                };
                format!("{label}  ·  {}", p.display()).into()
            })
            .chain(plan.rows().map(Into::into))
            .collect();
        self.with_win(|w| {
            w.global::<UiState>()
                .set_dialog_items(ModelRc::new(VecModel::from(rows)))
        });
        if n == 0 {
            self.open_dialog(
                DialogAction::Info(Arc::new(AtomicBool::new(false))),
                9,
                &title,
                text("No changes to apply.", "Nema promena za primenu."),
                "",
                text("Close", "Zatvori"),
            );
        } else {
            self.open_dialog(
                DialogAction::Sync(plan),
                10,
                &title,
                message,
                "",
                text("Apply changes", "Primeni promene"),
            );
        }
    }
}
