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
    _lock: File,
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
        Ok(Self { path, _lock: file })
    }
    pub(crate) fn finish(self) -> io::Result<()> {
        fs::remove_file(&self.path)?;
        File::open(self.path.parent().unwrap())?.sync_all()
    }
}
fn interrupted(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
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
            f.try_lock().is_ok() && p.exists()
        })
        .count()
}
pub fn notice() -> Option<String> {
    let dir = directory().ok()?;
    let count = interrupted(&dir);
    (count>0).then(||format!("{count} transfer(s) may have been interrupted. Check both locations before retrying. Remove reviewed reports from\n{}",dir.display()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_interrupted_transfers_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let start =
            || Report::create(d.path(), "Move", &["/a\nb".into()], Path::new("/dst")).unwrap();
        let job = start();
        assert_eq!(interrupted(d.path()), 0);
        job.finish().unwrap();
        assert_eq!(interrupted(d.path()), 0);
        let job = start();
        assert!(fs::read_to_string(&job.path).unwrap().contains(r"/a\nb"));
        drop(job);
        assert_eq!(interrupted(d.path()), 1);
        start().finish().unwrap();
        assert_eq!(interrupted(d.path()), 1);
    }
}
