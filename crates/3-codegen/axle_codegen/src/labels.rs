//! Every name codegen hands to LLVM that is not a runtime ABI symbol.
//!
//! Three kinds live here, and the difference matters to a reader chasing one:
//!
//! * **Value and basic-block labels** — the `name` argument of a kernel
//!   builder call. Cosmetic to the linker, load-bearing to a reader of an
//!   `--emit=llvm` dump and to the IR-shape guards that assert on it, which
//!   is why two guards must never share a spelling (LLVM renames the second).
//! * **`llvm.*` intrinsic symbols** — resolved by LLVM itself, so a
//!   misspelling is an undefined symbol rather than an ugly dump. The
//!   width-parametric ones are *stems*: the call site's width is joined on by
//!   `axle_codegen_kernel::intrinsics::int_intrinsic_symbol`.
//! * **ELF section names** — read by the linker's `--gc-sections`.
//!
//! Runtime ABI symbols (`__axle_*`, `axle_*`) are **not** here: they are
//! `axle_common::abi`'s, because the runtime and the compiler must agree on
//! them (CONV-005). This file is the compiler's own vocabulary, which nothing
//! outside the back end reads.
//!
//! Sections below follow the language taxonomy `hir_codegen/`'s folders use
//! (allocation, control flow, aggregates, loops, exceptions, concurrency, …),
//! so a subsystem's labels are found by the construct they lower, not by
//! scanning. Constants are named `LL_<CONTEXT>` — no dots in a Rust ident, so
//! the dots survive only inside the string, where a `.ll` dump reads them.

use axle_common::abi::llvm_md;

use axle_codegen_kernel::bounds::{GuardLabels, SplitLabels};
use axle_codegen_kernel::module::vector_intrinsic_symbol;

// ── Allocation ──────────────────────────────────────────────────────────────
pub const LL_STACK_ALLOC: &str = "stack.alloc";
/// The `axle_arena_push_finalizer` call handing one arena object's destructor
/// to the allocator. Void, so the name is on the call site rather than a value.
pub const LL_ARENA_PUSH_FINALIZER: &str = "arena.push.finalizer";
/// The captured registration count an arena scope rewinds its finalizers to.
pub const LL_ARENA_FINALIZER_MARK: &str = "arena.final.mark";
/// The `axle_arena_run_finalizers_to` call on an arena scope's exit edge.
pub const LL_ARENA_RUN_FINALIZERS: &str = "arena.run.finalizers";
pub const LL_SHARED_ALLOC: &str = "shared.alloc";
/// The `@axle_arena_cursor` load feeding the inlined mark's pack.
/// Distinct from [`LL_ARENA_CUR_LOAD`] (the bump prologue's own load)
/// so the two sites stay tellable apart in a dumped module.
pub const LL_ARENA_MARK_CUR_LOAD: &str = "arena.mark.cur";
/// The entry `alloca` holding the bump cursor (mem2reg-promoted); the fast
/// path bumps it instead of the `@axle_arena_cursor` thread-local.
pub const LL_ARENA_CURSOR_SLOT: &str = "arena.cursor.slot";
/// Entry-block slot holding the active chunk's base pointer — the hoisted
/// counterpart of the `@axle_arena_chunk_base` thread-local load.
pub const LL_ARENA_BASE_SLOT: &str = "arena.base.slot";
/// Entry-block slot holding the active chunk's offset cap — paired with
/// [`LL_ARENA_BASE_SLOT`], never refilled apart from it.
pub const LL_ARENA_END_SLOT: &str = "arena.end.slot";
/// Cold scratch alloca for `axle_arena_alloc_slow`'s cursor out-param, copied
/// into the slot with a plain store so the slot's address never escapes.
pub const LL_ARENA_SLOW_CUR: &str = "arena.slow.cur";
/// The inlined mark pack `(chunks<<48)|(bigs<<32)|(cursor&0xFFFFFFFF)` result.
pub const LL_ARENA_MARK_PACK: &str = "arena.mark.pack";
pub const LL_ARENA_RESET_TO_MARK_CALL: &str = "arena.reset.to.mark";
/// The inlined reset fast-path predicate: current chunk/big counts still equal
/// the marked ones, so the reset is a bare cursor store (no chunk/big to free).
pub const LL_ARENA_RESET_UNCHANGED: &str = "arena.reset.unchanged";
pub const LL_ARENA_RESET_FAST_BB: &str = "arena.reset.fast";
pub const LL_ARENA_RESET_SLOW_BB: &str = "arena.reset.slow";
pub const LL_ARENA_RESET_DONE_BB: &str = "arena.reset.done";
// Basic-block / SSA names emitted by the inlined arena fast-path
// (`alloc::arena_inline::emit_arena_alloc`). Centralised here so
// the IR vocabulary stays consistent and grep-able.
pub const LL_ARENA_FAST_BB: &str = "arena.fast";
pub const LL_ARENA_SLOW_BB: &str = "arena.slow";
pub const LL_ARENA_DONE_BB: &str = "arena.done";
pub const LL_ARENA_CUR_LOAD: &str = "arena.cur";
pub const LL_ARENA_CUR_BUMPED: &str = "arena.cur.bumped";
pub const LL_ARENA_ALIGNED: &str = "arena.aligned";
pub const LL_ARENA_NEW_CUR: &str = "arena.new.cur";
pub const LL_ARENA_END_LOAD: &str = "arena.end";
pub const LL_ARENA_FITS: &str = "arena.fits";
pub const LL_ARENA_BASE_LOAD: &str = "arena.base";
pub const LL_ARENA_BASE_NONNULL: &str = "arena.base.nonnull";
pub const LL_ARENA_FAST_PTR: &str = "arena.fast.ptr";
pub const LL_ARENA_SLOW_PTR: &str = "arena.slow.ptr";
// The slow path's refusal check (`alloc::arena_alloc::ARENA_REFUSAL`): the
// null compare, the aborting block, the continuation, the abort call.
pub const LL_ARENA_SLOW_NULL: &str = "arena.slow.null";
pub const LL_ARENA_SLOW_NULL_PANIC: &str = "arena.slow.null.panic";
pub const LL_ARENA_SLOW_NULL_OK: &str = "arena.slow.null.ok";
pub const LL_ARENA_SLOW_NULL_ABORT: &str = "arena.slow.null.abort";
pub const LL_ARENA_PHI: &str = "arena.alloc";
/// The program's four arena operations (`alloc/arena_ops.rs`). Each `SAVE_*` /
/// `LOAD_*` names the word it moves, spelled apart so a dump tells a `save`
/// from a `load` of the same word; the GEPs between carry [`LL_NOOP`].
pub const LL_ARENA_OPS_SAVE_CURSOR: &str = "arena.ops.save.cursor";
pub const LL_ARENA_OPS_SAVE_CHUNK_BASE: &str = "arena.ops.save.chunk.base";
pub const LL_ARENA_OPS_SAVE_CHUNK_END: &str = "arena.ops.save.chunk.end";
pub const LL_ARENA_OPS_SAVE_CHUNKS_LEN: &str = "arena.ops.save.chunks.len";
pub const LL_ARENA_OPS_SAVE_BIGS_LEN: &str = "arena.ops.save.bigs.len";
pub const LL_ARENA_OPS_LOAD_CURSOR: &str = "arena.ops.load.cursor";
pub const LL_ARENA_OPS_LOAD_CHUNK_BASE: &str = "arena.ops.load.chunk.base";
pub const LL_ARENA_OPS_LOAD_CHUNK_END: &str = "arena.ops.load.chunk.end";
pub const LL_ARENA_OPS_LOAD_CHUNKS_LEN: &str = "arena.ops.load.chunks.len";
pub const LL_ARENA_OPS_LOAD_BIGS_LEN: &str = "arena.ops.load.bigs.len";
/// The `free` handing one blob back, and the prologue call registering the
/// four operations with the runtime.
pub const LL_ARENA_OPS_BLOB_FREE: &str = "arena.ops.blob.free";
pub const LL_ARENA_OPS_REGISTER_CALL: &str = "arena.ops.register";
pub const LL_MALLOC_ARR: &str = "malloc.arr";
/// Empty label for void-returning runtime hint calls (THP advice,
/// allocator metadata, …). LLVM accepts the empty string and won't
/// allocate an SSA name for the call instruction.
pub const LL_NOOP: &str = "";
pub const LL_ARR_SIZE_CMP: &str = "arr.size.cmp";
pub const LL_ARR_SIZE_PANIC: &str = "arr.size.panic";
pub const LL_ARR_SIZE_OK: &str = "arr.size.ok";
pub const LL_ARR_SIZE_ABORT: &str = "arr.size.abort";
// Dynamic-array byte-size overflow guard: `count * sizeof(T) + header`
// computed with the checked-arithmetic intrinsics so a wrapping product
// aborts instead of under-allocating (heap corruption on the next write).
pub const LL_UMUL_OVF_I64: &str = "llvm.umul.with.overflow.i64";
pub const LL_UADD_OVF_I64: &str = "llvm.uadd.with.overflow.i64";
pub const LL_ARR_SIZE_MUL: &str = "arr.size.mul";
pub const LL_ARR_SIZE_MUL_VAL: &str = "arr.size.mul.val";
pub const LL_ARR_SIZE_MUL_OVF: &str = "arr.size.mul.ovf";
pub const LL_ARR_SIZE_ADD: &str = "arr.size.add";
pub const LL_ARR_SIZE_ADD_VAL: &str = "arr.size.add.val";
pub const LL_ARR_SIZE_ADD_OVF: &str = "arr.size.add.ovf";
pub const LL_ARR_SIZE_OVF_OR: &str = "arr.size.ovf.or";
pub const LL_ARR_ALLOC_NULL: &str = "arr.alloc.null";
pub const LL_ARR_ALLOC_NULL_PANIC: &str = "arr.alloc.null.panic";
pub const LL_ARR_ALLOC_NULL_OK: &str = "arr.alloc.null.ok";
pub const LL_ARR_ALLOC_NULL_ABORT: &str = "arr.alloc.null.abort";
pub const LL_ARR_SIZE_OVF_PANIC: &str = "arr.size.ovf.panic";
pub const LL_ARR_SIZE_OVF_OK: &str = "arr.size.ovf.ok";
pub const LL_ARR_SIZE_OVF_ABORT: &str = "arr.size.ovf.abort";
pub const LL_IDX_BOUNDS_CMP: &str = "idx.bounds.cmp";
/// The four names of an array-bounds guard, as one value: every guard that
/// aborts through `axle_panic_oob` reads the same compare, blocks and call.
pub const IDX_BOUNDS_GUARD: GuardLabels<'static> = GuardLabels {
    compare: LL_IDX_BOUNDS_CMP,
    split: SplitLabels {
        abort_block: "idx.bounds.panic",
        ok_block: "idx.bounds.ok",
    },
    abort_call: "idx.bounds.oob",
};
/// The blocks a hoisted precheck wraps its guards in: `idx.nonvacuous` runs
/// them, `idx.nonvacuous.join` is where a loop that never runs skips them.
pub const LL_IDX_NONVACUOUS_BB: &str = "idx.nonvacuous";
pub const LL_IDX_NONVACUOUS_JOIN_BB: &str = "idx.nonvacuous.join";
/// The values a hoisted precheck forms over the nest it covers: each level's
/// last iteration number, and the lowest and highest index the group reaches.
pub const LL_IDX_SPAN_LAST: &str = "idx.span.last";
pub const LL_IDX_SPAN_MIN: &str = "idx.span.min";
pub const LL_IDX_SPAN_MAX: &str = "idx.span.max";
/// A checked bulk copy's report: the shorter of its two lengths, and the
/// index the loop it replaced would have stopped at.
pub const LL_BULK_SHORTER: &str = "bulk.shorter";
pub const LL_BULK_REPORTED: &str = "bulk.reported";
/// A word access into a byte buffer: the buffer's base, the span guard's
/// operands, and the load or store itself.
pub const LL_WORD_BASE: &str = "word.base";
pub const LL_WORD_SPAN: &str = "word.span";
pub const LL_WORD: &str = "word";
/// The checked-narrowing guard a `narrowChecked<T>(x)` emits: one compare
/// per bound the source can miss, each with its own abort block.
pub const LL_NARROW_LO_CMP: &str = "narrow.lo.cmp";
pub const LL_NARROW_HI_CMP: &str = "narrow.hi.cmp";
pub const LL_NARROW_PANIC: &str = "narrow.panic";
pub const LL_NARROW_OK: &str = "narrow.ok";
pub const LL_NARROW_CALL: &str = "narrow.trap";
// Dynamic-array bounds guard: GEP to the `[ capacity | length ]`
// header's length slot (`ptr - 8`) and the `!invariant.load` of it.
pub const LL_IDX_LEN_GEP: &str = "idx.len.gep";
pub const LL_IDX_LEN_LOAD: &str = "idx.len";

// ── Signed div / rem runtime guard ───────────────────────────────────────────
pub const LL_SDIV_GUARD_RZERO: &str = "sdiv.guard.rzero";
pub const LL_SDIV_GUARD_RNEG1: &str = "sdiv.guard.rneg1";
pub const LL_SDIV_GUARD_LMIN: &str = "sdiv.guard.lmin";
pub const LL_SDIV_GUARD_OVF: &str = "sdiv.guard.ovf";
pub const LL_SDIV_GUARD_BAD: &str = "sdiv.guard.bad";
pub const LL_SDIV_GUARD_PANIC: &str = "sdiv.guard.panic";
pub const LL_SDIV_GUARD_OK: &str = "sdiv.guard.ok";
pub const LL_SDIV_GUARD_ABORT: &str = "sdiv.guard.abort";

// ── Unsigned div / rem runtime guard (divisor == 0 → abort) ──────────────────
// The unsigned form has no `INT_MIN / -1` overflow shape, so it carries the
// zero-divisor clause alone.
pub const LL_UDIV_GUARD_RZERO: &str = "udiv.guard.rzero";
pub const LL_UDIV_GUARD_PANIC: &str = "udiv.guard.panic";
pub const LL_UDIV_GUARD_OK: &str = "udiv.guard.ok";
pub const LL_UDIV_GUARD_ABORT: &str = "udiv.guard.abort";

// ── Float div / rem runtime guard (divisor == 0.0 → abort) ───────────────────
pub const LL_FDIV_GUARD_RZERO: &str = "fdiv.guard.rzero";
pub const LL_FDIV_GUARD_PANIC: &str = "fdiv.guard.panic";
pub const LL_FDIV_GUARD_OK: &str = "fdiv.guard.ok";
pub const LL_FDIV_GUARD_ABORT: &str = "fdiv.guard.abort";

// ── Vector div / rem runtime guard (any lane divisor bad → abort) ────────────
pub const LL_VDIV_GUARD_RZERO: &str = "vdiv.guard.rzero";
pub const LL_VDIV_GUARD_RNEG1: &str = "vdiv.guard.rneg1";
pub const LL_VDIV_GUARD_LMIN: &str = "vdiv.guard.lmin";
pub const LL_VDIV_GUARD_OVF: &str = "vdiv.guard.ovf";
pub const LL_VDIV_GUARD_BAD: &str = "vdiv.guard.bad";
pub const LL_VDIV_GUARD_ANY: &str = "vdiv.guard.any";
pub const LL_VDIV_GUARD_PANIC: &str = "vdiv.guard.panic";
pub const LL_VDIV_GUARD_OK: &str = "vdiv.guard.ok";
pub const LL_VDIV_GUARD_ABORT: &str = "vdiv.guard.abort";

// Codegen-synthesised panic message (axle_panic_msg).
pub const LL_PANIC_MSG_CSTR: &str = "panic.cstr";
pub const LL_STRUCT_INIT: &str = "struct.init";
pub const LL_STRUCT_LOAD: &str = "struct.load";

// ── Constructor / destructor ─────────────────────────────────────────────────
pub const LL_CTOR_CALL: &str = "ctor";

// ── Function / entry ─────────────────────────────────────────────────────────
pub const LL_ENTRY_BB: &str = "entry";

/// The profiler's entry-block slot holding the shadow-stack depth a function
/// must unwind to, and the two calls that write and read it.
pub const LL_PROF_DEPTH_SLOT: &str = "prof.depth";
pub const LL_PROF_ENTER: &str = "prof.enter";
pub const LL_PROF_EXIT: &str = "prof.exit";
pub const LL_CALL: &str = "call";

// ── Function values (fat pointer `{ ptr code, ptr env }`) ────────────────────
// A first-class function value lowers to a two-pointer struct; the
// `FnValue` site builds it and the indirect-call site tears it apart.
/// The `code` half extracted from a fat function value before an
/// indirect call (`extractvalue %fnval, 0`).
pub const LL_FNVAL_CODE: &str = "fnval.code";
/// The `env` half extracted from a fat function value — passed as the
/// leading argument of the env-leading indirect call
/// (`extractvalue %fnval, 1`).
pub const LL_FNVAL_ENV: &str = "fnval.env";
/// A capturing closure's assembled fat value (`{ code, env }`).
pub const LL_CLOSURE_VALUE: &str = "closure";
/// The freshly-allocated closure environment pointer (stack alloca or
/// heap malloc) before the captures are stored into it.
pub const LL_CLOSURE_ENV: &str = "closure.env";
/// GEP to the `i`-th field of a closure environment struct.
pub fn ll_closure_env_gep(i: u32) -> String {
    format!("closure.env.gep.{i}")
}
/// Load of the `i`-th capture out of the current function's environment.
pub fn ll_closure_env_load(i: u32) -> String {
    format!("closure.env.load.{i}")
}

// ── Index / aggregates ───────────────────────────────────────────────────────
pub const LL_INDEX_GEP: &str = "idx";
/// The address of an element whose index nothing bounds — a scalar
/// `HeapOwned<T>` or a raw `ptr<T>` addressed as a buffer.
///
/// It replaces the site's own label rather than decorating it, so the
/// un-promised address is recognisable in the IR by name. That matters twice:
/// a reader lands on the one GEP in a module that carries no `inbounds` and
/// can see at once that the omission was decided rather than dropped, and the
/// corpus gate that requires `inbounds` everywhere else has a marker to exempt
/// instead of a directory to trust.
pub const LL_UNBOUNDED_INDEX_GEP: &str = "idx.unbounded";
pub const LL_TUPLE_ALLOCA: &str = "tuple";
pub const LL_ARRAY_ALLOCA: &str = "arr";
/// The entry-block slot behind a `malloc<T>(k)` buffer sema kept in the frame:
/// the `[capacity|length]` header and the data, as one region.
pub const LL_FRAME_ARRAY_REGION: &str = "frame.arr";

// ── Synchronized ─────────────────────────────────────────────────────────────
/// The lock operand, spilled to a slot when it is not already addressable.
pub const LL_SYNC_LOCK: &str = "sync.lock";
/// The `axle_mutex_{lock,unlock}` call — on the body's entry edge and on
/// every exit edge the cleanup dispatcher walks, so one name covers both.
pub const LL_SYNC_CALL: &str = "sync.call";

// ── Field / receiver ─────────────────────────────────────────────────────────
pub const LL_RECV_TMP: &str = "recv.tmp";
pub const LL_LV_RECV_TMP: &str = "lv.recv.tmp";
pub const LL_LV_ARR_TMP: &str = "lv.arr.tmp";
pub const LL_ARR_TMP: &str = "arr.tmp";
pub const LL_FIELD_LOAD: &str = "f.load";
pub const LL_IDX_LOAD: &str = "idx.load";
/// `icmp sge %arg, lo` feeding `@llvm.assume` on a call argument whose
/// stamped `ProvenRange` bounds it below by a non-negative `lo`, so an inlined
/// accessor's `index < 0` guard folds away.
pub const LL_IDX_NONNEG: &str = "idx.nonneg";
/// `icmp sle %arg, hi` feeding a second `@llvm.assume` when the same
/// `ProvenRange` also carries a finite upper bound, so an inlined accessor's
/// upper-bounds guard folds away too.
pub const LL_IDX_UPPER_BOUND: &str = "idx.upper_bound";
pub const LL_SELF_LOAD: &str = "self.load";

// ── Match ────────────────────────────────────────────────────────────────────
pub const LL_MATCH_MERGE: &str = "match.merge";
pub const LL_MATCH_SLOT: &str = "match.slot";
pub const LL_MATCH_EQ: &str = "match.eq";
// Distinct names for the boolean folds / coercion a match pattern emits,
// so an `--emit=llvm` dump reads a conjunction / disjunction / null-test /
// width-cast for what it is instead of a misleading `match.eq`.
pub const LL_MATCH_AND: &str = "match.and";
pub const LL_MATCH_OR: &str = "match.or";
pub const LL_MATCH_IS_NULL: &str = "match.is_null";
pub const LL_MATCH_COERCE: &str = "match.coerce";
pub const LL_MATCH_VAL: &str = "match.val";
pub const LL_MATCH_BIND: &str = "match.bind";
pub const LL_MATCH_NONEXHAUSTIVE_ABORT: &str = "match.nonexhaustive.abort";

// ── Trait dispatch (RTTI switch on the receiver's `__type_id`) ───────────
pub const LL_TRAIT_TAG_LOAD: &str = "trait.tag";
pub const LL_TRAIT_DISPATCH_SLOT: &str = "trait.slot";
pub const LL_TRAIT_DISPATCH_MERGE: &str = "trait.merge";
pub const LL_TRAIT_DISPATCH_DEFAULT: &str = "trait.default";
pub const LL_TRAIT_DISPATCH_VAL: &str = "trait.val";
/// Call-site label for the `axle_panic_msg` abort emitted on the
/// switch's default arm (a receiver tag outside the implementor set —
/// `trait_dispatch_rows` drift).
pub const LL_TRAIT_DISPATCH_ABORT: &str = "trait.dispatch.abort";

/// Base name for a trait-dispatch case block. `TagSwitch` appends the arm's
/// index, so the blocks read `trait.case.0`, `trait.case.1`, … in the order
/// the implementor rows were opened.
pub const LL_TRAIT_CASE: &str = "trait.case";

// ── SafeField (`?.`) ─────────────────────────────────────────────────────────
pub const LL_SAFE_SLOT: &str = "safe.slot";
pub const LL_SAFE_LOAD: &str = "safe.load";
pub const LL_SAFE_MERGE: &str = "safe.merge";
pub const LL_SAFE_ISNULL: &str = "safe.isnull";
pub const LL_SAFE_VAL: &str = "safe.val";

// ── String ───────────────────────────────────────────────────────────────────
pub const LL_STR_CONCAT: &str = "str.concat";
/// Variadic string-concat (`axle_string_concat_n`): the `[N x ptr]` parts
/// array alloca and the runtime call producing the joined owned string.
pub const LL_STR_CONCAT_N_PARTS: &str = "str.concat.parts";
pub const LL_STR_CONCAT_N_CALL: &str = "str.concat.n";
// ── String clone (the container element acquisition) ─────────────────────────
// The inlined copy: header read, `malloc`, `memcpy`, NUL. `LL_STR_CLONE_CALL`
// names the cold fallback to `axle_string_clone`, which owns the OOM contract.
pub const LL_STR_CLONE_HDR_BB: &str = "str.clone.hdr";
pub const LL_STR_CLONE_HDR: &str = "str.clone.hdr.ptr";
pub const LL_STR_CLONE_RAW: &str = "str.clone.hdr.raw";
pub const LL_STR_CLONE_LEN: &str = "str.clone.len";
pub const LL_STR_CLONE_FITS: &str = "str.clone.fits";
pub const LL_STR_CLONE_TOTAL: &str = "str.clone.total";
pub const LL_STR_CLONE_BASE: &str = "str.clone.base";
/// `src != null` — the OOM-sentinel guard on the source.
pub const LL_STR_CLONE_GOT: &str = "str.clone.got";
/// `malloc(…) != null` — distinct from [`LL_STR_CLONE_GOT`] on purpose: two
/// guards sharing one label make LLVM rename the second, which leaves the IR
/// guard asserting on a name that moves with the module.
pub const LL_STR_CLONE_ALLOCATED: &str = "str.clone.allocated";
pub const LL_STR_CLONE_DATA: &str = "str.clone.data";
pub const LL_STR_CLONE_END: &str = "str.clone.end";
pub const LL_STR_CLONE_FAST_BB: &str = "str.clone.fast";
pub const LL_STR_CLONE_COPY_BB: &str = "str.clone.copy";
pub const LL_STR_CLONE_SLOW_BB: &str = "str.clone.slow";
pub const LL_STR_CLONE_DONE_BB: &str = "str.clone.done";
pub const LL_STR_CLONE_PHI: &str = "str.clone.ptr";
/// The cold `axle_string_clone` fallback call — reached when the payload
/// exceeds [`axle_common::limits::STRING_MAX_PAYLOAD_BYTES`] or `malloc`
/// returns null, so the runtime raises rather than codegen faulting.
pub const LL_STR_CLONE_CALL: &str = "str.clone";

// ── Control flow ─────────────────────────────────────────────────────────────
pub const LL_IF_THEN: &str = "if.then";
pub const LL_IF_ELSE: &str = "if.else";
pub const LL_IF_MERGE: &str = "if.merge";
pub const LL_IFX_THEN: &str = "ifx.then";
pub const LL_IFX_ELSE: &str = "ifx.else";
pub const LL_IFX_MERGE: &str = "ifx.merge";
pub const LL_IFX_PHI: &str = "ifx.phi";

/// Null-coalesce diamond — `lhs ?? rhs` builds a single
/// `is_null lhs` check and routes through these labels for
/// readability in the emitted IR (the value flows phi-style at
/// `ifx.merge`).
pub const LL_COALESCE_IS_NULL: &str = "coalesce.is_null";
/// Branchless `lhs ?? rhs` result — `select present, lhs, rhs`. Emitted
/// when sema stamps `NullCoalesce.branchless` (the fallback is
/// side-effect-free and non-trapping), so no diamond / phi is built.
pub const LL_COALESCE_SELECT: &str = "coalesce.select";
/// Tagged `Nullable<value-primitive>` `{ i1 present, T value }` field
/// accesses — the present flag, the payload, and the `!present` test the
/// `== null` compare / `??` coalesce read back.
pub const LL_NULLABLE_PRESENT: &str = "nullable.present";
pub const LL_NULLABLE_VALUE: &str = "nullable.value";
pub const LL_NULLABLE_IS_NULL: &str = "nullable.is_null";
/// Two-tagged-nullable compare folds: both-present conjunction, the
/// neither-present test, and the `select`s that pick the payload compare
/// vs the one-sided constant — named apart from `nullable.is_null` so the
/// IR dump distinguishes them.
pub const LL_NULLABLE_BOTH_PRESENT: &str = "nullable.both_present";
pub const LL_NULLABLE_NEITHER: &str = "nullable.neither";
pub const LL_NULLABLE_SELECT: &str = "nullable.select";
/// `string | null == string` content compare: the present-guarded
/// `__stringEquals` call lives in its own block so a null receiver
/// never reaches the dereferencing native, and the result merges via a
/// phi (absent → not equal).
pub const LL_NULLABLE_STREQ: &str = "nullable.streq";
pub const LL_NULLABLE_STREQ_MERGE: &str = "nullable.streq.merge";
pub const LL_WHILE_HEADER: &str = "while.header";
pub const LL_WHILE_BODY: &str = "while.body";
pub const LL_WHILE_EXIT: &str = "while.exit";
pub const LL_FOR_HEADER: &str = "for.header";
pub const LL_FOR_BODY: &str = "for.body";
pub const LL_FOR_UPDATE: &str = "for.update";
/// Synthetic block emitted when a `for-of` body self-terminates on
/// every path (no fall-through to wire the increment to). Holds the
/// induction `i + 1` and a back-edge to the header so the header phi
/// stays well-formed; the block itself is unreachable from the
/// function entry and gets DCE'd at -O2+.
pub const LL_FOR_UPDATE_DEAD: &str = "for.update.dead";
pub const LL_FOR_EXIT: &str = "for.exit";
pub const LL_LOOP_IND_LOAD: &str = "loop.i.load";
pub const LL_LOOP_IND_CMP: &str = "loop.i.cmp";
pub const LL_LOOP_IND_INC: &str = "loop.i.inc";
/// `__string_byte_len`'s length-header read — the pointer stepped
/// back onto the header, the raw `i64` load, and the length left
/// once the static-literal tag is masked off.
pub const LL_STRLEN_HEADER_PTR: &str = "strlen.header.ptr";
pub const LL_STRLEN_HEADER_LOAD: &str = "strlen.header.raw";
pub const LL_STRLEN_LEN: &str = "strlen.len";
pub const LL_DO_BODY: &str = "do.body";
pub const LL_DO_COND: &str = "do.cond";
pub const LL_DO_EXIT: &str = "do.exit";
pub const LL_LOGIC_RHS: &str = "logic.rhs";
pub const LL_LOGIC_MERGE: &str = "logic.merge";
pub const LL_LOGIC_PHI: &str = "logic.phi";

// ── I/O ──────────────────────────────────────────────────────────────────────
pub const LL_PRINT_SEXT: &str = "print.sext";
/// The format string a nullable argument selects: its type's, or `null`.
pub const LL_PRINT_NULL_FMT: &str = "print.null.fmt";
/// The payload a nullable argument passes — zeroed when absent, so no undef
/// crosses the call boundary.
pub const LL_PRINT_NULL_VALUE: &str = "print.null.value";
/// The `i1` that is true when a nullable print argument holds no value.
pub const LL_PRINT_IS_NULL: &str = "print.is.null";
pub const LL_PRINT_ZEXT: &str = "print.zext";
pub const LL_PRINT_FPEXT: &str = "print.fpext";
pub const LL_PTR_INT: &str = "ptr.int";
pub const LL_PRINTLN_NL: &str = "println.nl";

// ── Assignment / lvalue ──────────────────────────────────────────────────────
pub const LL_LV_IDX: &str = "lv.idx";

/// Temporary holding a prefetched array's base pointer.
pub const LL_PREFETCH_TMP: &str = "prefetch.arr";
/// The address of a prefetched element — the `getelementptr` itself, which is
/// the operand handed to `llvm.prefetch`. Two gates read this spelling to tell
/// that address apart from every other: `axle_cli`'s `gather_prefetch_opt`
/// asserts it carries no `inbounds`, and the corpus-wide `inbounds` gate in
/// `axle_codegen`'s `kernel_engine_adoption` exempts it on the strength of that.
pub const LL_PREFETCH_IDX: &str = "prefetch.idx";
/// Extent of the prefetched table in bytes — its stamped element count scaled
/// by the element width, the left-hand side of the size test.
pub const LL_PREFETCH_BYTES: &str = "prefetch.bytes";
/// The host's last-level cache size, as answered by the runtime.
pub const LL_PREFETCH_LLC: &str = "prefetch.llc";
/// "This table does not fit in the host's last-level cache."
pub const LL_PREFETCH_BIG: &str = "prefetch.big";
/// The block holding the hint — entered only when the size test passes.
pub const LL_PREFETCH_HINT_BB: &str = "prefetch.hint";
/// Where both sides of the size test rejoin.
pub const LL_PREFETCH_CONT_BB: &str = "prefetch.cont";

/// The ABI size of one array element, as the `i64` a bulk memory op multiplies
/// its count by.
pub const LL_ELEM_SIZE: &str = "elem.size";
/// The ABI size of the box a composite `await` result is returned in.
pub const LL_AWAIT_BOX_SIZE: &str = "await.box.size";
/// The same, for the box a spawned task's composite return travels in.
pub const LL_SPAWN_RET_BOX_SIZE: &str = "spawn.ret.box.size";
/// The ABI size of a coroutine frame.
pub const LL_CORO_FRAME_SIZE: &str = "coro.frame.size";
/// The ABI size of a join frame.
pub const LL_JOIN_FRAME_SIZE: &str = "join.frame.size";
/// The ABI size of a spawn call's packed argument struct.
pub const LL_SPAWN_ARGS_SIZE: &str = "spawn.args.size";
pub const LL_CPD_LOAD: &str = "cpd.load";
pub const LL_ID_LOAD: &str = "id.load";
pub const LL_ADDROF_TMP: &str = "addrof.tmp";

// ── Memory ───────────────────────────────────────────────────────────────────
pub const LL_FREE_CALL: &str = "free.call";
pub const LL_THROW_CALL: &str = "throw.call";
pub const LL_THROW_MSG: &str = "throw.msg";
/// Call site freeing a caught exception object at a catch handler exit that
/// abandons it — its normal-completion edge, an abrupt `return` / `break` /
/// `continue`, or a `throw` that leaves it (`axle_exception_free`).
pub const LL_EXCEPTION_FREE_CALL: &str = "exc.free.call";

// ── post-call unwind probe (after a may-throw call returns) ─────────────────
pub const LL_POST_CALL_UNWIND: &str = "post_call.unwind";
pub const LL_POST_CALL_CONT: &str = "post_call.cont";
/// Result of `axle_has_exception()` — the i1 the post-call unwind/continue
/// branch tests, and the one a spawn thunk tests before boxing or releasing a
/// result a raising target left undefined.
pub const LL_HAS_EXCEPTION_CALL: &str = "has_exception.call";
/// Result of `axle_current_exception_class_id()` — the class id read
/// (non-clearing) before taking the exception into SSA.
pub const LL_CLASS_ID_LOAD_CALL: &str = "class_id.call";
/// Result of `axle_take_exception()` — the exception pointer taken out
/// of the runtime thread-local (clears both slots).
pub const LL_TAKE_EXCEPTION_CALL: &str = "take_exception.call";

// ── failure transport (`{ i64 tag, T }` in a fallible signature) ────────────
/// The tag field of a tagged return — field 0, `0` for a result and non-zero
/// when a failure left the callee.
pub const LL_FAIL_TAG: &str = "fail.tag";
/// The result field of a tagged return — field 1, undefined on the failure
/// path.
pub const LL_FAIL_VALUE: &str = "fail.value";
/// The failure record a fallible callee writes its payload into, owned by its
/// caller. One slot per calling function that was handed none of its own to
/// forward.
pub const LL_FAIL_RECORD: &str = "fail.record";
/// The payload field of a failure record.
pub const LL_FAIL_PAYLOAD: &str = "fail.payload";
/// The class-id field of a failure record.
pub const LL_FAIL_CLASS: &str = "fail.class";
/// The `tag != 0` test a site that reads the tag branches on, in place of the
/// runtime slot probe.
pub const LL_FAIL_GUARD: &str = "fail.guard";

// ── try / catch — compile-time class match ──────────────────────────────────
pub const LL_TRY_VALUE: &str = "try.value";
pub const LL_TRY_CLASS: &str = "try.class";
pub const LL_TRY_DISPATCH: &str = "try.dispatch";
pub const LL_TRY_RETHROW: &str = "try.rethrow";
pub const LL_TRY_FINALLY: &str = "try.finally";
pub const LL_TRY_EXIT: &str = "try.exit";
pub const LL_TRY_VALUE_LOAD: &str = "try.value.load";
pub const LL_TRY_CLASS_LOAD: &str = "try.class.load";
/// The slot naming which raising site's exit release an in-flight exception owes
/// when it leaves the frame.
pub const LL_TRY_EXIT_RELEASE: &str = "try.exit_release";
/// The load of the exit-release selector at the rethrow tail.
pub const LL_TRY_EXIT_RELEASE_LOAD: &str = "try.exit_release.load";
/// Where the paths of the exit release meet again before the exception leaves.
pub const LL_TRY_EXIT_RELEASE_JOIN: &str = "try.exit_release.join";

/// Base name of the blocks running a registered site's cleanups.
pub const LL_TRY_EXIT_RELEASE_SITE: &str = "try.exit_release.site";

/// The block running the cleanups of the site whose exit-release selector is
/// `selector`; named by selector so the IR reads the same whichever scope adopted
/// the list.
pub fn ll_try_exit_release_site(selector: u32) -> String {
    format!("{LL_TRY_EXIT_RELEASE_SITE}.{selector}")
}

pub fn ll_try_handler(i: usize) -> String {
    format!("try.handler.{}", i)
}
pub fn ll_try_dispatch_next(i: usize) -> String {
    format!("try.dispatch.next.{}", i)
}
/// Sub-indexed compare for the `j`-th id in catch `i`'s id set
/// (subclasses of the declared catch type). Both indices are in the name so a
/// chain of `icmp eq` + `or` does not share a base SSA name across
/// instructions in the same block.
pub fn ll_try_dispatch_cmp_sub(i: usize, j: usize) -> String {
    format!("try.dispatch.cmp.{}.{}", i, j)
}
/// Reduction node for the `j`-th `or` in catch `i`'s id chain.
pub fn ll_try_dispatch_or(i: usize, j: usize) -> String {
    format!("try.dispatch.or.{}.{}", i, j)
}
pub const LL_REFCOUNT_INC: &str = "rc.inc";
pub const LL_REFCOUNT_DEC: &str = "rc.dec";
pub const LL_REFCOUNT_IS_ZERO: &str = "rc.is_zero";
pub const LL_REFCOUNT_AT_MOST_LAST: &str = "rc.dec.at_most_last";
pub const LL_REFCOUNT_DROP_BB: &str = "rc.drop";
pub const LL_REFCOUNT_END_BB: &str = "rc.end";
pub const LL_REFCOUNT_DTOR_CALL: &str = "rc.dtor.call";
pub const LL_REFCOUNT_FREE_CALL: &str = "rc.shared.free";

// ── inlined strong-count atomicrmw (alloc/refcount/) ───────────────────────
// The `strong` field sits at offset 0 of the shared header, so the header
// pointer (`user_ptr - SHARED_HEADER_SIZE`) IS the i32 strong-field pointer.
pub const LL_REFCOUNT_STRONG_GEP: &str = "rc.strong.gep";
pub const LL_REFCOUNT_INC_NULL_CMP: &str = "rc.inc.null";
pub const LL_REFCOUNT_INC_DO_BB: &str = "rc.inc.do";
pub const LL_REFCOUNT_INC_CONT_BB: &str = "rc.inc.cont";
pub const LL_REFCOUNT_INC_OVF_CMP: &str = "rc.inc.ovf";
pub const LL_REFCOUNT_INC_OVF_PANIC: &str = "rc.inc.ovf.panic";
pub const LL_REFCOUNT_INC_OVF_OK: &str = "rc.inc.ovf.ok";
pub const LL_REFCOUNT_INC_OVF_ABORT: &str = "rc.inc.ovf.abort";
pub const LL_REFCOUNT_DEC_NULL_CMP: &str = "rc.dec.null";
pub const LL_REFCOUNT_DEC_DO_BB: &str = "rc.dec.do";
pub const LL_REFCOUNT_DEC_CONT_BB: &str = "rc.dec.cont";
pub const LL_REFCOUNT_DEC_UF_CMP: &str = "rc.dec.underflow";
pub const LL_REFCOUNT_DEC_UF_PANIC: &str = "rc.dec.uf.panic";
pub const LL_REFCOUNT_DEC_UF_OK: &str = "rc.dec.uf.ok";
pub const LL_REFCOUNT_DEC_UF_ABORT: &str = "rc.dec.uf.abort";
pub const LL_REFCOUNT_IS_LAST_PHI: &str = "rc.dec.is_last";

// ── own ↔ Shared<T> transitions (alloc/transitions.rs) ───────────────────────
pub const LL_SHARE_WRAP_FREE: &str = "share.wrap.free";
pub const LL_TRY_UNWRAP_UNIQUE_BB: &str = "unwrap.unique";
pub const LL_TRY_UNWRAP_SHARED_BB: &str = "unwrap.shared";
pub const LL_TRY_UNWRAP_END_BB: &str = "unwrap.end";
pub const LL_TRY_UNWRAP_SHARED_FREE: &str = "unwrap.shared.free";
pub const LL_TRY_UNWRAP_RESULT: &str = "unwrap.result";

// ── Weak<T> transitions (alloc/transitions.rs) ───────────────────────────────
pub const LL_DOWNGRADE: &str = "weak.downgrade";
pub const LL_UPGRADE: &str = "weak.upgrade";
pub const LL_WEAK_DEC: &str = "weak.dec";

// ── HeapOwned object scope-exit drop (alloc/free.rs) ─────────────────────────
pub const LL_DROP_OWNED_IS_NULL: &str = "drop.own.is_null";
pub const LL_DROP_OWNED_DO_BB: &str = "drop.own.do";
pub const LL_DROP_OWNED_END_BB: &str = "drop.own.end";
/// Tier-aware array-buffer scope-exit free (`huge_free(base, size)`).
pub const LL_HUGE_FREE_CALL: &str = "huge.free.call";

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
// `mem::malloc_array::emit_buffer_realloc` — a null old buffer must reach
// `realloc` unoffset, or the header walk-back turns it into a wild pointer.
pub const LL_REALLOC_OLD_IS_NULL: &str = "realloc.old.is_null";
pub const LL_REALLOC_OLD_BASE: &str = "realloc.old.base";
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

// Dynamic-array length header (`mem/malloc_array.rs`): the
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

/// The abort `sortKey` emits for an operand type with no radix key.
pub const LL_SORT_KEY_NON_RADIX_ABORT: &str = "sortkey.nonradix.abort";

// ── Indexed label factories ──────────────────────────────────────────────────
// Indexed label format strings centralised here so the spelling
// convention ("match.arm0", "match.guard1", …) is enforced in one place.

pub fn ll_match_arm(i: usize) -> String {
    format!("match.arm{}", i)
}

pub fn ll_match_next(i: usize) -> String {
    format!("match.next{}", i)
}

pub fn ll_match_guard(i: usize) -> String {
    format!("match.guard{}", i)
}

pub fn ll_load_local(id: u32) -> String {
    format!("load.local.{}", id)
}

pub fn ll_load_param(id: u32) -> String {
    format!("load.param.{}", id)
}

pub fn ll_tuple_field(i: usize) -> String {
    format!("t.{}", i)
}

pub fn ll_array_elem(i: usize) -> String {
    format!("a.{}", i)
}

/// Per-slot label for the `i`-th part stored into the variadic string-concat
/// parts array (`axle_string_concat_n`).
pub fn ll_str_concat_part(i: usize) -> String {
    format!("str.concat.part.{}", i)
}

pub fn ll_field_gep(i: u32) -> String {
    format!("f.{}", i)
}

pub fn ll_struct_init_gep(i: u32) -> String {
    format!("init.{}", i)
}

pub fn ll_string_global(id: u32) -> String {
    format!(".str.{}", id)
}

/// Internal read-only global holding one all-constant array literal's
/// contents — the source a `T[]`-targeted `[a, b, c]` is filled from, numbered
/// by its site's ordinal in the module.
///
/// Numbered rather than derived from the contents: the global is defined
/// `private unnamed_addr constant`, so two runs of equal bytes are folded by
/// the linker regardless of the symbol they were emitted under.
pub fn ll_const_array_global(id: u32) -> String {
    format!(".arr.const.{}", id)
}

/// Internal global holding a coroutine frame's teardown descriptor — one
/// `{offset, kind, dtor}` entry per owned field, which the runtime releases on
/// every frame teardown. One per frame type, keyed by the resume function id.
pub fn ll_frame_drops(resume_fid: u32) -> String {
    format!("axle.frame.drops.{}", resume_fid)
}

/// LLVM struct name for a user-defined type: `T.{name}`. Sema
/// already de-duplicated the user-provided name, so this is just
/// the canonical wrapper.
pub fn ll_user_struct_name(name: &str) -> String {
    format!("T.{}", name)
}

/// Node-label string for a user type's struct-path TBAA descriptor,
/// `axle_struct.{name}` (prefix from `axle_common::abi::llvm_md`).
///
/// Keyed on the type's **declared name**, and it takes a `&str` so that
/// it cannot be keyed on anything else. A `TypeId` is minted in
/// registration order *within one compilation*, and this label outlives
/// that: the stdlib compiles each module separately and the blobs are
/// merged, at which point LLVM unifies TBAA type nodes **by name**. Keyed
/// on the id, `axle_struct.7` named one class in one module and a
/// different class in another; the merged module then declared two
/// unrelated accesses to be the same type, and every optimisation above
/// `-O1` believed it. What that produced was a field read answering with
/// another object's bytes — no diagnostic, no failed verification.
///
/// Identity, not structural equality, is what LLVM's struct-path TBAA
/// relies on to disjoin one type's fields from another's; a name is the
/// only spelling of that identity which survives the merge.
pub fn ll_tbaa_struct_node(name: &str) -> String {
    format!("{}.{}", llvm_md::TBAA_STRUCT_PREFIX, name)
}

// ── Fixed-name LLVM intrinsics ───────────────────────────────────────────────
// The non-parametric counterparts of the `ll_*_intrinsic(width)` factories
// below, centralised with them so one file answers "what LLVM intrinsics does
// codegen declare"; the optimisation-intrinsic emitters forward here rather than
// spelling the symbol locally.
/// `@llvm.assume(i1)` — static-fact optimisation hint.
pub const LL_INTR_ASSUME: &str = "llvm.assume";
/// `@llvm.lifetime.start.p0` — stack-slot live-range start marker.
/// Cache hint for a gather the hardware cannot predict.
pub const LL_INTR_PREFETCH: &str = "llvm.prefetch.p0";
pub const LL_INTR_LIFETIME_START: &str = "llvm.lifetime.start.p0";
/// `@llvm.lifetime.end.p0` — stack-slot live-range end marker.
pub const LL_INTR_LIFETIME_END: &str = "llvm.lifetime.end.p0";
/// `@llvm.memcpy.inline.p0.p0.i64` — always-inlined constant-length memcpy.
pub const LL_INTR_MEMCPY_INLINE_I64: &str = "llvm.memcpy.inline.p0.p0.i64";
/// `@llvm.memset.inline.p0.i64` — always-inlined constant-length memset.
pub const LL_INTR_MEMSET_INLINE_I64: &str = "llvm.memset.inline.p0.i64";

/// LLVM intrinsic name for the fused-multiply-add over a vector of
/// `lanes` × scalar — e.g. `llvm.fma.v8f32` for `lanes = 8` and
/// `scalar = "f32"`.
pub fn ll_fma_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.fma", lanes, scalar)
}

// ── Integer-overloaded `llvm.*` intrinsic stems ──────────────────────────
//
// A stem, not a symbol: the width belongs to the call site, and LLVM's own
// mangling joins the two — `axle_codegen_kernel::intrinsics::int_intrinsic_symbol`.
// Naming the stem here and the rule there is what keeps a symbol from being
// built at one width while its signature is built at another.

/// LLVM count-trailing-zeros — `llvm.cttz.i32` at 32 bits. Lowered by the
/// bit-counting builtins (`builtins::bits`).
pub const LL_INTR_CTTZ: &str = "llvm.cttz";

/// LLVM count-leading-zeros — `llvm.ctlz.i64` at 64 bits.
pub const LL_INTR_CTLZ: &str = "llvm.ctlz";

/// LLVM population count — `llvm.ctpop.i32` at 32 bits.
pub const LL_INTR_CTPOP: &str = "llvm.ctpop";

/// LLVM absolute value — `llvm.abs.i32` at 32 bits. Lowered by the `abs`
/// builtin synthesised from sema's `srem` peephole.
pub const LL_INTR_ABS: &str = "llvm.abs";

/// LLVM bit reverse — `llvm.bitreverse.i64` at 64 bits. Lowered by the
/// `bitreverse_i64` builtin the stdlib's `bitReverse64` wrapper calls through.
pub const LL_INTR_BITREVERSE: &str = "llvm.bitreverse";

/// LLVM byte swap — `llvm.bswap.i64` at 64 bits. Lowered by the `bswap_i64`
/// builtin the stdlib's `byteSwap64` wrapper calls through.
pub const LL_INTR_BSWAP: &str = "llvm.bswap";

/// LLVM funnel shift left — `llvm.fshl.i64` at 64 bits. A rotate-left by `n`
/// is `fshl(x, x, n)`; the shift amount is taken modulo the width, matching
/// the stdlib's `rotateLeft64` contract.
pub const LL_INTR_FSHL: &str = "llvm.fshl";

/// LLVM funnel shift right — `llvm.fshr.i64` at 64 bits. A rotate-right by
/// `n` is `fshr(x, x, n)`; same modulo rule, matching `rotateRight64`.
pub const LL_INTR_FSHR: &str = "llvm.fshr";

// ── Lane-wise `llvm.*` intrinsic stems ───────────────────────────────────
//
// Overloaded on one vector type and mangled by
// `axle_codegen_kernel::module::vector_intrinsic_symbol`. `llvm.abs`,
// `llvm.ctlz` and `llvm.ctpop` above serve lanes too.

/// Signed lane minimum — `llvm.smin.v16i32`.
pub const LL_INTR_SMIN: &str = "llvm.smin";
/// Signed lane maximum.
pub const LL_INTR_SMAX: &str = "llvm.smax";
/// Unsigned lane minimum.
pub const LL_INTR_UMIN: &str = "llvm.umin";
/// Unsigned lane maximum.
pub const LL_INTR_UMAX: &str = "llvm.umax";
/// Signed saturating add — `llvm.sadd.sat.v32i16`.
pub const LL_INTR_SADD_SAT: &str = "llvm.sadd.sat";
/// Unsigned saturating add.
pub const LL_INTR_UADD_SAT: &str = "llvm.uadd.sat";
/// Signed saturating subtract.
pub const LL_INTR_SSUB_SAT: &str = "llvm.ssub.sat";
/// Unsigned saturating subtract.
pub const LL_INTR_USUB_SAT: &str = "llvm.usub.sat";
/// Store of the lanes a mask selects, packed together —
/// `llvm.masked.compressstore.v32i16`.
pub const LL_INTR_COMPRESS_STORE: &str = "llvm.masked.compressstore";

/// LLVM unary `f64` math intrinsic — e.g. `llvm.sqrt.f64`. `op` is the
/// intrinsic stem (`"sqrt"` / `"fabs"` / `"floor"` / `"ceil"` /
/// `"trunc"`). Used to lower a faithful libm `extern "C" fn` binding
/// (`HirFunction::intrinsic`) to a single native instruction instead
/// of a `call @<sym>` into libm.
pub fn ll_float_unary_intrinsic(op: &str) -> String {
    format!("llvm.{}.f64", op)
}

/// LLVM saturating float→signed-int intrinsic name — e.g.
/// `llvm.fptosi.sat.i32.f64`. The sanctioned float→int conversion
/// lowers through this so out-of-range inputs clamp to the int bounds
/// and NaN maps to `0` (no poison). `int_bits` is the target integer
/// width, `float_bits` the source float width.
pub fn ll_fptosi_sat_intrinsic(int_bits: u32, float_bits: u32) -> String {
    format!("llvm.fptosi.sat.i{}.f{}", int_bits, float_bits)
}

/// LLVM saturating float→**unsigned**-int intrinsic name — e.g.
/// `llvm.fptoui.sat.i32.f64`. The unsigned twin of
/// [`ll_fptosi_sat_intrinsic`]: same saturating contract (out of range clamps,
/// NaN maps to `0`), and it clamps to `[0, 2^N - 1]` where the signed one
/// clamps to `[-2^(N-1), 2^(N-1) - 1]`. A negative float reaching the unsigned
/// form saturates to `0` rather than wrapping to a huge value.
pub fn ll_fptoui_sat_intrinsic(int_bits: u32, float_bits: u32) -> String {
    format!("llvm.fptoui.sat.i{}.f{}", int_bits, float_bits)
}

/// LLVM intrinsic name for the horizontal bool-OR reduction over a
/// `<N x i1>` predicate vector — e.g. `llvm.vector.reduce.or.v4i1`.
/// The vector div/mod guard folds its per-lane "bad divisor" mask to
/// one `i1` through this.
pub fn ll_reduce_or_i1_intrinsic(lanes: u32) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.or", lanes, "i1")
}

/// LLVM intrinsic name for the horizontal float-add reduction —
/// e.g. `llvm.vector.reduce.fadd.v8f32`. Takes an initial accumulator
/// argument; the lowering passes a `0.0` scalar.
pub fn ll_reduce_fadd_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.fadd", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal float-max reduction —
/// e.g. `llvm.vector.reduce.fmax.v8f32`.
pub fn ll_reduce_fmax_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.fmax", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal float-min reduction —
/// e.g. `llvm.vector.reduce.fmin.v8f32`.
pub fn ll_reduce_fmin_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.fmin", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal signed-int-max reduction —
/// e.g. `llvm.vector.reduce.smax.v4i32`. `scalar` is the integer
/// width tag (`i8` / `i16` / `i32` / `i64`).
pub fn ll_reduce_smax_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.smax", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal signed-int-min reduction.
pub fn ll_reduce_smin_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.smin", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal unsigned-int-max
/// reduction — `umax`/`umin` back `u8x16.max()` / `.min()` on the
/// unsigned lanes.
pub fn ll_reduce_umax_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.umax", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal unsigned-int-min reduction.
pub fn ll_reduce_umin_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.umin", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal int-add reduction —
/// e.g. `llvm.vector.reduce.add.v4i32`. Same intrinsic for signed
/// and unsigned (two's complement addition).
pub fn ll_reduce_iadd_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.add", lanes, scalar)
}

// ── Arithmetic — integer ─────────────────────────────────────────────────────
pub const LL_ADD: &str = "add";
pub const LL_SUB: &str = "sub";
pub const LL_MUL: &str = "mul";
pub const LL_SDIV: &str = "sdiv";
pub const LL_SREM: &str = "srem";
/// Unsigned integer div / rem SSA names — back `u8x16 / u8x16` etc. on
/// the unsigned vector lanes (`udiv` / `urem` opcodes).
pub const LL_UDIV: &str = "udiv";
pub const LL_UREM: &str = "urem";
/// SSA name for the `@llvm.abs.iN` call site (the `abs` builtin).
pub const LL_ABS: &str = "abs";

// ── Magic-multiply division (`ops::const_div` + `ops::magic_div`) ─────────────
/// The `mulhiₛ(l, M)` high-multiply result feeding a magic-division quotient.
pub const LL_MAGIC_MULHI: &str = "magic.mulhi";
/// The magic quotient after correction + shift + sign-bit fold.
pub const LL_MAGIC_Q: &str = "magic.q";
/// The `shift` amount unpacked from `axle_sdiv_magic`'s `aux` word.
pub const LL_MAGIC_SHIFT: &str = "magic.shift";
/// The numerator-correction addend (`add ∈ {−1, 0, 1}`) unpacked from `aux`.
pub const LL_MAGIC_ADD: &str = "magic.add";
/// The `add · l` numerator correction term.
pub const LL_MAGIC_CORR: &str = "magic.corr";
/// `magic ≠ 0` predicate selecting the magic path over the guarded `idiv`.
pub const LL_MAGIC_ELIGIBLE: &str = "magic.eligible";
/// The `axle_sdiv_magic(d)` aggregate return, and its unpacked fields.
pub const LL_MAGIC_CALL: &str = "magic.call";
pub const LL_MAGIC_M: &str = "magic.m";
pub const LL_MAGIC_AUX: &str = "magic.aux";
/// Basic-block labels for the runtime magic / small-divisor unswitch.
pub const LL_MAGIC_BB: &str = "sdiv.magic";
pub const LL_MAGIC_SMALL_BB: &str = "sdiv.small";
pub const LL_MAGIC_MERGE_BB: &str = "sdiv.merge";
/// The merged quotient/remainder φ at the unswitch join.
pub const LL_MAGIC_RESULT: &str = "magic.result";

// ── Arithmetic — float ───────────────────────────────────────────────────────
pub const LL_FADD: &str = "fadd";
pub const LL_FSUB: &str = "fsub";
pub const LL_FMUL: &str = "fmul";
pub const LL_FDIV: &str = "fdiv";
pub const LL_FREM: &str = "frem";

// ── Compare ──────────────────────────────────────────────────────────────────
pub const LL_ICMP: &str = "icmp";
pub const LL_FCMP: &str = "fcmp";
pub const LL_PTR_TO_INT: &str = "ptrtoint";
pub const LL_INT_TO_PTR: &str = "inttoptr";

// ── Bitwise ──────────────────────────────────────────────────────────────────
pub const LL_AND: &str = "and";
pub const LL_OR: &str = "or";
pub const LL_XOR: &str = "xor";
pub const LL_SHL: &str = "shl";
pub const LL_ASHR: &str = "ashr";
pub const LL_LSHR: &str = "lshr";
pub const LL_SHIFT_COUNT_ZEXT: &str = "shift.count.zext";
pub const LL_SHIFT_COUNT_TRUNC: &str = "shift.count.trunc";
/// The widening of a `& | ^` operand to the other's width. Named for what it
/// does and not for the opcode, because the opcode is the operand type's to
/// choose: `sext` on a signed operand, `zext` on an unsigned one.
pub const LL_BITOP_LHS_WIDEN: &str = "bitop.lhs.widen";
pub const LL_BITOP_RHS_WIDEN: &str = "bitop.rhs.widen";

// ── Unary ────────────────────────────────────────────────────────────────────
pub const LL_NEG: &str = "neg";
pub const LL_FNEG: &str = "fneg";
pub const LL_LNOT: &str = "lnot";
pub const LL_BNOT: &str = "bnot";

// ── Casts ────────────────────────────────────────────────────────────────────
pub const LL_SEXT: &str = "sext";
pub const LL_ZEXT: &str = "zext";
pub const LL_TRUNC: &str = "trunc";
pub const LL_SITOFP: &str = "sitofp";
pub const LL_UITOFP: &str = "uitofp";
pub const LL_FPTOSI_SAT: &str = "fptosi.sat";
pub const LL_FPEXT: &str = "fpext";
pub const LL_FPTRUNC: &str = "fptrunc";
pub const LL_BITCAST: &str = "bitcast";

// ── Compound assignment / inc-dec / deref ────────────────────────────────────
pub const LL_DEREF: &str = "deref";

// ── Super / ctor dispatch ────────────────────────────────────────────────────
pub const LL_SUPER_SELF: &str = "super.self";
pub const LL_SUPER_CTOR: &str = "super.ctor";
pub const LL_STDLIB_HANDLE_NEW: &str = "stdlib_handle_new";

// SIMD vector ops
pub const LL_VEC_GEP: &str = "vec.gep";
pub const LL_VEC_LOAD: &str = "vec.load";
pub const LL_VEC_FMA: &str = "vec.fma";
/// Role-named SSA labels for the runtime-FMA trampoline's spill slots
/// (`a`/`b`/`c` operand allocas + `out` result alloca) so an
/// `--emit=llvm` on an FMA kernel reads each slot by its role rather
/// than four identically-named `vec.fma` allocas.
pub const LL_VEC_FMA_A: &str = "vec.fma.a";
pub const LL_VEC_FMA_B: &str = "vec.fma.b";
pub const LL_VEC_FMA_C: &str = "vec.fma.c";
pub const LL_VEC_FMA_OUT: &str = "vec.fma.out";
pub const LL_VEC_SPLAT: &str = "vec.splat";
pub const LL_VEC_REDUCE_FADD: &str = "vec.reduce.fadd";
/// Integer horizontal-add reduction result. Distinct from
/// `LL_VEC_REDUCE_FADD` so an `i32x4.sum()` reads as
/// `%vec.reduce.iadd = call @llvm.vector.reduce.add.*` instead of
/// mislabelling the integer reduce as `fadd`.
pub const LL_VEC_REDUCE_IADD: &str = "vec.reduce.iadd";
/// Role-named SSA labels for the runtime-reduce trampoline's input
/// vector spill and its scalar result slot. `LL_VEC_REDUCE_OUT` names
/// the scalar slot honestly (it is not a `fadd` accumulator).
pub const LL_VEC_REDUCE_IN: &str = "vec.reduce.in";
pub const LL_VEC_REDUCE_OUT: &str = "vec.reduce.out";
pub const LL_VEC_REDUCE_FMAX: &str = "vec.reduce.fmax";
pub const LL_VEC_REDUCE_FMIN: &str = "vec.reduce.fmin";
/// Integer horizontal min/max reduction results, for the reason
/// `LL_VEC_REDUCE_IADD` exists: an `i32x4.max()` lowers to
/// `llvm.vector.reduce.smax` (or `umax`), and naming its result
/// `%vec.reduce.fmax` tells a dump reader the lane is a float.
pub const LL_VEC_REDUCE_IMAX: &str = "vec.reduce.imax";
pub const LL_VEC_REDUCE_IMIN: &str = "vec.reduce.imin";
pub const LL_VEC_SELECT: &str = "vec.select";
pub const LL_VEC_SHUFFLE: &str = "vec.shuffle";
pub const LL_VEC_EQ: &str = "vec.eq";
pub const LL_VEC_LT: &str = "vec.lt";
pub const LL_VEC_GT: &str = "vec.gt";
pub const LL_VEC_MOVEMASK: &str = "vec.movemask";
pub const LL_VEC_EQ_MOVEMASK: &str = "vec.eq.movemask";
pub const LL_VEC_MOVEMASK_PACKED: &str = "vec.movemask.packed";
pub const LL_VEC_EXTRACT: &str = "vec.extract";
pub const LL_VEC_INSERT: &str = "vec.insert";
pub const LL_VEC_CONVERT: &str = "vec.convert";
pub const LL_VEC_SATURATE: &str = "vec.saturate";
pub const LL_VEC_REINTERPRET: &str = "vec.reinterpret";
pub const LL_VEC_PERMUTE: &str = "vec.permute";
pub const LL_VEC_LANE_MIN: &str = "vec.lane.min";
pub const LL_VEC_LANE_MAX: &str = "vec.lane.max";
pub const LL_VEC_ABS: &str = "vec.abs";
pub const LL_VEC_ADD_SATURATING: &str = "vec.add.sat";
pub const LL_VEC_SUB_SATURATING: &str = "vec.sub.sat";
/// `mulHigh`: the double-width operands, their product, and the high half.
pub const LL_VEC_MUL_HIGH_WIDE: &str = "vec.mulhigh.wide";
pub const LL_VEC_MUL_HIGH: &str = "vec.mulhigh";
/// `dotPairs`: the widened products, their even and odd lanes, the sums.
pub const LL_VEC_DOT_PAIRS_WIDE: &str = "vec.dotpairs.wide";
pub const LL_VEC_DOT_PAIRS_EVEN: &str = "vec.dotpairs.even";
pub const LL_VEC_DOT_PAIRS_ODD: &str = "vec.dotpairs.odd";
pub const LL_VEC_DOT_PAIRS: &str = "vec.dotpairs";
pub const LL_VEC_LEADING_ZEROS: &str = "vec.ctlz";
pub const LL_VEC_POPCOUNT: &str = "vec.ctpop";
pub const LL_VEC_STORE_COMPRESSED_MASK: &str = "vec.compress.mask";

// ── Builtins ─────────────────────────────────────────────────────────────────
/// LLVM call-site label for the `printf` wrapper emitted by
/// `emit_print_arg`. Disambiguated from `axle_common::abi::fn_name::PRINT`
/// (which is a HIR builtin key, not an LLVM label).
pub const LL_PRINT_CALL: &str = "print";
pub const LL_CSTR: &str = "cstr";
/// The `(name_ptr, class_id)` array `main`'s prologue hands to
/// `axle_register_exception_classes` in one call.
pub const LL_EXCEPTION_CLASS_TABLE: &str = "exception_class_table";

// ── FFI string ownership cleanup ─────────────────────────────────────────────
pub const LL_FFI_STR_PTR: &str = "ffi_str.ptr";
pub const LL_FFI_STR_FREE_CALL: &str = "ffi_str.free";

// ── Concurrency: spawn / await ───────────────────────────────────────────────
/// The `axle_task_spawn` call site. The launch labels are named apart (and from
/// [`LL_CORO_CREATE_CALL`]) because they mint different backings into one
/// handle space, and only the label says which one a dump shows.
pub const LL_TASK_SPAWN_CALL: &str = "task.spawn";
/// The `axle_thread_spawn` call site — the OS-thread door.
pub const LL_THREAD_SPAWN_CALL: &str = "thread.spawn";
/// The `axle_thread_create` call site — a `Thread::create` launch, prepared
/// and left for `run()` to start.
pub const LL_THREAD_CREATE_CALL: &str = "thread.create";
/// The `axle_await` call site — the one consuming verb of every `Future<T>`.
pub const LL_HANDLE_AWAIT_CALL: &str = "handle.await";
/// The `axle_task_is_alive` peek — `t.isAlive()`, the liveness question.
pub const LL_HANDLE_IS_ALIVE: &str = "handle.is_alive";
/// The `axle_coro_is_done` peek — the async machine's re-entry guard, the
/// readiness question.
pub const LL_HANDLE_IS_DONE: &str = "handle.is_done";
pub const LL_CORO_FRAME_ALLOC: &str = "coro.frame.alloc";
pub const LL_CORO_FRAME_PTR: &str = "coro.frame.ptr";
pub const LL_CORO_STATE_GEP: &str = "coro.state.gep";
pub const LL_CORO_CREATE_CALL: &str = "coro.create";
/// `axle_coro_await` inside a `spawn asyncFn()` thunk — the task drives the
/// coroutine it just created to completion on its own task carrier.
pub const LL_SPAWN_ASYNC_AWAIT: &str = "spawn.async.await";
pub const LL_TIMER_MS_SEXT: &str = "timer.ms.sext";
pub const LL_CORO_WAIT_FOR: &str = "coro.wait_for";
pub const LL_CORO_CANCEL: &str = "coro.cancel";
pub const LL_RAISE_TIMEOUT: &str = "coro.raise_timeout";
pub const LL_AWAIT_TIMEOUT_CONSUME: &str = "await.timeout.consume";
pub const LL_AWAIT_TIMEOUT_EXPIRED: &str = "await.timeout.expired";
pub const LL_AWAIT_TIMEOUT_MERGE: &str = "await.timeout.merge";
pub const LL_AWAIT_TIMEOUT_PHI: &str = "await.timeout.phi";
pub const LL_JOIN_FRAME_ALLOC: &str = "join.frame.alloc";
pub const LL_JOIN_STATE_GEP: &str = "join.state.gep";
pub const LL_JOIN_COLLECTOR_GEP: &str = "join.collector.gep";
pub const LL_JOIN_CREATE_CALL: &str = "join.create";
pub const LL_JOIN_FRAME_DROPS: &str = "axle.join.frame.drops";
pub const LL_JOIN_LEN_GEP: &str = "join.len.gep";
pub const LL_JOIN_RESUME_ENTRY: &str = "join_resume.entry";
pub const LL_JOIN_RESUME_COUNT_CALL: &str = "join_resume.count";
pub const LL_JOIN_RESUME_COLLECTOR_LOAD: &str = "join_resume.collector";
pub const LL_JOIN_BEGIN_CALL: &str = "join.begin";
pub const LL_JOIN_RESUME_STEP_CALL: &str = "join_resume.step.call";
pub const LL_JOIN_RESUME_IS_PENDING: &str = "join_resume.is_pending";
pub const LL_JOIN_RESUME_SETTLED_BB: &str = "join_resume.settled";
pub const LL_JOIN_RESUME_IS_THREW: &str = "join_resume.is_threw";
pub const LL_JOIN_RESUME_PENDING_BB: &str = "join_resume.pending";
pub const LL_JOIN_RESUME_THREW_BB: &str = "join_resume.threw";
pub const LL_JOIN_RESUME_DONE_BB: &str = "join_resume.done";
pub const LL_JOIN_RESUME_RESULTS_CALL: &str = "join_resume.results";
pub const LL_JOIN_RESUME_FINISH: &str = "join_resume.finish";
pub const LL_JOIN_RESUME_COLLECTOR_CLEAR: &str = "join_resume.collector.clear";
pub const LL_JOIN_RESUME_J_SLOT: &str = "join_resume.j.slot";
pub const LL_JOIN_RESUME_JV: &str = "join_resume.jv";
pub const LL_JOIN_RESUME_IN_RANGE: &str = "join_resume.in_range";
pub const LL_JOIN_RESUME_RAW_GEP: &str = "join_resume.raw.gep";
pub const LL_JOIN_RESUME_RAW_ELEM: &str = "join_resume.raw.elem";
pub const LL_JOIN_RESUME_DST_GEP: &str = "join_resume.dst.gep";
pub const LL_JOIN_RESUME_J_NEXT: &str = "join_resume.j.next";
pub const LL_JOIN_RESUME_COND_BB: &str = "join_resume.cond";
pub const LL_JOIN_RESUME_BODY_BB: &str = "join_resume.body";
pub const LL_JOIN_RESUME_LATCH: &str = "join_resume.latch";
pub const LL_JOIN_RESUME_EXIT_BB: &str = "join_resume.exit";
pub const LL_SPAWN_ARGS_ALLOC: &str = "spawn_args_alloc";
pub const LL_SPAWN_ARGS_FREE: &str = "spawn_args_free";
pub const LL_SPAWN_BODY_CALL: &str = "spawn_body_call";
pub const LL_SPAWN_RET_PTR_TO_I64: &str = "spawn_ret_ptr_to_i64";
/// The spawn result crossing into the runtime's uniform `i64` slot.
///
/// One name for every encoding: the kernel's `widen_to_abi64` names its own
/// intermediate steps, so a per-shape name here would describe half of a
/// conversion the reader can see in full.
pub const LL_SPAWN_RET_ABI64: &str = "spawn_ret_abi64";
/// The await result crossing back out of that slot — the mirror of
/// [`LL_SPAWN_RET_ABI64`], and named as one for the same reason.
pub const LL_AWAIT_ABI64: &str = "await_abi64";
pub const LL_AWAIT_TO_PTR: &str = "await_to_ptr";
/// The address an atomic cell's handle names.
pub const LL_ATOMIC_CELL_PTR: &str = "atomic_cell";
/// The null test of that handle.
pub const LL_ATOMIC_IS_NULL: &str = "atomic_is_null";
/// Basic-block label for the access on a live cell.
pub const LL_ATOMIC_CELL_BB: &str = "atomic.cell";
/// Basic-block label reached by a live cell and a null handle alike.
pub const LL_ATOMIC_DONE_BB: &str = "atomic.done";
/// The value an atomic method answers, joined from the cell and the null path.
pub const LL_ATOMIC_PHI: &str = "atomic_value";
/// An atomic load of a cell.
pub const LL_ATOMIC_LOAD: &str = "atomic_load";
/// A compare-exchange's answer.
pub const LL_ATOMIC_CAS: &str = "atomic_cas";
/// The value an `atomicrmw` returns: the cell's content before the step.
pub const LL_ATOMIC_OLD: &str = "atomic_old";
/// The cell's content after a counter step, derived from [`LL_ATOMIC_OLD`].
pub const LL_ATOMIC_NEW: &str = "atomic_new";
/// A flag widened to the byte its cell stores.
pub const LL_ATOMIC_FLAG_WIDE: &str = "atomic_flag_wide";
/// A flag cell's byte narrowed back to a boolean.
pub const LL_ATOMIC_FLAG: &str = "atomic_flag";
pub const LL_SPAWN_RET_BOX_ALLOC: &str = "spawn_ret_box_alloc";
pub const LL_AWAIT_BOX_LOAD: &str = "await_box_load";
pub const LL_AWAIT_BOX_FREE: &str = "await_box_free";
/// Basic-block label for the box-and-return path (no exception).
pub const LL_THUNK_COMPOSITE_BOX_BB: &str = "thunk.composite.box";
/// Basic-block label for the throw-fast-path (exception in flight —
/// return i64 0 without allocating the result box).
pub const LL_THUNK_COMPOSITE_THROW_BB: &str = "thunk.composite.throw";
/// Result of the exception-conditional merge inside the thunk.
pub const LL_THUNK_COMPOSITE_MERGE_BB: &str = "thunk.composite.merge";
/// Phi node merging the boxed pointer or 0 after the exception check.
pub const LL_THUNK_COMPOSITE_PHI: &str = "thunk_composite_ret";
/// Work block of a discarded result's release, reached only when the target
/// returned normally.
pub const LL_THUNK_RESULT_RELEASE_BB: &str = "thunk.result.release";
/// Continuation after a discarded result's release.
pub const LL_THUNK_RESULT_RELEASE_END_BB: &str = "thunk.result.release.end";
/// Entry slot a discarded struct result is spilled into before its destructor
/// runs. Named apart from `ll_thunk_arg`: that one numbers a launched argument,
/// and a dump of the thunk must not read the result as one.
pub const LL_THUNK_RESULT_SLOT: &str = "thunk.result.slot";
/// The call releasing a discarded handle-class result: the class's native
/// `__release`, over the `i64` registry index the worker built.
pub const LL_THUNK_HANDLE_RELEASE_CALL: &str = "thunk.handle.release.call";

// ── RTTI ─────────────────────────────────────────────────────────────────────
pub const LL_RTTI_TAG_PTR: &str = "rtti_tag_ptr";
pub const LL_RTTI_TAG_LOAD: &str = "rtti_tag_load";
pub const LL_RTTI_IS_CHECK: &str = "rtti_is_check";

// ── Factories (concurrency + misc) ───────────────────────────────────────────
// `ll_spawn_thunk` lives in `axle_common::abi::symbol::spawn_thunk_name`
// — it's a real ABI symbol, not just an LLVM label.

pub fn ll_spawn_arg_ptr(i: usize) -> String {
    format!("spawn_arg_{}_ptr", i)
}

pub fn ll_thunk_arg_ptr(i: usize) -> String {
    format!("thunk_arg_{}_ptr", i)
}

pub fn ll_thunk_arg(i: usize) -> String {
    format!("thunk_arg_{}", i)
}

pub fn ll_field_lvalue_gep(i: u32) -> String {
    format!("lv.f.{}", i)
}

// ── ELF per-function section names ───────────────────────────────────────────
//
// `post_link::apply_section_partitioning` puts every defined function in its own
// section — the manual equivalent of `-ffunction-sections` — so ELF's
// `--gc-sections` can drop an unreferenced one. The suffix is the function's own
// mangled name. Globals are deliberately NOT sectioned (a thread-local in a
// `.data.*` section is a link-time flag conflict).

/// `.text.<name>` — per-function code section.
pub fn ll_text_section(name: &str) -> String {
    format!(".text.{}", name)
}

// ── Producer identification ──────────────────────────────────────────────────
//
// A bitcode blob built by another toolchain (the runtime archive's Rust half)
// folds its `llvm.ident` into the module; `Module::rename_producer`
// rewrites the string those entries carry to the one below, so the emitted
// module names this compiler and no toolchain it did not run.

/// What the producer entries are rewritten to.
pub const LL_IDENT_PRODUCER: &str = "Axle";

// ── Test-only labels ────────────────────────────────────────────────────────
// Used by `#[cfg(test)]` modules that build LLVM IR through the kernel to
// pin invariants on small carrier helpers (`slot`, `ctx`, …). Centralised
// so the test harnesses share one spelling rather than each test file
// inventing its own `"f"` / `"x"` / `"entry"` literals.
#[cfg(test)]
pub const LL_TEST_FN: &str = "f";
#[cfg(test)]
pub const LL_TEST_MODULE: &str = "t";
#[cfg(test)]
pub const LL_TEST_LOCAL: &str = "x";

#[cfg(test)]
mod tests {
    use super::*;

    // ── Indexed factories — exact text ──────────────────────────────────

    #[test]
    fn test_ll_closure_env_gep_formats_index() {
        assert_eq!(ll_closure_env_gep(3), "closure.env.gep.3");
    }

    #[test]
    fn test_ll_closure_env_load_formats_index() {
        assert_eq!(ll_closure_env_load(3), "closure.env.load.3");
    }

    /// `ll_closure_env_gep` and `ll_closure_env_load` are easy to
    /// transpose at a call site (both take one `u32` index) — locking
    /// their text apart catches a swap immediately instead of silently
    /// naming a load like a GEP in the dumped IR.
    #[test]
    fn test_ll_closure_env_gep_and_load_are_distinct() {
        assert_ne!(ll_closure_env_gep(0), ll_closure_env_load(0));
    }

    #[test]
    fn test_ll_try_handler_formats_index() {
        assert_eq!(ll_try_handler(1), "try.handler.1");
    }

    #[test]
    fn test_ll_try_dispatch_next_formats_index() {
        assert_eq!(ll_try_dispatch_next(1), "try.dispatch.next.1");
    }

    #[test]
    fn test_ll_try_dispatch_cmp_sub_formats_both_indices() {
        assert_eq!(ll_try_dispatch_cmp_sub(1, 2), "try.dispatch.cmp.1.2");
    }

    #[test]
    fn test_ll_try_dispatch_or_formats_both_indices() {
        assert_eq!(ll_try_dispatch_or(0, 3), "try.dispatch.or.0.3");
    }

    #[test]
    fn test_ll_match_arm_formats_index() {
        assert_eq!(ll_match_arm(4), "match.arm4");
    }

    #[test]
    fn test_ll_match_next_formats_index() {
        assert_eq!(ll_match_next(4), "match.next4");
    }

    #[test]
    fn test_ll_match_guard_formats_index() {
        assert_eq!(ll_match_guard(4), "match.guard4");
    }

    /// `ll_match_arm` / `ll_match_next` / `ll_match_guard` share the
    /// index `4` here — pairwise distinctness catches a copy-pasted
    /// factory body that forgot to change its literal prefix.
    #[test]
    fn test_ll_match_arm_next_guard_are_pairwise_distinct() {
        let arm = ll_match_arm(4);
        let next = ll_match_next(4);
        let guard = ll_match_guard(4);
        assert_ne!(arm, next);
        assert_ne!(arm, guard);
        assert_ne!(next, guard);
    }

    #[test]
    fn test_ll_load_local_formats_id() {
        assert_eq!(ll_load_local(7), "load.local.7");
    }

    #[test]
    fn test_ll_load_param_formats_id() {
        assert_eq!(ll_load_param(7), "load.param.7");
    }

    /// A local and a param sharing the same numeric id must not produce
    /// the same label — `TypeId`/`LocalId`-style id confusion (CONV-016)
    /// would otherwise alias a param load's SSA name onto a local's.
    #[test]
    fn test_ll_load_local_and_load_param_do_not_collide() {
        assert_ne!(ll_load_local(7), ll_load_param(7));
    }

    #[test]
    fn test_ll_tuple_field_formats_index() {
        assert_eq!(ll_tuple_field(2), "t.2");
    }

    #[test]
    fn test_ll_array_elem_formats_index() {
        assert_eq!(ll_array_elem(2), "a.2");
    }

    #[test]
    fn test_ll_field_gep_formats_index() {
        assert_eq!(ll_field_gep(5), "f.5");
    }

    #[test]
    fn test_ll_struct_init_gep_formats_index() {
        assert_eq!(ll_struct_init_gep(5), "init.5");
    }

    /// A struct-init GEP and a field-read GEP sharing the same physical
    /// index must not collide — the write path (`init.N`) and the read
    /// path (`f.N`) are separate GEP-cache cohorts.
    #[test]
    fn test_ll_field_gep_and_struct_init_gep_do_not_collide() {
        assert_ne!(ll_field_gep(5), ll_struct_init_gep(5));
    }

    #[test]
    fn test_ll_string_global_formats_id() {
        assert_eq!(ll_string_global(9), ".str.9");
    }

    #[test]
    fn test_ll_const_array_global_formats_id() {
        assert_eq!(ll_const_array_global(3), ".arr.const.3");
    }

    /// The two module-scope constant-holding global families are numbered by
    /// counters of their own, so a string and an array literal emitted at the
    /// same ordinal must still name two distinct symbols — the prefixes are
    /// what keep them apart.
    #[test]
    fn test_ll_string_global_and_ll_const_array_global_do_not_collide() {
        assert_ne!(ll_string_global(3), ll_const_array_global(3));
    }

    #[test]
    fn test_ll_frame_drops_formats_id() {
        assert_eq!(ll_frame_drops(3), "axle.frame.drops.3");
    }

    #[test]
    fn test_ll_user_struct_name_wraps_name() {
        assert_eq!(ll_user_struct_name("Point"), "T.Point");
    }

    #[test]
    fn test_ll_tbaa_struct_node_names_the_type() {
        assert_eq!(
            ll_tbaa_struct_node("Point"),
            format!("{}.Point", llvm_md::TBAA_STRUCT_PREFIX)
        );
    }

    /// The label must depend on the type's identity and nothing else.
    /// Keyed on a `TypeId` it did not: ids are minted per compilation, so
    /// after the stdlib's per-module blobs are merged one label named two
    /// different types, and LLVM — which unifies TBAA nodes by name —
    /// declared two unrelated field accesses to be the same type.
    #[test]
    fn test_two_types_never_share_a_tbaa_label() {
        assert_ne!(ll_tbaa_struct_node("Point"), ll_tbaa_struct_node("Line"));
    }

    // ── Integer-intrinsic stems — exact text + pairwise distinctness ──
    //
    // `cttz`/`ctlz` and `fshl`/`fshr` are one-letter-apart stems; a
    // copy-paste of one const into the other is exactly the silent bug this
    // pins (both compile, both run, one rotates/counts the wrong direction).

    /// Each stem is the intrinsic's name **without** a width: the suffix is
    /// the kernel's to append, and a stem carrying one here would be mangled
    /// twice.
    #[test]
    fn test_int_intrinsic_stems_carry_no_width() {
        for stem in [
            LL_INTR_CTTZ,
            LL_INTR_CTLZ,
            LL_INTR_CTPOP,
            LL_INTR_ABS,
            LL_INTR_BITREVERSE,
            LL_INTR_BSWAP,
            LL_INTR_FSHL,
            LL_INTR_FSHR,
        ] {
            assert!(stem.starts_with("llvm."), "{stem} must be an llvm.* stem");
            assert!(
                !stem.contains(".i"),
                "{stem} already carries a width suffix"
            );
        }
    }

    /// The composed symbol, through the door the lowerings take.
    #[test]
    fn test_int_intrinsic_stems_compose_to_the_llvm_symbol() {
        use axle_codegen_kernel::module::int_intrinsic_symbol;

        assert_eq!(
            int_intrinsic_symbol(LL_INTR_CTTZ, 32),
            "llvm.cttz.i32",
            "count-trailing-zeros at 32 bits"
        );
        assert_eq!(int_intrinsic_symbol(LL_INTR_CTLZ, 32), "llvm.ctlz.i32");
        assert_eq!(int_intrinsic_symbol(LL_INTR_CTPOP, 32), "llvm.ctpop.i32");
        assert_eq!(int_intrinsic_symbol(LL_INTR_ABS, 32), "llvm.abs.i32");
        assert_eq!(
            int_intrinsic_symbol(LL_INTR_BITREVERSE, 64),
            "llvm.bitreverse.i64"
        );
        assert_eq!(int_intrinsic_symbol(LL_INTR_BSWAP, 64), "llvm.bswap.i64");
        assert_eq!(int_intrinsic_symbol(LL_INTR_FSHL, 64), "llvm.fshl.i64");
        assert_eq!(int_intrinsic_symbol(LL_INTR_FSHR, 64), "llvm.fshr.i64");
    }

    /// No two stems collide — the near-twins included, since a collision
    /// would make one builtin lower as another with nothing red.
    #[test]
    fn test_int_intrinsic_stems_are_pairwise_distinct() {
        let stems = [
            LL_INTR_CTTZ,
            LL_INTR_CTLZ,
            LL_INTR_CTPOP,
            LL_INTR_ABS,
            LL_INTR_BITREVERSE,
            LL_INTR_BSWAP,
            LL_INTR_FSHL,
            LL_INTR_FSHR,
        ];
        for (i, a) in stems.iter().enumerate() {
            for b in stems.iter().skip(i + 1) {
                assert_ne!(a, b, "two stems collided on {a}");
            }
        }
    }

    #[test]
    fn test_ll_float_unary_intrinsic_formats_op() {
        assert_eq!(ll_float_unary_intrinsic("sqrt"), "llvm.sqrt.f64");
        assert_eq!(ll_float_unary_intrinsic("fabs"), "llvm.fabs.f64");
    }

    #[test]
    fn test_ll_fptosi_sat_intrinsic_formats_both_widths_in_order() {
        assert_eq!(ll_fptosi_sat_intrinsic(32, 64), "llvm.fptosi.sat.i32.f64");
        // Swapping the argument order must NOT be silently accepted:
        // (64, 32) names a different (and likely non-existent for
        // Axle's i32/i64×f32/f64 matrix confusion) intrinsic.
        assert_ne!(
            ll_fptosi_sat_intrinsic(32, 64),
            ll_fptosi_sat_intrinsic(64, 32)
        );
    }

    #[test]
    fn test_ll_reduce_or_i1_intrinsic_formats_lanes() {
        assert_eq!(ll_reduce_or_i1_intrinsic(4), "llvm.vector.reduce.or.v4i1");
    }

    #[test]
    fn test_ll_reduce_fadd_intrinsic_formats_lanes_and_scalar() {
        assert_eq!(
            ll_reduce_fadd_intrinsic(8, "f32"),
            "llvm.vector.reduce.fadd.v8f32"
        );
    }

    #[test]
    fn test_ll_reduce_smax_and_umax_are_distinct() {
        assert_ne!(
            ll_reduce_smax_intrinsic(4, "i32"),
            ll_reduce_umax_intrinsic(4, "i32")
        );
    }

    #[test]
    fn test_ll_reduce_smin_and_smax_are_distinct() {
        assert_ne!(
            ll_reduce_smin_intrinsic(4, "i32"),
            ll_reduce_smax_intrinsic(4, "i32")
        );
    }

    #[test]
    fn test_ll_reduce_fmax_and_fmin_are_distinct() {
        assert_ne!(
            ll_reduce_fmax_intrinsic(4, "f32"),
            ll_reduce_fmin_intrinsic(4, "f32")
        );
    }

    #[test]
    fn test_ll_reduce_iadd_intrinsic_formats_lanes_and_scalar() {
        assert_eq!(
            ll_reduce_iadd_intrinsic(4, "i32"),
            "llvm.vector.reduce.add.v4i32"
        );
    }

    #[test]
    fn test_ll_field_lvalue_gep_formats_index() {
        assert_eq!(ll_field_lvalue_gep(6), "lv.f.6");
    }

    /// The lvalue-write GEP factory and the read-path GEP factory must
    /// stay distinct for the same index — matched read+write field
    /// accesses (`obj.x = obj.x + 1`) rely on this to not misfile a
    /// write's cache entry under the read's key.
    #[test]
    fn test_ll_field_lvalue_gep_and_ll_field_gep_do_not_collide() {
        assert_ne!(ll_field_lvalue_gep(6), ll_field_gep(6));
    }

    #[test]
    fn test_ll_spawn_arg_ptr_formats_index() {
        assert_eq!(ll_spawn_arg_ptr(0), "spawn_arg_0_ptr");
    }

    #[test]
    fn test_ll_thunk_arg_ptr_formats_index() {
        assert_eq!(ll_thunk_arg_ptr(0), "thunk_arg_0_ptr");
    }

    #[test]
    fn test_ll_thunk_arg_formats_index() {
        assert_eq!(ll_thunk_arg(0), "thunk_arg_0");
    }

    /// `ll_thunk_arg_ptr` and `ll_thunk_arg` share the "thunk_arg_N"
    /// prefix; the `_ptr` suffix must survive so the two never alias.
    #[test]
    fn test_ll_thunk_arg_ptr_and_ll_thunk_arg_do_not_collide() {
        assert_ne!(ll_thunk_arg_ptr(0), ll_thunk_arg(0));
    }

    /// A discarded result is not a launched argument: its spill slot must not
    /// borrow the shape `ll_thunk_arg` numbers, or a dump of the thunk reads
    /// the result as an argument.
    #[test]
    fn test_ll_thunk_result_slot_is_not_an_argument_slot() {
        for index in 0..4 {
            assert_ne!(LL_THUNK_RESULT_SLOT, ll_thunk_arg(index));
        }
    }

    #[test]
    fn test_ll_text_section_formats_name() {
        assert_eq!(ll_text_section("axle_main"), ".text.axle_main");
    }
}
