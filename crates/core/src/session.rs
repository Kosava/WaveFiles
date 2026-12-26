//! The tabs that were open when the window closed, reopened at the next start.
//!
//! `~/.config/slintcommander/session.conf`, plain text:
//! ```text
//! dual = true
//! active = 1
//! pane0.active = 0
//! pane0.tab = /home/alen
//! pane0.tab = /home/alen/Downloads
//! pane1.active = 0
//! pane1.tab = /mnt/data
//! ```

use crate::Workspace;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneSession {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub dual: bool,
    pub active: usize,
    pub panes: [PaneSession; 2],
}

impl Session {
    pub fn of(ws: &Workspace) -> Session {
        let pane = |i: usize| PaneSession {
            tabs: ws.panes[i].tabs.iter().map(|t| t.path.clone()).collect(),
            active: ws.panes[i].active,
        };
        Session {
            dual: ws.dual,
            active: ws.active,
            panes: [pane(0), pane(1)],
        }
    }

    pub fn to_text(&self) -> String {
        let mut s = format!(
            "# WaveFiles: tabs at the last exit\ndual = {}\nactive = {}\n",
            self.dual, self.active
        );
        for (i, p) in self.panes.iter().enumerate() {
            s.push_str(&format!("pane{i}.active = {}\n", p.active));
            for t in &p.tabs {
                // newlines in a path would break the format: such a tab is simply not kept
                if let Some(t) = t.to_str().filter(|t| !t.contains('\n')) {
                    s.push_str(&format!("pane{i}.tab = {t}\n"));
                }
            }
        }
        s
    }

    pub fn parse(text: &str) -> Session {
        let mut s = Session::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once(" = ") else {
                continue;
            };
            let pane = |p: &str| match p {
                "pane0" => Some(0),
                "pane1" => Some(1),
                _ => None,
            };
            match k.trim() {
                "dual" => s.dual = v.trim() == "true",
                "active" => s.active = v.trim().parse::<usize>().unwrap_or(0).min(1),
                k => {
                    let Some((p, field)) = k.split_once('.') else {
                        continue;
                    };
                    let Some(i) = pane(p) else { continue };
                    match field {
                        "active" => s.panes[i].active = v.trim().parse().unwrap_or(0),
                        "tab" => s.panes[i].tabs.push(PathBuf::from(v)),
                        _ => {}
                    }
                }
            }
        }
        s
    }

    /// Only folders that still exist; the active tab index is kept pointing at the same
    /// folder when earlier ones dropped out. `None` when a pane has nothing left.
    pub fn existing(mut self) -> Option<Session> {
        for p in self.panes.iter_mut() {
            let want = p.tabs.get(p.active).cloned();
            p.tabs.retain(|t| t.is_dir());
            if p.tabs.is_empty() {
                return None;
            }
            p.active = want
                .and_then(|w| p.tabs.iter().position(|t| *t == w))
                .unwrap_or(0);
        }
        Some(self)
    }

    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "slintcommander")
            .map(|d| d.config_dir().join("session.conf"))
    }

    pub fn load() -> Option<Session> {
        Session::load_from(&Session::path()?)
    }

    pub fn load_from(p: &Path) -> Option<Session> {
        Session::parse(&std::fs::read_to_string(p).ok()?).existing()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(p) = Session::path() else {
            return Ok(());
        };
        self.save_to(&p)
    }

    pub fn save_to(&self, p: &Path) -> std::io::Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("conf.tmp");
        std::fs::write(&tmp, self.to_text())?;
        // the names of your folders: owner only
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(tmp, p)
    }

    /// Put the saved tabs into a workspace (each tab keeps the pane's view settings).
    pub fn apply(&self, ws: &mut Workspace) {
        for (i, p) in self.panes.iter().enumerate() {
            let pane = &mut ws.panes[i];
            pane.tabs = vec![crate::Tab::new(p.tabs[0].clone())];
            pane.active = 0;
            for t in &p.tabs[1..] {
                pane.new_tab(t.clone());
            }
            pane.active = p.active.min(pane.tabs.len() - 1);
        }
        ws.dual = self.dual;
        ws.active = self.active.min(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_missing_folders() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b c");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let s = Session {
            dual: true,
            active: 1,
            panes: [
                PaneSession {
                    tabs: vec![d.path().join("gone"), a.clone(), b.clone()],
                    active: 2,
                },
                PaneSession {
                    tabs: vec![b.clone()],
                    active: 0,
                },
            ],
        };
        let f = d.path().join("session.conf");
        s.save_to(&f).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(Session::parse(&std::fs::read_to_string(&f).unwrap()), s);
        let back = Session::load_from(&f).unwrap();
        assert_eq!(back.panes[0].tabs, [a.clone(), b.clone()]); // "gone" dropped
        assert_eq!(back.panes[0].active, 1); // still the "b c" tab
                                             // a pane with nothing left: no session at all
        let only_gone = Session {
            panes: [
                PaneSession {
                    tabs: vec![d.path().join("x")],
                    active: 0,
                },
                PaneSession {
                    tabs: vec![a.clone()],
                    active: 0,
                },
            ],
            ..s.clone()
        };
        assert!(only_gone.existing().is_none());

        let mut ws = Workspace::new(PathBuf::from("/"), PathBuf::from("/"), false);
        back.apply(&mut ws);
        assert!(ws.dual);
        assert_eq!(ws.active, 1);
        assert_eq!(ws.panes[0].tabs.len(), 2);
        assert_eq!(ws.panes[0].active, 1);
        assert_eq!(ws.panes[0].tab().path, b);
    }
}
