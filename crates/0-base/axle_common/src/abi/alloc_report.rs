//! The report a `--alloc-stats` build prints on stderr at exit.
//!
//! The runtime writes it and the readers — the integration tests, a bench
//! harness — find it among the program's own stderr and parse it, so every
//! token below is part of the report's format. Both sides spell it from here:
//! a renamed key on one side alone reads as a counter that stopped counting.
//!
//! Every line starts with [`LINE_PREFIX`]. The first holds the tally as
//! `key=value` pairs, separated by one space; a second, present only when it
//! is non-zero, carries [`FOREIGN_FREES`]; the last is [`HISTOGRAM`] followed
//! by the non-empty buckets.

/// What every line of the report starts with.
pub const LINE_PREFIX: &str = "axle-alloc-stats: ";

/// Calls to an allocating shim: `malloc`, `calloc`, `realloc`.
pub const ALLOCS: &str = "allocs";
/// Bytes those calls asked for, before any allocator rounding.
pub const BYTES: &str = "bytes";
/// Releases through the counted shims: `free`, the two sized deallocators, and
/// the old block a `realloc` hands back.
pub const FREES: &str = "frees";
/// Calls to `realloc`, counted among [`ALLOCS`] **and** [`FREES`] — a growth is
/// one block out and one block back.
pub const REALLOCS: &str = "reallocs";
/// [`BYTES`] over [`ALLOCS`], `0` for a run that counted none.
pub const MEAN_BYTES: &str = "mean_bytes";
/// Bytes released through a free that knew its block's size.
pub const SIZED_FREED_BYTES: &str = "sized_freed_bytes";
/// Blocks freed through the counted shim that no counted shim handed out.
pub const FOREIGN_FREES: &str = "foreign_frees";
/// The word opening the size-histogram line.
pub const HISTOGRAM: &str = "hist";
