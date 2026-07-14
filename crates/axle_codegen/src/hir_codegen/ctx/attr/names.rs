//! LLVM attribute-name string constants.
//!
//! Every call to [`super::api::add_fn_enum`] / [`super::api::add_param_enum`]
//! / [`super::api::add_return_enum`] looks up its kind id by name —
//! `Attribute::get_named_enum_kind_id("nonnull")` etc. Centralising the
//! literal names here means a typo fails to compile rather than
//! silently producing `kind == 0` and skipping the attach.
//!
//! The constants mirror the LLVM IR attribute spelling — that's the
//! identifier `Attribute::get_named_enum_kind_id` accepts. Keep them
//! grouped by the LLVM-level position the attribute targets (function
//! / parameter / return / both).

// ── Function-position enum attributes ────────────────────────────────────────
pub const FN_NOUNWIND: &str = "nounwind";
pub const FN_NORETURN: &str = "noreturn";
pub const FN_NOFREE: &str = "nofree";
pub const FN_NOSYNC: &str = "nosync";
pub const FN_WILLRETURN: &str = "willreturn";
pub const FN_MUSTPROGRESS: &str = "mustprogress";
pub const FN_MEMORY: &str = "memory";
pub const FN_INLINEHINT: &str = "inlinehint";
pub const FN_ALWAYSINLINE: &str = "alwaysinline";
/// Hint to LLVM that the function is rarely executed — typically
/// the throw / panic / abort path. Drives cold-path block layout
/// (off the hot icache line) and discourages inlining.
pub const FN_COLD: &str = "cold";

// ── Parameter-position enum attributes ───────────────────────────────────────
pub const PARAM_NONNULL: &str = "nonnull";
pub const PARAM_NOUNDEF: &str = "noundef";
pub const PARAM_NOALIAS: &str = "noalias";
/// `readonly` — the function never writes to memory through this pointer
/// argument. Stamped only where sema's `param_ref_attrs` proved the body
/// contains no write rooted at the parameter and the pointer never
/// escapes (`ParamAbiAttrs.readonly`).
pub const PARAM_READONLY: &str = "readonly";
/// `captures(none)` — no copy of this pointer argument (neither its
/// address nor its provenance) outlives the call. Stamped only where
/// sema's `param_ref_attrs` proved the parameter's escapable-ref
/// pointer never escapes (`ParamAbiAttrs.nocapture`).
///
/// The name is the enum-attribute kind `captures`; the empty capture
/// set (`none`) is its integer payload `0` — the value
/// [`super::api::add_param_enum`] passes. This is the LLVM 21 spelling
/// of what earlier LLVM releases expressed with the standalone
/// `nocapture` enum attribute (dropped in LLVM 21, its kind id no
/// longer resolves).
pub const PARAM_NOCAPTURE: &str = "captures";
/// `writeonly` — the function writes through this pointer argument but
/// never reads its pointee. Stamped only where sema's `param_ref_attrs`
/// proved the body writes through the parameter, reads none of its
/// pointee, and never captures it (`ParamAbiAttrs.writeonly`). Mutually
/// exclusive with `readonly`.
pub const PARAM_WRITEONLY: &str = "writeonly";
/// `align(N)` — integer-payload param attribute (the pointee
/// alignment in bytes). Stamped on the `@llvm.memcpy.inline` pointer
/// args so LLVM can widen the inlined load+store to a vector store.
pub const PARAM_ALIGN: &str = "align";
/// `dereferenceable(N)` — integer-payload param attribute: the pointer
/// addresses at least `N` bytes of a live allocation, letting LLVM
/// hoist / speculate loads through it. Stamped only where sema proves
/// the pointee is a sized, live value (see `param_attrs::dereferenceable`).
pub const PARAM_DEREFERENCEABLE: &str = "dereferenceable";

// ── Return-position enum attributes ──────────────────────────────────────────
/// `noalias` on the return slot — the malloc-style contract that the
/// returned pointer is based on no pre-existing pointer and is not
/// otherwise reachable to the caller. Stamped on the libc allocator FFI
/// declarations and on user factories sema proved return a freshly-minted
/// owned allocation (`returns_fresh_alloc`, via `return_attrs`).
pub const RET_NOALIAS: &str = "noalias";
/// `nonnull` on the return slot — stamped when a function's effective
/// return type is one of the non-null pointer wrappers
/// (`own`/`shared`/`weak`/`borrow`/`arenaref` `<T>`), so a caller can
/// fold away the null-check on the returned value.
pub const RET_NONNULL: &str = "nonnull";
/// `noundef` on the return slot — the returned value is always a fully
/// defined (never `undef`/`poison`) value, same invariant the param
/// slots rely on.
pub const RET_NOUNDEF: &str = "noundef";

/// `@llvm.allocsize` — typed-enum attribute key fetched via
/// `Attribute::get_named_enum_kind_id`. Kind id is non-zero iff
/// the host LLVM build exposes the attribute; the caller asserts
/// non-zero in debug builds rather than silently shipping a
/// kind=0 (skip-attach) attribute.
pub const FN_ALLOCSIZE: &str = "allocsize";

// ── Function-position STRING attributes ──────────────────────────────────────
//
// LLVM accepts a free-form key/value string-attribute slot
// alongside the enumerated kinds. Allocator-aware functions
// (malloc, calloc, axle_*_alloc, …) use `allockind` + `alloc-family`
// to drive LLVM's `MemoryBuiltins` + `LoadStoreVectorizer` passes —
// the keys are LLVM-mandated spellings, the values are described
// in the LLVM Language Reference under "allockind".
pub const FN_ALLOCKIND: &str = "allockind";
pub const FN_ALLOC_FAMILY: &str = "alloc-family";

/// `allockind` values — `alloc,uninitialized` for malloc-shape
/// allocators that return uninitialised memory; `alloc,zeroed` for
/// calloc-shape allocators that return memory pre-filled with 0.
pub const ALLOCKIND_UNINITIALIZED: &str = "alloc,uninitialized";
pub const ALLOCKIND_ZEROED: &str = "alloc,zeroed";

/// `alloc-family` tags — groups allocators that participate in the
/// same alloc/free pairing so LLVM never folds an `axle_arena`
/// pointer through a `malloc` family check. The libc `malloc` /
/// `calloc` / `free` triplet shares the `malloc` family; each Axle
/// runtime allocator gets its own tag.
pub const ALLOC_FAMILY_MALLOC: &str = "malloc";
pub const ALLOC_FAMILY_AXLE_HUGE: &str = "axle_huge";
pub const ALLOC_FAMILY_AXLE_SHARED: &str = "axle_shared";
pub const ALLOC_FAMILY_AXLE_ARENA: &str = "axle_arena";
