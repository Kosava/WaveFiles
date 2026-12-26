//! One tab = one directory view: history, listing, sort/filter, selection, cursor.

use crate::{
    entry::FileEntry,
    grouping::{self, GroupBy},
    loader::{self, DiskSpace, LoadEvent, LoadHandle},
    sort::{sort_view, SortKey, SortSpec},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

/// A `view` value with this bit set is a group header row (the rest is the group id),
/// not an index into `entries`.
pub const HEADER: u32 = 1 << 31;

/// A group header row, as the UI draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupHeader {
    pub gid: u32,
    pub label: String,
    pub count: usize,
    pub collapsed: bool,
}

pub struct Tab {
    id: u64,
    pub path: PathBuf,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,

    /// Everything the loader delivered, in arrival order.
    pub entries: Vec<FileEntry>,
    /// Sorted + filtered indices into `entries`. This is what the UI shows.
    /// With grouping on, group headers are rows too (values with [`HEADER`] set).
    pub view: Vec<u32>,
    /// Today / Yesterday / … headers (set from the folder on every navigation)
    pub group_by: GroupBy,
    /// groups whose items are hidden (by group id)
    pub collapsed: HashSet<u32>,
    group_counts: HashMap<u32, usize>,

    /// Multi-selection by name. Empty means "just the cursor row".
    pub selection: HashSet<String>,
    pub cursor: usize,
    /// The cursor is on screen and counts as the target of Delete, F2, F5… when nothing is
    /// selected. Off after entering a folder, so a stray Delete can't hit the first file there;
    /// a click, an arrow key or Home/End turns it on (the first arrow only shows it).
    pub cursor_shown: bool,
    anchor: usize,

    pub sort: SortSpec,
    /// the folder sort to go back to when leaving Recent (which sorts by last use)
    sort_outside_recent: Option<SortSpec>,
    pub filter: String,
    pub show_hidden: bool,
    /// a search below `path` is shown instead of its contents (`search::Query` text)
    pub search: Option<String>,
    // Some(true) forces a one-time rebuild on the next load.
    index_refresh: Option<bool>,

    pub loading: bool,
    pub error: Option<String>,
    pub disk: Option<DiskSpace>,

    gen: u64,
    /// true between `begin_load` and the first batch: old entries stay on screen
    /// (no flicker on refresh) until fresh data replaces them.
    fresh: bool,
    focus_name: Option<String>,
    /// true once the current directory has been fully loaded at least once. Only then may a
    /// rebuild keep the cursor on the same *name*; during the very first load rows arrive in
    /// arbitrary order and the cursor must stay at the top instead of drifting with them.
    settled: bool,
    loader: Option<LoadHandle>,
    last_rebuild: Option<Instant>,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        let group_by = grouping::for_folder(&path);
        let recent = crate::recent::is_root(&path);
        let mut t = Tab {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            path,
            back: vec![],
            forward: vec![],
            entries: vec![],
            group_by,
            collapsed: HashSet::new(),
            group_counts: HashMap::new(),
            view: vec![],
            selection: HashSet::new(),
            cursor: 0,
            cursor_shown: false,
            anchor: 0,
            sort: SortSpec::default(),
            sort_outside_recent: None,
            filter: String::new(),
            show_hidden: false,
            search: None,
            index_refresh: None,
            loading: false,
            error: None,
            disk: None,
            gen: 0,
            fresh: false,
            focus_name: None,
            settled: false,
            loader: None,
            last_rebuild: None,
        };
        if recent {
            t.sort_outside_recent = Some(t.sort);
            t.sort = SortSpec {
                key: SortKey::Modified,
                ascending: false,
            };
        }
        t
    }

    pub fn generation(&self) -> u64 {
        self.gen
    }

    /// Invalidate the request before returning to the UI. Late events cannot
    /// repopulate the pane after a timeout.
    pub fn expire_read(&mut self, gen: u64) -> bool {
        if !self.loading || self.gen != gen || self.search.is_some() {
            return false;
        }
        self.apply(LoadEvent::Failed {
            gen,
            message: crate::i18n::text(
                "Read timed out. Listing may be stale. Ctrl+R to retry.",
                "Čitanje je isteklo. Lista možda nije ažurna. Pokušaj ponovo sa Ctrl+R.",
            )
            .into(),
        });
        true
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn title(&self) -> String {
        if let Some(q) = &self.search {
            if self.indexed_search() {
                return crate::local_format!("Home index · {q}", "Indeks Home · {q}");
            }
            return crate::local_format!("Search: {q}", "Pretraga — {q}");
        }
        // the last breadcrumb: "Trash" / crate::i18n::text("Applications", "Programi") instead of the folders behind them
        if let Some((label, _)) = breadcrumbs(&self.path).pop() {
            return label;
        }
        match self.path.file_name() {
            Some(n) => n.to_string_lossy().into_owned(),
            None => "/".into(),
        }
    }

    // ───────────────────────── loading ─────────────────────────

    /// Start (re)loading `self.path` on a worker thread. `sink` is called *from
    /// that thread* with `(tab_id, event)`; forward it to the UI thread and feed
    /// it to [`Tab::apply`].
    pub fn begin_load(&mut self, sink: impl Fn(u64, LoadEvent) + Send + 'static) {
        self.mark_reload();
        let id = self.id;
        // replacing the handle drops (= cancels) the previous loader
        if let Some(q) = self.search.as_deref() {
            match crate::search::Query::parse(q) {
                Ok(mut query) => {
                    query.index_refresh = self.index_refresh;
                    if self.index_refresh.is_some() {
                        self.index_refresh = Some(false);
                    }
                    self.loader = Some(crate::search::spawn(
                        self.path.clone(),
                        query,
                        self.show_hidden,
                        self.gen,
                        move |ev| sink(id, ev),
                    ));
                }
                Err(e) => {
                    let gen = self.gen;
                    sink(id, LoadEvent::Failed { gen, message: e });
                }
            }
            return;
        }
        if crate::trashbin::is_root(&self.path) {
            self.loader = Some(crate::trashbin::spawn(self.gen, move |ev| sink(id, ev)));
            return;
        }
        if crate::recent::is_root(&self.path) {
            self.loader = Some(crate::recent::spawn(self.gen, move |ev| sink(id, ev)));
            return;
        }
        if crate::gallery::is_root(&self.path) {
            self.loader = Some(crate::gallery::spawn(
                crate::gallery::current_folders(),
                self.show_hidden,
                self.gen,
                move |ev| sink(id, ev),
            ));
            return;
        }
        self.loader = Some(loader::spawn(self.path.clone(), self.gen, move |ev| {
            sink(id, ev)
        }));
    }

    /// State changes of a (re)load, separated from the thread spawn so they are testable.
    fn mark_reload(&mut self) {
        self.gen += 1;
        self.loading = true;
        self.fresh = true;
        self.error = None;
        // The loader returns entries in arbitrary order, and `view` indexes the *old*
        // `entries`: remember the cursor by name now, before they are replaced.
        if self.focus_name.is_none() {
            self.focus_name = self.current().map(|e| e.name.clone());
        }
    }

    /// Returns `true` when the visible rows changed and the UI should refresh.
    pub fn apply(&mut self, ev: LoadEvent) -> bool {
        match ev {
            LoadEvent::Batch { gen, entries } => {
                if gen != self.gen {
                    return false;
                }
                let replacing = self.fresh;
                if replacing {
                    self.entries.clear();
                    self.view.clear(); // its indices pointed into the old entries
                    self.fresh = false;
                }
                self.entries.extend(entries);
                let due = replacing
                    || self
                        .last_rebuild
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(150));
                if due {
                    self.rebuild_view(false);
                    self.last_rebuild = Some(Instant::now());
                }
                due
            }
            LoadEvent::Done { gen, disk } => {
                if gen != self.gen {
                    return false;
                }
                if self.fresh {
                    self.entries.clear();
                    self.fresh = false;
                }
                self.loading = false;
                self.disk = disk;
                self.loader = None;
                if !self.selection.is_empty() {
                    let names: HashSet<&str> =
                        self.entries.iter().map(|e| e.name.as_str()).collect();
                    self.selection.retain(|n| names.contains(n.as_str()));
                }
                self.rebuild_view(true);
                self.settled = true;
                self.last_rebuild = None;
                true
            }
            LoadEvent::Failed { gen, message } => {
                if gen != self.gen {
                    return false;
                }
                self.loading = false;
                self.fresh = false;
                self.loader = None;
                self.error = Some(message);
                self.settled = true;
                self.focus_name = None;
                self.gen += 1;
                self.rebuild_view(true);
                true
            }
        }
    }

    /// Recompute `view` from `entries` + filter + sort + hidden flag, keeping the
    /// cursor on the same file name where possible.
    pub fn rebuild_view(&mut self, final_pass: bool) {
        let want = match &self.focus_name {
            Some(n) => Some(n.clone()),
            None if self.settled => self.current().map(|e| e.name.clone()),
            None => None,
        };
        let filt = self.filter.to_lowercase();
        // the trash shows everything in it: a deleted ".config" must be findable to restore it
        let shows_hidden = self.show_hidden || crate::trashbin::is_root(&self.path);
        self.view.clear();
        for (i, e) in self.entries.iter().enumerate() {
            if !shows_hidden && e.is_hidden() {
                continue;
            }
            if !filt.is_empty() && !e.name_lower.contains(&filt) {
                continue;
            }
            self.view.push(i as u32);
        }
        sort_view(&self.entries, &mut self.view, self.sort);
        self.insert_groups();

        let mut found = false;
        if let Some(n) = want {
            if let Some(pos) =
                (0..self.view.len()).position(|r| self.entry_at(r).is_some_and(|e| e.name == n))
            {
                self.cursor = pos;
                self.anchor = pos;
                found = true;
            }
        }
        if !found {
            self.cursor = self.cursor.min(self.view.len().saturating_sub(1));
            self.anchor = self.anchor.min(self.view.len().saturating_sub(1));
        }
        if final_pass {
            self.focus_name = None;
        }
    }

    /// Order the sorted view by group (newest group first, the sort order kept inside each
    /// group) and put a header row in front of every group. Collapsed groups keep only it.
    fn insert_groups(&mut self) {
        self.group_counts.clear();
        if self.group_by == GroupBy::None || self.search.is_some() {
            return;
        }
        let now = chrono::Local::now();
        let by = self.group_by;
        let gids: Vec<u32> = self
            .view
            .iter()
            .map(|&i| {
                let e = &self.entries[i as usize];
                // date groups: when it arrived or changed, whichever is newer; Gallery: taken
                let t = if by == GroupBy::Date {
                    e.activity()
                } else {
                    e.modified
                };
                grouping::gid(by, t, now).min(HEADER - 1)
            })
            .collect();
        let mut order: Vec<(u32, u32)> = gids.into_iter().zip(self.view.iter().copied()).collect();
        if by == GroupBy::Month {
            // Gallery: newest picture first inside each month
            let e = &self.entries;
            order.sort_by_key(|&(g, i)| (g, std::cmp::Reverse(e[i as usize].modified)));
        } else {
            order.sort_by_key(|&(g, _)| g); // stable: the sort order stays inside a group
        }
        let mut out = Vec::with_capacity(order.len() + 10);
        let mut cur = None;
        for (g, i) in order {
            if cur != Some(g) {
                cur = Some(g);
                out.push(HEADER | g);
            }
            *self.group_counts.entry(g).or_default() += 1;
            if !self.collapsed.contains(&g) {
                out.push(i);
            }
        }
        self.view = out;
    }

    /// The header drawn at `row`, if that row is one.
    /// Gallery: bring the pictures directly inside `dirs` up to date (deleted ones go,
    /// renamed or new ones come) without walking all Gallery folders again.
    /// `false` when none of `dirs` is a Gallery folder.
    pub fn gallery_update(&mut self, dirs: &[PathBuf]) -> bool {
        let dirs: Vec<&PathBuf> = dirs.iter().filter(|d| crate::gallery::covers(d)).collect();
        if dirs.is_empty() {
            return false;
        }
        let base = self.path.clone();
        let gone = |e: &FileEntry| {
            let p = base.join(e.os_name());
            p.parent()
                .is_some_and(|par| dirs.iter().any(|d| d.as_path() == par))
                && std::fs::symlink_metadata(&p).is_err()
        };
        // the cursor stays on its picture, or moves to the next one that is still there
        // (`view` still indexes the old `entries` here)
        let mut next = None;
        for &i in self
            .view
            .iter()
            .skip(self.cursor)
            .chain(self.view.iter().take(self.cursor).rev())
        {
            if i & HEADER == 0 && !gone(&self.entries[i as usize]) {
                next = Some(self.entries[i as usize].name.clone());
                break;
            }
        }
        self.focus_name = next;
        self.view.clear(); // its indices point into the entries about to change
        let mut have = HashSet::new();
        self.entries.retain(|e| {
            let p = base.join(e.os_name());
            let keep = !p
                .parent()
                .is_some_and(|par| dirs.iter().any(|d| d.as_path() == par))
                || std::fs::symlink_metadata(&p).is_ok();
            if keep {
                have.insert(p);
            }
            keep
        });
        for d in dirs {
            let Ok(rd) = std::fs::read_dir(d) else {
                continue;
            };
            for ent in rd.flatten() {
                let name = ent.file_name();
                let shown = name.to_string_lossy();
                if (!self.show_hidden && shown.starts_with('.'))
                    || !crate::thumbs::is_image_name(&shown)
                {
                    continue;
                }
                let p = ent.path();
                if !ent.file_type().is_ok_and(|t| t.is_file()) || have.contains(&p) {
                    continue;
                }
                if let Some(fe) = crate::gallery::entry_for(&p) {
                    have.insert(p);
                    self.entries.push(fe);
                }
            }
        }
        let names: HashSet<&str> = self.entries.iter().map(|e| e.name.as_str()).collect();
        self.selection.retain(|n| names.contains(n.as_str()));
        self.rebuild_view(true);
        true
    }

    pub fn header_at(&self, row: usize) -> Option<GroupHeader> {
        let v = *self.view.get(row)?;
        if v & HEADER == 0 {
            return None;
        }
        let gid = v & !HEADER;
        Some(GroupHeader {
            gid,
            label: grouping::label(self.group_by, gid),
            count: self.group_counts.get(&gid).copied().unwrap_or(0),
            collapsed: self.collapsed.contains(&gid),
        })
    }

    pub fn is_grouped(&self) -> bool {
        !self.group_counts.is_empty()
    }

    /// Number of items shown (header rows not counted).
    pub fn item_count(&self) -> usize {
        self.view.iter().filter(|&&v| v & HEADER == 0).count()
    }

    /// Collapse / expand the group whose header is at `row`; the cursor stays on the header.
    pub fn toggle_group(&mut self, row: usize) -> bool {
        let Some(h) = self.header_at(row) else {
            return false;
        };
        if !self.collapsed.remove(&h.gid) {
            self.collapsed.insert(h.gid);
        }
        self.rebuild_view(true);
        if let Some(r) = self.view.iter().position(|&v| v == HEADER | h.gid) {
            self.cursor = r;
            self.anchor = r;
        }
        true
    }

    /// Select every item of the group whose header is at `row` (a click on a header).
    pub fn select_group(&mut self, row: usize, add: bool) {
        if self.header_at(row).is_none() {
            return;
        }
        if !add {
            self.selection.clear();
        }
        let mut r = row + 1;
        while let Some(e) = self.entry_at(r) {
            let n = e.name.clone();
            self.selection.insert(n);
            r += 1;
        }
        self.cursor = row;
        self.anchor = row;
    }

    /// Switch grouping for this folder (and remember it for the next visit).
    pub fn set_group_by(&mut self, by: GroupBy) {
        if self.group_by == by {
            return;
        }
        self.group_by = by;
        self.collapsed.clear();
        if !crate::gallery::is_root(&self.path)
            && !crate::recent::is_root(&self.path)
            && self.search.is_none()
        {
            grouping::remember(&self.path, by);
        }
        self.rebuild_view(true);
    }

    pub fn set_filter(&mut self, text: &str) {
        if self.filter != text {
            self.filter = text.to_string();
            self.rebuild_view(true);
        }
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.rebuild_view(true);
    }

    pub fn toggle_sort(&mut self, key: SortKey) {
        if self.sort.key == key {
            self.sort.ascending = !self.sort.ascending;
        } else {
            self.sort = SortSpec {
                key,
                ascending: true,
            };
        }
        self.rebuild_view(true);
    }

    // ───────────────────────── navigation ─────────────────────────

    /// Change directory. Clears the listing immediately so stale rows can never be
    /// acted on; the caller must follow up with [`Tab::begin_load`].
    pub fn navigate(&mut self, to: PathBuf) {
        if to == self.path {
            // the searched folder itself (breadcrumb, sidebar): its own listing again
            self.stop_search();
            return;
        }
        self.search = None;
        let from = std::mem::replace(&mut self.path, to);
        self.back.push(from);
        self.forward.clear();
        self.reset_listing();
    }

    /// Open the folder of `file` with the cursor on it ("Open file location").
    pub fn reveal(&mut self, file: &Path) {
        let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
            return;
        };
        self.navigate(dir.to_path_buf());
        self.focus_name = Some(crate::entry::display_name(name).0);
        self.cursor_shown = true; // "Open file location": the file is what you came for
    }

    /// Show a search below the current folder (the caller then calls `begin_load`).
    pub fn start_search(&mut self, query: &str) {
        self.reset_listing();
        self.index_refresh = None;
        self.search = Some(query.trim().to_owned());
    }

    pub fn start_indexed_search(&mut self, query: &str, refresh: bool) -> bool {
        let Some(dirs) = directories::BaseDirs::new() else {
            return false;
        };
        self.navigate(dirs.home_dir().to_path_buf());
        self.start_search(query);
        self.index_refresh = Some(refresh);
        true
    }

    pub fn indexed_search(&self) -> bool {
        self.search.is_some() && self.index_refresh.is_some()
    }

    /// Back to the folder's own listing. Returns false when no search was shown.
    pub fn stop_search(&mut self) -> bool {
        if self.search.take().is_none() {
            return false;
        }
        self.reset_listing();
        true
    }

    pub fn go_back(&mut self) -> bool {
        match self.back.pop() {
            Some(prev) => {
                self.search = None;
                let cur = std::mem::replace(&mut self.path, prev);
                self.forward.push(cur);
                self.reset_listing();
                true
            }
            None => false,
        }
    }

    pub fn go_forward(&mut self) -> bool {
        match self.forward.pop() {
            Some(next) => {
                self.search = None;
                let cur = std::mem::replace(&mut self.path, next);
                self.back.push(cur);
                self.reset_listing();
                true
            }
            None => false,
        }
    }

    /// Go to the parent directory, putting the cursor back on the folder we left.
    pub fn go_up(&mut self) -> bool {
        // up from search results: the folder that was searched
        if self.stop_search() {
            return true;
        }
        // up from the top of an opened archive: back to the folder of the archive file
        if let Some((archive, content)) = crate::archive::source_of(&self.path) {
            if self.path == content {
                if let Some(dir) = archive.parent() {
                    let came_from = archive.file_name().map(|n| crate::entry::display_name(n).0);
                    self.navigate(dir.to_path_buf());
                    self.focus_name = came_from;
                    return true;
                }
            }
        }
        let Some(parent) = self.path.parent().map(Path::to_path_buf) else {
            return false;
        };
        // up from an item of a drive's trash: back to the Trash view, where it is listed
        if crate::trashbin::is_top_item(&self.path) && !crate::trashbin::is_root(&parent) {
            let came_from = crate::entry::display_name(self.path.as_os_str()).0;
            self.navigate(crate::trashbin::files_dir());
            self.focus_name = Some(came_from);
            return true;
        }
        let came_from = self
            .path
            .file_name()
            .map(|n| crate::entry::display_name(n).0);
        self.navigate(parent);
        self.focus_name = came_from;
        true
    }

    fn reset_listing(&mut self) {
        self.entries.clear();
        self.view.clear();
        self.group_by = grouping::for_folder(&self.path);
        self.collapsed.clear();
        self.group_counts.clear();
        self.selection.clear();
        self.cursor = 0;
        self.cursor_shown = false;
        self.anchor = 0;
        self.filter.clear();
        // Recent: last used first
        if crate::recent::is_root(&self.path) {
            self.sort_outside_recent.get_or_insert(self.sort);
            self.sort = SortSpec {
                key: SortKey::Modified,
                ascending: false,
            };
        } else if let Some(s) = self.sort_outside_recent.take() {
            self.sort = s;
        }
        self.error = None;
        self.disk = None;
        self.focus_name = None;
        self.settled = false;
    }

    // ───────────────────────── cursor & selection ─────────────────────────

    pub fn entry_at(&self, row: usize) -> Option<&FileEntry> {
        self.view
            .get(row)
            .filter(|&&i| i & HEADER == 0)
            .map(|&i| &self.entries[i as usize])
    }

    pub fn current(&self) -> Option<&FileEntry> {
        self.entry_at(self.cursor)
    }

    /// The cursor's entry if the cursor is on screen (see `cursor_shown`): what keyboard
    /// commands act on when nothing is selected.
    pub fn focused(&self) -> Option<&FileEntry> {
        self.current().filter(|_| self.cursor_shown)
    }

    pub fn path_of(&self, e: &FileEntry) -> PathBuf {
        self.path.join(e.os_name())
    }

    pub fn is_selected(&self, row: usize) -> bool {
        self.entry_at(row)
            .is_some_and(|e| self.selection.contains(&e.name))
    }

    fn clamp(&self, row: isize) -> usize {
        if self.view.is_empty() {
            0
        } else {
            row.clamp(0, self.view.len() as isize - 1) as usize
        }
    }

    /// Arrow/Page/Home/End. `extend` (Shift) selects the range anchor..cursor.
    pub fn move_cursor(&mut self, delta: isize, extend: bool) {
        let target = self.clamp(self.cursor as isize + delta);
        self.set_cursor(target, extend);
    }

    pub fn set_cursor(&mut self, row: usize, extend: bool) {
        let row = self.clamp(row as isize);
        self.cursor = row;
        self.cursor_shown = true;
        if extend {
            self.select_range(self.anchor, row);
        } else {
            self.selection.clear();
            self.anchor = row;
        }
    }

    pub fn cursor_to_end(&mut self, extend: bool) {
        self.set_cursor(self.view.len().saturating_sub(1), extend);
    }

    fn select_range(&mut self, a: usize, b: usize) {
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.selection.clear();
        for row in lo..=hi {
            if let Some(e) = self.entry_at(row) {
                let name = e.name.clone();
                self.selection.insert(name);
            }
        }
    }

    /// Mouse click with modifiers.
    pub fn click(&mut self, row: usize, ctrl: bool, shift: bool) {
        if row >= self.view.len() {
            return;
        }
        let shown = std::mem::replace(&mut self.cursor_shown, true);
        if shift {
            self.cursor = row;
            self.select_range(self.anchor, row);
        } else if ctrl {
            // make sure the row we were on joins the selection first (if it was on screen)
            if self.selection.is_empty() && shown {
                if let Some(e) = self.current() {
                    let n = e.name.clone();
                    self.selection.insert(n);
                }
            }
            if let Some(e) = self.entry_at(row) {
                let n = e.name.clone();
                if !self.selection.remove(&n) {
                    self.selection.insert(n);
                }
            }
            self.cursor = row;
            self.anchor = row;
        } else {
            self.set_cursor(row, false);
        }
    }

    /// TC "Insert": toggle selection of the cursor row and move down.
    pub fn toggle_current_and_advance(&mut self) {
        self.cursor_shown = true;
        if let Some(e) = self.current() {
            let n = e.name.clone();
            if !self.selection.remove(&n) {
                self.selection.insert(n);
            }
        }
        if self.cursor + 1 < self.view.len() {
            self.cursor += 1;
            self.anchor = self.cursor;
        }
    }

    pub fn select_all(&mut self) {
        let names: Vec<String> = self
            .view
            .iter()
            .filter(|&&i| i & HEADER == 0)
            .map(|&i| self.entries[i as usize].name.clone())
            .collect();
        self.selection = names.into_iter().collect();
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    /// Esc / a click on empty space: nothing selected and no cursor on screen, so Delete,
    /// F2, F5… have nothing to act on (as right after entering a folder).
    pub fn deselect_all(&mut self) {
        self.selection.clear();
        self.cursor_shown = false;
    }

    /// Entries an operation should act on: the selection, or else the cursor row.
    pub fn target_entries(&self) -> Vec<&FileEntry> {
        if self.selection.is_empty() {
            // a cursor that isn't on screen is no target
            self.focused().into_iter().collect()
        } else {
            self.view
                .iter()
                .filter(|&&i| i & HEADER == 0)
                .map(|&i| &self.entries[i as usize])
                .filter(|e| self.selection.contains(&e.name))
                .collect()
        }
    }

    pub fn target_paths(&self) -> Vec<PathBuf> {
        self.target_entries()
            .into_iter()
            .map(|e| self.path_of(e))
            .collect()
    }

    /// (count, total bytes of files) of the effective selection.
    pub fn selection_summary(&self) -> (usize, u64) {
        let t = self.target_entries();
        (t.len(), t.iter().map(|e| e.size).sum())
    }
}

/// `/home/me/x` → `[("/", "/"), ("home", "/home"), ("me", "/home/me"), ("x", "/home/me/x")]`
pub fn breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    // inside the Applications tree: "Applications › Internet" instead of the cache path
    // inside an opened archive: the archive's real path, then the folders in it
    if let Some((archive, content)) = crate::archive::source_of(path) {
        let mut out = breadcrumbs(&archive);
        if let Some(last) = out.last_mut() {
            last.1 = content.clone();
        }
        let mut acc = content.clone();
        for comp in path
            .strip_prefix(&content)
            .unwrap_or(Path::new(""))
            .components()
        {
            acc.push(comp);
            out.push((comp.as_os_str().to_string_lossy().into_owned(), acc.clone()));
        }
        return out;
    }
    if crate::gallery::is_root(path) {
        return vec![(
            crate::i18n::text("Gallery", "Galerija").to_string(),
            path.to_path_buf(),
        )];
    }
    if crate::recent::is_root(path) {
        return vec![(
            crate::i18n::text("Recent", "Nedavno").to_string(),
            path.to_path_buf(),
        )];
    }
    if let Some(trash) = crate::trashbin::files_dir_of(path) {
        let rest = path.strip_prefix(&trash).unwrap_or(Path::new(""));
        let mut out = vec![(
            crate::i18n::text("Trash", "Kanta").to_string(),
            crate::trashbin::files_dir(),
        )];
        let mut acc = trash;
        for comp in rest.components() {
            acc.push(comp);
            out.push((comp.as_os_str().to_string_lossy().into_owned(), acc.clone()));
        }
        return out;
    }
    let apps = crate::appmenu::tree_root();
    if let Ok(rest) = path.strip_prefix(&apps) {
        let mut out = vec![(
            crate::i18n::text("Applications", "Programi").to_string(),
            apps.clone(),
        )];
        let mut acc = apps;
        for comp in rest.components() {
            acc.push(comp);
            out.push((comp.as_os_str().to_string_lossy().into_owned(), acc.clone()));
        }
        return out;
    }
    // a drive / phone / share starts with its name, the home folder with "Home"
    let start = crate::places::mount_of(path)
        .map(|(root, label, _)| (root, label))
        .or_else(|| {
            let home = directories::BaseDirs::new()?.home_dir().to_path_buf();
            (home.parent().is_some() && path.starts_with(&home))
                .then(|| (home, crate::i18n::text("Home", "Lični folder").to_string()))
        });
    if let Some((root, label)) = start {
        let mut out = vec![(label, root.clone())];
        let mut acc = root.clone();
        for comp in path
            .strip_prefix(&root)
            .unwrap_or(Path::new(""))
            .components()
        {
            acc.push(comp);
            out.push((comp.as_os_str().to_string_lossy().into_owned(), acc.clone()));
        }
        return out;
    }
    let mut acc = PathBuf::new();
    let mut out = Vec::new();
    for comp in path.components() {
        acc.push(comp);
        let label = match comp {
            Component::RootDir => "/".to_string(),
            c => c.as_os_str().to_string_lossy().into_owned(),
        };
        out.push((label, acc.clone()));
    }
    out
}

/// The sidebar icon kind for the place a breadcrumb trail starts at (see `Crumb` in the UI):
/// 0 home, 3 drive (and `/`), 5 phone, 6 network, 7 applications, 9 trash, 10 gallery,
/// 11 recent, -1 none.
pub fn crumb_icon(first: &Path) -> i32 {
    use crate::places::PlaceKind;
    if let Some((root, _, kind)) = crate::places::mount_of(first) {
        if root == first {
            return match kind {
                PlaceKind::Device => 5,
                PlaceKind::Network => 6,
                _ => 3,
            };
        }
    }
    if first == Path::new("/") {
        3
    } else if directories::BaseDirs::new().is_some_and(|b| b.home_dir() == first) {
        0
    } else if crate::trashbin::is_root(first) {
        9
    } else if crate::gallery::is_root(first) {
        10
    } else if crate::recent::is_root(first) {
        11
    } else if first == crate::appmenu::tree_root() {
        7
    } else {
        -1
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;
    use crate::entry::EntryKind;

    fn ent(name: &str, secs: i64) -> FileEntry {
        FileEntry {
            name: name.into(),
            name_lower: name.to_lowercase(),
            kind: EntryKind::File,
            is_symlink: false,
            size: 1,
            modified: Some(secs),
            mode: 0o644,
            raw: None,
            created: None,
        }
    }

    #[test]
    fn headers_collapse_and_selection() {
        let now = chrono::Local::now().timestamp();
        // "a minute ago" is yesterday when the test runs at 00:00:30: never before midnight
        let midnight = chrono::Local::now()
            .date_naive()
            .and_hms_opt(0, 0, 0)
            .and_then(|d| d.and_local_timezone(chrono::Local).earliest())
            .map_or(now, |d| d.timestamp());
        let today = |back: i64| (now - back).max(midnight);
        let mut t = Tab::new(PathBuf::from("/nonexistent-group-test"));
        t.entries = vec![
            ent("old.txt", now - 400 * 86_400),
            ent("b.txt", today(60)),
            ent("a.txt", today(30)),
        ];
        t.group_by = GroupBy::Date;
        t.rebuild_view(true);
        // Today: a, b   A long time ago: old
        assert_eq!(t.view.len(), 5);
        let h = t.header_at(0).unwrap();
        assert_eq!((h.label.as_str(), h.count), ("Today", 2));
        assert_eq!(t.entry_at(1).unwrap().name, "a.txt");
        assert!(t.entry_at(0).is_none() && t.entry_at(3).is_none());
        assert_eq!(t.header_at(3).unwrap().label, "A long time ago");
        assert_eq!(t.item_count(), 3);

        t.select_all();
        assert_eq!(t.selection.len(), 3);
        t.select_group(0, false);
        assert_eq!(t.selection.len(), 2);
        t.cursor = 0;
        assert!(t.target_entries().len() == 2);
        t.selection.clear();
        assert!(t.target_entries().is_empty()); // the cursor on a header targets nothing

        assert!(t.toggle_group(0));
        assert_eq!(t.view.len(), 3); // header, header, old
        assert!(t.header_at(0).unwrap().collapsed);
        assert_eq!(t.header_at(0).unwrap().count, 2);
        assert_eq!(t.cursor, 0);
        t.toggle_group(0);
        assert_eq!(t.view.len(), 5);

        t.set_group_by(GroupBy::None);
        assert_eq!(t.view.len(), 3);
        assert!(!t.is_grouped());

        // an archive extracted today keeps yesterday's modified date, but it arrived today
        t.entries[0].created = Some(today(5));
        t.set_group_by(GroupBy::Date);
        let h = t.header_at(0).unwrap();
        assert_eq!((h.label.as_str(), h.count), ("Today", 3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn file(name: &str) -> FileEntry {
        FileEntry {
            name: name.into(),
            name_lower: name.to_lowercase(),
            kind: EntryKind::File,
            is_symlink: false,
            size: 10,
            modified: None,
            mode: 0o644,
            raw: None,
            created: None,
        }
    }

    fn tab_with(names: &[&str]) -> Tab {
        let mut t = Tab::new(PathBuf::from("/tmp/x"));
        t.entries = names.iter().map(|n| file(n)).collect();
        t.rebuild_view(true);
        t
    }

    #[test]
    fn history() {
        let mut t = Tab::new("/a".into());
        t.navigate("/a/b".into());
        t.navigate("/a/b/c".into());
        assert!(t.go_back());
        assert_eq!(t.path, PathBuf::from("/a/b"));
        assert!(t.go_forward());
        assert_eq!(t.path, PathBuf::from("/a/b/c"));
        assert!(t.go_up());
        assert_eq!(t.path, PathBuf::from("/a/b"));
        assert!(t.forward.is_empty());
    }

    #[test]
    fn filter_and_hidden() {
        let mut t = tab_with(&["a.txt", "B.TXT", ".hidden", "c.rs"]);
        assert_eq!(t.view.len(), 3);
        t.toggle_hidden();
        assert_eq!(t.view.len(), 4);
        t.set_filter("txt");
        assert_eq!(t.view.len(), 2);
    }

    #[test]
    fn selection_modes() {
        let mut t = tab_with(&["a", "b", "c", "d"]);
        t.click(1, false, false);
        t.click(3, false, true);
        assert_eq!(t.selection_summary().0, 3);
        t.click(0, true, false); // ctrl toggles
        assert_eq!(t.selection_summary().0, 4);
        t.set_cursor(2, false);
        assert!(t.selection.is_empty());
        assert_eq!(t.target_entries().len(), 1); // cursor row only
    }

    /// A freshly opened folder has no target: Delete / F2 / F5 do nothing until a click or
    /// a key puts the cursor on screen. Ctrl+click doesn't pull the hidden row in either.
    #[test]
    fn hidden_cursor_targets_nothing() {
        let mut t = tab_with(&["a", "b", "c"]);
        t.cursor_shown = false;
        assert!(t.target_entries().is_empty() && t.focused().is_none());
        t.click(2, true, false);
        assert_eq!(
            t.target_entries()
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["c"]
        );
        t.navigate(PathBuf::from("/elsewhere"));
        assert!(!t.cursor_shown);
        t.set_cursor(0, false);
        assert!(t.cursor_shown);
        // Esc after a click: nothing left to act on
        t.deselect_all();
        assert!(t.target_entries().is_empty());
    }

    #[test]
    fn cursor_follows_name_across_reload_with_different_order() {
        let mut t = tab_with(&["a", "b", "c", "d"]);
        t.set_cursor(2, false); // "c"
        t.mark_reload();
        let gen = t.gen;
        // loader delivers a different order + a new file that sorts before the cursor
        let batch: Vec<FileEntry> = ["d", "c", "0new", "b", "a"]
            .iter()
            .map(|n| file(n))
            .collect();
        t.apply(LoadEvent::Batch {
            gen,
            entries: batch,
        });
        t.apply(LoadEvent::Done { gen, disk: None });
        assert_eq!(t.current().unwrap().name, "c");
        assert_eq!(t.cursor, 3); // 0new, a, b, c
    }

    #[test]
    fn fresh_navigation_keeps_cursor_at_top_while_batches_arrive() {
        let mut t = Tab::new("/a".into());
        t.navigate("/b".into());
        t.mark_reload();
        let gen = t.gen;
        let mk = |names: &[&str]| names.iter().map(|n| file(n)).collect::<Vec<_>>();
        t.apply(LoadEvent::Batch {
            gen,
            entries: mk(&["m", "n"]),
        });
        // later batches contain names that sort *before* the first batch (arbitrary read_dir order)
        t.last_rebuild = None;
        t.apply(LoadEvent::Batch {
            gen,
            entries: mk(&["a", "b", "c"]),
        });
        t.apply(LoadEvent::Done { gen, disk: None });
        assert_eq!(t.cursor, 0);
        assert_eq!(t.current().unwrap().name, "a");
    }

    #[test]
    fn go_up_puts_cursor_on_folder_we_left() {
        let mut t = Tab::new("/p/child".into());
        assert!(t.go_up());
        t.mark_reload();
        let gen = t.gen;
        let mut dirs: Vec<FileEntry> = ["alpha", "child", "zeta"].iter().map(|n| file(n)).collect();
        dirs.iter_mut().for_each(|e| e.kind = EntryKind::Dir);
        t.apply(LoadEvent::Batch { gen, entries: dirs });
        t.apply(LoadEvent::Done { gen, disk: None });
        assert_eq!(t.current().unwrap().name, "child");
    }

    #[test]
    fn crumbs() {
        let c = breadcrumbs(Path::new("/home/me"));
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].0, "/");
        assert_eq!(c[2].1, PathBuf::from("/home/me"));
    }

    /// A drive starts the trail with its name, home with "Home"; every crumb still leads to
    /// a real folder (the address bar navigates by these paths).
    #[test]
    fn crumbs_start_at_places() {
        use crate::places::{remember_mounts, Place, PlaceKind};
        let usb = PathBuf::from("/run/media/test-user/KINGSTON");
        remember_mounts(&[Place {
            label: "Kingston 32 GB".into(),
            path: usb.clone(),
            kind: PlaceKind::Drive,
            free: None,
            total: None,
            device: None,
            ejectable: true,
            note: None,
        }]);
        let c = breadcrumbs(&usb.join("Slike/2026"));
        assert_eq!(
            c.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
            ["Kingston 32 GB", "Slike", "2026"]
        );
        assert_eq!(c[0].1, usb);
        assert_eq!(c[2].1, usb.join("Slike/2026"));
        assert_eq!(crumb_icon(&c[0].1), 3);
        remember_mounts(&[]);
        if let Some(home) = directories::BaseDirs::new()
            .map(|b| b.home_dir().to_path_buf())
            .filter(|h| h.parent().is_some())
        {
            let c = breadcrumbs(&home.join("Downloads"));
            assert_eq!(c[0], ("Home".to_string(), home.clone()));
            assert_eq!(c[1].1, home.join("Downloads"));
            assert_eq!(crumb_icon(&home), 0);
        }
        assert_eq!(crumb_icon(Path::new("/")), 3);
    }
}

#[test]
fn expired_read_keeps_last_listing_and_rejects_late_events() {
    let mut t = Tab::new("/tmp".into());
    t.mark_reload();
    let gen = t.gen;
    let item = FileEntry::from_path(Path::new("/tmp")).unwrap();
    t.apply(LoadEvent::Batch {
        gen,
        entries: vec![item],
    });
    t.apply(LoadEvent::Done { gen, disk: None });
    t.mark_reload();
    let gen = t.gen;
    assert!(t.expire_read(gen));
    assert!(!t.apply(LoadEvent::Done { gen, disk: None }));
    assert_eq!(t.item_count(), 1);
    assert!(t.error.is_some() && !t.loading);
}

#[cfg(test)]
#[test]
fn home_index_scope_and_return() {
    let mut tab = Tab::new("/tmp".into());
    assert!(tab.start_indexed_search("one", true));
    assert_eq!(tab.path, directories::BaseDirs::new().unwrap().home_dir());
    assert!(tab.indexed_search());
    assert!(tab.stop_search());
    assert!(!tab.indexed_search());
    assert!(tab.go_back());
    assert_eq!(tab.path, Path::new("/tmp"));
    tab.start_search("two");
    assert!(!tab.indexed_search());
}
