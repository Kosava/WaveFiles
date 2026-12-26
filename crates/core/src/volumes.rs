//! Mounting and unmounting from the sidebar: block devices through `lsblk` + `udisksctl`,
//! phones/cameras (MTP, gphoto2, AFC) through `gio mount`.
//!
//! Everything here shells out to standard tools — no libudisks/GVFS bindings — and every call
//! is bounded by a timeout, because `gio` or `udisksctl` can hang for a long time when the
//! session bus or the daemon is not there. All functions block: call them from a worker.

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const LIST_TIMEOUT: Duration = Duration::from_secs(4);
const ACTION_TIMEOUT: Duration = Duration::from_secs(60);

// ───────────────────────── running tools ─────────────────────────

/// stdout of `prog args…`, or an error string (stderr / "timed out" / "not installed").
fn run(prog: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!("`{prog}` is not installed")
            } else {
                format!("cannot run `{prog}`: {e}")
            }
        })?;
    // drain the pipes on helper threads so a chatty tool cannot block on a full pipe
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("`{prog}` timed out"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("`{prog}`: {e}")),
        }
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        let msg = stderr.trim();
        Err(if msg.is_empty() {
            format!("`{prog}` failed ({status})")
        } else {
            msg.lines().next().unwrap_or(msg).to_owned()
        })
    }
}

// ───────────────────────── block devices ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDev {
    pub path: String,
    pub label: String,
    pub fstype: String,
    pub mountpoint: Option<PathBuf>,
    pub size: String,
    pub removable: bool,
}

/// lsblk escapes odd bytes in `-P` output as `\xNN`.
fn unescape_hex(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && b.get(i + 1) == Some(&b'x') && i + 3 < b.len() {
            if let Some(v) = s
                .get(i + 2..i + 4)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `KEY="value" KEY2="value 2" …` → pairs. Values cannot contain a raw `"` (lsblk escapes it).
pub(crate) fn parse_pairs(line: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = line.trim();
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq].trim().to_owned();
        let after = &rest[eq + 2..];
        let Some(end) = after.find('"') else { break };
        out.push((key, unescape_hex(&after[..end])));
        rest = after[end + 1..].trim_start();
    }
    out
}

/// Filesystems that are not "a disk you can open".
const NOT_MOUNTABLE: &[&str] = &[
    "swap",
    "LVM2_member",
    "crypto_LUKS",
    "linux_raid_member",
    "zfs_member",
    "isw_raid_member",
    "ddf_raid_member",
    "bcache",
    "ceph_bluestore",
];
/// GPT partition type of the EFI system partition — never shown as a drive.
const ESP_PARTTYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

pub fn parse_lsblk(text: &str) -> Vec<BlockDev> {
    let mut v = Vec::new();
    for line in text.lines() {
        let f: std::collections::HashMap<String, String> = parse_pairs(line).into_iter().collect();
        let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
        if !matches!(get("TYPE"), "part" | "disk" | "crypt" | "lvm" | "md") {
            continue;
        }
        let fstype = get("FSTYPE");
        if fstype.is_empty()
            || NOT_MOUNTABLE.contains(&fstype)
            || get("PARTTYPE").eq_ignore_ascii_case(ESP_PARTTYPE)
            || get("PATH").is_empty()
        {
            continue;
        }
        let mp = get("MOUNTPOINT");
        v.push(BlockDev {
            path: get("PATH").to_owned(),
            label: get("LABEL").to_owned(),
            fstype: fstype.to_owned(),
            mountpoint: (!mp.is_empty() && mp != "[SWAP]").then(|| PathBuf::from(mp)),
            size: get("SIZE").to_owned(),
            removable: get("RM") == "1" || get("HOTPLUG") == "1",
        });
    }
    v
}

/// Block devices with a mountable filesystem. Cheap (one `lsblk`), but still a process.
pub fn block_devices() -> Vec<BlockDev> {
    let cols = "NAME,PATH,LABEL,FSTYPE,MOUNTPOINT,RM,HOTPLUG,SIZE,TYPE,PARTTYPE";
    match run("lsblk", &["-P", "-o", cols], LIST_TIMEOUT) {
        Ok(t) => parse_lsblk(&t),
        Err(_) => Vec::new(),
    }
}

/// `Mounted /dev/sdb1 at /run/media/me/USB.` → the path.
pub fn parse_udisks_mounted(out: &str) -> Option<PathBuf> {
    let line = out.lines().find(|l| l.contains(" at "))?;
    let at = line.rfind(" at ")? + 4;
    // already-mounted errors quote the path: "…is already mounted at `/run/media/x'."
    let p = line[at..]
        .trim()
        .trim_end_matches('.')
        .trim_matches(|c| c == '`' || c == '\'' || c == '"');
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// Mount a block device. udisks is asked *with* user interaction allowed, so a polkit agent
/// can prompt for fixed disks (Windows partitions need authorisation); without an agent the
/// error is translated into what to do about it. An `/etc/fstab` entry with the `user`
/// option is tried as a fallback.
pub fn mount_block(dev: &str) -> Result<PathBuf, String> {
    let err = match run("udisksctl", &["mount", "-b", dev], ACTION_TIMEOUT) {
        Ok(out) => {
            return parse_udisks_mounted(&out).ok_or_else(|| format!("mounted {dev}, path unknown"))
        }
        // "already mounted at `/x'" arrives as an error: treat as success
        Err(e) => match parse_udisks_mounted(&e) {
            Some(p) => return Ok(p),
            None => e,
        },
    };
    if run("mount", &[dev], ACTION_TIMEOUT).is_ok() {
        let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        if let Some((_, mp)) = crate::places::parse_mounts(&text)
            .into_iter()
            .find(|(d, _)| d == dev)
        {
            return Ok(mp);
        }
    }
    Err(explain_mount_error(&err, dev))
}

/// The raw tool message plus, when recognised, what to do about it.
pub fn explain_mount_error(err: &str, dev: &str) -> String {
    let e = err.to_lowercase();
    let hint = if e.contains("not authorized")
        || e.contains("authentication is required")
        || e.contains("not authorised")
    {
        Some("Mounting this disk needs permission. Start a polkit agent in your WM autostart (polkit-gnome, lxqt-policykit or polkit-kde-agent), or add an /etc/fstab line with the `user` option for it.".to_owned())
    } else if e.contains("hibernat")
        || e.contains("unclean")
        || e.contains("fast restart")
        || e.contains("dirty")
        || e.contains("fast startup")
    {
        Some(format!("Windows left this volume hibernated / not cleanly shut down (Fast Startup). Shut Windows down fully (disable Fast Startup), or as a last resort run `sudo ntfsfix -d {dev}`."))
    } else if e.contains("unknown filesystem type") || e.contains("wrong fs type") {
        Some("No driver for this filesystem. For NTFS install `ntfs-3g` (or use the kernel ntfs3 driver); for exFAT install `exfatprogs`.".to_owned())
    } else if e.contains("cannot autolaunch")
        || e.contains("couldn't connect")
        || e.contains("the name org.freedesktop.udisks2")
        || e.contains("no such file or directory") && e.contains("udisksctl")
    {
        Some(
            "udisks2 is not available. Install `udisks2` and run `systemctl enable --now udisks2`."
                .to_owned(),
        )
    } else {
        None
    };
    match hint {
        Some(h) => format!("{}\n\n{h}", err.trim()),
        None => err.trim().to_owned(),
    }
}

pub fn unmount_block(dev: &str) -> Result<(), String> {
    run("udisksctl", &["unmount", "-b", dev], ACTION_TIMEOUT).map(|_| ())
}

// ───────────────────────── MTP & friends (gio) ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GioVolume {
    pub name: String,
    /// `mtp://host/` — what `gio mount` takes
    pub uri: String,
    pub mounted: bool,
}

const GIO_SCHEMES: &[&str] = &["mtp://", "gphoto2://", "afc://"];

fn is_gio_device_uri(u: &str) -> bool {
    GIO_SCHEMES.iter().any(|s| u.starts_with(s))
}

/// Parse `gio mount -li`: `Volume(n): name` blocks carrying `activation_root=`, and
/// `Mount(n): name -> uri` lines for the ones that are already mounted.
pub fn parse_gio_mounts(text: &str) -> Vec<GioVolume> {
    let mut vols: Vec<GioVolume> = Vec::new();
    let mut cur_volume: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Volume(") {
            cur_volume = rest.split_once("): ").map(|(_, n)| n.trim().to_owned());
        } else if t.starts_with("Drive(") || t.starts_with("Mount(") {
            cur_volume = None;
        }
        if let (Some(name), Some(uri)) = (&cur_volume, t.strip_prefix("activation_root=")) {
            let uri = uri.trim().to_owned();
            if is_gio_device_uri(&uri) && !vols.iter().any(|v| v.uri == uri) {
                vols.push(GioVolume {
                    name: name.clone(),
                    uri,
                    mounted: false,
                });
            }
        }
        if let Some(rest) = t.strip_prefix("Mount(") {
            if let Some((_, tail)) = rest.split_once("): ") {
                if let Some((name, uri)) = tail.rsplit_once(" -> ") {
                    let uri = uri.trim().to_owned();
                    if is_gio_device_uri(&uri) {
                        match vols.iter_mut().find(|v| same_root(&v.uri, &uri)) {
                            Some(v) => v.mounted = true,
                            None => vols.push(GioVolume {
                                name: name.trim().to_owned(),
                                uri,
                                mounted: true,
                            }),
                        }
                    }
                }
            }
        }
    }
    vols
}

fn same_root(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

pub fn gio_volumes() -> Vec<GioVolume> {
    match run("gio", &["mount", "-li"], LIST_TIMEOUT) {
        Ok(t) => parse_gio_mounts(&t),
        Err(_) => Vec::new(),
    }
}

/// Where gvfs-fuse exposes `mtp://host/`: `$XDG_RUNTIME_DIR/gvfs/mtp:host=host`.
pub fn gvfs_path(uri: &str) -> Option<PathBuf> {
    let (scheme, rest) = uri.split_once("://")?;
    let host = rest.trim_end_matches('/');
    if host.is_empty() || host.contains('/') {
        return None;
    }
    let rt = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(
        Path::new(&rt)
            .join("gvfs")
            .join(format!("{scheme}:host={host}")),
    )
}

pub fn mount_gio(uri: &str) -> Result<PathBuf, String> {
    // "already mounted" is reported as an error by gio; the FUSE path tells the truth
    let res = run("gio", &["mount", uri], ACTION_TIMEOUT);
    let path = gvfs_path(uri).filter(|p| p.exists());
    match (res, path) {
        (_, Some(p)) => Ok(p),
        (Err(e), None) => Err(e),
        (Ok(_), None) => {
            Err("mounted, but gvfs-fuse path not found (is gvfs-fuse running?)".into())
        }
    }
}

pub fn unmount_gio(uri: &str) -> Result<(), String> {
    run("gio", &["mount", "-u", uri], ACTION_TIMEOUT).map(|_| ())
}

// ───────────────────────── one entry point for the UI ─────────────────────────

// ───────────────────────── network locations ─────────────────────────

const NET_SCHEMES: &[&str] = &[
    "smb", "sftp", "ssh", "ftp", "ftps", "nfs", "dav", "davs", "afp", "http", "https",
];

/// `smb://host/share`-style address of a network location gio can mount.
pub fn is_network_uri(s: &str) -> bool {
    match s.split_once("://") {
        Some((scheme, rest)) => {
            !rest.is_empty()
                && !rest.starts_with('-')
                && NET_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str())
        }
        None => false,
    }
}

/// Where gvfs-fuse shows every mounted network share / phone: `$XDG_RUNTIME_DIR/gvfs`.
pub fn gvfs_root() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        Some(rt) => Path::new(&rt).join("gvfs"),
        None => {
            use std::os::unix::fs::MetadataExt;
            let uid = std::fs::metadata("/proc/self")
                .map(|m| m.uid())
                .unwrap_or(1000);
            PathBuf::from(format!("/run/user/{uid}/gvfs"))
        }
    }
}

/// Let GTK handle password prompts and host-key questions for saved servers.
/// Keep the non-interactive gio path for other protocols and minimal desktops.
pub fn mount_uri(uri: &str) -> Result<PathBuf, String> {
    let clean = crate::servers::address(uri).ok_or("Invalid server address")?;
    let uri = clean.as_str();
    if crate::servers::supported(uri) {
        match run(
            "/usr/bin/python3",
            &["-I", "-c", include_str!("mount_server.py"), uri],
            Duration::from_secs(180),
        ) {
            Ok(path) => {
                let path = PathBuf::from(path);
                if !path.is_absolute() || !path.is_dir() {
                    return Err(crate::i18n::text(
                        "Remote folder is unavailable",
                        "Mrežni folder nije dostupan",
                    )
                    .into());
                }
                return Ok(path);
            }
            Err(e) if e == "GTK_UNAVAILABLE" || e.contains("is not installed") => {}
            Err(e) => return Err(e),
        }
    }
    match run("gio", &["mount", uri], ACTION_TIMEOUT) {
        Ok(_) => Ok(gvfs_root()),
        // already mounted is reported as an error
        Err(e) if e.to_lowercase().contains("already mounted") => Ok(gvfs_root()),
        Err(e) => Err(e),
    }
}

/// `device` is either a `/dev/…` node (udisks) or a `scheme://…` URI (gio).
pub fn mount(device: &str) -> Result<PathBuf, String> {
    if device.starts_with("/dev/") {
        mount_block(device)
    } else if is_gio_device_uri(device) {
        mount_gio(device)
    } else {
        Err(format!("don't know how to mount {device}"))
    }
}

pub fn unmount(device: &str) -> Result<(), String> {
    if device.starts_with("/dev/") {
        unmount_block(device)
    } else if is_gio_device_uri(device) {
        unmount_gio(device)
    } else {
        Err(format!("don't know how to unmount {device}"))
    }
}

/// Mounts the user may reasonably eject from the sidebar (never `/`, `/home`, `/mnt` …).
pub fn is_user_mount(path: &Path) -> bool {
    path.starts_with("/run/media") || path.starts_with("/media")
}

/// A plug-in drive (USB stick, card reader, external disk) rather than one built into the
/// computer — what decides "Eject" vs "Unmount" in the sidebar. Read from sysfs: the device
/// (or the disk its partition belongs to) sits on a USB bus, or the kernel calls it removable.
pub fn is_removable(dev: &str) -> bool {
    let Some(name) = Path::new(dev).file_name() else {
        return false;
    };
    let sys = Path::new("/sys/class/block").join(name);
    let on_usb = std::fs::canonicalize(&sys)
        .map(|p| p.to_string_lossy().contains("/usb"))
        .unwrap_or(false);
    let flag = |p: &Path| {
        std::fs::read_to_string(p.join("removable"))
            .map(|t| t.trim() == "1")
            .unwrap_or(false)
    };
    // a partition has no flag of its own: the disk above it in sysfs has
    on_usb
        || flag(&sys)
        || std::fs::canonicalize(&sys)
            .ok()
            .and_then(|p| p.parent().map(flag))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSBLK: &str = r#"NAME="sda" PATH="/dev/sda" LABEL="" FSTYPE="" MOUNTPOINT="" RM="0" HOTPLUG="0" SIZE="476.9G" TYPE="disk" PARTTYPE=""
NAME="sda1" PATH="/dev/sda1" LABEL="" FSTYPE="vfat" MOUNTPOINT="/boot" RM="0" HOTPLUG="0" SIZE="512M" TYPE="part" PARTTYPE="c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
NAME="sda2" PATH="/dev/sda2" LABEL="" FSTYPE="swap" MOUNTPOINT="[SWAP]" RM="0" HOTPLUG="0" SIZE="8G" TYPE="part" PARTTYPE="0657fd6d-a4ab-43c4-84e5-0933c84b4f4f"
NAME="sda3" PATH="/dev/sda3" LABEL="arch" FSTYPE="ext4" MOUNTPOINT="/" RM="0" HOTPLUG="0" SIZE="400G" TYPE="part" PARTTYPE="0fc63daf-8483-4772-8e79-3d69d8477de4"
NAME="sdb1" PATH="/dev/sdb1" LABEL="USB\x20STICK" FSTYPE="vfat" MOUNTPOINT="" RM="1" HOTPLUG="1" SIZE="14.9G" TYPE="part" PARTTYPE="ebd0a0a2-b9e5-4433-87c0-68b6b72699c7"
NAME="sdc1" PATH="/dev/sdc1" LABEL="vault" FSTYPE="crypto_LUKS" MOUNTPOINT="" RM="0" HOTPLUG="0" SIZE="1T" TYPE="part" PARTTYPE=""
NAME="loop0" PATH="/dev/loop0" LABEL="" FSTYPE="squashfs" MOUNTPOINT="/snap/x" RM="0" HOTPLUG="0" SIZE="50M" TYPE="loop" PARTTYPE=""
"#;

    #[test]
    fn mount_errors_get_hints() {
        let a = explain_mount_error("Error mounting /dev/sda3: GDBus.Error:org.freedesktop.UDisks2.Error.NotAuthorizedCanObtain: Not authorized to perform operation", "/dev/sda3");
        assert!(a.contains("polkit agent") && a.contains("Not authorized"));
        let b = explain_mount_error("Error mounting: wrong fs type, bad option; The disk contains an unclean file system (hibernated)", "/dev/sda3");
        assert!(b.contains("Fast Startup") && b.contains("ntfsfix -d /dev/sda3"));
        assert_eq!(
            explain_mount_error(" odd failure \n", "/dev/x"),
            "odd failure"
        );
    }

    #[test]
    fn lsblk_filters_and_unescapes() {
        let d = parse_lsblk(LSBLK);
        let paths: Vec<_> = d.iter().map(|b| b.path.as_str()).collect();
        // ESP, swap, LUKS container, bare disk and loop devices are not drives
        assert_eq!(paths, ["/dev/sda3", "/dev/sdb1"]);
        assert_eq!(d[0].mountpoint, Some(PathBuf::from("/")));
        assert_eq!(d[1].label, "USB STICK");
        assert!(d[1].removable && d[1].mountpoint.is_none());
        assert!(!d[0].removable);
    }

    #[test]
    fn udisks_output() {
        assert_eq!(
            parse_udisks_mounted("Mounted /dev/sdb1 at /run/media/me/USB STICK.\n"),
            Some(PathBuf::from("/run/media/me/USB STICK"))
        );
        assert_eq!(
            parse_udisks_mounted(
                "Error mounting /dev/sdb1: GDBus.Error:org.freedesktop.UDisks2.Error.AlreadyMounted: Device /dev/sdb1 is already mounted at `/run/media/me/X'.\n"
            ),
            Some(PathBuf::from("/run/media/me/X"))
        );
        assert_eq!(parse_udisks_mounted("Error: not authorized\n"), None);
    }

    const GIO: &str = "\
Drive(0): Galaxy A52
  Type: GProxyDrive (GProxyVolumeMonitorMTP)
  Volume(0): Galaxy A52
    Type: GProxyVolume (GProxyVolumeMonitorMTP)
    ids:
     unix-device: '/dev/bus/usb/001/004'
    can_mount=1
    can_eject=0
    activation_root=mtp://SAMSUNG_Android_RF8M/
Drive(1): CD-ROM
  Volume(0): Disc
    activation_root=file:///media/cdrom
Mount(0): Pixel 8 -> mtp://Google_Pixel_8_ABC123/
  Type: GDaemonMount
  default_location=mtp://Google_Pixel_8_ABC123/
  can_unmount=1
Mount(1): share on nas -> smb://nas/share
  Type: GDaemonMount
";

    #[test]
    fn gio_listing() {
        let v = parse_gio_mounts(GIO);
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(v[0].uri, "mtp://SAMSUNG_Android_RF8M/");
        assert_eq!(v[0].name, "Galaxy A52");
        assert!(!v[0].mounted);
        assert_eq!(v[1].uri, "mtp://Google_Pixel_8_ABC123/");
        assert_eq!(v[1].name, "Pixel 8");
        assert!(v[1].mounted);
    }

    #[test]
    fn gio_volume_that_is_also_mounted() {
        let t = "Volume(0): Phone\n  activation_root=mtp://H/\nMount(0): Phone -> mtp://H/\n";
        let v = parse_gio_mounts(t);
        assert_eq!(v.len(), 1);
        assert!(v[0].mounted);
    }

    #[test]
    fn gvfs_paths() {
        // SAFETY of the test: only this test touches XDG_RUNTIME_DIR in this crate
        std::env::set_var("XDG_RUNTIME_DIR", "/run/user/1000");
        assert_eq!(
            gvfs_path("mtp://SAMSUNG_Android_RF8M/"),
            Some(PathBuf::from(
                "/run/user/1000/gvfs/mtp:host=SAMSUNG_Android_RF8M"
            ))
        );
        assert_eq!(gvfs_path("mtp://a/b"), None);
    }

    #[test]
    fn user_mounts_only() {
        assert!(is_user_mount(Path::new("/run/media/me/USB")));
        assert!(is_user_mount(Path::new("/media/usb")));
        assert!(!is_user_mount(Path::new("/mnt/data")));
        assert!(!is_user_mount(Path::new("/home")));
    }

    #[test]
    fn network_uris() {
        assert!(is_network_uri("smb://nas/share"));
        assert!(is_network_uri("SFTP://me@host/home"));
        assert!(!is_network_uri("smb://"));
        assert!(!is_network_uri("file:///etc"));
        assert!(!is_network_uri("/etc/passwd"));
        assert!(!is_network_uri("smb://-oProxyCommand=x"));
        assert!(mount_uri("nonsense").is_err());
    }

    #[test]
    fn missing_tool_is_a_clean_error() {
        let e = run(
            "definitely-not-a-real-binary-xyz",
            &[],
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(e.contains("not installed"), "{e}");
    }

    #[test]
    fn timeout_kills_the_child() {
        let t = Instant::now();
        let e = run("sleep", &["30"], Duration::from_millis(200)).unwrap_err();
        assert!(e.contains("timed out"));
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn nonzero_exit_reports_stderr() {
        let e = run(
            "sh",
            &["-c", "echo oops >&2; exit 3"],
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert_eq!(e, "oops");
    }
}
