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

### Global variable proper codegen

`identifier::check` currently returns `HirExprKind::Local(u32::MAX)`
as a placeholder for globals. Real support: add
`HirExprKind::Global(GlobalId)` variant, track `globals: Vec<HirGlobal>`
on `SemaCtx`, codegen loads from `@<name>` LLVM globals, emit
initialisers in a module-level ctor.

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

### Match pattern lowering

`HirMatchArm` carries `axle_ast::Pattern` verbatim. No `HirPattern`
yet. For exhaustiveness checks, destructuring, or pattern-based
codegen this needs designing. Low priority until a concrete use
(exhaustiveness is the most likely first client).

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

- [ ] `cargo test --workspace` → 54 suites green.
- [ ] `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.
- [ ] Next in priority order:
      1. **Real TryCatch** with LLVM landing pads (Priority 1)
      2. **LSP L.0** scaffold (Priority 2)
      3. **stdlib `Range<T>`** (Priority 3)
      5. **Async refactor** (Priority 5, blocked on #1)
      6. **A.5 / R-09 / misc cleanups** (when bored)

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
