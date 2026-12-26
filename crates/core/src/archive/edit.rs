use super::*;
use crate::i18n::text;
use std::{ffi::OsStr, os::unix::fs::MetadataExt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Add,
    Remove,
}

#[derive(Debug)]
pub struct Update {
    pub archive: PathBuf,
    pub old: PathBuf,
    pub new: PathBuf,
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

pub fn edit(dir: &Path, items: &[PathBuf], change: Change) -> Result<Update, String> {
    let (archive, content) =
        source_of(dir).ok_or(text("Not an open archive", "Arhiva nije otvorena"))?;
    rewrite(&cache_root(), &archive, &content, dir, items, change)
}

// A child forked by another thread may briefly inherit the open file
// description. Release the advisory lock explicitly on every return path.
struct EditLock<'a>(&'a fs::File);
impl Drop for EditLock<'_> {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn rewrite(
    root: &Path,
    archive: &Path,
    content: &Path,
    dir: &Path,
    items: &[PathBuf],
    change: Change,
) -> Result<Update, String> {
    let name = archive
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let ext = [
        ".zip", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz", ".tbz2", ".tar.xz", ".txz",
    ]
    .into_iter()
    .find(|e| name.ends_with(e))
    .ok_or(text(
        "Only ZIP and TAR archives can be edited",
        "Izmene su dostupne samo za ZIP i TAR arhive",
    ))?;
    let invalid = text("Invalid archive selection", "Neispravan izbor u arhivi");
    if archive.starts_with(root)
        || crate::trashbin::is_inside(archive)
        || items.is_empty()
        || !archive.is_absolute()
        || archive.canonicalize().map_err(io)? != archive
    {
        return Err(invalid.into());
    }
    let folder = dir.strip_prefix(content).map_err(|_| invalid)?;
    if !dir.is_dir()
        || dir.canonicalize().map_err(io)? != dir
        || folder
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err(invalid.into());
    }
    let original = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(archive)
        .map_err(io)?;
    original.try_lock().map_err(|e| e.to_string())?;
    let _lock = EditLock(&original);
    let md = original.metadata().map_err(io)?;
    if !md.is_file() || md.nlink() != 1 || md.permissions().readonly() {
        return Err(text(
            "Read-only or linked archive",
            "Arhiva je samo za čitanje ili ima više veza",
        )
        .into());
    }
    let stale = text(
        "Archive changed. Reopen it first.",
        "Arhiva je promenjena. Otvori je ponovo.",
    );
    if root.join(key(archive, &md)).join("content") != content {
        return Err(stale.into());
    }
    let parent = archive.parent().ok_or(invalid)?;
    let stage = tempfile::Builder::new()
        .prefix(".wavefiles-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .map_err(io)?;
    let draft = stage.path().join(format!("edited{ext}"));
    let limit = MAX_TOTAL.to_string();
    let mut args: Vec<&OsStr> = vec![
        "-I".as_ref(),
        "-c".as_ref(),
        include_str!("rewrite.py").as_ref(),
        archive.as_os_str(),
        draft.as_os_str(),
        folder.as_os_str(),
        match change {
            Change::Add => "add",
            Change::Remove => "remove",
        }
        .as_ref(),
        limit.as_ref(),
    ];
    for item in items {
        let arg = match change {
            Change::Add if item.is_absolute() && item.file_name().is_some() => item.as_path(),
            Change::Remove => {
                let rel = item.strip_prefix(content).map_err(|_| invalid)?;
                if rel.as_os_str().is_empty()
                    || !item.starts_with(dir)
                    || rel.components().any(|c| !matches!(c, Component::Normal(_)))
                {
                    return Err(invalid.into());
                }
                rel
            }
            _ => return Err(invalid.into()),
        };
        args.push(arg.as_os_str());
    }
    run_limited(
        "/usr/bin/python3",
        &args,
        std::time::Duration::from_secs(600),
        1 << 20,
    )?;
    // Run the normal archive checks and full extraction before committing. Reuse
    // that verified tree for all tabs without changing the old snapshot.
    let check = tempfile::tempdir_in(root).map_err(io)?;
    let verified = open_in(check.path(), &draft, &crate::tools::on_path)?;
    let base = verified.parent().ok_or(invalid)?;
    use std::os::unix::ffi::OsStrExt;
    fs::write(base.join("source"), archive.as_os_str().as_bytes()).map_err(io)?;
    let staged = fs::File::open(&draft).map_err(io)?;
    let after = staged.metadata().map_err(io)?;
    if after.uid() != md.uid() {
        return Err(text("Archive owner differs", "Drugi korisnik je vlasnik arhive").into());
    }
    staged
        .set_permissions(fs::Permissions::from_mode(md.mode() & 0o777))
        .map_err(io)?;
    staged.sync_all().map_err(io)?;
    let next = root.join(key(archive, &after));
    let current = fs::symlink_metadata(archive).map_err(io)?;
    if key(archive, &current) != key(archive, &md)
        || current.ctime() != md.ctime()
        || current.ctime_nsec() != md.ctime_nsec()
    {
        return Err(stale.into());
    }
    fs::rename(base, &next).map_err(io)?;
    if let Err(e) = fs::rename(&draft, archive) {
        remove_tree(&next);
        return Err(io(e));
    }
    Ok(Update {
        archive: archive.into(),
        old: content.into(),
        new: next.join("content"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn archive(ext: &str) -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("cache");
        let a = d.path().join(format!("primer.{ext}"));
        let src = d.path().join("src");
        fs::create_dir_all(src.join("docs")).unwrap();
        fs::write(src.join("docs/old.txt"), b"old").unwrap();
        let mut cmd = Command::new("bsdtar");
        if ext == "zip" {
            cmd.arg("--format=zip");
        }
        assert!(cmd
            .current_dir(&src)
            .args(["-acf"])
            .arg(&a)
            .arg("docs")
            .status()
            .unwrap()
            .success());
        let view = open_in(&root, &a, &crate::tools::on_path).unwrap();
        (d, root, a, view)
    }

    fn roundtrip(ext: &str) {
        let (d, root, a, v) = archive(ext);
        let add = d.path().join("Čačak 1.txt");
        fs::write(&add, "novo").unwrap();
        let new = rewrite(
            &root,
            &a,
            &v,
            &v.join("docs"),
            std::slice::from_ref(&add),
            Change::Add,
        )
        .unwrap()
        .new;
        assert_eq!(fs::read(&add).unwrap(), b"novo");
        assert_eq!(fs::read(new.join("docs/Čačak 1.txt")).unwrap(), b"novo");
        assert_eq!(fs::read(new.join("docs/old.txt")).unwrap(), b"old");
        let before = fs::read(&a).unwrap();
        assert!(rewrite(&root, &a, &v, &v, std::slice::from_ref(&add), Change::Add).is_err());
        assert!(rewrite(&root, &a, &new, &new.join("docs"), &[add], Change::Add).is_err());
        assert_eq!(before, fs::read(&a).unwrap());
        let updated = rewrite(
            &root,
            &a,
            &new,
            &new,
            &[new.join("docs/old.txt")],
            Change::Remove,
        )
        .unwrap();
        let reopened = open_in(&d.path().join("fresh"), &a, &crate::tools::on_path).unwrap();
        assert!(!reopened.join("docs/old.txt").exists());
        assert_eq!(
            fs::read(reopened.join("docs/Čačak 1.txt")).unwrap(),
            b"novo"
        );
        assert_eq!(
            open_in(&root, &a, &crate::tools::on_path).unwrap(),
            updated.new
        );
    }
    #[test]
    fn zip() {
        roundtrip("zip")
    }
    #[test]
    fn tar() {
        roundtrip("tar")
    }
    #[test]
    fn tar_gz() {
        roundtrip("tar.gz")
    }
    #[test]
    fn directory_and_empty_archive() {
        let (d, root, a, v) = archive("zip");
        let sub = d.path().join("extra");
        fs::create_dir_all(sub.join("empty")).unwrap();
        fs::write(sub.join("f"), b"1").unwrap();
        let next = rewrite(&root, &a, &v, &v, &[sub], Change::Add).unwrap().new;
        assert!(next.join("extra/empty").is_dir());
        let last = rewrite(
            &root,
            &a,
            &next,
            &next,
            &[next.join("docs"), next.join("extra")],
            Change::Remove,
        )
        .unwrap()
        .new;
        assert_eq!(fs::read_dir(last).unwrap().count(), 0);
    }
    #[test]
    fn invalid_edits_preserve_original() {
        let (d, root, a, v) = archive("tar");
        let before = fs::read(&a).unwrap();
        let link = d.path().join("link");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        for item in [
            link,
            a.clone(),
            d.path().to_path_buf(),
            d.path().join("missing"),
        ] {
            assert!(rewrite(&root, &a, &v, &v, &[item], Change::Add).is_err());
        }
        for item in [
            v.join("missing"),
            v.clone(),
            v.join("docs/../docs/old.txt"),
            a.clone(),
        ] {
            assert!(rewrite(&root, &a, &v, &v, &[item], Change::Remove).is_err());
        }
        assert_eq!(before, fs::read(&a).unwrap());
    }
}
