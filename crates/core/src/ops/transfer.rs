//! Cross-device moves have a copy phase and a separate, conservative cleanup phase.
use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    pub(super) size: u64,
    pub(super) modified: (i64, i64),
    changed: (i64, i64),
}
impl Stamp {
    pub(super) fn read(path: &Path) -> OpResult<Self> {
        let m = fs::symlink_metadata(path).map_err(|e| err(path, e))?;
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
    pub(super) fn kind(&self) -> u32 {
        self.mode & 0o170000
    }
    pub(super) fn is_dir(&self) -> bool {
        self.kind() == 0o040000
    }
}
type Tree = BTreeMap<PathBuf, Stamp>;
fn snapshot(path: &Path, ctx: &Ctx) -> OpResult<Tree> {
    let mut tree = Tree::new();
    for item in WalkDir::new(path).follow_root_links(false) {
        ctx.check()?;
        let item = item.map_err(|e| e.to_string())?;
        let key = item.path().strip_prefix(path).map_err(|e| e.to_string())?;
        let stamp = Stamp::read(item.path())?;
        if !matches!(stamp.kind(), 0o040000 | 0o100000 | 0o120000) {
            return Err(crate::local_format!(
                "Unsupported file type: {}",
                "Nepodržan tip fajla — {}",
                item.path().display()
            ));
        }
        tree.insert(key.into(), stamp);
    }
    Ok(tree)
}
fn at(root: &Path, key: &Path) -> PathBuf {
    if key.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(key)
    }
}

pub(super) fn across(src: &Path, dst: &Path, ctx: &mut Ctx, replace: bool) -> OpResult<()> {
    let before = snapshot(src, ctx)?;
    ctx.p.items_total += before.len().saturating_sub(1);
    ctx.p.bytes_total += before
        .values()
        .filter(|s| s.kind() == 0o100000)
        .map(|s| s.size)
        .sum::<u64>();
    if replace {
        replace_copy(src, dst, ctx, &mut Vec::new())?;
    } else {
        copy_tree(src, dst, ctx)?;
    }
    ctx.emit(true);
    // A failed verification leaves both copies available for inspection.
    let copied = snapshot(dst, ctx)?;
    // Check the source incrementally instead of allocating a third full tree.
    let mut count = 0;
    for item in WalkDir::new(src).follow_root_links(false) {
        ctx.check()?;
        let item = item.map_err(|e| e.to_string())?;
        let key = item.path().strip_prefix(src).map_err(|e| e.to_string())?;
        if before.get(key) != Some(&Stamp::read(item.path())?) {
            return Err(crate::local_format!(
                "Source changed during transfer: {}",
                "Izvor je izmenjen tokom prenosa — {}",
                item.path().display()
            ));
        }
        count += 1;
    }
    if before.len() != count || before.len() != copied.len() {
        return Err(crate::i18n::text(
            "Folder changed during transfer. Source kept; check the destination copy.",
            "Folder je izmenjen tokom prenosa. Izvor je sačuvan. Proveri kopiju na odredištu.",
        )
        .into());
    }
    for (key, stamp) in &before {
        ctx.check()?;
        if !copied.get(key).is_some_and(|other| {
            other.kind() == stamp.kind() && (stamp.is_dir() || other.size == stamp.size)
        }) {
            return Err(crate::local_format!(
                "Incomplete copy; source kept: {}",
                "Kopija nije potpuna. Izvor je sačuvan — {}",
                at(src, key).display()
            ));
        }
    }
    // Persist destination directory entries before removing anything on the source.
    for (key, stamp) in copied.iter().rev() {
        ctx.check()?;
        if stamp.is_dir() {
            sync_dir(&at(dst, key))?;
        }
    }
    if let Some(parent) = dst.parent() {
        sync_dir(parent)?;
    }
    // Reverse path order visits children first. Never remove a directory recursively:
    // new entries belong to another writer and must survive this move.
    for (key, stamp) in before.iter().rev() {
        ctx.check()?;
        let from = at(src, key);
        let to = at(dst, key);
        let now = Stamp::read(&from)?;
        let valid = if stamp.is_dir() {
            now.is_dir() && (now.dev, now.ino) == (stamp.dev, stamp.ino)
        } else {
            &now == stamp
        };
        if !valid || copied.get(key) != Some(&Stamp::read(&to)?) {
            return Err(crate::local_format!(
                "Transfer only partially completed. Changed item kept: {}",
                "Prenos je delimično završen. Izmenjena stavka je sačuvana — {}",
                from.display()
            ));
        }
        let result = if stamp.is_dir() {
            fs::remove_dir(&from)
        } else {
            fs::remove_file(&from)
        };
        result.map_err(|e| {
            crate::local_format!(
                "Copy completed; could not remove {}: {e}",
                "Kopiranje je završeno. Ne mogu da uklonim {} — {e}",
                from.display()
            )
        })?;
    }
    Ok(())
}

fn sync_dir(path: &Path) -> OpResult<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)
        .and_then(|dir| dir.sync_all())
        .map_err(|e| {
            crate::local_format!(
                "Source kept. Cannot sync {}: {e}",
                "Izvor je sačuvan. Sinhronizacija nije uspela za {} — {e}",
                path.display()
            )
        })
}
