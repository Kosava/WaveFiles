//! Thumbnails for the grid view.
//!
//! * A worker pool decodes images or launches video and PDF renderers and scales results to
//!   [`THUMB_PX`].
//! * Results are cached on disk (`~/.cache/slintcommander/thumbs/<hash>.png or .video`) keyed by
//!   path + mtime + size, so the second visit to a folder is a PNG read, not a JPEG decode.
//! * The queue is LIFO: when you scroll fast, the cells that are on screen *now* are
//!   served first; requests that fell out of the (bounded) queue are simply dropped and
//!   asked again if the cell becomes visible again.
//!
//! The crate stays UI-agnostic: finished thumbnails go to a `Send + Sync` sink closure.

mod disk;
pub(crate) mod media;
use image::{imageops::FilterType, DynamicImage, ImageDecoder, ImageReader};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
};

/// Longest side of a stored thumbnail (icon / thumbnail view).
pub const THUMB_PX: u32 = 128;
/// Longest side of a Gallery thumbnail: sharp at row heights up to ~200 px.
pub const LARGE_PX: u32 = 400;
/// Do not even try to decode bigger files (a 200 MB TIFF would stall a worker).
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static MAX_SOURCE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(MAX_SOURCE_BYTES);

/// Thumbnails in the Icons / Thumbnails views (Settings); the Gallery always shows pictures.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}
pub fn enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}
/// Pictures bigger than this get no thumbnail (they would take long to decode).
pub fn set_max_source_bytes(n: u64) {
    MAX_SOURCE.store(n.max(1024 * 1024), std::sync::atomic::Ordering::Relaxed);
}
pub fn max_source_bytes() -> u64 {
    MAX_SOURCE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Bytes and files in the thumbnail cache on disk (walks it: call from a worker).
pub fn cache_usage() -> (u64, usize) {
    fn walk(d: &Path, acc: &mut (u64, usize)) {
        let Ok(rd) = fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                walk(&e.path(), acc);
            } else {
                acc.0 += m.len();
                acc.1 += 1;
            }
        }
    }
    let mut acc = (0, 0);
    if let Some(d) = default_cache_dir() {
        walk(&d, &mut acc);
    }
    acc
}

/// Delete every cached thumbnail (they are made again when needed).
pub fn clear_cache() -> std::io::Result<()> {
    match default_cache_dir() {
        Some(d) if d.exists() => fs::remove_dir_all(&d),
        _ => Ok(()),
    }
}
const MAX_QUEUE: usize = 512;
/// Longest side and decode memory a source image may need.
pub const MAX_SIDE: u32 = 16_384;
pub const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;
const WORKERS: usize = 3;

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "jpe", "gif", "webp", "bmp"];

pub fn is_image_name(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, e)| IMAGE_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
        .unwrap_or(false)
}

pub fn supported(name: &str) -> bool {
    is_image_name(name) || media::video(name) || media::pdf(name)
}

/// Identifies one file *version*: a changed file gets a new thumbnail.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    pub path: PathBuf,
    pub mtime: i64,
    pub size: u64,
    /// longest side wanted ([`THUMB_PX`] or [`LARGE_PX`])
    pub px: u32,
}

pub struct Thumb {
    pub duration: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub type Sink = Arc<dyn Fn(ThumbKey, Option<Thumb>) + Send + Sync>;

struct Queue {
    items: Mutex<VecDeque<ThumbKey>>,
    wake: Condvar,
}

pub struct Service {
    q: Arc<Queue>,
}

impl Service {
    pub fn start(sink: Sink) -> Self {
        Self::start_with(sink, default_cache_dir())
    }

    pub fn start_with(sink: Sink, cache: Option<PathBuf>) -> Self {
        let q = Arc::new(Queue {
            items: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
        });
        if let Some(dir) = cache.clone() {
            thread::spawn(move || disk::maintain(&dir));
        }
        for i in 0..WORKERS {
            let q = q.clone();
            let sink = sink.clone();
            let cache = cache.clone();
            let _ = thread::Builder::new()
                .name(format!("thumb-{i}"))
                .spawn(move || loop {
                    let key = {
                        let mut items = q.items.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(k) = items.pop_back() {
                                break k; // newest first
                            }
                            items = q.wake.wait(items).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let result = make_thumb(&key, cache.as_deref());
                    sink(key, result);
                });
        }
        Service { q }
    }

    /// Cheap and non-blocking. Dropping the oldest request when the queue is full keeps
    /// memory bounded no matter how fast the user scrolls a 100k-image folder.
    pub fn request(&self, key: ThumbKey) -> Option<ThumbKey> {
        let mut items = self.q.items.lock().unwrap_or_else(|e| e.into_inner());
        let evicted = if items.len() >= MAX_QUEUE {
            items.pop_front()
        } else {
            None
        };
        items.push_back(key);
        drop(items);
        self.q.wake.notify_one();
        evicted
    }
}

/// Width × height from the image's header (no decoding), for the Properties window.
pub fn image_size(path: &Path) -> Option<(u32, u32)> {
    reader_of(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

pub fn default_cache_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "slintcommander").map(|d| d.cache_dir().join("thumbs"))
}

/// FNV-1a: stable across Rust versions (std's hasher is not guaranteed to be).
fn cache_file(dir: &Path, key: &ThumbKey) -> PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
    };
    use std::os::unix::ffi::OsStrExt;
    feed(key.path.as_os_str().as_bytes());
    feed(&key.mtime.to_le_bytes());
    feed(&key.size.to_le_bytes());
    if key.px != THUMB_PX {
        feed(&key.px.to_le_bytes()); // (128 px names stay as they were: no cache rebuild)
    }
    let ext = if media::video(&key.path.to_string_lossy()) {
        "video"
    } else {
        "png"
    };
    dir.join(format!("{h:016x}.{ext}"))
}

fn to_thumb(img: DynamicImage, duration: Option<u32>) -> Thumb {
    let rgba = img.to_rgba8();
    Thumb {
        duration,
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    }
}

/// A reader for `path` (format from the extension, content sniffing on top), opened with
/// [`crate::entry::open_regular`] so a FIFO named `x.png` can't hang a worker.
fn reader_of(path: &Path) -> std::io::Result<ImageReader<std::io::BufReader<fs::File>>> {
    let mut r = ImageReader::new(std::io::BufReader::new(crate::entry::open_regular(path)?));
    if let Ok(f) = image::ImageFormat::from_path(path) {
        r.set_format(f);
    }
    Ok(r)
}

/// Decode an image with size limits (a few KB of PNG can claim 100 000 × 100 000 pixels:
/// such "decompression bombs" are refused before anything is allocated) and EXIF rotation.
pub fn decode_limited(path: &Path) -> Result<DynamicImage, String> {
    let mut decoder = reader_of(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_decoder()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    decoder.set_limits(limits).map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().ok();
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(img)
}

/// Blocking. Public so tests (and a future CLI) can call it directly.
pub fn make_thumb(key: &ThumbKey, cache: Option<&Path>) -> Option<Thumb> {
    let cached = cache.map(|d| cache_file(d, key));
    let px = key.px.clamp(16, 1024);
    if let Some(hit) = cached.as_deref().and_then(|p| disk::load(p, px)) {
        return Some(hit);
    }
    let meta = fs::metadata(&key.path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = key.path.file_name()?.to_string_lossy();
    let video = media::video(&name);
    let (img, duration) = if video || media::pdf(&name) {
        media::render(&key.path, px, video)?
    } else {
        if meta.len() > max_source_bytes() {
            return None;
        }
        (decode_limited(&key.path).ok()?, None)
    };
    let img = if img.width() > px || img.height() > px {
        // Triangle is plenty for 128 px; the Gallery's big tiles get the sharper CatmullRom
        let filter = if px > THUMB_PX {
            FilterType::CatmullRom
        } else {
            FilterType::Triangle
        };
        img.resize(px, px, filter)
    } else {
        img
    };
    if let Some(c) = &cached {
        disk::save(c, &img, duration);
    }
    Some(to_thumb(img, duration))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn key(p: &Path) -> ThumbKey {
        let m = fs::metadata(p).unwrap();
        ThumbKey {
            path: p.to_path_buf(),
            mtime: 1,
            size: m.len(),
            px: THUMB_PX,
        }
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn names() {
        assert!(is_image_name("a.PNG") && is_image_name("x.y.jpeg"));
        assert!(!is_image_name("a.txt") && !is_image_name("png"));
    }

    #[test]
    fn scales_down_keeps_aspect_and_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("wide.png");
        write_png(&src, 800, 400);
        let cache = tmp.path().join("cache");
        fs::create_dir_all(&cache).unwrap();
        let t = make_thumb(&key(&src), Some(&cache)).unwrap();
        assert_eq!((t.width, t.height), (128, 64));
        assert_eq!(t.rgba.len(), 128 * 64 * 4);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 1);
        // a different version of the file (other size) must not hit that cache entry
        fs::remove_file(&src).unwrap();
        assert!(make_thumb(&key_with(&src, 1, 1), Some(&cache)).is_none());
    }

    #[test]
    fn decompression_bombs_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("wide.png");
        // tiny file, absurd width
        image::GrayImage::new(MAX_SIDE + 1, 1).save(&p).unwrap();
        assert!(std::fs::metadata(&p).unwrap().len() < 64 * 1024);
        assert!(make_thumb(&key_with(&p, 1, 1), None).is_none());
        let ok = d.path().join("ok.png");
        image::GrayImage::new(300, 200).save(&ok).unwrap();
        let t = make_thumb(&key_with(&ok, 1, 1), None).unwrap();
        assert_eq!((t.width, t.height), (THUMB_PX, 85));
    }

    fn key_with(p: &Path, size: u64, mtime: i64) -> ThumbKey {
        ThumbKey {
            path: p.to_path_buf(),
            mtime,
            size,
            px: THUMB_PX,
        }
    }

    #[test]
    fn large_tier_is_separate_and_sharper() {
        let d = tempfile::tempdir().unwrap();
        let cache = d.path().join("c");
        fs::create_dir_all(&cache).unwrap();
        let src = d.path().join("big.png");
        image::RgbImage::new(1600, 900).save(&src).unwrap();
        let small = key_with(&src, 1, 1);
        let large = ThumbKey {
            px: LARGE_PX,
            ..small.clone()
        };
        assert_ne!(cache_file(&cache, &small), cache_file(&cache, &large));
        let t = make_thumb(&large, Some(&cache)).unwrap();
        assert_eq!((t.width, t.height), (400, 225));
        let t = make_thumb(&small, Some(&cache)).unwrap();
        assert_eq!((t.width, t.height), (128, 72));
    }

    #[test]
    fn cache_hit_survives_source_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.png");
        write_png(&src, 300, 300);
        let cache = tmp.path().join("c");
        fs::create_dir_all(&cache).unwrap();
        let k = key(&src);
        assert!(make_thumb(&k, Some(&cache)).is_some());
        fs::remove_file(&src).unwrap();
        assert!(make_thumb(&k, Some(&cache)).is_some());
    }

    #[test]
    fn small_images_are_not_upscaled() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("s.png");
        write_png(&src, 20, 10);
        let t = make_thumb(&key(&src), None).unwrap();
        assert_eq!((t.width, t.height), (20, 10));
    }

    #[test]
    fn garbage_and_missing_files_give_none() {
        let tmp = tempfile::tempdir().unwrap();
        let bad = tmp.path().join("bad.png");
        fs::write(&bad, b"definitely not a png").unwrap();
        assert!(make_thumb(&key(&bad), None).is_none());
        assert!(make_thumb(&key_with(&tmp.path().join("nope.png"), 1, 1), None).is_none());
    }

    #[test]
    fn service_delivers_through_the_sink() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.png");
        write_png(&src, 64, 64);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let svc = Service::start_with(
            Arc::new(move |k, t| {
                let _ = tx.lock().unwrap().send((k, t.is_some()));
            }),
            None,
        );
        let k = key(&src);
        svc.request(k.clone());
        let (got, ok) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, k);
        assert!(ok);
    }
}
