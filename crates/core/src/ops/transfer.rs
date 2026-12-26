//! Cross-device moves have a copy phase and a separate, conservative cleanup phase.
use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    links: u64,
    owner: (u32, u32),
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
            links: m.nlink(),
            owner: (m.uid(), m.gid()),
            mode: m.mode(),
            size: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
    // A rename changes ctime even when the same file returns to its old name.
    pub(super) fn same_after_rename(&self, other: &Self) -> bool {
        let mut expected = self.clone();
        expected.changed = other.changed;
        expected == *other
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
    // Unlinking a sibling changes both nlink and ctime on this inode.
    // Read the new ctime from a pinned descriptor, never from an unverified path.
    let mut unlinked = BTreeMap::new();
    for (key, stamp) in before.iter().rev() {
        ctx.check()?;
        let from = at(src, key);
        let to = at(dst, key);
        let now = Stamp::read(&from)?;
        let id = (stamp.dev, stamp.ino);
        let expected = unlinked.get(&id).unwrap_or(stamp);
        let valid = if stamp.is_dir() {
            now.is_dir() && (now.dev, now.ino) == (stamp.dev, stamp.ino)
        } else {
            &now == expected
        };
        if !valid || copied.get(key) != Some(&Stamp::read(&to)?) {
            return Err(crate::local_format!(
                "Transfer only partially completed. Changed item kept: {}",
                "Prenos je delimično završen. Izmenjena stavka je sačuvana — {}",
                from.display()
            ));
        }
        let pinned = if !stamp.is_dir() && now.links > 1 {
            use rustix::fs::{open, Mode, OFlags};
            Some(File::from(
                open(
                    &from,
                    OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(|e| err(&from, e.into()))?,
            ))
        } else {
            None
        };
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
        if let Some(file) = pinned {
            let m = file.metadata().map_err(|e| err(&from, e))?;
            if (m.dev(), m.ino()) != id || m.nlink() != now.links - 1 {
                return Err(crate::i18n::text(
                    "Hard links changed during move",
                    "Veze fajla su promenjene tokom premeštanja",
                )
                .into());
            }
            let mut next = now;
            next.links -= 1;
            next.changed = (m.ctime(), m.ctime_nsec());
            unlinked.insert(id, next);
        }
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
#[test]
fn audit_hardlinks() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("folder");
    fs::create_dir(&src).unwrap();
    let dst = root.path().join("dst");
    fs::write(src.join("a"), "test").unwrap();
    fs::hard_link(src.join("a"), src.join("b")).unwrap();
    let flag = AtomicBool::new(false);
    let mut cb = |_: &Progress| {};
    let mut ctx = Ctx::new(&flag, &mut cb);
    let res = across(&src, &dst, &mut ctx, false);
    res.unwrap();
    assert!(!src.exists());
    for name in ["a", "b"] {
        assert_eq!(fs::read(dst.join(name)).unwrap(), b"test");
    }
}
