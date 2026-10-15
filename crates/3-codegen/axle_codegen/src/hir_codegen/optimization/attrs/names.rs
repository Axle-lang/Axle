//! LLVM string-attribute key/value constants owned by the back-end.
//!
//! The zero-payload enum attributes (`nounwind`, `nonnull`, `readonly`,
//! …) are spelled by the kernel's [`annotate::AttrKind`], and
//! the integer-valued ones (`allocsize`, `memory`, `dereferenceable`,
//! `align`) by its dedicated apply functions — none of those spellings
//! live here anymore.
//!
//! What remains is the one *string* key/value attribute LLVM exposes as a
//! free-form slot: the allocator `alloc-family` tag. Its key is an
//! LLVM-mandated spelling; its family *values* (`axle_huge`,
//! `axle_arena`, …) are Axle-specific allocator partitions the
//! layer-agnostic kernel cannot name, so they are the back-end's SSOT —
//! centralised here so a rename propagates mechanically to every
//! `apply_fn_string` call site. The sibling `allockind` is an integer
//! attribute and lives in the kernel as `AllocFnKind`.

// ── Function-position STRING attributes ──────────────────────────────────────
//
// Allocator-aware functions (malloc, calloc, axle_*_alloc, …) pair
// `allockind` with `alloc-family`; LLVM consults the family only once the
// integer `allockind` marks the function as an allocator.
pub const FN_ALLOC_FAMILY: &str = "alloc-family";

/// `alloc-family` tags — groups allocators that participate in the
/// same alloc/free pairing so LLVM never folds an `axle_arena`
/// pointer through a `malloc` family check. The libc `malloc` /
/// `calloc` / `free` triplet shares the `malloc` family; each Axle
/// runtime allocator gets its own tag.
pub const ALLOC_FAMILY_MALLOC: &str = "malloc";
pub const ALLOC_FAMILY_AXLE_HUGE: &str = "axle_huge";
// No `axle_shared` family: `axle_shared_alloc` returns a payload offset, not
// the block base, so it carries no allocator-model attribute (`runtime_attrs`).
pub const ALLOC_FAMILY_AXLE_ARENA: &str = "axle_arena";
/// Coroutine-frame allocator family (`axle_spawn_args_alloc` /
/// `axle_spawn_args_free`) — distinct from every heap family so LLVM never
/// pairs a frame allocation with `free` / `axle_shared_free`.
pub const ALLOC_FAMILY_AXLE_FRAME: &str = "axle_frame";
