use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    /// socket, fifo, device node, broken symlink …
    Other,
}

/// One row of a directory listing. Kept small: 100k of these must be cheap.
/// The full path is *not* stored — use `dir.join(&entry.name)`.
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    pub name_lower: String,
    pub kind: EntryKind,
    pub is_symlink: bool,
    pub size: u64,
    /// unix seconds
    pub modified: Option<i64>,
    pub mode: u32,
    /// The real name when it is not valid UTF-8 (old Windows disks, some ZIPs). `name` then
    /// shows the bad bytes as `\xFF` — unique and readable — and paths are built from this.
    pub raw: Option<Box<OsStr>>,
    /// unix seconds the item appeared here (birth time; `None` where the file system does
    /// not record it). An extracted folder or a download keeps the *old* modified date of
    /// its contents, but its birth time is when it arrived.
    pub created: Option<i64>,
}

/// `(shown name, real name if it differs)`: invalid UTF-8 bytes become `\xHH`.
pub fn display_name(os: &OsStr) -> (String, Option<Box<OsStr>>) {
    if let Some(s) = os.to_str() {
        return (s.to_owned(), None);
    }
    let mut out = String::with_capacity(os.len() + 8);
    for chunk in os.as_bytes().utf8_chunks() {
        out.push_str(chunk.valid());
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02X}"));
        }
    }
    (out, Some(os.into()))
}

fn unix_secs(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    }
}

impl FileEntry {
    /// Rename the entry (search and Gallery name entries by a relative / absolute path).
    pub fn set_name(&mut self, os: &OsStr) {
        let (name, raw) = display_name(os);
        self.name_lower = name.to_lowercase();
        self.name = name;
        self.raw = raw;
    }

    /// The name as the file system knows it (what a path must be built from).
    pub fn os_name(&self) -> &OsStr {
        self.raw
            .as_deref()
            .unwrap_or_else(|| OsStr::new(&self.name))
    }

    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
    }

    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }

    /// Lower-case extension without dot (`None` for dotfiles / no extension).
    pub fn extension(&self) -> Option<&str> {
        match self.name_lower.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext),
            _ => None,
        }
    }

    pub fn from_dir_entry(de: &fs::DirEntry) -> Option<Self> {
        let md = de.metadata().ok()?;
        let mut e = Self::from_metadata(String::new(), &md, || fs::metadata(de.path()));
        e.set_name(&de.file_name());
        Some(e)
    }

    pub fn from_path(path: &Path) -> io::Result<Self> {
        let md = fs::symlink_metadata(path)?;
        let mut e = Self::from_metadata(String::new(), &md, || fs::metadata(path));
        e.set_name(path.file_name().unwrap_or(path.as_os_str()));
        Ok(e)
    }

    fn from_metadata(
        name: String,
        lmd: &fs::Metadata,
        follow: impl FnOnce() -> io::Result<fs::Metadata>,
    ) -> Self {
        let is_symlink = lmd.file_type().is_symlink();
        let (md, broken) = if is_symlink {
            match follow() {
                Ok(m) => (m, false),
                Err(_) => (lmd.clone(), true),
            }
        } else {
            (lmd.clone(), false)
        };
        let kind = if broken {
            EntryKind::Other
        } else if md.is_dir() {
            EntryKind::Dir
        } else if md.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        FileEntry {
            name_lower: name.to_lowercase(),
            name,
            kind,
            is_symlink,
            size: if kind == EntryKind::File { md.len() } else { 0 },
            modified: md.modified().ok().map(unix_secs),
            mode: md.permissions().mode(),
            raw: None,
            // the link's own birth for a symlink: when the link was made
            created: lmd.created().ok().map(unix_secs),
        }
    }

    /// The newest of "modified" and "arrived here": what "Today / Yesterday …" groups by,
    /// so a just-extracted archive or a fresh download with an old date counts as today.
    pub fn activity(&self) -> Option<i64> {
        match (self.modified, self.created) {
            (Some(m), Some(c)) => Some(m.max(c)),
            (m, c) => m.or(c),
        }
    }

    /// "Folder", "PNG file", "File" …
    pub fn type_label(&self) -> String {
        match self.kind {
            EntryKind::Dir => "Folder".into(),
            EntryKind::Other => crate::i18n::text("Special", "Poseban fajl").into(),
            EntryKind::File => match self.extension() {
                Some(ext) => crate::local_format!("{} file", "{} fajl", ext.to_uppercase()),
                None => crate::i18n::text("File", "Fajl").into(),
            },
        }
    }

    /// `rwxr-xr-x`
    pub fn perms_string(&self) -> String {
        perms_string(self.mode)
    }
}

pub fn perms_string(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for (shift, _) in [(6, 'u'), (3, 'g'), (0, 'o')] {
        let bits = (mode >> shift) & 0o7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// Open `path` for reading only if it is a regular file (symlinks to one are fine).
/// A plain `File::open` of a FIFO waits until something writes to it — forever, freezing
/// whatever thread asked (a named pipe called `song.txt` or `x.jpg` is enough). Opening
/// with O_NONBLOCK never waits, and anything but a regular file is then refused.
pub fn open_regular(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)?;
    if f.metadata()?.is_file() {
        Ok(f)
    } else {
        Err(std::io::Error::other("not a regular file"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_regular_refuses_a_fifo_without_waiting() {
        let d = tempfile::tempdir().unwrap();
        let fifo = d.path().join("song.txt");
        rustix::fs::mknodat(
            rustix::fs::CWD,
            &fifo,
            rustix::fs::FileType::Fifo,
            rustix::fs::Mode::from_raw_mode(0o644),
            0,
        )
        .unwrap();
        assert!(super::open_regular(&fifo).is_err()); // returns at once instead of hanging
        assert!(super::open_regular(d.path()).is_err());
        let f = d.path().join("a.txt");
        std::fs::write(&f, b"hi").unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut super::open_regular(&f).unwrap(), &mut s).unwrap();
        assert_eq!(s, "hi");
    }

    use super::*;

    #[test]
    fn perms() {
        assert_eq!(perms_string(0o755), "rwxr-xr-x");
        assert_eq!(perms_string(0o640), "rw-r-----");
    }

    #[test]
    fn extension_rules() {
        let mk = |n: &str| FileEntry {
            name: n.into(),
            name_lower: n.to_lowercase(),
            kind: EntryKind::File,
            is_symlink: false,
            size: 0,
            modified: None,
            mode: 0o644,
            raw: None,
            created: None,
        };
        assert_eq!(mk("a.TXT").extension(), Some("txt"));
        assert_eq!(mk(".bashrc").extension(), None);
        assert_eq!(mk("noext").extension(), None);
        assert_eq!(mk("a.tar.gz").extension(), Some("gz"));
    }

    #[test]
    fn birth_time_counts_as_activity() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("old.txt");
        fs::write(&p, b"x").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let e = FileEntry::from_path(&p).unwrap();
        assert_eq!(e.modified, Some(1_000_000_000));
        if let Some(c) = e.created {
            // the file system records births: it arrived now, not in 2001
            assert!(c > 1_700_000_000);
            assert_eq!(e.activity(), Some(c));
        } else {
            assert_eq!(e.activity(), e.modified);
        }
    }

    #[test]
    fn non_utf8_names_keep_their_bytes() {
        let d = tempfile::tempdir().unwrap();
        let a = OsStr::from_bytes(b"bad\xffname.txt");
        let b = OsStr::from_bytes(b"bad\xfename.txt");
        fs::write(d.path().join(a), b"A").unwrap();
        fs::write(d.path().join(b), b"B").unwrap();
        let mut got: Vec<FileEntry> = fs::read_dir(d.path())
            .unwrap()
            .filter_map(|e| FileEntry::from_dir_entry(&e.unwrap()))
            .collect();
        got.sort_by(|x, y| x.name.cmp(&y.name));
        // distinct, readable names …
        assert_eq!(got[0].name, "bad\\xFEname.txt");
        assert_eq!(got[1].name, "bad\\xFFname.txt");
        assert_eq!(got[1].extension(), Some("txt"));
        // … and the real bytes for paths
        assert_eq!(fs::read(d.path().join(got[0].os_name())).unwrap(), b"B");
        assert_eq!(fs::read(d.path().join(got[1].os_name())).unwrap(), b"A");
        let e = FileEntry::from_path(&d.path().join(a)).unwrap();
        assert_eq!(e.os_name(), a);
        assert!(FileEntry::from_path(&d.path().join(a))
            .unwrap()
            .raw
            .is_some());
        assert!(FileEntry::from_path(d.path()).unwrap().raw.is_none());
    }
}
