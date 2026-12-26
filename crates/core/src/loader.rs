//! Background directory reader. Streams entries in batches so that the first
//! rows show up immediately even for 100k-entry directories or slow mounts.

use crate::entry::FileEntry;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
};

#[derive(Debug, Clone, Copy)]
pub struct DiskSpace {
    pub free: u64,
    pub total: u64,
}

pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    let s = rustix::fs::statvfs(path).ok()?;
    let unit = if s.f_frsize != 0 {
        s.f_frsize
    } else {
        s.f_bsize
    };
    Some(DiskSpace {
        free: s.f_bavail.saturating_mul(unit),
        total: s.f_blocks.saturating_mul(unit),
    })
}

#[derive(Debug)]
pub enum LoadEvent {
    Batch { gen: u64, entries: Vec<FileEntry> },
    Done { gen: u64, disk: Option<DiskSpace> },
    Failed { gen: u64, message: String },
}

/// Dropping the handle cancels the load.
pub struct LoadHandle {
    cancel: Arc<AtomicBool>,
}

impl LoadHandle {
    pub(crate) fn new(cancel: Arc<AtomicBool>) -> Self {
        LoadHandle { cancel }
    }
}

impl Drop for LoadHandle {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

// A cancelled kernel read can still be waiting on a disconnected mount.
static ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}
const FIRST_BATCH: usize = 256;
const NEXT_BATCH: usize = 4096;

pub fn spawn<F>(dir: PathBuf, gen: u64, sink: F) -> LoadHandle
where
    F: Fn(LoadEvent) + Send + 'static,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let active = ACTIVE.fetch_add(1, Ordering::Relaxed);
    let slot = Slot;
    if active >= 16 {
        sink(LoadEvent::Failed {
            gen,
            message: "Too many pending directory reads. Retry when storage reconnects.".into(),
        });
        return LoadHandle { cancel };
    }
    thread::Builder::new()
        .name("fm-loader".into())
        .spawn(move || {
            let _slot = slot;
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) => {
                    sink(LoadEvent::Failed {
                        gen,
                        message: failure_text(&dir, &e),
                    });
                    return;
                }
            };
            let mut skipped = 0;
            let mut limit = FIRST_BATCH;
            let mut batch = Vec::with_capacity(limit);
            for item in rd {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(item) = item else {
                    skipped += 1;
                    continue;
                };
                if let Some(entry) = FileEntry::from_dir_entry(&item) {
                    batch.push(entry);
                } else {
                    skipped += 1;
                }
                if batch.len() >= limit {
                    sink(LoadEvent::Batch {
                        gen,
                        entries: std::mem::take(&mut batch),
                    });
                    limit = NEXT_BATCH;
                }
            }
            if flag.load(Ordering::Relaxed) {
                return;
            }
            if !batch.is_empty() {
                sink(LoadEvent::Batch {
                    gen,
                    entries: batch,
                });
            }
            if skipped > 0 {
                sink(LoadEvent::Failed {
                    gen,
                    message: format!(
                        "Incomplete listing: {skipped} unreadable entries. Refresh to retry."
                    ),
                });
                return;
            }
            // statvfs can block on a dead network mount — that is why it lives here.
            sink(LoadEvent::Done {
                gen,
                disk: disk_space(&dir),
            });
        })
        .expect("spawn loader thread");
    LoadHandle { cancel }
}

/// The message shown in place of a folder that can't be listed.
pub fn failure_text(dir: &Path, e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    let name = dir.file_name().map_or_else(
        || dir.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    match e.kind() {
        PermissionDenied => crate::local_format!(
            "You don't have permission to open “{name}”",
            "Nemaš dozvolu da otvoriš „{name}“"
        ),
        NotFound => crate::local_format!(
            "“{name}” does not exist (any more)",
            "„{name}“ više ne postoji"
        ),
        NotADirectory => crate::local_format!("“{name}” is not a folder", "„{name}“ nije folder"),
        _ => format!("{}: {e}", dir.display()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn failure_text_is_readable() {
        use std::io::{Error, ErrorKind};
        let d = std::path::Path::new("/srv/locked");
        assert_eq!(
            super::failure_text(d, &Error::from(ErrorKind::PermissionDenied)),
            "You don't have permission to open “locked”"
        );
        assert!(
            super::failure_text(d, &Error::from(ErrorKind::NotFound)).contains("does not exist")
        );
    }

    use super::*;
    use std::sync::mpsc;

    #[test]
    fn loads_everything_in_batches() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..600 {
            fs::write(dir.path().join(format!("f{i}.txt")), b"x").unwrap();
        }
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let _h = spawn(dir.path().to_path_buf(), 7, move |ev| {
            let _ = tx.lock().unwrap().send(ev);
        });
        let (mut n, mut batches) = (0, 0);
        loop {
            match rx.recv().unwrap() {
                LoadEvent::Batch { gen, entries } => {
                    assert_eq!(gen, 7);
                    n += entries.len();
                    batches += 1;
                }
                LoadEvent::Done { .. } => break,
                LoadEvent::Failed { message, .. } => panic!("{message}"),
            }
        }
        assert_eq!(n, 600);
        assert!(batches >= 2);
    }

    #[test]
    fn missing_dir_fails() {
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let _h = spawn(PathBuf::from("/definitely/not/here"), 1, move |ev| {
            let _ = tx.lock().unwrap().send(ev);
        });
        assert!(matches!(rx.recv().unwrap(), LoadEvent::Failed { .. }));
    }
}
