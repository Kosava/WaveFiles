//! Job-level undo. A name alone does not identify a file.
use super::*;
use std::collections::HashSet;
use std::ffi::OsString;

#[derive(Clone, Debug)]
pub struct Step {
    pub(super) action: UndoRecord,
    expected: Vec<(PathBuf, Stamp)>,
}
impl Step {
    fn capture(action: UndoRecord) -> OpResult<Self> {
        let mut expected = Vec::new();
        let mut record = |p: &Path| -> OpResult<()> {
            expected.push((p.into(), Stamp::read(p)?));
            Ok(())
        };
        match &action {
            UndoRecord::RemoveCreated(paths) => {
                for p in paths {
                    // Undoing a copy discards the full tree. Check its children too.
                    for e in WalkDir::new(p).follow_root_links(false) {
                        record(e.map_err(|e| e.to_string())?.path())?;
                    }
                }
            }
            UndoRecord::MoveBack(pairs) | UndoRecord::RenameBack(pairs) => {
                for (p, _) in pairs {
                    record(p)?;
                }
            }
            _ => {}
        }
        Ok(Self { action, expected })
    }
    fn apply(&self, ctx: &mut Ctx) -> OpResult<()> {
        for (path, stamp) in &self.expected {
            ctx.check()?;
            let current = Stamp::read(path)?;
            // Only moving a name back can tolerate a ctime-only change.
            // Removing a copy must still match every captured timestamp.
            let valid = match self.action {
                UndoRecord::MoveBack(_) | UndoRecord::RenameBack(_) => {
                    stamp.same_after_rename(&current)
                }
                _ => current == *stamp,
            };
            if !valid {
                return Err(crate::local_format!(
                    "Undo stopped: {} has changed.",
                    "Opoziv je zaustavljen zbog promene stavke „{}“.",
                    path.display()
                ));
            }
        }
        undo(&self.action, ctx)
    }
}

pub(crate) fn trash_ids() -> OpResult<HashSet<OsString>> {
    trash::os_limited::list()
        .map(|items| items.into_iter().map(|i| i.id).collect())
        .map_err(|e| e.to_string())
}

pub(crate) fn protect(
    record: UndoRecord,
    previous: Option<HashSet<OsString>>,
) -> OpResult<UndoRecord> {
    let mut steps = Vec::new();
    let mut actions = Vec::new();
    let mut originals = HashSet::new();
    match record {
        UndoRecord::RemoveCreated(paths) => {
            for p in paths {
                originals.insert(p.clone());
                actions.push(UndoRecord::RemoveCreated(vec![p]));
            }
        }
        UndoRecord::MoveBack(pairs) => {
            for pair in pairs {
                originals.insert(pair.0.clone());
                actions.push(UndoRecord::MoveBack(vec![pair]));
            }
        }
        UndoRecord::RestoreTrashed(paths) => originals.extend(paths),
        other => actions.push(other),
    }
    if let Some(old) = previous {
        for item in trash::os_limited::list().map_err(|e| e.to_string())? {
            if originals.contains(&item.original_path()) && !old.contains(&item.id) {
                steps.push(Step::capture(UndoRecord::TrashItem(item))?);
            }
        }
    }
    for action in actions {
        steps.push(Step::capture(action)?);
    }
    if steps.is_empty() {
        return Err(crate::i18n::text(
            "No matching trash entry; restore manually from Trash",
            "Stavka nije pronađena. Vrati je ručno iz kante.",
        )
        .into());
    }
    Ok(UndoRecord::Checked(steps))
}

pub(crate) fn replay(record: &mut UndoRecord, ctx: &mut Ctx) -> OpResult<()> {
    if let UndoRecord::Checked(steps) = record {
        while let Some(step) = steps.last() {
            ctx.check()?;
            step.apply(ctx)?;
            steps.pop();
        }
        Ok(())
    } else {
        undo(record, ctx)
    }
}
