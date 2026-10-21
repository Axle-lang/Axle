//! Invariants of the four allocation tiers, of the storage they hand back, and
//! of the places that address it.
//!
//! Sema stamps which tier an allocation takes, how wide its element is, and
//! whether a binding keeps its storage inline; the emitters here read those
//! stamps. A message in this module fires when the stamp and the emission
//! disagree — and the disagreement is never benign: a tier read wrong frees a
//! `malloc`'d buffer with `munmap`, a width read wrong sizes a `memset` short,
//! an inline slot written through a pointer overwrites the array it is.
//!
//! Refusing is therefore the conservative half. Every one of these could be
//! collapsed to "emit the other shape and hope", and each such collapse is a
//! memory-corruption bug with no diagnostic in front of it.

use std::fmt::{Debug, Display};

/// Index receiver that isn't a pointer / array at all — shared
/// by the read and write paths through
/// [`crate::hir_codegen::mem::compute_index_gep`].
pub fn index_receiver_not_indexable(other: impl Debug) -> String {
    format!("Index receiver is not a pointer or array: {:?}", other)
}

/// A slot index could not be discharged against the buffer allocated for it —
/// an array literal's elements, or a string concat's parts. The two are the
/// same number by construction — the buffer is allocated for that many slots
/// and the index runs below it — so a refusal here is an internal invariant
/// break, not a program the user wrote. It is a typed error rather than an
/// `unsafe` block with a paragraph, because a paragraph cannot be checked and
/// this can.
pub fn literal_slot_not_in_its_own_buffer(index: usize, count: usize) -> String {
    format!(
        "slot {index} is not inside the {count}-slot buffer allocated for it — \
         the index and the count are the same number by construction, so this \
         is a break in that construction"
    )
}

/// The arena finalizer-count query answered no value.
///
/// `axle_arena_finalizers_len` is catalogued `i64()` and declared from that
/// row, so a void answer here means the module holds a declaration the
/// catalogue did not produce.
pub const ARENA_FINALIZERS_LEN_NO_VALUE: &str =
    "internal: the arena finalizer-count query must answer an i64";

/// One of the program's four arena operations was declared taking something
/// other than the blob pointer the runtime calls it with (`*mut u8`).
pub const ARENA_OPS_BLOB_PARAM_NOT_PTR: &str =
    "internal: an arena operation's blob parameter must be a pointer";

/// A `Prefetch` node whose child is not an indexed access.
///
/// `hir_passes::gather_prefetch` is the only minter, and it builds the child
/// from the gather it recognised — an `Index`. Any other shape means the node
/// was built by something that did not go through that pass, and the address
/// this would compute is not the one the loop is about to touch.
pub const PREFETCH_PLACE_IS_NOT_AN_ELEMENT: &str =
    "internal: a prefetch node's place must be an indexed access";

/// A `Prefetch` whose table carries no length source.
///
/// The size test weighs the table's extent against the host's last-level cache,
/// and `hir_passes::gather_prefetch` refuses to mint a hint over a table whose
/// length nothing can read — precisely so this cannot be reached. Arriving here
/// means the mint and the emission disagree about what a hint requires, and the
/// alternatives are both wrong: hinting unguarded ships the measured regression,
/// and inventing a header load reads whatever precedes the buffer.
pub const PREFETCH_TABLE_LENGTH_UNSTAMPED: &str =
    "internal: a prefetch's table must carry the length source its size test reads";

/// A `Prefetch` whose element type has no statically known width.
///
/// The minting pass admits scalar elements only, and every Axle scalar sizes to
/// a literal. An unsized element here means the recognition and the emission
/// disagree about which element types qualify.
pub const PREFETCH_ELEMENT_IS_UNSIZED: &str =
    "internal: a prefetch's element type must have a known width";

/// The host cache-size query answered no value.
///
/// `__axle_llc_bytes` is declared `i64()` at its one site, and
/// `declare_shaped_fn` refuses a second, divergent declaration — so a void
/// answer here means the declaration and the call disagree about the ABI.
pub const PREFETCH_HOST_QUERY_NO_VALUE: &str =
    "internal: the host cache-size query must answer an i64";

/// A hoisted loop bounds precheck reached codegen with no length source. The
/// pass that emitted it only ever hoists an access whose length it could read,
/// so this means the stamp and the hoist gate have drifted apart — and the
/// tempting fallback (load the header anyway) reads whatever precedes a buffer
/// that has none.
pub const HOISTED_PRECHECK_LENGTH_UNSTAMPED: &str =
    "internal: a hoisted loop bounds precheck carries no length source — \
     `loop_bounds_hoist` hoists only accesses whose length it can read";
/// A precheck's span is formed in the width sema stamped; a context that will not
/// build one leaves the hoisted check with nothing to compare in.
pub const PRECHECK_SPAN_WIDTH_UNAVAILABLE: &str =
    "internal: a hoisted bounds precheck found no integer of its stamped width to form its span in";
/// Sema stamps a precheck on a loop nest, so it names at least the loop it is
/// stamped on; one with no level has no iteration to be vacuous over.
pub const PRECHECK_WITHOUT_LEVEL: &str = "internal: a hoisted bounds precheck names no loop level";

/// A pointer is being stored into a binding whose slot is an inline array.
/// `var_decl::promote_array_size` gives a `T[]` binding inline storage only when
/// `hir_builder::rebound` found no write to it in the body, so reaching this
/// store means that scan missed one — and the store would overwrite the
/// array's first elements while every later read still addressed them.
pub const PROMOTED_ARRAY_SLOT_REBOUND: &str =
    "store of a buffer pointer into an inline array slot: sema promoted a `T[]` \
     binding the body re-binds";

pub const FILL_HEAP_BUFFER_UNSIZED_ELEMENT: &str =
    "fill_heap_buffer: unsized element type for memset";

pub const MALLOC_RETURNED_NO_VALUE: &str = "malloc returned no value";
pub const FPTOSI_SAT_NO_VALUE: &str = "fptosi.sat intrinsic returned no value";
pub const MALLOC_ARRAY_UNSIZED_ELEMENT: &str =
    "malloc_array: element storage type has no static size for the header byte count";
/// A constant-count allocation whose `header + count * sizeof(elem)` leaves
/// `u64`. Carries the three operands: the size is a number the compiler
/// computed rather than observed, so which count produced it is the whole of
/// the diagnosis, and a message that omits it sends the reader back to the HIR
/// to recover what the arithmetic already knew.
pub fn malloc_array_size_overflow(count: u64, elem_size: u64, header: u64) -> String {
    format!(
        "malloc_array: constant byte size overflows u64 — header {header} + \
         {count} elements * {elem_size} bytes"
    )
}
pub const ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL: &str =
    "array_repeat: sema picked StackAlloca but the lowered fill is not byte-replicable";
pub const ARRAY_REPEAT_STACK_ALLOCA_FAILED: &str =
    "array_repeat: sema picked StackAlloca but try_stack_alloc_buffer rejected the count/size";
pub const ARRAY_REPEAT_CALLOC_FAILED: &str =
    "array_repeat: sema picked LibcCalloc/HugeCalloc but try_calloc_buffer rejected the count/size";
pub const ARRAY_REPEAT_UNEXPECTED_STRATEGY: &str =
    "array_repeat: sema stamped a strategy variant that cannot occur on an ArrayRepeat node";
pub const TIER_RESOLVER_NON_HEAP_STRATEGY: &str =
    "resolve_tier: a stack / arena / stdlib-FFI strategy has no runtime allocator+deallocator \
     symbol pair and cannot reach a dynamic heap-buffer site — sema stamped the wrong tier";
pub const MALLOC_ARRAY_UNEXPECTED_TIER: &str =
    "malloc_array buffer alloc: sema stamped a calloc / shared tier on an uninitialised \
     malloc<T>(n) site, which only accepts the malloc-family tiers (malloc / huge_alloc)";
pub const MALLOC_ARRAY_FRAME_SLOT_NOT_CONSTANT: &str =
    "malloc_array: sema placed the buffer in the frame but its byte size is not a compile-time \
     constant — a frame slot is sized at compile time";
pub const MALLOC_ARRAY_FRAME_SLOT_PAST_STACK_CAP: &str =
    "malloc_array: sema placed the buffer in the frame but its region exceeds the stack \
     allocation cap";
pub const MALLOC_ARRAY_FRAME_SLOT_NEEDS_HEAP: &str =
    "malloc_array: sema placed the buffer in the frame but also asked for a zeroed data region \
     or a realloc of a superseded buffer, both of which need a heap block";
pub const MALLOC_ARRAY_BUFFER_HUGE_DYNAMIC: &str =
    "malloc_array_buffer: the huge tier reached the dynamic-count fallback, but sema stamps \
     HugeAlloc only for constant counts — freeing a libc-malloc'd buffer with munmap would corrupt \
     the heap, so the mismatch is refused instead of collapsed to libc";
pub const MALLOC_ARRAY_SUPERSEDED_NOT_A_POINTER: &str =
    "malloc_array: the superseded buffer of a stamped realloc is the pointer a T[] place holds, \
     so lowering it must yield a pointer";

pub const DIRECT_LOCAL_ADDR_OF: &str =
    "attempted to take the address of (or write through) a Direct local — \
     sema's slot_class marks a binding Direct only when no statement rebinds \
     it and no site takes its address, so a mutable-or-address-taken local \
     must not reach here";
pub const DIRECT_PARAM_ADDR_OF: &str =
    "attempted to take the address of (or write through) a Direct param — \
     sema's slot_class marks a parameter Direct only when no body statement \
     writes it and no site takes its address, so a mutable-or-address-taken \
     param must not reach here";

/// Generic "expected a pointer value at this codegen site, got
/// something else" diagnostic. `site` names the call site (e.g.
/// `"refcount_dec"`, `"free"`, `"ffi_string_free"`) ; `ty` is the
/// actual LLVM type. The HIR invariant for every site that calls
/// `expect_pointer` is "the operand lowers to a pointer" ; reaching
/// this branch always points at a sema/HIR drift.
///
/// `ty` is rendered as the IR spells it (`i64`, `ptr`), not as the back end's
/// own struct: the reader is about to go and look at the module.
pub fn expected_pointer_at(site: &'static str, ty: impl Display) -> String {
    format!(
        "{site}: expected a pointer SSA value, got {ty} \
         — sema invariant violated"
    )
}

/// `HirStmtKind::StackDtor` reached codegen with a class that
/// carries no registered destructor. Sema's cleanup pass only
/// emits `StackDtor` when `has_destructor(class)` holds ; reaching
/// this branch means the registry drifted from the cleanup
/// classifier.
pub fn stack_dtor_no_destructor(class: axle_hir::TypeId) -> String {
    format!(
        "StackDtor reached codegen for class TypeId({}) but no destructor \
         is registered — sema cleanup classifier drifted",
        class.0
    )
}

/// A `Direct` local (no spill, lives in SSA) was emitted without an
/// initialiser. Sema's slot-class analysis should have flagged this
/// as `Spilled` if the binding can be uninit on entry.
pub fn direct_local_no_initialiser(name: &str) -> String {
    format!(
        "Direct local `{}` must have an initialiser — sema invariant violated",
        name
    )
}
