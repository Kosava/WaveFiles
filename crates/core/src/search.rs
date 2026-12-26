//! Find files below a folder (Ctrl+Shift+F), shown as an ordinary listing of the tab.
//!
//! Each result is a `FileEntry` whose *name is its path relative to the searched folder*
//! (`Documents/2026/racun.pdf`), so `Tab::path_of` gives the real path and every file
//! operation, preview and Open work on the results unchanged.
//!
//! Query syntax (all parts must match):
//!   `word` `"two words"`   in the name, any case; `*` and `?` work as wildcards
//!   `ext:pdf,docx`          extension
//!   `type:file` `type:dir`
//!   `size:>10M` `size:<500k`
//!   `newer:7d` `older:1y`   modified within / before (h, d, w, m, y)
//!   `text:"some words"`     inside text files (up to 20 MB, binaries skipped)

use crate::{entry::FileEntry, loader::LoadEvent};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, SystemTime},
};

mod index;
pub const MAX_RESULTS: usize = 20_000;
const MAX_TEXT_FILE: u64 = 20 << 20;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub(crate) index_refresh: Option<bool>,
    words: Vec<String>,
    exts: Vec<String>,
    kind: Option<bool>, // Some(true) = folders only
    min: Option<u64>,
    max: Option<u64>,
    newer: Option<Duration>,
    older: Option<Duration>,
    text: Option<String>,
}

fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase();
    let s = s.strip_suffix('b').unwrap_or(&s);
    let (num, mult) = match s.chars().last()? {
        'k' => (&s[..s.len() - 1], 1u64 << 10),
        'm' => (&s[..s.len() - 1], 1 << 20),
        'g' => (&s[..s.len() - 1], 1 << 30),
        't' => (&s[..s.len() - 1], 1 << 40),
        _ => (s, 1),
    };
    let v: f64 = num.trim().replace(',', ".").parse().ok()?;
    (v >= 0.0).then_some((v * mult as f64) as u64)
}

fn parse_age(s: &str) -> Option<Duration> {
    let s = s.trim().to_ascii_lowercase();
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit())?);
    let n: u64 = num.parse().ok()?;
    let secs = match unit {
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        "m" => 30 * 86_400,
        "y" => 365 * 86_400,
        _ => return None,
    };
    Some(Duration::from_secs(n * secs))
}

impl Query {
    pub fn parse(s: &str) -> Result<Query, String> {
        let mut q = Query::default();
        for t in tokens(s) {
            let (k, v) = match t.split_once(':') {
                Some((k, v))
                    if ["ext", "type", "size", "newer", "older", "text"]
                        .contains(&k.to_ascii_lowercase().as_str()) =>
                {
                    (k.to_ascii_lowercase(), v.to_owned())
                }
                _ => {
                    q.words.push(t.to_lowercase());
                    continue;
                }
            };
            match k.as_str() {
                "ext" => q.exts.extend(
                    v.split(',')
                        .map(|e| e.trim().trim_start_matches('.').to_lowercase())
                        .filter(|e| !e.is_empty()),
                ),
                "type" => {
                    q.kind = match v.to_ascii_lowercase().as_str() {
                        "dir" | "folder" | "d" => Some(true),
                        "file" | "f" => Some(false),
                        _ => {
                            return Err(crate::local_format!(
                                "type: is file or dir, not “{v}”",
                                "type: koristi file ili dir umesto „{v}“"
                            ))
                        }
                    }
                }
                "size" => {
                    let bad = || {
                        crate::local_format!(
                            "size: wants something like >10M or <500k, not “{v}”",
                            "size: unesi npr. >10M ili <500k umesto „{v}“"
                        )
                    };
                    if let Some(x) = v.strip_prefix('>') {
                        q.min = Some(parse_size(x).ok_or_else(bad)?);
                    } else if let Some(x) = v.strip_prefix('<') {
                        q.max = Some(parse_size(x).ok_or_else(bad)?);
                    } else {
                        return Err(bad());
                    }
                }
                "newer" => {
                    q.newer = Some(parse_age(&v).ok_or(crate::local_format!(
                        "newer: wants 7d, 2w, 1y …, not “{v}”",
                        "newer: unesi 7d, 2w, 1y … umesto „{v}“"
                    ))?)
                }
                "older" => {
                    q.older = Some(parse_age(&v).ok_or(crate::local_format!(
                        "older: wants 7d, 2w, 1y …, not “{v}”",
                        "older: unesi 7d, 2w, 1y … umesto „{v}“"
                    ))?)
                }
                "text" => q.text = Some(v).filter(|t| !t.is_empty()),
                _ => unreachable!(),
            }
        }
        if q == Query::default() {
            return Err(
                crate::i18n::text("Type what to look for", "Unesi pojam za pretragu").into(),
            );
        }
        Ok(q)
    }

    fn name_matches(&self, name: &str, is_dir: bool) -> bool {
        let lower = name.to_lowercase();
        if !self.words.iter().all(|w| word_matches(w, &lower)) {
            return false;
        }
        if !self.exts.is_empty() {
            if is_dir {
                return false;
            }
            let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
            if !self
                .exts
                .iter()
                .any(|e| e == ext || lower.ends_with(&format!(".{e}")))
            {
                return false;
            }
        }
        self.kind.is_none_or(|d| d == is_dir)
    }

    fn meta_matches(&self, md: &fs::Metadata) -> bool {
        if (self.min.is_some() || self.max.is_some() || self.text.is_some()) && md.is_dir() {
            return false;
        }
        if self.min.is_some_and(|m| md.len() <= m) || self.max.is_some_and(|m| md.len() >= m) {
            return false;
        }
        if self.newer.is_some() || self.older.is_some() {
            let age = md
                .modified()
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok());
            let Some(age) = age else { return false };
            if self.newer.is_some_and(|n| age > n) || self.older.is_some_and(|o| age < o) {
                return false;
            }
        }
        true
    }
}

/// `w` in `name`, both lower case; with `*` / `?` the whole name must match the pattern.
fn word_matches(w: &str, name: &str) -> bool {
    if w.contains(['*', '?']) {
        glob(w.as_bytes(), name.as_bytes())
    } else {
        name.contains(w)
    }
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    let (mut pi, mut si, mut star, mut mark) = (0, 0, None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn contains_text(path: &Path, needle: &str) -> bool {
    let Ok(mut f) = crate::entry::open_regular(path) else {
        return false;
    };
    let mut buf = Vec::new();
    if f.by_ref()
        .take(MAX_TEXT_FILE)
        .read_to_end(&mut buf)
        .is_err()
    {
        return false;
    }
    if buf.iter().take(8192).any(|b| *b == 0) {
        return false; // binary
    }
    String::from_utf8_lossy(&buf)
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

/// Folders a search never walks into: virtual file systems and caches of the app itself.
fn skip_dir(p: &Path) -> bool {
    ["/proc", "/sys", "/dev", "/run/user"]
        .iter()
        .any(|s| p == Path::new(s))
        || p.starts_with(crate::archive::cache_root())
}

/// Search below `root` on a worker; results arrive as `LoadEvent`s like a folder listing.
pub fn spawn<F>(
    root: PathBuf,
    query: Query,
    show_hidden: bool,
    gen: u64,
    sink: F,
) -> crate::loader::LoadHandle
where
    F: Fn(LoadEvent) + Send + 'static,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    thread::Builder::new()
        .name("fm-search".into())
        .spawn(move || {
            // Indexed searches fall back to the ordinary walk on unavailable tools,
            // unsupported queries and database errors. Never publish partial index output.
            if let Some(refresh) = query.index_refresh {
                if let Ok(entries) = index::search(&root, &query, show_hidden, refresh, &flag) {
                    let mut iter = entries.into_iter();
                    while iter.len() > 0 {
                        if flag.load(Ordering::Relaxed) {
                            return;
                        }
                        sink(LoadEvent::Batch {
                            gen,
                            entries: iter.by_ref().take(500).collect(),
                        });
                    }
                    if !flag.load(Ordering::Relaxed) {
                        sink(LoadEvent::Done {
                            gen,
                            disk: crate::loader::disk_space(&root),
                        });
                    }
                    return;
                }
                if flag.load(Ordering::Relaxed) {
                    return;
                }
            }
            let mut batch = Vec::new();
            let mut found = 0usize;
            let mut last = std::time::Instant::now();
            let walker = walkdir::WalkDir::new(&root)
                .min_depth(1)
                .follow_links(false)
                .into_iter()
                .filter_entry(|e| {
                    let hidden = e.file_name().to_string_lossy().starts_with('.');
                    (show_hidden || !hidden) && !(e.file_type().is_dir() && skip_dir(e.path()))
                });
            for e in walker {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(e) = e else { continue };
                let name = e.file_name().to_string_lossy();
                let is_dir = e.file_type().is_dir();
                if !query.name_matches(&name, is_dir) {
                    continue;
                }
                let Ok(md) = e.metadata() else { continue };
                if !query.meta_matches(&md) {
                    continue;
                }
                if let Some(t) = &query.text {
                    if !e.file_type().is_file() || !contains_text(e.path(), t) {
                        continue;
                    }
                }
                let rel = e.path().strip_prefix(&root).unwrap_or(e.path());
                if let Ok(mut fe) = FileEntry::from_path(e.path()) {
                    fe.set_name(rel.as_os_str());
                    batch.push(fe);
                    found += 1;
                }
                // results show up while the search goes on
                if !batch.is_empty()
                    && (batch.len() >= 500 || last.elapsed() > Duration::from_millis(200))
                {
                    sink(LoadEvent::Batch {
                        gen,
                        entries: std::mem::take(&mut batch),
                    });
                    last = std::time::Instant::now();
                }
                if found >= MAX_RESULTS {
                    break;
                }
            }
            if !batch.is_empty() {
                sink(LoadEvent::Batch {
                    gen,
                    entries: batch,
                });
            }
            sink(LoadEvent::Done {
                gen,
                disk: crate::loader::disk_space(&root),
            });
        })
        .expect("spawn search thread");
    crate::loader::LoadHandle::new(cancel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn query_syntax() {
        let q = Query::parse(r#"racun ext:pdf,.DOCX size:>1k newer:2w "jun 2026""#).unwrap();
        assert_eq!(q.words, ["racun", "jun 2026"]);
        assert_eq!(q.exts, ["pdf", "docx"]);
        assert_eq!(q.min, Some(1024));
        assert_eq!(q.newer, Some(Duration::from_secs(14 * 86_400)));
        assert!(Query::parse("size:big").is_err());
        assert!(Query::parse("type:x").is_err());
        assert!(Query::parse("   ").is_err());
        assert_eq!(parse_size("1.5M"), Some(1_572_864));
        assert!(Query::parse("http://x").unwrap().words == ["http://x"]); // unknown key: a word
        assert!(
            word_matches("img_*.jpg", "img_0042.jpg") && !word_matches("img_*.jpg", "x_img_1.png")
        );
        assert!(word_matches("r?port", "report") && word_matches("rep", "my report.txt"));
    }

    fn run(root: &Path, q: &str, hidden: bool) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let _h = spawn(
            root.to_path_buf(),
            Query::parse(q).unwrap(),
            hidden,
            1,
            move |ev| {
                let _ = tx.lock().unwrap().send(ev);
            },
        );
        let mut names = Vec::new();
        loop {
            match rx.recv().unwrap() {
                LoadEvent::Batch { entries, .. } => {
                    names.extend(entries.into_iter().map(|e| e.name))
                }
                LoadEvent::Done { .. } => break,
                LoadEvent::Failed { message, .. } => panic!("{message}"),
            }
        }
        names.sort();
        names
    }

    #[test]
    fn finds_by_name_ext_size_text_and_skips_hidden() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        fs::create_dir_all(r.join("Docs/2026")).unwrap();
        fs::create_dir_all(r.join(".secret")).unwrap();
        fs::write(r.join("Docs/2026/Racun jun.pdf"), vec![b'x'; 3000]).unwrap();
        fs::write(r.join("Docs/racun.txt"), "Ukupno za uplatu: 1200 din").unwrap();
        fs::write(r.join(".secret/racun.pdf"), "x").unwrap();
        fs::write(r.join("bin.dat"), [0u8, 1, 2, b'u', b'p']).unwrap();
        assert_eq!(
            run(r, "racun", false),
            ["Docs/2026/Racun jun.pdf", "Docs/racun.txt"]
        );
        assert_eq!(run(r, "racun", true).len(), 3);
        assert_eq!(
            run(r, "ext:pdf size:>1k", false),
            ["Docs/2026/Racun jun.pdf"]
        );
        assert_eq!(run(r, "text:uplatu", false), ["Docs/racun.txt"]);
        assert!(run(r, "text:up", false).iter().all(|n| n != "bin.dat")); // binary skipped
        assert_eq!(run(r, "type:dir 20*", false), ["Docs/2026"]);
    }
}
