//! Rename many items at once (F2 with several selected), like Total Commander's Multi-Rename.
//!
//! The new name comes from a pattern with these fields:
//!   `[N]` the old name without its extension · `[E]` the extension (without the dot)
//!   `[C]` a counter (start and width are settings) · `[P]` the name of the parent folder
//! then an optional find → replace on the result. `[N].[E]` (the default) keeps the name;
//! for a file without an extension `.[E]` simply disappears.
//!
//! Applying it is done in two steps (everything to a temporary name first), so swaps such as
//! `a → b` and `b → a` work. Before anything is touched the plan is checked: no empty or
//! invalid names, no two items getting the same name, no clash with an item that is not
//! being renamed.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rules {
    pub pattern: String,
    pub find: String,
    pub replace: String,
    pub start: u64,
    pub digits: usize,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            pattern: "[N].[E]".into(),
            find: String::new(),
            replace: String::new(),
            start: 1,
            digits: 1,
        }
    }
}

fn split_ext(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    let n = crate::fmt::stem_len(name, false);
    if n < name.len() {
        (&name[..n], &name[n + 1..])
    } else {
        (name, "")
    }
}

/// New name for the `i`-th item.
pub fn new_name(rules: &Rules, path: &Path, i: usize, is_dir: bool) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = split_ext(&name, is_dir);
    let parent = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let counter = format!(
        "{:0width$}",
        rules.start + i as u64,
        width = rules.digits.clamp(1, 9)
    );
    let mut pat = rules.pattern.clone();
    if ext.is_empty() {
        pat = pat.replace(".[E]", "").replace("[E]", "");
    }
    let mut out = pat
        .replace("[N]", stem)
        .replace("[E]", ext)
        .replace("[C]", &counter)
        .replace("[P]", &parent);
    if !rules.find.is_empty() {
        out = out.replace(&rules.find, &rules.replace);
    }
    out.trim().to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub from: PathBuf,
    pub to: PathBuf,
    /// why this one cannot be renamed (the whole plan is refused then)
    pub problem: Option<String>,
}

/// The renames `rules` would do, each checked. Unchanged names are left out.
pub fn plan(rules: &Rules, paths: &[PathBuf]) -> Vec<Planned> {
    let moving: HashSet<&Path> = paths.iter().map(|p| p.as_path()).collect();
    let mut out: Vec<Planned> = Vec::new();
    let mut taken: HashSet<PathBuf> = HashSet::new();
    for (i, p) in paths.iter().enumerate() {
        let is_dir = p.is_dir();
        let name = new_name(rules, p, i, is_dir);
        let to = p.with_file_name(&name);
        if to == *p {
            continue;
        }
        let problem = if name.is_empty() || name == "." || name == ".." {
            Some(crate::i18n::text("empty name", "prazan naziv").to_owned())
        } else if name.contains('/') || name.contains('\0') {
            Some(
                crate::i18n::text("a name cannot contain /", "naziv ne može da sadrži /")
                    .to_owned(),
            )
        } else if name.len() > 255 {
            Some(crate::i18n::text("name too long", "predugačak naziv").to_owned())
        } else if !taken.insert(to.clone()) {
            Some(
                crate::i18n::text(
                    "two items would get this name",
                    "dve stavke bi dobile isti naziv",
                )
                .to_owned(),
            )
        } else if fs::symlink_metadata(&to).is_ok() && !moving.contains(to.as_path()) {
            Some(
                crate::i18n::text(
                    "a file with this name already exists",
                    "fajl sa ovim nazivom već postoji",
                )
                .to_owned(),
            )
        } else {
            None
        };
        out.push(Planned {
            from: p.clone(),
            to,
            problem,
        });
    }
    out
}

/// Do the renames (all checked by `plan`, problems refused). Returns the done `(from, to)` pairs
/// for undo. On a failure halfway everything is put back as it was. No step can overwrite
/// anything: every rename refuses an existing target (`RENAME_NOREPLACE`).
pub fn apply(pairs: &[(PathBuf, PathBuf)]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    use crate::ops::rename_noreplace as mv;
    let pid = std::process::id();
    // where each item waits between the two steps
    let temps: Vec<PathBuf> = pairs
        .iter()
        .enumerate()
        .map(|(n, (from, _))| from.with_file_name(format!(".slintcommander-rename-{pid}-{n}")))
        .collect();

    // Put back items 0..moved (now at their temporary name) and items 0..finished (at their
    // final name). Two steps again: finals → temps first, then temps → old names; so a
    // final name that is someone's old name is free before that one comes back.
    let restore = |finished: usize, moved: usize| -> Vec<String> {
        let mut stuck = Vec::new();
        for k in (0..finished).rev() {
            if let Err(e) = mv(&pairs[k].1, &temps[k]) {
                stuck.push(format!("{}: {e}", pairs[k].1.display()));
            }
        }
        for k in (0..moved).rev() {
            if let Err(e) = mv(&temps[k], &pairs[k].0) {
                stuck.push(format!(
                    "{} (left as {}): {e}",
                    pairs[k].0.display(),
                    temps[k].display()
                ));
            }
        }
        stuck
    };
    let fail = |msg: String, finished: usize, moved: usize| -> String {
        let stuck = restore(finished, moved);
        if stuck.is_empty() {
            crate::local_format!(
                "{msg} — nothing was renamed",
                "{msg} — ništa nije preimenovano"
            )
        } else {
            format!(
                "{msg}\nCould not put everything back:\n{}",
                stuck.join("\n")
            )
        }
    };

    // step 1: every item to its temporary name
    for (n, (from, _)) in pairs.iter().enumerate() {
        if let Err(e) = mv(from, &temps[n]) {
            return Err(fail(format!("{}: {e}", from.display()), 0, n));
        }
    }
    // step 2: temporary → final name
    for (n, (_, to)) in pairs.iter().enumerate() {
        if let Err(e) = mv(&temps[n], to) {
            let why = if e.kind() == std::io::ErrorKind::AlreadyExists {
                crate::local_format!("{} already exists", "{} već postoji", to.display())
            } else {
                format!("{}: {e}", to.display())
            };
            return Err(fail(why, n, pairs.len()));
        }
    }
    Ok(pairs.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_pattern() {
        let r = Rules {
            pattern: "Odmor [C] - [N].[E]".into(),
            start: 1,
            digits: 3,
            ..Default::default()
        };
        assert_eq!(
            new_name(&r, Path::new("/p/IMG_0042.JPG"), 4, false),
            "Odmor 005 - IMG_0042.JPG"
        );
        assert_eq!(
            new_name(&r, Path::new("/p/README"), 0, false),
            "Odmor 001 - README"
        );
        assert_eq!(
            new_name(&r, Path::new("/p/arhiva.tar.gz"), 0, false),
            "Odmor 001 - arhiva.tar.gz"
        );
        let f = Rules {
            find: "_".into(),
            replace: " ".into(),
            ..Default::default()
        };
        assert_eq!(
            new_name(&f, Path::new("/p/moja_slika_1.png"), 0, false),
            "moja slika 1.png"
        );
        let p = Rules {
            pattern: "[P] [C]".into(),
            ..Default::default()
        };
        assert_eq!(
            new_name(&p, Path::new("/x/More 2026/a.jpg"), 1, false),
            "More 2026 2"
        );
        assert_eq!(
            new_name(&Rules::default(), Path::new("/x/v1.2"), 0, true),
            "v1.2"
        );
    }

    #[test]
    fn plan_checks_and_swap_applies() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        for (n, c) in [
            ("a.txt", "A"),
            ("b.txt", "B"),
            ("c.txt", "C"),
            ("keep.txt", "K"),
        ] {
            fs::write(p(n), c).unwrap();
        }
        // clash with an item that is not renamed
        let clash = Rules {
            pattern: "keep.[E]".into(),
            ..Default::default()
        };
        let pl = plan(&clash, &[p("a.txt")]);
        assert!(pl[0].problem.as_deref().unwrap().contains("exists"));
        // two items to the same name
        let same = Rules {
            pattern: "x.[E]".into(),
            ..Default::default()
        };
        assert!(plan(&same, &[p("a.txt"), p("b.txt")])[1].problem.is_some());
        // invalid
        let bad = Rules {
            pattern: "a/b".into(),
            ..Default::default()
        };
        assert!(plan(&bad, &[p("a.txt")])[0].problem.is_some());
        // a swap a ↔ b through the two steps
        let pairs = vec![(p("a.txt"), p("b.txt")), (p("b.txt"), p("a.txt"))];
        let done = apply(&pairs).unwrap();
        assert_eq!(fs::read_to_string(p("a.txt")).unwrap(), "B");
        assert_eq!(fs::read_to_string(p("b.txt")).unwrap(), "A");
        // and back (what undo does)
        let back: Vec<_> = done.into_iter().map(|(f, t)| (t, f)).collect();
        apply(&back).unwrap();
        assert_eq!(fs::read_to_string(p("a.txt")).unwrap(), "A");
        // a counter rename
        let r = Rules {
            pattern: "doc [C].[E]".into(),
            digits: 2,
            ..Default::default()
        };
        let pl = plan(&r, &[p("a.txt"), p("b.txt"), p("c.txt")]);
        assert!(pl.iter().all(|x| x.problem.is_none()));
        apply(&pl.into_iter().map(|x| (x.from, x.to)).collect::<Vec<_>>()).unwrap();
        assert_eq!(fs::read_to_string(p("doc 03.txt")).unwrap(), "C");
        assert!(!p("a.txt").exists());
        // nothing left behind
        assert!(fs::read_dir(d.path()).unwrap().flatten().all(|e| !e
            .file_name()
            .to_string_lossy()
            .starts_with(".slintcommander")));
    }
}

#[cfg(test)]
mod rollback_tests {
    use super::*;

    /// A chain a→b, b→c, c→d where d is taken: the failure must leave a, b, c exactly as before.
    #[test]
    fn failed_chain_rename_loses_nothing() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        for (n, c) in [("a", "A"), ("b", "B"), ("c", "C"), ("d", "D")] {
            fs::write(p(n), c).unwrap();
        }
        let pairs = vec![(p("a"), p("b")), (p("b"), p("c")), (p("c"), p("d"))];
        assert!(apply(&pairs).is_err());
        for (n, c) in [("a", "A"), ("b", "B"), ("c", "C"), ("d", "D")] {
            assert_eq!(fs::read_to_string(p(n)).unwrap(), c, "{n} changed");
        }
        assert_eq!(
            fs::read_dir(d.path()).unwrap().count(),
            4,
            "temporary files left behind"
        );
    }
}
