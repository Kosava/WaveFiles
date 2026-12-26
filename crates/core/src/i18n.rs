//! The UI language is independent of the desktop locale and file names.
use std::sync::atomic::{AtomicBool, Ordering};
static SERBIAN: AtomicBool = AtomicBool::new(false);
pub fn set_serbian(value: bool) {
    SERBIAN.store(value, Ordering::Relaxed);
}
pub fn sr() -> bool {
    SERBIAN.load(Ordering::Relaxed)
}
pub fn text(en: &'static str, sr_latn: &'static str) -> &'static str {
    if sr() {
        sr_latn
    } else {
        en
    }
}

/// Both format strings are checked by rustc, and arguments are evaluated once.
#[macro_export]
macro_rules! local_format {
    ($en:literal, $sr:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::sr() {format!($sr $(,$arg)*)} else {format!($en $(,$arg)*)}
    };
}

pub fn items(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=14) => "stavki",
        (1, _) => "stavka",
        (2..=4, _) => "stavke",
        _ => "stavki",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn serbian_count_forms() {
        for (n, s) in [
            (0, "stavki"),
            (1, "stavka"),
            (3, "stavke"),
            (11, "stavki"),
            (14, "stavki"),
            (21, "stavka"),
            (102, "stavke"),
            (112, "stavki"),
        ] {
            assert_eq!(super::items(n), s);
        }
    }
}
