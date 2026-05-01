# Remaining Work

Open-work ledger. Everything listed here is either (a) actively
blocked on a product decision, (b) a multi-day feature, or (c) a
mechanical cleanup that hasn't been scheduled.

Closed history lives in the git log and in `.claude/audit/` —
consult those when you need the rationale for a past change.

---

## Decision log — `spawn` argument shapes

`spawn fn(args)` (free function) and `spawn obj.method(args)`
(method receiver captured in the thunk, audit W5.6) are the
supported call shapes. `spawn builtin(args)` against an Axle
builtin like `println` is **intentionally** unsupported and not
on the roadmap:

- Builtins lower as inlined LLVM IR or direct printf calls — they
  have no `HirCallTarget::Function` id to capture in the thunk
  struct that the worker thread invokes.
- Wrapping each builtin in a synthetic free function just to make
  it spawnable would multiply the runtime surface for zero
  ergonomic gain — every realistic concurrent use of `println`
  goes through a logger or is wrapped by user code anyway.
- Diagnostic: the codegen surfaces `spawn builtin(...)` as
  `Unsupported(...)` with a hint pointing at the free-function
  form.

Re-open only if an external crate-design pressure surfaces a
concrete sample that needs it.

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

Thread-based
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

Also **live**: `spawn new Class(args)` for user classes. The
thunk runs `@malloc + memset + ctor(self, args…)` on the worker,
then widens `self` to the i64 handle. `await f` narrows back to
the class pointer. Stdlib handle classes are still `Unsupported`
(different FFI shape). Verified via
`tests/samples/compile_pass/concurrency/spawn_constructor.axle`
(exit 42).

Still open (priority order):

1. **`spawn` on method / builtin / lambda / import targets** —
   currently `Unsupported`. Method case is the next natural step:
   same thunk shape as constructor, with `self` as arg 0 instead
   of a fresh `malloc`.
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

## Quick wins (sema correctness)

Items à risque faible, ~3h cumulés. Détails dans
`.claude/audit/failures/axle_sema_i64_audit.md`.

1. **Param dupliqué** — `function.rs:46-67` doit skipper
   `scope.declare` après `duplicate_parameter` ; sinon le second
   param écrase le premier dans le scope.
2. **Division par zéro littérale** — `expr/arith_binary.rs` doit
   matcher `IntLiteral(0)` / `FloatLiteral(0.0)` sur RHS de
   `Div`/`Mod` et émettre une diag.
3. **`bool_condition` ForOf + Switch** —
   `flow/bool_condition.rs:30-44` ne couvre que If/While/DoWhile/
   ForLoop. Ajouter `HirStmtKind::ForOf` (walker body) et
   `HirStmtKind::Switch` (walker chaque case body).
4. **Literal arithmetic overflow** — quand les deux opérandes
   sont `IntLiteral`, évaluer le résultat (checked_*) et le
   valider contre la `result_ty` cible.

---

## Bug-prevention & dette structurelle

Synthèse de `.claude/audit/failures/AUDIT_SEMA_CODEGEN.md`.

- **`panic!()` en chemin de prod sema** — 79 occurrences, 29
  fichiers. Auditer + remplacer par `internal_err` typé quand
  c'est un invariant HIR ; garder en `panic!()` documenté quand
  c'est un vrai bug structurel.
- **`LowerCtx` god-object** (578 L, `hir_builder/ctx.rs`) —
  finir les Waves W2.3-2.6 : sortir `naming` en `&'p` borrowed,
  pousser un `FnCtx` per-fonction comme `EmitFnCtx` côté codegen.
- **`SemaProgram` câblage** — `hir_builder/program.rs` (222 L)
  défini comme orchestrateur typé par phase mais jamais utilisé
  par `build_with_ctx`. Migrer le pipeline.
- **`NamingCache` helpers typés** — ~60 call-sites lisent
  `ctx.naming.ids.<map>.get(name).copied()`. Ajouter
  `IdTable::lookup_function/_type/_global/_import` et migrer.
- **Peelers consolidés** — `peel_indexable` (sema) ≈
  `peel_to_array` + `peel_pointer_element` (codegen). Un seul
  helper partagé via `axle_hir`.
- **`IdTable::freeze` always-on** — sortir le
  `cfg(debug_assertions)` ; le coût d'un check booléen est
  négligeable en release.
- **4 entrées publiques `analyze*`** → 1 + `AnalyzeOptions`.

---

## Features bloquantes courantes

Synthèse de `.claude/audit/failures/axle_unfinished_audit.md`.

| Feature | Effort | Note |
|---|---|---|
| Collections sans mutex (`List<T>` rapide) | 1j | Perf collections ×10-20 |
| Spawn avec return type composite | 2j | Box dans struct résultat |
| Thread pool pour spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | Débloque `List<T>`, `fn max<T>`, etc. |
| Lambdas + closure conversion | 2s | Débloque callbacks, async blocks, collections fn |
| Enums avec données + match exhaustif | 2s | Algebraic data types |
| Nullable codegen + `?.` / `??` | 1s | Null-safety |
| RTTI + downcast | 1s | `x is T`, `x as T` |
| Match étendu (range/struct/enum) | 1s | Pattern matching complet |
| ImplBlock lowering | 1s | Extension de types existants |

Séquence optimale : Collections → Generics → Lambdas → Enums →
Nullable.

---

## SIMD / perf

Spec : `.claude/audit/failures/axle_simd_spec.md`.

- Phase 0 (CPU native via `TargetMachine::get_host_cpu_*`) →
  **DONE** dans `compiler.rs::run_ir_passes`.
- Phase 1 — `@noalias` propagation côté codegen (attribut LLVM
  sur les params).
- Phase 2 — `@vectorize` metadata sur les boucles
  (`llvm.loop.vectorize.*`).
- Phase 3 — Types vectoriels `f32x8` / `i32x4` / etc. + builtins
  `splat`, `load`, `store`, `fma`, `sum`.
- Phase 4 — `SimdCapabilities::from_host()` pour rejeter
  `@vectorize(width: 16)` sur CPU sans AVX-512.

---

## Audit follow-ups explicitly deferred

Items left open because they require product decisions or
multi-day effort.

| # | Topic | Reason |
|---|---|---|
| BUG-CG-28 Option B | RTTI | RTTI tag + typeinfo globals — feature work |
| SafeField scalar | Nullable lowering | Requires boxed Nullable<scalar> design decision |

---

## Small cleanups (schedule when bored)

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
- **`use path::X;` is the only module-import shape.** Token, AST,
  parser, and sema support for the legacy
  `import { X } from "path";` syntax has been deleted. `import`,
  `export`, and `from` are no longer reserved keywords.
