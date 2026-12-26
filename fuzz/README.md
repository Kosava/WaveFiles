# Fuzzing SlintCommander

`cargo test` already throws a few thousand mutated inputs at every parser
(`FUZZ_ITERS=2000000 cargo test --release -p fm-core fuzzing` for a longer run).
For coverage-guided fuzzing over hours, with libFuzzer:

```sh
rustup toolchain install nightly
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run parsers -- -max_len=4096 -max_total_time=3600
```

A crash is saved in `fuzz/artifacts/parsers/`; replay it with
`cargo +nightly fuzz run parsers fuzz/artifacts/parsers/<file>`.
The first byte of an input picks the parser (see `crates/core/src/fuzzing.rs`).
