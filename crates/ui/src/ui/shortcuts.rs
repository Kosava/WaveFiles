use super::*;
use fm_core::i18n::text;
use slint::platform::Key;
use std::io::{self, Write};

// Stable config identifier, default chord, localized names, action.
type Binding = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    fn(&Ui),
);
const BINDINGS: &[Binding] = &[
    (
        "palette",
        "Ctrl+Shift+P",
        "Command palette",
        "Paleta komandi",
        Ui::command_palette,
    ),
    (
        "settings",
        "Ctrl+,",
        "Settings",
        "Podešavanja",
        Ui::settings_dialog,
    ),
    (
        "find",
        "Ctrl+Shift+F",
        "Find files",
        "Pronađi fajlove",
        Ui::find_files_dialog,
    ),
    ("filter", "Ctrl+F", "Filter", "Filter", Ui::focus_filter),
    ("split", "F6", "Split view", "Dva panela", Ui::toggle_dual),
    (
        "hidden",
        "Ctrl+H",
        "Hidden files",
        "Skriveni fajlovi",
        Ui::toggle_hidden,
    ),
    (
        "sidebar",
        "Ctrl+B",
        "Sidebar",
        "Bočna traka",
        Ui::toggle_sidebar,
    ),
    (
        "compare",
        "Ctrl+Shift+M",
        "Compare folders",
        "Uporedi foldere",
        Ui::compare_folders,
    ),
    (
        "sync",
        "Ctrl+Shift+S",
        "Sync folders",
        "Sinhronizuj foldere",
        Ui::sync_folders,
    ),
    (
        "terminal",
        "F4",
        "Terminal",
        "Terminal",
        Ui::open_terminal_here,
    ),
    (
        "connect",
        "Ctrl+K",
        "Connect to server",
        "Poveži se sa serverom",
        Ui::connect_dialog,
    ),
    (
        "view",
        "Ctrl+Shift+G",
        "Cycle views",
        "Promeni prikaz",
        Ui::toggle_view,
    ),
    ("rename", "F2", "Rename", "Preimenuj", Ui::rename_dialog),
    (
        "copy_other",
        "F5",
        "Copy to other pane",
        "Kopiraj u drugi panel",
        |u| u.copy_move_to_other(false),
    ),
    (
        "move_other",
        "Shift+F6",
        "Move to other pane",
        "Premesti u drugi panel",
        |u| u.copy_move_to_other(true),
    ),
    (
        "new_folder",
        "F7",
        "New folder",
        "Novi folder",
        Ui::new_folder_dialog,
    ),
    (
        "trash",
        "F8",
        "Move to trash",
        "Premesti u kantu",
        Ui::trash_selected,
    ),
    (
        "delete",
        "Shift+F8",
        "Delete permanently…",
        "Trajno obriši…",
        Ui::delete_permanently_dialog,
    ),
    ("new_tab", "Ctrl+T", "New tab", "Nova kartica", |u| {
        let p = u.ws.borrow().active;
        u.new_tab(p)
    }),
    (
        "reopen_tab",
        "Ctrl+Shift+T",
        "Reopen tab",
        "Vrati karticu",
        Ui::reopen_tab,
    ),
    ("close_tab", "Ctrl+W", "Close tab", "Zatvori karticu", |u| {
        let p = u.ws.borrow().active;
        let i = u.ws.borrow().panes[p].active;
        u.close_tab(p, i)
    }),
    ("copy", "Ctrl+C", "Copy", "Kopiraj", |u| {
        u.clipboard_set(false)
    }),
    ("cut", "Ctrl+X", "Cut", "Iseci", |u| u.clipboard_set(true)),
    ("paste", "Ctrl+V", "Paste", "Nalepi", Ui::clipboard_paste),
    ("undo", "Ctrl+Z", "Undo", "Poništi", Ui::undo),
    ("path", "Ctrl+L", "Edit path", "Izmeni putanju", |u| {
        let p = u.ws.borrow().active;
        u.start_path_edit(p)
    }),
    ("refresh", "Ctrl+R", "Refresh", "Osveži", |u| {
        let p = u.ws.borrow().active;
        u.load(p);
        u.refresh_pane(p)
    }),
    (
        "select_all",
        "Ctrl+A",
        "Select all",
        "Izaberi sve",
        Ui::select_all_items,
    ),
    (
        "quit",
        "Ctrl+Q",
        "Quit WaveFiles",
        "Zatvori WaveFiles",
        Ui::quit,
    ),
    (
        "menu",
        "Shift+F10",
        "Context menu",
        "Kontekstni meni",
        Ui::context_menu_at_cursor,
    ),
    (
        "split_alt",
        "F3",
        "Split view (2)",
        "Dva panela (2)",
        Ui::toggle_dual,
    ),
    (
        "split_alt2",
        "Ctrl+Shift+D",
        "Split view (3)",
        "Dva panela (3)",
        Ui::toggle_dual,
    ),
    (
        "terminal_alt",
        "F9",
        "Terminal (2)",
        "Terminal (2)",
        Ui::open_terminal_here,
    ),
    (
        "terminal_alt2",
        "Ctrl+Alt+T",
        "Terminal (3)",
        "Terminal (3)",
        Ui::open_terminal_here,
    ),
    (
        "new_folder_alt",
        "Ctrl+Shift+N",
        "New folder (2)",
        "Novi folder (2)",
        Ui::new_folder_dialog,
    ),
    (
        "viewer",
        "Ctrl+F3",
        "File viewer",
        "Preglednik fajlova",
        Ui::open_viewer,
    ),
    (
        "shelf_add",
        "Ctrl+Shift+C",
        "Add to shelf",
        "Dodaj na policu",
        Ui::shelf_add,
    ),
    (
        "shelf_copy",
        "Ctrl+Shift+V",
        "Copy shelf here",
        "Kopiraj sa police ovde",
        Ui::shelf_copy,
    ),
    (
        "index_home",
        "Ctrl+Shift+I",
        "Search Home index",
        "Pretraži indeks Home foldera",
        Ui::indexed_dialog,
    ),
];

const FUNCTION_KEYS: [Key; 12] = [
    Key::F1,
    Key::F2,
    Key::F3,
    Key::F4,
    Key::F5,
    Key::F6,
    Key::F7,
    Key::F8,
    Key::F9,
    Key::F10,
    Key::F11,
    Key::F12,
];

fn chord(key: &str, ctrl: bool, shift: bool, alt: bool) -> String {
    format!(
        "{}{}{}{key}",
        if ctrl { "Ctrl+" } else { "" },
        if shift { "Shift+" } else { "" },
        if alt { "Alt+" } else { "" }
    )
}

fn normalize(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return Some(String::new());
    }
    let upper = raw.to_ascii_uppercase();
    let mut parts = upper.split('+').map(str::trim);
    let key = parts.next_back()?;
    let (mut ctrl, mut shift, mut alt) = (false, false, false);
    for part in parts {
        match part {
            "CTRL" if !ctrl => ctrl = true,
            "ALT" if !alt => alt = true,
            "SHIFT" if !shift => shift = true,
            _ => return None,
        }
    }
    let function = (1..=12).any(|n| key == format!("F{n}"));
    let letter = key.len() == 1 && (key.as_bytes()[0].is_ascii_alphabetic() || key == ",");
    (function || (letter && (ctrl || alt))).then(|| chord(key, ctrl, shift, alt))
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Shortcuts(Vec<String>);
impl Default for Shortcuts {
    fn default() -> Self {
        Self(BINDINGS.iter().map(|b| b.1.to_owned()).collect())
    }
}
impl Shortcuts {
    fn validate(values: Vec<String>) -> Result<Self, String> {
        if values.len() != BINDINGS.len() {
            return Err("keys.conf".into());
        }
        let mut keys = Vec::new();
        for (i, v) in values.iter().enumerate() {
            let b = BINDINGS[i];
            let key = normalize(v).ok_or_else(|| {
                format!(
                    "{} — {}",
                    text(b.2, b.3),
                    text("Invalid shortcut", "Neispravna prečica")
                )
            })?;
            if !key.is_empty() {
                if let Some(j) = keys.iter().position(|k| k == &key) {
                    let a = BINDINGS[j];
                    return Err(format!("{key} — {} / {}", text(a.2, a.3), text(b.2, b.3)));
                }
            }
            keys.push(key);
        }
        Ok(Self(keys))
    }
    fn parse(source: &str) -> Result<Self, String> {
        let mut values = Self::default().0;
        for line in source
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let (id, k) = line.split_once('=').ok_or_else(|| line.to_string())?;
            if let Some(i) = BINDINGS.iter().position(|b| b.0 == id.trim()) {
                values[i] = k.trim().to_owned();
            }
        }
        Self::validate(values)
    }
    fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut out = std::fs::File::create_new(&tmp)?;
        let result = (|| {
            writeln!(out, "# WaveFiles — empty disables a shortcut")?;
            for (b, key) in BINDINGS.iter().zip(&self.0) {
                writeln!(out, "{} = {key}", b.0)?;
            }
            out.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result
    }
    fn model(&self) -> ModelRc<slint::SharedString> {
        ModelRc::new(VecModel::from(
            self.0
                .iter()
                .map(|s| slint::SharedString::from(s.as_str()))
                .collect::<Vec<_>>(),
        ))
    }
}

fn path() -> Option<PathBuf> {
    tools::Settings::path().map(|p| p.with_file_name("keys.conf"))
}

impl Ui {
    pub fn select_all_items(&self) {
        let p = self.ws.borrow().active;
        self.ws.borrow_mut().tab_mut().select_all();
        self.after_cursor_move(p);
    }

    pub fn load_shortcuts(&self) {
        let Some(file) = path() else { return };
        self.load_shortcuts_from(&file);
    }

    fn load_shortcuts_from(&self, file: &Path) {
        let map = match std::fs::read_to_string(file) {
            Ok(s) => Shortcuts::parse(&s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Shortcuts::default()),
            Err(e) => Err(e.to_string()),
        };
        match map {
            Ok(keys) => self.apply_shortcuts(keys),
            Err(e) => self.flash(&format!("keys.conf — {e}")),
        }
    }

    fn apply_shortcuts(&self, keys: Shortcuts) {
        self.with_win(|w| w.global::<UiState>().set_live_keys(keys.model()));
        self.local.borrow_mut().shortcuts = keys;
    }

    pub fn run_shortcut(&self, ch: char, ctrl: bool, shift: bool, alt: bool) -> bool {
        let key = if (ctrl || alt) && (ch.is_ascii_alphabetic() || ch == ',') {
            ch.to_ascii_uppercase().to_string()
        } else if let Some(n) = FUNCTION_KEYS.into_iter().position(|k| char::from(k) == ch) {
            format!("F{}", n + 1)
        } else {
            return false;
        };
        let key = chord(&key, ctrl, shift, alt);
        let found = self
            .local
            .borrow()
            .shortcuts
            .0
            .iter()
            .position(|k| k == &key);
        if let Some(i) = found {
            (BINDINGS[i].4)(self);
            true
        } else {
            false
        }
    }

    pub(super) fn key_label(&self, label: &str) -> String {
        let Some((name, key)) = label.rsplit_once("   ") else {
            return label.into();
        };
        let Some(i) = BINDINGS.iter().position(|b| b.1 == key) else {
            return label.into();
        };
        let local = self.local.borrow();
        let binding = &local.shortcuts.0[i];
        if binding.is_empty() {
            name.trim_end().into()
        } else {
            format!("{name}   {binding}")
        }
    }

    pub fn shortcut_draft(&self, reset: bool) {
        let map = if reset {
            Shortcuts::default()
        } else {
            self.local.borrow().shortcuts.clone()
        };
        self.with_win(|w| {
            let g = w.global::<UiState>();
            g.set_key_error("".into());
            g.set_key_names(ModelRc::new(VecModel::from(
                BINDINGS
                    .iter()
                    .map(|b| slint::SharedString::from(text(b.2, b.3)))
                    .collect::<Vec<_>>(),
            )));
            g.set_key_defaults(Shortcuts::default().model());
            g.set_key_draft(map.model());
        });
    }

    pub(super) fn commit_shortcuts(&self) -> bool {
        self.commit_shortcuts_to(path())
    }

    fn commit_shortcuts_to(&self, file: Option<PathBuf>) -> bool {
        let Some(values) = self.with_win_ret(|w| {
            w.global::<UiState>()
                .get_key_draft()
                .iter()
                .map(|s| s.to_string())
                .collect()
        }) else {
            return false;
        };
        let result = Shortcuts::validate(values).and_then(|keys| {
            if self.local.borrow().shortcuts != keys {
                let file = file.ok_or("keys.conf")?;
                keys.save(&file).map_err(|e| e.to_string())?;
                self.apply_shortcuts(keys);
            }
            Ok(())
        });
        if let Err(e) = result {
            self.with_win(|w| {
                let g = w.global::<UiState>();
                g.set_settings_page(6);
                g.set_key_error(e.into());
            });
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (MainWindow, Rc<Ui>) {
        i_slint_backend_testing::init_no_event_loop();
        let win = MainWindow::new().unwrap();
        let ui = Ui::new(&win, Workspace::new("/left".into(), "/right".into(), false));
        ui.local.borrow_mut().settings = Some(tools::Settings::default());
        (win, ui)
    }

    #[test]
    fn defaults_and_modifier_order() {
        assert_eq!(Shortcuts::parse("").unwrap(), Shortcuts::default());
        assert_eq!(
            normalize(" shift + CTRL + e ").as_deref(),
            Some("Ctrl+Shift+E")
        );
        assert_eq!(normalize("alt+f12").as_deref(), Some("Alt+F12"));
        assert_eq!(normalize(" ").as_deref(), Some(""));
        for bad in [
            "a",
            "Shift+A",
            "CTRL+CTRL+A",
            "Ctrl+",
            "F13",
            "Ctrl+1",
            "Ctrl+Enter",
            "Alt+Tab",
        ] {
            assert_eq!(normalize(bad), None, "{bad}");
        }
    }

    #[test]
    fn swaps_allowed_duplicates_rejected() {
        assert!(Shortcuts::parse("palette = shift + ctrl + s").is_err());
        assert!(Shortcuts::parse("palette = Ctrl+Shift+S\nsync = Ctrl+Shift+P").is_ok());
        assert!(Shortcuts::parse("sidebar = F9").is_err());
    }

    #[test]
    fn persist_user_bindings_and_restore_defaults() {
        let dir = std::env::temp_dir().join(format!("wavefiles-keys-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("keys.conf");
        let custom = Shortcuts::parse("sidebar = alt+b\nsync =\n# comment\nnew_tab = F11").unwrap();
        custom.save(&file).unwrap();
        assert_eq!(
            Shortcuts::parse(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            custom
        );
        Shortcuts::default().save(&file).unwrap();
        assert_eq!(
            Shortcuts::parse(&std::fs::read_to_string(&file).unwrap()).unwrap(),
            Shortcuts::default()
        );
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn remap_releases_old_binding_and_updates_palette() {
        let (win, ui) = setup();
        ui.apply_shortcuts(Shortcuts::parse("sidebar=Alt+B\npalette=F12\nfilter=").unwrap());
        let before = ui.ws.borrow().sidebar;
        assert!(!ui.on_key("b", true, false, false));
        assert!(!ui.on_key("f", true, false, false));
        assert!(ui.on_key("b", false, false, true));
        assert_ne!(before, ui.ws.borrow().sidebar);
        assert!(ui.on_key(&char::from(Key::F12).to_string(), false, false, false));
        assert!(!ui.on_key("b", false, false, true));
        ui.palette_filter("alt+b");
        assert_eq!(win.global::<UiState>().get_dialog_items().row_count(), 1);
        ui.palette_filter("ctrl+b");
        assert_eq!(win.global::<UiState>().get_dialog_items().row_count(), 0);
    }

    #[test]
    fn conflict_stays_open_cancel_discards() {
        let (win, ui) = setup();
        ui.shortcut_draft(false);
        ui.local.borrow_mut().mode = Mode::Dialog(DialogAction::Settings(vec![], vec![], vec![]));
        let g = win.global::<UiState>();
        g.set_dialog_kind(5);
        g.get_key_draft().set_row_data(0, "Ctrl+B".into());
        ui.dialog_accept();
        assert_eq!(g.get_dialog_kind(), 5);
        assert_eq!(g.get_settings_page(), 6);
        assert!(g.get_key_error().contains("Ctrl+B"));
        ui.dialog_cancel();
        ui.shortcut_draft(false);
        assert_eq!(
            g.get_key_draft().row_data(0).unwrap().as_str(),
            "Ctrl+Shift+P"
        );
    }

    #[cfg(slint_inspect)]
    #[test]
    fn shortcut_page_edit_and_reset() {
        use i_slint_backend_testing::{AccessibleRole, ElementHandle};
        let (win, ui) = setup();
        win.show().unwrap();
        ui.shortcut_draft(false);
        let g = win.global::<UiState>();
        g.set_settings_page(6);
        g.set_dialog_kind(5);
        let field = || {
            ElementHandle::find_by_accessible_label(&win, text("Command palette", "Paleta komandi"))
                .find(|h| h.accessible_role() == Some(AccessibleRole::TextInput))
                .unwrap()
        };
        field().set_accessible_value("Alt+P");
        assert_eq!(g.get_key_draft().row_data(0).unwrap().as_str(), "Alt+P");
        ui.shortcut_draft(true);
        assert_eq!(field().accessible_value().unwrap().as_str(), "Ctrl+Shift+P");
    }

    #[test]
    fn save_and_load_in_another_window() {
        let (win, ui) = setup();
        let dir = std::env::temp_dir().join(format!("wavefiles-reload-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("keys.conf");
        ui.shortcut_draft(false);
        win.global::<UiState>()
            .get_key_draft()
            .set_row_data(0, "Alt+P".into());
        assert!(!ui.commit_shortcuts_to(None));
        assert_eq!(ui.local.borrow().shortcuts, Shortcuts::default());
        assert!(ui.commit_shortcuts_to(Some(file.clone())));
        assert!(ui.on_key("p", false, false, true));
        let other = MainWindow::new().unwrap();
        let fresh = Ui::new(
            &other,
            Workspace::new("/left".into(), "/right".into(), false),
        );
        fresh.load_shortcuts_from(&file);
        assert!(!fresh.on_key("p", true, true, false));
        assert!(fresh.on_key("p", false, false, true));
        assert_eq!(other.global::<UiState>().get_dialog_kind(), 11);
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
