//! Stop a disposable child at the first transfer progress event, before the first write.
use fm_core::{jobs, ops::OnConflict, JobEvent, Op};
use std::{fs, process::Command, time::Duration};
#[test]
fn interrupted_worker_leaves_report() {
    if std::env::var_os("SC_TEST_TRANSFER_CHILD").is_some() {
        let root = std::env::current_dir().unwrap();
        let _job = jobs::spawn(
            Op::Copy {
                srcs: vec![root.join("original")],
                dst: root.join("dest"),
                on_conflict: OnConflict::KeepBoth,
            },
            |ev| {
                if matches!(ev, JobEvent::Progress(..)) {
                    std::process::exit(73);
                }
            },
        );
        std::thread::sleep(Duration::from_secs(5));
        panic!("no progress received");
    }
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    fs::create_dir(root.join("dest")).unwrap();
    fs::write(root.join("original"), b"untouched").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "interrupted_worker_leaves_report"])
        .current_dir(root)
        .env("SC_TEST_TRANSFER_CHILD", "1")
        .env("XDG_STATE_HOME", root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(73));
    let report = fs::read_dir(root.join("slintcommander/transfers"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let text = fs::read_to_string(report).unwrap();
    assert!(text.contains("original") && text.contains("dest"));
    assert_eq!(fs::read(root.join("original")).unwrap(), b"untouched");
}
