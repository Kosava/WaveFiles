//! Numbers for the Properties dialog: recursive size and counts, computed off the UI thread.

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Totals {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    /// space the files take on the disk (allocated blocks)
    pub disk_bytes: u64,
    /// incomplete due to a read error, entry limit or cancellation
    pub partial: bool,
    /// A single directory's largest immediate children by allocated file bytes.
    pub largest: Vec<(std::ffi::OsString, u64)>,
    pub direct_bytes: u64,
    pub other_bytes: u64,
}

/// Walk once, carrying the index of the immediate subfolder down the stack.
/// Symlinks count as entries and are never followed.
pub fn totals(roots: &[PathBuf], limit: u64, cancel: &AtomicBool) -> Totals {
    use std::os::unix::fs::MetadataExt;
    let mut t = Totals::default();
    let mut stack = Vec::new();
    let mut seen = 0;
    let visit = |p: PathBuf,
                 parent: Option<usize>,
                 root: bool,
                 t: &mut Totals,
                 stack: &mut Vec<(PathBuf, Option<usize>)>| {
        let Ok(m) = fs::symlink_metadata(&p) else {
            t.partial = true;
            return;
        };
        if m.is_dir() {
            t.dirs += 1;
            let bucket = if roots.len() == 1 && !root && parent.is_none() {
                t.largest
                    .push((p.file_name().unwrap_or_default().to_owned(), 0));
                Some(t.largest.len() - 1)
            } else {
                parent
            };
            stack.push((p, bucket));
        } else {
            t.files += 1;
            t.bytes = t.bytes.saturating_add(m.len());
            let bytes = m.blocks().saturating_mul(512);
            t.disk_bytes = t.disk_bytes.saturating_add(bytes);
            let total = match parent {
                Some(i) => &mut t.largest[i].1,
                None => &mut t.direct_bytes,
            };
            *total = total.saturating_add(bytes);
        }
    };
    for root in roots {
        if cancel.load(Ordering::Relaxed) {
            t.partial = true;
            return t;
        }
        visit(root.clone(), None, true, &mut t, &mut stack);
    }
    'walk: while let Some((dir, bucket)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            t.partial = true;
            break;
        }
        let Ok(rd) = fs::read_dir(dir) else {
            t.partial = true;
            continue;
        };
        for item in rd {
            if seen >= limit || cancel.load(Ordering::Relaxed) {
                t.partial = true;
                break 'walk;
            }
            seen += 1;
            let Ok(e) = item else {
                t.partial = true;
                continue;
            };
            visit(e.path(), bucket, false, &mut t, &mut stack);
        }
    }
    t.largest
        .sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (_, size) in t.largest.drain(5.min(t.largest.len())..) {
        t.other_bytes = t.other_bytes.saturating_add(size);
    }
    t
}

/// Stream a regular file from an open descriptor, rejecting a changed file.
pub fn sha256(path: &std::path::Path, stop: &AtomicBool) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::{
        io::{self, Read},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let mut file = fs::File::options()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)?;
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut read = 0u64;
    let mut input = (&mut file).take(before.len().saturating_add(1));
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        read += n as u64;
    }
    let stamp = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    if read != before.len() || stamp(&before) != stamp(&fs::symlink_metadata(path)?) {
        return Err(io::Error::other(crate::i18n::text(
            "File changed during calculation",
            "Fajl je promenjen tokom računanja",
        )));
    }
    Ok(format!("{:x}", digest.finalize()))
}

// ───────────────────────── permissions, the way Nemo / Dolphin show them ─────────────────────────

/// Access levels offered for a file (index = what the Permissions tab shows).
pub const FILE_ACCESS: [&str; 3] = ["None", "Read only", "Read and write"];
/// … and for a folder (r = list, x = enter / open files, w = create and delete).
pub const DIR_ACCESS: [&str; 4] = [
    "None",
    "List files only",
    "Access files",
    "Create and delete files",
];

/// The level of one class (`who`: 0 owner, 1 group, 2 others) in `mode`.
pub fn access_of(mode: u32, who: usize, is_dir: bool) -> usize {
    let bits = (mode >> (6 - 3 * who as u32)) & 0o7;
    let (r, w, x) = (bits & 4 != 0, bits & 2 != 0, bits & 1 != 0);
    if is_dir {
        match (r, w, x) {
            (_, true, _) => 3,
            (true, false, true) => 2,
            (true, false, false) => 1,
            _ => 0,
        }
    } else if w {
        2
    } else if r {
        1
    } else {
        0
    }
}

/// `mode` with one class set to `level`. A readable file keeps its execute bit (that is the
/// separate "Allow running as a program" switch); setuid / sticky and the other classes stay.
pub fn with_access(mode: u32, who: usize, is_dir: bool, level: usize) -> u32 {
    let shift = 6 - 3 * who as u32;
    let old = (mode >> shift) & 0o7;
    let bits = if is_dir {
        [0, 4, 5, 7][level.min(3)]
    } else {
        // "None" is no access at all; the other levels keep the execute bit
        if level == 0 {
            0
        } else {
            [0, 4, 6][level.min(2)] | (old & 1)
        }
    };
    (mode & !(0o7 << shift)) | (bits << shift)
}

/// Is the file runnable by its owner?
pub fn is_executable(mode: u32) -> bool {
    mode & 0o100 != 0
}

/// "Allow running as a program": execute for every class that may read the file.
pub fn with_exec(mode: u32, on: bool) -> u32 {
    if on {
        let mut m = mode | 0o100;
        for shift in [3, 0] {
            if mode & (4 << shift) != 0 {
                m |= 1 << shift;
            }
        }
        m
    } else {
        mode & !0o111
    }
}

/// chmod. Never through a symlink: the Permissions tab is not offered for links.
pub fn set_mode(path: &std::path::Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if fs::symlink_metadata(path)?.file_type().is_symlink() {
        return Err(std::io::Error::other(
            "this is a link: change the file it points to",
        ));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o7777))
}

/// The user this program runs as (the owner of our own `/proc/self`).
pub fn current_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata("/proc/self").ok().map(|m| m.uid())
}

/// Name for a uid / gid from `/etc/passwd` / `/etc/group`, else the number.
pub fn user_name(uid: u32) -> String {
    name_in("/etc/passwd", uid)
}

pub fn group_name(gid: u32) -> String {
    name_in("/etc/group", gid)
}

fn name_in(file: &str, id: u32) -> String {
    fs::read_to_string(file)
        .ok()
        .and_then(|t| name_in_text(&t, id))
        .unwrap_or_else(|| id.to_string())
}

pub(crate) fn name_in_text(text: &str, id: u32) -> Option<String> {
    text.lines().find_map(|l| {
        let mut f = l.split(':');
        let name = f.next()?;
        let _pw = f.next()?;
        (f.next()?.parse::<u32>().ok()? == id).then(|| name.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_levels_round_trip() {
        // file 0644: owner read+write, group and others read
        assert_eq!(
            (0..3)
                .map(|w| access_of(0o644, w, false))
                .collect::<Vec<_>>(),
            [2, 1, 1]
        );
        // others: none; the execute bit survives
        assert_eq!(with_access(0o755, 2, false, 0), 0o750);
        assert_eq!(with_access(0o4755, 1, false, 2), 0o4775);
        // folder 0755: owner create/delete, others access files
        assert_eq!(
            (0..3)
                .map(|w| access_of(0o755, w, true))
                .collect::<Vec<_>>(),
            [3, 2, 2]
        );
        assert_eq!(with_access(0o755, 2, true, 1), 0o754);
        assert_eq!(with_access(0o700, 1, true, 3), 0o770);
        for m in [0o600, 0o640, 0o664, 0o751, 0o1777] {
            for who in 0..3 {
                for dir in [false, true] {
                    let level = access_of(m, who, dir);
                    // choosing the level it already has changes nothing a reader would see
                    assert_eq!(access_of(with_access(m, who, dir, level), who, dir), level);
                }
            }
        }
        assert_eq!(with_exec(0o640, true), 0o750);
        assert_eq!(with_exec(0o755, false), 0o644);
        assert!(is_executable(0o700) && !is_executable(0o644));
        assert_eq!(
            name_in_text(
                "root:x:0:0::/root:/bin/bash\nalen:x:1000:1000::/home/alen:/bin/fish\n",
                1000
            )
            .as_deref(),
            Some("alen")
        );
        assert_eq!(name_in_text("garbage\n", 5), None);
    }

    #[test]
    fn set_mode_changes_files_not_links() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("f");
        fs::write(&f, "x").unwrap();
        set_mode(&f, 0o600).unwrap();
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let l = d.path().join("l");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        assert!(set_mode(&l, 0o777).is_err());
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn counts_files_dirs_and_bytes() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("a/b")).unwrap();
        fs::write(d.path().join("a/x"), "12345").unwrap();
        fs::write(d.path().join("a/b/y"), "123").unwrap();
        let no = AtomicBool::new(false);
        let t = totals(&[d.path().join("a")], 1000, &no);
        assert_eq!((t.files, t.dirs, t.bytes, t.partial), (2, 2, 8, false)); // dirs include "a" itself
        let t = totals(&[d.path().join("a")], 0, &no);
        assert!(t.partial);
        let yes = AtomicBool::new(true);
        assert!(totals(&[d.path().join("a")], 1000, &yes).partial);
    }
}

#[cfg(test)]
mod advanced_tests {
    use super::*;
    #[test]
    fn checksum_vectors() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a");
        let stop = AtomicBool::new(false);
        for (bytes, expected) in [
            (
                Vec::new(),
                "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            ),
            (
                vec![b'a'; 1_000_000],
                "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            ),
        ] {
            fs::write(&p, bytes).unwrap();
            assert_eq!(sha256(&p, &stop).unwrap(), expected);
        }
    }
    #[test]
    fn checksum_rejects_links_and_cancels() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a");
        fs::write(&p, "abc").unwrap();
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert!(sha256(&link, &AtomicBool::new(false)).is_err());
        assert_eq!(
            sha256(&p, &AtomicBool::new(true)).unwrap_err().kind(),
            std::io::ErrorKind::Interrupted
        );
    }
    #[test]
    fn nested_usage() {
        use std::os::unix::fs::MetadataExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        for i in 1..=7 {
            let sub = p.join(i.to_string()).join("inside");
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join("data"), vec![42; i * 65536]).unwrap();
        }
        fs::write(p.join("direct"), "x").unwrap();
        std::os::unix::fs::symlink(p, p.join("link")).unwrap();
        let t = totals(&[p.into()], 100, &AtomicBool::new(false));
        assert!(!t.partial);
        assert_eq!((t.files, t.dirs, t.largest.len()), (9, 15, 5));
        assert!(t.largest.windows(2).all(|pair| pair[0].1 >= pair[1].1));
        assert_eq!(
            t.direct_bytes,
            fs::metadata(p.join("direct")).unwrap().blocks() * 512
                + fs::symlink_metadata(p.join("link")).unwrap().blocks() * 512
        );
        assert_eq!(
            t.disk_bytes,
            t.direct_bytes + t.other_bytes + t.largest.iter().map(|x| x.1).sum::<u64>()
        );
    }
    #[test]
    fn limit_inside_one_folder() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..6 {
            fs::write(d.path().join(i.to_string()), "x").unwrap();
        }
        let t = totals(&[d.path().into()], 2, &AtomicBool::new(false));
        assert_eq!(t.files, 2);
        assert!(t.partial);
    }
}
