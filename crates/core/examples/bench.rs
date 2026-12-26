//! Rough speed check of the core on big folders (the UI on top adds drawing only for the
//! visible rows). Run with:
//!     HOME=/tmp/benchhome cargo run --release -p fm-core --example bench -- /tmp/benchhome/big
//! The folder is made (100,000 empty files) if it does not exist. The trash part makes and
//! trashes a folder of 20,000 files and 2,000 loose files under $HOME, then empties the trash.
use fm_core::{loader::LoadEvent, sort::SortKey, tab::Tab};
use std::{path::PathBuf, sync::mpsc, time::Instant};

fn rss_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|k| k.parse::<f64>().ok())
        .map_or(0.0, |k| k / 1024.0)
}

fn make_files(dir: &std::path::Path, n: usize) {
    std::fs::create_dir_all(dir).unwrap();
    for i in 0..n {
        std::fs::File::create(dir.join(format!("f{i:06}.txt"))).unwrap();
    }
}

fn ms(t: Instant) -> String {
    format!("{:.0} ms", t.elapsed().as_secs_f64() * 1000.0)
}

fn main() {
    let big = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "/tmp/benchhome/big".into()),
    );
    if !big.join("f099999.txt").exists() && !big.join("f99999.txt").exists() {
        make_files(&big, 100_000);
    }
    let before = rss_mb();

    // ── open the folder: list + sort + view, as a tab does ──
    let mut best = f64::MAX;
    let mut tab = Tab::new(big.clone());
    for round in 0..3 {
        tab = Tab::new(big.clone());
        let (tx, rx) = mpsc::channel();
        let t = Instant::now();
        tab.begin_load(move |_, ev| {
            let _ = tx.send(ev);
        });
        while let Ok(ev) = rx.recv() {
            let done = matches!(ev, LoadEvent::Done { .. } | LoadEvent::Failed { .. });
            tab.apply(ev);
            if done {
                break;
            }
        }
        let e = t.elapsed().as_secs_f64() * 1000.0;
        println!(
            "open {} items, round {}: {:.0} ms",
            tab.item_count(),
            round + 1,
            e
        );
        best = best.min(e);
    }
    println!(
        "open: best {best:.0} ms, memory +{:.0} MB",
        rss_mb() - before
    );

    let t = Instant::now();
    tab.toggle_sort(SortKey::Modified);
    println!("sort by date: {}", ms(t));
    let t = Instant::now();
    tab.toggle_sort(SortKey::Name);
    println!("sort by name: {}", ms(t));
    let t = Instant::now();
    tab.set_filter("f0999");
    println!("filter (\"f0999\" → {} items): {}", tab.item_count(), ms(t));
    tab.set_filter("");
    let t = Instant::now();
    tab.select_all();
    let (n, _) = tab.selection_summary();
    println!("select all ({n}) + summary: {}", ms(t));

    // ── trash ──
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let folder = home.join("trash-bench/folder20k");
    make_files(&folder, 20_000);
    let t = Instant::now();
    fm_core::ops::trash_items(&[folder]).unwrap();
    println!("trash a folder of 20,000 files: {}", ms(t));

    let loose = home.join("trash-bench/loose");
    make_files(&loose, 2_000);
    let items: Vec<PathBuf> = std::fs::read_dir(&loose)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    let t = Instant::now();
    fm_core::ops::trash_items(&items).unwrap();
    println!(
        "trash 2,000 loose files: {} ({:.2} ms each)",
        ms(t),
        t.elapsed().as_secs_f64() * 1000.0 / 2000.0
    );

    let t = Instant::now();
    let r = fm_core::trashbin::empty();
    println!("empty the trash (22,000 files): {} {r:?}", ms(t));
    let _ = std::fs::remove_dir_all(home.join("trash-bench"));
}
