use fm_core::{
    jobs,
    ops::sync::{preview, Direction::*, Plan},
    Op,
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::{Duration, UNIX_EPOCH},
};
fn pair() -> (tempfile::TempDir, [PathBuf; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let roots = [dir.path().join("left"), dir.path().join("right")];
    for p in &roots {
        fs::create_dir(p).unwrap();
    }
    (dir, roots)
}
fn plan(p: &[PathBuf; 2]) -> Plan {
    preview(p.clone(), Both, false, &AtomicBool::new(false)).unwrap()
}
fn run(op: Op) -> fm_core::JobOutcome {
    jobs::run(op, &AtomicBool::new(false), &mut |_| {})
}
fn file(p: PathBuf, data: &str, t: u64) {
    fs::write(&p, data).unwrap();
    fs::File::open(p)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(t))
        .unwrap();
}
#[test]
fn merge_preview_apply_and_undo() {
    let (dir, p) = pair();
    std::env::set_var("XDG_DATA_HOME", dir.path().join("data"));
    let [l, r] = &p;
    fs::create_dir_all(l.join("a/b")).unwrap();
    fs::write(l.join("a/b/notes"), "one").unwrap();
    fs::write(r.join("right.txt"), "two").unwrap();
    file(l.join("update"), "new", 200);
    file(r.join("update"), "old", 100);
    let before = plan(&p);
    assert_eq!(before.count(), 5);
    assert!(!r.join("a").exists());
    assert_eq!(fs::read(r.join("update")).unwrap(), b"old");
    let o = run(Op::Sync(before));
    assert_eq!(o.error, None);
    assert_eq!(fs::read(r.join("a/b/notes")).unwrap(), b"one");
    assert_eq!(fs::read(l.join("right.txt")).unwrap(), b"two");
    assert_eq!(fs::read(r.join("update")).unwrap(), b"new");
    assert_eq!(plan(&p).count(), 0);
    assert_eq!(run(Op::Undo(o.undo.unwrap())).error, None);
    assert_eq!(fs::read(r.join("update")).unwrap(), b"old");
    assert!(!r.join("a").exists() && !l.join("right.txt").exists());
}
#[test]
fn stale_plan_writes_nothing() {
    let (_d, p) = pair();
    fs::write(p[0].join("a"), "a").unwrap();
    fs::write(p[0].join("z"), "z").unwrap();
    let before = plan(&p);
    fs::write(p[1].join("z"), "late file").unwrap();
    assert!(run(Op::Sync(before)).error.is_some());
    assert!(!p[1].join("a").exists());
    assert_eq!(fs::read(p[1].join("z")).unwrap(), b"late file");
}
#[test]
fn conflicts_links_and_hidden() {
    let (_d, p) = pair();
    file(p[0].join("a"), "one", 100);
    file(p[1].join("a"), "two", 100);
    fs::write(p[0].join(".hidden"), "hide").unwrap();
    std::os::unix::fs::symlink(&p[1], p[0].join("link")).unwrap();
    fs::create_dir_all(p[0].join("x/y")).unwrap();
    fs::write(p[1].join("x"), "file").unwrap();
    let a = plan(&p);
    assert_eq!((a.count(), a.skipped()), (0, 3));
    assert_eq!(
        preview(p, Both, true, &AtomicBool::new(false))
            .unwrap()
            .count(),
        1
    );
}
#[test]
fn directions_never_downgrade() {
    let (_d, p) = pair();
    file(p[0].join("a"), "one", 100);
    file(p[1].join("a"), "two", 200);
    file(p[0].join("b"), "new", 200);
    let stop = AtomicBool::new(false);
    assert_eq!(preview(p.clone(), ToLeft, false, &stop).unwrap().count(), 1);
    let o = run(Op::Sync(preview(p.clone(), ToRight, false, &stop).unwrap()));
    assert_eq!(o.error, None);
    assert_eq!(fs::read(p[1].join("a")).unwrap(), b"two");
    assert_eq!(fs::read(p[1].join("b")).unwrap(), b"new");
    assert_eq!(fs::read(p[0].join("a")).unwrap(), b"one");
}
#[test]
fn nested_roots_and_cancel() {
    let (dir, p) = pair();
    assert!(preview(
        [dir.path().into(), p[0].clone()],
        Both,
        false,
        &AtomicBool::new(false)
    )
    .is_err());
    assert!(preview(p, Both, false, &AtomicBool::new(true)).is_err());
}

#[test]
fn late_target_after_validation_is_not_overwritten() {
    let (_dir, p) = pair();
    file(p[0].join("a"), "source", 200);
    let before = plan(&p);
    let target = p[1].join("a");
    let out = jobs::run(Op::Sync(before), &AtomicBool::new(false), &mut |_| {
        if !target.exists() {
            fs::write(&target, "late").unwrap();
        }
    });
    assert!(out.error.is_some() && out.undo.is_none());
    assert_eq!(fs::read(target).unwrap(), b"late");
}

#[test]
fn cancel_before_first_write() {
    let (_dir, p) = pair();
    file(p[0].join("a"), "source", 200);
    let stop = AtomicBool::new(false);
    let out = jobs::run(Op::Sync(plan(&p)), &stop, &mut |_| {
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    assert!(out.error.is_some() && out.undo.is_none());
    assert!(!p[1].join("a").exists());
}
