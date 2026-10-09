//! The concurrency fixtures that need a thread per owner, per contender or per
//! arena context, compiled into this crate's test binary only.
//!
//! Every fixture is `#[ignore]`d: it costs more than the default test path
//! should pay, and one that spawns latches the whole process out of its
//! single-threaded fast paths for every test after it. They sit apart from the
//! units they exercise because they are a runbook, and inside the crate because
//! they reach `pub(crate)` items. Run them with
//! `cargo test -p axle_runtime --release -- --ignored`.
//!
//! Each file is named `*_tests.rs`, the spelling by which the repository's
//! lints tell test code from the runtime's leaf: a fixture spawns OS threads
//! and sleeps through `std`, which no production module of this crate may name.

#[path = "arena_reentrance_tests.rs"]
mod arena_reentrance;
#[path = "mutex_contention_tests.rs"]
mod mutex_contention;
#[path = "refcount_drop_race_tests.rs"]
mod refcount_drop_race;
#[path = "spawn_join_race_tests.rs"]
mod spawn_join_race;
