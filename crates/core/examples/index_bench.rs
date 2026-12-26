//! Benchmark the same background search and sorted tab used by WaveFiles.
//! Run with cargo run -p fm-core --example index_bench -- wavefiles [--refresh]
use fm_core::Tab;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
fn main() {
    let term = std::env::args().nth(1).expect("filename fragment");
    let refresh = std::env::args().nth(2).as_deref() == Some("--refresh");
    let dirs = directories::BaseDirs::new().unwrap();
    let mut tab = Tab::new(dirs.home_dir().to_path_buf());
    for i in 1..=4 {
        assert!(tab.start_indexed_search(&term, refresh && i == 1));
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        tab.begin_load(move |_, ev| {
            let _ = tx.send(ev);
        });
        while tab.loading {
            tab.apply(rx.recv_timeout(Duration::from_secs(400)).unwrap());
        }
        assert!(tab.error.is_none());
        println!(
            "run {i}: {} matches, {:?}",
            tab.item_count(),
            start.elapsed()
        );
    }
}
