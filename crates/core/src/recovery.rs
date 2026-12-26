//! Durable intent reports for UI transfer jobs. Reports are data, never replayed as commands.
use crate::jobs::Op;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

fn directory() -> io::Result<PathBuf> {
    let base =
        directories::BaseDirs::new().ok_or_else(|| io::Error::other("No user state directory"))?;
    Ok(base
        .state_dir()
        .unwrap_or(base.data_local_dir())
        .join("slintcommander/transfers"))
}
pub(crate) struct Report {
    path: PathBuf,
    lock: File,
}
// Close alone can leave the lock alive in a concurrently forked child.
impl Drop for Report {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}
impl Report {
    pub(crate) fn start(op: &Op) -> io::Result<Option<Self>> {
        let (action, srcs, dst) = match op {
            Op::Sync(plan) => {
                return Self::create(&directory()?, "Sync", plan.roots(), &plan.roots()[1])
                    .map(Some)
            }
            Op::Copy { srcs, dst, .. } => ("Copy", srcs, dst),
            Op::Move { srcs, dst, .. } => ("Move", srcs, dst),
            _ => return Ok(None),
        };
        Self::create(&directory()?, action, srcs, dst).map(Some)
    }
    fn create(dir: &Path, action: &str, srcs: &[PathBuf], dst: &Path) -> io::Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp = dir.join(format!("{}-{stamp}.tmp", std::process::id()));
        let path = temp.with_extension("txt");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        let write = || -> io::Result<()> {
            file.try_lock()?;
            let mut out = io::BufWriter::new(&file);
            writeln!(out,"{action} requested. Check both locations before retrying.\nDestination folder: {dst:?}")?;
            for p in srcs {
                writeln!(out, "Source: {p:?}")?;
            }
            out.flush()?;
            file.sync_all()?;
            fs::rename(&temp, &path)?;
            File::open(dir)?.sync_all()
        };
        if let Err(e) = write() {
            let _ = fs::remove_file(temp);
            return Err(e);
        }
        Ok(Self { path, lock: file })
    }
    pub(crate) fn finish(self) -> io::Result<()> {
        fs::remove_file(&self.path)?;
        File::open(self.path.parent().unwrap())?.sync_all()
    }
}
// Optional retention applies only to acknowledged, generated reports.
// Linux ctime reflects the rename to .seen even for very old reports.
fn clean_seen(dir: &Path, days: u32, now: i64) {
    use std::os::unix::fs::MetadataExt;
    if days == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let Some((pid, stamp)) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".seen"))
            .and_then(|n| n.split_once('-'))
        else {
            continue;
        };
        if pid.parse::<u32>().is_err() || stamp.len() != 19 || stamp.parse::<u64>().is_err() {
            continue;
        }
        let Ok(md) = e.metadata() else { continue };
        if md.is_file()
            && md.nlink() == 1
            && now.saturating_sub(md.ctime()) >= i64::from(days) * 86400
        {
            let _ = fs::remove_file(path);
        }
    }
}

fn interrupted(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| {
            let p = e.path();
            if !e.file_type().is_ok_and(|t| t.is_file()) || p.extension().is_none_or(|x| x != "txt")
            {
                return false;
            }
            let Ok(f) = File::open(&p) else { return false };
            if f.try_lock().is_err() {
                return false;
            }
            let present = p.exists();
            let _ = f.unlock();
            present
        })
        .map(|e| e.path())
        .collect()
}

#[derive(Clone)]
pub struct Notice(Vec<PathBuf>);

impl Notice {
    pub fn message(&self) -> String {
        let label = crate::i18n::text("Possibly interrupted transfers", "Mogući prekidi prenosa");
        let hint = crate::i18n::text(
            "Check both locations before retrying. Dismissing keeps the reports here as .seen files:",
            "Pre ponovnog pokušaja proveri obe lokacije. Izveštaji ostaju ovde sa nastavkom .seen:",
        );
        format!(
            "{label}: {}. {hint}\n{}",
            self.0.len(),
            self.0[0].parent().unwrap().display()
        )
    }

    // Only acknowledge the reports shown, never a transfer that stopped later.
    pub fn acknowledge(self) -> io::Result<()> {
        for path in self.0 {
            match crate::ops::rename_noreplace(&path, &path.with_extension("seen")) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                result => result?,
            }
        }
        Ok(())
    }
}

pub fn notice() -> Option<Notice> {
    let dir = directory().ok()?;
    if let Some(days) = std::env::var("WAVEFILES_SEEN_DAYS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        clean_seen(&dir, days, chrono::Utc::now().timestamp());
    }
    let paths = interrupted(&dir);
    (!paths.is_empty()).then_some(Notice(paths))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retention_is_opt_in_and_leaves_pending_reports_alone() {
        let d = tempfile::tempdir().unwrap();
        let seen = d.path().join("123-1797199495451229849.seen");
        let pending = seen.with_extension("txt");
        let other = d.path().join("notes.seen");
        for p in [&seen, &pending, &other] {
            fs::write(p, "data").unwrap();
        }
        let later = chrono::Utc::now().timestamp() + 86400 * 40;
        clean_seen(d.path(), 0, later);
        clean_seen(d.path(), 60, later);
        assert!(seen.exists());
        clean_seen(d.path(), 30, later);
        assert!(!seen.exists() && pending.exists() && other.exists());
    }
    #[test]
    fn dismissal_preserves_reports_and_excludes_new_interruptions() {
        let d = tempfile::tempdir().unwrap();
        let start = || Report::create(d.path(), "Copy", &[], Path::new("/dst")).unwrap();
        let first = start();
        let saved = first.path.with_extension("seen");
        let original = fs::read(&first.path).unwrap();
        drop(first);
        let active = start();
        let notice = Notice(interrupted(d.path()));
        let second = active.path.clone();
        drop(active);
        notice.clone().acknowledge().unwrap();
        notice.acknowledge().unwrap();
        assert_eq!(fs::read(saved).unwrap(), original);
        assert_eq!(interrupted(d.path()), vec![second]);
        Notice(interrupted(d.path())).acknowledge().unwrap();
        assert!(interrupted(d.path()).is_empty());
    }

    #[test]
    fn only_interrupted_transfers_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let start =
            || Report::create(d.path(), "Move", &["/a\nb".into()], Path::new("/dst")).unwrap();
        let job = start();
        assert_eq!(interrupted(d.path()).len(), 0);
        job.finish().unwrap();
        assert_eq!(interrupted(d.path()).len(), 0);
        let job = start();
        assert!(fs::read_to_string(&job.path).unwrap().contains(r"/a\nb"));
        drop(job);
        assert_eq!(interrupted(d.path()).len(), 1);
        start().finish().unwrap();
        assert_eq!(interrupted(d.path()).len(), 1);
    }
}
