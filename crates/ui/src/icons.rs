//! Icon-theme images for the file list.
//!
//! `fm_core::icons` finds the file; this module loads it as a `slint::Image` once and keeps
//! it (rows are rebuilt all the time while scrolling). Everything runs on the UI thread, so
//! thread-locals are enough. With no theme selected every lookup returns `None` at once and
//! the built-in line icons are drawn.

use fm_core::icons::{icon_base_dirs, IconSet, IconTheme};
use slint::Image;
use std::{cell::RefCell, collections::HashMap, path::PathBuf};

#[derive(Default)]
struct State {
    set: Option<IconSet>,
    images: HashMap<PathBuf, Option<Image>>,
    /// application icons are shown even with the built-in file icons: their own theme lookup
    app_theme: Option<Option<IconTheme>>,
    apps: HashMap<(PathBuf, u32), Option<Image>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// Select the theme (`""` = built-in icons). Returns `false` when a named theme cannot be
/// opened (not installed any more); the built-in icons are used then.
pub fn set_theme(id: &str) -> bool {
    let set = if id.is_empty() {
        None
    } else {
        IconSet::open(id)
    };
    let ok = id.is_empty() || set.is_some();
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.set = set;
        s.images.clear();
        s.apps.clear();
    });
    ok
}

/// Image for a directory entry at about `px` pixels.
pub fn image_for(name: &str, is_dir: bool, is_exec: bool, px: u32) -> Option<Image> {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let path = s.set.as_ref()?.icon_for(name, is_dir, is_exec, px)?;
        s.images
            .entry(path)
            .or_insert_with_key(|p| Image::load_from_path(p).ok())
            .clone()
    })
}

fn lookup_any(s: &mut State, names: &[&str], px: u32) -> Option<PathBuf> {
    if let Some(set) = &s.set {
        return names.iter().find_map(|n| set.theme().lookup(n, px));
    }
    // built-in file icons chosen: apps and menu folders still use the desktop's icon theme
    let theme = s.app_theme.get_or_insert_with(|| {
        let bases = icon_base_dirs();
        fm_core::icons::system_theme_name()
            .and_then(|t| IconTheme::open(&t, &bases))
            .or_else(|| IconTheme::open("Adwaita", &bases))
            .or_else(|| IconTheme::open("hicolor", &bases))
    });
    theme
        .as_ref()
        .and_then(|t| names.iter().find_map(|n| t.lookup(n, px)))
}

/// Icon of an entry of the Applications tree: a launcher's `Icon=`, or a category folder's
/// usual icon (applications-internet, …).
pub fn app_icon(link: &std::path::Path, is_dir: bool, px: u32) -> Option<Image> {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let key = (link.to_path_buf(), px);
        if let Some(hit) = s.apps.get(&key) {
            return hit.clone();
        }
        let file = if is_dir {
            let cat = link
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            lookup_any(&mut s, fm_core::appmenu::category_icons(&cat), px)
        } else {
            let name = fm_core::appmenu::launcher_at(link)
                .map(|l| l.icon)
                .unwrap_or_default();
            if name.is_empty() {
                None
            } else if name.starts_with('/') {
                Some(PathBuf::from(&name))
            } else {
                lookup_any(&mut s, &[name.as_str()], px)
            }
        };
        let img = file.and_then(|f| Image::load_from_path(&f).ok());
        s.apps.insert(key, img.clone());
        img
    })
}
