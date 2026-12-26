//! UI-side thumbnail cache: decoded `slint::Image`s keyed by file version.
//!
//! `lookup` is called while the grid asks for a visible cell. It never blocks: a miss queues
//! a request on the core worker pool and the cell shows its icon until the result arrives
//! (`insert`, back on the UI thread, then a coalesced refresh of the grid).

use fm_core::thumbs::{Service, Thumb, ThumbKey};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

/// Soft cap on decoded pixels.
const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone)]
pub struct Tile {
    pub image: Image,
    pub duration: slint::SharedString,
    pub aspect: f32,
}
fn duration_label(seconds: u32) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}
pub struct ThumbCache {
    /// `None` = decoding failed, remembered so a broken file is not retried every redraw
    map: RefCell<HashMap<ThumbKey, Option<Tile>>>,
    bytes: std::cell::Cell<usize>,
    pending: RefCell<HashSet<ThumbKey>>,
    svc: Service,
}

impl ThumbCache {
    pub fn new() -> Self {
        let sink = Arc::new(|key: ThumbKey, thumb: Option<Thumb>| {
            let _ = slint::invoke_from_event_loop(move || {
                crate::ui::with_ui(|ui| ui.thumb_arrived(key, thumb));
            });
        });
        ThumbCache {
            map: RefCell::default(),
            bytes: Default::default(),
            pending: RefCell::default(),
            svc: Service::start(sink),
        }
    }

    /// `px`: [`fm_core::thumbs::THUMB_PX`] or the Gallery's [`fm_core::thumbs::LARGE_PX`].
    pub fn lookup(&self, path: &Path, mtime: i64, size: u64, px: u32) -> Option<Tile> {
        let key = ThumbKey {
            path: path.to_path_buf(),
            mtime,
            size,
            px,
        };
        if let Some(hit) = self.map.borrow().get(&key) {
            return hit.clone();
        }
        let added = self.pending.borrow_mut().insert(key.clone());
        if added {
            if let Some(old) = self.svc.request(key) {
                self.pending.borrow_mut().remove(&old);
            }
        }
        None
    }

    pub fn insert(&self, key: ThumbKey, thumb: Option<Thumb>) {
        self.pending.borrow_mut().remove(&key);
        let n = thumb.as_ref().map_or(0, |t| t.rgba.len());
        let image = thumb.map(|t| {
            let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&t.rgba, t.width, t.height);
            Tile {
                image: Image::from_rgba8(buf),
                duration: t.duration.map(duration_label).unwrap_or_default().into(),
                aspect: t.width as f32 / t.height.max(1) as f32,
            }
        });
        let mut map = self.map.borrow_mut();
        if self.bytes.get() + n > MAX_BYTES {
            map.clear();
            self.bytes.set(0);
        }
        self.bytes.set(self.bytes.get() + n);
        map.insert(key, image);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn video_clock() {
        assert_eq!(duration_label(9), "0:09");
        assert_eq!(duration_label(60), "1:00");
        assert_eq!(duration_label(3661), "1:01:01");
    }
}
