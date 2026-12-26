//! Blocking file operations. They are meant to run on a worker thread
//! (see `jobs`), report progress through [`Ctx`] and honour its cancel flag.
//!
//! Safety rules baked in:
//!  * copy/move **never overwrite**: a clashing name becomes `name (copy)`, `name (copy 2)` …
//!  * copying/moving a folder into itself or its own subtree is refused
//!  * "delete" goes to the freedesktop trash and is undoable; permanent delete is separate
//!  * every operation that changed something yields an [`UndoRecord`]

use std::os::unix::ffi::OsStringExt;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use walkdir::WalkDir;
pub(crate) mod history;
pub mod sync;
mod transfer;
static NEXT_STAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
use transfer::Stamp;

pub type OpResult<T> = Result<T, String>;

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub label: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_done: usize,
    pub items_total: usize,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        if self.bytes_total > 0 {
            (self.bytes_done as f64 / self.bytes_total as f64).min(1.0) as f32
        } else if self.items_total > 0 {
            (self.items_done as f64 / self.items_total as f64).min(1.0) as f32
        } else {
            0.0
        }
    }
}

/// How to reverse a finished operation.
#[derive(Debug, Clone)]
pub enum UndoRecord {
    Checked(Vec<history::Step>),
    TrashItem(trash::TrashItem),
    /// undo of copy / mkdir: remove what was created (to trash unless it's an empty dir)
    RemoveCreated(Vec<PathBuf>),
    /// undo of move / rename: `(where it is now, where it came from)`
    MoveBack(Vec<(PathBuf, PathBuf)>),
    /// undo of trash: original paths to restore
    RestoreTrashed(Vec<PathBuf>),
    /// undo of a batch rename: `(now, before)`, applied in two steps like the rename itself
    RenameBack(Vec<(PathBuf, PathBuf)>),
}

impl UndoRecord {
    pub fn describe(&self) -> String {
        match self {
            UndoRecord::Checked(steps) => {
                crate::local_format!("{} change(s)", "Broj promena — {}", steps.len())
            }
            UndoRecord::TrashItem(_) => {
                crate::i18n::text("restore from trash", "vraćanje iz kante").into()
            }
            UndoRecord::RemoveCreated(p) => crate::local_format!(
                "remove {} created item(s)",
                "uklanjanje napravljenih stavki ({})",
                p.len()
            ),
            UndoRecord::MoveBack(p) => crate::local_format!(
                "move {} item(s) back",
                "vraćanje premeštenih stavki ({})",
                p.len()
            ),
            UndoRecord::RestoreTrashed(p) => crate::local_format!(
                "restore {} item(s) from trash",
                "vraćanje stavki iz kante ({})",
                p.len()
            ),
            UndoRecord::RenameBack(p) => crate::local_format!(
                "rename {} item(s) back",
                "vraćanje starih naziva ({})",
                p.len()
            ),
        }
    }

    /// Directories whose listing changes when this record is applied.
    pub fn touched_dirs(&self) -> Vec<PathBuf> {
        let mut v = Vec::new();
        let mut add = |p: &Path| {
            if let Some(par) = p.parent() {
                v.push(par.to_path_buf());
            }
        };
        match self {
            UndoRecord::Checked(steps) => {
                return steps.iter().flat_map(|s| s.action.touched_dirs()).collect()
            }
            UndoRecord::TrashItem(item) => add(&item.original_path()),
            UndoRecord::RemoveCreated(ps) | UndoRecord::RestoreTrashed(ps) => {
                ps.iter().for_each(|p| add(p))
            }
            UndoRecord::MoveBack(ps) | UndoRecord::RenameBack(ps) => {
                ps.iter().for_each(|(a, b)| {
                    add(a);
                    add(b)
                })
            }
        }
        v
    }
}

pub struct Ctx<'a> {
    pub(crate) pause: Option<&'a crate::jobs::Pause>,
    cancel: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(&Progress),
    pub p: Progress,
    last: Instant,
}

impl<'a> Ctx<'a> {
    pub fn new(cancel: &'a AtomicBool, on_progress: &'a mut dyn FnMut(&Progress)) -> Self {
        Ctx {
            pause: None,
            cancel,
            on_progress,
            p: Progress::default(),
            last: Instant::now() - Duration::from_secs(1),
        }
    }

    pub fn check(&self) -> OpResult<()> {
        if let Some(pause) = self.pause {
            pause.wait(self.cancel);
        }
        if self.cancel.load(Ordering::Relaxed) {
            Err(crate::i18n::text("Cancelled", "Otkazano").into())
        } else {
            Ok(())
        }
    }

    pub fn emit(&mut self, force: bool) {
        if force || self.last.elapsed() >= Duration::from_millis(50) {
            (self.on_progress)(&self.p);
            self.last = Instant::now();
        }
    }
}

fn err(p: &Path, e: io::Error) -> String {
    format!("{}: {}", p.display(), e)
}

/// Total bytes and item count below `srcs` (files + dirs + links).
fn scan(srcs: &[PathBuf], ctx: &Ctx) -> OpResult<(u64, usize)> {
    let (mut bytes, mut items) = (0u64, 0usize);
    for s in srcs {
        for e in WalkDir::new(s)
            .follow_root_links(false)
            .into_iter()
            .flatten()
        {
            ctx.check()?;
            items += 1;
            if e.file_type().is_file() {
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    Ok((bytes, items))
}

/// rename(2) that never replaces an existing `to` (Linux `RENAME_NOREPLACE`): the kernel
/// checks and renames in one step, so nothing that appears meanwhile can be overwritten.
/// File systems without the flag (some FUSE / network ones) fall back to check-then-rename.
pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(e)
            if e == rustix::io::Errno::INVAL
                || e == rustix::io::Errno::NOSYS
                || e == rustix::io::Errno::NOTSUP =>
        {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            fs::rename(from, to)
        }
        Err(e) => Err(e.into()),
    }
}

/// What to do when an item of the same name is already in the target folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnConflict {
    /// the new item gets a free name: `name (copy).ext`
    #[default]
    KeepBoth,
    /// the old item goes to the trash (never erased); two folders are merged instead
    Replace,
    /// the item is left where it is
    Skip,
}

/// `dir/name` is taken by something other than `src` itself (copying into its own folder
/// is a duplicate, not a conflict).
pub fn conflicts(srcs: &[PathBuf], dir: &Path) -> Vec<PathBuf> {
    srcs.iter()
        .filter(|s| !s.parent().is_some_and(|p| same_dir(p, dir)))
        .filter_map(|s| {
            let t = dir.join(s.file_name()?);
            fs::symlink_metadata(&t).is_ok().then_some(t)
        })
        .collect()
}

/// The old item makes room for the new one: to the trash, so a wrong "Replace" can be undone
/// by hand. If the trash cannot take it, nothing is replaced.
fn make_room(old: &Path) -> OpResult<()> {
    if let Some(src) = MAKING_ROOM_FOR.with(|c| c.borrow().clone()) {
        let old_abs = old.canonicalize().unwrap_or_else(|_| old.to_path_buf());
        if src.starts_with(&old_abs) {
            return Err(format!(
                "'{}' cannot replace the folder it is in",
                src.display()
            ));
        }
    }
    trash::delete(old).map_err(|e| {
        crate::local_format!(
            "Could not move the old '{}' to the trash, so it was not replaced: {e}",
            "Stara stavka „{}“ nije zamenjena jer slanje u kantu nije uspelo — {e}",
            old.display()
        )
    })
}

thread_local! {
    /// the source item being replaced over (so `make_room` never trashes a folder containing it)
    static MAKING_ROOM_FOR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn with_source<T>(src: &Path, f: impl FnOnce() -> T) -> T {
    let abs = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
    MAKING_ROOM_FOR.with(|c| *c.borrow_mut() = Some(abs));
    let r = f();
    MAKING_ROOM_FOR.with(|c| *c.borrow_mut() = None);
    r
}

/// Copy `src` over the existing `dst`: two folders are merged item by item, anything else
/// replaces what was there.
/// Same object? (the name in an open folder vs. a path): guards path-based steps such as
/// trashing against a folder that was swapped for a symlink meanwhile.
fn same_entry(dir: &std::os::fd::OwnedFd, name: &OsStr, path: &Path) -> bool {
    use rustix::fs::{statat, AtFlags, CWD};
    match (
        statat(dir, name, AtFlags::SYMLINK_NOFOLLOW),
        statat(CWD, path, AtFlags::SYMLINK_NOFOLLOW),
    ) {
        (Ok(a), Ok(b)) => a.st_dev == b.st_dev && a.st_ino == b.st_ino,
        _ => false,
    }
}

fn is_dir_at(dir: &std::os::fd::OwnedFd, name: &OsStr) -> Option<bool> {
    use rustix::fs::{statat, AtFlags, FileType};
    statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)
        .ok()
        .map(|st| FileType::from_raw_mode(st.st_mode) == FileType::Directory)
}

fn open_dir_at(
    dir: &std::os::fd::OwnedFd,
    name: &OsStr,
    shown: &Path,
) -> OpResult<std::os::fd::OwnedFd> {
    use rustix::fs::{openat, Mode, OFlags};
    openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| err(shown, e.into()))
}

fn child_names(dir: &std::os::fd::OwnedFd, shown: &Path) -> OpResult<Vec<std::ffi::OsString>> {
    let mut it = rustix::fs::Dir::read_from(dir).map_err(|e| err(shown, e.into()))?;
    let mut v = Vec::new();
    while let Some(ent) = it.read() {
        let ent = ent.map_err(|e| err(shown, e.into()))?;
        let n = ent.file_name().to_bytes();
        if n != b"." && n != b".." {
            v.push(std::ffi::OsString::from_vec(n.to_vec()));
        }
    }
    Ok(v)
}

/// Put the old `dname` (in `ddir`, shown as `shown`) in the trash so a new one can take its
/// place — only if the path still names that very item.
fn make_room_at(ddir: &std::os::fd::OwnedFd, dname: &OsStr, shown: &Path) -> OpResult<()> {
    if !same_entry(ddir, dname, shown) {
        return Err(format!(
            "'{}' changed while it was being replaced; nothing was replaced",
            shown.display()
        ));
    }
    make_room(shown)
}

fn rollback_replace(
    dst: &Path,
    previous: std::collections::HashSet<std::ffi::OsString>,
    failure: String,
) -> String {
    let restore = || -> OpResult<()> {
        let mut matches = trash::os_limited::list()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|item| item.original_path() == dst && !previous.contains(&item.id));
        let item = matches.next().ok_or(crate::i18n::text(
            "no matching trash item",
            "Stavka nije pronađena u kanti",
        ))?;
        if matches.next().is_some() {
            return Err(crate::i18n::text(
                "ambiguous trash items",
                "Više stavki u kanti odgovara opisu",
            )
            .into());
        }
        trash::os_limited::restore_all([item]).map_err(|e| e.to_string())
    };
    match restore() {
        Ok(()) => format!("{failure}. Original restored."),
        Err(e) => format!("{failure}. Check Trash for {} ({e}).", dst.display()),
    }
}

/// Replace: folders are merged, everything else in the way goes to the trash first.
/// Walks open folders (`O_NOFOLLOW`), like `copy_tree`.
fn replace_copy(src: &Path, dst: &Path, ctx: &mut Ctx, created: &mut Vec<PathBuf>) -> OpResult<()> {
    let (sdir, ddir) = (parent_fd(src)?, parent_fd(dst)?);
    replace_copy_at(
        &sdir,
        split(src)?,
        &ddir,
        split(dst)?,
        src,
        dst,
        ctx,
        created,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn replace_copy_at(
    sdir: &std::os::fd::OwnedFd,
    sname: &OsStr,
    ddir: &std::os::fd::OwnedFd,
    dname: &OsStr,
    src: &Path,
    dst: &Path,
    ctx: &mut Ctx,
    created: &mut Vec<PathBuf>,
    reviewed: Option<(&Stamp, &Stamp)>,
) -> OpResult<()> {
    ctx.check()?;
    if let Some((source, target)) = reviewed {
        if Stamp::read(src)? != *source || Stamp::read(dst)? != *target {
            return Err(sync::stale());
        }
    }
    match (is_dir_at(sdir, sname), is_dir_at(ddir, dname)) {
        (Some(true), Some(true)) => {
            let s = open_dir_at(sdir, sname, src)?;
            let d = open_dir_at(ddir, dname, dst)?;
            for n in child_names(&s, src)? {
                let (from, to) = (src.join(&n), dst.join(&n));
                replace_copy_at(&s, &n, &d, &n, &from, &to, ctx, created, None)?;
            }
            ctx.p.items_done += 1;
            Ok(())
        }
        (_, Some(_)) => {
            let stage = dst.with_file_name(format!(
                ".slint-stage-{}-{}",
                std::process::id(),
                NEXT_STAGE.fetch_add(1, Ordering::Relaxed)
            ));
            let temp = split(&stage)?;
            let old = match reviewed {
                Some((_, target)) => target.clone(),
                None => Stamp::read(dst)?,
            };
            copy_at(sdir, sname, ddir, temp, src, &stage, ctx)?;
            let commit = (|| {
                ctx.check()?;
                if let Some((source, _)) = reviewed {
                    if Stamp::read(src)? != *source {
                        return Err(sync::stale());
                    }
                }
                if Stamp::read(dst)? != old {
                    return Err(crate::local_format!(
                        "Target changed: {}",
                        "Odredište se promenilo — {}",
                        dst.display()
                    ));
                }
                let previous = history::trash_ids()?;
                make_room_at(ddir, dname, dst)?;
                if let Err(e) = rename_noreplace_at(ddir, temp, ddir, dname) {
                    return Err(rollback_replace(dst, previous, err(dst, e)));
                }
                Ok(())
            })();
            if let Err(e) = commit {
                return Err(format!("{}; staged copy: {}", e, stage.display()));
            }
            created.push(dst.to_path_buf());
            Ok(())
        }
        (_, None) => {
            copy_at(sdir, sname, ddir, dname, src, dst, ctx)?;
            created.push(dst.to_owned());
            Ok(())
        }
    }
}

/// `rename` within open folders, never over an existing name.
fn rename_noreplace_at(
    sdir: &std::os::fd::OwnedFd,
    sname: &OsStr,
    ddir: &std::os::fd::OwnedFd,
    dname: &OsStr,
) -> io::Result<()> {
    use rustix::fs::{renameat, renameat_with, statat, AtFlags, RenameFlags};
    match renameat_with(sdir, sname, ddir, dname, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(e)
            if e == rustix::io::Errno::INVAL
                || e == rustix::io::Errno::NOSYS
                || e == rustix::io::Errno::NOTSUP =>
        {
            if statat(ddir, dname, AtFlags::SYMLINK_NOFOLLOW).is_ok() {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            renameat(sdir, sname, ddir, dname).map_err(Into::into)
        }
        Err(e) => Err(e.into()),
    }
}

fn replace_move(
    src: &Path,
    dst: &Path,
    ctx: &mut Ctx,
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> OpResult<()> {
    let (sdir, ddir) = (parent_fd(src)?, parent_fd(dst)?);
    replace_move_at(&sdir, split(src)?, &ddir, split(dst)?, src, dst, ctx, moved)
}

#[allow(clippy::too_many_arguments)]
fn replace_move_at(
    sdir: &std::os::fd::OwnedFd,
    sname: &OsStr,
    ddir: &std::os::fd::OwnedFd,
    dname: &OsStr,
    src: &Path,
    dst: &Path,
    ctx: &mut Ctx,
    moved: &mut Vec<(PathBuf, PathBuf)>,
) -> OpResult<()> {
    ctx.check()?;
    if is_dir_at(sdir, sname) == Some(true) && is_dir_at(ddir, dname) == Some(true) {
        let start = moved.len();
        let s = open_dir_at(sdir, sname, src)?;
        let d = open_dir_at(ddir, dname, dst)?;
        for n in child_names(&s, src)? {
            let (from, to) = (src.join(&n), dst.join(&n));
            replace_move_at(&s, &n, &d, &n, &from, &to, ctx, moved)?;
        }
        if moved.len() == start {
            return Ok(());
        }
        // only when everything really left it
        let _ = rustix::fs::unlinkat(sdir, sname, rustix::fs::AtFlags::REMOVEDIR);
        return Ok(());
    }
    if is_dir_at(ddir, dname).is_some() {
        if rustix::fs::fstat(sdir).map_err(|e| e.to_string())?.st_dev
            != rustix::fs::fstat(ddir).map_err(|e| e.to_string())?.st_dev
        {
            transfer::across(src, dst, ctx, true)?;
            moved.push((src.to_owned(), dst.to_owned()));
            return Ok(());
        }
        let previous = history::trash_ids()?;
        make_room_at(ddir, dname, dst)?;
        if let Err(e) = rename_noreplace_at(sdir, sname, ddir, dname) {
            return Err(rollback_replace(dst, previous, err(src, e)));
        }
        moved.push((src.to_owned(), dst.to_owned()));
        return Ok(());
    }
    match rename_noreplace_at(sdir, sname, ddir, dname) {
        Ok(()) => {}
        // another disk: copy + delete, by path (both were just checked to be these items)
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices && same_entry(sdir, sname, src) => {
            move_one(ctx, src, dst)?;
        }
        Err(e) => return Err(err(src, e)),
    }
    moved.push((src.to_path_buf(), dst.to_path_buf()));
    Ok(())
}

/// First non-existing `dir/name`, `dir/name (copy).ext`, `dir/name (copy 2).ext` …
pub fn unique_dest(dir: &Path, name: &OsStr) -> PathBuf {
    let first = dir.join(name);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let p = Path::new(name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p.extension().map(|s| s.to_string_lossy().into_owned());
    for n in 1u32.. {
        let tag = if n == 1 {
            " (copy)".to_string()
        } else {
            format!(" (copy {n})")
        };
        let cand = match &ext {
            Some(e) => format!("{stem}{tag}.{e}"),
            None => format!("{stem}{tag}"),
        };
        let path = dir.join(cand);
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
    }
    unreachable!()
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn guard_not_into_self(src: &Path, dst_dir: &Path) -> OpResult<()> {
    let is_real_dir = fs::symlink_metadata(src)
        .map(|m| m.is_dir())
        .unwrap_or(false);
    if is_real_dir {
        if let (Ok(s), Ok(d)) = (src.canonicalize(), dst_dir.canonicalize()) {
            if d.starts_with(&s) {
                return Err(crate::local_format!(
                    "Cannot copy or move '{}' into itself",
                    "Nije moguće kopirati ili premestiti „{}“ u sebe",
                    src.display()
                ));
            }
        }
    }
    Ok(())
}

/// Copy `src` (file, folder tree or symlink) to the new name `dst`.
///
/// Walks with directory file descriptors (`openat` + `O_NOFOLLOW`), never by path: if
/// someone swaps a folder for a symlink while the copy runs (a shared or mounted folder),
/// the copy cannot be steered outside the source or into another destination. Symlinks
/// are copied as symlinks; sockets, FIFOs and devices return an error.
fn copy_tree(src: &Path, dst: &Path, ctx: &mut Ctx) -> OpResult<()> {
    copy_at(
        &parent_fd(src)?,
        split(src)?,
        &parent_fd(dst)?,
        split(dst)?,
        src,
        dst,
        ctx,
    )
}

/// The parent folder of `p` as a directory fd (the folder the user chose: links followed).
fn parent_fd(p: &Path) -> OpResult<std::os::fd::OwnedFd> {
    use rustix::fs::{openat, Mode, OFlags, CWD};
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    openat(
        CWD,
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| err(dir, e.into()))
}

fn split(p: &Path) -> OpResult<&OsStr> {
    p.file_name()
        .ok_or_else(|| format!("{}: cannot copy this", p.display()))
}

// Publish new directory trees only after every child has been copied.
fn copy_at(
    sdir: &std::os::fd::OwnedFd,
    sname: &OsStr,
    ddir: &std::os::fd::OwnedFd,
    dname: &OsStr,
    shown_src: &Path,
    shown_dst: &Path,
    ctx: &mut Ctx,
) -> OpResult<()> {
    use std::os::fd::AsRawFd;
    if is_dir_at(sdir, sname) != Some(true) {
        return copy_entry(sdir, sname, ddir, dname, shown_src, shown_dst, ctx);
    }
    ctx.check()?;
    let stage = tempfile::Builder::new()
        .prefix(".wavefiles-copy-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir_in(format!("/proc/self/fd/{}", ddir.as_raw_fd()))
        .map_err(|e| err(shown_dst, e))?;
    let dir = open_dir_at(ddir, split(stage.path())?, shown_dst)?;
    let tree = OsStr::new("tree");
    let result = copy_entry(sdir, sname, &dir, tree, shown_src, shown_dst, ctx)
        .and_then(|_| ctx.check())
        .and_then(|_| rename_noreplace_at(&dir, tree, ddir, dname).map_err(|e| err(shown_dst, e)));
    if result.is_err() {
        // Completed children may already have read-only permissions.
        let _ = force_remove_at(&dir, tree, 0);
    }
    result
}

fn copy_entry(
    sdir: &std::os::fd::OwnedFd,
    sname: &OsStr,
    ddir: &std::os::fd::OwnedFd,
    dname: &OsStr,
    shown_src: &Path,
    shown_dst: &Path,
    ctx: &mut Ctx,
) -> OpResult<()> {
    use rustix::fs::{
        fchmod, futimens, mkdirat, openat, readlinkat, statat, symlinkat, unlinkat, AtFlags, Dir,
        FileType, Mode, OFlags, Timespec, Timestamps,
    };
    ctx.check()?;
    let st =
        statat(sdir, sname, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| err(shown_src, e.into()))?;
    ctx.p.label = sname.to_string_lossy().into_owned();
    let perm = Mode::from_raw_mode(st.st_mode & 0o7777);
    let times = Timestamps {
        last_access: Timespec {
            tv_sec: st.st_atime as _,
            tv_nsec: st.st_atime_nsec as _,
        },
        last_modification: Timespec {
            tv_sec: st.st_mtime as _,
            tv_nsec: st.st_mtime_nsec as _,
        },
    };
    match FileType::from_raw_mode(st.st_mode) {
        FileType::Symlink => {
            let target =
                readlinkat(sdir, sname, Vec::new()).map_err(|e| err(shown_src, e.into()))?;
            symlinkat(target.as_c_str(), ddir, dname).map_err(|e| err(shown_dst, e.into()))?;
        }
        FileType::Directory => {
            let s = openat(
                sdir,
                sname,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| err(shown_src, e.into()))?;
            // private while it fills up; the real permissions come after the children
            mkdirat(ddir, dname, Mode::from_raw_mode(0o700))
                .map_err(|e| err(shown_dst, e.into()))?;
            let d = openat(
                ddir,
                dname,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| err(shown_dst, e.into()))?;
            let mut names = Vec::new();
            let mut it = Dir::read_from(&s).map_err(|e| err(shown_src, e.into()))?;
            while let Some(ent) = it.read() {
                let ent = ent.map_err(|e| err(shown_src, e.into()))?;
                let n = ent.file_name().to_bytes();
                if n != b"." && n != b".." {
                    names.push(std::ffi::OsString::from_vec(n.to_vec()));
                }
            }
            for n in names {
                copy_entry(
                    &s,
                    &n,
                    &d,
                    &n,
                    &shown_src.join(&n),
                    &shown_dst.join(&n),
                    ctx,
                )?;
            }
            let _ = fchmod(&d, perm); // after the children: a read-only folder still fills up
            let _ = futimens(&d, &times);
        }
        FileType::RegularFile => {
            let r = openat(
                sdir,
                sname,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|e| err(shown_src, e.into()))?;
            // create_new: never clobber anything that appeared since unique_dest()
            let w = openat(
                ddir,
                dname,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map_err(|e| err(shown_dst, e.into()))?;
            let (mut r, mut w) = (File::from(r), File::from(w));
            let result = (|| -> OpResult<()> {
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    ctx.check()?;
                    let n = r.read(&mut buf).map_err(|e| err(shown_src, e))?;
                    if n == 0 {
                        break;
                    }
                    w.write_all(&buf[..n]).map_err(|e| err(shown_dst, e))?;
                    ctx.p.bytes_done += n as u64;
                    ctx.emit(false);
                }
                w.sync_all().map_err(|e| err(shown_dst, e))
            })();
            if result.is_err() {
                drop(w);
                let _ = unlinkat(ddir, dname, AtFlags::empty()); // never leave half-written files
                return result;
            }
            let _ = fchmod(&w, perm);
            let _ = futimens(&w, &times);
        }
        _ => {
            return Err(crate::local_format!(
                "Unsupported file type: {}",
                "Nepodržani tip fajla — {}",
                shown_src.display()
            ))
        }
    }
    ctx.p.items_done += 1;
    ctx.emit(false);
    Ok(())
}

/// Only completed copies are eligible for Undo.
pub fn copy_items(
    ctx: &mut Ctx,
    srcs: &[PathBuf],
    dst_dir: &Path,
    created: &mut Vec<PathBuf>,
    policy: OnConflict,
) -> OpResult<()> {
    let (b, n) = scan(srcs, ctx)?;
    ctx.p.bytes_total = b;
    ctx.p.items_total = n;
    ctx.emit(true);
    for src in srcs {
        ctx.check()?;
        guard_not_into_self(src, dst_dir)?;
        let name = src
            .file_name()
            .ok_or_else(|| format!("{}: no file name", src.display()))?;
        let target = dst_dir.join(name);
        let taken = fs::symlink_metadata(&target).is_ok()
            && !src.parent().is_some_and(|p| same_dir(p, dst_dir));
        match policy {
            OnConflict::Skip if taken => {
                ctx.p.items_done += 1;
                continue;
            }
            OnConflict::Replace if taken => {
                with_source(src, || replace_copy(src, &target, ctx, created))?;
                continue;
            }
            _ => {}
        }
        let dst = unique_dest(dst_dir, name);
        copy_tree(src, &dst, ctx)?;
        created.push(dst);
    }
    ctx.emit(true);
    Ok(())
}

/// Delete for good. Never follows a symlink: std's `remove_dir_all` walks with directory
/// file descriptors and `O_NOFOLLOW` (safe against a folder being swapped for a link
/// mid-way, CVE-2022-21658), and a symlink itself is removed, not what it points to.
pub fn remove_all(p: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(p)?;
    if md.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

/// Like [`remove_all`], but read-only folders inside do not stop it: their owner's
/// permissions are raised to rwx just before their contents are removed (what `rm -rf`
/// can't do and file managers do when they empty the trash — Go module caches, unpacked
/// archives and build trees are full of such folders). Never follows a symlink: every
/// folder is opened by descriptor with `O_NOFOLLOW` relative to its parent.
pub fn remove_all_forced(p: &Path) -> io::Result<()> {
    match remove_all(p) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
        r => return r,
    }
    let name = p
        .file_name()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let parent = p
        .parent()
        .filter(|q| !q.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let pfd = rustix::fs::openat(
        rustix::fs::CWD,
        parent,
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )?;
    force_remove_at(&pfd, name, 0)
}

fn force_remove_at(dir: &std::os::fd::OwnedFd, name: &OsStr, depth: usize) -> io::Result<()> {
    use rustix::fs::{fchmod, fstat, openat, statat, unlinkat, AtFlags, FileType, Mode, OFlags};
    if depth > 4096 {
        return Err(io::Error::other(crate::i18n::text(
            "folders nested too deep",
            "folderi su preduboko ugnježdeni",
        )));
    }
    let st = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::Directory {
        return Ok(unlinkat(dir, name, AtFlags::empty())?);
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = match openat(dir, name, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(rustix::io::Errno::ACCESS) => {
            // not even readable (mode 0o000 / 0o111): chmod through an O_PATH descriptor,
            // which names this very folder and can't be redirected by a symlink
            let pfd = openat(
                dir,
                name,
                OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            let ps = fstat(&pfd)?;
            if ps.st_dev != st.st_dev || ps.st_ino != st.st_ino {
                return Err(io::Error::other(
                    "folder changed while it was being deleted",
                ));
            }
            use std::os::fd::AsRawFd;
            let proc = format!("/proc/self/fd/{}", pfd.as_raw_fd());
            rustix::fs::chmod(
                proc.as_str(),
                Mode::from_raw_mode((ps.st_mode | 0o700) & 0o7777),
            )?;
            openat(dir, name, flags, Mode::empty())?
        }
        Err(e) => return Err(e.into()),
    };
    let fs_ = fstat(&fd)?;
    if fs_.st_dev != st.st_dev || fs_.st_ino != st.st_ino {
        return Err(io::Error::other(
            "folder changed while it was being deleted",
        ));
    }
    if fs_.st_mode & 0o700 != 0o700 {
        fchmod(&fd, Mode::from_raw_mode((fs_.st_mode | 0o700) & 0o7777))?;
    }
    let shown = Path::new(name);
    let names = child_names(&fd, shown).map_err(io::Error::other)?;
    let mut first_err = None;
    for n in names {
        if let Err(e) = force_remove_at(&fd, &n, depth + 1) {
            first_err.get_or_insert(e);
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }
    Ok(unlinkat(dir, name, AtFlags::REMOVEDIR)?)
}

/// rename(2), falling back to copy+delete across filesystems.
pub fn move_one(ctx: &mut Ctx, src: &Path, dst: &Path) -> OpResult<()> {
    match rename_noreplace(src, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            transfer::across(src, dst, ctx, false)
        }
        Err(e) => Err(err(src, e)),
    }
}

/// Move `srcs` into `dst_dir`; records `(from, to)` for each finished item.
pub fn move_items(
    ctx: &mut Ctx,
    srcs: &[PathBuf],
    dst_dir: &Path,
    moved: &mut Vec<(PathBuf, PathBuf)>,
    policy: OnConflict,
) -> OpResult<()> {
    ctx.p.items_total = srcs.len();
    ctx.emit(true);
    for src in srcs {
        ctx.check()?;
        fs::symlink_metadata(src).map_err(|e| err(src, e))?; // vanished source is an error, not a no-op
        guard_not_into_self(src, dst_dir)?;
        ctx.p.label = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if src.parent().is_some_and(|p| same_dir(p, dst_dir)) {
            ctx.p.items_done += 1; // already there
            continue;
        }
        let name = src
            .file_name()
            .ok_or_else(|| format!("{}: no file name", src.display()))?;
        let target = dst_dir.join(name);
        let taken = fs::symlink_metadata(&target).is_ok();
        match policy {
            OnConflict::Skip if taken => {
                ctx.p.items_done += 1;
                continue;
            }
            OnConflict::Replace if taken => {
                with_source(src, || replace_move(src, &target, ctx, moved))?;
                ctx.p.items_done += 1;
                ctx.emit(false);
                continue;
            }
            _ => {}
        }
        let dst = unique_dest(dst_dir, name);
        move_one(ctx, src, &dst)?;
        moved.push((src.clone(), dst));
        ctx.p.items_done += 1;
        ctx.emit(false);
    }
    ctx.emit(true);
    Ok(())
}

pub fn trash_items(paths: &[PathBuf]) -> OpResult<()> {
    trash::delete_all(paths).map_err(|e| e.to_string())
}

pub fn mkdir(path: &Path) -> OpResult<()> {
    fs::create_dir(path).map_err(|e| err(path, e))
}

pub fn rename(from: &Path, to: &Path) -> OpResult<()> {
    match rename_noreplace(from, to) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(crate::local_format!(
            "'{}' already exists",
            "„{}“ već postoji",
            to.display()
        )),
        r => r.map_err(|e| err(from, e)),
    }
}

/// Remove something we created ourselves: empty dirs are removed directly,
/// anything else goes to the trash (so undoing a copy is itself recoverable).
fn discard(p: &Path) -> OpResult<()> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(p, e)),
        Ok(md) => {
            if md.is_dir()
                && fs::read_dir(p)
                    .map(|mut d| d.next().is_none())
                    .unwrap_or(false)
            {
                fs::remove_dir(p).map_err(|e| err(p, e))
            } else {
                trash::delete(p).map_err(|e| e.to_string())
            }
        }
    }
}

fn restore_trashed(originals: &[PathBuf]) -> OpResult<()> {
    let items = trash::os_limited::list().map_err(|e| e.to_string())?;
    let mut chosen = Vec::new();
    for orig in originals {
        // newest trashed item that came from this path
        if let Some(it) = items
            .iter()
            .filter(|i| i.original_path() == *orig)
            .max_by_key(|i| i.time_deleted)
        {
            chosen.push(it.clone());
        }
    }
    if chosen.is_empty() {
        return Err(crate::i18n::text(
            "Items are no longer in the trash",
            "Stavke više nisu u kanti",
        )
        .into());
    }
    trash::os_limited::restore_all(chosen).map_err(|e| e.to_string())
}

pub fn undo(rec: &UndoRecord, ctx: &mut Ctx) -> OpResult<()> {
    match rec {
        UndoRecord::Checked(_) => history::replay(&mut rec.clone(), ctx),
        UndoRecord::TrashItem(item) => {
            trash::os_limited::restore_all([item.clone()]).map_err(|e| e.to_string())
        }
        UndoRecord::RemoveCreated(paths) => {
            for p in paths.iter().rev() {
                discard(p)?;
            }
            Ok(())
        }
        UndoRecord::MoveBack(pairs) => {
            for (now, orig) in pairs.iter().rev() {
                let parent = orig
                    .parent()
                    .ok_or(crate::i18n::text("invalid path", "Neispravna putanja"))?;
                // a merged move removed the emptied source folder: bring it back
                fs::create_dir_all(parent).map_err(|e| err(parent, e))?;
                let target = if fs::symlink_metadata(orig).is_ok() {
                    // something new took the old name meanwhile — don't clobber it
                    unique_dest(
                        parent,
                        orig.file_name()
                            .ok_or(crate::i18n::text("invalid path", "Neispravna putanja"))?,
                    )
                } else {
                    orig.clone()
                };
                move_one(ctx, now, &target)?;
            }
            Ok(())
        }
        UndoRecord::RestoreTrashed(paths) => restore_trashed(paths),
        UndoRecord::RenameBack(pairs) => crate::batchrename::apply(pairs).map(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn with_ctx<T>(f: impl FnOnce(&mut Ctx) -> T) -> T {
        let cancel = AtomicBool::new(false);
        let mut sink = |_: &Progress| {};
        let mut ctx = Ctx::new(&cancel, &mut sink);
        f(&mut ctx)
    }

    fn tree(root: &Path) {
        fs::create_dir_all(root.join("src/sub")).unwrap();
        fs::write(root.join("src/a.txt"), b"hello").unwrap();
        fs::write(root.join("src/sub/b.txt"), b"world").unwrap();
        std::os::unix::fs::symlink("a.txt", root.join("src/link")).unwrap();
    }

    #[test]
    fn copy_recursive_keeps_content_and_links() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        fs::create_dir(d.path().join("dst")).unwrap();
        let mut created = vec![];
        with_ctx(|c| {
            copy_items(
                c,
                &[d.path().join("src")],
                &d.path().join("dst"),
                &mut created,
                OnConflict::KeepBoth,
            )
        })
        .unwrap();
        assert_eq!(created, vec![d.path().join("dst/src")]);
        assert_eq!(
            fs::read(d.path().join("dst/src/sub/b.txt")).unwrap(),
            b"world"
        );
        assert_eq!(
            fs::read_link(d.path().join("dst/src/link")).unwrap(),
            PathBuf::from("a.txt")
        );
    }

    #[test]
    fn copy_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("f.txt"), b"1").unwrap();
        let mut created = vec![];
        let src = d.path().join("f.txt");
        with_ctx(|c| {
            copy_items(
                c,
                std::slice::from_ref(&src),
                d.path(),
                &mut created,
                OnConflict::KeepBoth,
            )
        })
        .unwrap();
        with_ctx(|c| {
            copy_items(
                c,
                std::slice::from_ref(&src),
                d.path(),
                &mut created,
                OnConflict::KeepBoth,
            )
        })
        .unwrap();
        assert_eq!(
            created,
            vec![
                d.path().join("f (copy).txt"),
                d.path().join("f (copy 2).txt")
            ]
        );
        assert_eq!(fs::read(&src).unwrap(), b"1");
    }

    #[test]
    fn refuses_folder_into_itself() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        let mut created = vec![];
        let r = with_ctx(|c| {
            copy_items(
                c,
                &[d.path().join("src")],
                &d.path().join("src/sub"),
                &mut created,
                OnConflict::KeepBoth,
            )
        });
        assert!(r.unwrap_err().contains("into itself"));
        assert!(created.is_empty());
        let mut moved = vec![];
        let r = with_ctx(|c| {
            move_items(
                c,
                &[d.path().join("src")],
                &d.path().join("src/sub"),
                &mut moved,
                OnConflict::KeepBoth,
            )
        });
        assert!(r.is_err() && moved.is_empty());
    }

    #[test]
    fn move_and_undo() {
        let d = tempfile::tempdir().unwrap();
        tree(d.path());
        fs::create_dir(d.path().join("dst")).unwrap();
        let mut moved = vec![];
        with_ctx(|c| {
            move_items(
                c,
                &[d.path().join("src/a.txt")],
                &d.path().join("dst"),
                &mut moved,
                OnConflict::KeepBoth,
            )
        })
        .unwrap();
        assert!(d.path().join("dst/a.txt").exists() && !d.path().join("src/a.txt").exists());
        let rec = UndoRecord::MoveBack(moved.into_iter().map(|(f, t)| (t, f)).collect());
        with_ctx(|c| undo(&rec, c)).unwrap();
        assert!(d.path().join("src/a.txt").exists() && !d.path().join("dst/a.txt").exists());
    }

    #[test]
    fn move_to_same_dir_is_noop() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("x"), b"1").unwrap();
        let mut moved = vec![];
        with_ctx(|c| {
            move_items(
                c,
                &[d.path().join("x")],
                d.path(),
                &mut moved,
                OnConflict::KeepBoth,
            )
        })
        .unwrap();
        assert!(moved.is_empty() && d.path().join("x").exists());
    }

    #[test]
    fn rename_refuses_existing_and_mkdir_undo() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), b"").unwrap();
        fs::write(d.path().join("b"), b"").unwrap();
        assert!(rename(&d.path().join("a"), &d.path().join("b")).is_err());
        rename(&d.path().join("a"), &d.path().join("c")).unwrap();
        mkdir(&d.path().join("newdir")).unwrap();
        with_ctx(|c| undo(&UndoRecord::RemoveCreated(vec![d.path().join("newdir")]), c)).unwrap();
        assert!(!d.path().join("newdir").exists());
    }

    #[test]
    fn failed_copy_never_deletes_a_file_it_did_not_create() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("s"), b"new").unwrap();
        fs::write(d.path().join("t"), b"precious").unwrap();
        // the destination "appeared" after unique_dest(): create_new must refuse it
        let r = with_ctx(|c| copy_tree(&d.path().join("s"), &d.path().join("t"), c));
        assert!(r.is_err());
        assert_eq!(fs::read(d.path().join("t")).unwrap(), b"precious");
    }

    #[test]
    fn cancel_stops_copy_and_leaves_no_partial_file() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("big"), vec![0u8; 3 << 20]).unwrap();
        let cancel = AtomicBool::new(true);
        let mut sink = |_: &Progress| {};
        let mut ctx = Ctx::new(&cancel, &mut sink);
        fs::create_dir(d.path().join("o")).unwrap();
        let mut created = vec![];
        let r = copy_items(
            &mut ctx,
            &[d.path().join("big")],
            &d.path().join("o"),
            &mut created,
            OnConflict::KeepBoth,
        );
        assert_eq!(r.unwrap_err(), "Cancelled");
        assert!(!d.path().join("o/big").exists());
    }

    fn conflict_tree(d: &Path) {
        fs::create_dir_all(d.join("src/sub")).unwrap();
        fs::write(d.join("src/a.txt"), "new a").unwrap();
        fs::write(d.join("src/sub/b.txt"), "new b").unwrap();
        fs::create_dir_all(d.join("dst/src/sub")).unwrap();
        fs::write(d.join("dst/src/a.txt"), "old a").unwrap();
        fs::write(d.join("dst/src/keep.txt"), "mine").unwrap();
        fs::write(d.join("f.txt"), "new f").unwrap();
        fs::write(d.join("dst/f.txt"), "old f").unwrap();
    }

    #[test]
    fn conflicts_skip_and_keep_both() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        conflict_tree(p);
        let srcs = [p.join("src"), p.join("f.txt")];
        assert_eq!(conflicts(&srcs, &p.join("dst")).len(), 2);
        assert!(conflicts(&srcs, p).is_empty()); // their own folder: duplicates, not conflicts
        let mut created = vec![];
        with_ctx(|c| copy_items(c, &srcs, &p.join("dst"), &mut created, OnConflict::Skip)).unwrap();
        assert!(created.is_empty());
        assert_eq!(fs::read_to_string(p.join("dst/f.txt")).unwrap(), "old f");
        with_ctx(|c| copy_items(c, &srcs, &p.join("dst"), &mut created, OnConflict::KeepBoth))
            .unwrap();
        assert_eq!(
            fs::read_to_string(p.join("dst/f (copy).txt")).unwrap(),
            "new f"
        );
        assert!(p.join("dst/src (copy)/sub/b.txt").exists());
        let mut moved = vec![];
        with_ctx(|c| move_items(c, &srcs, &p.join("dst"), &mut moved, OnConflict::Skip)).unwrap();
        assert!(moved.is_empty() && p.join("f.txt").exists());
    }

    /// Replace sends old items to the trash: manual (`cargo test -- --ignored --test-threads=1`, with HOME /
    /// XDG_DATA_HOME pointing somewhere disposable) so a build never fills a real trash.
    #[test]
    #[ignore]
    fn replace_merges_folders_and_trashes_old_files() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        conflict_tree(p);
        let mut created = vec![];
        with_ctx(|c| {
            copy_items(
                c,
                &[p.join("src"), p.join("f.txt")],
                &p.join("dst"),
                &mut created,
                OnConflict::Replace,
            )
        })
        .unwrap();
        assert_eq!(
            fs::read_to_string(p.join("dst/src/a.txt")).unwrap(),
            "new a"
        );
        assert_eq!(
            fs::read_to_string(p.join("dst/src/keep.txt")).unwrap(),
            "mine"
        ); // merged, not wiped
        assert_eq!(
            fs::read_to_string(p.join("dst/src/sub/b.txt")).unwrap(),
            "new b"
        );
        assert_eq!(fs::read_to_string(p.join("dst/f.txt")).unwrap(), "new f");
        assert!(
            created.contains(&p.join("dst/src/sub/b.txt"))
                && created.contains(&p.join("dst/f.txt"))
        );

        // move with merge, then undo puts everything back (the emptied source folder too)
        let d2 = tempfile::tempdir().unwrap();
        let q = d2.path();
        conflict_tree(q);
        let mut moved = vec![];
        with_ctx(|c| {
            move_items(
                c,
                &[q.join("src")],
                &q.join("dst"),
                &mut moved,
                OnConflict::Replace,
            )
        })
        .unwrap();
        assert!(!q.join("src").exists());
        assert_eq!(
            fs::read_to_string(q.join("dst/src/a.txt")).unwrap(),
            "new a"
        );
        assert_eq!(
            fs::read_to_string(q.join("dst/src/keep.txt")).unwrap(),
            "mine"
        );
        let back = UndoRecord::MoveBack(moved.into_iter().map(|(f, t)| (t, f)).collect());
        with_ctx(|c| undo(&back, c)).unwrap();
        assert_eq!(fs::read_to_string(q.join("src/a.txt")).unwrap(), "new a");
        assert_eq!(
            fs::read_to_string(q.join("src/sub/b.txt")).unwrap(),
            "new b"
        );
    }

    /// `/p/x/x` (a file) replacing `/p/x` would trash the folder it lives in: refused.
    #[test]
    fn replace_never_trashes_the_folder_holding_the_source() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir_all(p.join("x")).unwrap();
        fs::write(p.join("x/x"), "inner").unwrap();
        let mut created = vec![];
        let r = with_ctx(|c| copy_items(c, &[p.join("x/x")], p, &mut created, OnConflict::Replace));
        assert!(r
            .unwrap_err()
            .contains("cannot replace the folder it is in"));
        assert_eq!(fs::read_to_string(p.join("x/x")).unwrap(), "inner");
        let mut moved = vec![];
        let r = with_ctx(|c| move_items(c, &[p.join("x/x")], p, &mut moved, OnConflict::Replace));
        assert!(r.is_err());
        assert_eq!(fs::read_to_string(p.join("x/x")).unwrap(), "inner");
        // the same through a link to the folder
        std::os::unix::fs::symlink(p, d.path().with_extension("lnk")).unwrap();
        let via = d.path().with_extension("lnk");
        let r =
            with_ctx(|c| copy_items(c, &[p.join("x/x")], &via, &mut created, OnConflict::Replace));
        assert!(r.is_err());
        assert_eq!(fs::read_to_string(p.join("x/x")).unwrap(), "inner");
        let _ = fs::remove_file(&via);
    }

    #[test]
    fn rename_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), "A").unwrap();
        fs::write(d.path().join("b"), "B").unwrap();
        let e = rename_noreplace(&d.path().join("a"), &d.path().join("b")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(d.path().join("b")).unwrap(), "B");
        rename_noreplace(&d.path().join("a"), &d.path().join("c")).unwrap();
        assert_eq!(fs::read_to_string(d.path().join("c")).unwrap(), "A");
    }

    #[test]
    fn copy_keeps_links_modes_times_and_odd_names() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        let outside = d.path().join("outside");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret"), b"s").unwrap();
        let odd = std::ffi::OsStr::from_bytes(b"star\xe8.txt");
        fs::write(src.join("sub").join(odd), b"latin2").unwrap();
        fs::write(src.join("run.sh"), b"#!/bin/sh").unwrap();
        fs::set_permissions(src.join("run.sh"), fs::Permissions::from_mode(0o750)).unwrap();
        std::os::unix::fs::symlink(&outside, src.join("link")).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        File::options()
            .write(true)
            .open(src.join("run.sh"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        fs::set_permissions(src.join("sub"), fs::Permissions::from_mode(0o555)).unwrap();

        let dst = d.path().join("dst");
        let done = with_ctx(|c| {
            copy_tree(&src, &dst, c).unwrap();
            c.p.items_done
        });
        assert_eq!(fs::read(dst.join("sub").join(odd)).unwrap(), b"latin2");
        // the link is copied as a link: nothing from outside is pulled in
        assert_eq!(fs::read_link(dst.join("link")).unwrap(), outside);
        assert!(fs::symlink_metadata(dst.join("link"))
            .unwrap()
            .file_type()
            .is_symlink());
        let m = fs::metadata(dst.join("run.sh")).unwrap();
        assert_eq!(m.permissions().mode() & 0o777, 0o750);
        assert_eq!(m.modified().unwrap(), old);
        assert_eq!(
            fs::metadata(dst.join("sub")).unwrap().permissions().mode() & 0o777,
            0o555
        );
        assert_eq!(done, 5); // src, sub, the odd file, run.sh, link
        fs::set_permissions(src.join("sub"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(dst.join("sub"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn copy_never_writes_through_a_planted_link() {
        // the destination name already exists as a symlink to somewhere else: refused,
        // and the place it points to is untouched
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.txt"), b"new").unwrap();
        fs::write(d.path().join("victim"), b"keep").unwrap();
        std::os::unix::fs::symlink(d.path().join("victim"), d.path().join("b.txt")).unwrap();
        assert!(
            with_ctx(|c| copy_tree(&d.path().join("a.txt"), &d.path().join("b.txt"), c)).is_err()
        );
        assert_eq!(fs::read(d.path().join("victim")).unwrap(), b"keep");
    }

    /// Read-only and unreadable folders inside are erased; a link inside is removed, never
    /// followed (the folder it points to keeps its files and its permissions).
    /// (Run as root, permission checks don't apply; the test is meaningful as a normal user.)
    #[test]
    fn forced_delete_handles_read_only_folders() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let outside = t.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), "x").unwrap();
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o555)).unwrap();
        let build = |top: &Path| {
            fs::create_dir_all(top.join("a/b")).unwrap();
            fs::create_dir_all(top.join("locked")).unwrap();
            fs::write(top.join("a/b/f.go"), "1").unwrap();
            fs::write(top.join("locked/secret"), "2").unwrap();
            std::os::unix::fs::symlink(&outside, top.join("a/link")).unwrap();
            for d in ["a/b", "a", ""] {
                fs::set_permissions(top.join(d), fs::Permissions::from_mode(0o555)).unwrap();
            }
            fs::set_permissions(top.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
        };
        let plain = t.path().join("plain");
        build(&plain);
        let privileged = fs::read_dir(plain.join("locked")).is_ok(); // root ignores modes
        let plain_fails = remove_all(&plain).is_err();
        let top = t.path().join("pkg@v1.2");
        build(&top);
        remove_all_forced(&top).unwrap();
        assert!(!top.exists());
        assert!(outside.join("keep").exists());
        assert_eq!(
            fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
            0o555
        );
        if !privileged {
            assert!(
                plain_fails,
                "the plain delete should have failed on read-only folders"
            );
            remove_all_forced(&plain).unwrap();
        }
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn delete_never_follows_links_out_of_the_folder() {
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep"), b"k").unwrap();
        let victim = d.path().join("dir");
        fs::create_dir_all(victim.join("sub")).unwrap();
        std::os::unix::fs::symlink(&outside, victim.join("sub/link")).unwrap();
        std::os::unix::fs::symlink(&outside, d.path().join("toplink")).unwrap();
        remove_all(&victim).unwrap();
        remove_all(&d.path().join("toplink")).unwrap(); // the link goes, its target stays
        assert!(!victim.exists());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"k");
    }

    /// Replace never merges into (or writes through) a symlink that stands where a folder
    /// was expected: the link itself is trashed, what it points to is untouched.
    #[test]
    #[ignore = "uses the real trash: run with XDG_DATA_HOME set (see README)"]
    fn replace_does_not_merge_through_a_link() {
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("a.txt"), b"keep").unwrap();
        fs::create_dir_all(d.path().join("src/conf")).unwrap();
        fs::write(d.path().join("src/conf/a.txt"), b"new").unwrap();
        fs::create_dir_all(d.path().join("dst")).unwrap();
        std::os::unix::fs::symlink(&outside, d.path().join("dst/conf")).unwrap();
        let mut created = vec![];
        with_ctx(|c| {
            replace_copy(
                &d.path().join("src/conf"),
                &d.path().join("dst/conf"),
                c,
                &mut created,
            )
        })
        .unwrap();
        assert_eq!(fs::read(outside.join("a.txt")).unwrap(), b"keep");
        assert!(!fs::symlink_metadata(d.path().join("dst/conf"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read(d.path().join("dst/conf/a.txt")).unwrap(), b"new");
    }

    #[test]
    #[ignore = "uses the real trash: run with XDG_DATA_HOME set (see README)"]
    fn replace_merges_folders_by_fd() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("src/x/deep")).unwrap();
        fs::write(d.path().join("src/x/deep/f"), b"new").unwrap();
        fs::write(d.path().join("src/x/only_src"), b"s").unwrap();
        fs::create_dir_all(d.path().join("dst/x/deep")).unwrap();
        fs::write(d.path().join("dst/x/deep/f"), b"old").unwrap();
        fs::write(d.path().join("dst/x/only_dst"), b"d").unwrap();
        let mut moved = vec![];
        with_ctx(|c| {
            replace_move(
                &d.path().join("src/x"),
                &d.path().join("dst/x"),
                c,
                &mut moved,
            )
        })
        .unwrap();
        assert_eq!(fs::read(d.path().join("dst/x/deep/f")).unwrap(), b"new");
        assert_eq!(fs::read(d.path().join("dst/x/only_src")).unwrap(), b"s");
        assert_eq!(fs::read(d.path().join("dst/x/only_dst")).unwrap(), b"d");
        assert!(
            !d.path().join("src/x").exists(),
            "emptied source folders are removed"
        );
        assert_eq!(moved.len(), 2);
    }

    /// Moving to another disk: if the copy fails because the name is taken, the item that
    /// was already there must survive (the rollback removes only what the copy made).
    #[test]
    fn cross_device_move_never_deletes_an_existing_target() {
        let a = tempfile::tempdir().unwrap();
        let Ok(b) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        let dev = |p: &Path| std::os::unix::fs::MetadataExt::dev(&fs::metadata(p).unwrap());
        if dev(a.path()) == dev(b.path()) {
            return; // no second file system here
        }
        fs::write(a.path().join("f"), b"moving").unwrap();
        fs::write(b.path().join("f"), b"precious").unwrap();
        let r = with_ctx(|c| move_one(c, &a.path().join("f"), &b.path().join("f")));
        assert!(r.is_err());
        assert_eq!(fs::read(b.path().join("f")).unwrap(), b"precious");
        assert_eq!(fs::read(a.path().join("f")).unwrap(), b"moving");
    }
}
