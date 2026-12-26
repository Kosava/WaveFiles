//! Keyboard map. Returns `true` when the key was consumed.
//!
//!  Commander:  Tab switch pane · F2 rename · F6 / F3 / Ctrl+Shift+D split on/off · F5 copy → other pane
//!              Shift+F6 move → other pane · F7 new folder · F8 / Del trash · Shift+Del delete forever
//!  Explorer:   Ctrl+C/X/V · Ctrl+Z undo · Ctrl+A · Ctrl+L path · Ctrl+F filter · Ctrl+B sidebar
//!              Ctrl+H hidden files · Ctrl+Shift+G details ↔ grid · Space quick preview · Shift+Enter open with · Ctrl+Enter folder in new tab · Backspace / Alt+↑ up · Alt+←/→ history
//!  Tools:      right click / Menu / Shift+F10 context menu · F4 / F9 terminal here · Ctrl+, settings (terminal, archiver)
//!  Tabs:       Ctrl+T new · Ctrl+W close · Ctrl+Shift+T reopen · Ctrl+Tab / Ctrl+PgUp/PgDn cycle · Ctrl+1…9

use crate::ui::{Mode, Ui};
use slint::platform::Key;

const PAGE: isize = 15;

impl Ui {
    pub fn on_key(&self, text: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
        if std::env::var_os("FM_DEBUG_KEYS").is_some() {
            eprintln!("key text={:?} ctrl={ctrl} shift={shift} alt={alt}", text);
        }
        if !matches!(self.local.borrow().mode, Mode::Normal) {
            return false; // a text box / dialog owns the keyboard
        }
        let Some(ch) = text.chars().next() else {
            return false;
        };
        let is = |k: Key| ch == char::from(k);
        let active = self.ws.borrow().active;

        // Tab itself is normally intercepted by the compositor.
        if is(Key::Escape) && crate::x_drag::cancel(self) {
            return true;
        }
        if is(Key::Alt) && !ctrl && (crate::x_drag::alt(self) || crate::native_drag::on_alt(self)) {
            return true;
        }
        if is(Key::Menu) {
            self.context_menu_at_cursor();
            return true;
        }
        if self.run_shortcut(ch, ctrl, shift, alt) {
            return true;
        }

        // Pressing a modifier on its own produces a key event too (Ctrl = U+0011, …): ignore.
        if [
            Key::Shift,
            Key::ShiftR,
            Key::Control,
            Key::ControlR,
            Key::Alt,
            Key::AltGr,
            Key::Meta,
            Key::MetaR,
            Key::CapsLock,
        ]
        .into_iter()
        .any(is)
        {
            return false;
        }
        if is(Key::Delete) {
            if shift {
                self.delete_permanently_dialog();
            } else {
                self.trash_selected();
            }
            return true;
        }

        // ── panes & tabs ──
        if is(Key::Tab) || is(Key::Backtab) {
            if ctrl {
                self.cycle_tab(!shift && !is(Key::Backtab));
            } else {
                let other = 1 - active;
                self.set_active(other);
            }
            return true;
        }
        if ctrl && is(Key::PageDown) {
            self.cycle_tab(true);
            return true;
        }
        if ctrl && is(Key::PageUp) {
            self.cycle_tab(false);
            return true;
        }
        if ctrl && ch.is_ascii_digit() && ch != '0' {
            let idx = ch as usize - '1' as usize;
            let exists = idx < self.ws.borrow().panes[active].tabs.len();
            if exists {
                self.activate_tab(active, idx);
            }
            return true;
        }
        if ctrl {
            return false;
        }

        // ── navigation ──
        if alt {
            if is(Key::LeftArrow) {
                self.nav_history(true);
                return true;
            }
            if is(Key::RightArrow) {
                self.nav_history(false);
                return true;
            }
            if is(Key::UpArrow) {
                self.nav_up();
                return true;
            }
            return false;
        }
        if is(Key::Backspace) {
            self.nav_up();
            return true;
        }
        // right after entering a folder the cursor is hidden: Enter / arrows first show it
        let hidden_cursor = !self.ws.borrow().tab().cursor_shown;
        let nav_key = [
            Key::Return,
            Key::UpArrow,
            Key::DownArrow,
            Key::LeftArrow,
            Key::RightArrow,
            Key::PageUp,
            Key::PageDown,
        ]
        .into_iter()
        .any(&is);
        if hidden_cursor && nav_key && !alt {
            let has_rows = !self.ws.borrow().tab().view.is_empty();
            if has_rows {
                self.ws.borrow_mut().tab_mut().cursor_shown = true;
                self.after_cursor_move(active);
            }
            return true;
        }
        if is(Key::Return) {
            if shift {
                self.open_with_dialog();
            } else if ctrl {
                self.open_current_in_new_tab();
            } else {
                self.open_current();
            }
            return true;
        }
        // type-to-filter (like pcmanfm-qt): a plain letter / digit starts filtering this folder
        if !ctrl
            && !alt
            && ch != ' '
            && !ch.is_control()
            && !('\u{E000}'..='\u{F8FF}').contains(&ch)
        {
            self.type_to_filter(ch);
            return true;
        }
        if ch == ' ' {
            self.toggle_preview();
            return true;
        }
        if is(Key::Escape) {
            if self.local.borrow().preview_open {
                self.close_preview();
            } else if !self.ws.borrow().tab().filter.is_empty() {
                self.apply_filter("");
            } else if self.ws.borrow().tab().search.is_some() {
                self.stop_search();
            } else {
                self.ws.borrow_mut().tab_mut().deselect_all();
                self.after_cursor_move(active);
            }
            return true;
        }
        if is(Key::Insert) {
            self.ws.borrow_mut().tab_mut().toggle_current_and_advance();
            self.after_cursor_move(active);
            return true;
        }

        // cursor movement: in grid mode ↑/↓ jump a whole row of cells, ←/→ step one cell
        let grid_cols = self.grid_cols_of_active();
        let vstep = grid_cols.unwrap_or(1) as isize;
        // list view: ← on a group header collapses it, → expands it
        if grid_cols.is_none() && !shift && (is(Key::LeftArrow) || is(Key::RightArrow)) {
            let (cur, collapsed) = {
                let ws = self.ws.borrow();
                let t = ws.tab();
                (t.cursor, t.header_at(t.cursor).map(|h| h.collapsed))
            };
            if let Some(c) = collapsed {
                if c == is(Key::RightArrow) {
                    self.toggle_group(active, cur);
                }
                return true;
            }
        }
        // grid with groups: ↑/↓ go to the line above/below (header lines included)
        let line_target = |d: isize| grid_cols.and_then(|_| self.grid_line_target(active, d));
        let moved = {
            let up = is(Key::UpArrow).then(|| line_target(-1)).flatten();
            let down = is(Key::DownArrow).then(|| line_target(1)).flatten();
            let pgup = is(Key::PageUp).then(|| line_target(-PAGE)).flatten();
            let pgdn = is(Key::PageDown).then(|| line_target(PAGE)).flatten();
            let mut ws = self.ws.borrow_mut();
            let t = ws.tab_mut();
            if let Some(r) = up.or(down).or(pgup).or(pgdn) {
                t.set_cursor(r, shift);
            } else if is(Key::UpArrow) {
                t.move_cursor(-vstep, shift);
            } else if is(Key::DownArrow) {
                t.move_cursor(vstep, shift);
            } else if grid_cols.is_some() && is(Key::LeftArrow) {
                t.move_cursor(-1, shift);
            } else if grid_cols.is_some() && is(Key::RightArrow) {
                t.move_cursor(1, shift);
            } else if is(Key::PageUp) {
                t.move_cursor(-PAGE * vstep, shift);
            } else if is(Key::PageDown) {
                t.move_cursor(PAGE * vstep, shift);
            } else if is(Key::Home) {
                t.set_cursor(0, shift);
            } else if is(Key::End) {
                t.cursor_to_end(shift);
            } else {
                return false;
            }
            true
        };
        if moved {
            self.after_cursor_move(active);
        }
        moved
    }
}
