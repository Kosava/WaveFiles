//! Archives opened like folders (Enter on `a.zip`, `b.tar.gz`, `c.7z` …), as in Total Commander.
//!
//! The archive is unpacked once into the cache and shown from there, read-only:
//!
//! ```text
//! ~/.cache/slintcommander/archives/<key>/source    the archive's real path
//!                                       /content/  what it holds (files 0444, folders 0555)
//! ```
//! `<key>` comes from the archive's path, size and modification time, so opening it again is
//! instant and a changed archive is unpacked anew. Copying out of it (F5, drag, Ctrl+C) is
//! ordinary copying. Explicit edits rebuild supported archives outside this cache.
//!
//! Before unpacking, the archive's listing is checked: no absolute names, no `..`, and no more
//! than [`MAX_TOTAL`] bytes (or the free space) — a malicious archive can neither write outside
//! its folder nor fill the disk. Tools, in order: `bsdtar` (libarchive: every format), `7z`/`7zz`,
//! then `unzip` for zip-like and GNU `tar` for tar files.

use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

mod edit;
pub use edit::{edit, Change, Update};
/// Biggest unpacked size opened as a folder; bigger archives are for Extract.
pub const MAX_TOTAL: u64 = 8 << 30;

pub fn cache_root() -> PathBuf {
    directories::BaseDirs::new()
        .map(|b| b.cache_dir().to_path_buf())
        .unwrap_or_else(std::env::temp_dir)
        .join("slintcommander/archives")
}

/// Opened as a folder by Enter (not every name `is_archive_name` knows: a lone `.gz` is one
/// file, an `.iso` / `.deb` / `.rpm` is better left to its own tools).
pub fn is_browsable(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    [
        ".zip", ".jar", ".cbz", ".7z", ".rar", ".cbr", ".tar", ".tgz", ".tbz", ".tbz2", ".txz",
        ".tzst",
    ]
    .iter()
    .any(|e| l.ends_with(e) && l.len() > e.len())
        || [
            ".tar.gz",
            ".tar.bz2",
            ".tar.xz",
            ".tar.zst",
            ".tar.lz",
            ".tar.lzma",
        ]
        .iter()
        .any(|e| l.ends_with(e) && l.len() > e.len())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Bsdtar,
    SevenZip(&'static str),
    Unzip,
    GnuTar,
}

fn pick_tool(name: &str, has: &dyn Fn(&str) -> bool) -> Option<Tool> {
    let l = name.to_ascii_lowercase();
    let zipish = [".zip", ".jar", ".cbz"].iter().any(|e| l.ends_with(e));
    let tarish = l.contains(".tar")
        || [".tgz", ".tbz", ".tbz2", ".txz", ".tzst"]
            .iter()
            .any(|e| l.ends_with(e));
    if has("bsdtar") {
        return Some(Tool::Bsdtar);
    }
    for z in ["7z", "7zz"] {
        if has(z) {
            return Some(Tool::SevenZip(z));
        }
    }
    if zipish && has("unzip") {
        return Some(Tool::Unzip);
    }
    if tarish && has("tar") {
        return Some(Tool::GnuTar);
    }
    None
}

fn run(prog: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    run_limited(prog, args, std::time::Duration::from_secs(120), 32 << 20)
}

fn run_limited(
    prog: &str,
    args: &[&std::ffi::OsStr],
    timeout: std::time::Duration,
    limit: u64,
) -> Result<String, String> {
    use std::{
        io::Read,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{prog}: {e}"))?;
    let deadline = Instant::now() + timeout;
    let (tx, rx) = mpsc::channel();
    let pipes: [Box<dyn Read + Send>; 2] = [
        Box::new(child.stdout.take().unwrap()),
        Box::new(child.stderr.take().unwrap()),
    ];
    for (i, pipe) in pipes.into_iter().enumerate() {
        let tx = tx.clone();
        thread::spawn(move || {
            let mut bytes = Vec::new();
            let status = pipe.take(limit + 1).read_to_end(&mut bytes);
            let _ = tx.send((i, status.map(|_| bytes)));
        });
    }
    drop(tx);
    let mut data = [Vec::new(), Vec::new()];
    let result = (|| {
        for _ in 0..2 {
            let (i, bytes) = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| format!("{prog}: timed out"))?;
            data[i] = bytes.map_err(|e| e.to_string())?;
            if data[i].len() as u64 > limit {
                return Err(format!("{prog}: archive listing too large"));
            }
        }
        loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                return Ok(status);
            }
            if Instant::now() >= deadline {
                return Err(format!("{prog}: timed out"));
            }
            thread::sleep(Duration::from_millis(10));
        }
    })();
    let status = match result {
        Ok(s) => s,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    if !status.success() {
        let msg = String::from_utf8_lossy(&data[1]);
        let line = msg
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed");
        return Err(format!("{prog}: {}", line.trim()));
    }
    Ok(String::from_utf8_lossy(&data[0]).into_owned())
}

#[test]
fn bounded_archive_process() {
    use std::{ffi::OsStr, time::Duration};
    assert!(
        run_limited("sleep", &[OsStr::new("2")], Duration::from_millis(50), 1024)
            .unwrap_err()
            .contains("timed out")
    );
    assert!(
        run_limited("printf", &[OsStr::new("hello")], Duration::from_secs(2), 3)
            .unwrap_err()
            .contains("too large")
    );
    assert_eq!(run("printf", &[OsStr::new("ok")]).unwrap(), "ok");
}

/// The archive's members as the tool lists them.
pub(crate) struct Listing {
    pub(crate) names: Vec<String>,
    /// members that are symbolic or hard links (by name)
    pub(crate) links: Vec<String>,
    pub(crate) total: u64,
    /// what tar hard links point at (`x link to ../../etc/shadow`)
    pub(crate) link_targets: Vec<String>,
}

/// Member names, which of them are links, and the total unpacked size.
fn listing(tool: Tool, a: &Path) -> Result<Listing, String> {
    let a = a.as_os_str();
    match tool {
        Tool::Bsdtar | Tool::GnuTar => {
            let prog = if tool == Tool::Bsdtar {
                "bsdtar"
            } else {
                "tar"
            };
            let short = run(prog, &["-tf".as_ref(), a])?;
            let long = run(prog, &["-tvf".as_ref(), a])?;
            Ok(parse_tar_listing(&short, &long, tool == Tool::Bsdtar))
        }
        Tool::Unzip => {
            let short = run("unzip", &["-Z1".as_ref(), a])?;
            let long = run("unzip", &["-Z".as_ref(), a])?;
            let sizes = run("unzip", &["-l".as_ref(), a])?;
            Ok(parse_zip_listing(&short, &long, &sizes))
        }
        Tool::SevenZip(z) => Ok(parse_7z_listing(&run(
            z,
            &["l".as_ref(), "-slt".as_ref(), "-ba".as_ref(), a],
        )?)),
    }
}

/// `tar -tf` names + `tar -tvf` lines (same order). In the long form
/// `-rw-r--r--  0 u g  1234 Jan  1 00:00 n` (bsdtar) / `-rw-r--r-- u/g 1234 2026-… n` (GNU),
/// a type letter `l` is a symbolic link and `h` a hard link.
pub(crate) fn parse_tar_listing(short: &str, long: &str, bsd: bool) -> Listing {
    let names: Vec<String> = short.lines().map(str::to_owned).collect();
    let col = if bsd { 4 } else { 2 };
    let long: Vec<&str> = long.lines().collect();
    let total = long
        .iter()
        .filter_map(|l| l.split_whitespace().nth(col)?.parse::<u64>().ok())
        .fold(0u64, u64::saturating_add);
    let links = if long.len() == names.len() {
        names
            .iter()
            .zip(&long)
            .filter(|(_, l)| l.starts_with(['l', 'h']))
            .map(|(n, _)| n.clone())
            .collect()
    } else {
        // cannot pair them up: every member that looks like "x -> y" / "x link to y" counts as a link
        long.iter()
            .filter_map(|l| l.split_once(" -> ").or_else(|| l.split_once(" link to ")))
            .filter_map(|(left, _)| names.iter().find(|n| left.ends_with(n.as_str())).cloned())
            .collect()
    };
    let link_targets = long
        .iter()
        .filter_map(|l| l.split_once(" link to ").map(|(_, t)| t.to_owned()))
        .collect();
    Listing {
        names,
        links,
        total,
        link_targets,
    }
}

/// `unzip -Z1` names, `unzip -Z` (zipinfo) lines and `unzip -l` (total in the last line).
pub(crate) fn parse_zip_listing(short: &str, long: &str, sizes: &str) -> Listing {
    let names: Vec<String> = short.lines().map(str::to_owned).collect();
    // zipinfo lines start with the Unix mode when the archive stored one: `lrwxrwxrwx …`
    let modes: Vec<&str> = long
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|m| {
            m.len() == 10
                && m.starts_with(['-', 'd', 'l', '?', 'b', 'c', 'p', 's'])
                && m[1..].chars().all(|c| "-rwxsStT".contains(c))
        })
        .collect();
    let links = if modes.len() == names.len() {
        names
            .iter()
            .zip(&modes)
            .filter(|(_, m)| m.starts_with('l'))
            .map(|(n, _)| n.clone())
            .collect()
    } else {
        Vec::new()
    };
    let total = sizes
        .lines()
        .rev()
        .find_map(|l| l.split_whitespace().next()?.parse::<u64>().ok())
        .unwrap_or(0);
    Listing {
        names,
        links,
        total,
        link_targets: Vec::new(),
    }
}

/// `7z l -slt -ba`: `Path = …`, `Size = …`, `Symbolic Link = …`, `Attributes = …` blocks.
pub(crate) fn parse_7z_listing(out: &str) -> Listing {
    let mut l = Listing {
        names: Vec::new(),
        links: Vec::new(),
        total: 0,
        link_targets: Vec::new(),
    };
    for line in out.lines() {
        if let Some(n) = line.strip_prefix("Path = ") {
            l.names.push(n.to_owned());
        } else if let Some(s) = line.strip_prefix("Size = ") {
            l.total = l.total.saturating_add(s.trim().parse::<u64>().unwrap_or(0));
        } else if let Some(t) = line.strip_prefix("Symbolic Link = ") {
            if !t.trim().is_empty() {
                l.links.extend(l.names.last().cloned());
            }
        } else if let Some(attr) = line.strip_prefix("Attributes = ") {
            if attr.contains(" l") || attr.contains("-l") {
                l.links.extend(l.names.last().cloned());
            }
        }
    }
    l
}

fn clean_member(n: &str) -> &str {
    let n = n.trim_end_matches('/');
    n.strip_prefix("./").unwrap_or(n)
}

/// A member that lies *inside* a member which is a link: unpacking it could write wherever
/// the link points (outside the folder), so such an archive is not opened.
pub fn writes_through_link(names: &[String], links: &[String]) -> Option<String> {
    let links: Vec<&str> = links
        .iter()
        .map(|l| clean_member(l))
        .filter(|l| !l.is_empty())
        .collect();
    names.iter().find_map(|n| {
        let n = clean_member(n);
        links
            .iter()
            .any(|l| n.len() > l.len() && n.starts_with(l) && n.as_bytes()[l.len()] == b'/')
            .then(|| n.to_owned())
    })
}

/// A member name that would land outside the extraction folder.
pub fn unsafe_name(name: &str) -> bool {
    let p = Path::new(name);
    p.is_absolute()
        || name.starts_with('\\')
        || name.contains(":\\")
        || p.components().any(|c| matches!(c, Component::ParentDir))
        || name.split('\\').any(|c| c == "..")
}

fn unpack(tool: Tool, a: &Path, dir: &Path) -> Result<(), String> {
    let (a, d) = (a.as_os_str(), dir.as_os_str());
    match tool {
        // no -P: absolute names and `..` are refused by bsdtar itself as well
        Tool::Bsdtar => run(
            "bsdtar",
            &[
                "-xf".as_ref(),
                a,
                "-C".as_ref(),
                d,
                "--no-same-owner".as_ref(),
            ],
        ),
        Tool::GnuTar => run(
            "tar",
            &[
                "-xf".as_ref(),
                a,
                "-C".as_ref(),
                d,
                "--no-same-owner".as_ref(),
            ],
        ),
        Tool::Unzip => run(
            "unzip",
            &["-qq".as_ref(), "-o".as_ref(), a, "-d".as_ref(), d],
        ),
        Tool::SevenZip(z) => {
            let mut o = std::ffi::OsString::from("-o");
            o.push(d);
            run(z, &["x".as_ref(), "-y".as_ref(), "-bd".as_ref(), &o, a])
        }
    }
    .map(|_| ())
}

fn key(a: &Path, md: &fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    let mut h = DefaultHasher::new();
    a.hash(&mut h);
    md.dev().hash(&mut h);
    md.ino().hash(&mut h);
    md.len().hash(&mut h);
    md.mtime().hash(&mut h);
    md.mtime_nsec().hash(&mut h);
    format!("{:016x}", h.finish())
}

fn set_tree_mode(p: &Path, writable: bool) {
    let Ok(md) = fs::symlink_metadata(p) else {
        return;
    };
    if md.file_type().is_symlink() {
        return;
    }
    if md.is_dir() {
        // a folder must be writable while its entries are changed or removed
        if writable {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
        }
        if let Ok(rd) = fs::read_dir(p) {
            for e in rd.flatten() {
                set_tree_mode(&e.path(), writable);
            }
        }
        if !writable {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o555));
        }
    } else {
        let exec = md.permissions().mode() & 0o111;
        let mode = if writable {
            0o644 | exec
        } else {
            0o444 | (exec & 0o555)
        };
        let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
    }
}

/// Remove a cached tree (it is read-only: permissions first).
fn remove_tree(p: &Path) {
    set_tree_mode(p, true);
    let _ = fs::remove_dir_all(p);
}

/// Unpack (or reuse) `archive` under `root`; returns the folder to show. Blocking.
pub fn open_in(root: &Path, archive: &Path, has: &dyn Fn(&str) -> bool) -> Result<PathBuf, String> {
    let archive = archive
        .canonicalize()
        .map_err(|e| format!("{}: {e}", archive.display()))?;
    let md = fs::metadata(&archive).map_err(|e| e.to_string())?;
    let base = root.join(key(&archive, &md));
    let content = base.join("content");
    if base.join("ready").exists() && content.is_dir() {
        return Ok(content);
    }
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tool = pick_tool(&name, has).ok_or(crate::i18n::text(
        "No tool to read this archive: install libarchive (bsdtar), 7zip or unzip",
        "Za čitanje ove arhive instaliraj libarchive (bsdtar), 7zip ili unzip",
    ))?;
    let Listing {
        names,
        links,
        total,
        link_targets,
    } = listing(tool, &archive)?;
    // a hard link to a file outside the archive would make that file reachable (and writable)
    if let Some(bad) = link_targets.iter().find(|t| unsafe_name(t)) {
        return Err(format!(
            "Not opened: it links to a file outside the archive ({bad})"
        ));
    }
    if let Some(bad) = names.iter().find(|n| unsafe_name(n)) {
        return Err(format!(
            "Not opened: the archive contains a dangerous path “{bad}”"
        ));
    }
    if let Some(bad) = writes_through_link(&names, &links) {
        return Err(format!(
            "Not opened: “{bad}” would be unpacked through a link (a dangerous archive)"
        ));
    }
    if total > MAX_TOTAL {
        return Err(format!(
            "This archive unpacks to {} — too big to browse. Use Extract instead.",
            crate::fmt::format_size(total)
        ));
    }
    remove_tree(&base);
    fs::create_dir_all(&content).map_err(|e| e.to_string())?;
    fs::set_permissions(&base, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    if let Ok(free) = rustix_free(&content) {
        if total > free {
            remove_tree(&base);
            return Err(crate::i18n::text(
                "Not enough free space in the cache to open this archive",
                "Nema dovoljno prostora u kešu za otvaranje arhive",
            )
            .into());
        }
    }
    {
        use std::os::unix::ffi::OsStrExt;
        fs::write(base.join("source"), archive.as_os_str().as_bytes())
            .map_err(|e| e.to_string())?;
    }
    if let Err(e) = unpack(tool, &archive, &content) {
        remove_tree(&base);
        return Err(
            if e.to_lowercase().contains("password") || e.to_lowercase().contains("encrypt") {
                "This archive is password protected: use Extract or your archive manager".into()
            } else {
                e
            },
        );
    }
    set_tree_mode(&content, false);
    fs::write(base.join("ready"), "").map_err(|e| e.to_string())?;
    Ok(content)
}

fn rustix_free(p: &Path) -> std::io::Result<u64> {
    let s = rustix::fs::statvfs(p)?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}

pub fn open(archive: &Path) -> Result<PathBuf, String> {
    open_in(&cache_root(), archive, &crate::tools::on_path)
}

/// For a path inside an opened archive: (the archive file, the `content` folder).
pub fn source_of(path: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = cache_root();
    let rest = path.strip_prefix(&root).ok()?;
    let mut comps = rest.components();
    let key = comps.next()?;
    if comps.next()?.as_os_str() != "content" {
        return None;
    }
    let base = root.join(key);
    let src = fs::read(base.join("source")).ok()?;
    let src = PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(src));
    Some((src, base.join("content")))
}

pub fn is_inside(path: &Path) -> bool {
    path.starts_with(cache_root())
}

/// Forget archives opened more than a day ago (called once at start, on a worker; a day so
/// that a second window still browsing one keeps it).
pub fn clean_cache() {
    let day = std::time::Duration::from_secs(24 * 3600);
    if let Ok(rd) = fs::read_dir(cache_root()) {
        for e in rd.flatten() {
            let old = fs::metadata(e.path().join("ready"))
                .and_then(|m| m.modified())
                .map(|t| t.elapsed().map(|a| a > day).unwrap_or(false))
                .unwrap_or(true);
            if old {
                remove_tree(&e.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_kinds() {
        assert!(is_browsable("a.zip") && is_browsable("B.TAR.GZ") && is_browsable("x.7z"));
        assert!(!is_browsable("notes.gz") && !is_browsable(".zip") && !is_browsable("disk.iso"));
        assert!(
            unsafe_name("../etc/passwd") && unsafe_name("/etc/passwd") && unsafe_name("a/../../b")
        );
        assert!(unsafe_name("..\\..\\win.ini") && unsafe_name("C:\\x"));
        assert!(!unsafe_name("a/b/c.txt") && !unsafe_name("..hidden/x") && !unsafe_name("a..b"));
        let has = |t: &str| t == "unzip" || t == "tar";
        assert_eq!(pick_tool("a.zip", &has), Some(Tool::Unzip));
        assert_eq!(pick_tool("a.tar.xz", &has), Some(Tool::GnuTar));
        assert_eq!(pick_tool("a.7z", &has), None);
        assert_eq!(pick_tool("a.7z", &|t| t == "bsdtar"), Some(Tool::Bsdtar));
    }

    fn zip_dir(src: &Path, out: &Path) -> bool {
        Command::new("zip")
            .arg("-qr")
            .arg(out)
            .arg(".")
            .current_dir(src)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[test]
    fn open_zip_and_tar_read_only_and_reused() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("src");
        fs::create_dir_all(src.join("docs")).unwrap();
        fs::write(src.join("docs/a.txt"), "hello").unwrap();
        fs::write(src.join("b.txt"), "b").unwrap();
        let root = d.path().join("cache");
        let has = |t: &str| crate::tools::on_path(t) && (t == "unzip" || t == "tar");

        let zip = d.path().join("pack.zip");
        if zip_dir(&src, &zip) && has("unzip") {
            let c = open_in(&root, &zip, &has).unwrap();
            assert_eq!(fs::read_to_string(c.join("docs/a.txt")).unwrap(), "hello");
            // (checked by mode bits: tests may run as root, which ignores them)
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&c), 0o555);
            assert_eq!(mode(&c.join("docs/a.txt")) & 0o222, 0);
            assert_eq!(open_in(&root, &zip, &has).unwrap(), c); // cached
            let marker = c.parent().unwrap().join("ready");
            assert!(marker.exists());
        }

        let tgz = d.path().join("pack.tar.gz");
        let ok = Command::new("tar")
            .arg("-czf")
            .arg(&tgz)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            let c = open_in(&root, &tgz, &has).unwrap();
            assert_eq!(fs::read_to_string(c.join("b.txt")).unwrap(), "b");
        }
        // the whole cache can be removed again
        for e in fs::read_dir(&root).unwrap().flatten() {
            remove_tree(&e.path());
        }
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn dangerous_archive_is_refused() {
        let d = tempfile::tempdir().unwrap();
        if !crate::tools::on_path("tar") {
            return;
        }
        let t = d.path().join("evil.tar");
        // a hand-made tar whose only member is "../evil.txt" (tar tools would strip the "..")
        let mut hdr = [0u8; 512];
        let name = b"../evil.txt";
        hdr[..name.len()].copy_from_slice(name);
        hdr[100..107].copy_from_slice(b"0000644");
        hdr[108..115].copy_from_slice(b"0000000");
        hdr[116..123].copy_from_slice(b"0000000");
        hdr[124..135].copy_from_slice(b"00000000002");
        hdr[136..147].copy_from_slice(b"00000000000");
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        hdr[148..156].copy_from_slice(b"        ");
        let sum: u32 = hdr.iter().map(|b| *b as u32).sum();
        hdr[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        let mut data = hdr.to_vec();
        let mut body = [0u8; 512];
        body[..2].copy_from_slice(b"x\n");
        data.extend_from_slice(&body);
        data.extend_from_slice(&[0u8; 1024]);
        fs::write(&t, data).unwrap();
        let has = |t: &str| t == "tar";
        let e = open_in(&d.path().join("cache"), &t, &has).unwrap_err();
        assert!(e.contains("dangerous"), "{e}");
    }

    #[test]
    fn members_inside_links_are_caught() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            writes_through_link(&v(&["x", "x/.bashrc"]), &v(&["x"])).as_deref(),
            Some("x/.bashrc")
        );
        assert_eq!(
            writes_through_link(&v(&["./a/l", "./a/l/b"]), &v(&["./a/l"])).as_deref(),
            Some("a/l/b")
        );
        assert!(writes_through_link(&v(&["x", "xy/z", "x"]), &v(&["x"])).is_none());
    }

    #[test]
    fn tar_hard_links_are_seen() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let short = "a.txt\nh\n";
        let gnu = "-rw-r--r-- u/g 5 2026-01-01 00:00 a.txt\nhrw-r--r-- u/g 0 2026-01-01 00:00 h link to ../../etc/shadow\n";
        let l = parse_tar_listing(short, gnu, false);
        assert_eq!(l.links, ["h"]);
        assert_eq!(l.link_targets, ["../../etc/shadow"]);
        assert!(unsafe_name(&l.link_targets[0]));
        assert_eq!(l.total, 5);
        let bsd = "-rw-r--r--  0 u g  5 Jan  1 00:00 a.txt\nhrw-r--r--  0 u g  0 Jan  1 00:00 h link to a.txt\n";
        let l = parse_tar_listing(short, bsd, true);
        assert_eq!(l.link_targets, ["a.txt"]);
        assert!(!unsafe_name("a.txt"));
        assert!(writes_through_link(&v(&["d/", "d/f"]), &v(&[])).is_none());
    }

    /// A real tar: link `x -> <outside>` then member `x/evil.txt`. Refused before unpacking,
    /// and nothing appears outside.
    #[test]
    fn tar_writing_through_a_link_is_refused() {
        if !crate::tools::on_path("tar") || !crate::tools::on_path("python3") {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let t = d.path().join("evil.tar");
        let script = format!(
            "import tarfile,io\nt=tarfile.open({:?},'w')\ni=tarfile.TarInfo('x');i.type=tarfile.SYMTYPE;i.linkname={:?};t.addfile(i)\nb=b'pwned'\ni=tarfile.TarInfo('x/evil.txt');i.size=len(b);t.addfile(i,io.BytesIO(b))\nt.close()",
            t.to_string_lossy(),
            outside.to_string_lossy()
        );
        if !Command::new("python3")
            .arg("-c")
            .arg(&script)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return;
        }
        let has = |x: &str| x == "tar";
        let e = open_in(&d.path().join("cache"), &t, &has).unwrap_err();
        assert!(e.contains("through a link"), "{e}");
        assert!(!outside.join("evil.txt").exists());
    }

    #[test]
    fn zip_writing_through_a_link_is_refused() {
        if !crate::tools::on_path("unzip") || !crate::tools::on_path("python3") {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let z = d.path().join("evil.zip");
        let script = format!(
            "import zipfile\nz=zipfile.ZipFile({:?},'w')\ni=zipfile.ZipInfo('x');i.create_system=3;i.external_attr=(0o120777<<16);z.writestr(i,{:?})\nz.writestr('x/evil.txt','pwned')\nz.close()",
            z.to_string_lossy(),
            outside.to_string_lossy()
        );
        if !Command::new("python3")
            .arg("-c")
            .arg(&script)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return;
        }
        let has = |x: &str| x == "unzip";
        let e = open_in(&d.path().join("cache"), &z, &has).unwrap_err();
        assert!(e.contains("through a link"), "{e}");
        assert!(!outside.join("evil.txt").exists());
    }
}
