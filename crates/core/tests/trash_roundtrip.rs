//! Real freedesktop trash round-trip (isolated via XDG_DATA_HOME).
use fm_core::{jobs, Op};
use std::{fs, sync::atomic::AtomicBool};

#[test]
fn trash_then_undo_restores_file() {
    let data = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_DATA_HOME", data.path());
    let work = tempfile::tempdir_in(data.path()).unwrap(); // same filesystem as the trash
    let f = work.path().join("notes.md");
    fs::write(&f, b"hello").unwrap();

    let cancel = AtomicBool::new(false);
    let o = jobs::run(Op::Trash(vec![f.clone()]), &cancel, &mut |_| {});
    assert!(o.error.is_none(), "trash failed: {:?}", o.error);
    assert!(!f.exists());

    let rec = o.undo.expect("trash must yield an undo record");
    let o2 = jobs::run(Op::Undo(rec), &cancel, &mut |_| {});
    assert!(o2.error.is_none(), "undo failed: {:?}", o2.error);
    assert_eq!(fs::read(&f).unwrap(), b"hello");

    let partial = jobs::run(
        Op::Trash(vec![f.clone(), work.path().join("missing")]),
        &cancel,
        &mut |_| {},
    );
    assert!(partial.error.is_some() && !f.exists());
    let restored = jobs::run(Op::Undo(partial.undo.unwrap()), &cancel, &mut |_| {});
    assert!(restored.error.is_none());
    assert_eq!(fs::read(&f).unwrap(), b"hello");

    let dest = work.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let target = dest.join("notes.md");
    fs::write(&target, b"previous").unwrap();
    let replaced = jobs::run(
        Op::Copy {
            srcs: vec![f.clone()],
            dst: dest,
            on_conflict: fm_core::ops::OnConflict::Replace,
        },
        &cancel,
        &mut |_| {},
    );
    assert_eq!(fs::read(&target).unwrap(), b"hello");
    let restored = jobs::run(Op::Undo(replaced.undo.unwrap()), &cancel, &mut |_| {});
    assert!(restored.error.is_none(), "{:?}", restored.error);
    assert_eq!(fs::read(&target).unwrap(), b"previous");
}
