use crate::tab::Tab;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    /// table: name, size, date, type, permissions
    Details,
    /// compact one-column list: icon + name
    List,
    /// grid of big icons
    Icons,
    /// grid with image thumbnails
    Grid,
}

impl ViewMode {
    pub fn is_grid(self) -> bool {
        matches!(self, ViewMode::Icons | ViewMode::Grid)
    }

    /// stored in the settings file
    pub fn from_name(s: &str) -> ViewMode {
        match s {
            "list" => ViewMode::List,
            "icons" => ViewMode::Icons,
            "thumbs" => ViewMode::Grid,
            _ => ViewMode::Details,
        }
    }
}

/// One side of the dual-pane view: its own tab strip.
pub struct Pane {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub view_mode: ViewMode,
    closed: Vec<PathBuf>,
}

impl Pane {
    pub fn new(path: PathBuf) -> Self {
        Pane {
            tabs: vec![Tab::new(path)],
            active: 0,
            view_mode: ViewMode::Details,
            closed: vec![],
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    /// New tab right after the active one; becomes active.
    pub fn new_tab(&mut self, path: PathBuf) {
        let at = self.active + 1;
        self.tabs.insert(at, Tab::new(path));
        self.active = at;
    }

    /// The last tab can't be closed. Returns `true` if a tab was removed.
    pub fn close_tab(&mut self, idx: usize) -> bool {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return false;
        }
        let t = self.tabs.remove(idx);
        self.closed.push(t.path.clone());
        if self.closed.len() > 20 {
            self.closed.remove(0);
        }
        if self.active > idx || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        true
    }

    /// Ctrl+Shift+T
    pub fn reopen_closed(&mut self) -> bool {
        match self.closed.pop() {
            Some(p) => {
                self.new_tab(p);
                true
            }
            None => false,
        }
    }

    pub fn set_active(&mut self, idx: usize) -> bool {
        if idx < self.tabs.len() && idx != self.active {
            self.active = idx;
            true
        } else {
            false
        }
    }

    pub fn next_tab(&mut self) {
        self.active = (self.active + 1) % self.tabs.len();
    }

    pub fn prev_tab(&mut self) {
        self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
    }

    pub fn find_tab_mut(&mut self, id: u64) -> Option<(usize, &mut Tab)> {
        self.tabs.iter_mut().enumerate().find(|(_, t)| t.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_lifecycle() {
        let mut p = Pane::new("/a".into());
        assert!(!p.close_tab(0)); // last tab stays
        p.new_tab("/b".into());
        p.new_tab("/c".into());
        assert_eq!(p.tabs.len(), 3);
        assert_eq!(p.active, 2);
        assert!(p.close_tab(2));
        assert_eq!(p.active, 1);
        assert!(p.reopen_closed());
        assert_eq!(p.tab().path, PathBuf::from("/c"));
        p.prev_tab();
        assert_eq!(p.tab().path, PathBuf::from("/b"));
    }
}
