//! Address-bar completion: the folders that continue what has been typed.
//!
//! `/home/alen/.c` → `.cache`, `.cargo`, `.config` …  Blocking (one `read_dir`): call it from a
//! worker thread, a folder on a network mount can be slow.

use std::path::{Path, PathBuf};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Completion {
    /// everything up to and including the last `/` of the typed text, exactly as typed
    pub dir_text: String,
    /// what was typed after it
    pub prefix: String,
    /// matching sub-folder names, sorted case-insensitively
    pub names: Vec<String>,
}

impl Completion {
    /// The text that selecting `name` produces (always ends with `/`, ready for the next level).
    pub fn apply(&self, name: &str) -> String {
        format!("{}{}/", self.dir_text, name)
    }

    /// Longest text all matches share (case-sensitive), e.g. `.c` + {.cache,.cargo,.config} → `.c`;
    /// `Doc` + {Documents} → `Documents`.
    pub fn common_prefix(&self) -> String {
        let mut it = self.names.iter();
        let Some(first) = it.next() else {
            return String::new();
        };
        let mut len = first.len();
        for n in it {
            len = first
                .chars()
                .zip(n.chars())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len_utf8())
                .sum::<usize>()
                .min(len);
        }
        first[..len].to_owned()
    }
}

const MAX_SCAN: usize = 50_000;
const MAX_NAMES: usize = 500;

/// Folders matching `text`. A relative `text` is resolved against `base`, `~/` against `home`.
/// Hidden folders are offered only when the typed part itself starts with a dot.
pub fn complete(text: &str, base: &Path, home: &Path) -> Completion {
    if text == "~" {
        return Completion::default();
    }
    let (dir_text, prefix) = match text.rfind('/') {
        Some(i) => (&text[..=i], &text[i + 1..]),
        None => ("", text),
    };
    let dir: PathBuf = if let Some(rest) = dir_text.strip_prefix("~/") {
        home.join(rest)
    } else if dir_text.starts_with('/') {
        PathBuf::from(dir_text)
    } else {
        base.join(dir_text)
    };
    let mut out = Completion {
        dir_text: dir_text.to_owned(),
        prefix: prefix.to_owned(),
        names: Vec::new(),
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    let want = prefix.to_lowercase();
    let show_hidden = prefix.starts_with('.');
    for e in rd.flatten().take(MAX_SCAN) {
        let name = e.file_name().to_string_lossy().into_owned();
        if (name.starts_with('.') && !show_hidden) || !name.to_lowercase().starts_with(&want) {
            continue;
        }
        if e.path().is_dir() {
            out.names.push(name);
        }
    }
    out.names.sort_by_key(|n| n.to_lowercase());
    out.names.truncate(MAX_NAMES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for n in [
            ".cache",
            ".cargo",
            ".config",
            "Documents",
            "Downloads",
            "docs-old",
            ".hidden_only",
        ] {
            fs::create_dir(d.path().join(n)).unwrap();
        }
        fs::write(d.path().join("Dfile.txt"), "x").unwrap();
        fs::create_dir(d.path().join("Documents/Work")).unwrap();
        d
    }

    #[test]
    fn dot_prefix_shows_hidden_folders() {
        let d = tree();
        let t = format!("{}/.c", d.path().display());
        let c = complete(&t, Path::new("/"), Path::new("/nonexistent"));
        assert_eq!(c.names, [".cache", ".cargo", ".config"]);
        assert_eq!(c.prefix, ".c");
        assert_eq!(c.common_prefix(), ".c");
        assert_eq!(
            c.apply(".config"),
            format!("{}/.config/", d.path().display())
        );
    }

    #[test]
    fn plain_prefix_hides_dotfolders_files_and_ignores_case() {
        let d = tree();
        let c = complete(
            &format!("{}/d", d.path().display()),
            Path::new("/"),
            Path::new("/x"),
        );
        assert_eq!(c.names, ["docs-old", "Documents", "Downloads"]); // no Dfile.txt, no dot folders
        assert_eq!(c.common_prefix(), "");
        let one = complete(
            &format!("{}/Docu", d.path().display()),
            Path::new("/"),
            Path::new("/x"),
        );
        assert_eq!(one.names, ["Documents"]);
        assert_eq!(one.common_prefix(), "Documents");
    }

    #[test]
    fn trailing_slash_lists_children_tilde_and_relative_work() {
        let d = tree();
        let c = complete(
            &format!("{}/Documents/", d.path().display()),
            Path::new("/"),
            Path::new("/x"),
        );
        assert_eq!(c.names, ["Work"]);
        let home = complete("~/Docu", Path::new("/"), d.path());
        assert_eq!(home.names, ["Documents"]);
        assert_eq!(home.apply("Documents"), "~/Documents/");
        let rel = complete("Docu", d.path(), Path::new("/x"));
        assert_eq!(rel.names, ["Documents"]);
        assert_eq!(rel.apply("Documents"), "Documents/");
        assert!(
            complete("/does/not/exist/x", Path::new("/"), Path::new("/x"))
                .names
                .is_empty()
        );
        assert!(complete("~", Path::new("/"), d.path()).names.is_empty());
    }
}
