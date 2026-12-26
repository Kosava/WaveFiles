//! Filesystem regression cases from the 0.1 audit. Only use disposable directories.
use fm_core::{
    jobs,
    ops::OnConflict::{KeepBoth, Replace},
    Op,
};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

fn run(op: Op) -> fm_core::JobOutcome {
    jobs::run(op, &AtomicBool::new(false), &mut |_| {})
}
fn pair() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("item");
    let dst = dir.path().join("dst");
    fs::create_dir(&dst).unwrap();
    (dir, src, dst)
}
fn other_device(src: &Path) -> Option<tempfile::TempDir> {
    let dest = std::env::var_os("AUDIT_DST").unwrap_or_else(|| "/dev/shm".into());
    let result = tempfile::tempdir_in(dest);
    if std::env::var_os("AUDIT_DST").is_some() {
        let dir = result.expect("AUDIT_DST must be writable");
        assert_ne!(
            fs::metadata(src).unwrap().dev(),
            fs::metadata(dir.path()).unwrap().dev(),
            "AUDIT_DST must be on a different filesystem"
        );
        return Some(dir);
    }
    let dir = result.ok()?;
    (fs::metadata(src).unwrap().dev() != fs::metadata(dir.path()).unwrap().dev()).then_some(dir)
}
#[test]
fn failed_copy() {
    let (_d, src, dst) = pair();
    let out = run(Op::Copy {
        srcs: vec![src],
        dst,
        on_conflict: KeepBoth,
    });
    assert!(out.error.is_some() && out.undo.is_none());
}
#[test]
fn empty_merge() {
    let (_d, src, dst) = pair();
    fs::create_dir(&src).unwrap();
    fs::create_dir(dst.join("item")).unwrap();
    let out = run(Op::Move {
        srcs: vec![src.clone()],
        dst,
        on_conflict: Replace,
    });
    assert!(out.error.is_none() && src.exists());
}
#[test]
fn stale_undo() {
    let (_d, src, dst) = pair();
    fs::write(&src, "old").unwrap();
    let out = run(Op::Move {
        srcs: vec![src.clone()],
        dst: dst.clone(),
        on_conflict: KeepBoth,
    });
    let p = dst.join("item");
    fs::rename(&p, dst.join("renamed")).unwrap();
    fs::write(&p, "different").unwrap();
    let undo = run(Op::Undo(out.undo.unwrap()));
    assert!(undo.error.is_some() && !src.exists());
    assert_eq!(fs::read(p).unwrap(), b"different");
}
#[test]
fn special_file_move() {
    let (d, src, _) = pair();
    let Some(dst) = other_device(d.path()) else {
        return;
    };
    assert!(std::process::Command::new("mkfifo")
        .arg(&src)
        .status()
        .unwrap()
        .success());
    let out = run(Op::Move {
        srcs: vec![src.clone()],
        dst: dst.path().into(),
        on_conflict: KeepBoth,
    });
    assert!(out.error.is_some() && src.exists() && !dst.path().join("item").exists());
}
#[test]
fn nested_fifo_keeps_entire_source() {
    use std::os::unix::fs::FileTypeExt;
    let (d, src, _) = pair();
    let Some(dst) = other_device(d.path()) else {
        return;
    };
    fs::create_dir_all(src.join("nested")).unwrap();
    let pipe = src.join("nested/pipe");
    fs::write(src.join("notes"), b"keep").unwrap();
    assert!(std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    let out = run(Op::Move {
        srcs: vec![src.clone()],
        dst: dst.path().into(),
        on_conflict: KeepBoth,
    });
    assert!(out.error.is_some());
    assert!(out.completed_moves.is_empty());
    assert!(fs::symlink_metadata(pipe).unwrap().file_type().is_fifo());
    assert_eq!(fs::read(src.join("notes")).unwrap(), b"keep");
    assert!(!dst.path().join("item").exists());
}
#[test]
fn active_folder() {
    let (d, src, _) = pair();
    fs::create_dir(&src).unwrap();
    let Some(dst) = other_device(d.path()) else {
        return;
    };
    fs::write(src.join("video"), b"movie").unwrap();
    let target = dst.path().join("item/video");
    let out = jobs::run(
        Op::Move {
            srcs: vec![src.clone()],
            dst: dst.path().into(),
            on_conflict: KeepBoth,
        },
        &AtomicBool::new(false),
        &mut |_| {
            if target.exists() {
                fs::write(src.join("notes.txt"), "late notes").unwrap();
            }
        },
    );
    assert!(out.error.is_some());
    assert_eq!(fs::read(src.join("notes.txt")).unwrap(), b"late notes");
    assert_eq!(fs::read(src.join("video")).unwrap(), b"movie");
}
#[test]
fn across_and_back() {
    let (d, src, _) = pair();
    fs::create_dir(&src).unwrap();
    fs::write(src.join("video"), b"movie").unwrap();
    let Some(dst) = other_device(d.path()) else {
        return;
    };
    let out = run(Op::Move {
        srcs: vec![src.clone()],
        dst: dst.path().into(),
        on_conflict: KeepBoth,
    });
    assert!(!src.exists() && out.error.is_none(), "{:?}", out.error);
    let result = run(Op::Undo(out.undo.unwrap()));
    assert!(result.error.is_none(), "{:?}", result.error);
    assert_eq!(fs::read(src.join("video")).unwrap(), b"movie");
}
#[test]
fn changed_copy_is_preserved() {
    let (_d, src, dst) = pair();
    fs::write(&src, b"initial").unwrap();
    let out = run(Op::Copy {
        srcs: vec![src],
        dst: dst.clone(),
        on_conflict: KeepBoth,
    });
    let p = dst.join("item");
    fs::write(&p, "modified").unwrap();
    let undo = run(Op::Undo(out.undo.unwrap()));
    assert!(undo.error.is_some());
    assert_eq!(fs::read(p).unwrap(), b"modified");
}

#[test]
fn failed_replace_preserves_previous_version() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, src, dst) = pair();
    let target = dst.join("item");
    fs::write(&src, "new").unwrap();
    fs::write(&target, "previous").unwrap();
    fs::set_permissions(&dst, fs::Permissions::from_mode(0o500)).unwrap();
    // Root can bypass a read-only directory. Force a failed source read there.
    if fs::write(dst.join("probe"), "").is_ok() {
        fs::remove_file(&src).unwrap();
    }
    let out = run(Op::Copy {
        srcs: vec![src],
        dst: dst.clone(),
        on_conflict: Replace,
    });
    fs::set_permissions(&dst, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(out.error.is_some());
    assert_eq!(fs::read(&target).unwrap(), b"previous");
}

#[test]
fn cross_device_hardlinks_with_external_sibling() {
    let (root, src, _) = pair();
    let Some(dst) = other_device(root.path()) else {
        return;
    };
    fs::create_dir_all(src.join("sub")).unwrap();
    let external = root.path().join("external");
    fs::write(&external, b"keep").unwrap();
    for name in ["a", "sub/b", "c"] {
        fs::hard_link(&external, src.join(name)).unwrap();
    }
    let result = run(Op::Move {
        srcs: vec![src.clone()],
        dst: dst.path().into(),
        on_conflict: KeepBoth,
    });
    assert!(result.error.is_none(), "{:?}", result.error);
    assert!(!src.exists());
    assert_eq!(fs::read(&external).unwrap(), b"keep");
    assert_eq!(fs::metadata(&external).unwrap().nlink(), 1);
    for name in ["a", "sub/b", "c"] {
        assert_eq!(
            fs::read(dst.path().join("item").join(name)).unwrap(),
            b"keep"
        );
    }
}
