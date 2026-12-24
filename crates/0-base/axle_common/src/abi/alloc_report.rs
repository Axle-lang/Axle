//! The report a `--alloc-stats` build prints on stderr at exit.
//!
//! The runtime writes it and the readers — the integration tests, a bench
//! harness — find it among the program's own stderr and parse it, so every
//! token below is part of the report's format. Both sides spell it from here:
//! a renamed key on one side alone reads as a counter that stopped counting.
//!
//! Every line starts with [`LINE_PREFIX`]. The first holds the tally as
//! `key=value` pairs, separated by one space; a second, present only when it
//! is non-zero, carries [`FOREIGN_FREES`]; then [`HISTOGRAM`] followed by the
//! non-empty buckets.
//!
//! A run that ends with blocks still out adds a total
//! ([`LIVE_BLOCKS`], [`LIVE_BYTES`]), one [`LIVE`] line per group of one size
//! and kind, and a [`LIVE_OTHER`] line summing the groups past the listing's
//! bound. A run with none adds nothing.

/// What every line of the report starts with.
pub const LINE_PREFIX: &str = "axle-alloc-stats: ";

/// Blocks an allocating shim handed out: `malloc`, `calloc`, `realloc`, the
/// huge tier and the string pool.
pub const ALLOCS: &str = "allocs";
/// Bytes those calls asked for, before any allocator rounding.
pub const BYTES: &str = "bytes";
/// Releases of blocks a counted shim handed out: `free`, the two sized
/// deallocators, and the old block a resize hands back. A null pointer and a
/// block no shim knows are not releases.
pub const FREES: &str = "frees";
/// Calls to a resizing shim. A resize counts its new block among [`ALLOCS`] and
/// its old one among [`FREES`].
pub const REALLOCS: &str = "reallocs";
/// [`BYTES`] over [`ALLOCS`], `0` for a run that counted none.
pub const MEAN_BYTES: &str = "mean_bytes";
/// Bytes released through a free that knew its block's size.
pub const SIZED_FREED_BYTES: &str = "sized_freed_bytes";
/// Blocks freed through a counted shim that no counted shim handed out, left out
/// of [`FREES`].
pub const FOREIGN_FREES: &str = "foreign_frees";
/// The word opening the size-histogram line.
pub const HISTOGRAM: &str = "hist";
/// The blocks still out at exit, all groups together.
pub const LIVE_BLOCKS: &str = "live_blocks";
/// The bytes those blocks asked for.
pub const LIVE_BYTES: &str = "live_bytes";
/// The word opening the line of one group of live blocks.
pub const LIVE: &str = "live";
/// The size each block of a group asked for.
pub const LIVE_SIZE: &str = "size";
/// How many blocks a group holds.
pub const LIVE_COUNT: &str = "count";
/// Which door handed the group's blocks out: [`KIND_BLOCK`] or [`KIND_STRING`].
pub const LIVE_KIND: &str = "kind";
/// The kind of a `malloc`-family or huge-tier block.
pub const KIND_BLOCK: &str = "block";
/// The kind of a string buffer.
pub const KIND_STRING: &str = "string";
/// The word opening the line that sums the groups the listing leaves out.
pub const LIVE_OTHER: &str = "live_other";
/// How many groups that line sums.
pub const LIVE_GROUPS: &str = "groups";
