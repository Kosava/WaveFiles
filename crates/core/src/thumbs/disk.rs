use super::*;
use std::{
    io::{self, Cursor, Read, Write},
    time::{Duration, SystemTime},
};
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
const AGE: Duration = Duration::from_secs(30 * 86400);
const DAY: Duration = Duration::from_secs(86400);

fn ours(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|s| s.to_str()),
        Some("png" | "video")
    ) && path
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn prune(dir: &Path, now: SystemTime, limit: u64) -> io::Result<u64> {
    let mut entries = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(dir)?.flatten() {
        let p = entry.path();
        if !ours(&p) {
            continue;
        }
        let Ok(m) = entry.metadata() else { continue };
        if !m.is_file() {
            continue;
        }
        let Ok(t) = m.modified() else { continue };
        if now.duration_since(t).unwrap_or_default() >= AGE && fs::remove_file(&p).is_ok() {
            continue;
        }
        total += m.len();
        entries.push((t, p, m.len()));
    }
    if total > limit {
        entries.sort_unstable();
        for (_, p, len) in entries {
            if total <= limit * 9 / 10 {
                break;
            }
            if fs::remove_file(p).is_ok() {
                total -= len;
            }
        }
    }
    Ok(total)
}
struct Budget {
    dir: PathBuf,
    stamp: SystemTime,
    scanned: SystemTime,
    bytes: u64,
}
static BUDGET: Mutex<Option<Budget>> = Mutex::new(None);

// Serialize updates across workers and processes. Rescan if another instance
// changed the directory, once per day, or before crossing the cap.
fn update(dir: &Path, write: Option<(&Path, &[u8])>) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let mut budget = BUDGET.lock().unwrap_or_else(|e| e.into_inner());
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let flags = rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::NOFOLLOW;
    let handle = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(dir)?;
    handle.lock()?;
    if handle.metadata()?.permissions().mode() & 0o077 != 0 {
        handle.set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    let stamp = handle.metadata()?.modified()?;
    let now = SystemTime::now();
    let incoming = write.map_or(0, |(_, data)| data.len() as u64);
    let (mut bytes, scanned) = match budget.as_ref() {
        Some(b)
            if b.dir == dir
                && b.stamp == stamp
                && b.bytes + incoming <= MAX_BYTES
                && now.duration_since(b.scanned).unwrap_or_default() < DAY =>
        {
            (b.bytes, b.scanned)
        }
        _ => (prune(dir, now, MAX_BYTES.saturating_sub(incoming))?, now),
    };
    if let Some((path, data)) = write.filter(|_| bytes + incoming <= MAX_BYTES) {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(data)?;
        tmp.persist(path).map_err(|e| e.error)?;
        bytes += incoming;
    }
    *budget = Some(Budget {
        dir: dir.into(),
        stamp: handle.metadata()?.modified()?,
        scanned,
        bytes,
    });
    Ok(())
}
pub(super) fn maintain(dir: &Path) {
    let _ = update(dir, None);
}
pub(super) fn save(path: &Path, img: &DynamicImage, duration: Option<u32>) {
    let Some(dir) = path.parent() else { return };
    let mut png = Cursor::new(Vec::new());
    if img.write_to(&mut png, image::ImageFormat::Png).is_err() {
        return;
    }
    // One atomic record for the PNG and duration. Preserve old picture PNGs.
    let mut data = png.into_inner();
    if path.extension().is_some_and(|s| s == "video") {
        data.extend_from_slice(&duration.unwrap_or_default().to_le_bytes());
    }
    let _ = update(dir, Some((path, &data)));
}
pub(super) fn decode_png(bytes: &[u8], px: u32) -> Option<DynamicImage> {
    let mut r = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(px);
    limits.max_image_height = Some(px);
    limits.max_alloc = Some(32 * 1024 * 1024);
    r.limits(limits);
    r.decode().ok()
}
pub(super) fn load(path: &Path, px: u32) -> Option<Thumb> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits() as i32)
        .open(path)
        .ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file() || m.len() > 8 * 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    (&file).take(8 * 1024 * 1024).read_to_end(&mut bytes).ok()?;
    let mut duration = None;
    if path.extension().is_some_and(|s| s == "video") {
        let n = bytes.len().checked_sub(4)?;
        let secs = u32::from_le_bytes(bytes[n..].try_into().ok()?);
        duration = (secs > 0).then_some(secs);
        bytes.truncate(n);
    }
    let img = decode_png(&bytes, px)?;
    if m.modified().ok()?.elapsed().unwrap_or_default() >= DAY {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(to_thumb(img, duration))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prune_expired_then_oldest_preserving_unrelated_files() {
        let d = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let write = |name: &str, days: u32| {
            let p = d.path().join(name);
            fs::write(&p, [0; 50]).unwrap();
            fs::File::open(&p)
                .unwrap()
                .set_modified(now - DAY * days)
                .unwrap();
            p
        };
        let expired = write("0000000000000001.png", 31);
        let old = write("0000000000000002.video", 12);
        let new = write("0000000000000003.png", 1);
        let other = write("family.png", 90);
        let link = d.path().join("0000000000000004.png");
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert_eq!(prune(d.path(), now, 80).unwrap(), 50);
        assert!(!expired.exists() && !old.exists() && new.exists());
        assert!(other.exists() && link.is_symlink());
    }
    #[test]
    fn concurrent_cache_writes_stay_readable() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("0123456789abcdef.video");
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| save(&path, &DynamicImage::new_rgb8(16, 16), Some(63)));
            }
        });
        assert_eq!(load(&path, 16).unwrap().duration, Some(63));
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
