use crate::{ops::UndoRecord, pane::Pane, tab::Tab};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Clipboard {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

#[derive(Default)]
pub struct UndoStack {
    items: Vec<UndoRecord>,
}

impl UndoStack {
    pub fn push(&mut self, r: UndoRecord) {
        self.items.push(r);
        if self.items.len() > 100 {
            self.items.remove(0);
        }
    }
    pub fn pop(&mut self) -> Option<UndoRecord> {
        self.items.pop()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// Complete UI-independent application state.
pub struct Workspace {
    pub panes: [Pane; 2],
    pub active: usize,
    /// false = only the active pane is shown (F3 / Ctrl+Shift+D toggles)
    pub dual: bool,
    pub sidebar: bool,
    pub clipboard: Option<Clipboard>,
    pub undo: UndoStack,
}

impl Workspace {
    pub fn new(left: PathBuf, right: PathBuf, dual: bool) -> Self {
        Workspace {
            panes: [Pane::new(left), Pane::new(right)],
            active: 0,
            dual,
            sidebar: true,
            clipboard: None,
            undo: UndoStack::default(),
        }
    }

    pub fn opposite(&self) -> usize {
        1 - self.active
    }

    pub fn pane(&self) -> &Pane {
        &self.panes[self.active]
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.active]
    }

    pub fn tab(&self) -> &Tab {
        self.pane().tab()
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        self.pane_mut().tab_mut()
    }

    /// Directory shown in the other pane — the F5/F6 destination.
    pub fn opposite_dir(&self) -> PathBuf {
        self.panes[self.opposite()].tab().path.clone()
    }

    /// (pane index, tab index) of a tab id, for routing loader events.
    pub fn locate(&self, tab_id: u64) -> Option<(usize, usize)> {
        for (p, pane) in self.panes.iter().enumerate() {
            if let Some(t) = pane.tabs.iter().position(|t| t.id() == tab_id) {
                return Some((p, t));
            }
        }
        None
    }

    pub fn find_tab_mut(&mut self, tab_id: u64) -> Option<&mut Tab> {
        let (p, t) = self.locate(tab_id)?;
        Some(&mut self.panes[p].tabs[t])
    }

    /// Directories currently on screen (active tab of each shown pane).
    pub fn visible_dirs(&self) -> Vec<PathBuf> {
        let mut v = vec![self.panes[0].tab().path.clone()];
        let other = self.panes[1].tab().path.clone();
        if !v.contains(&other) {
            v.push(other);
        }
        v
    }
}
