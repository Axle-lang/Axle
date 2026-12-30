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

use axle_hir_core::ids::TypeId;

/// An index receiver that is neither pointer nor array, shared by the read and
/// write paths through `crate::mem::compute_index_gep`.
pub fn index_receiver_not_indexable(other: impl Debug) -> String {
    format!("Index receiver is not a pointer or array: {other:?}")
}

/// A slot index outside the buffer allocated for it (an array literal's
/// elements or a string concat's parts). The buffer is allocated for exactly
/// that many slots and the index runs below the count, so this is an internal
/// invariant break; it is a typed error rather than an `unsafe` block because
/// the bound can be checked.
pub fn literal_slot_not_in_its_own_buffer(index: usize, count: usize) -> String {
    format!(
        "slot {index} is not inside the {count}-slot buffer allocated for it — \
         the index and the count are the same number by construction, so this \
         is a break in that construction"
    )
}

/// The arena finalizer-count query answered no value. `axle_arena_finalizers_len`
/// is catalogued `i64()` and declared from that row, so the module holds a
/// declaration the catalogue did not produce.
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
/// length nothing can read.
///
/// Arriving here means mint and emission disagree about what a hint requires;
/// both alternatives are wrong: hinting unguarded regresses tables that fit the
/// cache, and inventing a header load reads whatever precedes the buffer.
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
/// `__axle_llc_bytes` is declared `i64()` at its one site and
/// `declare_shaped_fn` refuses a divergent second declaration, so a void
/// answer means the declaration and the call disagree about the ABI.
pub const PREFETCH_HOST_QUERY_NO_VALUE: &str =
    "internal: the host cache-size query must answer an i64";

/// A hoisted loop bounds precheck reached codegen with no length source.
///
/// The pass that emitted it only ever hoists an access whose length it could
/// read, so this means the stamp and the hoist gate have drifted apart — and
/// the tempting fallback (load the header anyway) reads whatever precedes a
/// buffer that has none.
pub const HOISTED_PRECHECK_LENGTH_UNSTAMPED: &str =
    "internal: a hoisted loop bounds precheck carries no length source — \
     `loop_bounds_hoist` hoists only accesses whose length it can read";

/// A precheck's span is formed in the width sema stamped; a context that will not
/// build one leaves the hoisted check with nothing to compare in.
pub const PRECHECK_SPAN_WIDTH_UNAVAILABLE: &str =
    "internal: a hoisted bounds precheck found no integer of its stamped width \
     to form its span in";

/// Sema stamps a precheck on a loop nest, so it names at least the loop it is
/// stamped on; one with no level has no iteration to be vacuous over.
pub const PRECHECK_WITHOUT_LEVEL: &str = "internal: a hoisted bounds precheck names no loop level";

/// A pointer is being stored into a binding whose slot is an inline array.
///
/// `var_decl::promote_array_size` gives a `T[]` binding inline storage only when
/// `hir_builder::rebound` found no write to it in the body, so reaching this
/// store means that scan missed one — and the store would overwrite the
/// array's first elements while every later read still addressed them.
pub const PROMOTED_ARRAY_SLOT_REBOUND: &str =
    "store of a buffer pointer into an inline array slot: sema promoted a `T[]` \
     binding the body re-binds";

/// A heap buffer fill whose element type has no static size for the `memset`.
pub const FILL_HEAP_BUFFER_UNSIZED_ELEMENT: &str =
    "fill_heap_buffer: unsized element type for memset";

/// The `malloc` call answered no value.
pub const MALLOC_RETURNED_NO_VALUE: &str = "malloc returned no value";
/// The saturating float-to-int intrinsic answered no value.
pub const FPTOSI_SAT_NO_VALUE: &str = "fptosi.sat intrinsic returned no value";
/// A `new T[n]` element with no static size for the header byte count.
pub const NEW_ARRAY_UNSIZED_ELEMENT: &str =
    "new_array: element storage type has no static size for the header byte count";
/// A constant-count allocation whose `header + count * sizeof(elem)` leaves
/// `u64`. The three operands are the whole of the diagnosis: the size is
/// computed, not observed.
pub fn new_array_size_overflow(count: u64, elem_size: u64, header: u64) -> String {
    format!(
        "new_array: constant byte size overflows u64 — header {header} + \
         {count} elements * {elem_size} bytes"
    )
}
/// A stack-allocated repeat whose fill cannot be replicated bytewise.
pub const ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL: &str =
    "array_repeat: sema picked StackAlloca but the lowered fill is not byte-replicable";
/// A stack-allocated repeat whose count or size the stack-buffer door refused.
pub const ARRAY_REPEAT_STACK_ALLOCA_FAILED: &str =
    "array_repeat: sema picked StackAlloca but try_stack_alloc_buffer rejected the count/size";
/// A calloc-tier repeat whose count or size the calloc door refused.
pub const ARRAY_REPEAT_CALLOC_FAILED: &str =
    "array_repeat: sema picked LibcZeroed/HugeZeroed but try_calloc_buffer rejected the count/size";
/// An `ArrayRepeat` stamped with a strategy it cannot take.
pub const ARRAY_REPEAT_UNEXPECTED_STRATEGY: &str =
    "array_repeat: sema stamped a strategy variant that cannot occur on an ArrayRepeat node";
/// A stack, arena or stdlib-FFI strategy reached a dynamic heap-buffer site.
pub const TIER_RESOLVER_NON_HEAP_STRATEGY: &str =
    "resolve_tier: a stack / arena / stdlib-FFI strategy has no runtime allocator+deallocator \
     symbol pair and cannot reach a dynamic heap-buffer site — sema stamped the wrong tier";
/// An uninitialised `new T[n]` stamped with a calloc or shared tier.
pub const NEW_ARRAY_UNEXPECTED_TIER: &str =
    "new_array buffer alloc: sema stamped a calloc / shared tier on an uninitialised \
     new T[n] site, which only accepts the malloc-family tiers (malloc / huge_alloc)";
/// An arena-placed buffer that also supersedes another buffer.
pub const NEW_ARRAY_ARENA_CANNOT_GROW: &str =
    "new_array: sema placed the buffer in the arena but also asked for a realloc of a \
     superseded buffer; an arena block cannot be grown or released, so sema never routes \
     a grown array there";
/// A frame-placed buffer whose byte size is not a compile-time constant.
pub const NEW_ARRAY_FRAME_SLOT_NOT_CONSTANT: &str =
    "new_array: sema placed the buffer in the frame but its byte size is not a compile-time \
     constant — a frame slot is sized at compile time";
/// A frame-placed buffer larger than the stack allocation cap.
pub const NEW_ARRAY_FRAME_SLOT_PAST_STACK_CAP: &str =
    "new_array: sema placed the buffer in the frame but its region exceeds the stack \
     allocation cap";
/// A frame-placed buffer that also supersedes another buffer.
pub const NEW_ARRAY_FRAME_SLOT_NEEDS_HEAP: &str =
    "new_array: sema placed the buffer in the frame but also asked for a realloc of a \
     superseded buffer, which needs a heap block";
/// The huge tier on a dynamic count, which sema stamps only for constants.
pub const NEW_ARRAY_BUFFER_HUGE_DYNAMIC: &str =
    "new_array_buffer: the huge tier reached the dynamic-count fallback, but sema stamps \
     HugeUnzeroed only for constant counts — freeing a libc-malloc'd buffer with munmap would corrupt \
     the heap, so the mismatch is refused instead of collapsed to libc";
/// A realloc's superseded buffer that did not lower to a pointer.
pub const NEW_ARRAY_SUPERSEDED_NOT_A_POINTER: &str =
    "new_array: the superseded buffer of a stamped realloc is the pointer a T[] place holds, \
     so lowering it must yield a pointer";

/// An address taken of, or a write through, a `Direct` local.
pub const DIRECT_LOCAL_ADDR_OF: &str =
    "attempted to take the address of (or write through) a Direct local — \
     sema's slot_class marks a binding Direct only when no statement rebinds \
     it and no site takes its address, so a mutable-or-address-taken local \
     must not reach here";
/// An address taken of, or a write through, a `Direct` parameter.
pub const DIRECT_PARAM_ADDR_OF: &str =
    "attempted to take the address of (or write through) a Direct param — \
     sema's slot_class marks a parameter Direct only when no body statement \
     writes it and no site takes its address, so a mutable-or-address-taken \
     param must not reach here";

/// A parameter passed through a pointer whose LLVM slot is not a pointer.
pub const BY_ADDRESS_PARAM_NOT_POINTER: &str =
    "a parameter sema stamped ByAddress or ByReadOnlyAddress was declared with a \
     non-pointer LLVM type — the signature and the body disagree about its passing";
/// A call stamped to hand on a read-only parameter the enclosing function does
/// not take behind a read-only address.
pub const FORWARDED_ARG_NOT_READ_ONLY_PARAM: &str =
    "a call was stamped to pass on the storage of a parameter the enclosing function \
     does not take behind a read-only address — the stamp contradicts the signature";
/// A parameter passed through a pointer, stamped for a register slot.
pub const BY_ADDRESS_PARAM_DIRECT_SLOT: &str =
    "a parameter sema stamped ByAddress or ByReadOnlyAddress was given the Direct slot \
     class — its storage is behind the incoming pointer, so slot_class must stamp it Alloca";

/// An operand that should have lowered to a pointer did not. `site` names the
/// call site (`"refcount_dec"`, `"free"`, `"ffi_string_free"`), and every site
/// that calls `expect_pointer` holds the invariant "the operand lowers to a
/// pointer", so this is always a sema/HIR drift.
///
/// `ty` is rendered as the IR spells it (`i64`, `ptr`) because the reader is
/// about to look at the module.
pub fn expected_pointer_at(site: &'static str, ty: impl Display) -> String {
    format!(
        "{site}: expected a pointer SSA value, got {ty} \
         — sema invariant violated"
    )
}

/// A `StackDtor` for a class with no registered destructor. Sema's cleanup
/// pass emits it only for a class that has one, so the registry drifted from
/// the cleanup classifier.
pub fn stack_dtor_no_destructor(class: axle_hir_core::ids::TypeId) -> String {
    format!(
        "StackDtor reached codegen for class {:?} but no destructor \
         is registered — sema cleanup classifier drifted",
        class
    )
}

/// A `Direct` local (no slot, lives in SSA) without an initialiser; sema's
/// slot-class analysis should have marked a binding that can be uninitialised
/// on entry `Alloca`.
pub fn direct_local_no_initialiser(name: &str) -> String {
    format!(
        "Direct local `{}` must have an initialiser — sema invariant violated",
        name
    )
}

/// A teardown walking struct values in place was handed a type with no
/// element: the statement names an array release over something that is not
/// one.
pub const VALUE_SLOT_WALK_NOT_ARRAY: &str =
    "a per-slot struct teardown was asked of a type that is not an array — the \
     release statement and its operand's type disagree";

/// A teardown releasing the inner buffers of a `T[][]` was handed a type with
/// no element: the statement names an array release over something that is
/// not one.
pub const BUFFER_SLOT_WALK_NOT_ARRAY: &str =
    "a per-slot buffer release was asked of a type that is not an array — the \
     release statement and its operand's type disagree";

/// A release names an enum whose stamped teardown is missing, or names a variant
/// or a field the declaration does not have.
pub fn enum_teardown_unknown(enum_ty: TypeId) -> String {
    format!(
        "enum {:?} is released and its teardown does not match its \
         declaration — `hir_analyses::enum_teardown` stamps every enum that owns \
         a payload",
        enum_ty
    )
}

/// An enum payload is stamped with the release of a value laid out in place,
/// where the teardown holds the pointer it loaded out of the payload.
pub const ENUM_PAYLOAD_NOT_A_POINTER: &str =
    "an enum payload is stamped as a value released in place — a payload the enum \
     releases is always a pointer";
