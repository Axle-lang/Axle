//! Shared numeric / structural limits used across compiler phases.
//!
//! Lives in L1 so sema and codegen can pin the same arbitrary bounds
//! (e.g. inheritance-chain depth) without duplicating literals.

/// Depth limit for walking a class `base` chain before bailing on a
/// cyclic or malformed HIR. 64 is arbitrary-but-generous: no real
/// inheritance chain reaches it, and a poisoned HIR can't spin
/// forever.
///
/// Honoured by sema (`assignability::is_subclass_of`,
/// `checks::exception_check`) and by codegen (`expr::rtti` walk).
pub const MAX_INHERITANCE_DEPTH: usize = 64;

/// Per-chunk byte size for the arena allocator. Tuned to fit several
/// hot allocations without spilling into the freelist while staying
/// small enough to keep cache pressure honest. Honoured by the
/// runtime (`arena::ArenaChunk::new`, the legacy `axle_arena_allocate`
/// big-allocation cutoff) and by codegen (the `@axle_arena_chunk_end`
/// global advertised as `chunk_base + ARENA_CHUNK_SIZE`).
pub const ARENA_CHUNK_SIZE: usize = 64 * 1024;

/// Alignment of arena allocations. 16-byte alignment satisfies any
/// stack-allocatable Axle type (incl. `AtomicU64` and 128-bit SIMD
/// scalars). Honoured by runtime (`arena::*`) and the codegen
/// `arena_inline.rs` fast path.
pub const ARENA_ALIGN: usize = 16;

/// Byte size of the refcount header that precedes every shared
/// (`shared<T>`) object. Layout:
///
/// ```text
///   bytes 0.. 8  strong AtomicU64
///   bytes 8..16  weak   AtomicU64 (reserved)
/// ```
///
/// Honoured by `axle_runtime::refcount` and any codegen / inline
/// arithmetic that walks the header by offset.
pub const SHARED_HEADER_SIZE: usize = 16;

/// Alignment of shared-pointer allocations. Matches
/// [`ARENA_ALIGN`] by coincidence-of-value, but the two limits are
/// semantically independent — adjusting one must not flip the other.
pub const SHARED_ALIGN: usize = 16;

/// Allocation threshold above which `axle_runtime::memory` switches
/// from the libc fast path to the huge-page-friendly mmap allocator
/// on Linux. 2 MiB is the canonical Transparent-Huge-Page size on
/// x86_64; a smaller threshold would waste resident pages on the
/// page-rounded mmap minimum.
///
/// Also mirrored by `axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES`
/// (`u64`) for the codegen hint emission — same numeric value, two
/// types for two consumers.
pub const HUGE_PAGE_THRESHOLD: usize = 2 * 1024 * 1024;
