# Remaining Work

Master index of what's left after the `AXLE_AUDIT_REFONTE_v5.md`
refonte landed. All 17 phases of v5 (Partie 1 + A → P) are closed —
see the git log (`refactor(...)`: A..P commits). The audit file
itself has been removed from `.claude/audit/` now that it's fully
applied.

**What v5 closed** (cross-reference against the prior V4 ledger):

- `TypedProgram` wrapper + `program.clone()` — **closed** (Phase M).
  Every consumer moved to `HirProgram` + `&Program` directly.
- `Analyzer` / `SymbolTable` / `pass1_declare` scaffolding — **closed**
  (Phase L). `axle_sema::lib.rs` is a thin delegator to
  `hir_builder::build_hir*`.
- 4 `convert_*` boilerplate / 3 lowerer duplicates / 4 `build_hir*`
  cross-product / 2 declaration dispatchers — **closed** by Phases G /
  H / I / N (`HirFunctionBuilder`, `lower_named_alloc`,
  `DeclarationVisitor`, `AnalyzeOptions`).
- 4 HIR walkers hand-rolled (`escape`, `ownership_check`,
  `exception_check`, `type_check`) — **closed** by Phase J. All four
  now ride on `HirVisit` / `walk_hir_*`.
- `misc.rs` 620-line catch-all — **closed** by Phase F. Split into
  `runtime_call`, `allocation`, `loops`, `strings`, `match_expr`,
  `pending`, `exceptions`, `synchronized`.
- 4 residual `TypeId::new(0)` sentinels — **closed** by Phase P.
  Every production site now returns `HirExpr::Error` or early-exits
  cleanly after emitting its diagnostic.
- `range_binary` / `lower_llvm_call` silent placeholders — **closed**
  by Phase F (B-03) + Phase C (B-04). Both fail loudly now instead of
  masking sema bugs.
- Residual LLVM label literals / naming HashMap scatter — **closed**
  by Phases A / K (`labels.rs` factories + `NamingCache`).

**Related V4 items closed by v5** (remove from follow-up audits):
- E.1 / E.2 / E.4 builders — delivered as Phases G / D / E / C / H.
- R-01 / D-02 sentinel diagnostics — all 4 audit-listed sites
  (`function.rs`, `type_ops.rs`, `scoped_path.rs:33`, `:39`) closed
  in Phase P. Production-code `TypeId::new(0)` now only survives
  inside `#[cfg(test)]` blocks.
- G.6.7 `TypedProgram` simplification — closed at the wrapper layer
  (Phase M); the *Memory HIR migration* sub-task stays open as
  Priority 1 below.

---

## Open items

### ✅ Sema + codegen rearchitecture audit — FULLY APPLIED (44 / 44)

`AXLE_SEMA_CODEGEN_REARCHITECTURE.md` — 42 of 42 original items plus
the 2 extras (BUG-SEMA-17 invalid-cast rejection, BUG-SEMA-21 stdlib
TypeId(0) sentinel) all closed across the 50-commit range
`80b8420..008baec`. Audit file **retired** per v5 precedent; git
history preserves it.

**What the 50 commits shipped** (no further work required):

- **Canonical assignability** — `axle_sema::assignability::is_assignable(from, to, ctx: AssignContext)` replaces 7 divergent helpers. User↔User now walks the `base` chain via `SemaCtx::is_subclass_or_same` (D7). Commits `ae4d02d`, `2b7dc46`.
- **Numeric promotion + lvalue typing** — `numeric_promote` and `lvalue_typing::lvalue_type(ctx, lv)` modules; inc/dec no longer hardcodes `I32`. Commits `dd62299` + `588a1d2`.
- **Pretty type names** — `SemaCtx::pretty_type` / `pretty_type_id` replace `format!("{:?}", ty)` in diagnostics. Commits `0f2087e` + `5e5161c`.
- **HIR variants purge sentinels** — `HirType::Error` (for diagnosed subtrees), `HirExprKind::Global(GlobalId)` + `HirGlobal`, `HirExprKind::SafeField`, `HirPattern`. Commits `353601a`, `08ee87a`, `693bf1d`, `ae5e3ea`.
- **Error message centralisation** — every diagnostic string lives in `crate::error::msg::` (codegen) or a named `SemanticError::` factory (sema). Commits `a2fdd25`, `fa81abd`, `d92d25b`, `af927d3`, `f24c2a3`.
- **Codegen helpers** — `HirCodegen::opaque_ptr_type`, `call_basic_value`, `unit_placeholder`, `const_bool`, `const_i32_zero`. Commits `18d4532`, `cc299be`, `7c2db7a`.
- **Labels centralised** — ~45 inline LLVM label strings + `LL_FPTRUNC` (E5). Commits `80b8420`, `ba5f931`.
- **ABI symbols centralised** — `SPAWN_I64`, `AWAIT_I64`, `RAW_ALLOC`, `RAW_FREE`, `MAIN`. Commit `af64d23`.
- **Sema bug fixes** — D1 struct_init order, D2 assign lvalue type + assignability, D3 arith widening, D4 block-expr tail, D5 type-checks (unary/bit/deref/spawn/this/refcount/index), D6 match guards (verified AST has no guard field), D7 User base chain, D8 lambda signature, D9 method return path, D10 pre-pass panics → diagnostics. Plus BUG-SEMA-17 cast rejection, BUG-SEMA-21 stdlib TypeId(0) sentinel killed.
- **Codegen bug fixes** — E1 real enum variant indices, E2 diamond robustness, E3 mem::index GEP shape, E4 malloc_array → heap, E5 LLVM arith widening, E7 throw → sema, E8 println variadic, E9 cross-compile TargetSpec, E10 dead LINKER_LIB_LIBCMT, E11 spawn thunk factory, E12 HirPattern::Unsupported, E13 `get_first_use`, E14 drain defers, E15 dedupe strings, E16 unreachable-on-missing-return.

### ✅ Reviewer + Coherence pass on `axle_sema` — APPLIED (7 / 8 items)

Post-audit quality + architecture sweep. The `reviewer` agent
graded the crate `NEEDS WORK` (0 S1 / 4 S2 / 7 S3 / 3 S4) and the
`coherence` agent produced a 5-move re-architecture plan
(`.claude/audit/AXLE_SEMA_COHERENCE_PLAN.md`). Landed across 7
commits `cc19083..3ea9da4`:

- **Code-safety fixes (reviewer S2)** — `stmt::unset` no longer
  emits `LocalId::new(0)` on the param error path (reg. test
  `unset_param_emits_expression_error_not_unset_zero`);
  `is_subclass_or_same` dedupped into
  `assignability::walk_class_base` + named
  `MAX_INHERITANCE_DEPTH = 64` constant; `stdlib_class::lower_type_ref`
  returns `HirType::Error` + stderr warning on unknown user type
  (was silently `Unit`); `stdlib_class::register_methods` warns
  on missing metadata export (was silent `continue`).
- **Dead code removal (reviewer S3-002/004/007)** —
  `SemanticError::invalid_defer` (0 callers), `SemaCtx::lookup_type`
  (0 callers), `let _ = class_name` / `let _ = export.ffi_symbol`
  red-herrings in `synthesise_native_fn`.
- **Merge `peel_indexable` duplicates (reviewer S3-003)** — the
  narrower copy in `expr/assignment.rs` diverged from the
  recursive `expr/collections.rs` copy (no `Nullable` peel). Both
  now import the recursive version from `hir_builder::types`.
- **Architecture moves (coherence P-01..P-05)** —
  `src/types.rs` (dead `TypeChecker`, 248 L) deleted;
  `hir_builder/type_check.rs` split into `flow.rs` (control-flow
  validators + reachability, 217 L) + `type_check.rs`
  (`ReturnTypeChecker` only, 68 L); `hir_builder/mod.rs` shrunk
  from 797 → 216 by extracting `SignatureVisitor` +
  `RegisterVisitor` + `LowerVisitor` into `passes.rs` (635 L);
  `spawn` moved from `pointer_ops.rs` to `access.rs` (sibling of
  `await_expr`); `NamingCache` got section-divider comments
  separating name-resolution from shape tables; `synthesise_native_fn`
  extracted `make_native_params` helper (87 L → ~45 L).
- **Doc touches (reviewer S4-001/003)** — `MAX_INHERITANCE_DEPTH`
  constant replaces the magic `0..64`; `lookup_type_or_err` doc
  comment no longer recommends the `TypeId::new(0)` sentinel it was
  purged of.

Sema 385/385, codegen 64/64, samples integration green throughout.

### Reviewer + Coherence pass — remaining items

One reviewer warning deliberately skipped + one documented non-goal:

1. **S3-005 — `hir_builder/expr/mod.rs` dispatcher (508 L)**
   (**deliberately skipped, do not revisit without fresh evidence**)
   The reviewer flagged the file as "big because `convert_expression`
   is a single 350-line match arm-per-variant". After rereading, the
   match is already grouped thematically with blank-line blocks
   (literals → identifier/this/scoped → unary → binary → string →
   collections → pointer_ops → control → type_ops → assignment → …)
   and each arm is 1–3 lines. Splitting into sub-dispatchers would
   add indirection without reducing navigation cost — you'd still
   open this file to learn where a variant goes. Re-open only if a
   **new** code smell emerges (e.g. two variants start sharing
   non-trivial pre/post logic).

2. **Coherence F-03 / P-04 Option B — split `SemaCtx` or
   `NamingCache`** (**non-goal, documented**)
   `SemaCtx` mixes per-function transient state (scope,
   current_locals, id counters) with program-wide persistent state
   (program, errors, naming, stdlib_meta). `NamingCache` mixes
   name-resolution maps with semantic shape tables. The P-04
   section-divider comments already landed document the boundary.
   A real split is a non-goal — `save_function_state` /
   `restore_function_state` need both clusters mutated atomically,
   and splitting `NamingCache` would churn ~30 call sites for
   marginal gain. Re-open only if a new pass needs to consume
   exactly one half.

3. ✅ **Coherence F-02 naming sanity** — `type_check.rs` renamed to
   `return_type.rs` (matches the sole inhabitant `ReturnTypeChecker`).
   Public entry point `return_type::check`. Cross-references updated
   in `flow.rs` + `mod.rs`.

### ✅ User-discovered bugs (2026-04-24) — **ALL CLOSED**

Four run-time bugs surfaced during sample-program testing after
the v5 audit retired. All four are fixed, each with a dedicated
`EXPECTED_EXIT` regression sample in
`tests/samples/compile_pass/`:

- **BUG-SEMA-24** — integer literal truncated to i32 before i64
  widening. Commit `8e6bf1e`. `int_literal_with_target` now
  threads the declared type (`AssignContext::VariableInit`)
  through so `let n : i64 = 600_851_475_143;` keeps the full
  value. Regression sample:
  `integers/literal_i64_no_truncation.axle`.

- **BUG-CG-24** — `for (x of a..b)` executed once with `x = 0`.
  Commit `747ab54`. `stmt::lower` now intercepts `ForOf` / `ForIn`
  whose iterable type is `HirType::Range(_)` and routes to
  `loops::for_of_range`, which emits the canonical
  `i = lo; while i < hi { body; i += 1 }` shape with an entry-BB
  induction slot. Regression sample:
  `control_flow/for_of_range_iterates.axle`.

- **BUG-CG-25** — `let` inside a loop body overflowed the stack
  after ~60 k iterations. Commit `a539092`. Every `build_alloca`
  site migrated to the new `HirCodegen::build_entry_alloca`
  helper, which repositions the builder in the function's entry
  BB before emitting the alloca. Regression sample:
  `control_flow/let_in_loop_no_overflow.axle` (100 k iterations).

- **BUG-CG-26** — `arr[i] = value` crashed the compiler.
  Commit `e974ffe`. Read and write paths now share
  `mem::compute_index_gep` so they dispatch on `peel_to_array`
  uniformly, and `receiver_base_ptr` special-cases Local/Param
  receivers so the write lands on the canonical alloca slot
  instead of a fresh rvalue spill. Regression sample:
  `arrays/array_index_write.axle`.

### ✅ AXLE_AUDIT.md Phase A–G — **CLOSED (22 / 28 audit items)**

`AXLE_AUDIT.md` tracked 28 follow-on items after v5. Phases A–G
landed across commits `2a94c52..af92582` on `dev`:

- **Phase A — foundations** (`2a94c52`): `axle_common::abi::{stdlib_naming,
  printf_spec, symbol::SPAWN_THUNK_PREFIX}`; `axle_hir::indices::TypeIndices`;
  `HirCodegen::build_entry_alloca`; `hir_codegen::numeric`.
- **Phase B — 7 critical bugs** (`a539092..747ab54`): listed above
  plus BUG-CG-27 match-binding (`3cecad9`), BUG-CG-28 Downcast
  refusal (`f36f1db`), BUG-CG-cross-lib-suffix (`55093de`).
- **Phase C / E polish** (`2ed6154`, `7273bee`): cmp coercion via
  `numeric::coerce_numeric`; `resolve_type` unknown → `HirType::Error`;
  `SemanticError::*` factories migrated to `&str`; `Compiler::with_stdlib`
  override; `span_index::smallest_enclosing` rev-iter (output-sensitive).
- **Phase D — centralisation** (`01e6148`): `stdlib_naming` consumed
  in sema + codegen; `printf_spec` unified in `builtins`; `TypeIndices`
  replaces the three inline mirror HashMaps in `HirCodegen`;
  `resolve_method` O(T) → O(1) via `indices.class_defs`.
- **Phase F — perf** (`83c5096`): `HirProgram::intern_string` O(1) via
  reverse `HashMap`; `method_fn_id` zero-alloc (byte-slice compare);
  `StackPromoter` borrows the handle-class set.
- **Phase G — hygiene** (`82d668b`, `c32f300`, `6432558`, `8e9c58f`):
  retire legacy `axle_hir::{call_graph, field_resolution, ownership_map}`
  (zero consumers); `Target::initialize_native` via `Result`;
  `stdlib_class` drift → `SemanticError` channel instead of stderr;
  `target.rs` silent-fallback (was stderr); `LL_PRINT` rename to
  disambiguate from `fn_name::PRINT`; `assert_well_formed` catches
  `HirType::Error` leaks; `ddbb484` UTF-16 LSP positions + ScopeEnv
  rev-indices.
- **Range standalone reject** (`923dd42`): new
  `hir_builder::range_check` pass emits E0001 for
  `HirExprKind::RangeBinary` outside the iterable position of a
  for-of / for-in.
- **SafeField lowering** (`af92582`): `mem::safe_field` emits the
  null-guard diamond for `obj?.field` — reference-typed fields
  lower end-to-end; scalar fields return `Unsupported` with a
  message pointing at the wrap-in-reference workaround.
- **Migration `import` → `use`** (`e80947c`, `929407a`): Rust-style
  `use path::X;` fully replaces `import { X } from "path";`.
  `import` kept as a reserved token that surfaces a rewrite-hint
  error. All samples + inline tests migrated.

### Open audit items (not addressed, too big / blocked)

| # | Audit section | Reason |
|---|---|---|
| BUG-CG-28 Option B | §2.6 | RTTI tag + typeinfo globals — new feature |
| SafeField scalar | §3.3 | Requires boxed Nullable<scalar> design |
| NodeId vs HirIds | §3.15 | ~200 mechanical site changes, churn |
| LSP Phase 5 | imports roadmap §5 | path-aware completion — multi-day |
| stdlib Range<T> | priority 3 | blocked on stdlib design decision |
| Real TryCatch | priority 1 | landing-pad + personality function, 1-2 weeks |
| Async refactor | priority 4 | blocked on TryCatch |

### ✅ Memory pass retirement — **CLOSED**

Two-step retirement:

1. Commit `1519b39` stripped `axle_memory`'s AST-walking pipeline
   (CFG builder + 7 analyses + expr walker, ~2340 lines). Five of
   the seven "check" analyses were `Vec::new()` stubs; the two
   real walkers (`auto_defer`, `escape`) produced best-effort
   results no downstream pass consumed.
2. The scaffold crate that was left behind (`SafetyAnalyzer::analyze`
   returning `Ok(())` unconditionally + `SafetyError` enum with zero
   emitters) was itself removed — see the follow-up commit. The
   workspace no longer has an `axle_memory` member;
   `axle_cli::pipeline::run_analysis_pipeline` drops the no-op
   `SafetyAnalyzer::analyze` call, and `axle_cli::errors` drops
   `print_safety_errors`.

Future HIR-based safety detections will live as `HirVisit` walkers
directly inside `axle_sema`, emitting `SemanticError` via the
existing diagnostic channel — same pattern as `ownership_check`,
`exception_check`, `type_check`. Creating a separate crate for
them hid a pipeline stage behind an API contract that turned out
to have zero implementation cost.

### Priority 1 — Real TryCatch with LLVM landing pads (H.6 full)

The current MVP (`hir_codegen::exceptions::try_catch_stmt`) drops
catch clauses — a throw unconditionally aborts via
`__axle_throw` + `unreachable`.

Why not `setjmp`/`longjmp`: see commits `eb2416d / ca2fa71 /
4deeeeb`. Two walls:
1. Wrapping `setjmp` in a Rust/C function is UB — longjmp restores
   SP to a frame that has already returned.
2. Emitting `_setjmp` directly on Windows MSVC needs SEH unwind
   metadata (`.xdata` / `.pdata`) that inkwell doesn't synthesise.

Correct path: LLVM's native exception handling via
`invoke` / `landingpad` / `resume`. inkwell 0.5 exposes all three:
`Builder::build_invoke(fn, args, normal_bb, catch_bb)`,
`Builder::build_landing_pad(...)`, `Builder::build_resume(val)`,
`FunctionValue::set_personality_function(...)`.

Subtasks:
1. Write `__axle_personality` in `axle_runtime::exception`.
2. `HirCodegen` side-table mapping "current try-scope" → landing-pad BB.
3. Replace every `build_call` inside a try scope with `build_invoke`
   routing to that landing pad.
4. Lower `HirTryCatchStmt` to landing-pad + typeinfo comparison chain
   + unreachable rethrow tail.
5. Minimal RTTI: a `<ClassName>_typeinfo` global per class + runtime
   `strcmp` dispatch.

Scope: 1-2 weeks. Ship behind a feature flag until
`tests/samples/compile_pass/control_flow/try_catch_basic.axle` runs
AND catches correctly.

### Priority 2 — LSP (pre-salsa MVP: P0 + P1 + P2 all done)

L.0 scaffold through L.4 all landed. `axle_lsp` covers every
feature from Phases 1-4 of the spec's 5-phase plan
(`.claude/docs/specs/12-TOOLING-LSP.md` §41): `initialize`,
`publishDiagnostics`, `hover`, `definition`, `documentSymbol`,
`completion`, `signatureHelp`, `references`, `rename`,
`prepareRename`, `inlayHint`, `semanticTokens/full`,
`codeAction` (quickfix for E0002), `workspace/symbol`.
Tracing → stderr, panic-safe handlers, 27 tests in-crate
(916 workspace-wide). `Document.last_good_analysis` survives
error states so code actions and completion keep working
while the user types. What's left is Phase 5: the **salsa
incremental layer** (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl).

### Priority 3 — stdlib `Range<T>` + real `range_binary` lowering

Since v5 Phase F, `range_binary` emits `CodegenError::Unsupported`
instead of a silent `i8 0`. A real implementation needs:

1. `Range<T>` struct in a new `crates/axle_stdlib/axle/range.axle`.
2. `HirExprKind::RangeBinary` lowering to a `StructInit` of the
   runtime `Range` type.
3. `for x of 0..n` lowering in HIR builder accepts the new shape.

Blocked on: stdlib Range design decision (inclusive/exclusive flag?
iteration via trait impl?).

### Priority 4 — Async refactor

Audit: `.claude/audit/AXLE_ASYNC_AUDIT.md`. Thread-based
concurrency is **live with arguments**:

- `spawn fn(args...)` on any top-level function with primitive /
  pointer args compiles end-to-end. Args are evaluated eagerly,
  packed into a heap struct via `axle_raw_alloc`, the thunk
  unpacks via `struct_gep` + `load`, calls the target, frees the
  struct, and widens the return to i64.
- `await future` retrieves the i64 result and narrows to the
  HIR target type (trunc / bitcast / inttoptr).
- Four samples exercise the pipeline end-to-end under
  `tests/samples/compile_pass/concurrency/`:
  `spawn_await_basic`, `spawn_void`, `parallel_spawn`,
  `spawn_with_args`, `spawn_mixed_args`.
- See `axle_codegen::hir_codegen::concurrency` +
  `axle_runtime::thread`.

Also **live**: stdlib classes with handle-backed ABI.
`import { AtomicInteger } from "std/concurrent"` synthesises a
`HirTypeDef::Class` (added to `program.stdlib_handle_classes`) that
codegen lowers to LLVM `i32`. `new Foo(args)` routes directly to
`__axle_stdlib_<module>_<Class>_new(args)` (a `#[axle_native]`
symbol the Rust FFI side provides). Method calls pass the handle as
first arg. Verified end-to-end:

- `atomic_integer.axle` — single-thread counter → exit 9.
- `atomic_across_threads.axle` — two workers share an
  `AtomicInteger`, increment 5 each → exit 10.
- `channel_send_receive.axle` — cross-thread i32 through
  `UnboundedChannel` → exit 123.

Still open (priority order):

1. **`spawn` on method / constructor / builtin / lambda / import
   targets** — currently `Unsupported`. Same thunk pattern as the
   top-level function case; constructor case is the most natural
   next step.
2. **Composite return types** from `spawn` — structs / tuples
   don't fit in an i64, need to box into a separate result struct.
3. **`Thread.start(runnable)` / `ThreadPoolExecutor.execute(task)`**
   — native impls intentionally stubbed and log to stderr. A real
   impl needs a Runnable callback ABI (Axle closure boxed + called
   from Rust). Recommendation: **use `spawn fn()` instead** — it's
   strictly more capable than `Thread.start` for current Axle,
   since the class-based API carries no closure support either.
4. **Panic propagation** — a panic in a spawned thread currently
   logs `eprintln!` and returns `0` to await. Propagating it as an
   Axle exception needs the real TryCatch landing-pad work
   (Priority 1).
5. **`async fn` / `async { block }` state-machine lowering** —
   still returns `Unsupported`. Needs coroutine transformation.
6. **Event-loop runtime** (`mio` / epoll) for non-blocking I/O —
   current `await` blocks the calling OS thread.
7. **Non-handle stdlib classes** (if any arise later) — the
   handle-i32 representation assumes every stdlib class is backed
   by a Rust `handles::register` entry. Classes with different
   native shapes (variadic fields, multi-field opaque values)
   would need a second representation mode.
8. **Factory-function bodies** (`atomicIntegerNew`, etc.) remain
   in the stdlib bitcode but that bitcode isn't linked into user
   binaries. The synthesised ctor routes around them by calling
   the native `_new` directly, so factories are effectively
   redundant — candidate for removal in a stdlib cleanup pass.
9. **Data-race / escape detection** as `HirVisit` walkers inside
   `axle_sema` (blocker cleared by the `axle_memory` removal).

---

## Small cleanups

### A.5 — `wildcard_enum_match_arm = deny`

Add `#![deny(clippy::wildcard_enum_match_arm)]` to each crate root.
Estimated 107 sites; fix each by enumerating the missing variants.
One afternoon.

### R-09 — TODO/FIXME/MVP comments

Inventory:

```bash
rg -c 'TODO|FIXME|MVP' crates/
```

The count dropped from 72 to 36 after the v5 refonte + memory
crate purge. Remaining comments are mostly **MVP** markers
documenting intentionally-scoped behaviour (e.g. "MVP: every AST
pointer becomes HeapOwned"), not broken code — they read as
roadmap pointers, not bugs. Actionable items:

- `axle_sema/src/error.rs` — the six `TODO(04-SEMA): Not yet
  integrated` constructors were deleted as dead code (commit
  `b12d0ad`).
- `axle_runtime/src/lib.rs::init()` — empty stub with zero callers
  deleted (commit `2115695`).

### ✅ Nested function proper support — **CLOSED**

`stmt/mod.rs::lower_nested_function` snapshots the parent's scope
+ locals + id counters via `SemaCtx::save_function_state`, calls
`function::convert` to build the nested `HirFunction`, pushes it
onto `program.functions`, registers it in `functions_by_name`,
and emits `HirStmtKind::NestedItem(Function(fid))` at the nest
point. Codegen treats the marker as a no-op — the body is
emitted independently via the normal top-level function walk.
No closure captures yet (would need a full env-threading pass);
an outer local referenced from a nested fn surfaces as E0002.

### ✅ Global variable proper codegen — **CLOSED**

Landed with v5 Phase C: `HirExprKind::Global(GlobalId)` variant +
`HirGlobal` entries on `HirProgram.globals`. `identifier::check`
now produces `Global(id)` instead of the retired
`Local(u32::MAX)` sentinel; codegen's `expr::lower` handles the
variant directly (`HirExprKind::Global(id) => ...` in
`hir_codegen/expr.rs`). The only remaining `u32::MAX` references
in the codebase are doc comments or a single defensive sentinel
on an already-diagnosed field path (commented
`field_not_found` branch in `expr/allocation.rs`).

### ✅ Forward-reference return types — **CLOSED** (commit `bf7e53d`)

`preregister_signatures` now runs between `preregister_ids` and
`lower_declarations`, populating `NamingCache.fn_return_types` for
every top-level function, class method, constructor, destructor,
and `impl`-block method. `calls::resolve_return_type` consults this
map first and falls back to `program.functions[fid]` only for
callees the pre-pass didn't see. Forward references
(`let x : i32 = helper()` with `helper : string` declared later)
now surface the expected type-mismatch diagnostic instead of being
masked by `Unit`-source permissiveness. Regression test:
`tests::core::test_forward_reference_return_type_resolves`.

### ✅ Match pattern lowering — **CLOSED**

Landed with v5 Phase C (commit `ae5e3ea`): `HirMatchArm.pattern`
is now `crate::pattern::HirPattern`, not `axle_ast::Pattern`. Sema
lowers via `hir_builder::expr::match_expr::convert_pattern`.
Codegen consumes `HirPattern` directly in `match_expr::pattern_matches`.
`HirPattern::Binding` further migrated from `String` →
`LocalId` in commit `e7a5245` so codegen can bind the scrutinee
(fixes BUG-CG-27). Exhaustiveness + destructuring stay as future
work when a concrete consumer needs them.

### ✅ Mutex blocking (H.4 follow-up) — **CLOSED**

`axle_runtime::mutex` now implements a **re-entrant blocking**
mutex per key (matches Java `synchronized` semantics). Each
`lock_ptr` gets its own `PerKey { raw: parking_lot::RawMutex,
owner_tid, reentries }`. Same-thread re-entries bump a counter;
cross-thread contention blocks on the `RawMutex`.
`axle_mutex_unlock` drops the reentry counter and releases the
raw mutex on the final balancing call. A cross-thread blocking
test (`second_thread_blocks_until_owner_releases`) proves the
lock actually serialises.

---

## Resumption checklist

- [ ] `cargo test --workspace` green (sema 388, codegen 66, hir 45,
      common 27, parser 73+, lexer 14, LSP 7+, CLI integration 6/6).
      Zero warnings on `cargo build --workspace`.
- [ ] `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.
- [x] **BUG-SEMA-24 / BUG-CG-24 / BUG-CG-25 / BUG-CG-26** — all
      four user-discovered critical bugs CLOSED (2026-04-24). See
      §"User-discovered bugs" above for commit pointers.
- [x] **AXLE_AUDIT.md Phases A–G** — 24 / 28 items closed on `dev`
      between commits `2a94c52..2c2196f`. The four that remain
      are listed in §"Open audit items" and all require either a
      product decision or multi-day work.
- [x] **Migration `import` → `use`** — Phases 1–6 complete; old
      syntax rejected with rewrite-hint error.
- [ ] Next in priority order:
      1. **Real TryCatch** with LLVM landing pads (Priority 1).
      2. **LSP Phase 5 salsa** (Priority 2 — see `lsp-roadmap.md`).
      3. **stdlib `Range<T>`** (Priority 3).
      4. **Async refactor** (Priority 4, blocked on TryCatch).
      5. **A.5 wildcard_enum_match_arm = deny** — 92 sites as of
         2026-04-24; mechanical but each arm needs a decision
         about whether wildcards signal "we intentionally don't
         care about new variants" (keep the wildcard with a
         `// SAFETY` comment) or "genuine dispatch" (enumerate).
         Half-day of work.
      6. **R-09 TODO/FIXME inventory** — ~36 remaining, mostly MVP
         markers (e.g. "MVP: every AST pointer becomes HeapOwned")
         documenting intentionally-scoped behaviour, not bugs.

---

## Invariants to preserve

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly (Phase M). Do not re-introduce a
  `TypedProgram`-style wrapper.
- **`try_catch_basic.axle` compiles + runs end-to-end.** Any rewrite
  of Priority 2 must preserve at least the happy-path sample.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics on
  bad deserialisation. The `prelude.toml` → `stdlib_meta.bin` path
  is authoritative.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new `HirExprKind` /
  `HirStmtKind` / `DeclarationKind` must fail to compile in every
  pass that cares (sema walkers + codegen dispatchers +
  `walk_hir_*`). No silent-if-forgotten cascades.
- **No production-code `TypeId::new(0)` sentinels.** Phase P purged
  them; the grep invariant is that the only matches in
  `crates/axle_sema/src/hir_builder/` are inside `#[cfg(test)]`.
