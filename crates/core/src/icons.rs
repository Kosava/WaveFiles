//! Optional freedesktop **icon themes** for the file list.
//!
//! Two independent pieces, both pure file-system lookups (nothing here knows about Slint):
//!
//! * [`MimeDb`] — file name → MIME type → candidate icon names, read from the
//!   shared-mime-info database (`/usr/share/mime/{globs2,icons,generic-icons}`).
//! * [`IconTheme`] — icon name + size → file, following the Icon Theme Specification:
//!   `index.theme`, `Inherits`, directory size matching (Fixed / Scalable / Threshold),
//!   with `hicolor` as the last resort.
//!
//! [`IconSet`] glues them together: `icon_for("a.tar.gz", false, false, 16)` → path of an
//! `.svg` / `.png`. Every function takes the search directories as an argument so the unit
//! tests run against a throw-away fake theme.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
};

// ───────────────────────── where things live ─────────────────────────

fn data_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        Some(h) => v.push(PathBuf::from(h)),
        None => {
            if let Some(h) = std::env::var_os("HOME") {
                v.push(PathBuf::from(h).join(".local/share"));
            }
        }
    }
    match std::env::var_os("XDG_DATA_DIRS").filter(|s| !s.is_empty()) {
        Some(d) => v.extend(std::env::split_paths(&d)),
        None => {
            v.push("/usr/local/share".into());
            v.push("/usr/share".into());
        }
    }
    v
}

/// `~/.icons`, `$XDG_DATA_DIRS/icons`: where themes are installed.
pub fn icon_base_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(h) = std::env::var_os("HOME") {
        v.push(PathBuf::from(h).join(".icons"));
    }
    v.extend(data_dirs().into_iter().map(|d| d.join("icons")));
    v
}

pub fn mime_dirs() -> Vec<PathBuf> {
    data_dirs().into_iter().map(|d| d.join("mime")).collect()
}

// ───────────────────────── index.theme ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Fixed,
    Scalable,
    Threshold,
}

#[derive(Clone, Debug)]
struct Dir {
    path: String,
    size: u32,
    min: u32,
    max: u32,
    kind: Kind,
}

impl Dir {
    /// 0 when `size` is inside the directory's range, else how far outside it is.
    fn distance(&self, size: u32) -> u32 {
        self.min
            .saturating_sub(size)
            .max(size.saturating_sub(self.max))
    }
}

#[derive(Debug, Default)]
pub(crate) struct Index {
    name: String,
    hidden: bool,
    inherits: Vec<String>,
    dirs: Vec<Dir>,
}

pub(crate) fn parse_index(text: &str) -> Index {
    let mut sections: Vec<(String, HashMap<String, String>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(h) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((h.to_owned(), HashMap::new()));
        } else if let (Some((k, v)), Some(last)) = (line.split_once('='), sections.last_mut()) {
            // "Name[de]=…" are translations: only the plain key counts
            if !k.contains('[') {
                last.1.insert(k.trim().to_owned(), v.trim().to_owned());
            }
        }
    }
    let mut idx = Index::default();
    let Some((_, head)) = sections.iter().find(|(n, _)| n == "Icon Theme") else {
        return idx;
    };
    let list = |s: Option<&String>| -> Vec<String> {
        s.map(|s| {
            s.split(',')
                .map(|x| x.trim().to_owned())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default()
    };
    idx.name = head.get("Name").cloned().unwrap_or_default();
    idx.hidden = head.get("Hidden").is_some_and(|v| v == "true");
    idx.inherits = list(head.get("Inherits"));
    for d in list(head.get("Directories")) {
        let Some((_, f)) = sections.iter().find(|(n, _)| *n == d) else {
            continue;
        };
        let num = |k: &str| f.get(k).and_then(|v| v.parse::<u32>().ok());
        if num("Scale").unwrap_or(1) > 1 {
            continue; // HiDPI variants: not needed at 1x
        }
        let Some(size) = num("Size") else { continue };
        let kind = match f.get("Type").map(String::as_str) {
            Some("Fixed") => Kind::Fixed,
            Some("Scalable") => Kind::Scalable,
            _ => Kind::Threshold,
        };
        let thr = num("Threshold").unwrap_or(2);
        let (min, max) = match kind {
            Kind::Fixed => (size, size),
            Kind::Scalable => (
                num("MinSize").unwrap_or(size),
                num("MaxSize").unwrap_or(size),
            ),
            Kind::Threshold => (size.saturating_sub(thr), size + thr),
        };
        idx.dirs.push(Dir {
            path: d,
            size,
            min,
            max,
            kind,
        });
    }
    idx
}

// ───────────────────────── listing installed themes ─────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeInfo {
    /// directory name, what is stored in the settings
    pub id: String,
    /// `Name=` from `index.theme`
    pub name: String,
}

/// Installed icon themes, sorted by display name. Cursor-only and `Hidden=true` themes,
/// and `hicolor` (the fallback, not a look) are left out.
pub fn list_themes(bases: &[PathBuf]) -> Vec<ThemeInfo> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for base in bases {
        let Ok(rd) = fs::read_dir(base) else { continue };
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if id == "hicolor" || seen.contains(&id) {
                continue;
            }
            let Ok(text) = fs::read_to_string(e.path().join("index.theme")) else {
                continue;
            };
            let idx = parse_index(&text);
            if idx.hidden || idx.dirs.is_empty() {
                continue;
            }
            seen.insert(id.clone());
            let name = if idx.name.is_empty() {
                id.clone()
            } else {
                idx.name
            };
            out.push(ThemeInfo { id, name });
        }
    }
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

// ───────────────────────── theme lookup ─────────────────────────

struct Layer {
    id: String,
    dirs: Vec<Dir>,
}

pub struct IconTheme {
    bases: Vec<PathBuf>,
    /// the theme, its parents (depth first), then hicolor
    chain: Vec<Layer>,
    cache: RefCell<HashMap<(String, u32), Option<PathBuf>>>,
}

impl IconTheme {
    /// `None` when no base directory has a theme called `id`.
    pub fn open(id: &str, bases: &[PathBuf]) -> Option<IconTheme> {
        let read = |id: &str| -> Option<Index> {
            bases
                .iter()
                .find_map(|b| fs::read_to_string(b.join(id).join("index.theme")).ok())
                .map(|t| parse_index(&t))
        };
        read(id)?;
        let mut chain: Vec<Layer> = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![id.to_owned()];
        // depth first, parents in the order they are listed; capped against cyclic or silly themes
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur.clone()) || chain.len() >= 12 {
                continue;
            }
            let Some(idx) = read(&cur) else { continue };
            for p in idx.inherits.iter().rev() {
                stack.push(p.clone());
            }
            chain.push(Layer {
                id: cur,
                dirs: idx.dirs,
            });
        }
        if !seen.contains("hicolor") {
            if let Some(idx) = read("hicolor") {
                chain.push(Layer {
                    id: "hicolor".into(),
                    dirs: idx.dirs,
                });
            }
        }
        Some(IconTheme {
            bases: bases.to_vec(),
            chain,
            cache: RefCell::new(HashMap::new()),
        })
    }

    fn file_in(&self, theme: &str, dir: &str, name: &str) -> Option<PathBuf> {
        for base in &self.bases {
            for ext in ["svg", "png"] {
                let p = base.join(theme).join(dir).join(format!("{name}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }

    /// Best file for `name` at `size` px (cached). Exact size range first, then the nearest
    /// directory; among equally near ones a scalable directory wins.
    pub fn lookup(&self, name: &str, size: u32) -> Option<PathBuf> {
        let key = (name.to_owned(), size);
        if let Some(hit) = self.cache.borrow().get(&key) {
            return hit.clone();
        }
        let found = self.chain.iter().find_map(|layer| {
            let mut dirs: Vec<&Dir> = layer.dirs.iter().collect();
            dirs.sort_by_key(|d| {
                (
                    d.distance(size),
                    d.kind != Kind::Scalable,
                    d.size.abs_diff(size),
                )
            });
            dirs.into_iter()
                .find_map(|d| self.file_in(&layer.id, &d.path, name))
        });
        self.cache.borrow_mut().insert(key, found.clone());
        found
    }
}

// ───────────────────────── MIME database ─────────────────────────

#[derive(Default)]
pub struct MimeDb {
    /// lower-case suffix after a dot (`tar.gz`, `zip`) → (weight, mime)
    suffix: HashMap<String, (u32, String)>,
    /// whole file names (`makefile`) → (weight, mime)
    literal: HashMap<String, (u32, String)>,
    icons: HashMap<String, String>,
    generic: HashMap<String, String>,
}

impl MimeDb {
    pub fn load(dirs: &[PathBuf]) -> MimeDb {
        let mut db = MimeDb::default();
        for d in dirs {
            if let Ok(t) = fs::read_to_string(d.join("globs2")) {
                db.add_globs(&t);
            }
            for (file, map) in [("icons", 0), ("generic-icons", 1)] {
                let Ok(t) = fs::read_to_string(d.join(file)) else {
                    continue;
                };
                for line in t.lines() {
                    if let Some((m, i)) = line.split_once(':') {
                        let target = if map == 0 {
                            &mut db.icons
                        } else {
                            &mut db.generic
                        };
                        target
                            .entry(m.to_owned())
                            .or_insert_with(|| i.trim().to_owned());
                    }
                }
            }
        }
        db
    }

    /// `weight:mime:glob[:flags]`; only `*.ext` and plain names are used.
    pub(crate) fn add_globs(&mut self, text: &str) {
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut f = line.splitn(4, ':');
            let (Some(w), Some(mime), Some(glob)) = (f.next(), f.next(), f.next()) else {
                continue;
            };
            let weight = w.parse::<u32>().unwrap_or(50);
            let glob = glob.to_lowercase();
            let (map, key) = match glob.strip_prefix("*.") {
                Some(ext) if !ext.contains(['*', '?', '[']) => (&mut self.suffix, ext.to_owned()),
                None if !glob.contains(['*', '?', '[']) => (&mut self.literal, glob),
                _ => continue,
            };
            match map.get(&key) {
                Some((old, _)) if *old >= weight => {}
                _ => {
                    map.insert(key, (weight, mime.to_owned()));
                }
            }
        }
    }

    /// MIME type from the file name alone (`a.tar.gz` → `application/x-compressed-tar`).
    pub fn mime_of(&self, name: &str) -> Option<&str> {
        let lower = name.to_lowercase();
        if let Some((_, m)) = self.literal.get(&lower) {
            return Some(m);
        }
        // longest suffix first: "tar.gz" before "gz"
        lower
            .match_indices('.')
            .find_map(|(i, _)| self.suffix.get(&lower[i + 1..]))
            .map(|(_, m)| m.as_str())
    }

    /// Icon names to try, most specific first (`application/zip` → `application-zip`, …).
    pub fn icon_names(&self, mime: &str) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(i) = self.icons.get(mime) {
            v.push(i.clone());
        }
        v.push(mime.replace('/', "-"));
        if let Some(g) = self.generic.get(mime) {
            v.push(g.clone());
        }
        if let Some((media, _)) = mime.split_once('/') {
            v.push(format!("{media}-x-generic"));
        }
        v
    }
}

/// The icon theme the desktop uses (GTK / LXQt / KDE settings), if one is configured.
pub fn system_theme_name() -> Option<String> {
    let cfg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    let read = |file: &str, key: &str| -> Option<String> {
        let text = fs::read_to_string(cfg.join(file)).ok()?;
        text.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key)
                .then(|| v.trim().trim_matches('"').to_owned())
                .filter(|v| !v.is_empty())
        })
    };
    read("gtk-3.0/settings.ini", "gtk-icon-theme-name")
        .or_else(|| read("gtk-4.0/settings.ini", "gtk-icon-theme-name"))
        .or_else(|| read("lxqt/lxqt.conf", "icon_theme"))
        .or_else(|| read("kdeglobals", "Theme"))
}

// ───────────────────────── theme + MIME ─────────────────────────

/// Folders that most themes draw specially.
fn special_folder(name: &str) -> Option<&'static str> {
    Some(match name {
        "Documents" => "folder-documents",
        "Download" | "Downloads" => "folder-download",
        "Music" => "folder-music",
        "Pictures" => "folder-pictures",
        "Videos" => "folder-videos",
        "Desktop" => "user-desktop",
        "Public" => "folder-publicshare",
        "Templates" => "folder-templates",
        _ => return None,
    })
}

pub struct IconSet {
    theme: IconTheme,
    mime: MimeDb,
}

impl IconSet {
    pub fn open(id: &str) -> Option<IconSet> {
        Self::open_in(id, &icon_base_dirs(), &mime_dirs())
    }

    pub fn open_in(id: &str, bases: &[PathBuf], mime: &[PathBuf]) -> Option<IconSet> {
        Some(IconSet {
            theme: IconTheme::open(id, bases)?,
            mime: MimeDb::load(mime),
        })
    }

    /// Candidate icon names for a directory entry, best first.
    pub fn names_for(&self, name: &str, is_dir: bool, is_exec: bool) -> Vec<String> {
        if is_dir {
            let mut v: Vec<String> = special_folder(name)
                .map(str::to_owned)
                .into_iter()
                .collect();
            v.push("folder".into());
            return v;
        }
        let mut v = Vec::new();
        match self.mime.mime_of(name) {
            Some(m) => v.extend(self.mime.icon_names(m)),
            None => {
                if is_exec {
                    v.push("application-x-executable".into());
                }
                v.extend(["application-octet-stream", "application-x-generic"].map(String::from));
            }
        }
        v.push("text-x-generic".into());
        v
    }

    /// File of the icon for an entry at `size` px, if the theme has anything usable.
    pub fn icon_for(&self, name: &str, is_dir: bool, is_exec: bool, size: u32) -> Option<PathBuf> {
        self.names_for(name, is_dir, is_exec)
            .iter()
            .find_map(|n| self.theme.lookup(n, size))
    }

    pub fn theme(&self) -> &IconTheme {
        &self.theme
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn put(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    /// Fake: `Fake` (16 fixed + scalable) inherits `Base` (48 fixed); `hicolor` has `last`.
    fn fake() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        put(r, "Fake/index.theme", "[Icon Theme]\nName=Fake Look\nName[de]=Falsch\nInherits=Base\nDirectories=16/mime,scalable/mime\n\n[16/mime]\nSize=16\nType=Fixed\n\n[scalable/mime]\nSize=64\nType=Scalable\nMinSize=8\nMaxSize=512\n");
        put(r, "Fake/16/mime/small.png", "p");
        put(r, "Fake/16/mime/both.png", "p");
        put(r, "Fake/scalable/mime/both.svg", "s");
        put(r, "Base/index.theme", "[Icon Theme]\nName=Base\nDirectories=48/mime\n\n[48/mime]\nSize=48\nType=Threshold\nThreshold=2\n");
        put(r, "Base/48/mime/inherited.png", "p");
        put(r, "hicolor/index.theme", "[Icon Theme]\nName=hicolor\nDirectories=32/mime\n\n[32/mime]\nSize=32\nType=Threshold\n");
        put(r, "hicolor/32/mime/last.png", "p");
        put(
            r,
            "Cursors/index.theme",
            "[Icon Theme]\nName=Cursors only\n",
        );
        put(
            r,
            "Secret/index.theme",
            "[Icon Theme]\nName=Secret\nHidden=true\nDirectories=a\n\n[a]\nSize=16\n",
        );
        d
    }

    #[test]
    fn lists_real_themes_only_sorted_by_name() {
        let d = fake();
        let l = list_themes(&[d.path().to_path_buf()]);
        let ids: Vec<&str> = l.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["Base", "Fake"]); // no hicolor, no cursor-only, no hidden
        assert_eq!(l[1].name, "Fake Look");
    }

    #[test]
    fn lookup_follows_size_inheritance_and_hicolor() {
        let d = fake();
        let t = IconTheme::open("Fake", &[d.path().to_path_buf()]).unwrap();
        let rel = |p: Option<PathBuf>| {
            p.map(|p| {
                p.strip_prefix(d.path())
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
        };
        // exact fixed size beats everything
        assert_eq!(
            rel(t.lookup("small", 16)).as_deref(),
            Some("Fake/16/mime/small.png")
        );
        // 16 is covered by the fixed dir *and* the scalable range: scalable wins only on a tie in distance
        assert_eq!(
            rel(t.lookup("both", 16)).as_deref(),
            Some("Fake/scalable/mime/both.svg")
        );
        // 40 px: the scalable dir contains it, the 16 px one does not
        assert_eq!(
            rel(t.lookup("both", 40)).as_deref(),
            Some("Fake/scalable/mime/both.svg")
        );
        // only a parent has it
        assert_eq!(
            rel(t.lookup("inherited", 16)).as_deref(),
            Some("Base/48/mime/inherited.png")
        );
        // only hicolor has it
        assert_eq!(
            rel(t.lookup("last", 16)).as_deref(),
            Some("hicolor/32/mime/last.png")
        );
        assert_eq!(t.lookup("nothing-like-this", 16), None);
        assert!(IconTheme::open("Missing", &[d.path().to_path_buf()]).is_none());
    }

    #[test]
    fn inheritance_cycle_terminates() {
        let d = tempfile::tempdir().unwrap();
        put(
            d.path(),
            "A/index.theme",
            "[Icon Theme]\nInherits=B\nDirectories=x\n[x]\nSize=16\n",
        );
        put(
            d.path(),
            "B/index.theme",
            "[Icon Theme]\nInherits=A\nDirectories=x\n[x]\nSize=16\n",
        );
        put(d.path(), "B/x/f.png", "p");
        let t = IconTheme::open("A", &[d.path().to_path_buf()]).unwrap();
        assert!(t.lookup("f", 16).is_some());
    }

    #[test]
    fn mime_from_globs_uses_longest_suffix() {
        let d = tempfile::tempdir().unwrap();
        put(d.path(), "globs2", "# comment\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n50:application/zip:*.zip\n50:text/x-makefile:Makefile\n50:image/x-foo:*.[ab]\n10:text/plain:*.txt\n60:text/markdown:*.txt\n");
        put(
            d.path(),
            "icons",
            "application/x-compressed-tar:package-x-generic\n",
        );
        put(
            d.path(),
            "generic-icons",
            "application/zip:package-x-generic\n",
        );
        let db = MimeDb::load(&[d.path().to_path_buf()]);
        assert_eq!(
            db.mime_of("backup.TAR.GZ"),
            Some("application/x-compressed-tar")
        );
        assert_eq!(db.mime_of("a.gz"), Some("application/gzip"));
        assert_eq!(db.mime_of("my.v2.zip"), Some("application/zip"));
        assert_eq!(db.mime_of("Makefile"), Some("text/x-makefile"));
        assert_eq!(db.mime_of("x.a"), None); // pattern globs are ignored
        assert_eq!(db.mime_of("noext"), None);
        assert_eq!(db.mime_of("r.txt"), Some("text/markdown")); // higher weight wins
        assert_eq!(
            db.icon_names("application/x-compressed-tar"),
            [
                "package-x-generic",
                "application-x-compressed-tar",
                "application-x-generic"
            ]
        );
        assert_eq!(
            db.icon_names("application/zip"),
            [
                "application-zip",
                "package-x-generic",
                "application-x-generic"
            ]
        );
    }

    #[test]
    fn icon_set_picks_names_for_folders_files_and_unknowns() {
        let d = fake();
        let m = tempfile::tempdir().unwrap();
        put(m.path(), "globs2", "50:application/zip:*.zip\n");
        put(d.path(), "Fake/16/mime/folder-music.png", "p");
        put(d.path(), "Fake/16/mime/folder.png", "p");
        put(d.path(), "Fake/16/mime/application-zip.png", "p");
        put(d.path(), "Fake/16/mime/application-x-executable.png", "p");
        put(d.path(), "Fake/16/mime/text-x-generic.png", "p");
        let s =
            IconSet::open_in("Fake", &[d.path().to_path_buf()], &[m.path().to_path_buf()]).unwrap();
        let name = |p: Option<PathBuf>| {
            p.and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        };
        assert_eq!(
            name(s.icon_for("Music", true, false, 16)).as_deref(),
            Some("folder-music")
        );
        assert_eq!(
            name(s.icon_for("src", true, false, 16)).as_deref(),
            Some("folder")
        );
        assert_eq!(
            name(s.icon_for("a.zip", false, false, 16)).as_deref(),
            Some("application-zip")
        );
        assert_eq!(
            name(s.icon_for("run", false, true, 16)).as_deref(),
            Some("application-x-executable")
        );
        // unknown, not executable → last resort generic file
        assert_eq!(
            name(s.icon_for("data.qqq", false, false, 16)).as_deref(),
            Some("text-x-generic")
        );
    }
}
