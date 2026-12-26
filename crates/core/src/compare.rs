//! A shallow comparison of two loaded listings. Never follow links or open files.
use crate::{EntryKind, FileEntry};
use std::{collections::BTreeMap, ffi::OsStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    LeftOnly,
    RightOnly,
    LeftNewer,
    RightNewer,
    Size,
    Kind,
    Unverified,
}

fn classify(l: &FileEntry, r: &FileEntry) -> Option<Difference> {
    use Difference::*;
    if l.is_symlink != r.is_symlink || l.kind != r.kind {
        return Some(Kind);
    }
    if l.is_symlink || l.kind == EntryKind::Other {
        return Some(Unverified);
    }
    if l.is_dir() {
        return None;
    }
    match (l.modified, r.modified) {
        (Some(a), Some(b)) if a > b => Some(LeftNewer),
        (Some(a), Some(b)) if a < b => Some(RightNewer),
        _ if l.size != r.size => Some(Size),
        (Some(_), Some(_)) => None,
        _ => Some(Unverified),
    }
}

pub fn differences<'a>(
    left: &'a [FileEntry],
    right: &'a [FileEntry],
    hidden: bool,
) -> Vec<(Difference, &'a str)> {
    let mut pairs: BTreeMap<&OsStr, [Option<&FileEntry>; 2]> = BTreeMap::new();
    for (side, entries) in [left, right].into_iter().enumerate() {
        for e in entries {
            if hidden || !e.is_hidden() {
                pairs.entry(e.os_name()).or_default()[side] = Some(e);
            }
        }
    }
    pairs
        .into_values()
        .filter_map(|pair| match pair {
            [Some(l), Some(r)] => classify(l, r).map(|d| (d, l.name.as_str())),
            [Some(l), None] => Some((Difference::LeftOnly, l.name.as_str())),
            [None, Some(r)] => Some((Difference::RightOnly, r.name.as_str())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Difference::*, *};
    fn file(name: &str) -> FileEntry {
        let mut e = FileEntry::from_path(std::path::Path::new("Cargo.toml")).unwrap();
        e.set_name(OsStr::new(name));
        e.modified = Some(10);
        e
    }
    #[test]
    fn names_and_hidden() {
        let l = [file("A"), file(".x"), file("same")];
        let r = [file("same"), file("a")];
        assert_eq!(
            differences(&l, &r, false),
            [(LeftOnly, "A"), (RightOnly, "a")]
        );
        assert_eq!(differences(&l, &r, true).len(), 3);
    }
    #[test]
    fn direction_and_size() {
        let a = file("a");
        let mut b = a.clone();
        b.size += 1;
        assert_eq!(classify(&a, &b), Some(Size));
        b.modified = Some(20);
        assert_eq!(classify(&a, &b), Some(RightNewer));
        assert_eq!(classify(&b, &a), Some(LeftNewer));
        b.modified = None;
        b.size = a.size;
        assert_eq!(classify(&a, &b), Some(Unverified));
    }
    #[test]
    fn folders_and_links() {
        let a = file("a");
        let mut b = a.clone();
        b.kind = EntryKind::Dir;
        assert_eq!(classify(&a, &b), Some(Kind));
        assert_eq!(classify(&b, &b), None);
        b.is_symlink = true;
        assert_eq!(classify(&b, &b), Some(Unverified));
    }
}
