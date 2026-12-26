use crate::entry::FileEntry;
use rayon::prelude::*;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Kind,
}

impl SortKey {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => SortKey::Size,
            2 => SortKey::Modified,
            3 => SortKey::Kind,
            _ => SortKey::Name,
        }
    }
    pub fn index(self) -> i32 {
        match self {
            SortKey::Name => 0,
            SortKey::Size => 1,
            SortKey::Modified => 2,
            SortKey::Kind => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    pub key: SortKey,
    pub ascending: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        SortSpec {
            key: SortKey::Name,
            ascending: true,
        }
    }
}

/// Natural ("file2" < "file10") comparison on already lower-cased names.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn trim_zeros(s: &[u8]) -> &[u8] {
        let n = s.iter().take_while(|&&c| c == b'0').count();
        &s[n..]
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let si = i;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let (na, nb) = (trim_zeros(&a[si..i]), trim_zeros(&b[sj..j]));
            match na.len().cmp(&nb.len()).then_with(|| na.cmp(nb)) {
                Ordering::Equal => {}
                o => return o,
            }
        } else {
            if a[i] != b[j] {
                return a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

fn cmp_entries(a: &FileEntry, b: &FileEntry, spec: SortSpec) -> Ordering {
    // folders always first, regardless of direction
    match (a.is_dir(), b.is_dir()) {
        (true, false) => return Ordering::Less,
        (false, true) => return Ordering::Greater,
        _ => {}
    }
    let mut o = match spec.key {
        SortKey::Name => natural_cmp(&a.name_lower, &b.name_lower),
        SortKey::Size => a.size.cmp(&b.size),
        SortKey::Modified => a.modified.cmp(&b.modified),
        SortKey::Kind => a.extension().cmp(&b.extension()),
    };
    if !spec.ascending {
        o = o.reverse();
    }
    o.then_with(|| natural_cmp(&a.name_lower, &b.name_lower))
        .then_with(|| a.name.cmp(&b.name))
}

/// Sort `view` (indices into `entries`). Parallel above 20k rows.
pub fn sort_view(entries: &[FileEntry], view: &mut [u32], spec: SortSpec) {
    let cmp = |&a: &u32, &b: &u32| cmp_entries(&entries[a as usize], &entries[b as usize], spec);
    if view.len() > 20_000 {
        view.par_sort_unstable_by(cmp);
    } else {
        view.sort_unstable_by(cmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;

    fn e(name: &str, dir: bool, size: u64) -> FileEntry {
        FileEntry {
            name: name.into(),
            name_lower: name.to_lowercase(),
            kind: if dir { EntryKind::Dir } else { EntryKind::File },
            is_symlink: false,
            size,
            modified: Some(size as i64),
            mode: 0o644,
            raw: None,
            created: None,
        }
    }

    #[test]
    fn natural() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file02", "file2"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "b"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ab"), Ordering::Greater);
    }

    #[test]
    fn dirs_first_both_directions() {
        let entries = vec![
            e("b.txt", false, 5),
            e("zdir", true, 0),
            e("a.txt", false, 9),
        ];
        let mut view: Vec<u32> = (0..3).collect();
        sort_view(
            &entries,
            &mut view,
            SortSpec {
                key: SortKey::Name,
                ascending: true,
            },
        );
        assert_eq!(view, vec![1, 2, 0]);
        sort_view(
            &entries,
            &mut view,
            SortSpec {
                key: SortKey::Name,
                ascending: false,
            },
        );
        assert_eq!(view, vec![1, 0, 2]);
        sort_view(
            &entries,
            &mut view,
            SortSpec {
                key: SortKey::Size,
                ascending: false,
            },
        );
        assert_eq!(view, vec![1, 2, 0]);
    }
}
