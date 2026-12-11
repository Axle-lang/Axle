//! Labels of aggregate construction and teardown: tuples, enums, ranges, arrays and their headers.

pub const LL_STRUCT_INIT: &str = "struct.init";
pub const LL_STRUCT_LOAD: &str = "struct.load";

// ── Aggregates ───────────────────────────────────────────────────────────────
pub const LL_TUPLE_LOAD: &str = "tuple.load";
pub const LL_TUPLE_EXTRACT: &str = "tuple.elem";
pub const LL_ENUM_TAG: &str = "enum.tag";
pub const LL_ARR_LOAD: &str = "arr.load";
// ── Enum value construction / payload destructuring ──────────────────────────
pub const LL_ENUM_CTOR_ALLOCA: &str = "enum.ctor";
pub const LL_ENUM_TAG_GEP: &str = "enum.tag.ptr";
pub const LL_ENUM_PAYLOAD_GEP: &str = "enum.payload.ptr";
pub const LL_ENUM_FIELD_GEP: &str = "enum.field.ptr";
pub const LL_ENUM_CTOR_LOAD: &str = "enum.val";
pub const LL_ENUM_PAYLOAD_LOAD: &str = "enum.field";
pub const LL_ENUM_SPILL: &str = "enum.spill";
pub const LL_DROP_ENUM_CASE: &str = "drop_enum.case";
pub const LL_DROP_ENUM_CONT: &str = "drop_enum.cont";
/// `ptr == null` on a payload field's pointer before its teardown. A slot a
/// `match` binder took the payload out of holds null, and releases nothing.
pub const LL_DROP_ENUM_IS_NULL: &str = "drop_enum.is_null";
/// Case block of that guard, holding the field's actual release.
pub const LL_DROP_ENUM_NONNULL_BB: &str = "drop_enum.nonnull";
/// Reached by both edges of that guard, so the next field or the next case can
/// follow.
pub const LL_DROP_ENUM_FIELD_JOIN_BB: &str = "drop_enum.field.join";

// ── Range<T> struct lowering ─────────────────────────────────────────────────
pub const LL_RANGE_ALLOCA: &str = "range.tmp";
pub const LL_RANGE_START: &str = "range.start";
pub const LL_RANGE_END: &str = "range.end";
pub const LL_RANGE_INCL: &str = "range.incl";
pub const LL_RANGE_LOAD: &str = "range.load";

// ── `T[count]` / `T[count](value)` heap fill loop ────────────────────────────
pub const LL_ARR_FILL_COND: &str = "arr.fill.cond";
pub const LL_ARR_FILL_BODY: &str = "arr.fill.body";
pub const LL_ARR_FILL_EXIT: &str = "arr.fill.exit";
pub const LL_ARR_FILL_LATCH: &str = "arr.fill.latch";
pub const LL_ARR_FILL_I: &str = "arr.fill.i";
pub const LL_ARR_FILL_CUR: &str = "arr.fill.cur";
pub const LL_ARR_FILL_CMP: &str = "arr.fill.cmp";
pub const LL_ARR_FILL_GEP: &str = "arr.fill.gep";
pub const LL_ARR_FILL_NEXT: &str = "arr.fill.next";
// `alloc/array_free.rs::emit_element_walk` — the per-element
// cleanup loop emitted before `libc::free(arr)` when the element
// type carries an ownership header (refcount) or a destructor.
pub const LL_ARR_FREE_LEN_GEP: &str = "arr.free.len.gep";
pub const LL_ARR_FREE_LEN: &str = "arr.free.len";
pub const LL_ARR_FREE_CAP: &str = "arr.free.cap";
// `mem::new_array::emit_buffer_realloc` — a null old buffer must reach
// `realloc` unoffset, or the header walk-back turns it into a wild pointer.
pub const LL_REALLOC_OLD_IS_NULL: &str = "realloc.old.is_null";
pub const LL_REALLOC_OLD_BASE: &str = "realloc.old.base";
/// The first byte past the elements a grown zeroed buffer inherited.
pub const LL_REALLOC_TAIL_ADDR: &str = "realloc.tail.addr";
/// How many bytes of that grown buffer still owe a clear.
pub const LL_REALLOC_TAIL_LEN: &str = "realloc.tail.len";
pub const LL_REALLOC_PRESERVED_FLOOR: &str = "realloc.preserved.floor";
/// A zero read as the length of a null buffer a `realloc` replaces.
pub const LL_REALLOC_ZERO_LEN: &str = "realloc.zero.len";
/// The address that length is read from: the header's slot, or the zero.
pub const LL_REALLOC_OLD_LEN_ADDR: &str = "realloc.old.len.addr";
/// The old buffer's length, read through that address.
pub const LL_REALLOC_OLD_LEN: &str = "realloc.old.len";
pub const LL_ARR_FREE_I_SLOT: &str = "arr.free.i.slot";
pub const LL_ARR_FREE_IV: &str = "arr.free.iv";
pub const LL_ARR_FREE_IN_RANGE: &str = "arr.free.in_range";
pub const LL_ARR_FREE_SLOT_GEP: &str = "arr.free.slot.gep";
pub const LL_ARR_FREE_ELEM: &str = "arr.free.elem";
pub const LL_ARR_FREE_IS_NULL: &str = "arr.free.is_null";
pub const LL_ARR_FREE_NEXT: &str = "arr.free.next";
pub const LL_ARR_FREE_HEADER_BB: &str = "arr.free.header";
pub const LL_ARR_FREE_BODY_BB: &str = "arr.free.body";
pub const LL_ARR_FREE_CLEANUP_BB: &str = "arr.free.cleanup";
pub const LL_ARR_FREE_LATCH: &str = "arr.free.latch";
/// Where the two halves of the per-slot null test meet, before the
/// iteration's latch.
pub const LL_ARR_FREE_SLOT_DONE_BB: &str = "arr.free.slot.done";
pub const LL_ARR_FREE_EXIT_BB: &str = "arr.free.exit";
pub const LL_ARR_FREE_STRING_CALL: &str = "arr.free.string";
// Top-level null guard: a `FreeArray` on a null buffer (a zero-init'd,
// never-set array field, or a reclaim of a slot before its first store)
// must skip the header read and the `ptr - 16` base free — both are UB on
// null. `libc::free(NULL)` is a no-op, but the header GEP is not.
pub const LL_ARR_FREE_GUARD_NULL: &str = "arr.free.guard.null";
pub const LL_ARR_FREE_WORK_BB: &str = "arr.free.work";
pub const LL_ARR_FREE_DONE_BB: &str = "arr.free.done";
// ── `[a, ...b, c]` / `a + b` / `a.concat(b)` spread-copy (ArrayConcat) ───────
// `aggregates::array::concat` — the fresh runtime-sized buffer, the
// per-spread element-copy loop, and the running write cursor.
pub const LL_CONCAT_TOTAL: &str = "concat.total";
pub const LL_CONCAT_SPREAD_LEN: &str = "concat.spread.len";
pub const LL_CONCAT_LEN_GEP: &str = "concat.len.gep";
pub const LL_CONCAT_ONE_GEP: &str = "concat.one.gep";
pub const LL_CONCAT_CURSOR_ADD: &str = "concat.cursor.add";
pub const LL_CONCAT_SRC_SPILL: &str = "concat.src.spill";
pub const LL_CONCAT_J_SLOT: &str = "concat.j.slot";
pub const LL_CONCAT_JV: &str = "concat.jv";
pub const LL_CONCAT_IN_RANGE: &str = "concat.in_range";
pub const LL_CONCAT_DST_IDX: &str = "concat.dst.idx";
pub const LL_CONCAT_SRC_GEP: &str = "concat.src.gep";
pub const LL_CONCAT_DST_GEP: &str = "concat.dst.gep";
pub const LL_CONCAT_J_NEXT: &str = "concat.j.next";
pub const LL_CONCAT_ELEM: &str = "concat.elem";
pub const LL_CONCAT_COND_BB: &str = "concat.cond";
pub const LL_CONCAT_BODY_BB: &str = "concat.body";
pub const LL_CONCAT_EXIT_BB: &str = "concat.exit";
pub const LL_CONCAT_LATCH: &str = "concat.latch";
// Single-slot reclaim (`mem/reclaim_slot.rs`): drop the displaced element
// of an owned collection slot before a mutator overwrites it. One
// iteration of the `arr.free` walk (null-skip + per-slot cleanup), so the
// vocabulary mirrors `LL_ARR_FREE_*` under its own prefix.
pub const LL_RECLAIM_IS_NULL: &str = "reclaim.is_null";
pub const LL_RECLAIM_CLEANUP_BB: &str = "reclaim.cleanup";
pub const LL_RECLAIM_CONT_BB: &str = "reclaim.cont";
// Memset fast path (`fill_heap_buffer` → `emit_memset_fill`): the
// element count widened to `i64` and the resulting byte count fed
// to `llvm.memset`. Distinct from `LL_ARR_FILL_*` so the two
// emission paths produce non-clashing IR names.
pub const LL_ARR_FILL_COUNT_I64: &str = "arr.fill.count.i64";
pub const LL_ARR_FILL_BYTES: &str = "arr.fill.bytes";

// Dynamic-array length header (`mem/new_array.rs`): the
// `[ i64 capacity | i64 length ]` prefix written ahead of the user
// buffer, and the base-pointer recovery the free paths use to
// release the real libc allocation (`user_ptr + ARRAY_CAP_OFFSET`).
pub const LL_ARR_COUNT_I64: &str = "arr.count.i64";
pub const LL_ARR_HDR_CAP_GEP: &str = "arr.hdr.cap.gep";
pub const LL_ARR_HDR_LEN_GEP: &str = "arr.hdr.len.gep";
pub const LL_ARR_HDR_LEN_LOAD: &str = "arr.hdr.len.load";
pub const LL_ARR_HDR_USER_GEP: &str = "arr.hdr.user.gep";
/// The elements of a `Shared<T[]>`, past the array header its handle addresses.
pub const LL_SHARED_ARRAY_PAYLOAD: &str = "shared.arr.payload";
pub const LL_ARR_HDR_BASE_GEP: &str = "arr.hdr.base.gep";

// Load of the backing-storage pointer for a static-array argument that
// arrived by pointer and was spilled to a param alloca. Distinct from
// `LL_HEAP_PTR_LOAD` (a real heap payload load) so the IR dump names the
// pointer for what it is — an argument backing store, possibly stack/inline.
pub const LL_ARRAY_ARG_PTR_LOAD: &str = "array.arg.ptr.load";

/// The aggregate a static-array parameter's pointer is read through when the
/// array is consumed as a value.
pub const LL_ARRAY_PARAM_VALUE_LOAD: &str = "array.param.value.load";

// ── Heap-pointer dereference (loaded payload of a `HeapOwned<T>` local) ──────
pub const LL_HEAP_PTR_LOAD: &str = "heap.ptr.load";
/// The `ptrtoint` a slot that holds an address as an integer takes.
pub const LL_HANDLE_PTR_AS_INT: &str = "handle.ptr.as.int";

// ── Module-local globals holding the 128-bit process-random hash key ─────────
// (`k0` = lo, `k1` = hi). Written once from `main`'s prologue by
// `builtins::hash::emit_hash_seed_init`; read by every inline integer-key
// hash and passed to the string backend. Internal linkage so the symbols
// can't collide across Axle binaries linked into one address space.
pub const LL_HASH_SEED_LO: &str = "axle_hash_seed_lo";
pub const LL_HASH_SEED_HI: &str = "axle_hash_seed_hi";
/// The invariant group shared by the seed store in `main`'s prologue and every
/// load of either seed global.
pub const LL_HASH_SEED_GROUP: &str = "axle.hash_seed";

/// The abort `sortKey` emits for an operand type with no radix key.
pub const LL_SORT_KEY_NON_RADIX_ABORT: &str = "sortkey.nonradix.abort";
