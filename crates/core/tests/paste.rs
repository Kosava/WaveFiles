use fm_core::{jobs, paste::PasteFile, JobOutcome, Op};
use std::{fs, path::Path, sync::atomic::AtomicBool};

fn run(op: Op) -> JobOutcome {
    jobs::run(op, &AtomicBool::new(false), &mut |_| {})
}
fn save(path: &Path, data: PasteFile) -> JobOutcome {
    run(Op::PasteFile {
        path: path.into(),
        data,
    })
}

#[test]
fn text_roundtrip_and_undo() {
    let root = tempfile::tempdir().unwrap();
    std::env::set_var("XDG_DATA_HOME", root.path());
    let text = "Čć Žđ\n\tline 2  \r\n";
    let f = root.path().join("čitaj.txt");
    let outcome = save(&f, PasteFile::text(text.into()).unwrap());
    assert_eq!(outcome.error, None);
    assert_eq!(fs::read_to_string(&f).unwrap(), text);
    assert_eq!(run(Op::Undo(outcome.undo.unwrap())).error, None);
    assert!(!f.exists());
}
#[test]
fn rgba_and_encoded_clipboards_preserve_transparency() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.png");
    let q = d.path().join("b.png");
    let bytes = vec![24u8, 222, 14, 127, 77, 12, 33, 255];
    assert_eq!(
        save(&p, PasteFile::rgba(bytes.clone(), 2, 1).unwrap()).error,
        None
    );
    assert_eq!(
        save(&q, PasteFile::image(fs::read(p).unwrap()).unwrap()).error,
        None
    );
    assert_eq!(image::open(q).unwrap().to_rgba8().into_raw(), bytes);
}
#[test]
fn never_overwrite_even_at_commit() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("note.txt");
    let data = PasteFile::text("incoming".into()).unwrap();
    fs::write(&path, "old").unwrap();
    assert_eq!(
        fm_core::ops::unique_dest(d.path(), "note.txt".as_ref()),
        d.path().join("note (copy).txt")
    );
    let o = save(&path, data.clone());
    assert!(o.error.is_some() && o.undo.is_none());
    let link = d.path().join("link.txt");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(save(&link, data).error.is_some());
    assert_eq!(fs::read_to_string(path).unwrap(), "old");
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
}
#[test]
fn reject_bad_input_and_enforce_extension() {
    assert!(PasteFile::image(b"not an image".to_vec()).is_err());
    assert!(PasteFile::rgba(vec![0], 1, 1).is_err());
    assert!(PasteFile::text("a\0b".into()).is_err());
    let data = PasteFile::text("1".into()).unwrap();
    for bad in ["", "..", "../escape", "a/b", "a\nb"] {
        assert!(data.filename(bad).is_err());
    }
    assert_eq!(data.filename("proba").unwrap(), "proba.txt");
    assert_eq!(data.filename("a.TXT").unwrap(), "a.TXT");
    assert!(data.suggested().ends_with(".txt"));
}
#[test]
fn undo_refuses_edited_text() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("note.txt");
    let o = save(&path, PasteFile::text("a".into()).unwrap());
    fs::write(&path, "edited").unwrap();
    assert!(run(Op::Undo(o.undo.unwrap())).error.is_some());
    assert_eq!(fs::read_to_string(path).unwrap(), "edited");
}
