//! External helpers the file manager launches: a terminal emulator ("Open terminal here")
//! and an archive manager ("Compress…", "Extract here"), plus the little settings file that
//! remembers which ones the user prefers.
//!
//! Everything that builds a command line is a pure function (the "is this program installed?"
//! check is passed in), so it is unit-tested without any of the programs being present.
//! Nothing goes through a shell: file names are always separate arguments.

use crate::{apps::split_exec, ops::unique_dest};
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

// ───────────────────────── settings ─────────────────────────

/// `""` always means "detect automatically".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub columns: crate::columns::Columns,
    pub actions: Vec<String>,
    /// a program name from [`TERMINALS`], or `"custom"` (then `terminal_custom` is used)
    pub terminal: String,
    /// command template for `terminal = custom`; `{dir}` is replaced by the folder
    pub terminal_custom: String,
    /// a name from [`ARCHIVERS`], or `"builtin"`
    pub archiver: String,
    /// templates for `archiver = custom`: `{files}` (many args), `{dir}`, `{archive}`
    pub archiver_compress: String,
    pub archiver_extract: String,
    /// `""`/`dark` or `light`
    pub theme: String,
    /// `details` (default), `list`, `icons`, `thumbs`
    pub serbian: bool,
    pub default_view: String,
    /// freedesktop icon theme directory name; `""` = the built-in line icons
    pub icon_theme: String,
    pub start_dual: bool,
    pub show_hidden: bool,
    /// drops between panes move/copy at once instead of asking
    pub drop_no_ask: bool,
    /// start with a fresh window instead of the tabs open at the last exit
    pub no_restore_tabs: bool,
    /// folders shown in Gallery, `;`-separated; `""` = the XDG Pictures folder
    pub gallery_folders: String,
    /// sidebar width in px; 0 = the default
    pub sidebar_width: u32,
    /// the sidebar's edge can't be dragged
    pub sidebar_fixed: bool,
    /// how dates are written: `""` = 2026-12-09 08:36, `dmy`, `dmy-slash`, `mdy` (see [`crate::fmt::DateStyle`])
    pub date_format: String,
    /// `""` = KiB/MiB (1024), `decimal` = kB/MB (1000), `windows` = KB/MB counted by 1024
    pub size_units: String,
    /// Delete asks before moving to the trash
    pub confirm_trash: bool,
    /// no picture thumbnails in the Icons / Thumbnails views (the Gallery always has them)
    pub no_thumbnails: bool,
    /// pictures bigger than this many MB get no thumbnail; 0 = the default (64)
    pub thumb_max_mb: u32,
    pub ui_scale: u32,
    pub tile_width: u32,
    /// the tab bar is hidden while a pane has only one tab
    pub hide_single_tab: bool,
}

impl Settings {
    pub const SIDEBAR_DEFAULT: u32 = 210;
    pub const SIDEBAR_MIN: u32 = 150;
    pub const SIDEBAR_MAX: u32 = 480;

    pub const THUMB_MAX_MB_DEFAULT: u32 = 64;

    /// Make the display choices (date style, size units, thumbnail limits) take effect.
    pub fn apply_globals(&self) {
        crate::fmt::set_date_style(crate::fmt::DateStyle::from_id(&self.date_format));
        crate::fmt::set_size_units(crate::fmt::SizeUnits::from_id(&self.size_units));
        crate::thumbs::set_enabled(!self.no_thumbnails);
        let mb = if self.thumb_max_mb == 0 {
            Self::THUMB_MAX_MB_DEFAULT
        } else {
            self.thumb_max_mb.clamp(1, 2048)
        };
        crate::thumbs::set_max_source_bytes(u64::from(mb) * 1024 * 1024);
    }

    /// The sidebar width to use (the default, or the saved one within limits).
    pub fn sidebar_px(&self) -> u32 {
        if self.sidebar_width == 0 {
            Self::SIDEBAR_DEFAULT
        } else {
            self.sidebar_width
                .clamp(Self::SIDEBAR_MIN, Self::SIDEBAR_MAX)
        }
    }
}

impl Settings {
    pub fn scale_percent(&self) -> u32 {
        if self.ui_scale == 0 {
            100
        } else {
            self.ui_scale.clamp(80, 150)
        }
    }
    pub fn tile_px(&self) -> u32 {
        if self.tile_width == 0 {
            112
        } else {
            self.tile_width.clamp(80, 224)
        }
    }
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let v = v.trim().to_owned();
            match k.trim() {
                "action" if action_parts(&v).is_some() => s.actions.push(v),
                "terminal" => s.terminal = v,
                "terminal-custom" => s.terminal_custom = v,
                "archiver" => s.archiver = v,
                "archiver-compress" => s.archiver_compress = v,
                "archiver-extract" => s.archiver_extract = v,
                "theme" => s.theme = v,
                "language" => s.serbian = v == "sr_Latn",
                "default-view" => s.default_view = v,
                "icon-theme" => s.icon_theme = v,
                "start-dual" => s.start_dual = v == "true",
                "show-hidden" => s.show_hidden = v == "true",
                "drop-no-ask" => s.drop_no_ask = v == "true",
                "restore-tabs" => s.no_restore_tabs = v == "false",
                "gallery-folders" => s.gallery_folders = v,
                "columns" => s.columns = crate::columns::Columns::parse(&v).unwrap_or_default(),
                "sidebar-width" => s.sidebar_width = v.parse().unwrap_or(0),
                "sidebar-resizable" => s.sidebar_fixed = v == "false",
                "date-format" => s.date_format = v,
                "size-units" => s.size_units = v,
                "confirm-trash" => s.confirm_trash = v == "true",
                "thumbnails" => s.no_thumbnails = v == "false",
                "ui-scale" => s.ui_scale = v.parse().unwrap_or(0),
                "tile-width" => s.tile_width = v.parse().unwrap_or(0),
                "thumbnail-max-mb" => s.thumb_max_mb = v.parse().unwrap_or(0),
                "hide-single-tab" => s.hide_single_tab = v == "true",
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        format!(
            "# WaveFiles settings (edited from the Settings dialog, Ctrl+,)\n\
             terminal = {}\nterminal-custom = {}\narchiver = {}\n\
             archiver-compress = {}\narchiver-extract = {}\n\
             theme = {}\nlanguage = {}\ndefault-view = {}\nicon-theme = {}\nstart-dual = {}\nshow-hidden = {}\ndrop-no-ask = {}\nrestore-tabs = {}\ngallery-folders = {}\n\
             columns = {}\nsidebar-width = {}\nsidebar-resizable = {}\n\
             date-format = {}\nsize-units = {}\nconfirm-trash = {}\nthumbnails = {}\nui-scale = {}\ntile-width = {}\nthumbnail-max-mb = {}\nhide-single-tab = {}\n{}",
            self.terminal,
            self.terminal_custom,
            self.archiver,
            self.archiver_compress,
            self.archiver_extract,
            self.theme,
            if self.serbian {"sr_Latn"} else {"en"},
            self.default_view,
            self.icon_theme,
            self.start_dual,
            self.show_hidden,
            self.drop_no_ask,
            !self.no_restore_tabs,
            self.gallery_folders,
            self.columns,
            self.sidebar_width,
            !self.sidebar_fixed,
            self.date_format,
            self.size_units,
            self.confirm_trash,
            !self.no_thumbnails,
            self.ui_scale,self.tile_width,self.thumb_max_mb,
            self.hide_single_tab,
            self.actions.iter().filter(|a| action_parts(a).is_some()).map(|a|format!("action = {a}\n")).collect::<String>()
        )
    }

    pub fn path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "slintcommander")
            .map(|d| d.config_dir().join("settings.conf"))
    }

    pub fn load() -> Settings {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|t| Settings::parse(&t))
            .unwrap_or_default()
    }

    /// Written to a temp file first and renamed, so a crash never leaves half a config.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or(crate::i18n::text(
            "no config directory",
            "Nema foldera za podešavanja",
        ))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, self.to_text()).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

/// Is `name` an executable file somewhere on `$PATH`?
/// Helpers that open a small window with the files in it, which *can* be dragged into other
/// programs (a browser upload, an audio player…): the toolkit this file manager is built on
/// cannot start a drag towards another application yet.
pub const DRAGOUT_TOOLS: &[&str] = &["ripdrag", "dragon-drop", "dragon", "xdragon"];

/// `<tool> -a -x -- /abs/file…`: all files in one window, which closes after a drop.
pub fn dragout_cmd(files: &[std::path::PathBuf], has: impl Fn(&str) -> bool) -> Option<Cmd> {
    let tool = DRAGOUT_TOOLS.iter().find(|t| has(t))?;
    let mut args = vec!["-a".to_owned(), "-x".to_owned(), "--".to_owned()];
    args.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
    Some(Cmd {
        prog: (*tool).to_owned(),
        args,
    })
}

pub fn on_path(name: &str) -> bool {
    if name.contains('/') {
        return is_executable(Path::new(name));
    }
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| is_executable(&d.join(name))))
        .unwrap_or(false)
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub prog: String,
    pub args: Vec<String>,
}

/// Parse before substitution so path contents never become syntax.
pub fn action_parts(line: &str) -> Option<(&str, Cmd)> {
    if line.chars().any(char::is_control) {
        return None;
    }
    let (name, template) = line.split_once('=')?;
    let name = name.trim();
    let mut quoted = false;
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                chars.next()?;
            }
            _ => {}
        }
    }
    let mut words = split_exec(template).into_iter();
    let prog = words.next()?;
    if quoted
        || name.is_empty()
        || name == "-"
        || prog.trim().is_empty()
        || prog.contains('%')
        || (prog.contains('/') && !Path::new(&prog).is_absolute())
    {
        return None;
    }
    let args: Vec<_> = words.collect();
    if args
        .iter()
        .any(|a| a.contains('%') && a != "%f" && a != "%d")
    {
        return None;
    }
    Some((name, Cmd { prog, args }))
}

pub fn action_command<'a>(line: &'a str, dir: &Path, files: &[PathBuf]) -> Option<(&'a str, Cmd)> {
    let (name, mut cmd) = action_parts(line)?;
    for arg in &mut cmd.args {
        match arg.as_str() {
            "%d" => *arg = dir.to_str()?.to_owned(),
            "%f" => {
                let [file] = files else { return None };
                *arg = file.to_str()?.to_owned();
            }
            _ => {}
        }
    }
    Some((name, cmd))
}

impl Cmd {
    fn new(prog: &str, args: impl IntoIterator<Item = String>) -> Cmd {
        Cmd {
            prog: prog.to_owned(),
            args: args.into_iter().collect(),
        }
    }
}

/// One row of a combo box: stored id and what the user reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

fn choice(id: &str, label: &str) -> Choice {
    Choice {
        id: id.into(),
        label: label.into(),
    }
}

// ───────────────────────── terminals ─────────────────────────

/// (program, extra arguments that start it in `{dir}`). Programs without a flag
/// (xterm, st, urxvt) rely on the working directory of the spawned process, which we
/// always set as well.
pub const TERMINALS: &[(&str, &[&str])] = &[
    ("foot", &["--working-directory={dir}"]),
    ("alacritty", &["--working-directory", "{dir}"]),
    ("kitty", &["--directory", "{dir}"]),
    ("wezterm", &["start", "--cwd", "{dir}"]),
    ("ghostty", &["--working-directory={dir}"]),
    ("konsole", &["--workdir", "{dir}"]),
    ("gnome-terminal", &["--working-directory={dir}"]),
    ("xfce4-terminal", &["--working-directory={dir}"]),
    ("lxterminal", &["--working-directory={dir}"]),
    ("qterminal", &["--workdir", "{dir}"]),
    ("terminator", &["--working-directory={dir}"]),
    ("tilix", &["--working-directory={dir}"]),
    ("sakura", &["--working-directory={dir}"]),
    ("xterm", &[]),
    ("st", &[]),
    ("urxvt", &[]),
];

fn subst(template: &str, dir: &str) -> String {
    template.replace("{dir}", dir)
}

/// The terminals worth offering in Settings: the installed ones, then the saved one if it is
/// not installed (so opening Settings never silently drops it), then "Custom…".
pub fn terminal_choices(current: &str, has: &dyn Fn(&str) -> bool) -> Vec<Choice> {
    let mut v = vec![choice("", crate::i18n::text("Auto-detect", "Automatski"))];
    for (name, _) in TERMINALS {
        if has(name) {
            v.push(choice(name, name));
        }
    }
    let known = |id: &str| v.iter().any(|c| c.id == id);
    if !current.is_empty() && current != "custom" && !known(current) {
        v.push(choice(
            current,
            &crate::local_format!("{current} (not found)", "{current} (nije pronađen)"),
        ));
    }
    v.push(choice(
        "custom",
        crate::i18n::text("Custom command…", "Prilagođena komanda…"),
    ));
    v
}

/// What to run for "Open terminal here" in `dir`.
/// Auto order: `$TERMINAL`, `xdg-terminal-exec`, then the first installed from [`TERMINALS`].
/// The terminal command extended to run `program` in it (`Terminal=true` launchers):
/// most terminals take `-e prog args…`, a few take the command as plain arguments.
pub fn terminal_running(term: Cmd, program: &[String]) -> Cmd {
    let mut c = term;
    let name = std::path::Path::new(&c.prog)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match name.as_str() {
        "foot" | "footclient" | "kitty" | "wezterm" => {}
        "gnome-terminal" | "kgx" | "ptyxis" => c.args.push("--".into()),
        _ => c.args.push("-e".into()),
    }
    c.args.extend(program.iter().cloned());
    c
}

pub fn terminal_command(
    s: &Settings,
    dir: &Path,
    env_terminal: Option<&str>,
    has: &dyn Fn(&str) -> bool,
) -> Result<Cmd, String> {
    let d = dir.to_string_lossy();
    let from_table = |name: &str| -> Option<Cmd> {
        let (_, args) = TERMINALS.iter().find(|(n, _)| *n == name)?;
        Some(Cmd::new(name, args.iter().map(|a| subst(a, &d))))
    };
    match s.terminal.as_str() {
        "custom" => {
            let words = split_exec(&s.terminal_custom);
            let (prog, rest) = words.split_first().ok_or(crate::i18n::text(
                "Custom terminal command is empty — set it in Settings",
                "Unesi komandu za terminal u podešavanjima",
            ))?;
            Ok(Cmd::new(prog, rest.iter().map(|w| subst(w, &d))))
        }
        "" => {
            if let Some(t) = env_terminal.map(str::trim).filter(|t| !t.is_empty()) {
                let words = split_exec(t);
                if let Some((prog, rest)) = words.split_first() {
                    if has(prog) {
                        // a known name gets its working-directory flag, anything else
                        // starts in the process cwd
                        let base = Path::new(prog)
                            .file_name()
                            .and_then(OsStr::to_str)
                            .unwrap_or(prog);
                        let mut c = from_table(base).unwrap_or_else(|| Cmd::new(prog, []));
                        c.prog = prog.clone();
                        let mut args: Vec<String> = rest.to_vec();
                        args.extend(c.args);
                        c.args = args;
                        return Ok(c);
                    }
                }
            }
            if has("xdg-terminal-exec") {
                return Ok(Cmd::new("xdg-terminal-exec", []));
            }
            TERMINALS
                .iter()
                .find(|(n, _)| has(n))
                .and_then(|(n, _)| from_table(n))
                .ok_or_else(|| {
                    crate::i18n::text("No terminal emulator found — install one or choose it in Settings (Ctrl+,)", "Nema terminala. Instaliraj ga ili izaberi u podešavanjima (Ctrl+,)")
                        .to_owned()
                })
        }
        name => {
            if !has(name) {
                return Err(crate::local_format!(
                    "Terminal `{name}` is not installed (Settings, Ctrl+,)",
                    "Terminal „{name}“ nije instaliran (Podešavanja, Ctrl+,)"
                ));
            }
            from_table(name).ok_or_else(|| {
                crate::local_format!("Unknown terminal `{name}`", "Nepoznat terminal „{name}“")
            })
        }
    }
}

// ───────────────────────── archivers ─────────────────────────

/// GUI archive managers, in auto-detect order.
/// `(program, compress prefix, extract prefix)` — compress takes `prefix… FILES…` and the
/// program asks for the archive name itself; extract takes `prefix… ARCHIVE`.
/// Flags verified against the manuals of file-roller, ark and xarchiver.
const ARCHIVERS: &[(&str, &[&str], &[&str])] = &[
    ("file-roller", &["--add"], &["--extract-here"]),
    (
        "ark",
        &["--add"],
        &["--batch", "--autodestination", "--autosubfolder"],
    ),
    ("engrampa", &["--add"], &["--extract-here"]),
    ("xarchiver", &["--compress"], &["--extract-to={dir}"]),
];

pub const BUILTIN: &str = "builtin";
pub const CUSTOM: &str = "custom";

/// Command-line tools for the window-less mode, in preference order.
fn builtin_tools(has: &dyn Fn(&str) -> bool) -> (Option<&'static str>, Option<&'static str>) {
    // (extractor, compressor)
    let x = ["bsdtar", "7z", "7zz", "7za", "unzip"]
        .into_iter()
        .find(|t| has(t));
    let c = ["bsdtar", "zip", "7z", "7zz", "7za"]
        .into_iter()
        .find(|t| has(t));
    (x, c)
}

pub fn archiver_choices(current: &str, has: &dyn Fn(&str) -> bool) -> Vec<Choice> {
    let mut v = vec![choice("", crate::i18n::text("Auto-detect", "Automatski"))];
    for (name, _, _) in ARCHIVERS {
        if has(name) {
            v.push(choice(name, name));
        }
    }
    let known = |id: &str| v.iter().any(|c| c.id == id);
    if !current.is_empty() && current != BUILTIN && current != CUSTOM && !known(current) {
        v.push(choice(
            current,
            &crate::local_format!("{current} (not found)", "{current} (nije pronađen)"),
        ));
    }
    v.push(choice(
        BUILTIN,
        crate::i18n::text(
            "Built-in (no window: bsdtar / 7z / zip)",
            "Ugrađeni (bez prozora, bsdtar / 7z / zip)",
        ),
    ));
    v.push(choice(
        CUSTOM,
        crate::i18n::text("Custom command…", "Prilagođena komanda…"),
    ));
    v
}

/// What an archive action will do after the choice (auto resolved).
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// start this GUI program and forget about it
    Gui(Cmd),
    /// do it ourselves with command-line tools
    Builtin,
}

fn resolve_archiver(s: &Settings, has: &dyn Fn(&str) -> bool) -> Result<&'static str, String> {
    let want = s.archiver.as_str();
    if want == CUSTOM {
        return Ok(CUSTOM);
    }
    if want == BUILTIN {
        let (x, c) = builtin_tools(has);
        return if x.is_some() || c.is_some() {
            Ok(BUILTIN)
        } else {
            Err(crate::i18n::text(
                "Built-in archiving needs bsdtar, 7z or zip/unzip installed",
                "Za ugrađeno pakovanje potreban je bsdtar, 7z ili zip/unzip",
            )
            .into())
        };
    }
    if !want.is_empty() {
        return ARCHIVERS
            .iter()
            .find(|(n, _, _)| *n == want && has(n))
            .map(|(n, _, _)| *n)
            .ok_or_else(|| {
                crate::local_format!(
                    "Archiver `{want}` is not installed (Settings, Ctrl+,)",
                    "Program za arhive „{want}“ nije instaliran (Podešavanja, Ctrl+,)"
                )
            });
    }
    if let Some((n, _, _)) = ARCHIVERS.iter().find(|(n, _, _)| has(n)) {
        return Ok(n);
    }
    let (x, c) = builtin_tools(has);
    if x.is_some() || c.is_some() {
        return Ok(BUILTIN);
    }
    Err(crate::i18n::text(
        "No archive manager found — install file-roller, ark or bsdtar",
        "Nema programa za arhive. Instaliraj file-roller, ark ili bsdtar",
    )
    .into())
}

/// Expand a user template. `{files}` becomes one argument per file, `{archive}` / `{dir}` are
/// substituted inside any word. A template without `{files}` / `{archive}` gets them appended.
fn custom_cmd(
    template: &str,
    what: &str,
    files: &[PathBuf],
    archive: Option<&Path>,
    dir: &Path,
) -> Result<Cmd, String> {
    let words = split_exec(template);
    let (prog, rest) = words.split_first().ok_or_else(|| {
        crate::local_format!(
            "Custom {what} command is empty — set it in Settings (Ctrl+,)",
            "Komanda nije zadata. Unesi je u podešavanjima (Ctrl+,)"
        )
    })?;
    let d = dir.to_string_lossy();
    let a = archive.map(|a| a.to_string_lossy().into_owned());
    let mut args = Vec::new();
    let mut used = false;
    for w in rest {
        if w == "{files}" {
            args.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
            used = true;
        } else {
            used |= w.contains("{archive}");
            let w = subst(w, &d);
            args.push(match &a {
                Some(a) => w.replace("{archive}", a),
                None => w,
            });
        }
    }
    if !used {
        match &a {
            Some(a) => args.push(a.clone()),
            None => args.extend(files.iter().map(|f| f.to_string_lossy().into_owned())),
        }
    }
    Ok(Cmd {
        prog: prog.clone(),
        args,
    })
}

pub fn compress_plan(
    s: &Settings,
    files: &[PathBuf],
    has: &dyn Fn(&str) -> bool,
) -> Result<Plan, String> {
    let which = resolve_archiver(s, has)?;
    if which == CUSTOM {
        let dir = files
            .first()
            .and_then(|f| f.parent())
            .unwrap_or(Path::new("/"));
        return custom_cmd(&s.archiver_compress, "compress", files, None, dir).map(Plan::Gui);
    }
    if which == BUILTIN {
        return Ok(Plan::Builtin);
    }
    let (_, pre, _) = ARCHIVERS
        .iter()
        .find(|(n, _, _)| *n == which)
        .ok_or("archiver")?;
    let mut args: Vec<String> = pre.iter().map(|a| (*a).to_owned()).collect();
    args.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
    Ok(Plan::Gui(Cmd::new(which, args)))
}

/// One command per archive (xarchiver takes only one at a time).
pub fn extract_plan(
    s: &Settings,
    archive: &Path,
    dest_dir: &Path,
    has: &dyn Fn(&str) -> bool,
) -> Result<Plan, String> {
    let which = resolve_archiver(s, has)?;
    if which == CUSTOM {
        return custom_cmd(&s.archiver_extract, "extract", &[], Some(archive), dest_dir)
            .map(Plan::Gui);
    }
    if which == BUILTIN {
        return Ok(Plan::Builtin);
    }
    let (_, _, pre) = ARCHIVERS
        .iter()
        .find(|(n, _, _)| *n == which)
        .ok_or("archiver")?;
    let d = dest_dir.to_string_lossy();
    let mut args: Vec<String> = pre.iter().map(|a| subst(a, &d)).collect();
    args.push(archive.to_string_lossy().into_owned());
    Ok(Plan::Gui(Cmd::new(which, args)))
}

// ───────────────────────── system clipboard (files for other applications) ─────────────────────────

fn percent_encode_path(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for b in p.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `text/uri-list` body: one `file://` URI per line (CRLF, as the spec says).
pub fn uri_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("file://{}\r\n", percent_encode_path(&p.to_string_lossy())))
        .collect()
}

/// Program that reads stdin and offers it as `text/uri-list` on the clipboard:
/// `wl-copy` on Wayland, `xclip` on X11. `None` when neither is installed.
/// Plain-text clipboard writer (for "Copy as path").
/// The program that puts text on the clipboard of this session, if it is installed: wl-copy
/// on Wayland, xclip on X11. Never the other one (xclip under Wayland fills XWayland's
/// clipboard, which Wayland programs may not see). `None`: the window copies it itself.
pub fn text_clipboard_cmd(has: &dyn Fn(&str) -> bool, wayland: bool) -> Option<Cmd> {
    if wayland {
        has("wl-copy").then(|| Cmd::new("wl-copy", Vec::<String>::new()))
    } else {
        has("xclip").then(|| Cmd::new("xclip", ["-selection", "clipboard", "-i"].map(String::from)))
    }
}

/// One path per line; a path with spaces or shell characters is put in single quotes
/// (ready for a terminal), anything else as is.
pub fn paths_as_text(paths: &[std::path::PathBuf]) -> String {
    paths
        .iter()
        .map(|p| shell_quote(p.as_os_str()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A path as a shell word. Plain names stay as they are, others get '…'. A name with a
/// control character (a newline would run a command when pasted into a terminal) or bytes
/// that are not UTF-8 becomes $'…' with escapes, which bash and zsh read back exactly.
pub fn shell_quote(os: &std::ffi::OsStr) -> String {
    use std::os::unix::ffi::OsStrExt;
    let bytes = os.as_bytes();
    match os.to_str() {
        Some(s)
            if s.chars()
                .all(|c| c.is_alphanumeric() || "/._-+,:@%=".contains(c))
                && !s.is_empty() =>
        {
            s.to_owned()
        }
        Some(s) if !s.chars().any(char::is_control) => format!("'{}'", s.replace('\'', "'\\''")),
        _ => {
            let mut out = String::from("$'");
            for chunk in bytes.utf8_chunks() {
                for c in chunk.valid().chars() {
                    match c {
                        '\\' => out.push_str("\\\\"),
                        '\'' => out.push_str("\\'"),
                        '\n' => out.push_str("\\n"),
                        '\t' => out.push_str("\\t"),
                        c if c.is_control() => {
                            let mut buf = [0u8; 4];
                            for b in c.encode_utf8(&mut buf).bytes() {
                                out.push_str(&format!("\\x{b:02x}"));
                            }
                        }
                        c => out.push(c),
                    }
                }
                for b in chunk.invalid() {
                    out.push_str(&format!("\\x{b:02x}"));
                }
            }
            out.push('\'');
            out
        }
    }
}

pub fn clipboard_cmd(has: &dyn Fn(&str) -> bool, wayland: bool) -> Option<Cmd> {
    let wl = || {
        has("wl-copy")
            .then(|| Cmd::new("wl-copy", ["--type".to_owned(), "text/uri-list".to_owned()]))
    };
    let xc = || {
        has("xclip").then(|| {
            Cmd::new(
                "xclip",
                ["-selection", "clipboard", "-t", "text/uri-list", "-i"].map(String::from),
            )
        })
    };
    if wayland {
        wl().or_else(xc)
    } else {
        xc().or_else(wl)
    }
}

// ───────────────────────── archive names ─────────────────────────

const ARCHIVE_EXTS: &[&str] = &[
    "zip", "tar", "tgz", "tbz", "tbz2", "txz", "tzst", "gz", "bz2", "xz", "zst", "7z", "rar",
    "iso", "cab", "jar", "war", "lz", "lzma", "deb", "rpm", "cbz", "cbr",
];

pub fn is_archive_name(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(stem, e)| !stem.is_empty() && ARCHIVE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
        .unwrap_or(false)
}

/// `photos.tar.gz` → `photos`, `a.zip` → `a`, `x.y.zip` → `x.y`.
pub fn archive_stem(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for double in [
        ".tar.gz",
        ".tar.bz2",
        ".tar.xz",
        ".tar.zst",
        ".tar.lz",
        ".tar.lzma",
    ] {
        if lower.ends_with(double) && name.len() > double.len() {
            return name[..name.len() - double.len()].to_owned();
        }
    }
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_owned(),
        _ => name.to_owned(),
    }
}

// ───────────────────────── built-in (window-less) mode ─────────────────────────

/// Extraction command into an existing, empty `dest`.
pub fn builtin_extract_cmd(has: &dyn Fn(&str) -> bool, archive: &Path, dest: &Path) -> Option<Cmd> {
    let (x, _) = builtin_tools(has);
    let a = archive.to_string_lossy().into_owned();
    let d = dest.to_string_lossy().into_owned();
    Some(match x? {
        "bsdtar" => Cmd::new("bsdtar", ["-xf".to_owned(), a, "-C".to_owned(), d]),
        "unzip" => Cmd::new("unzip", ["-q".to_owned(), a, "-d".to_owned(), d]),
        sz => Cmd::new(sz, ["x".to_owned(), "-y".to_owned(), format!("-o{d}"), a]),
    })
}

/// Compression command creating `out` (its extension picks the format for bsdtar) from
/// `names`, which live in `dir` (the command runs with `dir` as working directory).
pub fn builtin_compress_cmd(
    has: &dyn Fn(&str) -> bool,
    out: &Path,
    names: &[String],
) -> Option<Cmd> {
    let (_, c) = builtin_tools(has);
    let o = out.to_string_lossy().into_owned();
    Some(match c? {
        "bsdtar" => {
            let mut a = vec!["-a".to_owned(), "-cf".to_owned(), o];
            a.extend(names.iter().cloned());
            Cmd::new("bsdtar", a)
        }
        "zip" => {
            let mut a = vec!["-qr".to_owned(), o];
            a.extend(names.iter().cloned());
            Cmd::new("zip", a)
        }
        sz => {
            let mut a = vec!["a".to_owned(), o];
            a.extend(names.iter().cloned());
            Cmd::new(sz, a)
        }
    })
}

/// Blocking: runs a built-in command (worker thread only). Returns stderr's first line on failure.
fn run_blocking(cmd: &Cmd, cwd: &Path) -> Result<(), String> {
    let out = std::process::Command::new(&cmd.prog)
        .args(&cmd.args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| {
            crate::local_format!(
                "cannot run `{}`: {e}",
                "Ne mogu da pokrenem „{}“ — {e}",
                cmd.prog
            )
        })?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().next().map(str::to_owned).unwrap_or_else(|| {
            crate::local_format!(
                "`{}` failed ({})",
                "Pokretanje programa „{}“ nije uspelo ({})",
                cmd.prog,
                out.status
            )
        }))
    }
}

/// Compress `items` (all in the same folder) to a new `.zip` next to them. Never overwrites.
/// Returns the archive path.
pub fn builtin_compress(items: &[PathBuf]) -> Result<PathBuf, String> {
    let first = items.first().ok_or(crate::i18n::text(
        "nothing selected",
        "Nijedna stavka nije označena",
    ))?;
    let dir = first.parent().ok_or(crate::i18n::text(
        "no parent folder",
        "Nema nadređenog foldera",
    ))?;
    // "./" in front of every name: a file called `-TT=cmd`, `--use-compress-program=…` or
    // `@list` must reach zip / bsdtar / 7z as a path, never as an option.
    let names: Vec<String> = items
        .iter()
        .filter_map(|p| p.file_name().map(|n| format!("./{}", n.to_string_lossy())))
        .collect();
    if names.is_empty() {
        return Err(crate::i18n::text("nothing to compress", "Nema stavki za pakovanje").into());
    }
    let base = if items.len() == 1 {
        names[0].trim_start_matches("./").to_owned()
    } else {
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "archive".into())
    };
    let out = unique_dest(dir, OsStr::new(&format!("{base}.zip")));
    let cmd = builtin_compress_cmd(&on_path, &out, &names).ok_or(crate::i18n::text(
        "install bsdtar, zip or 7z to compress",
        "Za pakovanje instaliraj bsdtar, zip ili 7z",
    ))?;
    match run_blocking(&cmd, dir) {
        Ok(()) => Ok(out),
        Err(e) => {
            let _ = fs::remove_file(&out); // no half-written archive left behind
            Err(e)
        }
    }
}

/// `base`, else `base (2)`, `base (3)`… — the first name that does not exist yet.
fn unique_dir(dir: &Path, base: &str) -> PathBuf {
    let first = dir.join(base);
    if fs::symlink_metadata(&first).is_err() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{base} ({n})")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .unwrap()
}

/// Extract `archive` into a new folder named after it, next to it. Returns that folder.
/// (A fresh folder, never the current one: an archive without a top-level folder would
/// otherwise scatter its files among yours.)
pub fn builtin_extract(archive: &Path) -> Result<PathBuf, String> {
    let dir = archive.parent().ok_or(crate::i18n::text(
        "no parent folder",
        "Nema nadređenog foldera",
    ))?;
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or(crate::i18n::text("bad name", "Neispravan naziv"))?;
    let dest = unique_dir(dir, &archive_stem(&name));
    fs::create_dir(&dest).map_err(|e| e.to_string())?;
    let cmd = builtin_extract_cmd(&on_path, archive, &dest).ok_or(crate::i18n::text(
        "install bsdtar, 7z or unzip to extract",
        "Za raspakivanje instaliraj bsdtar, 7z ili unzip",
    ))?;
    match run_blocking(&cmd, dir) {
        Ok(()) => Ok(dest),
        Err(e) => {
            // remove only if still empty: a partial extraction is the user's to inspect
            let _ = fs::remove_dir(&dest);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_only(list: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |n| list.contains(&n)
    }

    #[test]
    fn zoom_bounds() {
        let s = Settings::default();
        assert_eq!((s.scale_percent(), s.tile_px()), (100, 112));
        let s = Settings::parse("ui-scale = 500\ntile-width = 1");
        assert_eq!((s.scale_percent(), s.tile_px()), (150, 80));
    }
    #[test]
    fn settings_roundtrip_and_garbage() {
        let s = Settings {
            actions: vec!["Edit = kate %f".into()],
            terminal: "custom".into(),
            terminal_custom: "mycmd --cwd {dir} -e fish".into(),
            archiver: "ark".into(),
            archiver_compress: "a {files}".into(),
            archiver_extract: "b {archive}".into(),
            theme: "light".into(),
            serbian: true,
            default_view: "thumbs".into(),
            icon_theme: "Papirus-Dark".into(),
            start_dual: true,
            show_hidden: true,
            drop_no_ask: true,
            no_restore_tabs: true,
            gallery_folders: "/a/Pics; /b/Photos".into(),
            columns: Default::default(),
            sidebar_width: 260,
            sidebar_fixed: true,
            date_format: "dmy".into(),
            size_units: "decimal".into(),
            confirm_trash: true,
            no_thumbnails: true,
            thumb_max_mb: 200,
            ui_scale: 125,
            tile_width: 160,
            hide_single_tab: true,
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(s.sidebar_px(), 260);
        assert_eq!(Settings::default().sidebar_px(), Settings::SIDEBAR_DEFAULT);
        assert_eq!(
            Settings {
                sidebar_width: 5000,
                ..Default::default()
            }
            .sidebar_px(),
            Settings::SIDEBAR_MAX
        );
        let g = Settings::parse("# c\nnonsense\nterminal=foot\n=x\nunknown = 1\n");
        assert_eq!(g.terminal, "foot");
        assert_eq!(g.archiver, "");
    }

    #[test]
    fn auto_terminal_prefers_env_then_table() {
        let dir = Path::new("/home/me/My Docs");
        let s = Settings::default();
        let has = has_only(&["alacritty", "xterm", "kitty"]);
        // $TERMINAL wins and gets its own flag
        let c = terminal_command(&s, dir, Some("kitty"), &has).unwrap();
        assert_eq!(
            c,
            Cmd::new("kitty", ["--directory".into(), "/home/me/My Docs".into()])
        );
        // $TERMINAL naming a missing program is ignored
        let c = terminal_command(&s, dir, Some("nope"), &has).unwrap();
        assert_eq!(c.prog, "alacritty");
        assert_eq!(c.args, ["--working-directory", "/home/me/My Docs"]);
        // no flag for xterm: relies on cwd
        let c = terminal_command(&s, dir, None, &has_only(&["xterm"])).unwrap();
        assert_eq!(c, Cmd::new("xterm", []));
        // nothing installed → helpful error
        let e = terminal_command(&s, dir, None, &has_only(&[])).unwrap_err();
        assert!(e.contains("No terminal"), "{e}");
    }

    #[test]
    fn env_terminal_with_arguments_keeps_them() {
        let c = terminal_command(
            &Settings::default(),
            Path::new("/d"),
            Some("foot --server-less"),
            &has_only(&["foot"]),
        )
        .unwrap();
        assert_eq!(c.prog, "foot");
        assert_eq!(c.args, ["--server-less", "--working-directory=/d"]);
    }

    #[test]
    fn explicit_and_custom_terminals() {
        let dir = Path::new("/srv/x y");
        let mut s = Settings {
            terminal: "konsole".into(),
            ..Default::default()
        };
        let c = terminal_command(&s, dir, None, &has_only(&["konsole"])).unwrap();
        assert_eq!(c.args, ["--workdir", "/srv/x y"]);
        // chosen but uninstalled: say so instead of silently using another
        assert!(terminal_command(&s, dir, None, &has_only(&["xterm"]))
            .unwrap_err()
            .contains("not installed"));
        s.terminal = "custom".into();
        s.terminal_custom = r#"mycmd --title "a b" --cwd={dir}"#.into();
        let c = terminal_command(&s, dir, None, &has_only(&[])).unwrap();
        assert_eq!(c.prog, "mycmd");
        assert_eq!(c.args, ["--title", "a b", "--cwd=/srv/x y"]);
        s.terminal_custom = "  ".into();
        assert!(terminal_command(&s, dir, None, &has_only(&[])).is_err());
    }

    #[test]
    fn hostile_dir_name_stays_one_argument() {
        let c = terminal_command(
            &Settings {
                terminal: "alacritty".into(),
                ..Default::default()
            },
            Path::new("/t/$(touch pwned); x"),
            None,
            &has_only(&["alacritty"]),
        )
        .unwrap();
        assert_eq!(c.args, ["--working-directory", "/t/$(touch pwned); x"]);
    }

    #[test]
    fn choices_include_saved_but_missing() {
        let v = terminal_choices("wezterm", &has_only(&["foot"]));
        let ids: Vec<_> = v.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["", "foot", "wezterm", "custom"]);
        assert!(v[2].label.contains("not found"));
        let a = archiver_choices("", &has_only(&["ark", "file-roller"]));
        let ids: Vec<_> = a.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["", "file-roller", "ark", "builtin", "custom"]);
    }

    #[test]
    fn archiver_plans() {
        let files = vec![PathBuf::from("/d/a b.txt"), PathBuf::from("/d/c")];
        let s = Settings::default();
        // auto: file-roller first
        let p = compress_plan(&s, &files, &has_only(&["ark", "file-roller"])).unwrap();
        assert_eq!(
            p,
            Plan::Gui(Cmd::new(
                "file-roller",
                ["--add".into(), "/d/a b.txt".into(), "/d/c".into()]
            ))
        );
        // explicit ark
        let ark = Settings {
            archiver: "ark".into(),
            ..Default::default()
        };
        let p = extract_plan(
            &ark,
            Path::new("/d/x.zip"),
            Path::new("/d"),
            &has_only(&["ark"]),
        )
        .unwrap();
        assert_eq!(
            p,
            Plan::Gui(Cmd::new(
                "ark",
                [
                    "--batch",
                    "--autodestination",
                    "--autosubfolder",
                    "/d/x.zip"
                ]
                .map(String::from)
            ))
        );
        // xarchiver extracts to a directory
        let xa = Settings {
            archiver: "xarchiver".into(),
            ..Default::default()
        };
        let p = extract_plan(
            &xa,
            Path::new("/d/x.zip"),
            Path::new("/d/out"),
            &has_only(&["xarchiver"]),
        )
        .unwrap();
        assert_eq!(
            p,
            Plan::Gui(Cmd::new(
                "xarchiver",
                ["--extract-to=/d/out".into(), "/d/x.zip".into()]
            ))
        );
        // no GUI but bsdtar: built-in
        assert_eq!(
            compress_plan(&s, &files, &has_only(&["bsdtar"])).unwrap(),
            Plan::Builtin
        );
        // nothing at all
        assert!(compress_plan(&s, &files, &has_only(&[])).is_err());
        // chosen archiver missing
        assert!(compress_plan(&ark, &files, &has_only(&["file-roller"])).is_err());
    }

    #[test]
    fn custom_archiver_templates() {
        let s = Settings {
            archiver: "custom".into(),
            archiver_compress: "myarc pack --in {files} --cwd {dir}".into(),
            archiver_extract: "myarc unpack".into(),
            ..Default::default()
        };
        let files = vec![PathBuf::from("/d/a b"), PathBuf::from("/d/c")];
        let none = has_only(&[]);
        assert_eq!(
            compress_plan(&s, &files, &none).unwrap(),
            Plan::Gui(Cmd::new(
                "myarc",
                ["pack", "--in", "/d/a b", "/d/c", "--cwd", "/d"].map(String::from)
            ))
        );
        // no {archive}: appended
        assert_eq!(
            extract_plan(&s, Path::new("/d/x.zip"), Path::new("/d"), &none).unwrap(),
            Plan::Gui(Cmd::new("myarc", ["unpack", "/d/x.zip"].map(String::from)))
        );
        let s2 = Settings {
            archiver_extract: "u -o={dir} -i={archive}".into(),
            ..s.clone()
        };
        let Plan::Gui(c) =
            extract_plan(&s2, Path::new("/d/x.zip"), Path::new("/o"), &none).unwrap()
        else {
            panic!()
        };
        assert_eq!(c.args, ["-o=/o", "-i=/d/x.zip"]);
        let empty = Settings {
            archiver_compress: String::new(),
            ..s
        };
        assert!(compress_plan(&empty, &files, &none).is_err());
    }

    #[test]
    fn builtin_commands() {
        let c = builtin_extract_cmd(
            &has_only(&["bsdtar", "7z"]),
            Path::new("/d/a.zip"),
            Path::new("/d/a"),
        )
        .unwrap();
        assert_eq!(
            c,
            Cmd::new(
                "bsdtar",
                ["-xf", "/d/a.zip", "-C", "/d/a"].map(String::from)
            )
        );
        let c = builtin_extract_cmd(&has_only(&["7z"]), Path::new("/d/a.7z"), Path::new("/d/a"))
            .unwrap();
        assert_eq!(c.args, ["x", "-y", "-o/d/a", "/d/a.7z"]);
        let c = builtin_compress_cmd(
            &has_only(&["zip"]),
            Path::new("/d/o.zip"),
            &["a b".into(), "c".into()],
        )
        .unwrap();
        assert_eq!(
            c,
            Cmd::new("zip", ["-qr", "/d/o.zip", "a b", "c"].map(String::from))
        );
        assert!(builtin_compress_cmd(&has_only(&[]), Path::new("/o.zip"), &[]).is_none());
    }

    #[test]
    fn uri_list_and_clipboard_cmd() {
        let u = uri_list(&[
            PathBuf::from("/m/Music/a b&c.mp3"),
            PathBuf::from("/x/č.flac"),
        ]);
        assert_eq!(
            u,
            "file:///m/Music/a%20b%26c.mp3\r\nfile:///x/%C4%8D.flac\r\n"
        );
        let c = clipboard_cmd(&has_only(&["xclip", "wl-copy"]), true).unwrap();
        assert_eq!(c.prog, "wl-copy");
        assert_eq!(
            clipboard_cmd(&has_only(&["xclip", "wl-copy"]), false)
                .unwrap()
                .prog,
            "xclip"
        );
        assert_eq!(
            clipboard_cmd(&has_only(&["xclip"]), true).unwrap().prog,
            "xclip"
        );
        assert!(clipboard_cmd(&has_only(&[]), true).is_none());
    }

    #[test]
    fn archive_names() {
        assert!(
            is_archive_name("a.ZIP") && is_archive_name("x.tar.gz") && is_archive_name("disk.iso")
        );
        assert!(
            !is_archive_name("notes.txt") && !is_archive_name(".zip") && !is_archive_name("zip")
        );
        assert_eq!(archive_stem("photos.tar.gz"), "photos");
        assert_eq!(archive_stem("a.b.zip"), "a.b");
        assert_eq!(archive_stem("Backup.TAR.XZ"), "Backup");
        assert_eq!(archive_stem(".zip"), ".zip");
    }

    /// A file named like an option must be archived as a file, never parsed as an option.
    #[test]
    fn option_like_file_names_are_archived_as_files() {
        if let (None, _) | (_, None) = builtin_tools(&on_path) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let evil = d.join("-TT=touch pwned");
        fs::write(&evil, "x").unwrap();
        let at = d.join("@list");
        fs::write(&at, "x").unwrap();
        let zip = builtin_compress(&[evil, at]).unwrap();
        assert!(!d.join("pwned").exists());
        let out = builtin_extract(&zip).unwrap();
        assert!(out.join("-TT=touch pwned").exists() && out.join("@list").exists());
    }

    /// Real tools, real files — uses whatever of bsdtar / 7z / zip+unzip is installed.
    #[test]
    fn builtin_roundtrip_with_real_tools() {
        if let (None, _) | (_, None) = builtin_tools(&on_path) {
            eprintln!("no archive CLI tools installed: skipped");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        fs::create_dir(d.join("proj")).unwrap();
        fs::write(d.join("proj/a.txt"), "hello").unwrap();
        fs::write(d.join("b.txt"), "world").unwrap();
        let zip = builtin_compress(&[d.join("proj"), d.join("b.txt")]).unwrap();
        assert!(zip.exists());
        assert_eq!(zip.extension().unwrap(), "zip");
        // second run must not overwrite
        let zip2 = builtin_compress(&[d.join("proj"), d.join("b.txt")]).unwrap();
        assert_ne!(zip, zip2);
        let out = builtin_extract(&zip).unwrap();
        assert_eq!(fs::read_to_string(out.join("proj/a.txt")).unwrap(), "hello");
        assert_eq!(fs::read_to_string(out.join("b.txt")).unwrap(), "world");
        // a broken archive: error, and no empty folder left behind
        let bad = d.join("bad.zip");
        fs::write(&bad, "not an archive").unwrap();
        assert!(builtin_extract(&bad).is_err());
        assert!(!d.join("bad").exists());
    }

    #[test]
    fn dragout_picks_first_installed_tool() {
        let files = vec![std::path::PathBuf::from("/a/-x y.png")];
        assert!(dragout_cmd(&files, |_| false).is_none());
        let c = dragout_cmd(&files, |t| t == "dragon-drop" || t == "dragon").unwrap();
        assert_eq!(c.prog, "dragon-drop");
        assert_eq!(c.args, ["-a", "-x", "--", "/a/-x y.png"]);
    }

    #[test]
    fn terminal_runs_a_program() {
        let prog = vec!["htop".to_owned(), "-d".to_owned(), "5".to_owned()];
        let t = |p: &str| Cmd {
            prog: p.into(),
            args: vec!["--x".into()],
        };
        assert_eq!(
            terminal_running(t("xterm"), &prog).args,
            ["--x", "-e", "htop", "-d", "5"]
        );
        assert_eq!(
            terminal_running(t("/usr/bin/foot"), &prog).args,
            ["--x", "htop", "-d", "5"]
        );
        assert_eq!(
            terminal_running(t("gnome-terminal"), &prog).args,
            ["--x", "--", "htop", "-d", "5"]
        );
    }

    #[test]
    fn paths_as_text_quotes_when_needed() {
        let p = |s: &str| std::path::PathBuf::from(s);
        assert_eq!(paths_as_text(&[p("/home/a/x.txt")]), "/home/a/x.txt");
        assert_eq!(
            paths_as_text(&[p("/home/a/Moje slike"), p("/t/it's")]),
            "'/home/a/Moje slike'\n'/t/it'\\''s'"
        );
        assert_eq!(paths_as_text(&[p("/home/a/čaša.png")]), "/home/a/čaša.png");
        // a pasted newline must never become "Enter" in a terminal
        assert_eq!(paths_as_text(&[p("/t/a\nrm -rf ~")]), "$'/t/a\\nrm -rf ~'");
        use std::os::unix::ffi::OsStrExt;
        let bad = std::ffi::OsStr::from_bytes(b"/t/x\xff'y\\");
        assert_eq!(shell_quote(bad), "$'/t/x\\xff\\'y\\\\'");
    }

    #[test]
    fn shell_quote_round_trips_through_bash() {
        use std::os::unix::ffi::OsStrExt;
        if std::process::Command::new("bash")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        for raw in [
            &b"plain"[..],
            b"two words",
            b"it's",
            b"a\nb\tc",
            b"x\xff\xfe",
            b"\\back'",
            "čaša \u{7f}".as_bytes(),
        ] {
            let q = shell_quote(std::ffi::OsStr::from_bytes(raw));
            let out = std::process::Command::new("bash")
                .arg("-c")
                .arg(format!("printf %s {q}"))
                .output()
                .unwrap();
            assert_eq!(out.stdout, raw, "{q}");
        }
    }
}
