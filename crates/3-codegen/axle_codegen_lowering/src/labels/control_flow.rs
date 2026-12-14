//! Labels of branches, loops, null-coalescing, printing and lvalue temporaries.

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
/// The latch compare detecting that the induction step left the counter type's
/// domain, which is where an inclusive range ending at the type's last value
/// exits.
pub const LL_LOOP_IND_WRAP: &str = "loop.i.wrap";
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
/// The entry-block slot holding the copy of a struct argument whose callee takes
/// it by a read-only address.
pub const LL_READONLY_ARG_COPY: &str = "readonly.arg.copy";
