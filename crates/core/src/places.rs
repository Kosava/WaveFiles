//! Sidebar content: pinned folders + mounted drives (Linux: /proc/self/mounts).

use crate::{loader::disk_space, volumes};
use directories::UserDirs;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Home,
    Folder,
    Root,
    Drive,
    /// a block device with a filesystem that is not mounted yet (click → mount)
    Unmounted,
    /// phone / camera over MTP, gphoto2 or AFC (mounted or not)
    Device,
    /// gvfs network shares (smb://, sftp://, …)
    Network,
    /// the system's .desktop launchers
    Apps,
    /// a bookmarked file (opens with its default application)
    File,
    /// the home trash
    Trash,
    /// every picture of the Gallery folders
    Gallery,
    /// files used lately
    Recent,
}

#[derive(Debug, Clone)]
pub struct Place {
    pub label: String,
    pub path: PathBuf,
    pub kind: PlaceKind,
    pub free: Option<u64>,
    pub total: Option<u64>,
    /// `/dev/…` node or `mtp://…` URI — what mount/unmount act on
    pub device: Option<String>,
    /// show an eject button (user-mounted drives and mounted MTP devices)
    pub ejectable: bool,
    /// second line when there are no free/total numbers (e.g. "14.9G · vfat · not mounted")
    pub note: Option<String>,
}

/// What the user did to the sidebar: default entries they removed and folders they added.
/// File format: one `+/path` (added) or `-/path` (removed default) per line.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PlaceConfig {
    pub hidden: Vec<PathBuf>,
    pub user: Vec<PathBuf>,
}

impl PlaceConfig {
    pub fn parse(text: &str) -> Self {
        let mut c = PlaceConfig::default();
        for l in text.lines() {
            let l = l.trim_end();
            match (l.chars().next(), l.get(1..)) {
                (Some('+'), Some(p)) if !p.is_empty() => c.user.push(PathBuf::from(p)),
                (Some('-'), Some(p)) if !p.is_empty() => c.hidden.push(PathBuf::from(p)),
                _ => {}
            }
        }
        c
    }

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for p in &self.hidden {
            s.push_str(&format!("-{}\n", p.display()));
        }
        for p in &self.user {
            s.push_str(&format!("+{}\n", p.display()));
        }
        s
    }

    fn file() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "slintcommander")
            .map(|d| d.config_dir().join("places.conf"))
    }

    pub fn load() -> Self {
        Self::file()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|t| Self::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::file().ok_or(crate::i18n::text(
            "no config directory",
            "Nema foldera za podešavanja",
        ))?;
        if let Some(d) = path.parent() {
            fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, self.to_text()).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn is_user(&self, p: &Path) -> bool {
        self.user.iter().any(|u| u == p)
    }

    /// Put a folder in the sidebar: un-hides a removed default, else adds a bookmark.
    /// Returns false when it is already there.
    pub fn add(&mut self, p: &Path, defaults: &[PathBuf]) -> bool {
        if let Some(i) = self.hidden.iter().position(|h| h == p) {
            self.hidden.remove(i);
            return true;
        }
        if self.is_user(p) || defaults.iter().any(|d| d == p) {
            return false;
        }
        self.user.push(p.to_path_buf());
        true
    }

    /// Take an entry out of the sidebar (the folder itself is never touched).
    pub fn remove(&mut self, p: &Path) {
        if let Some(i) = self.user.iter().position(|u| u == p) {
            self.user.remove(i);
        } else if !self.hidden.iter().any(|h| h == p) {
            self.hidden.push(p.to_path_buf());
        }
    }

    pub fn restore_defaults(&mut self) {
        self.hidden.clear();
    }
}

/// The user's own bookmarks as sidebar entries (folders that still exist).
pub fn user_bookmarks(cfg: &PlaceConfig) -> Vec<Place> {
    cfg.user
        .iter()
        .filter(|p| p.exists())
        .map(|p| Place {
            label: p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string()),
            path: p.clone(),
            kind: if p.is_dir() {
                PlaceKind::Folder
            } else {
                PlaceKind::File
            },
            free: None,
            total: None,
            device: None,
            ejectable: false,
            note: None,
        })
        .collect()
}

/// Built-in entries (before the user's removals).
/// "Remote" group: Network (where Connect to Server… lives) plus every network share that is
/// mounted through gvfs right now (phones are under Devices).
pub fn remote_places(cfg: &PlaceConfig) -> Vec<Place> {
    let root = crate::volumes::gvfs_root();
    let mut v = vec![Place {
        label: crate::i18n::text("Network", "Mreža").into(),
        path: root.clone(),
        kind: PlaceKind::Network,
        free: None,
        total: None,
        device: None,
        ejectable: false,
        note: None,
    }];
    if let Ok(rd) = std::fs::read_dir(&root) {
        let mut shares: Vec<Place> = rd
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_string_lossy().into_owned();
                let label = gvfs_label(&id)?;
                Some(Place {
                    label,
                    path: e.path(),
                    kind: PlaceKind::Network,
                    free: None,
                    total: None,
                    device: None,
                    ejectable: false,
                    note: Some(id.split(':').next().unwrap_or("").to_uppercase()),
                })
            })
            .collect();
        shares.sort_by_key(|p| p.label.to_lowercase());
        v.extend(shares);
    }
    v.retain(|p| !cfg.hidden.contains(&p.path));
    v
}

/// `smb-share:server=nas,share=music` → `music on nas`; phones / cameras → None.
pub fn gvfs_label(id: &str) -> Option<String> {
    let (scheme, rest) = id.split_once(':')?;
    if matches!(scheme, "mtp" | "gphoto2" | "afc") {
        return None;
    }
    let kv: std::collections::HashMap<&str, &str> =
        rest.split(',').filter_map(|p| p.split_once('=')).collect();
    let host = kv
        .get("server")
        .or_else(|| kv.get("host"))
        .copied()
        .unwrap_or(rest);
    Some(match (kv.get("share"), kv.get("user")) {
        (Some(share), _) => format!("{share} on {host}"),
        (None, Some(user)) => format!("{user}@{host}"),
        _ => host.to_owned(),
    })
}

pub fn default_places() -> Vec<Place> {
    bookmarks(&PlaceConfig::default())
}

/// Pinned folders minus what the user removed. Cheap: only `exists()` checks, no statvfs.
pub fn bookmarks(cfg: &PlaceConfig) -> Vec<Place> {
    let mut v = Vec::new();
    let mut add = |label: &str, path: Option<PathBuf>, kind| {
        if let Some(p) = path {
            if p.exists() {
                v.push(Place {
                    label: label.into(),
                    path: p,
                    kind,
                    free: None,
                    total: None,
                    device: None,
                    ejectable: false,
                    note: None,
                });
            }
        }
    };
    let ud = UserDirs::new();
    add(
        crate::i18n::text("Home", "Lični folder"),
        ud.as_ref().map(|u| u.home_dir().to_path_buf()),
        PlaceKind::Home,
    );
    add(
        crate::i18n::text("Gallery", "Galerija"),
        Some(crate::gallery::root()),
        PlaceKind::Gallery,
    );
    add(
        crate::i18n::text("Recent", "Nedavno"),
        Some(crate::recent::root()),
        PlaceKind::Recent,
    );
    add(
        crate::i18n::text("Desktop", "Radna površina"),
        ud.as_ref()
            .and_then(|u| u.desktop_dir().map(|p| p.to_path_buf())),
        PlaceKind::Folder,
    );
    add(
        crate::i18n::text("Downloads", "Preuzimanja"),
        ud.as_ref()
            .and_then(|u| u.download_dir().map(|p| p.to_path_buf())),
        PlaceKind::Folder,
    );
    add(
        crate::i18n::text("Documents", "Dokumenti"),
        ud.as_ref()
            .and_then(|u| u.document_dir().map(|p| p.to_path_buf())),
        PlaceKind::Folder,
    );
    // "/", /mnt and /run/media are not here: the Devices group already lists what is mounted
    // there; Network lives in the Remote group
    v.push(Place {
        label: crate::i18n::text("Trash", "Kanta").into(),
        path: crate::trashbin::files_dir(),
        kind: PlaceKind::Trash,
        free: None,
        total: None,
        device: None,
        ejectable: false,
        note: None,
    });
    v.push(Place {
        label: crate::i18n::text("Applications", "Programi").into(),
        path: crate::appmenu::tree_root(),
        kind: PlaceKind::Apps,
        free: None,
        total: None,
        device: None,
        ejectable: false,
        note: None,
    });
    v.retain(|p| !cfg.hidden.contains(&p.path));
    v
}

/// `\040` style escapes used by /proc/mounts
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // three octal digits that make a byte ("\\777" is not one: kept as it is)
        let code = (b[i] == b'\\'
            && i + 3 < b.len()
            && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)))
        .then(|| {
            u32::from(b[i + 1] - b'0') * 64
                + u32::from(b[i + 2] - b'0') * 8
                + u32::from(b[i + 3] - b'0')
        })
        .and_then(|v| u8::try_from(v).ok());
        if let Some(v) = code {
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Real block-device mounts worth showing: (device, mountpoint).
pub fn parse_mounts(text: &str) -> Vec<(String, PathBuf)> {
    let mut seen_dev = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(dev), Some(mnt)) = (it.next(), it.next()) else {
            continue;
        };
        if !dev.starts_with("/dev/") || dev.starts_with("/dev/loop") || dev.starts_with("/dev/zram")
        {
            continue;
        }
        let mnt = unescape_mount(mnt);
        const SKIP: [&str; 6] = ["/boot", "/snap", "/var/lib", "/etc", "/usr", "/proc"];
        if mnt == "/" || SKIP.iter().any(|p| mnt.starts_with(p)) {
            continue;
        }
        if seen_dev.insert(dev.to_string()) {
            out.push((dev.to_string(), PathBuf::from(mnt)));
        }
    }
    out
}

/// Mounted drives with free/total space. **May block** on dead mounts — call from a worker.
pub fn drives() -> Vec<Place> {
    let text = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    parse_mounts(&text)
        .into_iter()
        .map(|(dev, mnt)| {
            let label = mnt
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| dev.clone());
            let d = disk_space(&mnt);
            Place {
                label,
                ejectable: volumes::is_user_mount(&mnt),
                path: mnt,
                kind: PlaceKind::Drive,
                free: d.map(|d| d.free),
                total: d.map(|d| d.total),
                device: Some(dev),
                note: None,
            }
        })
        .collect()
}

/// Things you can plug in but that `/proc/mounts` does not show: unmounted filesystems and
/// phones. Spawns `lsblk` / `gio` (each with a timeout) — worker only. `mounted` is the list
/// from [`drives`], so a device is never listed twice.
pub fn devices(mounted: &[Place]) -> Vec<Place> {
    let mut out = Vec::new();
    let is_mounted = |dev: &str| mounted.iter().any(|m| m.device.as_deref() == Some(dev));
    for b in volumes::block_devices() {
        if b.mountpoint.is_some() || is_mounted(&b.path) {
            continue;
        }
        let name = if b.label.is_empty() {
            b.path.rsplit('/').next().unwrap_or(&b.path).to_owned()
        } else {
            b.label.clone()
        };
        out.push(Place {
            label: name,
            path: PathBuf::new(),
            kind: PlaceKind::Unmounted,
            free: None,
            total: None,
            device: Some(b.path),
            ejectable: false,
            note: Some(crate::local_format!(
                "{} · {} · click to mount",
                "{} · {} · klikni za montiranje",
                b.size,
                b.fstype
            )),
        });
    }
    for g in volumes::gio_volumes() {
        let path = if g.mounted {
            volumes::gvfs_path(&g.uri).filter(|p| p.exists())
        } else {
            None
        };
        out.push(Place {
            label: g.name,
            ejectable: path.is_some(),
            note: path
                .is_none()
                .then(|| crate::i18n::text("click to connect", "klikni za povezivanje").to_owned()),
            path: path.unwrap_or_default(),
            kind: PlaceKind::Device,
            free: None,
            total: None,
            device: Some(g.uri),
        });
    }
    out
}

// ───────────────────────── devices as last seen ─────────────────────────
//
// Finding drives asks lsblk / gio / statvfs, which can take a moment (or hang on a dead
// network mount), so it runs in the background. Until it answers, the sidebar shows the
// devices of the last run instead of an empty group that pops in a second later.

fn kind_code(k: PlaceKind) -> &'static str {
    match k {
        PlaceKind::Drive => "drive",
        PlaceKind::Unmounted => "unmounted",
        PlaceKind::Device => "device",
        PlaceKind::Root => "root",
        _ => "folder",
    }
}

fn kind_of(s: &str) -> PlaceKind {
    match s {
        "drive" => PlaceKind::Drive,
        "unmounted" => PlaceKind::Unmounted,
        "device" => PlaceKind::Device,
        "root" => PlaceKind::Root,
        _ => PlaceKind::Folder,
    }
}

fn devices_cache_file() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "slintcommander")
        .map(|d| d.cache_dir().join("devices.tsv"))
}

pub fn devices_to_text(devs: &[Place]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    devs.iter()
        .map(|d| {
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                kind_code(d.kind),
                clean(&d.label),
                clean(&d.path.to_string_lossy()),
                d.free.map(|v| v.to_string()).unwrap_or_default(),
                d.total.map(|v| v.to_string()).unwrap_or_default(),
                clean(d.device.as_deref().unwrap_or("")),
                if d.ejectable { "1" } else { "0" },
                clean(d.note.as_deref().unwrap_or("")),
            )
        })
        .collect()
}

pub fn devices_from_text(text: &str) -> Vec<Place> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() != 8 || f[1].is_empty() {
                return None;
            }
            let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
            Some(Place {
                kind: kind_of(f[0]),
                label: f[1].to_owned(),
                path: PathBuf::from(f[2]),
                free: f[3].parse().ok(),
                total: f[4].parse().ok(),
                device: opt(f[5]),
                ejectable: f[6] == "1",
                note: opt(f[7]),
            })
        })
        .take(64)
        .collect()
}

/// The devices shown last time (empty on the first run).
pub fn cached_devices() -> Vec<Place> {
    let v = devices_cache_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| devices_from_text(&t))
        .unwrap_or_default();
    remember_mounts(&v);
    v
}

/// Mounted drives, phones and shares by their folder: the address bar starts a path inside
/// one with its name ("USB stick › Photos") instead of "/ › run › media › alen › 1A2B-3C4D".
static MOUNTS: std::sync::Mutex<Vec<(PathBuf, String, PlaceKind)>> =
    std::sync::Mutex::new(Vec::new());

pub fn remember_mounts(devs: &[Place]) {
    let v: Vec<_> = devs
        .iter()
        .filter(|d| {
            matches!(
                d.kind,
                PlaceKind::Drive | PlaceKind::Device | PlaceKind::Network
            )
        })
        .filter(|d| d.path.is_absolute() && d.path.parent().is_some())
        .map(|d| (d.path.clone(), d.label.clone(), d.kind))
        .collect();
    if let Ok(mut g) = MOUNTS.lock() {
        *g = v;
    }
}

/// The mounted drive / phone / share `path` is in (the deepest one): (its folder, name, kind).
pub fn mount_of(path: &Path) -> Option<(PathBuf, String, PlaceKind)> {
    let g = MOUNTS.lock().ok()?;
    g.iter()
        .filter(|(root, _, _)| path.starts_with(root))
        .max_by_key(|(root, _, _)| root.components().count())
        .cloned()
}

pub fn save_devices(devs: &[Place]) {
    remember_mounts(devs);
    if let Some(f) = devices_cache_file() {
        let text = devices_to_text(devs);
        if std::fs::read_to_string(&f).ok().as_deref() == Some(text.as_str()) {
            return; // every 10 s: no needless writes
        }
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, text);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn device_cache_round_trip() {
        let d = Place {
            label: "Podaci\tx".into(),
            path: "/run/media/a/Podaci".into(),
            kind: PlaceKind::Drive,
            free: Some(10),
            total: Some(20),
            device: Some("/dev/sdb1".into()),
            ejectable: true,
            note: None,
        };
        let back = devices_from_text(&devices_to_text(&[d]));
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].label, "Podaci x");
        assert_eq!(
            (back[0].free, back[0].total, back[0].ejectable),
            (Some(10), Some(20), true)
        );
        assert_eq!(back[0].kind, PlaceKind::Drive);
        assert_eq!(back[0].device.as_deref(), Some("/dev/sdb1"));
        assert!(devices_from_text("garbage\n\t\t\n").is_empty());
    }

    #[test]
    fn gvfs_share_names() {
        assert_eq!(
            gvfs_label("smb-share:server=nas,share=music").as_deref(),
            Some("music on nas")
        );
        assert_eq!(
            gvfs_label("sftp:host=pi.local,user=alen").as_deref(),
            Some("alen@pi.local")
        );
        assert_eq!(
            gvfs_label("ftp:host=example.org").as_deref(),
            Some("example.org")
        );
        assert_eq!(gvfs_label("mtp:host=Xiaomi_123"), None);
        assert_eq!(gvfs_label("weird"), None);
    }
    use super::*;

    #[test]
    fn place_config_roundtrip_and_edits() {
        let defaults = vec![PathBuf::from("/"), PathBuf::from("/mnt")];
        let mut c = PlaceConfig::default();
        assert!(c.add(Path::new("/data/photos"), &defaults));
        assert!(!c.add(Path::new("/data/photos"), &defaults)); // twice
        assert!(!c.add(Path::new("/"), &defaults)); // already a default
        c.remove(Path::new("/mnt")); // removing a default hides it …
        assert_eq!(c.hidden, [PathBuf::from("/mnt")]);
        assert!(c.add(Path::new("/mnt"), &defaults)); // … adding it again shows it
        assert!(c.hidden.is_empty());
        c.remove(Path::new("/data/photos")); // removing a bookmark deletes it
        assert!(c.user.is_empty());
        c.remove(Path::new("/"));
        c.add(Path::new("/srv/a b"), &defaults);
        let back = PlaceConfig::parse(&c.to_text());
        assert_eq!(back, c);
        let mut r = back;
        r.restore_defaults();
        assert!(r.hidden.is_empty() && r.user.len() == 1);
    }

    #[test]
    fn parses_mounts() {
        let t = "\
/dev/nvme0n1p2 / ext4 rw 0 0
/dev/nvme0n1p1 /boot vfat rw 0 0
/dev/sda1 /run/media/me/USB\\040STICK vfat rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
tmpfs /tmp tmpfs rw 0 0
/dev/sdb1 /mnt/data ext4 rw 0 0
/dev/sdb1 /mnt/data-bind ext4 rw 0 0
";
        let m = parse_mounts(t);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].1, PathBuf::from("/run/media/me/USB STICK"));
        assert_eq!(m[1].1, PathBuf::from("/mnt/data"));
        // not a byte: left alone (it used to overflow — found by the fuzzer)
        assert_eq!(unescape_mount("/a\\777b\\040c"), "/a\\777b c");
    }
}
