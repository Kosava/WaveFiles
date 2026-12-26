//! Recent: the files used lately, newest first, in date groups (Today, Yesterday, …).
//!
//! Three sources, merged: GTK's `~/.local/share/recently-used.xbel` (GNOME, Xfce, Cinnamon
//! and most GTK programs write it), KDE's `~/.local/share/RecentDocuments/*.desktop`, and
//! the files SlintCommander itself opened (`~/.local/share/slintcommander/recent.tsv`).
//! Like the Gallery, the tab's path is an empty folder in the cache (shown as `recent://`)
//! and every entry is named by its absolute path, so file operations work unchanged.
//! "Remove from Recent" never touches the file or the other programs' lists: it records the
//! removal in our own `recent-removed.tsv`, and a file used again later comes back.

use crate::{entry::FileEntry, loader::LoadEvent};
use std::{
    collections::HashMap,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

pub const URI: &str = "recent://";
pub const MAX_ITEMS: usize = 500;
/// own list: trimmed to this many lines when it grows past twice as many
const KEEP_OWN: usize = 1000;

fn cache_root() -> PathBuf {
    directories::ProjectDirs::from("", "", "slintcommander")
        .map(|d| d.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("slintcommander"))
}

/// The tab path that stands for Recent (created on demand, always empty).
pub fn root() -> PathBuf {
    let r = cache_root().join("recent");
    let _ = std::fs::create_dir_all(&r);
    r
}

pub fn is_root(p: &Path) -> bool {
    p == cache_root().join("recent")
}

fn data_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf())
}

fn own_file(name: &str) -> Option<PathBuf> {
    data_dir().map(|d| d.join("slintcommander").join(name))
}

// ───────────────────────── parsers ─────────────────────────

fn unescape_xml(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// `file:///home/a/x%20y.pdf` (or `file://localhost/…`) → the path, bytes kept as they are.
pub(crate) fn path_of_file_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None; // another host
    }
    let p = PathBuf::from(crate::trashbin::percent_decode_os(rest));
    (!p.as_os_str().as_bytes().contains(&0)).then_some(p)
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

/// The local files of a `recently-used.xbel`, each with the newest of its added / modified /
/// visited times (unix seconds).
pub(crate) fn parse_xbel(text: &str) -> Vec<(PathBuf, i64)> {
    let mut out = Vec::new();
    for chunk in text.split("<bookmark").skip(1) {
        let Some(end) = chunk.find('>') else { continue };
        let tag = format!(" {}", &chunk[..end]);
        let Some(href) = attr(&tag, "href") else {
            continue;
        };
        let Some(path) = path_of_file_uri(&unescape_xml(href)) else {
            continue;
        };
        let when = ["visited", "modified", "added"]
            .iter()
            .filter_map(|k| attr(&tag, k))
            .filter_map(|v| chrono::DateTime::parse_from_rfc3339(v.trim()).ok())
            .map(|t| t.timestamp())
            .max();
        if let Some(t) = when {
            out.push((path, t));
        }
    }
    out
}

/// The file a KDE `RecentDocuments/*.desktop` entry points at.
pub(crate) fn parse_kde_desktop(text: &str) -> Option<PathBuf> {
    let url = text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        matches!(k.trim(), "URL" | "URL[$e]").then(|| v.trim().to_owned())
    })?;
    if url.starts_with("file://") {
        path_of_file_uri(&url)
    } else if url.starts_with('/') {
        Some(PathBuf::from(url))
    } else {
        None
    }
}

/// Our own lists: `seconds<TAB>path`, with `%`, tab, newline and CR escaped in the path.
fn encode_path(p: &Path) -> String {
    let mut s = String::new();
    for &b in p.as_os_str().as_bytes() {
        match b {
            b'%' | b'\t' | b'\n' | b'\r' => s.push_str(&format!("%{b:02X}")),
            b if b < 0x80 => s.push(b as char),
            b => s.push_str(&format!("%{b:02X}")),
        }
    }
    s
}

pub(crate) fn parse_tsv(text: &str) -> Vec<(PathBuf, i64)> {
    text.lines()
        .filter_map(|l| {
            let (t, p) = l.split_once('\t')?;
            let t: i64 = t.trim().parse().ok()?;
            let p = PathBuf::from(crate::trashbin::percent_decode_os(p));
            p.is_absolute().then_some((p, t))
        })
        .collect()
}

// ───────────────────────── reading and writing ─────────────────────────

fn read_sources() -> Vec<(PathBuf, i64)> {
    let mut all = Vec::new();
    if let Some(d) = data_dir() {
        if let Ok(t) = std::fs::read_to_string(d.join("recently-used.xbel")) {
            all.extend(parse_xbel(&t));
        }
        if let Ok(rd) = std::fs::read_dir(d.join("RecentDocuments")) {
            for e in rd.flatten() {
                let Ok(text) = std::fs::read_to_string(e.path()) else {
                    continue;
                };
                let Some(p) = parse_kde_desktop(&text) else {
                    continue;
                };
                let when = e
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(secs)
                    .unwrap_or(0);
                all.push((p, when));
            }
        }
    }
    if let Some(t) = own_file("recent.tsv").and_then(|f| std::fs::read_to_string(f).ok()) {
        all.extend(parse_tsv(&t));
    }
    all
}

fn secs(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now() -> i64 {
    secs(std::time::SystemTime::now())
}

/// Merge `used` (newest time per file wins), drop what was removed since its last use,
/// newest first, at most `MAX_ITEMS`. Existence is checked by the caller.
pub(crate) fn merge(
    used: Vec<(PathBuf, i64)>,
    removed: Vec<(PathBuf, i64)>,
) -> Vec<(PathBuf, i64)> {
    let mut last: HashMap<PathBuf, i64> = HashMap::new();
    for (p, t) in used {
        let e = last.entry(p).or_insert(t);
        *e = (*e).max(t);
    }
    let mut gone: HashMap<PathBuf, i64> = HashMap::new();
    for (p, t) in removed {
        let e = gone.entry(p).or_insert(t);
        *e = (*e).max(t);
    }
    let mut v: Vec<(PathBuf, i64)> = last
        .into_iter()
        .filter(|(p, t)| gone.get(p).is_none_or(|g| g < t))
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

fn append(name: &str, paths: &[PathBuf]) -> std::io::Result<()> {
    let Some(f) = own_file(name) else {
        return Ok(());
    };
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let t = now();
    let mut text = String::new();
    for p in paths.iter().filter(|p| p.is_absolute()) {
        text.push_str(&format!("{t}\t{}\n", encode_path(p)));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&f)?
        .write_all(text.as_bytes())?;
    // keep the file small: newest KEEP_OWN lines once it doubled
    if let Ok(all) = std::fs::read_to_string(&f) {
        let lines: Vec<&str> = all.lines().collect();
        if lines.len() > 2 * KEEP_OWN {
            let keep = lines[lines.len() - KEEP_OWN..].join("\n") + "\n";
            let tmp = f.with_extension("tmp");
            std::fs::write(&tmp, keep)?;
            std::fs::rename(&tmp, &f)?;
        }
    }
    Ok(())
}

/// A file SlintCommander opened (with its default program, or Open with).
pub fn record(path: &Path) {
    let _ = append("recent.tsv", &[path.to_path_buf()]);
}

/// "Remove from Recent": the files stay where they are.
pub fn remove(paths: &[PathBuf]) -> std::io::Result<()> {
    append("recent-removed.tsv", paths)
}

/// The Recent view. Entries are named by their absolute path and dated when they were last used.
pub fn spawn<F>(gen: u64, sink: F) -> crate::loader::LoadHandle
where
    F: Fn(LoadEvent) + Send + 'static,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    std::thread::Builder::new()
        .name("fm-recent".into())
        .spawn(move || {
            let removed = own_file("recent-removed.tsv")
                .and_then(|f| std::fs::read_to_string(f).ok())
                .map(|t| parse_tsv(&t))
                .unwrap_or_default();
            let mut batch = Vec::new();
            for (p, when) in merge(read_sources(), removed) {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                if batch.len() >= MAX_ITEMS {
                    break;
                }
                let Ok(mut fe) = FileEntry::from_path(&p) else {
                    continue;
                }; // gone since
                fe.set_name(p.as_os_str());
                // the date shown, sorted and grouped by is when it was used
                fe.modified = Some(when);
                fe.created = None;
                batch.push(fe);
            }
            sink(LoadEvent::Batch {
                gen,
                entries: batch,
            });
            sink(LoadEvent::Done { gen, disk: None });
        })
        .expect("spawn recent thread");
    crate::loader::LoadHandle::new(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[test]
    fn reads_gtk_kde_and_own_lists() {
        let xbel = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks">
  <bookmark href="file:///home/a/Dokumenti/Ra%C4%8Dun%20&amp;%20ugovor.pdf" added="2026-12-01T10:00:00.123456Z" modified="2026-12-02T10:00:00Z" visited="2026-12-08T21:30:00Z">
    <info/>
  </bookmark>
  <bookmark href="https://example.com/x.pdf" added="2026-12-01T10:00:00Z" modified="2026-12-01T10:00:00Z" visited="2026-12-01T10:00:00Z"/>
  <bookmark href="file://localhost/tmp/b.txt" added="2026-11-01T10:00:00Z"/>
  <bookmark href="file:///tmp/broken" added="never"/>
</xbel>"#;
        let v = parse_xbel(xbel);
        assert_eq!(v.len(), 2);
        assert_eq!(
            v[0].0,
            PathBuf::from("/home/a/Dokumenti/Račun & ugovor.pdf")
        );
        assert_eq!(
            v[0].1,
            chrono::DateTime::parse_from_rfc3339("2026-12-08T21:30:00Z")
                .unwrap()
                .timestamp()
        );
        assert_eq!(v[1].0, PathBuf::from("/tmp/b.txt"));

        assert_eq!(
            parse_kde_desktop("[Desktop Entry]\nName=x\nURL[$e]=file:///home/a/x%20y.odt\n"),
            Some(PathBuf::from("/home/a/x y.odt"))
        );
        assert_eq!(
            parse_kde_desktop("[Desktop Entry]\nURL=smb://srv/x\n"),
            None
        );

        let odd = PathBuf::from(OsString::from_vec(b"/tmp/tab\there\nnew%\xff.txt".to_vec()));
        let line = format!("42\t{}\n", encode_path(&odd));
        assert_eq!(parse_tsv(&line), vec![(odd, 42)]);
    }

    #[test]
    fn newest_use_wins_and_removal_lasts_until_the_next_use() {
        let a = PathBuf::from("/a");
        let b = PathBuf::from("/b");
        let c = PathBuf::from("/c");
        let used = vec![
            (a.clone(), 10),
            (b.clone(), 30),
            (a.clone(), 50),
            (c.clone(), 20),
        ];
        // b removed after its last use: hidden; c removed before its last use: back again
        let removed = vec![(b.clone(), 40), (c.clone(), 5)];
        let m = merge(used, removed);
        assert_eq!(m, vec![(a, 50), (c, 20)]);
    }
}
