//! Private plocate database for Home. All work runs on the search worker.
use super::*;
use std::{
    io::{self, BufRead, BufReader},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    process::{Child, Command, ExitStatus, Stdio},
    time::Instant,
};

pub(crate) fn database() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.cache_dir().join("slintcommander/home.plocate"))
}

fn wait(child: &mut Child, stop: &AtomicBool, timeout: Duration) -> io::Result<ExitStatus> {
    let now = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if stop.load(Ordering::Relaxed) || now.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::Interrupted.into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn build(root: &Path, db: &Path, stop: &AtomicBool) -> io::Result<()> {
    let parent = db.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    // updatedb normally requires the system plocate group. This database stays
    // inside a 0700 staging directory until its mode is restricted to 0600.
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let file = temp.path().join("index");
    let mut child = Command::new("updatedb")
        .args([
            "--config-file",
            "/dev/null",
            "--require-visibility",
            "no",
            // Home itself can be a bind mount or a Btrfs subvolume.
            "--prune-bind-mounts",
            "no",
            "--prunefs",
            "proc sysfs devtmpfs cifs nfs nfs4 sshfs fuse.sshfs fuse.gvfsd-fuse",
        ])
        .arg("-U")
        .arg(root)
        .arg("-o")
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if !wait(&mut child, stop, Duration::from_secs(300))?.success() || stop.load(Ordering::Relaxed)
    {
        return Err(io::Error::other("updatedb"));
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
    fs::rename(file, db)
}

fn literal(query: &Query) -> Option<&str> {
    query
        .words
        .iter()
        .flat_map(|s| s.split(['*', '?', '[', ']', '\\']))
        .filter(|s| !s.is_empty())
        .max_by_key(|s| s.len())
}

// Reject stale paths through a directory that has since become a symlink.
fn candidate(root: &Path, path: &Path, hidden: bool, q: &Query) -> Option<FileEntry> {
    use std::path::Component;
    let rel = path.strip_prefix(root).ok()?;
    if rel.as_os_str().is_empty()
        || rel.components().any(|c| {
            !matches!(c, Component::Normal(_))
                || (!hidden && c.as_os_str().as_bytes().starts_with(b"."))
        })
    {
        return None;
    }
    let mut parent = path.parent()?;
    while parent != root {
        if skip_dir(parent) || !fs::symlink_metadata(parent).ok()?.is_dir() {
            return None;
        }
        parent = parent.parent()?;
    }
    let md = fs::symlink_metadata(path).ok()?;
    if md.is_dir() && skip_dir(path)
        || !q.name_matches(&path.file_name()?.to_string_lossy(), md.is_dir())
        || !q.meta_matches(&md)
    {
        return None;
    }
    let mut entry = FileEntry::from_path(path).ok()?;
    entry.set_name(rel.as_os_str());
    Some(entry)
}

fn lookup(
    root: &Path,
    db: &Path,
    q: &Query,
    hidden: bool,
    stop: &AtomicBool,
) -> io::Result<Vec<FileEntry>> {
    let term = literal(q).ok_or(io::ErrorKind::InvalidInput)?;
    let mut child = Command::new("plocate")
        .arg("-d")
        .arg(db)
        .args(["-0", "-i", "-b", "--", term])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    thread::scope(|scope| {
        let reader = scope.spawn(move || -> io::Result<Vec<FileEntry>> {
            let mut out = Vec::new();
            for line in BufReader::new(stdout).split(0) {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let line = line?;
                let path = Path::new(std::ffi::OsStr::from_bytes(&line));
                if let Some(entry) = candidate(root, path, hidden, q) {
                    out.push(entry);
                    if out.len() >= MAX_RESULTS {
                        break;
                    }
                }
            }
            Ok(out)
        });
        let status = wait(&mut child, stop, Duration::from_secs(60))?;
        let entries = reader
            .join()
            .map_err(|_| io::Error::other("plocate reader"))??;
        // plocate exits with 1 both for no matches and for an unreadable database.
        if status.success()
            || entries.len() == MAX_RESULTS
            || (status.code() == Some(1) && stderr.read(&mut [0])? == 0)
        {
            Ok(entries)
        } else {
            Err(io::Error::other("plocate"))
        }
    })
}

pub(super) fn search(
    root: &Path,
    q: &Query,
    hidden: bool,
    refresh: bool,
    stop: &AtomicBool,
) -> io::Result<Vec<FileEntry>> {
    if q.text.is_some() || literal(q).is_none() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let db = database().ok_or(io::ErrorKind::NotFound)?;
    if refresh || !db.is_file() {
        build(root, &db, stop)?;
    }
    lookup(root, &db, q, hidden, stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidates() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        let q = Query::parse("*.txt size:>1").unwrap();
        fs::create_dir(p.join(".dir")).unwrap();
        let f = p.join(".dir/Test.TXT");
        fs::write(&f, "abc").unwrap();
        assert!(candidate(p, &f, false, &q).is_none());
        assert_eq!(candidate(p, &f, true, &q).unwrap().name, ".dir/Test.TXT");
        std::os::unix::fs::symlink(p.join(".dir"), p.join("link")).unwrap();
        assert!(candidate(p, &p.join("link/Test.TXT"), true, &q).is_none());
        assert!(candidate(p, &p.join("../a"), true, &q).is_none());
        assert!(candidate(p, Path::new("/other/file.txt"), true, &q).is_none());
        fs::remove_file(&f).unwrap();
        assert!(candidate(p, &f, true, &q).is_none());
    }
    #[test]
    fn private_index() {
        if !["updatedb", "plocate"]
            .iter()
            .all(|s| Command::new(s).arg("--version").output().is_ok())
        {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("home");
        let db = d.path().join("db");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("Moj\nIzveštaj.PDF"), "a").unwrap();
        let stop = AtomicBool::new(false);
        build(&root, &db, &stop).unwrap();
        assert_eq!(
            fs::metadata(&db).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let query = |s| {
            lookup(&root, &db, &Query::parse(s).unwrap(), false, &stop)
                .unwrap()
                .len()
        };
        assert_eq!(query("moj ext:pdf"), 1);
        fs::write(root.join("novi.txt"), "b").unwrap();
        assert_eq!(query("novi"), 0);
        build(&root, &db, &stop).unwrap();
        assert_eq!(query("novi"), 1);
        assert_eq!(query("nepostojeci"), 0);
    }
    #[test]
    fn cancelled_refresh_preserves_previous_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("db");
        fs::write(&db, b"previous").unwrap();
        let root = dir.path().join("home");
        fs::create_dir(&root).unwrap();
        let stopped = AtomicBool::new(true);
        assert!(build(&root, &db, &stopped).is_err());
        assert_eq!(fs::read(&db).unwrap(), b"previous");
    }

    #[test]
    fn content_search_uses_current_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("sample.txt"), "hello").unwrap();
        let mut query = Query::parse("sample text:hello").unwrap();
        query.index_refresh = Some(false);
        let (tx, rx) = std::sync::mpsc::channel();
        let _handle = super::super::spawn(dir.path().into(), query, false, 42, move |event| {
            let _ = tx.send(event);
        });
        match rx.recv_timeout(Duration::from_secs(4)).unwrap() {
            LoadEvent::Batch { gen, entries } => {
                assert_eq!(gen, 42);
                assert_eq!(entries[0].name, "sample.txt");
            }
            _ => panic!("missing live result"),
        }
    }

    #[test]
    fn wildcard_fragments() {
        assert_eq!(
            literal(&Query::parse("*.pdf test?račun").unwrap()),
            Some("račun")
        );
        assert_eq!(literal(&Query::parse("type:file").unwrap()), None);
    }
}
