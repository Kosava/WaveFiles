use super::*;
use fm_core::i18n::text;

fn fold(s: &str) -> String {
    s.to_lowercase()
        .replace(['č', 'ć'], "c")
        .replace('š', "s")
        .replace('ž', "z")
        .replace('đ', "dj")
}

fn matches_query(label: &str, query: &str) -> bool {
    let label = fold(label);
    query.split_whitespace().all(|part| label.contains(part))
}

impl Ui {
    pub fn command_palette(&self) {
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return;
        }
        let (row, dual) = {
            let ws = self.ws.borrow();
            (
                ws.tab().focused().is_some() || !ws.tab().selection.is_empty(),
                ws.dual,
            )
        };
        let mut items = Vec::new();
        let mut add = |en, sr, run: fn(&Ui)| {
            items.push((self.key_label(text(en, sr)), MenuAct::Command(run)))
        };
        add(
            "Find files    Ctrl+Shift+F",
            "Pronađi fajlove    Ctrl+Shift+F",
            Ui::find_files_dialog,
        );
        add(
            "Search Home index   Ctrl+Shift+I",
            "Pretraži indeks Home foldera   Ctrl+Shift+I",
            Ui::indexed_dialog,
        );
        add(
            "Settings    Ctrl+,",
            "Podešavanja    Ctrl+,",
            Ui::settings_dialog,
        );
        add("Filter    Ctrl+F", "Filter    Ctrl+F", Ui::focus_filter);
        add("Edit path    Ctrl+L", "Izmeni putanju    Ctrl+L", |u| {
            let p = u.ws.borrow().active;
            u.start_path_edit(p)
        });
        add("New tab    Ctrl+T", "Nova kartica    Ctrl+T", |u| {
            let p = u.ws.borrow().active;
            u.new_tab(p)
        });
        add(
            "Reopen tab    Ctrl+Shift+T",
            "Vrati zatvorenu karticu    Ctrl+Shift+T",
            Ui::reopen_tab,
        );
        add(
            "Next tab    Ctrl+Tab",
            "Sledeća kartica    Ctrl+Tab",
            |u| u.cycle_tab(true),
        );
        add(
            "Previous tab    Ctrl+Shift+Tab",
            "Prethodna kartica    Ctrl+Shift+Tab",
            |u| u.cycle_tab(false),
        );
        add("Close tab    Ctrl+W", "Zatvori karticu    Ctrl+W", |u| {
            let p = u.ws.borrow().active;
            let i = u.ws.borrow().panes[p].active;
            u.close_tab(p, i)
        });
        add(
            "Toggle split view    F6",
            "Uključi ili isključi dva panela    F6",
            Ui::toggle_dual,
        );
        if dual {
            add("Switch pane    Tab", "Promeni panel    Tab", |u| {
                let p = u.ws.borrow().active;
                u.set_active(1 - p)
            });
            if row {
                add(
                    "Copy to other pane    F5",
                    "Kopiraj u drugi panel    F5",
                    |u| u.copy_move_to_other(false),
                );
                add(
                    "Move to other pane    Shift+F6",
                    "Premesti u drugi panel    Shift+F6",
                    |u| u.copy_move_to_other(true),
                );
            }
        }
        add(
            "Toggle sidebar    Ctrl+B",
            "Bočna traka    Ctrl+B",
            Ui::toggle_sidebar,
        );
        add(
            "Show hidden files    Ctrl+H",
            "Prikaži skrivene fajlove    Ctrl+H",
            Ui::toggle_hidden,
        );
        add("Details view", "Detaljni prikaz", |u| u.set_view(0));
        add("Thumbnails", "Sličice", |u| u.set_view(1));
        add("Icon view", "Ikone", |u| u.set_view(2));
        add("Compact list", "Kompaktna lista", |u| u.set_view(3));
        add("Back    Alt+←", "Nazad    Alt+←", |u| {
            u.nav_history(true)
        });
        add("Forward    Alt+→", "Napred    Alt+→", |u| {
            u.nav_history(false)
        });
        add(
            "Parent folder    Alt+↑",
            "Nadređeni folder    Alt+↑",
            Ui::nav_up,
        );
        add(
            "Connect to server    Ctrl+K",
            "Poveži se sa serverom    Ctrl+K",
            Ui::connect_dialog,
        );
        add("Undo    Ctrl+Z", "Poništi    Ctrl+Z", Ui::undo);
        add("Select all    Ctrl+A", "Izaberi sve    Ctrl+A", |u| {
            u.select_all_items();
        });
        if !self.local.borrow().shelf.is_empty() {
            add(
                "Copy shelf here   Ctrl+Shift+V",
                "Kopiraj sa police ovde   Ctrl+Shift+V",
                Ui::shelf_copy,
            );
        }
        if row {
            add(
                "Add to shelf   Ctrl+Shift+C",
                "Dodaj na policu   Ctrl+Shift+C",
                Ui::shelf_add,
            );
            add(
                "File viewer    Ctrl+F3",
                "Preglednik fajlova    Ctrl+F3",
                Ui::open_viewer,
            );
            add(
                "Quick preview    Space",
                "Brzi pregled    Space",
                Ui::toggle_preview,
            );
            add(
                "Delete permanently…    Shift+Del",
                "Trajno obriši…    Shift+Del",
                Ui::delete_permanently_dialog,
            );
        }
        add(
            "Quit WaveFiles    Ctrl+Q",
            "Zatvori WaveFiles    Ctrl+Q",
            Ui::quit,
        );
        add(
            "Cycle views    Ctrl+Shift+G",
            "Promeni prikaz    Ctrl+Shift+G",
            Ui::toggle_view,
        );
        add("Larger icons", "Povećaj ikone", |u| u.zoom(20.));
        add("Smaller icons", "Smanji ikone", |u| u.zoom(-20.));
        add("Sort by name", "Sortiraj po nazivu", |u| {
            let p = u.ws.borrow().active;
            u.sort_by(p, 0)
        });
        add("Sort by size", "Sortiraj po veličini", |u| {
            let p = u.ws.borrow().active;
            u.sort_by(p, 1)
        });
        add("Sort by date modified", "Sortiraj po datumu izmene", |u| {
            let p = u.ws.borrow().active;
            u.sort_by(p, 2)
        });
        add("Sort by type", "Sortiraj po vrsti", |u| {
            let p = u.ws.borrow().active;
            u.sort_by(p, 3)
        });
        if self.local.borrow().job.is_some() {
            add(
                "Pause or resume transfer",
                "Pauziraj ili nastavi prenos",
                Ui::toggle_pause,
            );
            add("Cancel transfer", "Otkaži prenos", Ui::cancel_job);
        }
        // Share availability, target snapshots and confirmation paths with the context menu.
        for on_row in [true, false] {
            if on_row && !row {
                continue;
            }
            for (mut label, act) in self.menu_items(on_row) {
                let Some(act) = act else { continue };
                let key = match &act {
                    MenuAct::Copy => "Ctrl+C",
                    MenuAct::Cut => "Ctrl+X",
                    MenuAct::Paste => "Ctrl+V",
                    MenuAct::Rename => "F2",
                    MenuAct::Trash => "Del",
                    MenuAct::NewFolder => "F7",
                    MenuAct::Refresh => "Ctrl+R",
                    MenuAct::Open => "Enter",
                    MenuAct::OpenWith => "Shift+Enter",
                    _ => "",
                };
                if !key.is_empty() {
                    label.push_str("    ");
                    label.push_str(key);
                    label = self.key_label(&label);
                }
                if matches!(act, MenuAct::Custom(..)) {
                    label = format!("{} · {label}", text("Custom", "Moja komanda"));
                }
                if !items.iter().any(|(l, _)| l == &label) {
                    items.push((label, act));
                }
            }
        }
        self.open_dialog(
            DialogAction::Palette(items, vec![]),
            11,
            text("Command palette", "Paleta komandi"),
            "",
            "",
            text("Run", "Pokreni"),
        );
        self.palette_filter("");
    }

    pub fn palette_filter(&self, query: &str) {
        let query = fold(query);
        let mut labels = Vec::new();
        {
            let mut local = self.local.borrow_mut();
            let Mode::Dialog(DialogAction::Palette(items, visible)) = &mut local.mode else {
                return;
            };
            visible.clear();
            for (i, (label, _)) in items.iter().enumerate() {
                if matches_query(label, &query) {
                    visible.push(i);
                    labels.push(slint::SharedString::from(label.as_str()));
                }
            }
        }
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_dialog_index(0);
            g.set_dialog_items(ModelRc::new(VecModel::from(labels)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serbian_search_accepts_plain_latin_and_reordered_words() {
        assert!(matches_query("Pronađi fajlove", &fold("FAJL pronadj")));
        assert!(matches_query("Bočna traka", &fold("bocna")));
        assert!(matches_query("Podešavanja", &fold("PODEŠ")));
        assert!(!matches_query("Nova kartica", "nova datoteka"));
    }

    fn setup() -> (MainWindow, Rc<Ui>) {
        i_slint_backend_testing::init_no_event_loop();
        let win = MainWindow::new().unwrap();
        let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
        ui.local.borrow_mut().settings = Some(tools::Settings {
            actions: vec!["FolderDemo = code %d".into(), "FileDemo = kate %f".into()],
            ..Default::default()
        });
        (win, ui)
    }

    #[test]
    fn shortcut_filter_and_execute() {
        let (win, ui) = setup();
        let g = win.global::<UiState>();
        assert!(!ui.on_key("p", true, false, false));
        assert!(ui.on_key("P", true, true, false));
        assert_eq!(g.get_dialog_kind(), 11);
        assert!(!ui.on_key("P", true, true, false));
        let sidebar = ui.ws.borrow().sidebar;
        ui.palette_filter("CTRL+B");
        assert_eq!(g.get_dialog_items().row_count(), 1);
        ui.dialog_accept();
        assert_ne!(ui.ws.borrow().sidebar, sidebar);
        assert_eq!(g.get_dialog_kind(), 0);
    }

    #[test]
    fn empty_results_do_not_execute_and_escape_restores_normal_mode() {
        let (win, ui) = setup();
        ui.command_palette();
        ui.palette_filter("xyz-nothing");
        ui.dialog_accept();
        assert_eq!(win.global::<UiState>().get_dialog_kind(), 11);
        ui.dialog_cancel();
        assert!(matches!(ui.local.borrow().mode, Mode::Normal));
    }

    #[test]
    fn custom_actions_and_two_pane_commands_follow_context() {
        let (win, ui) = setup();
        let g = win.global::<UiState>();
        ui.command_palette();
        ui.palette_filter("demo");
        assert_eq!(g.get_dialog_items().row_count(), 1);
        assert!(g
            .get_dialog_items()
            .row_data(0)
            .unwrap()
            .contains("FolderDemo"));
        ui.palette_filter("ctrl+shift+s");
        assert_eq!(g.get_dialog_items().row_count(), 0);
        ui.dialog_cancel();
        ui.ws.borrow_mut().dual = true;
        ui.command_palette();
        ui.palette_filter("ctrl+shift+s");
        assert_eq!(g.get_dialog_items().row_count(), 1);
    }
}

#[cfg(test)]
#[test]
fn palette_keyboard_events_reach_search_and_list() {
    use slint::platform::{Key, WindowEvent};
    i_slint_backend_testing::init_no_event_loop();
    let win = MainWindow::new().unwrap();
    let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
    ui.local.borrow_mut().settings = Some(tools::Settings::default());
    let g = win.global::<UiState>();
    let filter = ui.clone();
    g.on_palette_filter(move |s| filter.palette_filter(s.as_str()));
    let cancel = ui.clone();
    g.on_dialog_cancel(move || cancel.dialog_cancel());
    win.show().unwrap();
    ui.command_palette();
    let press = |text: slint::SharedString| {
        win.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        win.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    };
    press(Key::DownArrow.into());
    assert_eq!(g.get_dialog_index(), 1);
    for c in "ctrl+b".chars() {
        press(c.into());
    }
    assert_eq!(g.get_dialog_index(), 0);
    assert_eq!(g.get_dialog_items().row_count(), 1);
    press(Key::Escape.into());
    assert_eq!(g.get_dialog_kind(), 0);
}
