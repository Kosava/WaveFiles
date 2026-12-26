//! "Open with": find installed applications for a file and build the command that launches one.
//!
//! No GVFS / gio dependency: we read the freedesktop `.desktop` files and `mimeapps.list`
//! ourselves. Scanning dozens of files is cheap but it is still disk I/O, so callers run
//! [`apps_for_path`] on a worker thread.

use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// `firefox.desktop`
    pub id: String,
    pub name: String,
    pub exec: String,
    pub is_default: bool,
}

/// What `mimeapps.list` says about one mime type.
#[derive(Default, Clone, Debug)]
pub struct Prefs {
    pub default: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

// ───────────────────────── mime type ─────────────────────────

/// Extension first; for unknown extensions look at the first bytes (text vs binary).
pub fn mime_of(path: &Path) -> String {
    if path.is_dir() {
        return "inode/directory".into();
    }
    if let Some(m) = mime_guess::from_path(path).first() {
        return m.essence_str().to_owned();
    }
    let mut buf = [0u8; 1024];
    let n = crate::entry::open_regular(path)
        .and_then(|mut f| f.read(&mut buf))
        .unwrap_or(0);
    let head = &buf[..n];
    let texty = !head.contains(&0)
        && match std::str::from_utf8(head) {
            Ok(_) => true,
            // a multi-byte character cut by the buffer end is still text
            Err(e) => e.error_len().is_none() && e.valid_up_to() + 4 > head.len(),
        };
    if texty && n > 0 {
        "text/plain".into()
    } else {
        "application/octet-stream".into()
    }
}

// ───────────────────────── desktop files ─────────────────────────

#[derive(Debug, Default)]
pub(crate) struct Desktop {
    name: String,
    exec: String,
    mimes: Vec<String>,
    hidden: bool,
    terminal: bool,
}

pub(crate) fn parse_desktop(text: &str) -> Option<Desktop> {
    let mut d = Desktop::default();
    let mut in_entry = false;
    let mut is_app = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "Type" => is_app = v.trim() == "Application",
            "Name" => d.name = v.trim().to_owned(),
            "Exec" => d.exec = v.trim().to_owned(),
            "MimeType" => {
                d.mimes = v
                    .split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
            "NoDisplay" | "Hidden" => {
                if v.trim() == "true" {
                    d.hidden = true
                }
            }
            "Terminal" => d.terminal = v.trim() == "true",
            _ => {}
        }
    }
    (is_app && !d.name.is_empty() && !d.exec.is_empty()).then_some(d)
}

pub fn parse_mimeapps(text: &str, mime: &str) -> Prefs {
    let mut p = Prefs::default();
    let mut section = "";
    for line in text.lines() {
        let line = line.trim();
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s;
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.trim() != mime {
            continue;
        }
        let ids = v.split(';').filter(|s| !s.is_empty()).map(str::to_owned);
        match section {
            "Default Applications" => p.default.extend(ids),
            "Added Associations" => p.added.extend(ids),
            "Removed Associations" => p.removed.extend(ids),
            _ => {}
        }
    }
    p
}

pub(crate) fn data_dirs() -> Vec<PathBuf> {
    let home_data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf()));
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    home_data
        .into_iter()
        .chain(system.split(':').map(PathBuf::from))
        .collect()
}

fn mimeapps_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(b) = directories::BaseDirs::new() {
        v.push(b.config_dir().join("mimeapps.list"));
        v.push(b.data_dir().join("applications/mimeapps.list"));
    }
    v
}

/// Applications (from `data_dirs/applications`) that can open `mime`, preferences applied:
/// defaults first, then explicitly added ones, then the rest alphabetically.
pub fn apps_in(data_dirs: &[PathBuf], mime: &str, prefs: &Prefs) -> Vec<App> {
    let generic_text = mime.starts_with("text/") && mime != "text/plain";
    let mut found: HashMap<String, Desktop> = HashMap::new();
    for dir in data_dirs {
        let apps = dir.join("applications");
        for entry in walkdir::WalkDir::new(&apps)
            .max_depth(2)
            .into_iter()
            .flatten()
        {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            // `a/b.desktop` has the id `a-b.desktop`
            let rel = path.strip_prefix(&apps).unwrap_or(path);
            let id = rel.to_string_lossy().replace('/', "-");
            if found.contains_key(&id) {
                continue; // earlier directories win
            }
            if let Some(d) = fs::read_to_string(path)
                .ok()
                .and_then(|t| parse_desktop(&t))
            {
                found.insert(id, d);
            }
        }
    }
    let handles = |d: &Desktop| {
        d.mimes
            .iter()
            .any(|m| m == mime || (generic_text && m == "text/plain"))
    };
    let mut apps: Vec<App> = found
        .iter()
        .filter(|(id, d)| {
            !d.terminal
                && !prefs.removed.contains(id)
                && (handles(d) || prefs.added.contains(id) || prefs.default.contains(id))
                && !(d.hidden && !prefs.default.contains(id))
        })
        .map(|(id, d)| App {
            id: id.clone(),
            name: d.name.clone(),
            exec: d.exec.clone(),
            is_default: false,
        })
        .collect();
    let rank = |a: &App| {
        if let Some(i) = prefs.default.iter().position(|x| *x == a.id) {
            (0, i)
        } else if let Some(i) = prefs.added.iter().position(|x| *x == a.id) {
            (1, i)
        } else {
            (2, 0)
        }
    };
    apps.sort_by(|a, b| {
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    if let Some(first) = apps.first_mut() {
        first.is_default = rank(first).0 == 0;
    }
    apps
}

/// Blocking: reads the filesystem. Returns the mime type and the matching applications.
pub fn apps_for_path(path: &Path) -> (String, Vec<App>) {
    let mime = mime_of(path);
    let apps = apps_for_mime(&mime);
    (mime, apps)
}

/// The applications for a mime type, the user's default first.
pub fn apps_for_mime(mime: &str) -> Vec<App> {
    let mime = mime.to_owned();
    let mut prefs = Prefs::default();
    for f in mimeapps_files() {
        if let Ok(t) = fs::read_to_string(f) {
            let p = parse_mimeapps(&t, &mime);
            prefs.default.extend(p.default);
            prefs.added.extend(p.added);
            prefs.removed.extend(p.removed);
        }
    }
    apps_in(&data_dirs(), &mime, &prefs)
}

/// Every visible graphical application (for "always open with" a program that does not
/// list the type itself), sorted by name.
pub fn all_apps() -> Vec<App> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in data_dirs() {
        let apps = dir.join("applications");
        for entry in walkdir::WalkDir::new(&apps)
            .max_depth(2)
            .into_iter()
            .flatten()
        {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let id = path
                .strip_prefix(&apps)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('/', "-");
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(d) = fs::read_to_string(path)
                .ok()
                .and_then(|t| parse_desktop(&t))
            {
                if !d.hidden && !d.terminal {
                    out.push(App {
                        id,
                        name: d.name,
                        exec: d.exec,
                        is_default: false,
                    });
                }
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// `[Default Applications]` of a mimeapps.list with `mime=id;` set (replacing what was
/// there); every other line and section is kept as it is.
pub fn with_default(text: &str, mime: &str, id: &str) -> String {
    let entry = format!("{mime}={id};");
    let mut out: Vec<String> = Vec::new();
    let mut in_default = false;
    let mut seen_section = false;
    let mut done = false;
    // (line ends written as \n: stray CRs of a CRLF file are dropped)
    for line in text.lines().map(|l| l.trim_end_matches('\r')) {
        let t = line.trim();
        if t.starts_with('[') {
            if in_default && !done {
                out.push(entry.clone());
                done = true;
            }
            in_default = t == "[Default Applications]";
            seen_section |= in_default;
            out.push(line.to_owned());
            continue;
        }
        if in_default && t.split_once('=').is_some_and(|(k, _)| k.trim() == mime) {
            if !done {
                out.push(entry.clone());
                done = true;
            }
            continue; // the old setting (and any duplicate of it) goes
        }
        out.push(line.to_owned());
    }
    if !done {
        if !seen_section {
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.push("[Default Applications]".into());
        }
        out.push(entry);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Make `id` the program that opens every `mime` file (`~/.config/mimeapps.list`, which
/// xdg-open and the desktop's other programs read too).
pub fn set_default(mime: &str, id: &str) -> Result<PathBuf, String> {
    let path = directories::BaseDirs::new()
        .map(|b| b.config_dir().join("mimeapps.list"))
        .ok_or(crate::i18n::text("no home folder", "Nema ličnog foldera"))?;
    set_default_in(&path, mime, id)?;
    Ok(path)
}

pub fn set_default_in(path: &Path, mime: &str, id: &str) -> Result<(), String> {
    if mime.is_empty() || mime.contains(['=', '\n', '[']) || id.contains(['=', ';', '\n']) {
        return Err(crate::i18n::text(
            "invalid file type or program",
            "Neispravan tip fajla ili program",
        )
        .into());
    }
    let old = fs::read_to_string(path).unwrap_or_default();
    let new = with_default(&old, mime, id);
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("list.tmp");
    fs::write(&tmp, new).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

// ───────────────────────── launching ─────────────────────────

/// Split an `Exec=` line into words (double quotes and backslash escapes, no shell).
pub(crate) fn split_exec(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

/// `(program, args)` with the field codes replaced by `path`. Never goes through a shell,
/// so odd file names cannot inject anything.
pub fn command_for(app: &App, path: &Path) -> Option<(String, Vec<String>)> {
    let p = path.to_string_lossy();
    let mut words = Vec::new();
    for w in split_exec(&app.exec) {
        let mut out = String::new();
        let mut it = w.chars();
        while let Some(c) = it.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('f' | 'F' | 'u' | 'U') => out.push_str(&p),
                Some('%') => out.push('%'),
                _ => {} // %i %c %k … : dropped
            }
        }
        // a word that was only a dropped code (e.g. `%i`) disappears entirely
        if !out.is_empty() || !w.contains('%') {
            words.push(out);
        }
    }
    let mut it = words.into_iter();
    let prog = it.next()?;
    Some((prog, it.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exec: &str) -> App {
        App {
            id: "x.desktop".into(),
            name: "X".into(),
            exec: exec.into(),
            is_default: false,
        }
    }

    #[test]
    fn exec_field_codes() {
        let (p, a) = command_for(&app("gimp-2.10 %U"), Path::new("/tmp/a b.png")).unwrap();
        assert_eq!(p, "gimp-2.10");
        assert_eq!(a, ["/tmp/a b.png"]);

        let (p, a) = command_for(
            &app(r#"env "FOO=bar baz" mpv --force-window --icon=%i %f"#),
            Path::new("/m.mp4"),
        )
        .unwrap();
        assert_eq!(p, "env");
        assert_eq!(
            a,
            ["FOO=bar baz", "mpv", "--force-window", "--icon=", "/m.mp4"]
        );

        let (_, a) = command_for(&app("tool 100%% %i %f"), Path::new("/f")).unwrap();
        assert_eq!(a, ["100%", "/f"]);
    }

    #[test]
    fn hostile_file_name_is_one_argument() {
        let (_, a) = command_for(&app("viewer %f"), Path::new("/t/$(rm -rf ~); x.txt")).unwrap();
        assert_eq!(a, ["/t/$(rm -rf ~); x.txt"]);
    }

    #[test]
    fn mimeapps_sections() {
        let t = "[Default Applications]\ntext/plain=kate.desktop;gedit.desktop;\n\
                 [Added Associations]\ntext/plain=code.desktop;\n\
                 [Removed Associations]\ntext/plain=nano.desktop;\nimage/png=gimp.desktop;\n";
        let p = parse_mimeapps(t, "text/plain");
        assert_eq!(p.default, ["kate.desktop", "gedit.desktop"]);
        assert_eq!(p.added, ["code.desktop"]);
        assert_eq!(p.removed, ["nano.desktop"]);
    }

    fn write_desktop(dir: &Path, id: &str, name: &str, mimes: &str, extra: &str) {
        let apps = dir.join("applications");
        fs::create_dir_all(&apps).unwrap();
        fs::write(
            apps.join(id),
            format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec={name} %f\nMimeType={mimes}\n{extra}\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn lookup_orders_and_filters() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        write_desktop(d, "zed.desktop", "Zed", "text/plain;", "");
        write_desktop(d, "alpha.desktop", "Alpha", "text/plain;", "");
        write_desktop(d, "viewer.desktop", "Viewer", "image/png;", "");
        write_desktop(d, "term.desktop", "Term", "text/plain;", "Terminal=true");
        write_desktop(d, "gone.desktop", "Gone", "text/plain;", "");
        let prefs = Prefs {
            default: vec!["zed.desktop".into()],
            added: vec![],
            removed: vec!["gone.desktop".into()],
        };
        let apps = apps_in(&[d.to_path_buf()], "text/plain", &prefs);
        let names: Vec<_> = apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["Zed", "Alpha"]);
        assert!(apps[0].is_default && !apps[1].is_default);

        // text/markdown falls back to text/plain handlers
        let md = apps_in(&[d.to_path_buf()], "text/markdown", &Prefs::default());
        assert!(md.iter().any(|a| a.name == "Alpha"));
    }

    #[test]
    fn mime_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let png = tmp.path().join("a.png");
        fs::write(&png, b"x").unwrap();
        assert_eq!(mime_of(&png), "image/png");
        let noext = tmp.path().join("README");
        fs::write(&noext, "hello žćč\n").unwrap();
        assert_eq!(mime_of(&noext), "text/plain");
        let bin = tmp.path().join("blob");
        fs::write(&bin, [0u8, 1, 2, 255]).unwrap();
        assert_eq!(mime_of(&bin), "application/octet-stream");
        assert_eq!(mime_of(tmp.path()), "inode/directory");
    }

    #[test]
    fn default_app_is_written_without_touching_the_rest() {
        let text = "[Added Associations]\napplication/pdf=evince.desktop;\n\n[Default Applications]\ntext/plain=gedit.desktop;\napplication/pdf=evince.desktop;\nimage/png=eog.desktop;\n";
        let out = with_default(text, "application/pdf", "okular.desktop");
        assert!(out.contains("[Added Associations]\napplication/pdf=evince.desktop;"));
        assert!(out.contains("application/pdf=okular.desktop;"));
        assert_eq!(out.matches("application/pdf=").count(), 2); // added + the new default
        assert!(
            out.contains("text/plain=gedit.desktop;") && out.contains("image/png=eog.desktop;")
        );
        assert_eq!(
            parse_mimeapps(&out, "application/pdf").default,
            ["okular.desktop"]
        );
        // no section yet / empty file
        let o2 = with_default(
            "[Added Associations]\nx/y=a.desktop;\n",
            "video/mp4",
            "mpv.desktop",
        );
        assert!(o2.ends_with("[Default Applications]\nvideo/mp4=mpv.desktop;\n"));
        assert_eq!(
            with_default("", "a/b", "c.desktop"),
            "[Default Applications]\na/b=c.desktop;\n"
        );
        // a section after Default Applications: the new line stays inside the right section
        let o3 = with_default(
            "[Default Applications]\nx/y=q.desktop;\n[Removed Associations]\nz/w=r.desktop;\n",
            "a/b",
            "c.desktop",
        );
        assert_eq!(parse_mimeapps(&o3, "a/b").default, ["c.desktop"]);
        assert!(parse_mimeapps(&o3, "a/b").removed.is_empty());
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("cfg/mimeapps.list");
        set_default_in(&f, "a/b", "c.desktop").unwrap();
        assert!(set_default_in(&f, "a/b\n[x]", "c.desktop").is_err());
        assert_eq!(
            parse_mimeapps(&fs::read_to_string(&f).unwrap(), "a/b").default,
            ["c.desktop"]
        );
    }
}
