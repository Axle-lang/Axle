# Lowering stamps — pre-decided facts codegen reads off the HIR

A family of sema analyses whose only job is to stamp a field on a
HIR node so codegen can read it at lowering time without
re-inspecting the HIR shape. Each pass below mirrors a historical
codegen-side detector / classifier ; the migration moved the
**decision** to sema and left codegen as a strict transcripteur
(`match variant → emit IR`).

The passes are scheduled by `analysis::run_all`
(`crates/axle_sema/src/hir_builder/analysis/mod.rs`). Each one flips
its bit on `HirProgram::analyses_run` so `assert_analyses_ran` (debug
build) catches any pass that didn't execute before codegen consumed
the program.

## `alloc_routing`

Decides the allocation tier for every alloc-shaped HIR node and
stamps the variant.

| Stamps onto | Field | Variants |
|---|---|---|
| `HirAllocation` | `strategy: HirAllocStrategy` | `StackAlloca` / `LibcCalloc` / `HugeCalloc` / `LibcMalloc` / `HugeAlloc` / `ArenaBump` / `SharedAlloc` / `StdlibFfiHandle` |
| `HirArenaAllocation` | `strategy` | same enum |
| `HirMallocArray` | `strategy`, `runtime_check: MallocRuntimeCheck` | `None` / `RequireNonZero` |
| `HirExprKind::ArrayRepeat` payload | `strategy` | same enum |

Thresholds (`STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`) live in
`axle_common::limits`. The classifier reads them and the runtime
huge-page allocator reads the same constants — no drift opportunity.

Must run **after** the `uninit_alloc` transform so the classifier
sees the final `ArrayRepeat.uninit_ok`.

## `index_signedness`

Per-expression signedness stamps used by the i32 → i64 widening
codegen emits before every array GEP.

| Stamps onto | Field |
|---|---|
| `HirIndexExpr` | `idx_signedness: IndexSignedness` (`KnownNonNeg` / `MixedSigned`) |
| `HirRangeBinary` | `signedness: RangeSignedness` (`BothNonNeg` / `MixedSigned`) |
| `HirLocal` | `known_nonneg: bool` |

Codegen picks `zext` vs `sext` for the GEP index and `ULT` / `SLT` for
the range comparison from the variant. Two-pass per function :
`nonneg::compute_nonneg_locals` collects the known-nonneg local set
(literal-≥-0 init, for-of induction over a non-negative range, for-in
over `0..len`, no later mutating write), then `stamp::stamp_block`
walks the body writing the field on each index / range / local.

Replaces the historical `EmitState::nonneg_locals` HashMap that
codegen repopulated at every `for-of-range` entry.

## `loop_unroll`

Combines the source-level `@vectorize` / `@unroll` annotation with
the heuristic detectors that used to live in
`axle_codegen::hir_codegen::loops::auto_hint/` (now deleted) into a
single sema-decided directive.

Stamps `unroll_directive: LoopUnrollDirective` onto `HirForOfStmt` /
`HirForInStmt`. Variants encode small-trip + nested loops,
non-affine indexed reads, and strided-scatter shapes. Codegen reads
the variant at the latch and translates to `!llvm.loop.unroll.count`
/ `!llvm.loop.vectorize.enable` / `!llvm.loop.unroll.disable`.

## `loop_arena_scope`

Stamps `arena_per_iteration: bool` on loop variants whose body
allocates into the arena without leaking refs past the iteration
boundary. Codegen wraps the body between `axle_arena_mark()` and
`axle_arena_reset_to_mark(mark)` so peak arena RSS stays bounded by
one iteration's footprint. See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

Conservative : any loop that observably leaks an `ArenaRef` past the
iteration (returned, stored in a long-lived binding, captured in a
defer that fires outside) does NOT get the stamp — the function-level
arena reset still releases it at function exit.

## `param_abi_attrs`

Stamps `abi_attrs: ParamAbiAttrs { nonnull, noundef }` on every
`HirParameter`. Codegen reads the booleans and applies the matching
LLVM `nonnull` / `noundef` parameter attribute without re-inspecting
the HIR type.

Predicate : `HirType::is_nonnull_pointer` — single source of truth,
shared with the load-side analysis below.

## `load_abi_attrs`

Stamps `load_attrs: LoadAbiAttrs { nonnull }` on every `HirFieldExpr`
(both `Field` and `SafeField` kinds). Codegen attaches `!nonnull`
metadata to the load instruction from the stamp instead of testing
the HIR type. For `SafeField` (`obj?.field` → `expr.ty == Nullable(inner)`),
the analysis peels the Nullable wrapper before testing so the inner
load — emitted inside the receiver-non-null branch — carries the
correct `!nonnull` attribute.

`noundef` and `dereferenceable` slots are reserved on `LoadAbiAttrs`
but not populated today : both need pointee-size data the load site
doesn't always carry.

## `subclass_closure`

Per-class transitive subclass list, populated once after the type
table is finalised.

| Stamps onto | Field |
|---|---|
| `HirProgram` | `subclass_closure: HashMap<TypeId, Vec<TypeId>>` |

Each entry `subclass_closure[parent]` lists `parent` itself followed
by every class whose `base` chain reaches `parent`, in
declaration order. Codegen's exception dispatch reads
`program.subclass_closure[&expected]` instead of recomputing the
transitive `extends` closure per catch arm (was O(N×K) for N classes
and K catches ; now O(1) per catch).

## `ffi_string_ownership`

Per-function flag on every `HirLocal` that holds an owned `AxleString`
returned from a `#[axle_native]` shim. Stamps
`HirLocal::owns_ffi_string: bool`. Codegen emits the libc `free` of
the underlying buffer at function exit for stamped locals.

Replaces the historical `EmitState::owned_ffi_string_locals` HashSet
that codegen repopulated at function entry.

## See also

- [`effects.md`](effects.md) — `may_throw` + `purity` + `termination`
- [`shape.md`](shape.md) — `arena_usage` + `ctor_init` + `loop_shape` + `main_signature`
- [`tail-call-inline.md`](tail-call-inline.md) — `tail_call` + `inline_decision`
- [`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md) — codegen consumer for most stamps above
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — `HirAllocStrategy` lowering matrix
