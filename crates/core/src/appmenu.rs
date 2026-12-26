//! "Applications" in the sidebar, by category — like `menu://applications/` in pcmanfm-qt.
//!
//! The installed `.desktop` launchers are sorted into the usual menu categories and laid out as
//! a small real folder tree in the cache directory:
//!
//! ```text
//! ~/.cache/slintcommander/applications/
//!     Internet/Firefox        → symlink to /usr/share/applications/firefox.desktop
//!     Multimedia/VLC media player
//!     …
//! ```
//!
//! Being ordinary folders, everything else in the file manager (views, sorting, the filter,
//! tabs) works on them for free. Opening one of the links launches the application.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launcher {
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub terminal: bool,
    categories: Vec<String>,
    hidden: bool,
}

/// `[Desktop Entry]` of a launcher; `None` for anything that is not a visible application.
pub fn parse(text: &str) -> Option<Launcher> {
    let mut l = Launcher::default();
    let mut in_entry = false;
    let mut is_app = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = line.split_once('=').filter(|_| in_entry) else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Type" => is_app = v == "Application",
            "Name" => l.name = v.to_owned(),
            "Exec" => l.exec = v.to_owned(),
            "Icon" => l.icon = v.to_owned(),
            "Terminal" => l.terminal = v == "true",
            "Categories" => {
                l.categories = v
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
            "NoDisplay" | "Hidden" => l.hidden |= v == "true",
            _ => {}
        }
    }
    (is_app && !l.name.is_empty() && !l.exec.is_empty()).then_some(l)
}

/// Menu folder for a launcher, from its freedesktop main categories.
pub fn category(cats: &[String]) -> &'static str {
    let has = |c: &str| cats.iter().any(|x| x == c);
    // most specific first: a video editor is "AudioVideo;Video;…" but also "Graphics" sometimes
    // the names of the usual desktop menu (and pcmanfm-qt's menu://applications/)
    if has("Game") {
        "Games"
    } else if has("Office") {
        "Office"
    } else if has("Development") {
        "Programming"
    } else if has("AudioVideo") || has("Audio") || has("Video") {
        "Sound & Video"
    } else if has("Graphics") {
        "Graphics"
    } else if has("Network") {
        "Internet"
    } else if has("Education") || has("Science") {
        "Education & Science"
    } else if has("Settings") {
        "Preferences"
    } else if has("System") {
        "System Tools"
    } else if has("Utility") {
        "Accessories"
    } else {
        "Other"
    }
}

/// Theme icon names for a category folder, best first.
pub fn category_icons(category: &str) -> &'static [&'static str] {
    match category {
        "Accessories" => &["applications-accessories", "applications-utilities"],
        "Education & Science" => &["applications-science", "applications-education"],
        "Games" => &["applications-games"],
        "Graphics" => &["applications-graphics"],
        "Internet" => &["applications-internet", "applications-network"],
        "Office" => &["applications-office"],
        "Programming" => &["applications-development"],
        "Sound & Video" => &["applications-multimedia"],
        "Preferences" => &["preferences-desktop", "preferences-system"],
        "System Tools" => &["applications-system", "preferences-system"],
        _ => &["applications-other"],
    }
}

/// `menu://applications/Internet/` for a folder of the tree (what the address bar shows).
pub fn uri_of(path: &Path) -> Option<String> {
    let rest = path.strip_prefix(tree_root()).ok()?;
    let mut s = String::from("menu://applications/");
    for c in rest.components() {
        s.push_str(&c.as_os_str().to_string_lossy());
        s.push('/');
    }
    Some(s)
}

/// The tree folder for a typed `menu://applications/…` (or `applications:`).
pub fn path_of_uri(text: &str) -> Option<PathBuf> {
    let rest = text
        .strip_prefix("menu://applications")
        .or_else(|| text.strip_prefix("applications:"))?;
    Some(tree_root().join(rest.trim_matches('/')))
}

/// `Exec=` without the field codes, split like a shell would (no shell is used).
pub fn launch_args(exec: &str) -> Option<(String, Vec<String>)> {
    let mut words = Vec::new();
    for w in crate::apps::split_exec(exec) {
        let mut out = String::new();
        let mut it = w.chars();
        while let Some(c) = it.next() {
            if c != '%' {
                out.push(c);
            } else if it.next() == Some('%') {
                out.push('%');
            }
        }
        if !out.is_empty() || !w.contains('%') {
            words.push(out);
        }
    }
    let mut it = words.into_iter();
    let prog = it.next()?;
    Some((prog, it.collect()))
}

fn app_dirs() -> Vec<PathBuf> {
    crate::apps::data_dirs()
        .into_iter()
        .map(|d| d.join("applications"))
        .collect()
}

/// Every visible launcher with the file it came from (earlier data dirs win, like menus do).
pub fn scan(dirs: &[PathBuf]) -> Vec<(PathBuf, Launcher)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        for e in walkdir::WalkDir::new(dir)
            .max_depth(2)
            .into_iter()
            .flatten()
        {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("desktop") {
                continue;
            }
            let id = p
                .strip_prefix(dir)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('/', "-");
            if !seen.insert(id) {
                continue; // a user copy in ~/.local hides the system one, even when hidden
            }
            if let Some(l) = fs::read_to_string(p).ok().and_then(|t| parse(&t)) {
                if !l.hidden {
                    out.push((p.to_path_buf(), l));
                }
            }
        }
    }
    out
}

pub fn tree_root() -> PathBuf {
    directories::BaseDirs::new()
        .map(|b| b.cache_dir().to_path_buf())
        .unwrap_or_else(std::env::temp_dir)
        .join("slintcommander/applications")
}

/// (Re)build the category folders under `root` from `apps`. Only our own symlinks and the
/// category folders are removed — nothing else is ever deleted.
pub fn build_tree(root: &Path, apps: &[(PathBuf, Launcher)]) -> std::io::Result<()> {
    fs::create_dir_all(root)?;
    if let Ok(rd) = fs::read_dir(root) {
        for cat in rd.flatten() {
            let Ok(inner) = fs::read_dir(cat.path()) else {
                continue;
            };
            for l in inner.flatten() {
                if l.file_type().is_ok_and(|t| t.is_symlink()) {
                    let _ = fs::remove_file(l.path());
                }
            }
            let _ = fs::remove_dir(cat.path()); // only succeeds when empty
        }
    }
    let mut used: HashMap<PathBuf, u32> = HashMap::new();
    for (src, l) in apps {
        let dir = root.join(category(&l.categories));
        fs::create_dir_all(&dir)?;
        // a name is a single, ordinary file name: no "/", not "." / "..", not absurdly long
        let mut base: String = l
            .name
            .replace('/', "∕")
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        if base.trim().is_empty() || base == "." || base == ".." {
            base = src
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "app".into());
        }
        let mut link = dir.join(&base);
        let n = used.entry(link.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            link = dir.join(format!("{base} ({n})"));
        }
        // one odd launcher must not cost the whole menu
        let _ = std::os::unix::fs::symlink(src, &link);
    }
    Ok(())
}

/// Scan the system and lay out the tree; returns the root to open.
pub fn refresh() -> std::io::Result<PathBuf> {
    let root = tree_root();
    build_tree(&root, &scan(&app_dirs()))?;
    Ok(root)
}

/// The launcher behind an entry of the tree (`None` for anything outside it).
pub fn launcher_at(path: &Path) -> Option<Launcher> {
    if !path.starts_with(tree_root()) {
        return None;
    }
    let target = fs::read_link(path).ok()?;
    if target.extension().and_then(|x| x.to_str()) != Some("desktop") {
        return None;
    }
    parse(&fs::read_to_string(target).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, name: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), body).unwrap();
    }

    #[test]
    fn categories_and_hidden_entries() {
        let d = tempfile::tempdir().unwrap();
        let user = d.path().join("user");
        let sys = d.path().join("sys");
        put(&sys, "firefox.desktop", "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox %u\nIcon=firefox\nCategories=Network;WebBrowser;\n[Desktop Action new]\nName=New Window\n");
        put(&sys, "vlc.desktop", "[Desktop Entry]\nType=Application\nName=VLC media player\nExec=vlc --started-from-file %U\nCategories=AudioVideo;Player;\n");
        put(
            &sys,
            "hidden.desktop",
            "[Desktop Entry]\nType=Application\nName=Helper\nExec=x\nNoDisplay=true\n",
        );
        put(
            &sys,
            "link.desktop",
            "[Desktop Entry]\nType=Link\nName=Web\nURL=x\n",
        );
        put(
            &sys,
            "odd.desktop",
            "[Desktop Entry]\nType=Application\nName=A/B Tool\nExec=ab\n",
        );
        put(
            &sys,
            "dots.desktop",
            "[Desktop Entry]\nType=Application\nName=..\nExec=x\nCategories=Game;\n",
        );
        // a user copy that hides the system Firefox
        put(
            &user,
            "firefox.desktop",
            "[Desktop Entry]\nType=Application\nName=Firefox\nExec=firefox\nHidden=true\n",
        );
        let apps = scan(&[user, sys]);
        let names: HashSet<&str> = apps.iter().map(|(_, l)| l.name.as_str()).collect();
        assert_eq!(names, HashSet::from(["VLC media player", "A/B Tool", ".."]));

        let root = d.path().join("tree");
        fs::create_dir_all(root.join("Games")).unwrap();
        fs::write(root.join("keep.txt"), "x").unwrap(); // not ours: must survive
        build_tree(&root, &apps).unwrap();
        build_tree(&root, &apps).unwrap(); // rebuilding is idempotent
        assert!(root.join("Sound & Video/VLC media player").exists());
        assert!(root.join("Other/A∕B Tool").exists());
        assert!(root.join("Games/dots").exists()); // "Name=.." gets its file name instead
        assert!(!root.join("Games/..").is_symlink());
        assert!(root.join("keep.txt").exists());
    }

    #[test]
    fn launch_drops_field_codes() {
        assert_eq!(
            launch_args("vlc --started-from-file %U"),
            Some(("vlc".into(), vec!["--started-from-file".into()]))
        );
        assert_eq!(
            launch_args(r#"env "A=b c" app %f --x=100%%"#).unwrap().1,
            ["A=b c", "app", "--x=100%"]
        );
        assert_eq!(
            category(&["AudioVideo".into(), "Player".into()]),
            "Sound & Video"
        );
        assert_eq!(
            category(&["Utility".into(), "TextEditor".into()]),
            "Accessories"
        );
        assert_eq!(category(&[]), "Other");
        let r = tree_root();
        assert_eq!(uri_of(&r).as_deref(), Some("menu://applications/"));
        assert_eq!(
            uri_of(&r.join("Sound & Video")).as_deref(),
            Some("menu://applications/Sound & Video/")
        );
        assert_eq!(
            path_of_uri("menu://applications/Internet/"),
            Some(r.join("Internet"))
        );
        assert_eq!(path_of_uri("menu://applications"), Some(r.clone()));
        assert_eq!(path_of_uri("/usr"), None);
    }
}
