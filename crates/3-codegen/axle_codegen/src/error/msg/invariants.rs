//! Internal invariant violations + unsupported-feature templates.
//!
//! Two flavours grouped together because they both describe
//! "compiler couldn't lower this" rather than user-input
//! diagnostics:
//!
//! * **Invariants** — sema-vs-codegen contract violations (a
//!   variant of `HirExprKind::Error` reaches codegen, an LLVM
//!   index slips past the `BUILTINS` table, a stdlib handle class
//!   misses its synthetic ctor, …). Surface as
//!   [`crate::error::CodegenError::Internal`] at the call site.
//! * **Unsupported** — features the HIR accepts but the backend
//!   has not yet lowered (`try-with-resources`, `unset`, nested
//!   type declarations, non-Range for-of, …). Surface as
//!   [`crate::error::CodegenError::Unsupported`].

/// Two `HirLocal`s of one function carry the same `LocalId` — a sema-side
/// write-once violation, the shape a minter seeded from `locals.len()`
/// produces over a table with holes. Refused in every build profile: the
/// index would otherwise keep whichever binding came second, and
/// `current_local` would answer with the wrong `slot_class` or
/// `static_buf_count` with nothing red.
pub fn duplicate_local_id(fn_name: &str, id: u32, first: u32, second: u32) -> String {
    format!(
        "duplicate LocalId {id} in `{fn_name}` at positions {first} and {second}: \
         a sema minter handed one id to two bindings"
    )
}

/// Index lvalue whose receiver isn't a pointer / array.
pub fn index_lvalue_non_indexable(other: impl std::fmt::Debug) -> String {
    format!("Index lvalue over non-indexable type: {:?}", other)
}

/// Index receiver that isn't a pointer / array at all — shared
/// by the read and write paths through
/// [`crate::hir_codegen::mem::compute_index_gep`].
pub fn index_receiver_not_indexable(other: impl std::fmt::Debug) -> String {
    format!("Index receiver is not a pointer or array: {:?}", other)
}

/// A literal's own slot index could not be discharged against the buffer
/// allocated for it. The two are the same number by construction — the buffer
/// is allocated for `elements.len()` slots and the index runs below it — so a
/// refusal here is an internal invariant break, not a program the user wrote.
/// It is a typed error rather than an `unsafe` block with a paragraph, because
/// a paragraph cannot be checked and this can.
pub fn literal_slot_not_in_its_own_buffer(index: usize, count: usize) -> String {
    format!(
        "slot {index} is not inside the {count}-element buffer allocated for \
         this array literal — the index and the count are the same number by \
         construction, so this is a break in that construction"
    )
}

/// A `static_buf_count` overflowed inkwell's `u32` array-type bound when
/// synthesising the `[N x elem]` GEP source type. Counts above `u32::MAX`
/// are rejected upstream by sema / limits, so this is an internal
/// invariant break: a typed error keeps the truncating `as u32` cast (it
/// would synthesise `[0 x elem]` and corrupt `inbounds`) out of the emitter.
pub fn array_count_exceeds_llvm_limit(n: u64) -> String {
    format!(
        "array element count {} exceeds LLVM's u32 array-type bound — \
         a static buffer count this large should have been rejected by \
         sema / limits before codegen",
        n
    )
}

/// `hir_analyses::field_layout` recorded a field permutation that is not one:
/// two fields claim the same slot, or a slot is out of range. Every field
/// access is addressed through that table, so the layout it describes would be
/// wrong everywhere and reported nowhere.
pub fn field_slots_not_a_permutation(id: axle_hir::TypeId) -> String {
    format!(
        "field_layout produced a non-permutation for TypeId({}): two fields share a slot",
        id.0
    )
}

/// A write to a field `hir_analyses::field_inline` folded into its parent gave
/// it something other than a fresh allocation. The gate that chose the field
/// admits it only when *every* write is one, because a value from anywhere else
/// is a value somebody may still hold — so the sub-object has nowhere to be
/// built from, and building it anyway would move an object out from under its
/// owner.
pub fn inlined_field_write_is_not_fresh(id: axle_hir::TypeId) -> String {
    format!(
        "an inlined field of TypeId({}) was assigned a value that is not a fresh allocation",
        id.0
    )
}

/// Stdlib-handle-class lookup returned a non-class `HirTypeDef`.
pub fn stdlib_handle_not_class(id: axle_hir::TypeId) -> String {
    format!("stdlib handle TypeId({}) is not a class", id.0)
}

/// Stdlib handle class's method list is missing the synthetic
/// `_new` ctor that `stdlib_class::register_synthetic_ctor`
/// should have appended.
pub fn stdlib_class_no_new_ctor(class_name: &str) -> String {
    format!(
        "stdlib class `{}` has no `_new` ctor registered on its method list",
        class_name
    )
}

/// `HirCallTarget` variant the codegen doesn't lower yet
/// (Lambda / Import).
pub fn call_target_not_implemented(discrim: impl std::fmt::Debug) -> String {
    format!(
        "hir_codegen: call target not yet implemented: {:?}",
        discrim
    )
}

/// `StringId` overran the program's interned-string table —
/// HIR / codegen out-of-sync.
pub fn string_id_out_of_range(id: impl std::fmt::Display) -> String {
    format!("string id {} out of range", id)
}

/// String literal contained a NUL the LLVM `CString` wrapper
/// can't carry.
pub fn interior_nul_in_string(err: impl std::fmt::Display) -> String {
    format!("interior NUL in string literal: {}", err)
}

/// LLVM didn't return a parameter at the index the HIR call
/// arity claimed — codegen / inkwell out-of-sync.
pub fn param_index_missing(i: impl std::fmt::Display) -> String {
    format!("param index {} missing on LLVM function", i)
}

/// `IntLiteral` carries a non-integer `HirType`.
pub fn int_literal_non_integer_type(ty: impl std::fmt::Debug) -> String {
    format!("IntLiteral with non-integer HirType: {:?}", ty)
}

/// The arena finalizer-count query answered no value.
///
/// `axle_arena_finalizers_len` is declared `i64()`, and `declare_runtime_fn`
/// refuses a divergent signature for a symbol already declared — so a void
/// answer here means the declaration and the call disagree about the ABI.
pub const ARENA_FINALIZERS_LEN_NO_VALUE: &str =
    "internal: the arena finalizer-count query must answer an i64";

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
/// `__axle_llc_bytes` is declared `i64()`, and `declare_runtime_fn` refuses a
/// divergent signature for a symbol already declared — so a void answer here
/// means the declaration and the call disagree about the ABI.
pub const PREFETCH_HOST_QUERY_NO_VALUE: &str =
    "internal: the host cache-size query must answer an i64";

/// `FloatLiteral` carries a non-float `HirType`.
pub fn float_literal_non_float_type(ty: impl std::fmt::Debug) -> String {
    format!("FloatLiteral with non-float HirType: {:?}", ty)
}

// ── Internal invariant violations — phrasing shared across sites.
/// A `CheckedIntNarrowing` cast whose operand or target is not an integer.
/// Sema builds this kind only from `narrowChecked<T>(x)` after refusing every
/// non-integer pair with a typed diagnostic, so reaching codegen with one
/// means that gate was bypassed.
pub const CHECKED_NARROWING_NON_INTEGER: &str =
    "CheckedIntNarrowing cast between types that are not both integers";

/// A `CheckedIntNarrowing` whose target holds every value of its source, so
/// no comparison could fail. Sema refuses that pair (`checked_narrow`'s
/// lossless rule) before stamping the kind; reaching codegen with one means
/// the two readings of the same type pair have drifted, and lowering it
/// would drop the assertion the program asked for.
pub const CHECKED_NARROWING_CHECKS_NOTHING: &str =
    "CheckedIntNarrowing cast whose target holds every value of its source — \
     sema must refuse a check that cannot fail";

pub const HIR_ERROR_REACHED_CODEGEN: &str =
    "HirExprKind::Error reached codegen — sema should have stopped compilation";
pub const MATCH_TYPE_REACHED_CODEGEN: &str =
    "HirExprKind::MatchType reached codegen — sema must resolve every `match type`";
pub const INDIRECT_CALLEE_NOT_FUNCTION: &str =
    "HirCallTarget::Indirect callee is not `HirType::Function` — sema must type an \
     indirect callee by its function signature";

/// A hoisted loop bounds precheck reached codegen with no length source. The
/// pass that emitted it only ever hoists an access whose length it could read,
/// so this means the stamp and the hoist gate have drifted apart — and the
/// tempting fallback (load the header anyway) reads whatever precedes a buffer
/// that has none.
pub const HOISTED_PRECHECK_LENGTH_UNSTAMPED: &str =
    "internal: a hoisted loop bounds precheck carries no length source — \
     `loop_bounds_hoist` hoists only accesses whose length it can read";

/// A closure environment was stamped with the `Shared` tier, which Stage 1
/// never emits (a refcounted environment is a later stage).
pub const UNSUPPORTED_CLOSURE_SHARED_ENV: &str =
    "internal: a closure environment carries the Shared tier — Stage 1 emits only Stack / Heap";
/// An `EnvCapture` / `DropClosureEnv` was lowered outside an active
/// closure body — sema mints these only inside a hoisted closure body /
/// for a registered closure binding.
pub const ENV_CAPTURE_OUTSIDE_CLOSURE: &str =
    "internal: closure environment access outside a closure context — sema stamps EnvCapture \
     only inside a hoisted closure body";

/// `CoroCreate` requires the coroutine lowering (frame alloc +
/// `axle_coro_create`); reaching the dispatcher before it is wired
/// means the async transform minted the node without its codegen
/// counterpart.
pub const CORO_CREATE_NOT_LOWERED: &str =
    "internal: CoroCreate reached codegen before the coroutine lowering is wired";

/// `owned_string_offsets_global` computed a `None` byte offset for an
/// owned-string frame field index — the index is out of range for the
/// LLVM frame struct, i.e. sema's async-frame layout and codegen's have
/// drifted. Distinct from [`CORO_CREATE_NOT_LOWERED`], which marks the
/// whole coroutine lowering as unwired rather than a bad field index.
pub const CORO_OWNED_STR_FIELD_OUT_OF_RANGE: &str =
    "coro_create: owned-string field index out of range for the frame struct — \
     sema and codegen frame layouts have drifted";

/// A catch clause carried a `frame_field` stamp (its binding was promoted
/// to the coroutine frame by async lowering) but the enclosing function
/// exposes no `async_frame` — the two must agree, since only an async
/// resume machine has a frame to store the caught exception into.
pub const CATCH_FRAME_FIELD_OUTSIDE_ASYNC: &str =
    "catch binding stamped with a frame field, but the enclosing function has no \
     async frame — sema's async lowering and codegen have drifted";
pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
    "HirStmtKind::Error reached codegen — sema should have stopped compilation";
pub const HIR_TYPE_ERROR_REACHED_CODEGEN: &str =
    "HirType::Error reached codegen — sema should have stopped compilation";
pub const EMIT_BODY_FN_INDEX_OUT_OF_RANGE: &str =
    "internal: function index out of range while emitting a body — the LLVM \
     function table is declared (and frozen) before body emission, so a missing \
     entry is an upstream invariant break";
pub const NO_ENCLOSING_FUNCTION: &str = "no enclosing function (builder has no insertion block)";
pub const SELF_PARAM_MISSING: &str =
    "super(...) called outside a method/ctor — current_self missing";
pub const ARGV_PARAM_MISSING: &str = "thunk missing argv parameter";
pub const EXIT_CODE_NOT_I32: &str =
    "main's exit value reached __axle_exit as a non-i32 — sema types main's \
     effective return as i32";
pub const FFI_STRING_FREE_NON_PTR: &str =
    "owned_ffi_strings alloca loaded a non-pointer value — sema flagged a non-String local";
pub const FLOAT_BITS_NON_F32_F64: &str =
    "float_bits: Axle's HIR only emits F32 / F64 — an unexpected float type \
     (f16 / f128 / bfloat) reached codegen, which means a sema invariant broke";
// "Leaked past sema" markers + `super` / `spawn` lowering preconditions
// live in the sibling [`super::gate_violations`] module (re-exported).

pub const STRING_CONCAT_EMPTY: &str =
    "StringConcat reached codegen with no parts — sema invariant violated \
     (HIR `StringConcat` is produced from `a + b` or interpolation, ≥ 2 ops)";

/// `HirExprKind::Global(id)` whose id has no entry in
/// `HirProgram::globals` — sema registers one per top-level global, so a
/// miss is an internal invariant break, not a user error.
pub const GLOBAL_ID_OUT_OF_RANGE: &str =
    "Global(id) reached codegen with an id outside HirProgram::globals — \
     sema preregister_ids must push one HirGlobal per top-level constant";

/// `for (x of expr)` / `for (x in expr)` where `expr` is not a
/// `Range<T>` requires the iterator protocol (`expr.iter()`,
/// `Iterator::next`, `Iterator::done`), which codegen does not
/// lower. Only `for (x of lo..hi)` is supported; any other iterable
/// is rejected here rather than silently mis-lowered.
pub const UNSUPPORTED_FOR_OVER_NON_RANGE: &str =
    "for-of/for-in over a non-Range iterable — iterator protocol \
     lowering is pending; only `for (x of lo..hi)` is currently supported";

// ── `fill_heap_buffer` invariants — `aggregates::array::fill_heap_buffer`
//    uses these for the three internal-bug paths (no enclosing
//    function, detached BB, and the unsized-element case the
//    `memset` fast path can hit if a future type lands without a
//    statically-known size). Centralised here so a future rename
//    of either helper only edits one site.

pub const FILL_HEAP_BUFFER_NO_INSERT_BLOCK: &str = "fill_heap_buffer: no insert block";
pub const FILL_HEAP_BUFFER_DETACHED_BLOCK: &str = "fill_heap_buffer: detached block";
/// `aggregates::array::concat` — the spread copy loop needs the enclosing
/// function to append its loop blocks; a detached builder is an invariant
/// break upstream.
pub const CONCAT_NO_INSERT_BLOCK: &str = "array_concat: no insert block";
/// `join_create`'s `{ state, children, count }` frame struct must have a
/// compile-time size (all three fields are fixed-width scalars) — an
/// unsized `size_of` here is a struct-layout invariant break upstream.
pub const JOIN_FRAME_NO_SIZE: &str = "internal: join frame struct has no computable size";
/// The synthesised join-resume function is minted with exactly one
/// parameter (its frame pointer); a missing param 0 is a codegen
/// signature-synthesis invariant break, never a user error.
pub const JOIN_RESUME_FRAME_PARAM_MISSING: &str =
    "internal: join-resume function missing its frame pointer parameter";
pub const FILL_HEAP_BUFFER_UNSIZED_ELEMENT: &str =
    "fill_heap_buffer: unsized element type for memset";

// ── Allocation / runtime-call invariants ─────────────────────────────────

pub const MALLOC_RETURNED_NO_VALUE: &str = "malloc returned no value";
pub const CALLOC_RETURNED_NO_VALUE: &str = "calloc returned no value";
pub const FPTOSI_SAT_NO_VALUE: &str = "fptosi.sat intrinsic returned no value";
pub const FPTOSI_SAT_UNKNOWN_FLOAT_WIDTH: &str =
    "fptosi.sat: source float type is neither f32 nor f64";
pub const MALLOC_ARRAY_UNSIZED_ELEMENT: &str =
    "malloc_array: element storage type has no static size for the header byte count";
pub const MALLOC_ARRAY_SIZE_OVERFLOW: &str =
    "malloc_array: constant header + count * sizeof(elem) byte size overflows u64";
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
pub const MALLOC_ARRAY_BUFFER_HUGE_DYNAMIC: &str =
    "malloc_array_buffer: the huge tier reached the dynamic-count fallback, but sema stamps \
     HugeAlloc only for constant counts — freeing a libc-malloc'd buffer with munmap would corrupt \
     the heap, so the mismatch is refused instead of collapsed to libc";
pub const MALLOC_ARRAY_SUPERSEDED_NOT_A_POINTER: &str =
    "malloc_array: the superseded buffer of a stamped realloc is the pointer a T[] place holds, \
     so lowering it must yield a pointer";
pub const REALLOC_RETURNED_NO_POINTER: &str = "realloc returns the grown block pointer";
pub const REALLOC_OLD_BASE_NOT_A_POINTER: &str =
    "emit_buffer_realloc: the old allocation base is a select between two pointers — the null the \
     C standard turns into a plain malloc, and the header walk-back — so it is a pointer on both \
     arms";
pub const ARENA_INLINE_SLOW_VOID: &str =
    "axle_arena_alloc_slow callsite produced no basic value (signature mismatch in slow-path declaration)";
pub const ARENA_INLINE_NO_INSERT_BLOCK: &str =
    "emit_arena_alloc called without an active insert block / parent function";

// ── `self` / `super` / class hierarchy invariants ────────────────────────

pub const SELF_OUTSIDE_METHOD: &str =
    "`self` used outside a method (no self parameter in current function)";
pub const HIR_LVALUE_ERROR_REACHED_CODEGEN: &str =
    "HirLValue::Error reached codegen — sema should have stopped compilation";
/// A binding named as an lvalue that the current function does not declare.
///
/// The write needs the type the binding's slot was created at, and only the
/// declaration holds it. A missing one is a sema↔codegen drift: the id came
/// from the HIR the same function was lowered from.
pub const LVALUE_BINDING_HAS_NO_TYPE: &str =
    "lvalue names a binding the current function does not declare, so the \
     type its slot holds cannot be read";

pub const DEREF_LVALUE_OPERAND_NOT_POINTER: &str =
    "HirLValue::Deref operand lowered to a non-pointer LLVM value — \
     sema's deref_non_pointer gate should have rejected `*<non-pointer> = …`";

// ── Compound assignment ───────────────────────────────────────────────────

/// A `Compound { op: Bit(_) }` reached codegen with a non-integer
/// operand after coercion to the result type — sema's `compound`
/// bitwise gate (mirror of `binary::bit::check`) should have rejected
/// `f &= g` / `b ^= c` upstream with E0001. Surfacing this as a typed
/// internal error keeps `apply_bit_op` from panicking inside inkwell's
/// `into_int_value()` on a `FloatValue`.
pub const COMPOUND_BIT_NON_INTEGER: &str =
    "compound bitwise op lowered a non-integer operand — sema's bitwise gate \
     should have rejected a float / bool compound bit";

/// A scalar-integer compound arith op (`+= -= *= /= %=` on an integer
/// result type) lowered an operand that is not an `IntValue` after
/// coercion. The `Vec` result type is routed to `arith_vector` before
/// this point, so a non-integer here means an unexpected LLVM shape;
/// surfacing it as a typed internal error keeps `apply_arith_op` from
/// panicking inside inkwell's `into_int_value()`.
pub const COMPOUND_ARITH_NON_INTEGER: &str =
    "compound arithmetic op lowered a non-integer operand on the integer path";

/// A scalar-float compound arith op lowered an operand that is not a
/// `FloatValue` after coercion. Mirrors [`COMPOUND_ARITH_NON_INTEGER`]
/// for the float path so `into_float_value()` never panics on an
/// unexpected LLVM shape.
pub const COMPOUND_ARITH_NON_FLOAT: &str =
    "compound arithmetic op lowered a non-float operand on the float path";

// ── Inc / dec ────────────────────────────────────────────────────────────

pub const INC_DEC_NON_NUMERIC: &str = "inc/dec on non-numeric lvalue";

/// The unwind path's `return undef` propagation reached a function
/// returning a scalable vector (ARM SVE). No Axle function produces one
/// today; emitting an `undef` of it would silently depend on an
/// unsupported target, so the unwind terminator errors loudly instead.
pub const UNWIND_SCALABLE_VECTOR_RETURN: &str =
    "unwind terminator: function returns an unsupported scalable vector type";

// ── Spawn / await composite-result invariants ────────────────────────────

pub const AWAIT_HANDLE_NOT_INT: &str =
    "internal: await/join handle lowered to a non-integer LLVM value — \
     concurrency handles are i64 by ABI contract; sema ↔ codegen type drift";
pub const AWAIT_COMPOSITE_NO_SIZEOF: &str = "await composite result has no computable size_of";
pub const SPAWN_ARGS_NO_SIZE: &str = "spawn args struct has no computable size";
pub const SPAWN_RETURN_NO_SIZEOF: &str = "spawn return composite has no computable size_of";
/// The spawn thunk's composite box path found `result == None` — the
/// target returned void, yet the HIR result type is composite. Distinct
/// from [`SPAWN_RETURN_NO_SIZEOF`] (a composite type with no static
/// size): here the returned value itself is absent. Sema's async
/// return-type gate (E0729) should prevent a void target carrying a
/// composite handle type.
pub const SPAWN_COMPOSITE_RESULT_NONE: &str =
    "spawn thunk: composite result is None on the box path — target returned \
     void but the HIR type is composite; sema's async return-type gate (E0729) \
     should prevent this";
/// Builder had no active insert block after emitting the composite-box
/// or composite-throw basic block inside a spawn thunk. Indicates an
/// LLVM IR builder state violation — should never occur in practice.
pub const THUNK_COMPOSITE_NO_INSERT_BLOCK: &str =
    "spawn thunk: builder has no active insert block after composite-result branch";

pub const DROP_ENUM_NO_BLOCK: &str =
    "internal: DropEnumPayload emitted with no current basic block — the \
     drop-insertion pass placed the cleanup outside a function body";

// ── Control-flow invariants ──────────────────────────────────────────────

pub const BREAK_OUTSIDE_LOOP: &str = "break outside loop";
pub const CONTINUE_OUTSIDE_LOOP: &str = "continue outside loop";
pub const NULL_COALESCE_LHS_NOT_PTR: &str =
    "?? lhs must lower to a pointer (sema must reject non-pointer lhs)";
pub const NULLABLE_TAGGED_NOT_STRUCT: &str = "tagged Nullable must lower to a { i1, T } struct";
pub const RANGE_BINARY_NON_RANGE_TYPE: &str =
    "RangeBinary expression typed as non-Range — sema/codegen invariant broken";
pub const TAIL_RETURNS_NO_RESULT: &str = "tail_returns set but body has no result expression";

// Per-runtime-call "returned void where a basic value was expected"
// invariants are emitted through `runtime_basic_call_returned_void(symbol)`
// (see `error::msg::runtime`), keyed by the runtime symbol name.

pub const RANGE_STRUCT_LOAD_FAILED: &str = "Range struct load failed";

// ── Loops invariants ─────────────────────────────────────────────────────

pub const DO_WHILE_NO_CONDITION: &str = "do-while requires a condition expression";
pub const MEMSET_IDIOM_UNSIZED: &str = "memset idiom: element type has no static size";
pub const MEMCPY_IDIOM_UNSIZED: &str = "memcpy idiom: element type has no static size";
pub const MEMSET_MEMCPY_RECV_NOT_PTR: &str =
    "memset/memcpy idiom: receiver did not lower to a pointer";
pub const ARRAY_FILL_VALUE_NOT_REPLICABLE: &str =
    "ArrayFill: value is not byte-replicable for elem_ty — sema's transforms::array_idioms must guarantee this";
pub const ARRAY_COPY_NON_POINTER_RECEIVER: &str =
    "ArrayCopy: dst or src is not pointer-like — sema's transforms::array_idioms must guarantee this before synthesising the variant";
pub const ARRAY_MOVE_NON_POINTER_RECEIVER: &str =
    "ArrayMove: dst or src is not pointer-like — sema's transforms::array_idioms must guarantee this before synthesising the variant";
pub const MEMMOVE_IDIOM_UNSIZED: &str = "memmove idiom: element type has no static size";
pub const FOR_OF_RANGE_NO_INSERT_BLOCK: &str = "for_of_range: no insert block";
pub const FOR_OF_RANGE_DESTRUCTURE_UNSUPPORTED: &str =
    "destructuring for-of over Range is not supported";
pub const FOR_OF_RANGE_NOT_RANGEBINARY: &str = "for_of_range iterable is not a RangeBinary";
pub const FOR_OF_RANGE_INDUCTION_UNBOUND: &str =
    "for_of_range: induction local must be bound when lowering the loop exit";
pub const FOR_OF_RANGE_ELEM_NOT_INTEGER: &str =
    "for_of_range: range element type is not an integer — sema's hir_checks::range_check (E0518) must reject a floating-point for-of range before codegen";

// ── `abs` builtin invariants — `hir_codegen::builtins::emit_abs` ─────────
//
// Sema's `transforms::abs_idiom` synthesises `Call(Builtin(abs), [Mod])`
// from the source pattern `let v = e % c; if v < 0 { v = -v; }`. The
// codegen emitter routes that to `@llvm.abs.iN`; the messages below
// fire only on shapes the rewriter is supposed to have filtered out.

pub const SREM_ABS_UNSUPPORTED_TY: &str = "abs builtin: unsupported integer type";
pub const LLVM_ABS_NO_VALUE: &str = "@llvm.abs returned no value";

// ── Slot / direct-local invariants — `hir_codegen::slot` ─────────────────

pub const DIRECT_LOCAL_ADDR_OF: &str =
    "attempted to take the address of (or write through) a Direct local — \
     sema marked this binding immutable; param_analysis / for_of_range \
     should never have routed a mutable-or-address-taken local here";
pub const DIRECT_PARAM_ADDR_OF: &str =
    "attempted to take the address of (or write through) a Direct param — \
     sema marked this parameter read-only; param_analysis should never \
     have routed a mutable-or-address-taken param here";

// ── Match / pattern invariants — `hir_codegen::match_expr` ───────────────

pub const STRUCT_PATTERN_SCRUTINEE_NOT_PTR: &str =
    "struct pattern scrutinee is not a pointer (sema must \
     have rejected the mismatch)";
pub const NULL_PATTERN_SCRUTINEE_NOT_PTR: &str =
    "null pattern scrutinee is not a pointer (sema must have \
     rejected the non-pointer scrutinee)";

/// Panic message emitted at runtime when a `match` falls through every
/// arm — sema's exhaustiveness check is queued, so this surfaces a
/// real diagnostic instead of LLVM `unreachable` (which is `ud2` at
/// -O0 and `undef` at -O1+).
pub const NONEXHAUSTIVE_MATCH_PANIC: &str = "non-exhaustive match: scrutinee did not match any arm";

/// Runtime panic message for the trait-dispatch `switch` default arm.
/// Conformance (`hir_checks::trait_conformance`) makes the implementor
/// set exhaustive, so no `__type_id` outside it can reach the default;
/// should the `trait_dispatch_rows` table ever drift from the live class set,
/// this surfaces a diagnostic instead of LLVM `unreachable` UB.
pub const TRAIT_DISPATCH_NO_MATCH_PANIC: &str =
    "trait dispatch: receiver __type_id matched no implementor (vtable drift)";

/// `Or`-pattern emitted with zero branches — sema bug, would
/// otherwise compile to a match arm that never fires.
pub const MATCH_OR_EMPTY_BRANCHES: &str = "or-pattern emitted with zero branches (sema invariant)";

/// Pointer comparison reached `cmp_pointers` with an ordering
/// predicate (Less / Greater / …). Sema's `is_ordered` only accepts
/// numeric / char / unit; a pointer ordering escape is a sema bug.
pub const CMP_POINTERS_ORDERED_UNSUPPORTED: &str =
    "ordered comparison on pointers reached codegen — sema's \
     `is_ordered` should reject this";

/// `RefcountInc` / `RefcountDec` lowered with a non-pointer SSA
/// value. The HIR contract guarantees a pointer-typed operand;
/// anything else is a sema/HIR drift.
pub const REFCOUNT_OP_NOT_POINTER: &str = "refcount inc/dec lowered with a non-pointer operand \
     (sema invariant violated)";

/// Generic "expected a pointer value at this codegen site, got
/// something else" diagnostic. `site` names the call site (e.g.
/// `"refcount_dec"`, `"free"`, `"ffi_string_free"`) ; `ty` is the
/// actual LLVM type. The HIR invariant for every site that calls
/// `expect_pointer` is "the operand lowers to a pointer" ; reaching
/// this branch always points at a sema/HIR drift.
pub fn expected_pointer_at(site: &'static str, ty: impl std::fmt::Debug) -> String {
    format!(
        "{site}: expected a pointer SSA value, got {ty:?} \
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

/// `axle_refcount_decrement` returned `Void` to the RuntimeCall
/// builder, but its ABI declares an `i32` strong-count signal.
pub const REFCOUNT_DEC_VOID_RETURN: &str =
    "axle_refcount_decrement returned void; expected i32 strong-count signal";

/// The codegen builder lost its insert block before emitting the
/// refcount-drop branch.
pub const REFCOUNT_DEC_NO_INSERT_BLOCK: &str =
    "refcount_dec emitted with no active LLVM insert block";

/// `widen_value_to_i64` (spawn thunk return widening) caught a
/// `(value, fut_ty)` pair that doesn't match any of the explicitly
/// enumerated cases.
pub fn spawn_widen_value_unmatched(
    value_kind: impl std::fmt::Debug,
    fut_ty: impl std::fmt::Debug,
) -> String {
    format!(
        "spawn thunk: widen_value_to_i64 caught an unhandled \
         (value kind, future type) pair: ({:?}, {:?})",
        value_kind, fut_ty
    )
}

/// `struct pattern: field index N out of range` — the lowered
/// pattern referenced a field index past the receiver class's
/// declared layout. Indicates a sema/codegen drift.
pub fn struct_pattern_field_idx_oor(idx: u32) -> String {
    format!("struct pattern: field index {} out of range", idx)
}

// ── RTTI invariants — `hir_codegen::rtti` ────────────────────────────────

pub const IS_CHECK_NON_CLASS_TYPEDEF: &str =
    "is-check receiver type id resolves to a non-class HirTypeDef";

/// `is-check receiver isn't a class type: <ty>` — sema accepted a
/// non-class scrutinee for `x is T`. Should be caught by
/// `type_ops::type_check` before reaching codegen.
pub fn is_check_receiver_not_class(ty: impl std::fmt::Debug) -> String {
    format!("is-check receiver isn't a class type: {:?}", ty)
}

/// A type whose layout reserves a `__type_id` slot, but whose definition
/// carries no recoverable name. The tag is derived from the qualified name, so
/// a nameless type observed through its tag is a drift between the layout that
/// reserved the slot and the definition behind it — and a stamp that guessed a
/// value would put an object in a class no reader names.
pub fn rtti_tag_type_has_no_name(ty: axle_hir::TypeId) -> String {
    format!("RTTI tag requested for type id {} which has no name", ty.0)
}

/// Two classes whose qualified names derive to one runtime tag. Refused rather
/// than tolerated: an `is` check would answer true for the wrong class, and a
/// trait `switch` would enter one class's case holding an instance of the
/// other, calling a method against a layout that is not its own.
pub fn rtti_tag_collision(first: &str, second: &str, tag: u32) -> String {
    format!(
        "runtime type tags collide: `{first}` and `{second}` both derive to {tag}; \
         rename one of them"
    )
}

// ── VarDecl / locals invariants — `hir_codegen::dispatch_stmt` ──────────

/// A `Direct` local (no spill, lives in SSA) was emitted without an
/// initialiser. Sema's slot-class analysis should have flagged this
/// as `Spilled` if the binding can be uninit on entry.
pub fn direct_local_no_initialiser(name: &str) -> String {
    format!(
        "Direct local `{}` must have an initialiser — sema invariant violated",
        name
    )
}

/// SIMD vector type whose element type is not a numeric scalar.
pub fn vec_non_scalar_elem(elem: impl std::fmt::Debug) -> String {
    format!(
        "HirType::Vec elem must be a numeric scalar (i8..i64 / f32 / f64), got {:?}",
        elem
    )
}

/// An IR-assembly structural violation surfaced by `axle_codegen_kernel`
/// (`IrError::Shape`) — the kernel refused to assemble IR because a
/// contract the lowerer relies on was broken (e.g. a diamond branch
/// produced a value with no live exit block). `what` names the specific
/// violation; the fixed suffix marks it a sema↔codegen contract breach.
pub fn ir_shape_violation(what: &str) -> String {
    format!("IR-assembly invariant violated: {what} — sema↔codegen contract breach")
}

/// [`ir_shape_violation`] plus the datum only the kernel held at the refusal
/// — *which* symbol drifted, *which* slot exceeded the arity, *which*
/// predecessor carried the conflicting φ value. The invariant stays the
/// stable, greppable part of the wording; `detail` is appended in
/// parentheses so the message reads the same with or without it.
pub fn ir_shape_violation_detailed(what: &str, detail: &str) -> String {
    format!("IR-assembly invariant violated: {what} ({detail}) — sema↔codegen contract breach")
}

// SIMD intrinsic emission diagnostics live in `error::msg::builtin`
// alongside the rest of the `VECTOR_BUILTIN_*` family — see
// `VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA` etc.

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::TypeId;

    /// [`index_lvalue_non_indexable`] (the write/lvalue path) and
    /// [`index_receiver_not_indexable`] (the shared read+write receiver
    /// resolver) diagnose two different call sites over the same
    /// underlying shape (`Debug` of the offending type) — they must not
    /// collapse to identical wording, or a bug report can't tell which
    /// path actually failed.
    #[test]
    fn test_index_lvalue_and_receiver_messages_are_distinct() {
        let lvalue_msg = index_lvalue_non_indexable("I32");
        let receiver_msg = index_receiver_not_indexable("I32");
        assert_ne!(lvalue_msg, receiver_msg);
        assert_eq!(lvalue_msg, "Index lvalue over non-indexable type: \"I32\"");
        assert_eq!(
            receiver_msg,
            "Index receiver is not a pointer or array: \"I32\""
        );
    }

    #[test]
    fn test_array_count_exceeds_llvm_limit_embeds_count() {
        let msg = array_count_exceeds_llvm_limit(5_000_000_000);
        assert!(msg.contains("5000000000"));
        assert!(msg.starts_with("array element count 5000000000 exceeds"));
    }

    #[test]
    fn test_stdlib_handle_not_class_embeds_id() {
        assert_eq!(
            stdlib_handle_not_class(TypeId::new(3)),
            "stdlib handle TypeId(3) is not a class"
        );
    }

    #[test]
    fn test_stdlib_class_no_new_ctor_embeds_class_name() {
        assert_eq!(
            stdlib_class_no_new_ctor("FileHandle"),
            "stdlib class `FileHandle` has no `_new` ctor registered on its method list"
        );
    }

    #[test]
    fn test_call_target_not_implemented_embeds_debug_discriminant() {
        assert_eq!(
            call_target_not_implemented("Lambda"),
            "hir_codegen: call target not yet implemented: \"Lambda\""
        );
    }

    #[test]
    fn test_string_id_out_of_range_embeds_id() {
        assert_eq!(string_id_out_of_range(42), "string id 42 out of range");
    }

    #[test]
    fn test_interior_nul_in_string_embeds_err() {
        assert_eq!(
            interior_nul_in_string("nul byte found in provided data"),
            "interior NUL in string literal: nul byte found in provided data"
        );
    }

    #[test]
    fn test_param_index_missing_embeds_index() {
        assert_eq!(
            param_index_missing(2),
            "param index 2 missing on LLVM function"
        );
    }

    /// [`int_literal_non_integer_type`] / [`float_literal_non_float_type`]
    /// are structurally identical factories one letter apart
    /// (`int`/`float`, `integer`/`float`) — the textbook copy-paste
    /// hazard. Lock both texts and their distinctness.
    #[test]
    fn test_int_and_float_literal_type_messages_are_distinct() {
        let int_msg = int_literal_non_integer_type("String");
        let float_msg = float_literal_non_float_type("String");
        assert_ne!(int_msg, float_msg);
        assert_eq!(int_msg, "IntLiteral with non-integer HirType: \"String\"");
        assert_eq!(float_msg, "FloatLiteral with non-float HirType: \"String\"");
    }

    #[test]
    fn test_expected_pointer_at_orders_site_then_type() {
        assert_eq!(
            expected_pointer_at("refcount_dec", "IntType"),
            "refcount_dec: expected a pointer SSA value, got \"IntType\" \
         — sema invariant violated"
        );
    }

    /// Two different call sites feeding `expected_pointer_at` must
    /// produce two different messages — the `site` argument is the
    /// entire point of the generic factory (so a bug report can tell
    /// `"free"` apart from `"refcount_dec"`).
    #[test]
    fn test_expected_pointer_at_distinguishes_call_sites() {
        assert_ne!(
            expected_pointer_at("free", "IntType"),
            expected_pointer_at("refcount_dec", "IntType")
        );
    }

    #[test]
    fn test_stack_dtor_no_destructor_embeds_class_id() {
        let msg = stack_dtor_no_destructor(TypeId::new(11));
        assert!(msg.contains("TypeId(11)"));
        assert!(msg.starts_with("StackDtor reached codegen for class TypeId(11)"));
    }

    #[test]
    fn test_spawn_widen_value_unmatched_orders_value_then_future_type() {
        let msg = spawn_widen_value_unmatched("IntValue", "Task");
        assert!(msg.contains("(\"IntValue\", \"Task\")"));
    }

    #[test]
    fn test_struct_pattern_field_idx_oor_embeds_index() {
        assert_eq!(
            struct_pattern_field_idx_oor(4),
            "struct pattern: field index 4 out of range"
        );
    }

    #[test]
    fn test_is_check_receiver_not_class_embeds_debug_type() {
        assert_eq!(
            is_check_receiver_not_class("F64"),
            "is-check receiver isn't a class type: \"F64\""
        );
    }

    #[test]
    fn test_direct_local_no_initialiser_embeds_name() {
        assert_eq!(
            direct_local_no_initialiser("counter"),
            "Direct local `counter` must have an initialiser — sema invariant violated"
        );
    }

    #[test]
    fn test_vec_non_scalar_elem_embeds_debug_elem() {
        let msg = vec_non_scalar_elem("String");
        assert!(msg.starts_with("HirType::Vec elem must be a numeric scalar"));
        assert!(msg.contains("\"String\""));
    }

    #[test]
    fn test_ir_shape_violation_embeds_what_and_fixed_suffix() {
        assert_eq!(
            ir_shape_violation("diamond branch missing exit block"),
            "IR-assembly invariant violated: diamond branch missing exit block — sema↔codegen contract breach"
        );
    }

    /// A representative sample of the `pub const` invariant strings must
    /// stay pairwise distinct — two constants colliding on the exact
    /// same wording would make an `Internal` error's message ambiguous
    /// about which invariant actually broke.
    #[test]
    fn test_representative_const_invariants_are_pairwise_distinct() {
        let consts = [
            HIR_ERROR_REACHED_CODEGEN,
            HIR_STMT_ERROR_REACHED_CODEGEN,
            HIR_TYPE_ERROR_REACHED_CODEGEN,
            MATCH_TYPE_REACHED_CODEGEN,
            BREAK_OUTSIDE_LOOP,
            CONTINUE_OUTSIDE_LOOP,
            MALLOC_RETURNED_NO_VALUE,
            CALLOC_RETURNED_NO_VALUE,
        ];
        for i in 0..consts.len() {
            for j in (i + 1)..consts.len() {
                assert_ne!(consts[i], consts[j], "constants at {i} and {j} collided");
            }
        }
    }
}
