//! Lazy Slint models over the core `Workspace`.
//!
//! Slint's `ListView` only asks for the rows that are on screen, and these models
//! format a row (size/date strings, type label …) only at that moment — so a
//! 100,000 entry folder costs nothing until it is scrolled to.
//!
//! They use `try_borrow` so a (bug-induced) re-entrant call can never panic.

use crate::{thumbs::ThumbCache, FileRow};
use fm_core::{fmt, thumbs::supported, Tab, Workspace};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, VecModel};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    rc::Rc,
};

/// `a_very_long_name_of_a_file.tar.gz` → `a_very_long_n…_file.tar.gz`: at most `max` chars,
/// the end (extension) is kept.
pub fn shorten(name: &str, max: usize) -> String {
    let n = name.chars().count();
    if n <= max {
        return name.to_owned();
    }
    let tail = (max * 2 / 5).max(6);
    let head = max - tail - 1;
    let h: String = name.chars().take(head).collect();
    let t: String = name.chars().skip(n - tail).collect();
    format!("{h}…{t}")
}

/// Heights of grid lines (the same numbers as in pane.slint).
pub const GRID_ROW_H: f32 = 108.0;
pub const GRID_HEADER_H: f32 = 34.0;
/// Gallery: the height a justified row aims at, the gap between pictures, the month heading.
pub const GALLERY_ROW_H: f32 = 170.0;
pub const GALLERY_GAP: f32 = 4.0;
pub const GALLERY_HEADER_H: f32 = 46.0;
/// left padding of a grid line (pane.slint)
pub const GRID_PAD_X: f32 = 8.0;

/// One line of the grid: a group header or the view rows `a..b` side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Header(usize),
    Cells(usize, usize),
}

impl Line {
    pub fn first(self) -> usize {
        match self {
            Line::Header(r) | Line::Cells(r, _) => r,
        }
    }
}

/// Where everything of a grid / Gallery pane goes.
#[derive(Debug, Default, Clone)]
pub struct Layout {
    pub lines: Vec<Line>,
    /// height of each line (gap included)
    pub heights: Vec<f32>,
    /// tile width of each view row (0 for headers)
    pub widths: Vec<f32>,
    /// height of the tiles of each line
    pub tile_h: Vec<f32>,
    /// y of every line's top, plus the total at the end (filled by `with_tops`)
    pub tops: Vec<f32>,
}

impl Layout {
    /// Fill `tops` (running sum of the heights): exact positions for every line.
    pub fn with_tops(mut self) -> Self {
        let mut y = 0.0;
        self.tops = Vec::with_capacity(self.heights.len() + 1);
        for h in &self.heights {
            self.tops.push(y);
            y += h;
        }
        self.tops.push(y);
        self
    }
    pub fn top_of(&self, line: usize) -> f32 {
        match self.tops.get(line) {
            Some(t) => *t,
            None => self.heights[..line.min(self.heights.len())].iter().sum(),
        }
    }
    /// Lines that touch the band `[y0, y1)`: `(first, end)`.
    pub fn lines_between(&self, y0: f32, y1: f32) -> (usize, usize) {
        let n = self.heights.len();
        if self.tops.len() != n + 1 || n == 0 {
            return (0, n);
        }
        // first line whose bottom is below y0; first line whose top is at / past y1
        let first = self.tops[1..].partition_point(|&b| b <= y0).min(n);
        let end = self.tops[..n].partition_point(|&t| t < y1).max(first);
        (first, end)
    }
    pub fn total(&self) -> f32 {
        self.heights.iter().sum()
    }
    /// x of the left edge of view row `r` (which sits in line `li`), from the content's left
    pub fn x_of(&self, li: usize, r: usize, gap: f32) -> f32 {
        match self.lines.get(li) {
            Some(Line::Cells(a, _)) => {
                GRID_PAD_X + (*a..r).map(|i| self.widths[i] + gap).sum::<f32>()
            }
            _ => GRID_PAD_X,
        }
    }
}

/// Lay the view out in lines of `cols` cells; every group starts on a new line under its header.
pub fn grid_lines(tab: &Tab, cols: usize) -> Vec<Line> {
    let cols = cols.max(1);
    let n = tab.view.len();
    if !tab.is_grouped() {
        return (0..n.div_ceil(cols))
            .map(|l| Line::Cells(l * cols, ((l + 1) * cols).min(n)))
            .collect();
    }
    let mut out = Vec::new();
    let mut r = 0;
    while r < n {
        if tab.header_at(r).is_some() {
            out.push(Line::Header(r));
            r += 1;
            continue;
        }
        let start = r;
        while r < n && r - start < cols && tab.header_at(r).is_none() {
            r += 1;
        }
        out.push(Line::Cells(start, r));
    }
    out
}

/// Grid / thumbnail view: fixed cells.
fn fixed_layout(tab: &Tab, cols: usize, cell_w: f32) -> Layout {
    let lines = grid_lines(tab, cols);
    let heights: Vec<f32> = lines
        .iter()
        .map(|l| {
            if matches!(l, Line::Header(_)) {
                GRID_HEADER_H
            } else {
                cell_w - 4.0
            }
        })
        .collect();
    let tile_h = heights.iter().map(|h| h - 4.0).collect();
    let widths = (0..tab.view.len())
        .map(|r| {
            if tab.header_at(r).is_some() {
                0.0
            } else {
                cell_w
            }
        })
        .collect();
    Layout {
        lines,
        heights,
        widths,
        tile_h,
        tops: Vec::new(),
    }
}

/// Gallery: justified rows (Google Photos / Windows 11). Pictures keep their shape, every
/// full row is exactly `width` wide and about `GALLERY_ROW_H` high; a group's last row is
/// not stretched. `None` = a month heading.
fn justified(aspects: &[Option<f32>], width: f32, target: f32) -> Layout {
    let w = width.max(200.0);
    let mut l = Layout {
        widths: vec![0.0; aspects.len()],
        ..Default::default()
    };
    let mut r = 0;
    while r < aspects.len() {
        if aspects[r].is_none() {
            l.lines.push(Line::Header(r));
            l.heights.push(GALLERY_HEADER_H);
            l.tile_h.push(0.0);
            r += 1;
            continue;
        }
        let start = r;
        let mut sum = 0.0;
        let mut full = false;
        while let Some(Some(a)) = aspects.get(r) {
            sum += a;
            r += 1;
            let gaps = GALLERY_GAP * (r - start - 1) as f32;
            if sum * target + gaps >= w {
                full = true;
                break;
            }
        }
        let gaps = GALLERY_GAP * (r - start - 1) as f32;
        let h = if full {
            ((w - gaps) / sum).min(target * 2.0)
        } else {
            target
        };
        let h = h.floor();
        // whole pixels; in a full row the last picture takes what rounding left over
        let mut used = 0.0;
        for (i, a) in aspects.iter().enumerate().take(r).skip(start) {
            let a = a.unwrap_or(1.5);
            let tw = if full && i + 1 == r {
                (w - gaps - used).max(8.0)
            } else {
                (a * h).floor().max(8.0)
            };
            l.widths[i] = tw;
            used += tw;
        }
        l.lines.push(Line::Cells(start, r));
        l.heights.push(h + GALLERY_GAP);
        l.tile_h.push(h);
    }
    l
}

fn gallery_layout(tab: &Tab, width: f32, target: f32) -> Layout {
    let aspects: Vec<Option<f32>> = (0..tab.view.len())
        .map(|r| {
            tab.entry_at(r)
                .map(|e| fm_core::gallery::aspect(&tab.path_of(e)))
        })
        .collect();
    justified(&aspects, width, target)
}

/// The line holding view row `row`.
pub fn line_of(lines: &[Line], row: usize) -> Option<usize> {
    let i = lines.partition_point(|l| l.first() <= row);
    i.checked_sub(1)
}

fn header_row(tab: &Tab, row: usize) -> Option<FileRow> {
    let h = tab.header_at(row)?;
    Some(FileRow {
        index: row as i32,
        name: h.label.as_str().into(),
        short_name: h.label.as_str().into(),
        is_header: true,
        collapsed: h.collapsed,
        count: h.count as i32,
        cursor: row == tab.cursor && tab.cursor_shown,
        ..Default::default()
    })
}

pub fn make_row(
    tab: &Tab,
    row: usize,
    thumbs: Option<&ThumbCache>,
    icon_px: u32,
) -> Option<FileRow> {
    if tab.header_at(row).is_some() {
        return header_row(tab, row);
    }
    let e = tab.entry_at(row)?;
    // Gallery and search entries are named by a path: show the file's own name
    let shown = if e.name.contains('/') {
        e.name.rsplit('/').next().unwrap_or(&e.name)
    } else {
        e.name.as_str()
    };
    let gallery = fm_core::gallery::is_root(&tab.path);
    let thumb = thumbs
        .filter(|_| !e.is_dir() && supported(&e.name) && (gallery || fm_core::thumbs::enabled()))
        .and_then(|c| {
            let px = if gallery || icon_px > 80 {
                fm_core::thumbs::LARGE_PX
            } else {
                fm_core::thumbs::THUMB_PX
            };
            c.lookup(&tab.path_of(e), e.modified.unwrap_or(0), e.size, px)
        });
    let apps_root = fm_core::appmenu::tree_root();
    // launchers, and the category folders at the top of the tree
    let in_apps = tab.path.starts_with(&apps_root) && (!e.is_dir() || tab.path == apps_root);
    let icon = if in_apps {
        crate::icons::app_icon(&tab.path.join(&e.name), e.is_dir(), icon_px)
    } else {
        crate::icons::image_for(
            &e.name,
            e.is_dir(),
            !e.is_dir() && e.mode & 0o111 != 0,
            icon_px,
        )
    };
    Some(FileRow {
        index: row as i32,
        // a drive's trash items in the Trash view are named by their absolute path too
        name: if gallery || e.name.starts_with('/') {
            shown.into()
        } else {
            e.name.as_str().into()
        },
        size: if e.is_dir() {
            "".into()
        } else {
            fmt::format_size(e.size).into()
        },
        modified: e.modified.map(fmt::format_date).unwrap_or_default().into(),
        kind: e.type_label().into(),
        perms: e.perms_string().into(),
        is_dir: e.is_dir(),
        is_link: e.is_symlink && !in_apps,
        is_archive: !e.is_dir() && fm_core::tools::is_archive_name(&e.name),
        selected: tab.selection.contains(&e.name),
        cursor: row == tab.cursor && tab.cursor_shown,
        has_icon: icon.is_some(),
        short_name: shorten(shown, 26).into(),
        icon: icon.unwrap_or_default(),
        has_thumb: thumb.is_some(),
        media_time: thumb
            .as_ref()
            .map(|t| t.duration.clone())
            .unwrap_or_default(),
        thumb_aspect: thumb.as_ref().map_or(1., |t| t.aspect),
        thumb: thumb.map(|t| t.image).unwrap_or_default(),
        is_header: false,
        collapsed: false,
        count: 0,
        tile_w: 0.0,
    })
}

pub struct RowModel {
    ws: Rc<RefCell<Workspace>>,
    pane: usize,
    notify: ModelNotify,
}

impl RowModel {
    pub fn new(ws: Rc<RefCell<Workspace>>, pane: usize) -> Rc<Self> {
        Rc::new(RowModel {
            ws,
            pane,
            notify: ModelNotify::default(),
        })
    }
    pub fn reset(&self) {
        self.notify.reset();
    }
    /// Repaint only these rows. Delegates survive, which is what lets a mouse press turn
    /// into a drag: a full `reset` would destroy the very row under the pointer.
    pub fn changed(&self, rows: &[usize]) {
        for r in rows {
            self.notify.row_changed(*r);
        }
    }
}

impl Model for RowModel {
    type Data = FileRow;
    fn row_count(&self) -> usize {
        self.ws
            .try_borrow()
            .map(|w| w.panes[self.pane].tab().view.len())
            .unwrap_or(0)
    }
    fn row_data(&self, row: usize) -> Option<FileRow> {
        let w = self.ws.try_borrow().ok()?;
        make_row(w.panes[self.pane].tab(), row, None, 16)
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Same data chunked into rows of `cols` cells for the grid view.
pub struct GridModel {
    ws: Rc<RefCell<Workspace>>,
    thumbs: Rc<ThumbCache>,
    pane: usize,
    cols: Cell<usize>,
    pub(super) tile_width: Cell<f32>,
    notify: ModelNotify,
    /// One persistent cell model per grid row. A fresh `VecModel` on every `row_data` call would
    /// make Slint destroy and rebuild the cells of that row — including the one under the mouse,
    /// which kills a drag that has just started (a press changes the selection → row refresh).
    cells: RefCell<std::collections::HashMap<usize, Rc<VecModel<FileRow>>>>,
    /// layout of the current view (recomputed after every reset)
    lines: RefCell<Option<Rc<Layout>>>,
    /// The lines the model holds: the grid is a plain scroll area whose rows sit at the exact
    /// y the layout gives them, and only the lines around the visible band exist. (A ListView
    /// only estimates the position of rows it has not built; with lines of different heights
    /// its content height and scroll position jumped back and forth while scrolling.)
    window: Cell<(usize, usize)>,
    window_valid: Cell<bool>,
    /// the visible band: scroll offset and height (px)
    view: Cell<(f32, f32)>,
    /// px available for tiles (Gallery's justified rows)
    width: std::cell::Cell<f32>,
}

impl GridModel {
    pub fn new(ws: Rc<RefCell<Workspace>>, pane: usize, thumbs: Rc<ThumbCache>) -> Rc<Self> {
        Rc::new(GridModel {
            ws,
            thumbs,
            pane,
            cols: Cell::new(1),
            tile_width: Cell::new(112.),
            notify: ModelNotify::default(),
            cells: RefCell::new(Default::default()),
            lines: RefCell::new(None),
            window: Cell::new((0, 0)),
            window_valid: Cell::new(false),
            view: Cell::new((0.0, 800.0)),
            width: std::cell::Cell::new(0.0),
        })
    }
    pub fn set_cols(&self, cols: usize) {
        let cols = cols.max(1);
        if self.cols.get() != cols {
            self.cols.set(cols);
            self.cells.borrow_mut().clear();
            self.lines.borrow_mut().take();
            self.window_valid.set(false);
            self.notify.reset();
        }
    }
    pub fn cols(&self) -> usize {
        self.cols.get()
    }
    pub fn reset(&self) {
        // the cell models stay: `row_data` refills them in place (a drag keeps its delegate)
        self.lines.borrow_mut().take();
        self.window_valid.set(false);
        self.notify.reset();
    }
    /// The lines that should exist for the visible band: one screen of margin each way.
    fn wanted(&self, lay: &Layout) -> (usize, usize) {
        let (top, h) = self.view.get();
        let h = h.max(200.0);
        lay.lines_between(top - h, top + 2.0 * h)
    }
    /// The line window, made current if a reset invalidated it.
    fn window(&self) -> (usize, usize) {
        if !self.window_valid.get() {
            let lay = self.lines();
            if !lay.tops.is_empty() || lay.lines.is_empty() {
                self.window.set(self.wanted(&lay));
                self.window_valid.set(true);
            }
        }
        self.window.get()
    }
    /// The grid scrolled (or was resized): lines that left the band go, new ones come —
    /// the rest stay as they are (no rebuild, no flicker).
    pub fn scrolled(&self, top: f32, height: f32) {
        self.view.set((top.max(0.0), height));
        if !self.window_valid.get() {
            return; // the next row_count makes it
        }
        let lay = self.lines();
        let (s0, e0) = self.window.get();
        let (s1, e1) = self.wanted(&lay);
        if (s0, e0) == (s1, e1) {
            return;
        }
        if s1 >= e0 || e1 <= s0 {
            // a far jump: nothing to keep
            self.window.set((s1, e1));
            self.notify.reset();
            return;
        }
        let (mut s, mut e) = (s0, e0);
        if s1 > s {
            let n = s1 - s;
            s = s1;
            self.window.set((s, e));
            self.notify.row_removed(0, n);
        }
        if e1 < e {
            let n = e - e1;
            e = e1;
            self.window.set((s, e));
            self.notify.row_removed(e - s, n);
        }
        if s1 < s {
            let n = s - s1;
            s = s1;
            self.window.set((s, e));
            self.notify.row_added(0, n);
        }
        if e1 > e {
            let n = e1 - e;
            let at = e - s;
            e = e1;
            self.window.set((s, e));
            self.notify.row_added(at, n);
        }
        // cell models of lines far away are not needed any more
        self.cells
            .borrow_mut()
            .retain(|&li, _| li + 64 >= s && li < e + 64);
    }
    /// The grid layout of the pane's current view (cached until the next reset).
    pub fn lines(&self) -> Rc<Layout> {
        if let Some(l) = self.lines.borrow().as_ref() {
            return l.clone();
        }
        let Ok(w) = self.ws.try_borrow() else {
            return Rc::default(); // (never cached: a later call sees the real view)
        };
        let tab = w.panes[self.pane].tab();
        let l = Rc::new(
            if fm_core::gallery::is_root(&tab.path) {
                gallery_layout(
                    tab,
                    self.width.get() - 2.0 * GRID_PAD_X,
                    GALLERY_ROW_H * self.tile_width.get() / 112.,
                )
            } else {
                fixed_layout(tab, self.cols.get(), self.tile_width.get())
            }
            .with_tops(),
        );
        *self.lines.borrow_mut() = Some(l.clone());
        l
    }
    /// The pane got wider / narrower: the Gallery's rows are laid out again.
    pub fn set_width(&self, px: f32) {
        if (self.width.get() - px).abs() >= 1.0 {
            self.width.set(px);
            self.lines.borrow_mut().take();
            self.cells.borrow_mut().clear();
            self.window_valid.set(false);
            self.notify.reset();
        }
    }
    pub fn changed(&self, rows: &[usize]) {
        let lay = self.lines();
        let mut grid_rows: Vec<usize> = rows
            .iter()
            .filter_map(|&r| line_of(&lay.lines, r))
            .collect();
        grid_rows.sort_unstable();
        grid_rows.dedup();
        let (s, e) = self.window();
        for r in grid_rows.into_iter().filter(|&r| r >= s && r < e) {
            self.notify.row_changed(r - s);
        }
    }
}

impl Model for GridModel {
    type Data = crate::GridRow;
    fn row_count(&self) -> usize {
        let (s, e) = self.window();
        e - s
    }
    fn row_data(&self, row: usize) -> Option<crate::GridRow> {
        let (s, e) = self.window();
        if row >= e - s {
            return None;
        }
        let row = s + row; // the line, in the whole layout
        let lay = self.lines();
        let top = lay.top_of(row);
        let line = *lay.lines.get(row)?;
        let height = lay.heights.get(row).copied().unwrap_or(GRID_ROW_H);
        let w = self.ws.try_borrow().ok()?;
        let tab = w.panes[self.pane].tab();
        let (a, b) = match line {
            Line::Header(r) => {
                return Some(crate::GridRow {
                    cells: ModelRc::default(),
                    is_header: true,
                    header: header_row(tab, r)?,
                    height,
                    tile_h: 0.0,
                    top,
                    line: row as i32,
                })
            }
            Line::Cells(a, b) => (a, b),
        };
        let pane = &w.panes[self.pane];
        let thumbs = (pane.view_mode.is_grid() || fm_core::gallery::is_root(&tab.path))
            .then_some(&*self.thumbs);
        let cells: Vec<FileRow> = (a..b)
            .filter_map(|i| {
                let mut c = make_row(
                    tab,
                    i,
                    thumbs,
                    (self.tile_width.get() - 64.).max(32.) as u32,
                )?;
                c.tile_w = lay.widths.get(i).copied().unwrap_or(112.0);
                Some(c)
            })
            .collect();
        if cells.is_empty() {
            return None;
        }
        let mut map = self.cells.borrow_mut();
        let vm = match map.get(&row) {
            Some(vm) if vm.row_count() == cells.len() => {
                // same shape: update the cells where they are
                for (i, c) in cells.into_iter().enumerate() {
                    vm.set_row_data(i, c);
                }
                vm.clone()
            }
            _ => {
                let vm = Rc::new(VecModel::from(cells));
                map.insert(row, vm.clone());
                vm
            }
        };
        Some(crate::GridRow {
            cells: ModelRc::from(vm as Rc<dyn Model<Data = FileRow>>),
            is_header: false,
            header: FileRow::default(),
            height,
            tile_h: lay.tile_h.get(row).copied().unwrap_or(0.0),
            top,
            line: row as i32,
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_lines_start_groups_on_new_lines() {
        let mut t = Tab::new(std::path::PathBuf::from("/nonexistent-grid-test"));
        let now = chrono_now();
        let mk = |n: &str, s: i64| fm_core::FileEntry {
            name: n.into(),
            name_lower: n.into(),
            kind: fm_core::EntryKind::File,
            is_symlink: false,
            size: 1,
            modified: Some(s),
            mode: 0o644,
            raw: None,
            created: None,
        };
        t.entries = (0..5)
            .map(|i| mk(&format!("t{i}"), now - 10))
            .chain([mk("old", now - 900 * 86_400)])
            .collect();
        t.rebuild_view(true);
        assert_eq!(grid_lines(&t, 2).len(), 3); // ungrouped: 6 cells in lines of 2
        for width in [80., 112., 224.] {
            let layout = fixed_layout(&t, 2, width);
            assert_eq!(layout.heights, vec![width - 4.; 3]);
            assert_eq!(layout.tile_h, vec![width - 8.; 3]);
            assert_eq!(layout.widths, vec![width; 6]);
        }
        t.group_by = fm_core::grouping::GroupBy::Date;
        t.rebuild_view(true);
        let l = grid_lines(&t, 2);
        assert_eq!(
            l,
            vec![
                Line::Header(0),
                Line::Cells(1, 3),
                Line::Cells(3, 5),
                Line::Cells(5, 6),
                Line::Header(6),
                Line::Cells(7, 8)
            ]
        );
        assert_eq!(line_of(&l, 0), Some(0));
        assert_eq!(line_of(&l, 4), Some(2));
        assert_eq!(line_of(&l, 7), Some(5));
    }

    #[test]
    fn gallery_zoom_changes_row_count() {
        let images = [Some(1.0); 12];
        let small = justified(&images, 672., 120.);
        let large = justified(&images, 672., 340.);
        assert!(large.lines.len() > small.lines.len());
        assert!(large.tile_h[0] > small.tile_h[0]);
    }
    #[test]
    fn justified_rows_fill_the_width() {
        let a = |v: f32| Some(v);
        // heading, 6 pictures, heading, 1 picture
        let asp = [
            None,
            a(1.5),
            a(0.75),
            a(1.5),
            a(1.5),
            a(1.0),
            a(1.5),
            None,
            a(1.5),
        ];
        let l = justified(&asp, 1000.0, GALLERY_ROW_H);
        assert_eq!(l.lines[0], Line::Header(0));
        for (li, line) in l.lines.iter().enumerate() {
            if let Line::Cells(s, e) = *line {
                let w: f32 =
                    (s..e).map(|i| l.widths[i]).sum::<f32>() + GALLERY_GAP * (e - s - 1) as f32;
                let last_of_group = asp.get(e).is_none_or(|x| x.is_none());
                if last_of_group {
                    assert!(w <= 1000.0 + 0.01, "{w}");
                    assert_eq!(l.tile_h[li], GALLERY_ROW_H.floor());
                } else {
                    assert!(
                        (w - 1000.0).abs() < 0.01,
                        "a full row is exactly as wide: {w}"
                    );
                    let h = l.tile_h[li];
                    assert!(
                        (l.widths[s] - asp[s].unwrap() * h).abs() <= 1.0,
                        "shape kept"
                    );
                }
            }
        }
        assert!(l.lines.contains(&Line::Header(7)));
        assert_eq!(*l.lines.last().unwrap(), Line::Cells(8, 9));
    }

    fn chrono_now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    #[test]
    fn long_names_keep_their_ends() {
        assert_eq!(shorten("notes.txt", 26), "notes.txt");
        let s = shorten("082d8e8b-e01e-42cc-829d-e4cd50644c51.png", 26);
        assert_eq!(s.chars().count(), 26);
        assert!(s.starts_with("082d8e8b") && s.ends_with("c51.png") && s.contains('…'));
        assert_eq!(shorten("ščćž".repeat(20).as_str(), 10).chars().count(), 10);
        // no byte slicing
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    #[test]
    fn lines_between_finds_the_band() {
        let l = Layout {
            heights: vec![46.0, 170.0, 170.0, 46.0, 170.0],
            ..Default::default()
        }
        .with_tops();
        assert_eq!(l.tops, vec![0.0, 46.0, 216.0, 386.0, 432.0, 602.0]);
        assert_eq!(l.lines_between(0.0, 50.0), (0, 2));
        assert_eq!(l.lines_between(216.0, 386.0), (2, 3));
        assert_eq!(l.lines_between(-500.0, 10_000.0), (0, 5));
        assert_eq!(l.lines_between(5000.0, 6000.0), (5, 5));
        assert_eq!(l.top_of(3), 386.0);
    }
}
