//! The Trash as a place: browse `~/.local/share/Trash/files`, restore items to where they
//! came from, delete them for good, empty it.
//!
//! An entry `N` of `Trash/files` is described by `Trash/info/N.trashinfo` (its original path
//! and deletion date); the `trash` crate's list identifies every item by that info file.

use std::path::{Path, PathBuf};

/// The home trash (`$XDG_DATA_HOME/Trash`).
pub fn home_trash() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    data.join("Trash")
}

/// The folder whose contents are shown as "Trash".
pub fn files_dir() -> PathBuf {
    home_trash().join("files")
}

/// The Trash view itself (the home trash's `files`, where the items of every trash are listed).
pub fn is_root(path: &Path) -> bool {
    path == files_dir()
}

/// `files` folders of every trash: the home trash first, then the `.Trash-$UID` /
/// `.Trash/$UID` of mounted drives (where Delete on those drives puts things).
/// Cached; [`refresh_trashes`] reads the mount table again.
pub fn all_files_dirs() -> Vec<PathBuf> {
    let cached = TRASHES.lock().map(|g| g.clone()).unwrap_or_default();
    match cached {
        // (the home trash moves only when XDG_DATA_HOME changes — in tests)
        Some(v) if v.first() == Some(&files_dir()) => v,
        _ => refresh_trashes(),
    }
}

static TRASHES: std::sync::Mutex<Option<Vec<PathBuf>>> = std::sync::Mutex::new(None);

pub fn refresh_trashes() -> Vec<PathBuf> {
    // Changing XDG_DATA_HOME alone still includes the user's mounted drives.
    // The loader thread and empty() must use the same temporary fixture.
    #[cfg(test)]
    if let Some(files) = tests::TEST_FILES.lock().unwrap().clone() {
        return vec![files];
    }
    let home = files_dir();
    let mut v = vec![home.clone()];
    if let Ok(set) = trash::os_limited::trash_folders() {
        let mut others: Vec<PathBuf> = set
            .into_iter()
            .map(|t| t.join("files"))
            .filter(|f| *f != home)
            .collect();
        others.sort();
        v.extend(others);
    }
    if let Ok(mut g) = TRASHES.lock() {
        *g = Some(v.clone());
    }
    v
}

/// The `files` folder of the trash that `path` is in.
pub fn files_dir_of(path: &Path) -> Option<PathBuf> {
    let home = files_dir();
    if path.starts_with(&home) {
        return Some(home);
    }
    all_files_dirs().into_iter().find(|d| path.starts_with(d))
}

/// `path` is an item directly inside a trash (only those can be restored / purged).
pub fn is_top_item(path: &Path) -> bool {
    path.parent()
        .is_some_and(|p| files_dir_of(p).as_deref() == Some(p))
}

/// Inside any trash (the home one or a drive's).
pub fn is_inside(path: &Path) -> bool {
    files_dir_of(path).is_some()
}

fn info_file(trash: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut n = name.to_os_string();
    n.push(".trashinfo");
    trash.join("info").join(n)
}

/// The info file of a top item of any trash.
fn info_of(item: &Path) -> Option<PathBuf> {
    let trash = item.parent()?.parent()?;
    Some(info_file(trash, item.file_name()?))
}

/// The trash crate's items for entries of the trash folders (in that order; unknown ones skipped).
fn items_for(paths: &[PathBuf]) -> Result<Vec<trash::TrashItem>, String> {
    let all = trash::os_limited::list().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for p in paths {
        let Some(id) = info_of(p) else { continue };
        if let Some(it) = all.iter().find(|i| Path::new(&i.id) == id) {
            out.push(it.clone());
        }
    }
    Ok(out)
}

/// Where an entry of the trash folder came from, read from its info file.
pub fn original_path(entry: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(info_of(entry)?).ok()?;
    let raw = text.lines().find_map(|l| l.strip_prefix("Path="))?;
    let p = PathBuf::from(percent_decode_os(raw.trim()));
    if p.is_absolute() {
        return Some(p);
    }
    // a drive's trash stores paths relative to the drive: `.Trash-1000` or `.Trash/1000`
    let trash = entry.parent()?.parent()?;
    let top = if trash.file_name()?.to_string_lossy().starts_with(".Trash-") {
        trash.parent()?
    } else {
        trash.parent()?.parent()?
    };
    Some(top.join(p))
}

/// `%FF` bytes stay bytes: an original path that is not UTF-8 is restored to the same place.
pub(crate) fn percent_decode_os(s: &str) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    std::ffi::OsString::from_vec(percent_decode_bytes(s))
}

#[cfg(test)]
fn percent_decode(s: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(s)).into_owned()
}

fn percent_decode_bytes(s: &str) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // bytes, never string slices: a broken "%" before a multi-byte letter must not panic
        if b[i] == b'%' {
            if let (Some(h), Some(l)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            ) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Put items back where they were. Items whose old place is taken stay in the trash
/// and are named in the error.
pub fn restore(paths: &[PathBuf]) -> Result<usize, String> {
    let items = items_for(paths)?;
    if items.is_empty() {
        return Err(crate::i18n::text(
            "These items are not in the trash any more",
            "Ove stavke više nisu u kanti",
        )
        .into());
    }
    let mut done = 0;
    let mut blocked = Vec::new();
    for it in items {
        let orig = it.original_path();
        if std::fs::symlink_metadata(&orig).is_ok() {
            blocked.push(orig.display().to_string());
            continue;
        }
        if let Some(parent) = orig.parent() {
            let _ = std::fs::create_dir_all(parent); // its folder may be gone too
        }
        trash::os_limited::restore_all([it]).map_err(|e| e.to_string())?;
        done += 1;
    }
    if blocked.is_empty() {
        Ok(done)
    } else {
        Err(format!(
            "Restored {done}. Something with the same name is already at:\n{}",
            blocked.join("\n")
        ))
    }
}

/// Delete items of the trash for good (files and their info). Everything that can go goes;
/// read-only folders inside are no obstacle; what is left is named in the error.
pub fn purge(paths: &[PathBuf]) -> Result<usize, String> {
    let mut done = 0;
    let mut failed = Vec::new();
    for p in paths {
        if !is_top_item(p) {
            continue;
        }
        match erase(p) {
            Ok(()) => done += 1,
            Err(e) => failed.push(format!("{}: {e}", p.display())),
        }
    }
    report(done, failed)
}

/// One top item and its info file. An item without info (left over by a crash or another
/// program) is erased too, and so is an info file whose item is already gone.
fn erase(item: &Path) -> std::io::Result<()> {
    match crate::ops::remove_all_forced(item) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    if let Some(info) = info_of(item) {
        match std::fs::remove_file(&info) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

fn report(done: usize, failed: Vec<String>) -> Result<usize, String> {
    if failed.is_empty() {
        return Ok(done);
    }
    let more = failed.len().saturating_sub(5);
    let mut msg = format!(
        "Deleted {done}. Could not delete {}:\n{}",
        failed.len(),
        failed[..failed.len().min(5)].join("\n")
    );
    if more > 0 {
        msg.push_str(&format!("\n… and {more} more"));
    }
    Err(msg)
}

/// Every item of a trash folder, as paths.
fn items_in(files: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(files)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// Empty every trash the system knows of (home and mounted drives): every item, with or
/// without an info file, and info files left without an item.
pub fn empty() -> Result<usize, String> {
    let mut done = 0;
    let mut failed = Vec::new();
    for files in refresh_trashes() {
        for item in items_in(&files) {
            match erase(&item) {
                Ok(()) => done += 1,
                Err(e) => failed.push(format!("{}: {e}", item.display())),
            }
        }
        let Some(trash) = files.parent() else {
            continue;
        };
        // stray info files (their item was deleted by hand) and KDE's size cache
        for info in items_in(&trash.join("info")) {
            let Some(stem) = info
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".trashinfo"))
            else {
                continue;
            };
            if std::fs::symlink_metadata(files.join(stem)).is_err() {
                let _ = std::fs::remove_file(&info);
            }
        }
        let _ = std::fs::remove_file(trash.join("directorysizes"));
    }
    report(done, failed)
}

/// `trash:///sub/` for a folder of the trash (what the address bar shows).
pub fn uri_of(path: &Path) -> Option<String> {
    let rest = path.strip_prefix(files_dir()).ok()?;
    let mut s = String::from("trash:///");
    for c in rest.components() {
        s.push_str(&c.as_os_str().to_string_lossy());
        s.push('/');
    }
    Some(s)
}

/// The trash folder for a typed `trash:///…` (or `trash:`).
pub fn path_of_uri(text: &str) -> Option<PathBuf> {
    let rest = text.strip_prefix("trash:")?;
    Some(files_dir().join(rest.trim_matches('/')))
}

/// Items in all trashes.
pub fn count() -> usize {
    all_files_dirs()
        .iter()
        .map(|d| std::fs::read_dir(d).map(|d| d.count()).unwrap_or(0))
        .sum()
}

/// The Trash view: the items of every trash. Items of the home trash keep their plain
/// names (so paths are `files_dir()/name` as before); items of a drive's trash are named by
/// their absolute path (`files_dir().join(abs)` is `abs`), like the pictures of the Gallery.
pub fn spawn<F>(gen: u64, sink: F) -> crate::loader::LoadHandle
where
    F: Fn(crate::loader::LoadEvent) + Send + 'static,
{
    use crate::loader::LoadEvent;
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::Builder::new()
        .name("fm-trash".into())
        .spawn(move || {
            let home = files_dir();
            let mut batch = Vec::new();
            for files in refresh_trashes() {
                for item in items_in(&files) {
                    if flag.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    let Ok(mut fe) = crate::entry::FileEntry::from_path(&item) else {
                        continue;
                    };
                    if files != home {
                        let own = fe.name_lower.clone();
                        fe.set_name(item.as_os_str());
                        fe.name_lower = own; // sorted and filtered by its own name
                    }
                    batch.push(fe);
                }
            }
            sink(LoadEvent::Batch {
                gen,
                entries: batch,
            });
            sink(LoadEvent::Done { gen, disk: None });
        })
        .expect("spawn trash thread");
    crate::loader::LoadHandle::new(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) static TEST_FILES: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

    struct TestTrash(Option<std::ffi::OsString>);
    impl TestTrash {
        fn new(home: &tempfile::TempDir) -> Self {
            let previous = std::env::var_os("XDG_DATA_HOME");
            let data = home.path().join("data");
            *TEST_FILES.lock().unwrap() = Some(data.join("Trash/files"));
            std::env::set_var("XDG_DATA_HOME", data);
            Self(previous)
        }
    }
    impl Drop for TestTrash {
        fn drop(&mut self) {
            if let Some(old) = &self.0 {
                std::env::set_var("XDG_DATA_HOME", old);
            } else {
                std::env::remove_var("XDG_DATA_HOME");
            }
            *TEST_FILES.lock().unwrap() = None;
        }
    }

    #[test]
    fn info_paths_decode() {
        assert_eq!(
            percent_decode("/home/a/Moje%20slike/%C4%8Ca%C5%A1a.png"),
            "/home/a/Moje slike/Čaša.png"
        );
        assert_eq!(percent_decode("/x/100%"), "/x/100%");
        assert_eq!(percent_decode("/x/%zz"), "/x/%zz");
        // a broken escape before a multi-byte letter used to panic (slicing inside "Č")
        assert_eq!(percent_decode("/x/%aČ"), "/x/%aČ");
        assert_eq!(percent_decode("%"), "%");
        assert_eq!(percent_decode("%4"), "%4");
    }

    /// Round trip through a temporary home trash. Manual (`cargo test -- --ignored --test-threads=1`): it changes
    /// XDG_DATA_HOME for the whole test process, and the trash crate also looks at the trash
    /// folders of every mounted drive, which a test must never touch on a user's machine.
    #[test]
    #[ignore]
    fn trash_restore_purge() {
        let home = tempfile::tempdir().unwrap();
        // the trash crate and home_trash() both follow XDG_DATA_HOME
        let _trash = TestTrash::new(&home);
        let work = home.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let a = work.join("a b.txt");
        let c = work.join("c.txt");
        std::fs::write(&a, "1").unwrap();
        std::fs::write(&c, "2").unwrap();
        if trash::delete_all([&a, &c]).is_err() {
            return; // no usable trash in this environment
        }
        assert_eq!(count(), 2);
        let in_trash = files_dir().join("a b.txt");
        assert!(is_top_item(&in_trash));
        assert_eq!(original_path(&in_trash).as_deref(), Some(a.as_path()));
        assert_eq!(restore(std::slice::from_ref(&in_trash)).unwrap(), 1);
        assert!(a.exists());
        // the name is taken now: a second trashed "a b.txt" can't come back over it
        trash::delete(&a).unwrap();
        std::fs::write(&a, "new").unwrap();
        assert!(restore(&[files_dir().join("a b.txt")]).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new");
        assert_eq!(
            purge(&[files_dir().join("c.txt"), files_dir().join("a b.txt")]).unwrap(),
            2
        );
        assert_eq!(count(), 0);
    }

    /// Empty takes what the trash crate's list skips: items without (valid) info files,
    /// read-only folders, hidden items; stray info files go too. Manual, like the test above.
    #[test]
    #[ignore]
    fn empty_takes_everything() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let _trash = TestTrash::new(&home);
        let work = home.path().join("work");
        std::fs::create_dir_all(work.join(".hidden")).unwrap();
        std::fs::create_dir_all(work.join("gomod/sub")).unwrap();
        std::fs::write(work.join("gomod/sub/x.go"), "1").unwrap();
        if trash::delete_all([work.join(".hidden"), work.join("gomod")]).is_err() {
            return;
        }
        let files = files_dir();
        for d in ["gomod/sub", "gomod"] {
            std::fs::set_permissions(files.join(d), std::fs::Permissions::from_mode(0o555))
                .unwrap();
        }
        std::fs::write(files.join("orphan"), "no info").unwrap();
        std::fs::write(
            home_trash().join("info/gone.trashinfo"),
            "[Trash Info]\nPath=/x/gone\n",
        )
        .unwrap();
        std::fs::write(home_trash().join("info/broken.trashinfo"), "garbage").unwrap();
        std::fs::write(files.join("broken"), "bad info").unwrap();
        assert_eq!(count(), 4);
        // Trash view lists hidden items even with hidden files off
        let mut tab = crate::tab::Tab::new(files.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        tab.begin_load(move |_, ev| tx.send(ev).unwrap());
        while let Ok(ev) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
            let done = matches!(ev, crate::loader::LoadEvent::Done { .. });
            tab.apply(ev);
            if done {
                break;
            }
        }
        assert!(!tab.show_hidden);
        assert_eq!(tab.item_count(), 4);
        assert_eq!(empty().unwrap(), 4);
        assert_eq!(count(), 0);
        assert_eq!(
            std::fs::read_dir(home_trash().join("info"))
                .unwrap()
                .count(),
            0
        );
    }
}
