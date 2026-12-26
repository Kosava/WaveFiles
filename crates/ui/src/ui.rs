//! The bridge between `fm-core` (state + workers) and Slint (drawing).
//!
//! Rules that keep the UI thread free:
//!  * the only things done on the UI thread are cheap: sorting/filtering an in-memory
//!    listing and formatting the ~30 rows that are visible;
//!  * everything that touches the disk runs on a worker and comes back through
//!    `slint::invoke_from_event_loop` → [`with_ui`].
//!
//! `Rc<Ui>` is not `Send`, so workers never see it. They get a plain `Send` event and a
//! closure that looks the `Ui` up in a thread-local once it runs on the UI thread.

use crate::{
    model::{GridModel, RowModel},
    thumbs::ThumbCache,
    Crumb, FileRow, GridRow, MainWindow, PaneMeta, PlaceItem, PropRow, PropsView, TabInfo, UiState,
};
use fm_core::{
    apps::{self, App},
    fmt,
    jobs::{self, JobEvent, JobHandle, Op},
    loader::LoadEvent,
    ops::OnConflict,
    places::{self, Place, PlaceConfig, PlaceKind},
    preview::{self, PreviewBody, PreviewData},
    sort::SortKey,
    tab::breadcrumbs,
    tools, trashbin, volumes, Clipboard, ViewMode, Workspace,
};
use slint::{
    ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode,
    VecModel,
};
use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

thread_local! {
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

pub fn install(ui: Rc<Ui>) {
    UI.with(|u| *u.borrow_mut() = Some(ui));
}

/// Run `f` with the UI. Safe to call from `invoke_from_event_loop` closures and timers.
pub fn with_ui(f: impl FnOnce(&Rc<Ui>)) {
    let ui = UI.with(|u| u.borrow().clone());
    if let Some(ui) = ui {
        f(&ui);
    }
}

#[derive(Clone)]
pub enum DialogAction {
    Recovery(fm_core::recovery::Notice),
    Palette(Vec<(String, MenuAct)>, Vec<usize>),
    SyncDirection([PathBuf; 2], bool),
    Sync(fm_core::ops::sync::Plan),
    ArchiveEdit(PathBuf, Vec<PathBuf>, fm_core::archive::Change),
    ExternalMove(Vec<PathBuf>, PathBuf),
    NewFolder(PathBuf),
    PasteFile(PathBuf, fm_core::paste::PasteFile),
    Rename(PathBuf),
    /// "Connect to Server…": the address is the dialog text
    Connect,
    PurgeTrash(Vec<PathBuf>),
    FindFiles,
    BatchRename(Vec<PathBuf>),
    /// names already taken in the target folder: Replace / Skip / Keep both
    Conflict {
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        is_move: bool,
    },
    EmptyTrash,
    DeletePermanently(Vec<PathBuf>),
    /// Delete with "Ask before moving to the trash" on
    Trash(Vec<PathBuf>),
    OpenWith(PathBuf, Vec<App>),
    /// context menu: one entry per visible row, `None` for separators
    Menu(Vec<Option<MenuAct>>),
    /// settings dialog: the terminal and archiver choices behind the two combo boxes
    Settings(Vec<tools::Choice>, Vec<tools::Choice>, Vec<tools::Choice>),
    /// Properties window; the flag stops the size walk when the dialog is closed
    Info(Arc<AtomicBool>),
    /// "This is a program — run it?" before an executable or .desktop file is started
    Run(PathBuf, fm_core::runguard::Runnable, Vec<RunChoice>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunChoice {
    Run,
    Terminal,
    Text,
    Cancel,
}

#[derive(Clone)]
pub enum MenuAct {
    Command(fn(&Ui)),
    Open,
    NewTab,
    OpenWith,
    Terminal(PathBuf),
    Custom(tools::Cmd, PathBuf),
    Copy,
    Cut,
    Paste,
    Rename,
    Trash,
    Compress(Vec<PathBuf>),
    Extract(Vec<PathBuf>),
    NewFolder,
    Refresh,
    Compare,
    SyncFolders,
    Properties(Vec<PathBuf>),
    AddToPlaces(PathBuf),
    /// "Connect to Server…" dialog
    Connect,
    AddBookmarks(Vec<PathBuf>),
    TrashRestore(Vec<PathBuf>),
    CopyPath(Vec<PathBuf>),
    TrashPurge,
    TrashEmpty,
    /// open a file with its default application
    OpenPath(PathBuf),
    /// hand the files to a drag-source helper (ripdrag / dragon)
    DragOut(Vec<PathBuf>),
    GoTo(PathBuf),
    NewTabAt(PathBuf),
    PlaceRemove(PathBuf),
    PlaceMount(String),
    PlaceEject(String, PathBuf),
    PlacesRestore,
    /// group by date on/off for this folder
    Group(fm_core::grouping::GroupBy),
    /// collapse (`true`) / expand every group
    GroupsAll(bool),
    /// the folder of a Gallery picture, with the cursor on it
    OpenLocation(PathBuf),
    /// take files off the Recent list (the files stay)
    RecentRemove(Vec<PathBuf>),
    /// move these files to the trash (Recent, where Delete only removes from the list)
    TrashFiles(Vec<PathBuf>),
    Settings,
    /// the "Copy or move?" answer after a drop
    Drop {
        pane: usize,
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        copy: bool,
    },
}

/// Where a drag ended.
pub enum DropTarget {
    /// the list area of a pane → that pane's current folder
    Pane(usize),
    /// a folder row/cell: (pane, row in that pane's view)
    Folder(usize, usize),
    /// a tab header: (pane, tab index)
    Tab(usize, usize),
    /// a mounted sidebar entry
    Path(PathBuf),
    /// the Bookmarks group: bookmark the dropped folders
    Bookmarks,
}

#[derive(Clone, Default)]
pub enum Mode {
    #[default]
    Normal,
    /// the toolbar filter box has keyboard focus
    Filter,
    PathEdit(usize),
    Dialog(DialogAction),
}

#[derive(Default)]
pub struct Local {
    shelf: Vec<PathBuf>,
    shortcuts: shortcuts::Shortcuts,
    scanning_places: bool,
    rescan_places: bool,
    places_started: bool,
    pub mode: Mode,
    job: Option<JobHandle>,
    queue: std::collections::VecDeque<operations::Transfer>,
    queue_timer: Timer,
    checking_transfer: bool,
    paused: bool,
    checking: bool,
    check_seq: u64,
    auxiliary_writes: usize,
    cut_in_flight: Vec<PathBuf>,
    props_data: PropertyData,
    place_seq: u64,
    server_seq: u64,
    status_timer: Timer,
    fs_timer: Timer,
    thumb_timer: Timer,
    /// thumbnails that arrived since the grid was last refreshed
    thumbs_new: Vec<PathBuf>,
    /// when each tab started loading (only with SLINTCOMMANDER_TIMING)
    load_started: std::collections::HashMap<u64, std::time::Instant>,
    places_timer: Timer,
    pending_reload: HashSet<PathBuf>,
    watcher: Option<std::sync::mpsc::Sender<HashSet<PathBuf>>>,
    watched: HashSet<PathBuf>,
    pub preview_open: bool,
    preview_seq: u64,
    last_click: Option<(usize, usize, Instant)>,
    /// sources of the drag in flight: (pane it started in, paths)
    pub(crate) drag: Option<(usize, Vec<PathBuf>)>,
    settings: Option<tools::Settings>,
    pub(crate) folder_views: fm_core::folder_views::FolderViews,
    zoom_delta: f32,
    zoom_save: slint::Timer,
    place_cfg: Option<PlaceConfig>,
    /// selection at the start of the rubber band (kept when Ctrl is held)
    band_base: HashSet<String>,
    last_search: String,
    /// Properties of one file: its type and the programs offered in "Opens with"
    props_open: Option<(String, Vec<App>)>,
    /// the one real file / folder in the Properties window: (path, is a folder, mode)
    props_item: Option<(PathBuf, bool, u32)>,
    props_extra: PropsExtra,
    props_mime: Option<String>,
    /// address-bar suggestions for the text being typed, and the id of the newest request
    comp: Option<fm_core::pathcomp::Completion>,
    comp_seq: u64,
}

pub struct Ui {
    pub(crate) drag_timer: Timer,
    pub(crate) x_drag: RefCell<Option<crate::x_drag::XDrag>>,
    pub(crate) drag_bridge: RefCell<Option<crate::native_drag::Bridge>>,
    pub(crate) ws: Rc<RefCell<Workspace>>,
    pub(crate) win: slint::Weak<MainWindow>,
    rows: [Rc<RowModel>; 2],
    grids: [Rc<GridModel>; 2],
    thumbs: Rc<ThumbCache>,
    meta: Rc<VecModel<PaneMeta>>,
    places: Rc<VecModel<PlaceItem>>,
    devices: Rc<VecModel<PlaceItem>>,
    remotes: Rc<VecModel<PlaceItem>>,
    bookmarks: Rc<VecModel<PlaceItem>>,
    pub(crate) local: RefCell<Local>,
}

fn build_meta(
    ws: &Workspace,
    pane: usize,
    editing: Option<usize>,
    lay: Option<&crate::model::Layout>,
) -> PaneMeta {
    let p = &ws.panes[pane];
    let t = p.tab();
    let gallery = fm_core::gallery::is_root(&t.path);
    // grid: where the cursor's line is (lines differ in height once groups are shown)
    let (cursor_top, cursor_h) = match lay {
        Some(lay) if p.view_mode.is_grid() || gallery => {
            let li = crate::model::line_of(&lay.lines, t.cursor).unwrap_or(0);
            (
                lay.top_of(li),
                lay.heights
                    .get(li)
                    .copied()
                    .unwrap_or(crate::model::GRID_ROW_H),
            )
        }
        _ => (0.0, 0.0),
    };
    let marks = match lay {
        Some(lay) if gallery => year_marks(t, lay),
        _ => Vec::new(),
    };
    let content_h = lay.map_or(0.0, |l| l.total());
    let tabs: Vec<TabInfo> = p
        .tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| TabInfo {
            title: tab.title().into(),
            active: i == p.active,
            icon: fm_core::tab::crumb_icon(&tab.path),
        })
        .collect();
    let crumbs: Vec<Crumb> = breadcrumbs(&t.path)
        .into_iter()
        .enumerate()
        .map(|(i, (l, p))| Crumb {
            label: l.into(),
            icon: if i == 0 {
                fm_core::tab::crumb_icon(&p)
            } else {
                -1
            },
        })
        .collect();
    PaneMeta {
        path: t.path.to_string_lossy().as_ref().into(),
        tabs: ModelRc::new(VecModel::from(tabs)),
        crumbs: ModelRc::new(VecModel::from(crumbs)),
        sort_col: t.sort.key.index(),
        sort_asc: t.sort.ascending,
        loading: t.loading,
        error: t.error.clone().unwrap_or_default().into(),
        cursor_row: t.cursor as i32,
        editing_path: editing == Some(pane),
        view_mode: view_code(p.view_mode),
        has_selection: !t.selection.is_empty(),
        gallery,
        recent: fm_core::recent::is_root(&t.path),
        cursor_top,
        cursor_h,
        marks: ModelRc::new(VecModel::from(marks)),
        content_h,
    }
}

/// The Gallery's timeline: one mark per year, where that year's first month starts.
fn year_marks(t: &fm_core::Tab, lay: &crate::model::Layout) -> Vec<crate::YearMark> {
    let mut out: Vec<crate::YearMark> = Vec::new();
    let mut top = 0.0;
    for (li, l) in lay.lines.iter().enumerate() {
        if let crate::model::Line::Header(r) = *l {
            if let Some(h) = t.header_at(r) {
                let year = h.label.rsplit(' ').next().unwrap_or("").to_owned();
                if !year.is_empty() && out.last().is_none_or(|m| m.label != year.as_str()) {
                    out.push(crate::YearMark {
                        label: year.into(),
                        y: top,
                        row: li as i32,
                    });
                }
            }
        }
        top += lay.heights[li];
    }
    out
}

/// Rows whose look (selected / cursor) differs from `before`; `None` when that is more
/// than a few thousand and a plain reset is cheaper.
/// What a worker found out for the Properties window.
#[derive(Default)]
struct PropertyData {
    entry: Option<fm_core::FileEntry>,
    meta: Option<std::fs::Metadata>,
    link: Option<PathBuf>,
    dimensions: Option<(u32, u32)>,
    taken: Option<i64>,
    current_uid: Option<u32>,
    owner: String,
    group: String,
    files: usize,
    dirs: usize,
}
impl PropertyData {
    fn read(paths: &[PathBuf], stop: &AtomicBool) -> Self {
        use fm_core::props;
        use std::os::unix::fs::MetadataExt;
        let mut data = Self::default();
        if let [p] = paths {
            data.entry = fm_core::FileEntry::from_path(p).ok();
            data.meta = std::fs::symlink_metadata(p).ok();
            if let Some(m) = &data.meta {
                data.current_uid = props::current_uid();
                data.owner = props::user_name(m.uid());
                data.group = props::group_name(m.gid());
                if m.is_symlink() {
                    data.link = std::fs::read_link(p).ok();
                }
                if m.is_file() && fm_core::thumbs::is_image_name(&p.to_string_lossy()) {
                    data.dimensions = fm_core::thumbs::image_size(p);
                    data.taken = fm_core::gallery::taken(p);
                }
            }
        } else {
            for p in paths {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(m) = std::fs::symlink_metadata(p) {
                    if m.is_dir() {
                        data.dirs += 1;
                    } else {
                        data.files += 1;
                    }
                }
            }
        }
        data
    }
}
#[derive(Default)]
pub struct PropsExtra {
    totals: Option<fm_core::props::Totals>,
    disk: Option<fm_core::loader::DiskSpace>,
    thumb: Option<Arc<fm_core::thumbs::Thumb>>,
}

impl PropsExtra {
    fn merge(&mut self, o: PropsExtra) {
        if o.totals.is_some() {
            self.totals = o.totals;
        }
        if o.disk.is_some() {
            self.disk = o.disk;
        }
        if o.thumb.is_some() {
            self.thumb = o.thumb;
        }
    }
}

fn changed_rows(t: &fm_core::Tab, before: &(usize, HashSet<String>)) -> Option<Vec<usize>> {
    const LIMIT: usize = 2000;
    let names: HashSet<&String> = t.selection.symmetric_difference(&before.1).collect();
    if names.len() > LIMIT {
        return None;
    }
    let mut rows = vec![before.0, t.cursor];
    if !names.is_empty() {
        for row in 0..t.view.len() {
            if t.entry_at(row).is_some_and(|e| names.contains(&e.name)) {
                rows.push(row);
            }
        }
    }
    rows.retain(|r| *r < t.view.len());
    rows.sort_unstable();
    rows.dedup();
    Some(rows)
}

/// (stored id, label) for the Settings drop-downs.
const THEMES: &[(&str, &str)] = &[("", "Dark (default)"), ("light", "Light")];
const VIEWS: &[(&str, &str)] = &[
    ("", "Details"),
    ("list", "Compact list"),
    ("icons", "Icons"),
    ("thumbs", "Thumbnails"),
];

/// Slint's number for a view mode: 0 details, 1 thumbnails, 2 icons, 3 compact list.
fn view_code(v: ViewMode) -> i32 {
    match v {
        ViewMode::Details => 0,
        ViewMode::Grid => 1,
        ViewMode::Icons => 2,
        ViewMode::List => 3,
    }
}

/// Settings list for the icon theme: the built-in icons, every installed theme, and
/// (so a saved choice is never silently lost) the saved one if it has been uninstalled.
fn icon_choices(current: &str) -> Vec<tools::Choice> {
    let mut v = vec![tools::Choice {
        id: String::new(),
        label: fm_core::i18n::text(
            "Built-in (follows the colour theme)",
            "Ugrađene (prate boje teme)",
        )
        .into(),
    }];
    for t in fm_core::icons::list_themes(&fm_core::icons::icon_base_dirs()) {
        v.push(tools::Choice {
            id: t.id,
            label: t.name,
        });
    }
    if !current.is_empty() && !v.iter().any(|c| c.id == current) {
        v.push(tools::Choice {
            id: current.to_owned(),
            label: fm_core::local_format!(
                "{current} (not installed)",
                "{current} (nije instalirano)"
            ),
        });
    }
    v
}

fn open_external(path: &Path) {
    if let Ok(mut child) = Command::new("xdg-open")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        std::thread::spawn(move || {
            let _ = child.wait(); // reap, no zombies
        });
    }
}

impl Ui {
    pub fn new(win: &MainWindow, ws: Workspace) -> Rc<Self> {
        let ws = Rc::new(RefCell::new(ws));
        let rows = [RowModel::new(ws.clone(), 0), RowModel::new(ws.clone(), 1)];
        let thumbs = Rc::new(ThumbCache::new());
        let grids = [
            GridModel::new(ws.clone(), 0, thumbs.clone()),
            GridModel::new(ws.clone(), 1, thumbs.clone()),
        ];
        let metas: Vec<PaneMeta> = {
            let w = ws.borrow();
            (0..2).map(|p| build_meta(&w, p, None, None)).collect()
        };
        let meta = Rc::new(VecModel::from(metas));
        let places = Rc::new(VecModel::default());
        let devices = Rc::new(VecModel::default());
        let bookmarks = Rc::new(VecModel::default());
        let remotes = Rc::new(VecModel::default());

        let g = win.global::<UiState>();
        let row_models: Vec<ModelRc<FileRow>> =
            rows.iter().map(|m| ModelRc::from(m.clone())).collect();
        let grid_models: Vec<ModelRc<GridRow>> =
            grids.iter().map(|m| ModelRc::from(m.clone())).collect();
        g.set_rows(ModelRc::new(VecModel::from(row_models)));
        g.set_grid(ModelRc::new(VecModel::from(grid_models)));
        g.set_panes(ModelRc::from(meta.clone()));
        g.set_places(ModelRc::from(places.clone()));
        g.set_devices(ModelRc::from(devices.clone()));
        g.set_bookmarks(ModelRc::from(bookmarks.clone()));
        g.set_remotes(ModelRc::from(remotes.clone()));

        Rc::new(Ui {
            ws,
            win: win.as_weak(),
            rows,
            grids,
            thumbs,
            meta,
            places,
            devices,
            bookmarks,
            remotes,
            drag_timer: Timer::default(),
            x_drag: RefCell::default(),
            drag_bridge: RefCell::default(),
            local: RefCell::new(Local::default()),
        })
    }

    pub(crate) fn with_win(&self, f: impl FnOnce(&MainWindow)) {
        if let Some(w) = self.win.upgrade() {
            f(&w);
        }
    }

    /// Kick everything off after the callbacks are wired.
    pub fn start(&self) {
        self.local.borrow_mut().folder_views = fm_core::folder_views::FolderViews::load();
        std::thread::spawn(fm_core::archive::clean_cache);
        std::thread::spawn(|| {
            if let Some(notice) = fm_core::recovery::notice() {
                let msg = notice.message();
                let _ = slint::invoke_from_event_loop(move || {
                    with_ui(|ui| {
                        if matches!(ui.local.borrow().mode, Mode::Normal) {
                            ui.open_dialog(
                                DialogAction::Recovery(notice),
                                2,
                                fm_core::i18n::text(
                                    "Check interrupted transfers",
                                    "Proveri prekinute prenose",
                                ),
                                &msg,
                                "",
                                fm_core::i18n::text("Dismiss", "Skloni upozorenje"),
                            )
                        } else {
                            ui.flash(&msg)
                        }
                    })
                });
            }
        });
        self.update_drag_data();
        self.load(0);
        self.load(1);
        self.refresh_all();
        self.refresh_places();
        self.init_watcher();
        self.sync_watches();
        self.local.borrow().places_timer.start(
            TimerMode::Repeated,
            Duration::from_secs(10),
            || with_ui(|ui| ui.refresh_places()),
        );
        self.with_win(|w| w.invoke_focus_main());
    }
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// For a real folder that no longer exists: the closest ancestor that still does.
/// `None` while it exists, can't be checked (no permission) or is a virtual view.
fn nearest_existing(dir: &Path) -> Option<PathBuf> {
    if fm_core::gallery::is_root(dir) || fm_core::recent::is_root(dir) || trashbin::is_root(dir) {
        return None;
    }
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return None,
    }
    dir.ancestors()
        .skip(1)
        .find(|a| a.is_dir())
        .map(Path::to_path_buf)
}

/// A folder under home written as `~/…` (how the Gallery setting is shown and saved).
fn tilde(p: &Path) -> String {
    match directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
        Some(h) if p == h => "~".to_owned(),
        Some(h) => match p.strip_prefix(&h) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => p.display().to_string(),
        },
        None => p.display().to_string(),
    }
}

/// `SLINTCOMMANDER_TIMING=1` prints how long folders take to open (for measuring speed).
fn timing_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("SLINTCOMMANDER_TIMING").is_some_and(|v| v != "0"))
}

mod archive_edit;
mod dialogs;
mod integration;
mod listing;
mod menus;
mod navigation;
mod operations;
mod palette;
mod properties;
mod settings;
pub(crate) use settings::column_model;
mod shelf;
mod shortcuts;
mod sidebar;
mod sync;
mod tabs;
mod viewer;
mod watch;
