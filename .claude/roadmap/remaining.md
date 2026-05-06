# Remaining Work

Open-work ledger. Closed items live in git history (`git log
--oneline`) and the per-audit `.claude/audit/failures/*.md`
snapshots. This file lists what's **still open** with the
rationale for whatever's blocked.

---

## Decision log — `spawn` argument shapes

`spawn fn(args)` (free function) and `spawn obj.method(args)`
(method receiver captured in the thunk) are the supported call
shapes. `spawn builtin(args)` against an Axle builtin like
`println` is **intentionally** unsupported and not on the roadmap:

- Builtins lower as inlined LLVM IR or direct printf calls — they
  have no `HirCallTarget::Function` id to capture in the thunk
  struct that the worker thread invokes.
- Wrapping each builtin in a synthetic free function just to make
  it spawnable would multiply the runtime surface for zero
  ergonomic gain.

Re-open only if an external crate-design pressure surfaces a
concrete sample that needs it.

---

## Priority 1 — LLVM-EH stricte (re-open when inkwell exposes funclets)

The polling MVP for `try { … } catch (…)` is **shipped** and
verified end-to-end on Windows MSVC. Mechanism details + LLVM-EH
re-open conditions live in git history (commits `ebe662e` +
`2305c8b`); the short version:

- `__axle_throw` stashes into thread-local slots and returns
  non-terminally.
- `lower_llvm_call` wraps every user-fn / method call with
  `emit_post_call_unwind_check`.
- LLVM-EH stricte (`invoke` / `landingpad` / `resume` + MSVC SEH
  funclets) is blocked on inkwell exposing `build_catch_pad` /
  `build_catch_switch` / `build_cleanup_pad`. Re-open when those
  ship or when the codegen is willing to call `LLVMBuildCatchPad`
  / `LLVMBuildCatchSwitch` directly via `llvm-sys`.

Polling follow-up still open:

- `readonly` / `memory(read)` attribute on `axle_has_exception`
  to let LLVM hoist the load out of loops (blocked on inkwell
  0.6 exposing the typed `memory(read)` builder, or via raw
  `LLVMAddAttributeAtIndex`).

---

## Priority 2 — LSP Phase 5 salsa incremental layer

`crates/axle_lsp` ships every handler through Phase 4. Phase 5 is
the salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC, plus
ancillary polish (VSCode extension, formatter, find-impl). See
[`lsp-roadmap.md`](lsp-roadmap.md).

Scope: 1-2 weeks. Not blocked on anything external.

---

## Priority 3 — stdlib `Range<T>` + real `range_binary` lowering

`range_binary` emits `CodegenError::Unsupported` for standalone
`a..b` / `a..=b` expressions (for-of / for-in iterables already
work via `loops::for_of_range`). A real implementation needs:

1. `Range<T>` struct in `crates/axle_stdlib/axle/range.axle`.
2. `HirExprKind::RangeBinary` lowering to a `StructInit` of the
   runtime `Range` type.
3. `for x of 0..n` lowering in the HIR builder accepts the new
   shape.

**Blocked on** stdlib Range design: inclusive/exclusive flag on
the struct? iteration via trait impl? integration with the
prelude?

---

## Priority 4 — Async refactor

Thread-based concurrency is **live with arguments**:

- `spawn fn(args...)` on any top-level function with primitive /
  pointer / composite (boxed) args compiles end-to-end.
- `await future` retrieves the i64 result and narrows.
- Stdlib handle classes (AtomicInteger, UnboundedChannel, …)
  work with their distinct i32-handle ABI.
- `spawn new Class(args)` for user classes works.

Still open (priority order):

1. **`spawn` on method / lambda / import targets** — currently
   `Unsupported`. Method case is the next natural step (same
   thunk shape as constructor).
2. **`Thread.start(runnable)` / `ThreadPoolExecutor.execute(task)`**
   — needs a Runnable callback ABI (Axle closure boxed + called
   from Rust). Recommendation: **use `spawn fn()` instead**.
3. **Panic propagation** — a panic in a spawned thread currently
   logs `eprintln!` and returns `0` to await. Propagating it as
   an Axle exception needs the real TryCatch landing-pad work
   (Priority 1).
4. **`async fn` / `async { block }` state-machine lowering** —
   still returns `Unsupported`. Needs coroutine transformation.
5. **Event-loop runtime** (`mio` / epoll) for non-blocking I/O —
   current `await` blocks the calling OS thread.
6. **Thread pool** so `for (i of 0..10000) spawn ...` doesn't
   `pthread_create` 10k times. Tentative shipped + reverted on
   Windows: workers in a `OnceLock<Arc<Pool>>` raced at teardown
   against `main` returning. Ship needs a `axle_runtime_shutdown()`
   codegen-injected before `main` return — not a simple swap.
7. **Data-race / escape detection** as `HirVisit` walkers inside
   `axle_sema`.

---

## Audit maintenance — open items (2026-05-04 audit)

Three audits landed in `.claude/audit/failures/`. Priority A1+A2
are fully shipped (see git log `61fbbb9..HEAD`). What remains:

### Multi-day sema features

- **B-SEMA-02** — `consume::check` branch-blind. Faux-positif E0280
  on `if/else` that consume separately. Fix : make `flow` the
  default check. Multi-day rewrite.
- **B-SEMA-06** — flow ownership loop tracker faux-positifs on
  loops with rebind. Fix : scope-local LocalId tracking in the
  `meet`. Multi-day.
- **T-01** — `spawn fn(&local, ...)` capture-borrow detection.
  Axle has no surface `&` operator today, but escape analysis
  may need extension when stack-allocated args reach a thread.
  Multi-day; deferred until a concrete sample surfaces.
- **T-04** — Double `await` on the same future. Needs sema linear
  analysis. Multi-day.

### Architectural rewrites (S-XX)

Each is a multi-day refactor. None block correctness; all reduce
coupling and improve test surface.

- **S-01** `LowerCtx` 14 pub fields. Split into
  `ProgramCtx` + `FunctionCtx<'p>` + `ExprCtx<'f>`.
- **S-02** `program_codegen.rs` 826 L. Split into
  `ctx/{program_codegen, llvm_caches, runtime_decls,
  llvm_helpers, cleanup_orchestrator}.rs`.
- **S-03** `EmitState` 280 L, 6 caches, no invariant tests
  beyond the cross-pass suite. Split into `EmitStateLong` +
  `EmitStateScoped` with snapshot/restore.
- **S-04** `exceptions.rs` 567 L → `exceptions/{try_catch, throw,
  unwind, dispatch, rethrow}.rs`.
- **S-05** `expr/` 24 flat files → 7 thematic sub-dirs.
- **S-06** `hir_codegen/mod.rs` re-exports `ctx::*` at super::
  Each sub-module should `use super::ctx::ProgramCodegen`
  explicitly.
- **S-07** Enrich `HirSuperCall` with `base_class` + `base_ctor`
  resolved by sema, so codegen reads instead of re-resolving.
- **S-08** `callee_keeps_arg` in escape/collector too
  conservative. Refine per-target-shape (Constructor / Method /
  Free / Builtin / Import).

### Cleanup orchestration

- **B-CG-02** — Three cleanup-chain orderings (`exit.rs` /
  `throw_stmt` / `rethrow`). Audit's R-01 corrected this to
  intentional asymmetry, but it's untested. Fix : centralise in
  `cleanup_orchestrator::emit_canonical_exit_chain` + add a
  `synchronized + defer + throw` invariants test.
- **B-CG-03** — `flush_pending_defers` doesn't snapshot/restore
  state on `Err`. Fix : transactional pattern.

### Deferred-with-rationale

- **B-CG-09** `is_same_buffer` only catches trivial textual case.
  Real alias analysis is multi-day; the trivial check is
  documented as a deferral.
- **B-CG-15** `malloc_array` runtime `count <= 0` check. Adds a
  panic-call to every dynamic malloc. Trade-off design decision.
- **B-CG-19** Linker subprocess timeout. No std built-in; needs
  `wait-timeout` dep or thread+pipe. lld hangs are vanishingly
  rare ; annotated at the spawn site.
- **B-SEMA-05** `IdTable::freeze` panics in release on post-freeze
  insert. Intentional defensive guard. Converting to `Result`
  would ripple through every insert call site.

### Visibility refactor (V-01..V-03)

- **V-01..03** : `EmitState` / `ProgramCodegen::state` /
  `IdTable::functions_by_name` exposed as `pub(crate)` direct.
  Refactor toward method-API is invasive and laid for a
  dedicated sprint.

### Perf

- **Perf-03** `string_concat` is O(N²). Add a runtime variadic
  `__axle_stdlib_io___string_concat_n(parts, count)`. Needs
  runtime-side work.
- **Perf-04** `EmitState::locals/params` `HashMap<u32, …>` →
  `Vec<Option<…>>`. LocalId is dense and monotone, so a vec
  would be cache-friendlier. Invasive (every call site).

### Portability

- **P-02** 32-bit hosts non supportés. `B-CG-22` mitigates the
  cache key issue ; full 32-bit support would need a target
  audit beyond cache keys.

### Infrastructure

- **I-02** `inkwell::types::BasicTypeEnum::ScalableVectorType`
  in match arms — silent dependency on ARM SVE LLVM types.
- **I-03** `Module::run_passes("default<O2>", …)` string-based
  pass spec. Switch to typed API when inkwell exposes one.
- **I-04** Pin inkwell exact (currently `^0.6`). 0.x crates
  follow 0.x.Y for breaking, so `^0.6` is reasonable today;
  re-evaluate if a 0.6.Y release introduces churn.
- **I-05** `thiserror` derive on `CodegenError` — standard, OK.

### Workflow

- **W-02** Cross-pass invariants suite — 7 tests shipped in
  `crates/axle_sema/tests/invariants.rs`. Adding more
  (ownership → flow, range_check edge cases) is incremental.

### Tests stress (audit §13)

Fixtures still missing for the rare-case scenarios:
- `binary_emit/` end-to-end (compile + run + exit code check)
- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on B-CG-19 timeout machinery)

---

## SIMD — phases restantes

Source : `axle_simd_spec.md`. Phase 0 (CPU native), Phase 1
(`@noalias`), Phase 2 (`@vectorize` MVP + width + unroll), and
Phase 4 (target detection) are DONE.

### Phase 3 — Types vectoriels (~1 semaine)

- [ ] `axle_hir/src/ty.rs` — `HirType::Vec { elem: Box<HirType>, lanes: u32 }`.
- [ ] `axle_sema/src/hir_builder/types.rs` — parser `f32x4`, `f32x8`, `i32x4`, `i32x8`, `i64x2`, `i64x4`, `f64x2`, `f64x4`, `i16x8`, `i16x16`, `i8x16`, `i8x32`, et variantes 512 bits.
- [ ] `axle_sema/src/hir_builder/expr/builtins.rs` — `splat`, `load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.
- [ ] `axle_sema/src/error.rs` — codes E0290 (Vec hors contexte numérique), E0293 (load/store sur tableau de taille insuffisante).
- [ ] `axle_codegen/src/hir_codegen/types.rs` — `HirType::Vec` → `BasicTypeEnum::FloatType(_).vec_type(lanes)` ou `IntType(_).vec_type(lanes)`.
- [ ] `axle_codegen/src/hir_codegen/builtins.rs` — chaque builtin → intrinsic LLVM (`llvm.fma.v8f32`, etc.).
- [ ] Test : dot product `f32x8` manuel → même résultat que scalaire, IR contient `fmuladd`/`llvm.fma.v8f32`.

### Phase 2 follow-up

- [ ] Self-référence dans `!llvm.loop` — inkwell 0.6 n'expose pas
      `LLVMMDNodeInContext2` + `replace_all_uses_with` directement.

---

## CLI / tooling

### Sanitizers (~½ j)

- [ ] `--sanitize=address` — passer `-fsanitize=address` à `clang` lors du linking final.
- [ ] `--sanitize=undefined` (UBSan).
- [ ] `--sanitize=thread` (TSan).

### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via `inkwell::debug_info::DebugInfoBuilder`).
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de `arena_reset` pour valgrind.

---

## Stdlib redesign (Java-style)

Source : `.claude/audit/refonte/stdlib_redesign.md`. Phases 1-2
landed. Open work:

### Phase 3 — Strings (1-2 j)

`std/text/String.axle` + `axle_stdlib/native/text.rs` (length /
trim / split / format / etc.), `class StringBuilder`, boxing
wrappers `Integer/Long/Float/Double/Boolean/Char`.

### Phase 4 — IO refait (2-3 j)

Hiérarchies `InputStream`/`OutputStream` (raw bytes) and
`Reader`/`Writer` (chars), `class File` enrichi, `class Scanner`,
`class Console` facade, `class Path` (optional).

### Phase 5 — Collections vraies impls (3-4 j)

Brancher `ArrayList` / `HashMap` / `HashSet` côté Axle aux impls
Rust de `axle_stdlib/native/collections.rs`. `Iterator` réel,
`LinkedList`, `ArrayDeque`, `TreeMap/Set`, `LinkedHashMap/Set`
(bloqué par Generics monomorphisation). `class Collections`
static utilities. Éliminer les factory functions globales.

### Phase 6 — Concurrent enrichi (2 j)

`AtomicLong/Boolean/Reference<T>`, `class ReadWriteLock`,
`Condition`, `CountDownLatch`, `Semaphore`, `class Executors`,
`Future<T>` bridge, `interface Callable<T>`.

### Phase 7 — Math / Random / Time (1-2 j)

`class Math` complet, `class Random`, `class Instant`, `class
Duration`, `class LocalDateTime`.

### Phase 8 — Optional / Result / Stream (gated on lambdas)

`class Optional<T>`, `class Result<T, E>`, `class Pair<A, B>`,
`class Stream<T>`.

### Phase 9 — Documentation & tests

Doc-comments Markdown, samples par classe, `prelude.toml` mise à
jour, `crates/axle_stdlib/README.md`.

### Modules différés

- `std/json` — `Json.parse` / `Json.stringify` + `JsonValue` ADT.
- `std/regex` — `Pattern.compile` / `Matcher`.
- `std/encoding` — Base64, hex.
- `std/crypto` — SHA-256, HMAC.
- `std/log` — Slf4j-style logger.
- `std/db` — JDBC-style PreparedStatement / ResultSet.

---

## Features manquantes (gated on bigger items)

### Generics monomorphisation (~2 semaines)

`MonoCache : HashMap<(FunctionId, Vec<HirType>), FunctionId>`
dans sema, lower `AxleType::Named.generic_args` (présents en
AST, ignorés aujourd'hui), re-lower bodies par instance.

### Lambdas + closure conversion (~2 semaines)

Closure conversion : générer fn anonyme + struct de capture pour
les variables libres. Add `captures: Vec<LocalId>` à
`HirLambda`. Walker `EscapeCollector::visit_expr` dédié pour
`Lambda`. Branche `hir_codegen/pending.rs::FEATURE_LAMBDA` →
vraie impl.

### Enums avec données + match exhaustif (~2 semaines)

Tagged-struct repr `{ i32 tag, ptr payload }`,
`HirExprKind::EnumVariantCtor`, pattern destructuring with
`HirPattern::EnumVariant`, sema exhaustiveness for closed
variant sets.

### Match étendu (~1 semaine)

Range pattern `0..10` → `icmp sge + slt`. Struct pattern → GEP +
field comparisons. Enum variant pattern (depends on Enums).

### ImplBlock lowering (~1 semaine)

Lower `axle_ast/src/declaration/impl_block.rs` (parsé, pas
lowered).

### Async Block

Branche `hir_codegen/pending.rs::FEATURE_ASYNC_BLOCK`. Coroutine
state-machine lowering pour `async fn`. Depends on closure
conversion.

### Optimisations HIR manquantes

- **Dead store elimination** au HIR — déjà détecté en warning
  `unused_variable`, passer à élagage effectif.
- **Loop strength reduction** — `for (i of 0..n) { idx = i*stride+base; ... }`
  → réécrire en induction variable directe.

### Réseau & I/O stdlib

Wrapper les primitives TCP / HTTP (handle `i32` opaque dans
`axle_stdlib/native/net.rs`) dans des classes Axle ergonomiques.
Couvert par stdlib redesign Phase 4.

### Effort × Impact récap

| Feature | Effort | Impact |
|---|---|---|
| Thread pool spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | `List<T>`, `fn max<T>` |
| Lambdas + closures | 2s | Callbacks, async, collections fn |
| Enums + match exhaustif | 2s | Algebraic data types |
| Match étendu | 1s | Pattern matching complet |
| ImplBlock | 1s | Extension de types |

**Séquence optimale** : Generics → Lambdas → Enums.

---

## Codegen perf — restantes

### Moyennes difficulté + gains réels

- **`!alias.scope` / `!noalias` metadata sur les distinct calloc
  results** — étend Opt A en attachant des scopes d'aliasing
  distincts à chaque local heap-typé. Gain attendu : matmul
  vectorisable même quand LLVM-O2 hésite.
- **Loop strength reduction au sema** — détecte
  `(loop_var * const) + invariant` dans le corps de boucle et
  émet une induction variable. Gain : **20-40%** sur matmul /
  Pascal / GoL à -O0. ~1 jour côté sema.
- **Stack-promote fixed-size arrays** (`Opt G`) — étendre
  `escape::promote_stack_allocations` aux `HirArrayRepeat`
  petits (≤ 4 KB) qui ne s'échappent pas. Demande une nouvelle
  variante HIR + un walker escape dédié. Gain : **20-30%** sur
  les samples qui font beaucoup d'array temporaires.

### Multi-jours

- **Vrai mem2reg sema-side** — phi node SSA construction au
  header de chaque loop pour les locals mutés. **Le** gros
  bottleneck à -O0. Gain attendu **2-3×** sur le ratio O0/O2.
  Multi-jours.
- **Const propagation HIR-side** — propager littéraux à travers
  les locals.
- **Inline expansion non-trivial** — étendre `inline_trivial`
  aux fns de 2-3 statements simples.

---

## Resumption checklist

- [ ] `cargo test --workspace` green. Baseline ≈ 64 test suites,
      including 7 cross-pass invariants in
      `crates/axle_sema/tests/invariants.rs`.
- [ ] `cargo build --workspace` zero warnings.
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Smoke test: `cargo run -p axle_cli -- build
      tests/samples/compile_pass/control_flow/try_catch_basic.axle`
      + run → prints `in try` then `after`, exit 0.
- [ ] Next in priority order: pick from the open lists above.

---

## Invariants to preserve

- **HIR is the only codegen path.** `axle_sema::analyze*` returns
  `HirProgram` directly. Do not re-add a `TypedProgram` wrapper.
- **`try_catch_basic.axle` + `try_catch_caught.axle` +
  `try_catch_function_throw.axle` compile + run end-to-end.**
- **Stdlib metadata is load-bearing.** `stdlib_metadata()` panics
  on bad deserialisation. The `prelude.toml` → `stdlib_meta.bin`
  path is authoritative.
- **Builtin registry is centralised.** `axle_hir::builtins`
  `BUILTIN_NAMES` is the single source of truth.
- **All HIR walkers ride `HirVisit`.** Adding a new variant must
  fail to compile in every consumer until they update.
- **No production-code `TypeId::new(0)` sentinels.** The grep
  invariant: matches in `crates/axle_sema/src/hir_builder/` are
  inside `#[cfg(test)]` only.
- **`use path::X;` is the only module-import shape.** `import` /
  `export` / `from` are no longer reserved keywords.
- **Errors sorted deterministically.** `analyze_with_opts`
  returns errors sorted by `(span.start, code)`. Don't shuffle.
- **7 cross-pass invariants pass** —
  `crates/axle_sema/tests/invariants.rs`.
