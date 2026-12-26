//! Gallery (Windows 11 Explorer's "Gallery"): every picture below the chosen folders, newest
//! first, in month groups.
//!
//! The tab's path is an (empty) folder in the cache, shown as `gallery://`. The loader walks
//! the gallery folders instead and names each entry by its *absolute* path, so
//! `tab.path.join(name)` is the picture itself and every file operation works unchanged.
//! A JPEG's date is the moment it was taken (EXIF), not when it was copied.

use crate::{entry::FileEntry, loader::LoadEvent};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub const URI: &str = "gallery://";
/// a gallery of a whole disk is not what anybody wants to wait for
pub const MAX_ITEMS: usize = 50_000;

fn cache_root() -> PathBuf {
    directories::ProjectDirs::from("", "", "slintcommander")
        .map(|d| d.cache_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("slintcommander"))
}

/// The tab path that stands for the Gallery (created on demand, always empty).
pub fn root() -> PathBuf {
    let r = cache_root().join("gallery");
    let _ = std::fs::create_dir_all(&r);
    r
}

pub fn is_root(p: &Path) -> bool {
    p == cache_root().join("gallery")
}

static SETTING: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The Settings value the next Gallery load uses (the UI sets it at start and on save).
pub fn set_setting(v: &str) {
    *SETTING.lock().unwrap_or_else(|e| e.into_inner()) = v.to_owned();
}

pub fn current_folders() -> Vec<PathBuf> {
    folders(&SETTING.lock().unwrap_or_else(|e| e.into_inner()))
}

/// `gallery_folders` from Settings (`;`-separated); empty = the XDG Pictures folder.
pub fn folders(setting: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = setting
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(expand_home)
        .collect();
    if v.is_empty() {
        if let Some(p) =
            directories::UserDirs::new().and_then(|u| u.picture_dir().map(Path::to_path_buf))
        {
            v.push(p);
        }
    }
    v.dedup();
    v
}

fn expand_home(s: &str) -> PathBuf {
    match (s.strip_prefix('~'), directories::BaseDirs::new()) {
        (Some(rest), Some(b)) if rest.is_empty() || rest.starts_with('/') => {
            b.home_dir().join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(s),
    }
}

/// Walk `folders` on a worker thread, streaming pictures as `LoadEvent`s.
pub fn spawn<F>(
    folders: Vec<PathBuf>,
    show_hidden: bool,
    gen: u64,
    sink: F,
) -> crate::loader::LoadHandle
where
    F: Fn(LoadEvent) + Send + 'static,
{
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    thread::Builder::new()
        .name("fm-gallery".into())
        .spawn(move || {
            let mut batch = Vec::new();
            let mut found = 0usize;
            let mut seen = std::collections::HashSet::new();
            let mut last = Instant::now();
            if folders.is_empty() {
                sink(LoadEvent::Failed {
                    gen,
                    message: crate::i18n::text(
                        "No Gallery folders. Add some in Settings (Ctrl+,).",
                        "Galerija nema foldere. Dodaj ih u podešavanjima (Ctrl+,).",
                    )
                    .into(),
                });
                return;
            }
            'all: for root in &folders {
                let walker = walkdir::WalkDir::new(root)
                    .follow_links(false)
                    .into_iter()
                    .filter_entry(|e| {
                        e.depth() == 0
                            || show_hidden
                            || !e.file_name().to_string_lossy().starts_with('.')
                    });
                for e in walker {
                    if flag.load(Ordering::Relaxed) {
                        return;
                    }
                    let Ok(e) = e else { continue };
                    if !e.file_type().is_file()
                        || !crate::thumbs::is_image_name(&e.file_name().to_string_lossy())
                    {
                        continue;
                    }
                    // overlapping gallery folders: each picture once
                    if !seen.insert(e.path().to_path_buf()) {
                        continue;
                    }
                    let Some(fe) = entry_for(e.path()) else {
                        continue;
                    };
                    batch.push(fe);
                    found += 1;
                    if batch.len() >= 500 || last.elapsed() > Duration::from_millis(200) {
                        sink(LoadEvent::Batch {
                            gen,
                            entries: std::mem::take(&mut batch),
                        });
                        last = Instant::now();
                    }
                    if found >= MAX_ITEMS {
                        break 'all;
                    }
                }
            }
            if !batch.is_empty() {
                sink(LoadEvent::Batch {
                    gen,
                    entries: batch,
                });
            }
            sink(LoadEvent::Done { gen, disk: None });
        })
        .expect("spawn gallery thread");
    crate::loader::LoadHandle::new(cancel)
}

/// A picture as the Gallery lists it: named by its absolute path, dated when it was taken.
pub fn entry_for(path: &Path) -> Option<FileEntry> {
    let mut fe = FileEntry::from_path(path).ok()?;
    let pr = probe(path);
    if let Some(t) = pr.taken {
        fe.modified = Some(t);
    }
    if let Some(d) = pr.dims {
        remember_dims(path, d);
    }
    fe.set_name(path.as_os_str());
    Some(fe)
}

/// Is `dir` one of the Gallery's folders or inside one?
pub fn covers(dir: &Path) -> bool {
    current_folders().iter().any(|f| dir.starts_with(f))
}

// ───────────────────────── EXIF "date taken" ─────────────────────────

/// When a JPEG was taken (EXIF DateTimeOriginal, else DateTime), as local unix seconds.
pub fn taken(path: &Path) -> Option<i64> {
    probe(path).taken
}

/// What the Gallery needs to know about a picture besides its name.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Probe {
    pub taken: Option<i64>,
    /// as shown (EXIF rotation applied)
    pub dims: Option<(u32, u32)>,
}

fn is_jpeg_name(path: &Path) -> bool {
    path.extension().is_some_and(|x| {
        matches!(
            x.to_string_lossy().to_lowercase().as_str(),
            "jpg" | "jpeg" | "jpe"
        )
    })
}

/// Date taken and size, reading only headers: a JPEG's segment markers (a few KB, the
/// pixel data is skipped), other formats through `image`'s header readers.
pub fn probe(path: &Path) -> Probe {
    if is_jpeg_name(path) {
        if let Ok(f) = crate::entry::open_regular(path) {
            let j = jpeg_probe(&mut std::io::BufReader::with_capacity(16 * 1024, f));
            let taken = j.date.as_deref().and_then(|text| {
                let dt = chrono::NaiveDateTime::parse_from_str(text, "%Y:%m:%d %H:%M:%S").ok()?;
                use chrono::TimeZone;
                chrono::Local
                    .from_local_datetime(&dt)
                    .earliest()
                    .map(|t| t.timestamp())
            });
            // orientations 5–8 are turned by 90°: width and height swap on screen
            let dims = j.dims.map(|(w, h)| {
                if (5..=8).contains(&j.orientation) {
                    (h, w)
                } else {
                    (w, h)
                }
            });
            return Probe { taken, dims };
        }
    }
    Probe {
        taken: None,
        dims: crate::thumbs::image_size(path),
    }
}

#[derive(Debug, Default)]
pub(crate) struct JpegInfo {
    pub(crate) date: Option<String>,
    pub(crate) orientation: u16,
    pub(crate) dims: Option<(u32, u32)>,
}

/// Walk a JPEG's segments up to the frame header (SOF): EXIF date / orientation and size.
pub(crate) fn jpeg_probe<R: std::io::Read + std::io::Seek>(r: &mut R) -> JpegInfo {
    use std::io::SeekFrom;
    let mut info = JpegInfo::default();
    let mut b2 = [0u8; 2];
    if r.read_exact(&mut b2).is_err() || b2 != [0xFF, 0xD8] {
        return info;
    }
    for _ in 0..256 {
        // a marker: 0xFF (maybe repeated as fill) and its code
        let mut m = [0u8; 1];
        if r.read_exact(&mut m).is_err() || m[0] != 0xFF {
            return info;
        }
        let mut code = 0xFF;
        for _ in 0..16 {
            if r.read_exact(&mut m).is_err() {
                return info;
            }
            code = m[0];
            if code != 0xFF {
                break;
            }
        }
        if code == 0xD8 || (0xD0..=0xD7).contains(&code) || code == 0x01 {
            continue; // no length
        }
        if code == 0xDA || code == 0xD9 || code == 0xFF {
            return info; // pixel data / end: no headers after this
        }
        if r.read_exact(&mut b2).is_err() {
            return info;
        }
        let len = u16::from_be_bytes(b2) as usize;
        if len < 2 {
            return info;
        }
        let body = len - 2;
        let is_sof = (0xC0..=0xCF).contains(&code) && !matches!(code, 0xC4 | 0xC8 | 0xCC);
        if is_sof {
            let mut f = [0u8; 5];
            if body >= 5 && r.read_exact(&mut f).is_ok() {
                let h = u16::from_be_bytes([f[1], f[2]]) as u32;
                let w = u16::from_be_bytes([f[3], f[4]]) as u32;
                if w > 0 && h > 0 {
                    info.dims = Some((w, h));
                }
            }
            return info; // EXIF always comes before the frame
        }
        if code == 0xE1 && info.date.is_none() && info.orientation == 0 {
            let mut seg = vec![0u8; body];
            if r.read_exact(&mut seg).is_err() {
                return info;
            }
            if let Some(tiff) = seg.strip_prefix(b"Exif\0\0") {
                info.date = exif_datetime(tiff);
                info.orientation = exif_orientation(tiff).unwrap_or(0);
            }
            continue;
        }
        if r.seek(SeekFrom::Current(body as i64)).is_err() {
            return info;
        }
    }
    info
}

/// "2019:07:14 18:30:05" from the first bytes of a JPEG (used by the fuzz tests).
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn exif_date_text(head: &[u8]) -> Option<String> {
    let j = jpeg_probe(&mut std::io::Cursor::new(head));
    let _ = (j.orientation, j.dims);
    j.date
}

fn tiff_reader(t: &[u8]) -> Option<(bool, u32)> {
    let le = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let s: [u8; 4] = t.get(4..8)?.try_into().ok()?;
    Some((
        le,
        if le {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        },
    ))
}

/// EXIF orientation (1–8) from IFD0.
fn exif_orientation(t: &[u8]) -> Option<u16> {
    let (le, ifd0) = tiff_reader(t)?;
    let u16_at = |o: usize| -> Option<u16> {
        let s: [u8; 2] = t.get(o..o + 2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    };
    let ifd0 = ifd0 as usize;
    let n = u16_at(ifd0)? as usize;
    for k in 0..n.min(512) {
        let e = ifd0 + 2 + k * 12;
        if u16_at(e)? == 0x0112 {
            return u16_at(e + 8).filter(|o| (1..=8).contains(o));
        }
    }
    None
}

// ───────────────────────── picture sizes for the justified layout ─────────────────────────

static DIMS: std::sync::Mutex<Option<std::collections::HashMap<PathBuf, (u32, u32)>>> =
    std::sync::Mutex::new(None);

fn remember_dims(p: &Path, d: (u32, u32)) {
    let mut g = DIMS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(Default::default)
        .insert(p.to_path_buf(), d);
}

/// Width / height of a Gallery picture as shown (1.5 when unknown), kept between 0.4 and 4
/// so a panorama or a sliver does not take a row of its own.
pub fn aspect(p: &Path) -> f32 {
    let g = DIMS.lock().unwrap_or_else(|e| e.into_inner());
    g.as_ref()
        .and_then(|m| m.get(p))
        .map_or(1.5, |&(w, h)| (w as f32 / h.max(1) as f32).clamp(0.4, 4.0))
}

fn exif_datetime(t: &[u8]) -> Option<String> {
    let le = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let s: [u8; 2] = t.get(o..o + 2)?.try_into().ok()?;
        Some(if le {
            u16::from_le_bytes(s)
        } else {
            u16::from_be_bytes(s)
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let s: [u8; 4] = t.get(o..o + 4)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(s)
        } else {
            u32::from_be_bytes(s)
        })
    };
    // tag → value offset of an ASCII entry, or the value of a LONG entry
    let find = |ifd: usize, want: u16| -> Option<(u16, u32, u32)> {
        let n = u16_at(ifd)? as usize;
        for k in 0..n.min(512) {
            let e = ifd + 2 + k * 12;
            if u16_at(e)? == want {
                return Some((u16_at(e + 2)?, u32_at(e + 4)?, u32_at(e + 8)?));
            }
        }
        None
    };
    let ascii = |(typ, count, off): (u16, u32, u32)| -> Option<String> {
        if typ != 2 || count < 19 {
            return None;
        }
        let s = t.get(off as usize..off as usize + 19)?;
        let s = std::str::from_utf8(s).ok()?;
        (!s.starts_with("0000")).then(|| s.to_owned())
    };
    let ifd0 = u32_at(4)? as usize;
    if let Some((_, _, exif_ifd)) = find(ifd0, 0x8769) {
        if let Some(s) = find(exif_ifd as usize, 0x9003).and_then(ascii) {
            return Some(s);
        }
    }
    find(ifd0, 0x0132).and_then(ascii)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a little-endian TIFF with IFD0 → ExifIFD → DateTimeOriginal
    fn tiff(date: &str) -> Vec<u8> {
        let mut t = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes()); // IFD0 at 8
                                      // IFD0: 1 entry, ExifIFD pointer → 26
        t.extend(1u16.to_le_bytes());
        t.extend(0x8769u16.to_le_bytes());
        t.extend(4u16.to_le_bytes());
        t.extend(1u32.to_le_bytes());
        t.extend(26u32.to_le_bytes());
        t.extend(0u32.to_le_bytes()); // next IFD
        assert_eq!(t.len(), 26);
        // ExifIFD: 1 entry, DateTimeOriginal ASCII[20] at 44
        t.extend(1u16.to_le_bytes());
        t.extend(0x9003u16.to_le_bytes());
        t.extend(2u16.to_le_bytes());
        t.extend(20u32.to_le_bytes());
        t.extend(44u32.to_le_bytes());
        t.extend(0u32.to_le_bytes());
        assert_eq!(t.len(), 44);
        t.extend(date.as_bytes());
        t.push(0);
        t
    }

    fn jpeg(tiff: &[u8]) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0]; // a tiny APP0 first
        let len = (tiff.len() + 8) as u16;
        j.extend([0xFF, 0xE1]);
        j.extend(len.to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(tiff);
        j.extend([0xFF, 0xDA, 0, 2, 0xFF, 0xD9]);
        j
    }

    #[test]
    fn exif_date_taken() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("IMG_1.JPG");
        std::fs::write(&p, jpeg(&tiff("2019:07:14 18:30:05"))).unwrap();
        let t = taken(&p).unwrap();
        use chrono::TimeZone;
        let want = chrono::Local
            .with_ymd_and_hms(2019, 7, 14, 18, 30, 5)
            .earliest()
            .unwrap();
        assert_eq!(t, want.timestamp());
        // garbage and non-JPEGs: no date, no panic
        std::fs::write(&p, b"\xFF\xD8\xFF\xE1\xFF\xFFExif\0\0II*\0\xFF\xFF\xFF\xFF").unwrap();
        assert_eq!(taken(&p), None);
        assert_eq!(exif_datetime(&tiff("0000:00:00 00:00:00")), None);
        // the garbage file still has no size; a real PNG does
        assert_eq!(probe(&p).dims, None);
        let png = d.path().join("a.png");
        std::fs::write(&png, b"x").unwrap();
        assert_eq!(taken(&png), None);
    }

    #[test]
    fn scans_pictures_with_absolute_names() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("trip/.thumbs")).unwrap();
        std::fs::write(
            d.path().join("trip/a.jpg"),
            jpeg(&tiff("2020:01:02 03:04:05")),
        )
        .unwrap();
        std::fs::write(d.path().join("trip/b.png"), b"png").unwrap();
        std::fs::write(d.path().join("trip/notes.txt"), b"t").unwrap();
        std::fs::write(d.path().join("trip/.thumbs/c.png"), b"png").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        // the same folder twice: each picture once
        let _h = spawn(
            vec![d.path().into(), d.path().join("trip")],
            false,
            1,
            move |ev| {
                let _ = tx.send(ev);
            },
        );
        let mut names = vec![];
        for ev in rx {
            match ev {
                LoadEvent::Batch { entries, .. } => names.extend(entries),
                LoadEvent::Done { .. } => break,
                LoadEvent::Failed { message, .. } => panic!("{message}"),
            }
        }
        names.sort_by(|a, b| a.name.cmp(&b.name));
        let got: Vec<&str> = names.iter().map(|e| e.name.as_str()).collect();
        let a = d.path().join("trip/a.jpg");
        let b = d.path().join("trip/b.png");
        assert_eq!(got, [a.to_str().unwrap(), b.to_str().unwrap()]);
        assert!(Path::new("/x").join(&names[0].name) == a);
        use chrono::TimeZone;
        let want = chrono::Local
            .with_ymd_and_hms(2020, 1, 2, 3, 4, 5)
            .earliest()
            .unwrap();
        assert_eq!(names[0].modified, Some(want.timestamp()));
    }

    #[test]
    fn sizes_and_rotation_from_headers() {
        let d = tempfile::tempdir().unwrap();
        // a real JPEG 40×10, and the same with EXIF "rotate 90°" (orientation 6)
        let img = image::RgbImage::new(40, 10);
        let plain = d.path().join("p.jpg");
        img.save(&plain).unwrap();
        assert_eq!(probe(&plain).dims, Some((40, 10)));
        let bytes = std::fs::read(&plain).unwrap();
        // IFD0 with one entry: Orientation (SHORT) = 6
        let mut t = b"II*\0".to_vec();
        t.extend(8u32.to_le_bytes());
        t.extend(1u16.to_le_bytes());
        t.extend(0x0112u16.to_le_bytes());
        t.extend(3u16.to_le_bytes());
        t.extend(1u32.to_le_bytes());
        t.extend(6u16.to_le_bytes());
        t.extend([0, 0]);
        t.extend(0u32.to_le_bytes());
        let mut rotated = bytes[..2].to_vec();
        rotated.extend([0xFF, 0xE1]);
        rotated.extend(((t.len() + 8) as u16).to_be_bytes());
        rotated.extend(b"Exif\0\0");
        rotated.extend(&t);
        rotated.extend(&bytes[2..]);
        let rp = d.path().join("r.jpg");
        std::fs::write(&rp, rotated).unwrap();
        assert_eq!(probe(&rp).dims, Some((10, 40)));
        let png = d.path().join("w.png");
        image::RgbImage::new(30, 20).save(&png).unwrap();
        assert_eq!(probe(&png).dims, Some((30, 20)));
        remember_dims(&png, (30, 20));
        assert!((aspect(&png) - 1.5).abs() < 1e-6);
        remember_dims(&rp, (1, 100));
        assert!((aspect(&rp) - 0.4).abs() < 1e-6); // clamped
    }

    #[test]
    fn folder_setting() {
        assert_eq!(
            folders(" /a ; ;/b"),
            vec![PathBuf::from("/a"), PathBuf::from("/b")]
        );
    }
}
