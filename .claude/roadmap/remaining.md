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

## Priority 1 — TryCatch polling MVP **landed** ; LLVM-EH stricte = follow-up

### Polling MVP — landed (commits `ebe662e` + `2305c8b`)

User-visible status: `throw` inside a function called from a
`try { … }` body is now caught by the enclosing `catch`. Verified
end-to-end on Windows MSVC via
`tests/samples/compile_pass/control_flow/try_catch_function_throw.axle`
(EXPECTED_EXIT: 7). Direct in-scope throws (`try_catch_caught.axle`)
keep their compile-time dispatch fast-path.

Mechanism:

- `__axle_throw(ptr, class_id)` is non-terminal — stashes both
  into thread-local slots and returns. Polling primitives
  (`axle_has_exception`, `axle_take_exception`,
  `axle_current_exception_class_id`, `axle_unhandled_exception`)
  live in `axle_runtime::exception`.
- `lower_llvm_call` wraps every user-function / method call with
  `emit_post_call_unwind_check`: on `axle_has_exception() == true`,
  routes into the current try-scope's dispatch BB or runs the
  propagation chain (cleanups + return undef ; for `main`,
  `axle_unhandled_exception()` + `unreachable`).
- Direct `throw` outside a try-scope stashes via `__axle_throw`
  then emits `emit_unwind_terminator` so the caller's polling
  picks the exception up frame by frame.

Trade-off: one `axle_has_exception` load + zero-branch after every
user-fn call. LLVM-O2 should fold across consecutive sites; the
upcoming `readonly` attribute on `axle_has_exception` will let the
mid-end hoist out of loops.

### LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC SEH funclets) — future

Why not setjmp/longjmp: commits `eb2416d / ca2fa71 / 4deeeeb`.
Two walls:
1. Wrapping `setjmp` in a Rust/C function is UB — longjmp restores
   SP to a frame that has already returned.
2. Emitting `_setjmp` directly on Windows MSVC needs SEH unwind
   metadata (`.xdata` / `.pdata`) that inkwell doesn't synthesise.

Why not real LLVM-EH today: inkwell 0.5 / 0.6 / 0.7 / 0.8 / 0.9 do
**not** expose the MSVC SEH funclet primitives
(`build_catch_pad` / `build_catch_switch` / `build_cleanup_pad`).
Itanium-style `landingpad` works on Linux but a Windows MSVC
linker has no personality-function support without funclets, so a
naive `set_personality_function` + `build_invoke` produces a
binary that traps at runtime.

Re-open this priority when:
- inkwell exposes the funclet primitives, **or**
- the codegen is willing to call `LLVMBuildCatchPad` /
  `LLVMBuildCatchSwitch` directly via `llvm-sys` (bypassing inkwell
  for the EH instructions only).

Then the migration is the original plan: `__axle_personality`,
side-table mapping try-scope → landing-pad BB, convert
`build_call` inside try-scope → `build_invoke`, lower
`HirTryCatchStmt` to landing-pad + typeinfo chain, and minimal
RTTI (`<ClassName>_typeinfo` globals + runtime `strcmp` dispatch).
Net win over polling: zero per-call overhead in the no-throw path.

### Polling follow-ups (small)

- `readonly` attribute on `axle_has_exception` so LLVM hoists the
  load out of loops.
- Per-function "may_throw" analysis in sema so call sites against
  proven non-throwing callees skip the post-call check.
- Method calls + `Constructor` calls currently route through
  `lower_llvm_call` (covered) but `spawn`-thunk targets and
  builtins with side-effecting arity (e.g. async `await`) need
  individual review before claiming full coverage.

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

## Codegen perf — remaining

Suivi des sweeps perf sur l'IR -O0. Snapshot de référence : audit
sample `tests/complexe_axle.axle`.

### ✅ Landed (v0.1.34 + v0.1.35)

- **Opt 1** — sizeof const-fold dans `array_repeat` (literal
  byte count au lieu du `mul (ptrtoint gep)`).
- **Opt 2** — `calloc` au lieu de `malloc + memset(0)` pour les
  array repeats zero-init.
- **Opt 3** — Skip de la BB `if.else` vide quand le source n'a
  pas d'`else` (47 → 6 BBs `if.else` sur l'audit sample).
- **Opt 4** — Élision du roundtrip `zext(trunc i8 → i1) → i8`
  sur les copy d'arrays boolean.
- **Opt 5** — `local_load_cache` survit aux appels
  alias-free (`call_is_pure` : non-throwing + args scalaires).
- **Opt 6** — `heap_ptr_cache_fn` function-scoped pour les
  pointeurs heap loadés depuis l'alloca d'un `let` decl
  (dominator-stable). 80 → 0 `heap.ptr.load` sur l'audit sample.
- **Opt 7** — GEP CSE per-BB sur `compute_index_gep` (les 3 GEPs
  identiques `pascal[col]` collapse en 1).
- **Opt 8** — SSA-promote des locals scalaires/pointeur jamais
  mutés ni `addr_of`'d (sema `slot_class::run` étendu aux
  `HirLocal`).
- **Opt A** — `noalias` + `nounwind` sur les retours libc
  (`malloc` / `calloc` / `free`). Débloque la vectorisation
  `arr_a[i] = arr_b[i] * arr_c[i]` à -O2 (la AA peut prouver la
  disjointness des calloc results).
- **Opt B** — Trailing `\n` de `println` folded dans le fmt du
  dernier arg : `println(int)` = 1 printf au lieu de 2.
- **Opt D** — Dédup module-scope des cstring globals (8
  `"%d\n"` identiques → 1 partagé).
- **Opt H** — `nounwind` sur les user fns prouvées non-throwing
  via `may_throw` analysis.

### 🟢 Restantes — simples + faibles gains (1h chacune)

- **Opt E** — GEP CSE étendu aux `struct field` GEPs et aux
  `tuple element` GEPs. La cache existe (`gep_cache` dans
  `EmitState`) mais n'est consultée que par `compute_index_gep`.
  Gain modeste : quelques GEPs dédupliqués par site.
- **Opt F** — Barrett reduction pour `% const_int`. **Skip** —
  LLVM le fait déjà à -O2 et ajouter un sema pass dupliquerait
  le travail. Garder en mémoire pour le cas où on voudrait
  améliorer -O0.
- **`readonly` / `memory(read)` sur `axle_has_exception`** —
  bloqué par inkwell 0.6 qui n'expose pas le typed builder pour
  l'attribut `memory(read)` (LLVM 18 a déprécié `readonly` comme
  function-attr). À reprendre quand inkwell expose le bon API ou
  via `LLVMAddAttributeAtIndex` direct.

### 🟠 Restantes — moyenne difficulté + gains réels

- **`!alias.scope` / `!noalias` metadata sur les distinct
  calloc results** — étend Opt A en attachant des scopes
  d'aliasing distincts à chaque local heap-typed pour que les
  `arr_a[i] / arr_b[i] / arr_c[i]` accesses dans la même
  fonction soient prouvés disjoints, pas juste les retours
  bruts de calloc. Gain attendu : matmul vectorisable même
  quand LLVM-O2 hésite.
- **Loop strength reduction au sema** — détecte
  `(loop_var * const) + invariant` dans le corps de boucle et
  émet une induction variable + `add` per iteration au lieu d'un
  `mul`. Gain attendu **20-40%** sur matmul / Pascal / GoL à
  -O0. ~1 jour côté sema.
- **Stack-promote fixed-size arrays** (`Opt G`) — étendre
  `escape::promote_stack_allocations` aux `HirArrayRepeat`
  petits (≤ 4 KB) qui ne s'échappent pas. Le sema décide, le
  codegen émet `alloca [N x T]` au lieu de `calloc`. Demande
  une nouvelle variante HIR (`StackArrayRepeat` ou flag) +
  un walker escape dédié. Gain : **20-30%** sur les samples
  qui font beaucoup d'array temporaires.
- **String literal dedup** — `intern_cstring` est cached pour
  les print-paths mais les autres call-sites
  (`axle_codegen::hir_codegen::expr.rs` et autres) émettent
  toujours un global frais. Étendre la cache à tous les sites.

### 🔴 Restantes — gros gain, multi-jours

- **Vrai mem2reg sema-side** — phi node SSA construction au
  header de chaque loop, pour les locals mutés (counters, sums,
  accumulators). C'est **le** gros bottleneck à -O0 : on pré-
  alloca + reload chaque iteration alors que LLVM-O1 mem2reg
  collapse en SSA pure. Gain attendu **2-3×** sur le ratio
  O0/O2 (qui est aujourd'hui 1.5-1.7×). Multi-jours
  (analyse de dominance + dominance frontiers + insertion
  de phi nodes).
- **Const propagation HIR-side** — quand sema voit
  `let N : i32 = 32; for kk of 0..N { … N … }`, propager `N`
  en littéral plutôt qu'en local. LLVM le fait déjà à -O2 mais
  côté HIR ça réduit l'IR émise et déclenche de meilleures
  décisions downstream.
- **Inline expansion non-trivial** — `inline_trivial::run` ne
  inline aujourd'hui que les fns à 1 statement. Étendre aux fns
  de 2-3 statements simples. Plus complexe : preserve-les-IDs,
  ré-écrire les ParamId locaux du callee.

### Comparaison vs C++/Rust (synthèse de l'audit IR)

Diagnostiqué dans la session après v0.1.34. Détails dans le git
log de la PR Opt 1-8 + les commits perf round 2.

À -O0, Axle compile une IR proche de Rust/C++ -O0 sauf :
- ❌ Pas de mem2reg sema-side → store/load par mutation locale.
- ❌ Pas de loop strength reduction → `row*N+col` recalculé
  chaque iter.
- ❌ Heap-allocated fixed arrays vs stack-allocated en C++.
- ✅ Inlining (alwaysinline pass LLVM toujours actif).
- ✅ Heap-pointer hoisting (Opt 6).
- ✅ GEP CSE per-BB (Opt 7).

À -O2 le ratio Axle/Rust se resserre fortement : Axle 24 ms vs
Rust release ~20 ms attendus sur le sample audit.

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
      1. **LSP Phase 5 salsa** (Priority 2) — unblocked.
      2. **stdlib `Range<T>`** (Priority 3).
      3. **Async refactor** (Priority 4) — TryCatch polling
         unblocks panic propagation; the spawn item set is
         otherwise independent.
      4. **Polling follow-ups** (`readonly` attr, may_throw
         analysis, spawn-thunk coverage) — small wins to land
         before LLVM-EH stricte.
      5. **Real LLVM-EH** (former Priority 1 strict path) —
         re-open when inkwell exposes MSVC SEH funclets.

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
