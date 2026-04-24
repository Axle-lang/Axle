# Remaining Work

Open-work ledger. Everything listed here is either (a) actively
blocked on a product decision, (b) a multi-day feature, or (c) a
mechanical cleanup that hasn't been scheduled.

Closed history lives in the git log and in `.claude/audit/` —
consult those when you need the rationale for a past change.

---

## Priority 1 — Real TryCatch with LLVM landing pads (H.6 full)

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

---

## Priority 2 — LSP Phase 5 salsa incremental layer

`crates/axle_lsp` ships every handler through Phase 4 of the spec
(`.claude/docs/specs/12-TOOLING-LSP.md` §1-5). Phase 5 is the
salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl).

See [`lsp-roadmap.md`](lsp-roadmap.md) for the L.0-L.4 history and
the remaining scope.

---

## Priority 3 — stdlib `Range<T>` + real `range_binary` lowering

`range_binary` emits `CodegenError::Unsupported` for standalone
`a..b` / `a..=b` expressions (for-of / for-in iterables already
work via `loops::for_of_range`). A real implementation needs:

1. `Range<T>` struct in a new `crates/axle_stdlib/axle/range.axle`.
2. `HirExprKind::RangeBinary` lowering to a `StructInit` of the
   runtime `Range` type.
3. `for x of 0..n` lowering in HIR builder accepts the new shape.

**Blocked on** stdlib Range design: inclusive/exclusive flag on the
struct? iteration via trait impl? integration with the prelude?

---

## Priority 4 — Async refactor

Audit: `.claude/audit/AXLE_ASYNC_AUDIT.md`. Thread-based
concurrency is **live with arguments**:

- `spawn fn(args...)` on any top-level function with primitive /
  pointer args compiles end-to-end. Args are evaluated eagerly,
  packed into a heap struct via `axle_raw_alloc`, the thunk
  unpacks via `struct_gep` + `load`, calls the target, frees the
  struct, and widens the return to i64.
- `await future` retrieves the i64 result and narrows to the
  HIR target type (trunc / bitcast / inttoptr).
- Five samples exercise the pipeline end-to-end under
  `tests/samples/compile_pass/concurrency/`:
  `spawn_await_basic`, `spawn_void`, `parallel_spawn`,
  `spawn_with_args`, `spawn_mixed_args`.
- See `axle_codegen::hir_codegen::concurrency` +
  `axle_runtime::thread`.

Also **live**: stdlib classes with handle-backed ABI.
`use std::concurrent::AtomicInteger;` synthesises a
`HirTypeDef::Class` (added to `program.stdlib_handle_classes`)
that codegen lowers to LLVM `i32`. `new Foo(args)` routes directly
to `__axle_stdlib_<module>_<Class>_new(args)` (a `#[axle_native]`
symbol the Rust FFI side provides). Method calls pass the handle
as first arg. Verified end-to-end:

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

## Audit follow-ups explicitly deferred

Items from `.claude/audit/AXLE_AUDIT.md` left open because they
require product decisions or multi-day effort. See the audit for
the full rationale.

| # | Audit section | Reason |
|---|---|---|
| BUG-CG-28 Option B | §2.6 | RTTI tag + typeinfo globals — feature work |
| SafeField scalar | §3.3 | Requires boxed Nullable<scalar> design decision |
| NodeId vs HirIds | §3.15 | ~200 mechanical site changes, churn |

---

## Small cleanups (schedule when bored)

### A.5 — `wildcard_enum_match_arm = deny`

Add `#![deny(clippy::wildcard_enum_match_arm)]` to each crate root.
Measured at **92 sites** as of 2026-04-24 via
`cargo clippy --workspace -- -W clippy::wildcard_enum_match_arm`.
Each arm needs a decision: intentional wildcard (keep with a
`// SAFETY:` comment explaining why future variants are out of
scope for this dispatch) vs genuine dispatch (enumerate).
Half-day of work.

### R-09 — TODO/FIXME/MVP inventory

Count dropped from 72 → ~21 after the v5 refonte + memory crate
purge + the post-v5 sweeps. Remaining comments are mostly **MVP**
markers documenting intentionally-scoped behaviour (e.g. "MVP:
every AST pointer becomes HeapOwned") — they read as roadmap
pointers, not bugs. No actionable item left; keep the grep
invariant green as new code lands.

### Reviewer-sweep items deliberately skipped

1. **S3-005 — `hir_builder/expr/mod.rs` dispatcher (508 L)**
   (do not revisit without fresh evidence). The 350-line
   `convert_expression` match is already thematically grouped
   with blank-line blocks (literals → identifier/this/scoped →
   unary → binary → string → …) and each arm is 1-3 lines.
   Splitting into sub-dispatchers adds indirection without
   reducing navigation cost. Re-open only if a **new** code
   smell emerges (e.g. two variants start sharing non-trivial
   pre/post logic).

2. **Coherence F-03 / P-04 Option B — split `SemaCtx` or
   `NamingCache`** (documented non-goal). `SemaCtx` mixes
   per-function transient state with program-wide persistent
   state; `NamingCache` mixes name-resolution maps with semantic
   shape tables. `save_function_state` /
   `restore_function_state` need both clusters mutated
   atomically, and splitting `NamingCache` would churn ~30 call
   sites for marginal gain. Re-open only if a new pass needs to
   consume exactly one half.

---

## Resumption checklist

- [ ] `cargo test --workspace` green. Current baseline: sema 388,
      codegen 66, hir 45, common 27, parser 73+, lexer 14, LSP 7+,
      CLI integration 6/6. Zero warnings on
      `cargo build --workspace`.
- [ ] `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.
- [ ] Next in priority order:
      1. **Real TryCatch** with LLVM landing pads (Priority 1).
      2. **LSP Phase 5 salsa** (Priority 2).
      3. **stdlib `Range<T>`** (Priority 3).
      4. **Async refactor** (Priority 4, blocked on TryCatch).
      5. **A.5 wildcard_enum_match_arm = deny** (92 sites).

---

## Invariants to preserve

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly (v5 Phase M). Do not re-introduce a
  `TypedProgram`-style wrapper.
- **`try_catch_basic.axle` compiles + runs end-to-end.** Any rewrite
  of Priority 1 must preserve at least the happy-path sample.
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics on
  bad deserialisation. The `prelude.toml` → `stdlib_meta.bin` path
  is authoritative.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new `HirExprKind` /
  `HirStmtKind` / `DeclarationKind` must fail to compile in every
  pass that cares (sema walkers + codegen dispatchers +
  `walk_hir_*`). No silent-if-forgotten cascades.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant is that the only matches in
  `crates/axle_sema/src/hir_builder/` are inside `#[cfg(test)]`
  blocks.
- **`import { X } from "path";` is retired.** `Token::Import`
  routes to `parse_import_retired` which emits
  `ERR_IMPORT_RETIRED` with a rewrite hint to `use path::X;`.
  Samples, inline tests, and sema tests all use the `use` form.
