//! WaveFiles — dual-pane file manager for Linux (Rust + Slint).

slint::include_modules!();

mod file_clipboard;
mod icons;
mod keys;
mod model;
mod native_drag;
mod theme;
mod thumbs;
mod ui;
mod x_drag;

use fm_core::Workspace;
use slint::ComponentHandle;
use std::path::PathBuf;
use ui::Ui;

struct Args {
    paths: Vec<PathBuf>,
    dual: Option<bool>,
    frameless: bool,
    theme: Option<PathBuf>,
}

fn parse_args() -> Args {
    let mut a = Args {
        paths: vec![],
        dual: None,
        frameless: false,
        theme: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dual" => a.dual = Some(true),
            "--single" => a.dual = Some(false),
            "--frameless" => a.frameless = true,
            "--theme" => a.theme = it.next().map(PathBuf::from),
            "-h" | "--help" => {
                println!(
                    "wavefiles [LEFT_DIR [RIGHT_DIR]] [--dual] [--frameless] [--theme FILE]\n\n\
                     --dual        start with two panes (default: one pane, F6 toggles split; Settings can change it)\n\
                     --frameless   no window decorations (let your WM draw/own the frame)\n\
                     --theme FILE  extra theme file (see crates/ui/src/theme.rs)"
                );
                std::process::exit(0);
            }
            // the places that have an address of their own
            p if p.starts_with(fm_core::gallery::URI.trim_end_matches('/')) => {
                a.paths.push(fm_core::gallery::root())
            }
            p if p.starts_with("recent:") => a.paths.push(fm_core::recent::root()),
            p if p.starts_with("trash:") => a.paths.push(
                fm_core::trashbin::path_of_uri(p).unwrap_or_else(fm_core::trashbin::files_dir),
            ),
            p => a
                .paths
                .push(std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p))),
        }
    }
    a
}

fn main() -> Result<(), slint::PlatformError> {
    let args = parse_args();
    install_crash_log();
    let win = MainWindow::new()?;
    // WM class / Wayland app_id — match on `wavefiles` in your WM rules and panels.
    // It has to come after the first window is made (before that Slint has no context and
    // the call is silently refused) and before the window is shown.
    if let Err(e) = slint::set_xdg_app_id("wavefiles") {
        eprintln!("could not set the app id: {e}");
    }
    let settings = fm_core::tools::Settings::load();
    set_language(settings.serbian);
    settings.apply_globals();
    // `--theme` wins over the Settings choice; ~/.config/slintcommander/theme.conf is applied on top of both
    let theme_choice = args.theme.clone().or_else(|| {
        Some(PathBuf::from(if settings.theme.is_empty() {
            "dark"
        } else {
            &settings.theme
        }))
    });
    theme::load(&win, theme_choice);
    icons::set_theme(&settings.icon_theme);
    fm_core::gallery::set_setting(&settings.gallery_folders);
    win.global::<UiState>()
        .set_columns(ui::column_model(&settings.columns));
    win.global::<UiState>().set_frameless(args.frameless);
    win.global::<UiState>()
        .set_sidebar_width(settings.sidebar_px() as f32);
    win.global::<UiState>()
        .set_hide_single_tab(settings.hide_single_tab);
    win.global::<UiState>()
        .set_sidebar_resizable(!settings.sidebar_fixed);

    let home = directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"));
    let left = args.paths.first().cloned().unwrap_or_else(|| home.clone());
    let right = args.paths.get(1).cloned().unwrap_or_else(|| {
        let dl = home.join("Downloads");
        if dl.is_dir() {
            dl
        } else {
            home.clone()
        }
    });

    let dual = args.dual.unwrap_or(settings.start_dual);
    let mut ws = Workspace::new(left, right, dual);
    // no folders on the command line: the tabs of the last session (Settings can turn this off)
    if args.paths.is_empty() && !settings.no_restore_tabs {
        if let Some(s) = fm_core::session::Session::load() {
            s.apply(&mut ws);
            if let Some(d) = args.dual {
                ws.dual = d;
            }
        }
    }
    let view = fm_core::ViewMode::from_name(&settings.default_view);
    for pane in ws.panes.iter_mut() {
        pane.view_mode = view;
        if settings.show_hidden {
            for t in pane.tabs.iter_mut() {
                t.toggle_hidden();
            }
        }
    }
    let ui = Ui::new(&win, ws);
    wire(&win, &ui);
    ui::install(ui.clone());
    let close_ui = ui.clone();
    win.window().on_close_requested(move || {
        if close_ui.allow_close() {
            slint::CloseRequestResponse::HideWindow
        } else {
            slint::CloseRequestResponse::KeepWindowShown
        }
    });
    ui.load_shortcuts();
    ui.load_servers();
    ui.start();
    win.show()?;
    ui.apply_zoom();
    if !x_drag::install(&win, &ui) {
        native_drag::install(&win, &ui.drag_timer);
    }
    let r = slint::run_event_loop();
    ui.flush_zoom();
    if let Err(e) = ui.local.borrow().folder_views.save() {
        eprintln!("Could not save folder views: {e}");
    }
    ui.drag_timer.stop();
    ui.x_drag.borrow_mut().take();
    ui.drag_bridge.borrow_mut().take();
    // the window is closed: remember its tabs for the next start
    if let Err(e) = fm_core::session::Session::of(&ui.ws.borrow()).save() {
        eprintln!("wavefiles: could not save the session: {e}");
    }
    r
}

/// Connect every `UiState` callback to a `Ui` method.
fn wire(win: &MainWindow, ui: &std::rc::Rc<Ui>) {
    let g = win.global::<UiState>();
    macro_rules! cb {
        ($ui:ident, $on:ident ( $($a:ident),* ) $body:expr) => {{
            let $ui = $ui.clone();
            g.$on(move |$($a),*| $body);
        }};
    }

    cb!(ui, on_key(text, ctrl, shift, alt) ui.on_key(text.as_str(), ctrl, shift, alt));

    cb!(ui, on_pane_activated(p) {
        // clicking anywhere in a pane ends path editing and returns focus to the list
        ui.end_path_edit();
        ui.set_active(pane_ix(p));
        ui.with_win(|w| w.invoke_focus_main());
    });
    cb!(ui, on_access_open(pane, row) {
        let p = pane_ix(pane);
        if matches!(ui.local.borrow().mode, ui::Mode::Normal)
            && (row as usize) < ui.ws.borrow().panes[p].tab().view.len()
        {
            ui.set_active(p);
            ui.open_row(p, row as usize);
        }
    });
    cb!(ui, on_row_pressed(pane, row, ctrl, shift) ui.mouse_press(pane_ix(pane), row as usize, ctrl, shift));
    cb!(ui, on_group_clicked(pane, row, arrow, ctrl) ui.group_clicked(pane_ix(pane), row as usize, arrow, ctrl));

    cb!(ui, on_tab_clicked(pane, idx) ui.activate_tab(pane_ix(pane), idx as usize));
    cb!(ui, on_tab_closed(pane, idx) ui.close_tab(pane_ix(pane), idx as usize));
    cb!(ui, on_tab_new(pane) ui.new_tab(pane_ix(pane)));

    cb!(ui, on_crumb_clicked(pane, idx) {
        let pane = pane_ix(pane);
        let target = {
            let ws = ui.ws.borrow();
            fm_core::tab::breadcrumbs(&ws.panes[pane].tab().path).get(idx as usize).map(|c| c.1.clone())
        };
        if let Some(p) = target {
            ui.navigate(pane, p);
        }
    });
    cb!(ui, on_move_column(index, delta) ui.move_column(index, delta));
    cb!(ui, on_reset_columns() ui.reset_columns());
    cb!(ui, on_reset_keys() ui.shortcut_draft(true));
    cb!(ui, on_settings_action_add(t) ui.change_action(-1,t.as_str()));
    cb!(ui, on_settings_action_remove(i) ui.change_action(i,""));
    cb!(ui, on_settings_gallery_add(t) ui.settings_gallery_add(t.as_str()));
    cb!(ui, on_settings_gallery_add_current() ui.settings_gallery_add_current());
    cb!(ui, on_settings_gallery_remove(i) ui.settings_gallery_remove(i.max(0) as usize));
    cb!(ui, on_settings_clear_thumbs() ui.settings_clear_thumbs());
    cb!(ui, on_settings_reset() ui.settings_reset());
    cb!(ui, on_settings_open_config() ui.settings_open_config());
    cb!(ui, on_props_access(who, level) ui.props_access(who.max(0) as usize, level.max(0) as usize));
    cb!(ui, on_props_exec(on) ui.props_exec(on));
    cb!(ui, on_props_open_location() ui.props_open_location());
    cb!(ui, on_crumb_menu(pane, idx, x, y) ui.crumb_menu(pane_ix(pane), idx as usize, x, y));
    cb!(ui, on_path_edit_start(pane) ui.start_path_edit(pane_ix(pane)));
    cb!(ui, on_path_submitted(pane, text) ui.submit_path(pane_ix(pane), text.as_str()));
    cb!(ui, on_path_edit_cancel() ui.end_path_edit());

    cb!(ui, on_sort_clicked(pane, col) ui.sort_by(pane_ix(pane), col));
    cb!(ui,on_grid_zoom(delta) ui.zoom(delta));
    cb!(ui, on_grid_columns(pane, cols) ui.set_grid_cols(pane_ix(pane), cols.max(1) as usize));
    cb!(ui, on_grid_width(pane, px) ui.set_grid_width(pane_ix(pane), px));
    cb!(ui, on_grid_scrolled(pane, top, h) ui.grid_scrolled(pane_ix(pane), top, h));

    cb!(ui, on_nav_back() ui.nav_history(true));
    cb!(ui, on_nav_forward() ui.nav_history(false));
    cb!(ui, on_nav_up() ui.nav_up());
    cb!(ui, on_toggle_dual() ui.toggle_dual());
    cb!(ui, on_toggle_sidebar() ui.toggle_sidebar());
    cb!(ui, on_sidebar_resized(px) ui.sidebar_resized(px));
    cb!(ui, on_toggle_view() ui.toggle_view());
    cb!(ui, on_set_view(mode) ui.set_view(mode));
    cb!(ui, on_toggle_hidden() ui.toggle_hidden());

    cb!(ui, on_filter_edited(text) ui.apply_filter(text.as_str()));
    cb!(ui, on_filter_accepted() ui.with_win(|w| w.invoke_focus_main()));
    cb!(ui, on_filter_cancelled() {
        ui.apply_filter("");
        ui.with_win(|w| w.invoke_focus_main());
    });
    cb!(ui, on_filter_focus(focused) {
        let mut l = ui.local.borrow_mut();
        if focused {
            if matches!(l.mode, ui::Mode::Normal) {
                l.mode = ui::Mode::Filter;
            }
        } else if matches!(l.mode, ui::Mode::Filter) {
            l.mode = ui::Mode::Normal;
        }
    });

    cb!(ui, on_open_server(uri) ui.open_server(uri.to_string()));
    cb!(ui, on_remove_server(uri) ui.remove_server(uri.as_str()));
    cb!(ui, on_new_server() ui.connect_dialog());
    cb!(ui, on_place_clicked(path) {
        ui.open_place(PathBuf::from(path.as_str()));
        ui.with_win(|w| w.invoke_focus_main());
    });
    cb!(ui, on_band_select(b) ui.band_select(b));
    cb!(ui, on_props_hash() ui.props_hash());
    let weak = win.as_weak();
    g.on_copy_checksum(move || {
        if let Some(w) = weak.upgrade() {
            let sum = w.global::<UiState>().get_checksum();
            if !sum.is_empty() {
                w.invoke_copy_text(sum);
            }
        }
    });
    cb!(ui, on_props_apply() ui.props_apply());
    cb!(ui, on_find_files() ui.find_files_dialog());
    cb!(ui, on_br_changed() ui.batch_rename_preview());
    cb!(ui, on_row_middle(pane, row) ui.open_in_background_tab(pane_ix(pane), row as usize));
    cb!(ui, on_path_edited(t) ui.path_edited(t.to_string()));
    cb!(ui, on_path_key(k) ui.path_key(k.as_str()));
    cb!(ui, on_completion_picked(i) ui.completion_picked(i));
    cb!(ui, on_drag_started(pane) ui.drag_started(pane_ix(pane)));
    cb!(ui, on_drag_ended() ui.drag_ended());
    cb!(ui, on_drop_on_pane(pane, action) ui.drop_on(ui::DropTarget::Pane(pane_ix(pane)), action));
    cb!(ui, on_drop_on_folder(pane, row, action) {
        ui.drop_on(ui::DropTarget::Folder(pane_ix(pane), row as usize), action)
    });
    cb!(ui, on_drop_on_tab(pane, idx, action) {
        ui.drop_on(ui::DropTarget::Tab(pane_ix(pane), idx as usize), action)
    });
    cb!(ui, on_drop_on_place(path, _action) {
        // the DropArea reports the action, but a bookmark drop never asks (path == "")
        let a = _action;
        if path.is_empty() {
            ui.drop_on(ui::DropTarget::Bookmarks, a)
        } else {
            ui.drop_on(ui::DropTarget::Path(PathBuf::from(path.as_str())), a)
        }
    });
    cb!(ui, on_place_context(path, device, kind, x, y) ui.place_context(path.to_string(), device.to_string(), kind, x, y));
    cb!(ui, on_place_mount(device) ui.mount_device(device.to_string()));
    cb!(ui, on_place_eject(device, path) ui.eject_device(device.to_string(), PathBuf::from(path.as_str())));
    cb!(ui,on_job_pause() ui.toggle_pause());
    cb!(ui, on_shelf_add() ui.shelf_add());
    cb!(ui, on_shelf_copy() ui.shelf_copy());
    cb!(ui, on_shelf_remove(index) ui.shelf_remove(index));
    cb!(ui, on_shelf_clear() ui.shelf_clear());
    cb!(ui,on_queue_cancel(index) ui.cancel_queued(index as usize));
    cb!(ui, on_job_cancel() ui.cancel_job());
    cb!(ui, on_preview_close() ui.close_preview());
    cb!(ui, on_row_context(pane, row, x, y) ui.context_menu(pane_ix(pane), usize::try_from(row).ok(), x, y));
    cb!(ui, on_area_context(pane, x, y) ui.context_menu(pane_ix(pane), None, x, y));
    cb!(ui, on_open_settings() ui.settings_dialog());
    cb!(ui, on_area_clicked(pane, ctrl) ui.area_clicked(pane_ix(pane), ctrl));
    cb!(ui, on_palette_filter(t) ui.palette_filter(t.as_str()));
    cb!(ui, on_open_palette() ui.command_palette());
    cb!(ui, on_dialog_accept() ui.dialog_accept());
    cb!(ui, on_dialog_cancel() ui.dialog_cancel());
}

/// A pane index from the UI (0 = left, 1 = right); anything else is the left pane,
/// so a stray value can never index past the two panes.
fn pane_ix(p: i32) -> usize {
    usize::from(p == 1)
}

/// On a panic, also write what happened to ~/.cache/slintcommander/crash.log
/// (the terminal is usually not visible when started from a launcher).
fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(d) = directories::ProjectDirs::from("", "", "slintcommander") {
            let dir = d.cache_dir();
            let _ = std::fs::create_dir_all(dir);
            let bt = std::backtrace::Backtrace::force_capture();
            let thread = std::thread::current().name().unwrap_or("?").to_owned();
            let text = format!(
                "--- {} wavefiles {}\nthread '{thread}': {info}\n{bt}\n",
                fm_core::fmt::format_date(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs() as i64)
                ),
                env!("CARGO_PKG_VERSION"),
            );
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("crash.log"))
            {
                let _ = f.write_all(text.as_bytes());
            }
        }
        default(info);
    }));
}

fn native_scale(win: &slint::Window) -> f32 {
    use slint::winit_030::WinitWindowAccessor;
    win.with_winit_window(|w| w.scale_factor() as f32)
        .unwrap_or(win.scale_factor())
}

#[cfg(all(test, slint_inspect))]
mod accessibility_tests {
    use super::*;
    use i_slint_backend_testing::{AccessibleRole as Role, ElementHandle};
    use slint::{ModelRc, VecModel};
    use std::{cell::Cell, rc::Rc};
    fn model<T: Clone + 'static>(data: Vec<T>) -> ModelRc<T> {
        ModelRc::new(VecModel::from(data))
    }
    #[test]
    fn screen_reader_controls() {
        i_slint_backend_testing::init_no_event_loop();
        let win = MainWindow::new().unwrap();
        let state = win.global::<UiState>();
        state.set_panes(model(vec![
            PaneMeta {
                path: "/files".into(),
                ..Default::default()
            },
            PaneMeta::default(),
        ]));
        state.set_rows(model(vec![
            model(vec![FileRow {
                name: "photo.png".into(),
                size: "15 KB".into(),
                selected: true,
                ..Default::default()
            }]),
            model(vec![]),
        ]));
        state.set_grid(model(vec![model(vec![]), model(vec![])]));
        win.show().unwrap();
        let find = |label: &str, role| {
            ElementHandle::find_by_accessible_label(&win, label)
                .find(|h| h.accessible_role() == Some(role))
                .unwrap_or_else(|| panic!("No {role:?} named {label}"))
        };
        let called = Rc::new(Cell::new(false));
        let result = called.clone();
        state.on_open_settings(move || result.set(true));
        find("Settings  (Ctrl+,)", Role::Button).invoke_accessible_default_action();
        assert!(called.get());
        assert_eq!(
            find("Left pane /files", Role::List).accessible_item_count(),
            Some(1)
        );
        find("Left, photo.png, 15 KB, selected, 1 of 1", Role::Main);
        let file = find("photo.png", Role::ListItem);
        assert_eq!(file.accessible_item_selected(), Some(true));
        let opened = Rc::new(Cell::new(None));
        let result = opened.clone();
        state.on_access_open(move |pane, row| result.set(Some((pane, row))));
        file.invoke_accessible_default_action();
        assert_eq!(opened.get(), Some((0, 0)));
        state.set_dialog_items(model(vec!["Open".into(), "-".into(), "Properties".into()]));
        state.set_dialog_kind(4);
        let item = find("Properties", Role::ListItem);
        assert_eq!(item.accessible_item_selected(), Some(false));
        item.invoke_accessible_default_action();
        assert_eq!(state.get_dialog_index(), 2);
        assert_eq!(item.accessible_item_selected(), Some(true));
        state.set_dialog_title("Rename".into());
        state.set_dialog_message("New name".into());
        state.set_dialog_kind(1);
        find("Rename New name", Role::TextInput);
        state.set_dialog_kind(0);
        let missing = || {
            fm_core::loader::failure_text(
                std::path::Path::new("/files/Čačak"),
                &std::io::Error::from(std::io::ErrorKind::NotFound),
            )
        };
        let english = missing();
        set_language(true);
        assert_eq!(missing(), "„Čačak“ više ne postoji");
        find("Podešavanja  (Ctrl+,)", Role::Button);
        find("Levi panel /files", Role::List);
        find("photo.png", Role::ListItem);
        assert_eq!(
            fm_core::grouping::label(fm_core::grouping::GroupBy::Date, 1),
            "Danas"
        );
        state.set_dialog_kind(5);
        find("Jezik", Role::Combobox);
        find("Sačuvaj", Role::Button);
        state.set_dialog_kind(0);
        let mut ws = Workspace::new("/left".into(), "/right".into(), true);
        let mut entry = fm_core::FileEntry::from_path(std::path::Path::new("Cargo.toml")).unwrap();
        entry.set_name(std::ffi::OsStr::new("Čačak.txt"));
        ws.panes[0].tab_mut().entries.push(entry);
        let ui = Ui::new(&win, ws);
        assert!(ui.on_key("M", true, true, false));
        assert_eq!(state.get_dialog_kind(), 9);
        find("Samo levo   ·   Čačak.txt", Role::ListItem);
        ui.dialog_cancel();
        assert_eq!(state.get_dialog_kind(), 0);
        assert!(ui.on_key("S", true, true, false));
        assert_eq!(state.get_dialog_kind(), 3);
        find("Oba smera", Role::ListItem);
        find("Desno → Levo", Role::ListItem);
        ui.dialog_cancel();
        assert_eq!(state.get_dialog_kind(), 0);
        set_language(false);
        assert_eq!(missing(), english);
        find("Settings  (Ctrl+,)", Role::Button);
    }
}

fn set_language(serbian: bool) {
    if let Err(e) = slint::select_bundled_translation(if serbian { "sr_Latn" } else { "en" }) {
        eprintln!("Translation: {e}");
    }
    fm_core::i18n::set_serbian(serbian);
}
