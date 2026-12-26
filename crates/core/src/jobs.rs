//! Runs one file operation on its own thread and streams progress back.

use crate::ops::{self, Ctx, OnConflict, OpResult, Progress, UndoRecord};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread,
};

static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub enum Op {
    Sync(ops::sync::Plan),
    Copy {
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        on_conflict: OnConflict,
    },
    Move {
        srcs: Vec<PathBuf>,
        dst: PathBuf,
        on_conflict: OnConflict,
    },
    /// to freedesktop trash (undoable)
    Trash(Vec<PathBuf>),
    /// permanent, not undoable
    Delete(Vec<PathBuf>),
    Mkdir(PathBuf),
    PasteFile {
        path: PathBuf,
        data: crate::paste::PasteFile,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    /// several renames at once (planned and checked by `batchrename::plan`)
    BatchRename(Vec<(PathBuf, PathBuf)>),
    Undo(UndoRecord),
}

#[derive(Debug)]
pub enum JobEvent {
    Progress(u64, Progress),
    Finished(u64, JobOutcome),
}

#[derive(Debug)]
pub struct JobOutcome {
    pub summary: String,
    pub error: Option<String>,
    /// push on the undo stack (never set for `Op::Undo`)
    pub undo: Option<UndoRecord>,
    pub was_undo: bool,
    pub completed_moves: std::collections::HashSet<PathBuf>,
    /// directories whose listing is now stale
    pub dirs: Vec<PathBuf>,
}

#[derive(Default)]
pub(crate) struct Pause {
    paused: std::sync::Mutex<bool>,
    ready: std::sync::Condvar,
}
impl Pause {
    fn set(&self, value: bool) {
        *self.paused.lock().unwrap() = value;
        if !value {
            self.ready.notify_all();
        }
    }
    pub(crate) fn wait(&self, cancel: &AtomicBool) {
        let mut paused = self.paused.lock().unwrap();
        while *paused && !cancel.load(Ordering::Relaxed) {
            paused = self.ready.wait(paused).unwrap();
        }
    }
}

pub struct JobHandle {
    pause: Arc<Pause>,
    pub id: u64,
    cancel: Arc<AtomicBool>,
}

impl JobHandle {
    pub fn set_paused(&self, paused: bool) {
        self.pause.set(paused);
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.pause.set(false);
    }
}

fn fs_missing(p: &std::path::Path) -> bool {
    std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn parents(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect()
}

pub fn spawn(op: Op, sink: impl Fn(JobEvent) + Send + 'static) -> JobHandle {
    let id = NEXT_JOB.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let pause = Arc::new(Pause::default());
    let gate = pause.clone();
    thread::Builder::new()
        .name("fm-job".into())
        .spawn(move || {
            let report = match crate::recovery::Report::start(&op) {
                Ok(r) => r,
                Err(e) => {
                    sink(JobEvent::Finished(
                        id,
                        outcome(
                            String::new(),
                            Err(crate::local_format!(
                                "Cannot save transfer report: {e}",
                                "Ne mogu da sačuvam izveštaj o prenosu — {e}"
                            )),
                            None,
                            vec![],
                        ),
                    ));
                    return;
                }
            };
            let mut outcome = run_controlled(op, &flag, Some(&gate), &mut |p: &Progress| {
                sink(JobEvent::Progress(id, p.clone()))
            });
            if let Some(r) = report {
                if let Err(e) = r.finish() {
                    outcome.error = Some(crate::local_format!(
                        "{} — could not clear transfer report: {e}",
                        "{} — ne mogu da uklonim izveštaj o prenosu — {e}",
                        outcome.error.as_deref().unwrap_or(&outcome.summary)
                    ));
                }
            }
            sink(JobEvent::Finished(id, outcome));
        })
        .expect("spawn job thread");
    JobHandle { id, cancel, pause }
}

fn outcome(
    summary: String,
    res: OpResult<()>,
    undo: Option<UndoRecord>,
    dirs: Vec<PathBuf>,
) -> JobOutcome {
    JobOutcome {
        summary,
        error: res.err(),
        undo,
        was_undo: false,
        completed_moves: Default::default(),
        dirs,
    }
}

/// Synchronous driver, public so it can be tested without threads.
pub fn run(op: Op, cancel: &AtomicBool, on_progress: &mut dyn FnMut(&Progress)) -> JobOutcome {
    run_controlled(op, cancel, None, on_progress)
}
fn run_controlled(
    op: Op,
    cancel: &AtomicBool,
    pause: Option<&Pause>,
    on_progress: &mut dyn FnMut(&Progress),
) -> JobOutcome {
    let mut ctx = Ctx::new(cancel, on_progress);
    ctx.pause = pause;
    let track_trash = matches!(&op, Op::Sync(p) if p.replaces())
        || matches!(
            &op,
            Op::Trash(_)
                | Op::Move {
                    on_conflict: OnConflict::Replace,
                    ..
                }
                | Op::Copy {
                    on_conflict: OnConflict::Replace,
                    ..
                }
        );
    let previous = if track_trash {
        match ops::history::trash_ids() {
            Ok(ids) => Some(ids),
            Err(e) => return outcome(String::new(), Err(e), None, vec![]),
        }
    } else {
        None
    };
    let mut result = match op {
        Op::Sync(plan) => {
            let mut created = Vec::new();
            let res = plan.apply(&mut ctx, &mut created);
            let undo = (!created.is_empty()).then_some(UndoRecord::RemoveCreated(created));
            let n = plan.count();
            outcome(
                crate::local_format!("Applied {n} changes", "Primenjeno promena — {n}"),
                res,
                undo,
                plan.roots().to_vec(),
            )
        }
        Op::Copy {
            srcs,
            dst,
            on_conflict,
        } => {
            let mut created = vec![];
            let res = ops::copy_items(&mut ctx, &srcs, &dst, &mut created, on_conflict);
            let undo = (!created.is_empty()).then(|| UndoRecord::RemoveCreated(created.clone()));
            let mut dirs = parents(&srcs);
            dirs.push(dst);
            outcome(
                crate::local_format!("Copied {} item(s)", "Kopirano stavki — {}", created.len()),
                res,
                undo,
                dirs,
            )
        }
        Op::Move {
            srcs,
            dst,
            on_conflict,
        } => {
            let mut moved = vec![];
            let res = ops::move_items(&mut ctx, &srcs, &dst, &mut moved, on_conflict);
            let completed_moves = srcs.iter().filter(|p| fs_missing(p)).cloned().collect();
            let n = moved.len();
            let undo = (!moved.is_empty()).then(|| {
                UndoRecord::MoveBack(moved.into_iter().map(|(from, to)| (to, from)).collect())
            });
            let mut dirs = parents(&srcs);
            dirs.push(dst);
            let mut out = outcome(
                crate::local_format!("Moved {n} item(s)", "Premešteno stavki — {n}"),
                res,
                undo,
                dirs,
            );
            out.completed_moves = completed_moves;
            out
        }
        Op::Trash(paths) => {
            ctx.p.items_total = paths.len();
            ctx.emit(true);
            let mut done = Vec::new();
            let res = paths.iter().try_for_each(|p| {
                ctx.check()?;
                ops::trash_items(std::slice::from_ref(p))?;
                done.push(p.clone());
                ctx.p.items_done = done.len();
                ctx.emit(false);
                Ok(())
            });
            let n = done.len();
            let undo = (!done.is_empty()).then_some(UndoRecord::RestoreTrashed(done));
            outcome(
                crate::local_format!("Moved {n} item(s) to trash", "Premešteno u kantu — {n}"),
                res,
                undo,
                parents(&paths),
            )
        }
        Op::Delete(paths) => {
            ctx.p.items_total = paths.len();
            let mut res = Ok(());
            let mut n = 0;
            for p in &paths {
                if let Err(e) = ctx
                    .check()
                    .and_then(|_| ops::remove_all(p).map_err(|e| format!("{}: {e}", p.display())))
                {
                    res = Err(e);
                    break;
                }
                n += 1;
                ctx.p.items_done = n;
                ctx.p.label = p
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ctx.emit(false);
            }
            outcome(
                crate::local_format!(
                    "Permanently deleted {n} item(s)",
                    "Trajno obrisano stavki — {n}"
                ),
                res,
                None,
                parents(&paths),
            )
        }
        Op::PasteFile { path, data } => {
            let result = data.save(&path, &ctx);
            let undo = result
                .is_ok()
                .then(|| UndoRecord::RemoveCreated(vec![path.clone()]));
            outcome(
                crate::local_format!(
                    "Saved {}",
                    "Sačuvano — {}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                result,
                undo,
                parents(&[path]),
            )
        }
        Op::Mkdir(path) => {
            let res = ops::mkdir(&path);
            let undo = res
                .is_ok()
                .then(|| UndoRecord::RemoveCreated(vec![path.clone()]));
            outcome(
                crate::local_format!(
                    "Created folder '{}'",
                    "Napravljen folder „{}“",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
                res,
                undo,
                parents(&[path]),
            )
        }
        Op::BatchRename(pairs) => {
            let n = pairs.len();
            let dirs = parents(&pairs.iter().map(|p| p.0.clone()).collect::<Vec<_>>());
            match crate::batchrename::apply(&pairs) {
                Ok(done) => outcome(
                    crate::local_format!("Renamed {n} item(s)", "Preimenovano stavki — {n}"),
                    Ok(()),
                    Some(UndoRecord::RenameBack(
                        done.into_iter().map(|(f, t)| (t, f)).collect(),
                    )),
                    dirs,
                ),
                Err(e) => outcome(String::new(), Err(e), None, dirs),
            }
        }
        Op::Rename { from, to } => {
            let res = ops::rename(&from, &to);
            let undo = res
                .is_ok()
                .then(|| UndoRecord::MoveBack(vec![(to.clone(), from.clone())]));
            outcome(
                crate::local_format!(
                    "Renamed to '{}'",
                    "Preimenovano u „{}“",
                    to.file_name().unwrap_or_default().to_string_lossy()
                ),
                res,
                undo,
                parents(&[from, to]),
            )
        }
        Op::Undo(mut rec) => {
            let dirs = rec.touched_dirs();
            let label = rec.describe();
            let res = ops::history::replay(&mut rec, &mut ctx);
            let retry = res.is_err().then_some(rec);
            let mut o = outcome(
                crate::local_format!("Undone: {label}", "Opozvano — {label}"),
                res,
                retry,
                dirs,
            );
            o.was_undo = true;
            o
        }
    };
    if !result.was_undo {
        if let Some(record) = result.undo.take() {
            match ops::history::protect(record, previous) {
                Ok(checked) => result.undo = Some(checked),
                Err(e) => {
                    result.error = Some(crate::local_format!(
                        "{}; Undo unavailable: {e}",
                        "{} — opoziv nije moguć — {e}",
                        result.error.unwrap_or_else(|| result.summary.clone())
                    ))
                }
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn copy_job_yields_undo_and_dirs() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), b"x").unwrap();
        fs::create_dir(d.path().join("o")).unwrap();
        let cancel = AtomicBool::new(false);
        let o = run(
            Op::Copy {
                srcs: vec![d.path().join("a")],
                dst: d.path().join("o"),
                on_conflict: OnConflict::KeepBoth,
            },
            &cancel,
            &mut |_| {},
        );
        assert!(o.error.is_none(), "{:?}", o.error);
        assert!(matches!(o.undo, Some(UndoRecord::Checked(_))));
        assert!(o.dirs.contains(&d.path().join("o")));
    }

    #[test]
    fn failed_move_reports_error_without_undo() {
        let d = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let o = run(
            Op::Move {
                srcs: vec![d.path().join("missing")],
                dst: d.path().to_path_buf(),
                on_conflict: OnConflict::KeepBoth,
            },
            &cancel,
            &mut |_| {},
        );
        assert!(o.error.is_some() && o.undo.is_none());
    }

    #[test]
    fn rename_job() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), b"x").unwrap();
        let cancel = AtomicBool::new(false);
        let o = run(
            Op::Rename {
                from: d.path().join("a"),
                to: d.path().join("b"),
            },
            &cancel,
            &mut |_| {},
        );
        assert!(o.error.is_none() && d.path().join("b").exists());
        let rec = o.undo.unwrap();
        let o2 = run(Op::Undo(rec), &cancel, &mut |_| {});
        assert!(o2.error.is_none() && o2.was_undo && d.path().join("a").exists());
    }
}

#[cfg(test)]
mod pause_tests {
    use super::*;
    #[test]
    fn paused_job_resumes_or_cancels_at_checkpoint() {
        use std::time::Duration;
        for cancel in [false, true] {
            let handle = JobHandle {
                id: 1,
                pause: Arc::default(),
                cancel: Arc::default(),
            };
            handle.set_paused(true);
            let (tx, rx) = std::sync::mpsc::channel();
            let gate = handle.pause.clone();
            let flag = handle.cancel.clone();
            let worker = thread::spawn(move || {
                let mut sink = |_: &Progress| {};
                let mut ctx = Ctx::new(&flag, &mut sink);
                ctx.pause = Some(&gate);
                tx.send(ctx.check()).unwrap();
            });
            assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
            if cancel {
                handle.cancel()
            } else {
                handle.set_paused(false)
            }
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(3)).unwrap().is_err(),
                cancel
            );
            worker.join().unwrap();
        }
    }
}
#[cfg(test)]
mod audit {
    use super::*;
    use std::fs;
    fn run1(op: Op) -> JobOutcome {
        run(op, &AtomicBool::new(false), &mut |_| {})
    }
    #[test]
    fn double_rename() {
        let root = tempfile::tempdir().unwrap();
        let p = |s: &str| root.path().join(s);
        fs::write(p("a"), "data").unwrap();
        let rename = |a, b| {
            run1(Op::Rename {
                from: p(a),
                to: p(b),
            })
            .undo
            .unwrap()
        };
        let first = rename("a", "b");
        std::thread::sleep(std::time::Duration::from_millis(30));
        let second = rename("b", "c");
        assert!(run1(Op::Undo(second)).error.is_none());
        assert_eq!(run1(Op::Undo(first)).error, None);
    }
    #[test]
    fn undo_rename_refuses_modified_file() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::write(&a, b"test").unwrap();
        let record = run1(Op::Rename {
            from: a.clone(),
            to: b.clone(),
        })
        .undo
        .unwrap();
        fs::write(&b, b"new contents").unwrap();
        assert!(run1(Op::Undo(record)).error.is_some());
        assert!(!a.exists());
        assert_eq!(fs::read(b).unwrap(), b"new contents");
    }
    #[test]
    fn incomplete_folder() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("folder");
        fs::create_dir(&src).unwrap();
        let dst = root.path().join("dst");
        fs::create_dir(&dst).unwrap();
        assert!(std::process::Command::new("mkfifo")
            .arg(src.join("pipe"))
            .status()
            .unwrap()
            .success());
        let out = run1(Op::Copy {
            srcs: vec![src],
            dst: dst.clone(),
            on_conflict: OnConflict::KeepBoth,
        });
        assert!(out.error.is_some());
        assert_eq!(fs::read_dir(dst).unwrap().count(), 0);
        assert!(root.path().join("folder/pipe").exists());
    }
}
