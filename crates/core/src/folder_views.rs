//! Explicit choices only. Linux paths can contain tabs, newlines and arbitrary bytes.
use crate::{Pane, SortKey, SortSpec, ViewMode};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

type Choices = BTreeMap<PathBuf, (ViewMode, SortSpec)>;
#[derive(Default)]
pub struct FolderViews {
    saved: Choices,
    changed: Choices,
}
fn location() -> Option<PathBuf> {
    crate::session::Session::path().map(|p| p.with_file_name("folder-views.dat"))
}
fn read(path: &Path) -> io::Result<Choices> {
    let bytes = match std::fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Choices::new()),
        Err(e) => return Err(e),
    };
    Ok(bytes
        .split(|b| *b == 0)
        .filter_map(|r| {
            let [mode, key, dir, path @ ..] = r else {
                return None;
            };
            let mode = match mode {
                b'd' => ViewMode::Details,
                b'l' => ViewMode::List,
                b'i' => ViewMode::Icons,
                b't' => ViewMode::Grid,
                _ => return None,
            };
            let path = PathBuf::from(OsStr::from_bytes(path));
            if !path.is_absolute() || !(b'0'..=b'3').contains(key) || !matches!(dir, b'+' | b'-') {
                return None;
            }
            Some((
                path,
                (
                    mode,
                    SortSpec {
                        key: SortKey::from_index(i32::from(*key - b'0')),
                        ascending: *dir == b'+',
                    },
                ),
            ))
        })
        .collect())
}
fn ordinary(p: &Pane) -> bool {
    let t = p.tab();
    t.search.is_none()
        && t.path.is_absolute()
        && !crate::gallery::is_root(&t.path)
        && !crate::recent::is_root(&t.path)
        && !crate::trashbin::is_root(&t.path)
}
impl FolderViews {
    pub fn load() -> Self {
        Self {
            saved: location().and_then(|p| read(&p).ok()).unwrap_or_default(),
            ..Self::default()
        }
    }
    pub fn remember(&mut self, p: &Pane) {
        if ordinary(p) {
            self.changed
                .insert(p.tab().path.clone(), (p.view_mode, p.tab().sort));
        }
    }
    pub fn restore(&self, p: &mut Pane, default: ViewMode) {
        if !ordinary(p) {
            return;
        }
        let path = &p.tab().path;
        let (mode, sort) = self
            .changed
            .get(path)
            .or_else(|| self.saved.get(path))
            .copied()
            .unwrap_or((default, SortSpec::default()));
        p.view_mode = mode;
        if p.tab().sort != sort {
            let t = p.tab_mut();
            t.sort = sort;
            if !t.entries.is_empty() {
                t.rebuild_view(true);
            }
        }
    }
    pub fn save(&self) -> io::Result<()> {
        if let Some(path) = location() {
            self.save_to(&path)?;
        }
        Ok(())
    }
    fn save_to(&self, path: &Path) -> io::Result<()> {
        if self.changed.is_empty() {
            return Ok(());
        }
        let parent = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        let mut choices = read(path)?;
        choices.extend(self.changed.clone());
        let mut out = Vec::new();
        for (path, (mode, sort)) in choices {
            out.push(match mode {
                ViewMode::Details => b'd',
                ViewMode::Icons => b'i',
                ViewMode::Grid => b't',
                ViewMode::List => b'l',
            });
            out.push(b'0' + sort.key.index() as u8);
            out.push(if sort.ascending { b'+' } else { b'-' });
            out.extend_from_slice(path.as_os_str().as_bytes());
            out.push(0);
        }
        tmp.write_all(&out)?;
        tmp.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reopen_in_another_pane() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("views");
        let path = PathBuf::from(OsStr::from_bytes(b"/pics\n\t\xff"));
        let mut p = Pane::new(path.clone());
        let mut prefs = FolderViews::default();
        p.view_mode = ViewMode::Grid;
        p.tab_mut().sort = SortSpec {
            key: SortKey::Size,
            ascending: false,
        };
        prefs.remember(&p);
        p.tab_mut().navigate("/code".into());
        prefs.restore(&mut p, ViewMode::Details);
        assert_eq!(p.view_mode, ViewMode::Details);
        assert_eq!(p.tab().sort, SortSpec::default());
        prefs.save_to(&file).unwrap();
        let loaded = FolderViews {
            saved: read(&file).unwrap(),
            ..Default::default()
        };
        let mut other = Pane::new(path);
        loaded.restore(&mut other, ViewMode::List);
        assert_eq!(other.view_mode, ViewMode::Grid);
        assert_eq!(
            other.tab().sort,
            SortSpec {
                key: SortKey::Size,
                ascending: false
            }
        );
    }
    #[test]
    fn search_cannot_replace_folder_choice() {
        let mut p = Pane::new("/code".into());
        let mut prefs = FolderViews::default();
        prefs.remember(&p);
        p.tab_mut().start_search("rs");
        p.view_mode = ViewMode::Icons;
        prefs.remember(&p);
        p.tab_mut().stop_search();
        prefs.restore(&mut p, ViewMode::List);
        assert_eq!(p.view_mode, ViewMode::Details);
    }
}
