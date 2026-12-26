//! A reviewed merge, never a mirror with deletions.
use super::*;
use crate::i18n::text;
use std::collections::{BTreeMap, HashSet};
use std::os::unix::ffi::OsStrExt;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Both,
    ToRight,
    ToLeft,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    name: PathBuf,
    from: usize,
    source: Stamp,
    old: Option<Stamp>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    roots: [PathBuf; 2],
    direction: Direction,
    hidden: bool,
    changes: Vec<Change>,
    conflicts: Vec<PathBuf>,
}
pub(super) fn stale() -> String {
    text(
        "Folders changed. Review a new preview.",
        "Folderi su promenjeni. Ponovi pregled.",
    )
    .into()
}
// Equal timestamps do not prove that the contents match.
fn same_bytes(roots: &[PathBuf; 2], name: &Path, stop: &AtomicBool) -> OpResult<bool> {
    use rustix::fs::{open, Mode, OFlags};
    use std::io::{BufRead, BufReader};
    let reader = |root: &Path| {
        let path = root.join(name);
        open(
            &path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(|fd| BufReader::with_capacity(65536, File::from(fd)))
        .map_err(|e| err(&path, e.into()))
    };
    let mut a = reader(&roots[0])?;
    let mut b = reader(&roots[1])?;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(text("Cancelled", "Otkazano").into());
        }
        let x = a.fill_buf().map_err(|e| err(name, e))?;
        let y = b.fill_buf().map_err(|e| err(name, e))?;
        let n = x.len().min(y.len());
        if n == 0 {
            return Ok(x.is_empty() && y.is_empty());
        }
        if x[..n] != y[..n] {
            return Ok(false);
        }
        a.consume(n);
        b.consume(n);
    }
}

pub fn preview(
    paths: [PathBuf; 2],
    direction: Direction,
    hidden: bool,
    stop: &AtomicBool,
) -> OpResult<Plan> {
    let canonical = |p: &Path| p.canonicalize().map_err(|e| err(p, e));
    let roots = [canonical(&paths[0])?, canonical(&paths[1])?];
    if roots[0].starts_with(&roots[1]) || roots[1].starts_with(&roots[0]) {
        return Err(text(
            "Choose separate, non-nested folders.",
            "Izaberi odvojene foldere koji nisu jedan unutar drugog.",
        )
        .into());
    }
    let mut pairs: BTreeMap<PathBuf, [Option<Stamp>; 2]> = BTreeMap::new();
    let trash: Vec<_> = crate::trashbin::all_files_dirs()
        .into_iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    for (side, root) in roots.iter().enumerate() {
        if !root.is_dir()
            || crate::trashbin::is_inside(root)
            || root.starts_with(crate::archive::cache_root())
        {
            return Err(text("Choose ordinary folders.", "Izaberi obične foldere.").into());
        }
        for entry in WalkDir::new(root)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || ((hidden || !e.file_name().as_bytes().starts_with(b"."))
                        && !trash.iter().any(|p| e.path() == p))
            })
        {
            if stop.load(Ordering::Relaxed) {
                return Err(text("Cancelled", "Otkazano").into());
            }
            let e = entry.map_err(|e| e.to_string())?;
            if e.depth() == 0 {
                continue;
            }
            let name = e.path().strip_prefix(root).map_err(|_| stale())?;
            pairs.entry(name.into()).or_default()[side] = Some(Stamp::read(e.path())?);
        }
    }
    let mut changes = Vec::new();
    let mut conflicts = Vec::new();
    let mut blocked = HashSet::new();
    for (name, pair) in pairs {
        if name.parent().is_some_and(|p| blocked.contains(p)) {
            blocked.insert(name);
            continue;
        }
        let from = match &pair {
            [Some(a), Some(b)] if a.is_dir() && b.is_dir() => continue,
            [Some(a), Some(b)] if a.kind() == 0o100000 && b.kind() == 0o100000 => {
                if a.modified == b.modified {
                    if a.size == b.size && same_bytes(&roots, &name, stop)? {
                        continue;
                    }
                    conflicts.push(name);
                    continue;
                }
                usize::from(b.modified > a.modified)
            }
            [Some(a), None] if a.is_dir() || a.kind() == 0o100000 => 0,
            [None, Some(b)] if b.is_dir() || b.kind() == 0o100000 => 1,
            _ => {
                blocked.insert(name.clone());
                conflicts.push(name);
                continue;
            }
        };
        if matches!(
            (direction, from),
            (Direction::ToLeft, 0) | (Direction::ToRight, 1)
        ) {
            continue;
        }
        changes.push(Change {
            name,
            from,
            source: pair[from].clone().unwrap(),
            old: pair[1 - from].clone(),
        });
    }
    Ok(Plan {
        roots,
        direction,
        hidden,
        changes,
        conflicts,
    })
}
impl Plan {
    pub fn roots(&self) -> &[PathBuf; 2] {
        &self.roots
    }
    pub fn count(&self) -> usize {
        self.changes.len()
    }
    pub fn skipped(&self) -> usize {
        self.conflicts.len()
    }
    pub fn replaces(&self) -> bool {
        self.changes.iter().any(|c| c.old.is_some())
    }
    pub fn rows(&self) -> impl Iterator<Item = String> + '_ {
        let show = |p: &Path| {
            crate::entry::display_name(p.as_os_str())
                .0
                .replace(char::is_control, "�")
        };
        self.changes
            .iter()
            .map(move |c| {
                let arrow = if c.from == 0 {
                    text("Left → Right", "Levo → Desno")
                } else {
                    text("Right → Left", "Desno → Levo")
                };
                let action = if c.old.is_some() {
                    text("Replace", "Zameni")
                } else if c.source.is_dir() {
                    text("New folder", "Novi folder")
                } else {
                    text("Copy", "Kopiraj")
                };
                format!("{arrow}   ·   {action}   ·   {}", show(&c.name))
            })
            .chain(self.conflicts.iter().map(move |p| {
                format!(
                    "{}   ·   {}",
                    text("Skip conflict", "Preskoči konflikt"),
                    show(p)
                )
            }))
    }
    pub(crate) fn apply(&self, ctx: &mut Ctx, created: &mut Vec<PathBuf>) -> OpResult<()> {
        ctx.check()?;
        if preview(self.roots.clone(), self.direction, self.hidden, ctx.cancel)? != *self {
            return Err(stale());
        }
        ctx.p.items_total = self.count();
        ctx.p.bytes_total = self
            .changes
            .iter()
            .filter(|c| !c.source.is_dir())
            .map(|c| c.source.size)
            .sum();
        ctx.emit(true);
        let mut new_dirs = HashSet::new();
        for c in &self.changes {
            ctx.check()?;
            let src = self.roots[c.from].join(&c.name);
            let dst = self.roots[1 - c.from].join(&c.name);
            for p in [&src, &dst] {
                let parent = p.parent().ok_or_else(stale)?;
                if parent.canonicalize().map_err(|_| stale())? != parent {
                    return Err(stale());
                }
            }
            if Stamp::read(&src)? != c.source {
                return Err(stale());
            }
            let nested = dst.parent().is_some_and(|p| new_dirs.contains(p));
            if let Some(old) = &c.old {
                if Stamp::read(&dst)? != *old {
                    return Err(stale());
                }
                with_source(&src, || {
                    replace_copy_at(
                        &parent_fd(&src)?,
                        split(&src)?,
                        &parent_fd(&dst)?,
                        split(&dst)?,
                        &src,
                        &dst,
                        ctx,
                        created,
                        Some((&c.source, old)),
                    )
                })?;
            } else {
                if c.source.is_dir() {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new()
                        .mode(0o700)
                        .create(&dst)
                        .map_err(|e| err(&dst, e))?;
                    new_dirs.insert(dst.clone());
                    ctx.p.items_done += 1;
                } else {
                    copy_tree(&src, &dst, ctx)?;
                }
                if !nested {
                    created.push(dst.clone());
                }
            }
            if Stamp::read(&src)? != c.source {
                return Err(stale());
            }
            ctx.emit(false);
        }
        Ok(())
    }
}
