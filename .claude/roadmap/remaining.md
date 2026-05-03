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

## AUDIT_AXLE cleanup sweep

Source : `.claude/audit/failures/AUDIT_AXLE.md`. Estimation totale 8-10 j-dev, splittable en sprints indépendants.

### Sprint 1 — Bugs sévérité haute (1-2 j)

- [ ] **BUG-1** `flow/reachable_return.rs:67` — retourner `false` sur `HirStmtKind::Expression(_)` (au lieu de `true`). Sample test : `flow_expr_stmt_doesnt_terminate.axle`.
- [ ] **BUG-2** `flow/reachable_return.rs:35-40` — retirer le scan global `stmts.iter().any(...)` ; ne garder que `stmts.last() ⇒ stmt_terminates`. Sample test : `flow_return_in_if_only_doesnt_satisfy.axle`.
- [ ] **BUG-3** `escape/collector.rs:197-202` — étendre `Assign`/`Compound` à `HirLValue::Field | Index | Deref` via helper `writes_through_storage`. Samples : `escape_via_arr_index.axle`, `escape_via_deref.axle`.
- [ ] **BUG-4** `hir_codegen/stmt.rs::lower_break/lower_continue` — ajouter `cleanup_depth: usize` à `LoopContext`, snapshot au push, appel `emit_cleanups_above_depth(depth)` avant chaque `br`. Sample : `break_in_synchronized.axle` (vérifier mutex unlock).
- [ ] **BUG-5** `hir_codegen/loops/idiom.rs::byte_replicable_value` — factoriser `try_extract_byte(expr) -> Option<u8>` qui inspecte le HIR, ne plus émettre `lower_expr` avant la décision.
- [ ] **BUG-7** `hir_builder/stmt/exceptions.rs::try_resources` — push/pop `bounds_scope` aussi (asymétrie avec block/if/while/etc.).

### Sprint 2 — Code mort (½ j)

- [ ] **DEAD-1** `hir_builder/program.rs` (`SemaProgram` 222L, jamais consommé hors-fichier) — supprimer `pub mod program;` et le fichier. Option B (finaliser la migration) abandonnée.
- [ ] **DEAD-2** `hir_builder/builtins.rs` (35L re-export trivial) — inliner `use axle_hir::builtins::id_for as lookup;` chez les ~3 callers, supprimer le fichier.
- [ ] **DEAD-3** `LowerCtx::make_stmt` — supprimer (1 caller dans tests, remplaçable par `HirStmt::new(kind, span)`).

### Sprint 3 — Freeze-first (1 j)

Bypass de `IdTable::insert_*` à corriger (6 sites) :

- [ ] `passes/preregister_ids.rs:256-259` → `insert_global`.
- [ ] `passes/mod.rs:141` → `lookup_import`.
- [ ] `passes/mod.rs:155-156` → `insert_import`.
- [ ] `passes/lower_decls.rs:156` → `lookup_function`.
- [ ] `types/mod.rs:210` → `lookup_type`.
- [ ] `stdlib_class/mod.rs:86-89` → `insert_type`.
- [ ] Restreindre la visibilité des champs HashMap d'`IdTable` de `pub(super)` à `pub(self)` (après que les bypass soient migrés).
- [ ] Tests post-freeze panique : étendre à `function`, `type`, `import`, `global` (actuellement seul `function` est couvert).

### Sprint 4 — Duplications (1-2 j)

- [ ] **DUP-1** Créer `hir_builder/util/root_binding.rs` (`RootBinding::Local|Param` + `root_binding(&HirExpr) -> Option<RootBinding>` + `root_binding_of_lvalue`). Migrer `slot_class`, `ownership/mutate`, `ownership/flow/diagnostics`.
- [ ] **DUP-2** Supprimer `walk_use_tree` (closure, `hir_builder/mod.rs:341`) au profit de `collect_use_bindings` (`hir_builder/passes/mod.rs:162`).
- [ ] **DUP-3** Réduire `LowerCtx::pretty_type_id` / `type_name` à des one-liners délégant à `crate::pretty::*`.
- [ ] **DUP-4** Factoriser `function_return_type_or_unit(ctx, fid) -> HirType` ; consommer depuis `expr/calls.rs::resolve_return_type::Method` ET `method_call`.
- [ ] **DUP-5** Ajouter `IdTable::resolve_user_type(name, sigs) -> Option<HirType>` ; consommer depuis `types/mod.rs::resolve_named` ET `stdlib_class/type_ref.rs::lower_type_ref`.
- [ ] **DUP-6** Factoriser `for_iterator(ctx, pattern, iterable, body, span, extra_bind, mk_kind)` partagé entre `for_of` et `for_in` dans `stmt/loops.rs`.
- [ ] **DUP-7** Méthode `TryScope::store_and_branch(cg, ptr, class)` consommée depuis `route_throw_to_try_scope`, `emit_post_call_unwind_check`, `rethrow_exception` dans `hir_codegen/exceptions.rs`.
- [ ] **DUP-8** RAII guard `LowerCtx::with_scope(f)` ou `ScopeGuard<'a>` ; migrer les 8 sites (block, if_stmt, while_stmt, do_while, for_loop, for_of, for_in, try_resources, switch, lower_catch).
- [ ] **BUG-6** Centraliser le whitelist trivial-leaf dans `axle_hir::HirExpr::trivial_leaf_children_mut() -> impl Iterator<Item = &mut HirExpr>` ; les 3 visiteurs (`is_pure_arith_leaf`, `rewrite_params_in_place`, `renumber_in_place`) consomment le même iterator.

### Sprint 5 — Renommages (½ j, à grouper en une PR par renommage)

- [ ] **RENAME-2** `LowerVisitor` → `LowerDeclarationsVisitor` (cohérence avec `RegisterVisitor`/`SignatureVisitor`).
- [ ] **RENAME-5** Éclater `hir_codegen/misc.rs` en `refcount.rs` + `super_call.rs` + `free_stmt.rs`.
- [ ] **RENAME-7** `hir_codegen/pending.rs` → `stubs.rs`.
- [ ] **RENAME-1** Fusionner `function.rs` (316L) + `function_builder.rs` (250L) sous `function/{mod, builder, lower_param, method_ctx}/`.
- [ ] **RENAME-6** `hir_codegen/lowering.rs` → `visit.rs` ou `traits.rs` selon contenu (ou inliner si redondant).
- [ ] **RENAME-8** `hir_codegen/expr.rs` & `stmt.rs` → `dispatch_expr.rs` & `dispatch_stmt.rs` (optionnel).

### Sprint 6 — Découpe god-files (2-3 j) — après Sprints 4+5

- [ ] **SPLIT-3** `hir_builder/ctx.rs` (567L) → `ctx/{lower_ctx, snapshot, callable}.rs`.
- [ ] **SPLIT-1 + MISP-7** `hir_codegen/ctx/program_codegen.rs` (826L) → `program_codegen.rs` + `cache_api.rs` + `cleanup_chain.rs` + `runtime_attrs.rs`. Inclut le déplacement de `apply_runtime_purity_attrs`.
- [ ] **SPLIT-2** `hir_codegen/exceptions.rs` (567L) → `exceptions/{throw, try_catch, try_layout, dispatch, unwind, post_call_check}.rs`.
- [ ] **SPLIT-4 + MISP-2** `hir_builder/inline_trivial.rs` (438L) → `transforms/inline_trivial/{mod, substitute, tests}.rs`.
- [ ] **MISP-1** Déplacer `hir_builder/slot_class.rs` → `hir_builder/transforms/slot_class.rs`.
- [ ] **MISP-3** Déplacer `hir_builder/const_fold.rs` → `hir_builder/transforms/const_fold.rs`.
- [ ] **MISP-4** Déplacer `hir_builder/escape/` → `hir_builder/transforms/escape/`.
- [ ] **MISP-5** Déplacer `hir_builder/may_throw.rs` → `hir_builder/analysis/may_throw.rs`.
- [ ] **MISP-6** Déplacer `hir_codegen/srem_abs_peephole.rs` → `hir_codegen/ops/srem_abs_peephole.rs`.
- [ ] Créer `hir_builder/checks/` regroupant `exception_check.rs`, `return_type.rs`, `range_check.rs`, `flow/`, `ownership/`.

### Sprint 7 — Vérifications finales (½ j)

- [ ] `cargo test --workspace` green (baseline : sema 388, codegen 66, hir 45, common 27, parser 73+, lexer 14, LSP 7+, CLI 6/6).
- [ ] `cargo clippy --workspace -- -D warnings` clean.
- [ ] Samples Axle dans `samples/` produisent le même IR à l'octet près qu'avant le sprint, sauf ceux ciblés par BUG-3 et BUG-4 (l'IR change par construction).
- [ ] LSP queries (hover, go-to-def) toujours fonctionnelles.

### Bugs informationnels (à documenter, pas à corriger)

- **BUG-8** propagation absente sur `else_if` de `if_stmt` — feature absente, pas un bug. À documenter dans `docs/limitations.md`.
- **BUG-9** `exception_check.rs::is_covered` pas de polymorphisme — décision architecturale (no RTTI). À documenter dans `docs/04-SEMA.md` et `docs/05-EXCEPTIONS.md`.
- **BUG-10** `function_builder::build` `OwnershipKind::Borrowed` hardcodé pour `self` — pas de bug pratique (`convert_destructor` n'utilise pas `with_self`). À compléter quand `Destructor` est ajouté à `KindTemplate`.

---

## Concerns techniques résiduels

Source : `axle_unfinished_audit.md` §3.

- [ ] **`panic!()` en chemin de prod sema** — 79 occurrences / 29 fichiers. Auditer ligne-à-ligne, remplacer par `internal_err` typé quand c'est un invariant HIR. Split en ≥ 2 batches : (a) `escape.rs` + `expr/access.rs` + `expr/calls.rs` ; (b) le reste. ~2 j.
- [ ] **`bounds::check_index_access` ignore les receveurs `Dynamic`** — étendre pour produire un warning ou un check runtime quand le receveur est `Dynamic`.
- [ ] **`MAX_LOOP_ITERS = 8` widen silencieux** — émettre un warning user-facing ou log debug quand le widen kick in dans le fixpoint loop-body.
- [ ] **`flow::check_function` gated par `--check-flow-ownership`** — décider : activer par défaut, intégrer dans `-O*`, ou retirer le flag. La logique flow-sensitive E05xx ne tourne pas en CI utilisateur.
- [ ] **`TypeIndices::compute` non mis en cache** — `OnceCell<TypeIndices<'static>>` créerait un cycle d'auto-référence. Bénéfice marginal (2 calls/compile). À reconsidérer si une 3e site apparaît ou si le profil pointe ce hot-spot.
- [ ] **macOS triples potentiellement obsolètes** (`x86_64-apple-macosx10.7.0` / `aarch64-apple-macosx11.0.0` dans `target.rs:28-29`) — vérifier sur LLVM 18+. Cosmétique.

---

## Limitations silencieuses (zones grises)

15 comportements documentés "TODO / MVP / limitation" sans diagnostic utilisateur. Source : `axle_unfinished_audit.md` §2. À soit documenter dans `docs/limitations.md`, soit transformer en diagnostics.

- [ ] **L01** `is_covered` (E0005) basé sur le nom seul, pas l'inheritance — `exception_check.rs`.
- [ ] **L02** `type_name` ne peel pas `Nullable` pour exception types — `exception_check.rs`.
- [ ] **L03** `lambda::check` ignore les hits sur generic params — `expr/lambda.rs`.
- [ ] **L04** `async_block` toujours typé `AsyncFuture<Unit>` — `expr/async_block.rs`.
- [ ] **L05** `Pointer(T)` AST → toujours `HeapOwned<T>` HIR — `types/mod.rs`.
- [ ] **L06** `try_resources` ne push pas `current_locals` — `stmt/exceptions.rs`.
- [ ] **L07** `super_call` aucune vérif d'être dans méthode/ctor classe enfant — `stmt/misc.rs`.
- [ ] **L08** `Downcast` rejeté codegen, mais sema émet `Reinterpret` — `casts.rs`.
- [ ] **L09** `pending::range_binary` pas optimisé pour const — `pending.rs`.
- [ ] **L10** `stdlib_handle_classes` méthodes spawn rejetées — `concurrency/spawn.rs`.
- [ ] **L11** `Lambda` / `Import` HirCallTarget → Unsupported — `calls.rs`.
- [ ] **L13** `match_expr::Binding` alloca pas cleanup post-arm — `match_expr.rs`.
- [ ] **L15** `assignability::pointer_wrapper_compatible` accepte `T ↔ HeapOwned<T>` — `assignability.rs`.
- [ ] **L16** `free` (stmt/misc) — aucune vérif type pointer-like — `stmt/misc.rs`.
- [ ] **L17** `inc_dec` accepte n'importe quel type (pas de check numérique) — `expr/assignment.rs`.

---

## Features manquantes

Source : `axle_unfinished_audit.md` §1. Effort × impact dans le tableau récap au bas.

### Concurrence (fragments restants)

- [ ] **Thread pool + task queue** dans `axle_runtime` ; `axle_spawn_i64` soumet au pool au lieu de `pthread_create`. Bloque la concurrence fine-grained (`for (i of 0..10000) spawn ...`).
- [ ] **Spawn avec return type composite** — boxer structs/tuples dans un struct résultat alloué. Aujourd'hui : `Unsupported` (i64 only).
- [ ] **Spawn sur stdlib handle classes** — `ArrayList`, `UnboundedChannel`, `AtomicInteger` méthodes : `concurrency.rs` retourne `unsupported(...)`.

### Enums avec données

- [ ] Ajouter `HirTypeDef::Enum { variants }` dans `axle_hir`.
- [ ] Codegen via struct `{ tag: i32, payload: union }`.
- [ ] Sema : vérification d'exhaustivité dans `match`.
- [ ] Tagged-pattern dans `match` (dépend du Match étendu).

### Lambdas / Closures (~2 semaines)

- [ ] Closure conversion : générer fn anonyme + struct de capture pour les variables libres.
- [ ] Ajouter `captures: Vec<LocalId>` à `HirLambda`.
- [ ] Walker `EscapeCollector::visit_expr` dédié pour `Lambda` (aujourd'hui leaf — bombe à retardement quand le codegen lambda atterrira).
- [ ] Branche `hir_codegen/pending.rs::FEATURE_LAMBDA` → vraie impl.

### RTTI & Downcast (~1 semaine)

- [ ] Tag `__type_id: i32` en premier champ de chaque struct LLVM.
- [ ] Comparaison runtime + throw `ClassCastException` si miss dans `casts.rs::CastKind::Downcast`.
- [ ] Branche `hir_codegen/pending.rs::FEATURE_IS_CHECK` (`x is Animal`).

### Match étendu (~1 semaine)

- [ ] Range pattern `0..10` → `icmp sge + slt`.
- [ ] Struct pattern `Point { x: 0 }` → GEP + comparaisons par champ.
- [ ] Enum variant pattern (dépend des Enums avec données).
- [ ] Guard pattern `n if n > 0`.
- [ ] Sema : vérification d'exhaustivité (dépend Enums).

### Collections sans mutex (~1 j)

- [ ] Splitter `axle_stdlib/native/collections.rs` : `List<T>` (`Vec<T>` sans mutex, heap Axle) vs `ConcurrentList<T>` (mutex-protected). Aujourd'hui : `ArrayList<T>` = `Arc<Mutex<Vec<T>>>` → ~10-20× plus lent qu'un tableau Axle pour single-thread.

### Types Nullable (~1 semaine)

- [ ] Opérateurs `?.` (safe nav) et `??` (default) dans parser + sema + codegen.
- [ ] Smart-narrowing sema : `if (x != null) { x.field }` → x non-null dans le bloc.

### Generics monomorphisation (~2 semaines)

- [ ] `MonoCache : HashMap<(FunctionId, Vec<HirType>), FunctionId>` dans sema.
- [ ] Lower `AxleType::Named.generic_args` (présents dans l'AST, ignorés aujourd'hui).
- [ ] Re-lower les bodies par instance.
- [ ] Débloque `List<i32>`, `fn max<T>`, etc.

### ImplBlock lowering (~1 semaine)

- [ ] Lower `axle_ast/src/declaration/impl_block.rs` (parsé, pas lowered).
- [ ] Extension de méthodes sur classes existantes ou types stdlib.

### Async Block

- [ ] Branche `hir_codegen/pending.rs::FEATURE_ASYNC_BLOCK` (`async { ... }` → `Unsupported`). Dépend de la closure conversion.
- [ ] Coroutine state-machine lowering pour `async fn`.

### Optimisations HIR manquantes

- [ ] **Dead store elimination au HIR** — déjà détecté en warning `unused_variable`, passer à élagage effectif.
- [ ] **Loop strength reduction** — `for (i of 0..n) { idx = i*stride+base; ... }` → réécrire en induction variable directe.

### Réseau & I/O stdlib

- [ ] Wrapper les primitives TCP / HTTP (handle `i32` opaque dans `axle_stdlib/native/net.rs`) dans des classes Axle ergonomiques (`http.get(url)`, `json.parse(...)`). Couvert par §"stdlib redesign" Phase 4.

### Récap Effort × Impact

| Feature | Effort | Impact |
|---|---|---|
| Collections sans mutex | 1j | Perf ×10-20 |
| Spawn return composite | 2j | `spawn fn_retournant_objet()` |
| Thread pool spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | `List<T>`, `fn max<T>` |
| Lambdas + closures | 2s | Callbacks, async, collections fn |
| Enums + match exhaustif | 2s | Algebraic data types |
| Nullable + `?.` / `??` | 1s | Null-safety |
| RTTI + downcast | 1s | `x is T`, `x as T` |
| Match étendu | 1s | Pattern matching complet |
| ImplBlock | 1s | Extension de types |

**Séquence optimale** : Collections → `panic!()` audit → Generics → Lambdas → Enums → Nullable.

---

## SIMD — phases restantes

Source : `axle_simd_spec.md`. Phase 0 (CPU native) et Phase 1 (`@noalias`) DONE.

### Phase 2 — `@vectorize` metadata (~1 j)

- [ ] `axle_common/src/abi.rs` — struct `VectorizeHint { enabled: bool, width: Option<u32>, unroll: Option<u32> }`.
- [ ] `axle_hir/src/stmt.rs` — champ `vectorize: Option<VectorizeHint>` sur `HirForOfStmt` et `HirWhileStmt`.
- [ ] `axle_sema/src/hir_builder/stmt/loops.rs` — parser `@vectorize` / `@vectorize(width: N)` / `@vectorize(disable)` / `@unroll(N)` et remplir `VectorizeHint`.
- [ ] `axle_sema/src/error.rs` — codes E0291 (annotation sur boucle non-for), E0292 (largeur non supportée par target).
- [ ] `axle_codegen/src/hir_codegen/loops.rs` — `attach_loop_metadata(branch, hint)` qui crée `!llvm.loop` MD nodes (`llvm.loop.vectorize.enable/.width`).
- [ ] Test : `@vectorize(width: 8)` sur boucle f32 → metadata `llvm.loop.vectorize.width = 8` dans l'IR émis.

### Phase 3 — Types vectoriels (~1 semaine)

- [ ] `axle_hir/src/ty.rs` — `HirType::Vec { elem: Box<HirType>, lanes: u32 }`.
- [ ] `axle_sema/src/hir_builder/types.rs` — parser `f32x4`, `f32x8`, `i32x4`, `i32x8`, `i64x2`, `i64x4`, `f64x2`, `f64x4`, `i16x8`, `i16x16`, `i8x16`, `i8x32`, et variantes 512 bits.
- [ ] `axle_sema/src/hir_builder/expr/builtins.rs` — `splat`, `load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.
- [ ] `axle_sema/src/error.rs` — codes E0290 (Vec hors contexte numérique), E0293 (load/store sur tableau de taille insuffisante).
- [ ] `axle_codegen/src/hir_codegen/types.rs` — `HirType::Vec` → `BasicTypeEnum::FloatType(_).vec_type(lanes)` ou `IntType(_).vec_type(lanes)`.
- [ ] `axle_codegen/src/hir_codegen/builtins.rs` — chaque builtin → intrinsic LLVM (`llvm.fma.v8f32`, etc.).
- [ ] Test : dot product `f32x8` manuel → même résultat que scalaire, IR contient `fmuladd`/`llvm.fma.v8f32`.

### Phase 4 — Détection target (~3h)

- [ ] `axle_common/src/target_features.rs` — `SimdCapabilities { max_f32_lanes, max_i32_lanes, has_fma }` + `from_host()` qui interroge `TargetMachine::get_host_cpu_features()`.
- [ ] Brancher dans le sema pour rejeter `@vectorize(width: 16)` sur CPU sans AVX-512 (E0292).

### Critères de validation

- [ ] Phase 0 : boucle `scale` f32 sur 1M éléments ≥ 4× plus rapide qu'à O0.
- [ ] Phase 1 : `fn copy(a @noalias, b @noalias)` → IR contient `vmovups`.
- [ ] Phase 3 : dot product `f32x8` manuel ≥ 5× plus rapide que scalaire O2.

---

## CLI / tooling — flags `--emit-*`, debug info, sanitizers

Source : `AXLE_PERF_DEBUG_GUIDE.md` §1-2 + §13-15. Les APIs codegen existent (`compile_hir_to_ir_str`, `_bitcode`, `_binary`, `link_with_stdlib`) mais ne sont pas exposées au CLI utilisateur. C'est le **premier item à shipper avant tout benchmarking sérieux**.

### Flags d'émission (haute priorité, ~1 j)

- [ ] `axle_cli` — enum `EmitKind { Binary, Llvm, Bitcode, Asm, Object, Hir, Ast }` + `#[arg(long, value_enum, default_value_t = Binary)]`.
- [ ] `axle build --emit=llvm foo.axle` → `.ll` texte (via `compile_hir_to_ir_str`).
- [ ] `axle build --emit=bitcode foo.axle` → `.bc` (via `compile_hir_to_bitcode`).
- [ ] `axle build --emit=asm foo.axle` → `.s` (via `LLVMTargetMachine::write_to_file(FileType::Assembly)`).
- [ ] `axle build --emit=object foo.axle` → `.o` (pré-link).
- [ ] `axle check --emit=hir foo.axle` → HIR pretty-printed (via `axle_sema::pretty`).
- [ ] `axle check --emit=ast foo.axle` → AST pretty-printed.

### Optimisation & debug info

- [ ] `-O0` / `-O1` / `-O2` / `-O3` / `-Oz` flags (`#[arg(short = 'O', default_value = "0")]`). Brancher sur `OptLevel` existant.
- [ ] `-g` / `--debug-info` — émettre DWARF (via `inkwell::debug_info::DebugInfoBuilder`).
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
- [ ] `-v` / `-vv` — verbose (`u8 count`) : 1× = pass timings, 2× = +IR dumps.
- [ ] `--timings` — temps de chaque pass (sema phases 1-3, codegen passes 1-3, LLVM optim).
- [ ] `--target` triple — override host triple.

### Sanitizers (~½ j)

- [ ] `--sanitize=address` — passer `-fsanitize=address` à `clang` lors du linking final.
- [ ] `--sanitize=undefined` (UBSan).
- [ ] `--sanitize=thread` (TSan) — pour valider la soutenance "no data races by design".

### Logging / debugging

- [ ] Macro `debug_log(msg)` ou `@Debug` annotation qui no-op en release (cf. PERF_DEBUG_GUIDE §13.4).
- [ ] Syntaxe `assert(cond, msg)` native (aujourd'hui : workaround manuel `if (!cond) { println; exit(1); }`).
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de `arena_reset` pour que valgrind comprenne le pattern arena (PERF_DEBUG_GUIDE §15.1).

---

## Stdlib redesign (Java-style)

Source : `.claude/audit/refonte/stdlib_redesign.md`. 9 phases, ~2-3 semaines.

### Phase 1 — Fondations (1-2 j)

- [ ] Activer `private` côté parser+sema sur les champs (visibility check E0004 déjà branchée par audit P5, manque le mot-clé devant les champs).
- [ ] Formaliser `static fn` côté parser pour les méthodes de classe (existe partiellement via prelude `exit`/`sleep`/`now`).
- [ ] Hiérarchie d'exceptions complète dans `std/lang` : `Throwable` → `Error` (`OutOfMemoryError`, `StackOverflowError`) ; `Throwable` → `Exception` → `RuntimeException` (`NullPointer`, `IllegalArgument`, `IllegalState`, `IndexOutOfBounds`, `Arithmetic`, `ClassCast`, `UnsupportedOperation`, `NoSuchElement`, `ConcurrentModification`) ; `Exception` → `IOException` (`FileNotFound`, `EOF`, `Socket`, `Connect`, `Http`) ; `Exception` → `InterruptedException`, `TimeoutException`, `ParseException`.
- [ ] Migrer `Exception` actuel (`code`, `message`) vers `Throwable.message` + sous-classe `Exception { code }`.
- [ ] Sema : distinguer `RuntimeException` (unchecked, throws-clause optionnelle) vs `Exception` non-Runtime (checked, throws obligatoire) — extension d'E0005.

### Phase 2 — `std/system` + `std/process` (1 j)

- [ ] Refactor `std/system.axle` → `class System` propre : `now()`, `nanoTime()`, `osName()`, `osVersion()`, `arch()`, `lineSeparator()`, `fileSeparator()`, `pathSeparator()`, `stdin/stdout/stderr` static singletons, `exit(code)`, `gc()` (no-op), `getProperty/setProperty`. Supprimer le champ `placeholder : i32`.
- [ ] Créer `std/process.axle` + `axle_stdlib/native/process.rs` : `args()` (sans binary[0]), `argv()` (avec binary[0]), `programName()`, `cwd()`, `chdir(path)`, `env(key)`, `envOrDefault`, `envAll()`, `setEnv`/`unsetEnv`, `pid()`, `parentPid()`, `exit(code)` alias, `abort()`, `sleep(ms)`. FFI via `std::env::*` Rust.
- [ ] Remplacer le prelude `exit`/`sleep`/`now` par des fns libres déléguant à `System.exit`/`Process.sleep`/`System.now`.

### Phase 3 — Strings (1-2 j)

- [ ] Créer `std/text/String.axle` + `axle_stdlib/native/text.rs`. Méthodes natives : `length`, `charAt`, `trim`/`trimStart`/`trimEnd`, `toLowerCase/toUpperCase`, `startsWith/endsWith`, `contains/indexOf/lastIndexOf`, `substring`, `split`, `replace`, `repeat`, `concat`, `chars/lines`, `toBytes`, `equals/equalsIgnoreCase/hashCode/compareTo`, `valueOf` (overloaded), `fromBytes`, `join`, `format`.
- [ ] `class StringBuilder` (`buffer : i32` opaque handle, `append`/`appendInt/Long/Float/Double/Char`, `insert`, `delete`, `reverse`, `length`, `charAt`, `clear`, `toString`).
- [ ] Boxing wrappers `Integer/Long/Float/Double/Boolean/Char` avec `parseInt/parseLong/parseFloat/parseDouble/parseBool` + `MIN_VALUE`/`MAX_VALUE`.
- [ ] Prelude alias `string` → `std/text::String`.

### Phase 4 — IO refait (2-3 j)

- [ ] Hiérarchie `InputStream` / `OutputStream` (raw bytes) avec `FileInputStream`, `FileOutputStream`, `ByteArrayInputStream`, `ByteArrayOutputStream`.
- [ ] Hiérarchie `Reader` / `Writer` (chars). `BufferedReader implements Reader`, `BufferedWriter implements Writer`, `PrintWriter implements Writer`.
- [ ] `class File` enrichi : `exists`, `isFile`, `isDirectory`, `canRead/Write`, `length`, `lastModified`, `getName/getParent/getAbsolutePath/getCanonicalPath`, `delete/renameTo/mkdir/mkdirs/createNewFile`, `readAllText/readAllBytes/readAllLines/writeAllText/writeAllBytes/writeAllLines/appendText`, `openReader/openWriter/openInputStream/openOutputStream`, `list/listFiles`, `static createTemp/separator/pathSeparator`.
- [ ] `class Path` (Java 7 NIO style, optionnel).
- [ ] `class Scanner` pour stdin (`hasNext/hasNextLine/hasNextInt`, `next/nextLine/nextInt/nextLong/nextDouble/nextBool/close`).
- [ ] `class Console` facade : `print/println/printf/readLine/readInt/readLine(prompt)`.
- [ ] Supprimer `BufferedReader.inner : i32` public → `private inner : i32`.
- [ ] Migrer les samples utilisant `BufferedReader`/`BufferedWriter`.

### Phase 5 — Collections vraies impls (3-4 j)

- [ ] Brancher `ArrayList` / `HashMap` / `HashSet` côté Axle aux impls Rust de `axle_stdlib/native/collections.rs` (existent mais pas linkées). Générer les `axle_native` symbols par méthode.
- [ ] Supprimer les stubs `return null` et `// Stub` dans `collections.axle`.
- [ ] `Iterator` réel (les stubs `return null` doivent disparaître).
- [ ] Implémenter `LinkedList`, `ArrayDeque`, `TreeMap`, `TreeSet`, `LinkedHashMap`, `LinkedHashSet` (bloqué par Generics monomorphisation).
- [ ] `interface Deque<T> extends List<T>` avec `push/pop/peek/enqueue/dequeue/peekLast`.
- [ ] `class Collections` (static utilities : `sort/reverse/shuffle/min/max/frequency/unmodifiable/emptyList`).
- [ ] Éliminer les factory functions globales (`fileNew`, `socketNew`, `atomicIntegerNew`, `bufferedReaderNew`, `threadPoolExecutorNew`) → tout passe par `new Class(...)`.

### Phase 6 — Concurrent enrichi (2 j)

- [ ] `AtomicLong`, `AtomicBoolean`, `AtomicReference<T>` (analogues de `AtomicInteger`).
- [ ] `class ReadWriteLock` (`readLock` / `writeLock`).
- [ ] `interface Condition` (`awaitFor`, `awaitForMillis`, `signal`, `signalAll`).
- [ ] `class CountDownLatch`, `class Semaphore`.
- [ ] `class Executors` factory : `newFixedThreadPool`, `newCachedThreadPool`, `newSingleThreadExecutor`, `newScheduledThreadPool`.
- [ ] `Future<T>` bridge avec le `Future` natif de l'audit P5.
- [ ] `interface Callable<T> { call() : T throws Exception }`.

### Phase 7 — Math / Random / Time (1-2 j)

- [ ] `class Math` complet : constants `PI`/`E`/`TAU` + `abs` (overloaded i32/i64/f32/f64), `min`/`max` (overloaded), `pow`/`sqrt`/`cbrt`/`exp`/`log`/`log2`/`log10`, `sin`/`cos`/`tan`/`asin`/`acos`/`atan`/`atan2`, `floor`/`ceil`/`round`/`trunc`, `sign`/`hypot`/`random`.
- [ ] `class Random` + `static global()` instance seeded once : `nextInt`/`nextInt(bound)`/`nextInt(min,max)`, `nextLong`/`nextFloat`/`nextDouble`/`nextBool`/`nextBytes`/`nextGaussian`/`shuffle<T>`.
- [ ] `class Instant` (`epochMillis`, `now`, `ofEpochMillis`, `parse`, `plus/minus`, `isAfter/isBefore`, `until`, `toString` ISO-8601).
- [ ] `class Duration` (`millis`, `toMillis/toSeconds/toMinutes/toHours`, `plus/minus/multipliedBy`, `isNegative/isZero`, `ofMillis/ofSeconds/ofMinutes/ofHours`, `between`).
- [ ] `class LocalDateTime` (calendar-aware, optionnel) — parsing ISO-8601 via FFI Rust `chrono`.

### Phase 8 — Optional / Result / Stream (gated on lambdas)

- [ ] `class Optional<T>` : `isPresent/isEmpty/get/orElse/orElseThrow`, `static of/ofNullable/empty`. Méthodes `ifPresent/map/filter` ship plus tard avec lambdas.
- [ ] `class Result<T, E>` : `isOk/isErr/unwrap/unwrapErr/unwrapOr`, `static ok/err`. `map/mapErr` plus tard.
- [ ] `class Pair<A, B>`.
- [ ] `class Stream<T>` complet — bloqué sur lambda lowering (cf. Features manquantes §Lambdas).

### Phase 9 — Documentation & tests

- [ ] Doc-comments Markdown sur chaque méthode publique.
- [ ] Samples par classe dans `tests/samples/compile_pass/stdlib/` qui exercent l'API end-to-end.
- [ ] Mettre à jour `prelude.toml` avec les nouveaux types auto-importés (`String`, `Array`, `ArrayList`, `HashMap`, `HashSet`, `Optional`, `Math`, `System`, `Process`, `Console`, `Exception`).
- [ ] `crates/axle_stdlib/README.md` listant toute l'API publique avec liens vers chaque fichier source.

### Modules différés

- [ ] `std/json` — `Json.parse` / `Json.stringify` + `JsonValue` ADT.
- [ ] `std/regex` — `Pattern.compile` / `Matcher`.
- [ ] `std/encoding` — Base64, hex.
- [ ] `std/crypto` — SHA-256, HMAC (wrappers RustCrypto).
- [ ] `std/log` — Slf4j-style logger avec niveaux.
- [ ] `std/db` — JDBC-style PreparedStatement / ResultSet.

### Critères de succès

- [ ] Tous les fichiers `.axle` sous `axle/` sans stubs `// Stub` ni `return null` non-justifiés.
- [ ] `throw new IOException("msg")` valide partout.
- [ ] `Process.argv()` / `Process.cwd()` / `Process.env("HOME")` fonctionnent dans un `compile_pass` sample.
- [ ] Samples Euler n'utilisent plus de factory `xxxNew(...)` — uniquement `new Xxx(...)`.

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
      1. **AUDIT_AXLE sprint 1** — 3 sev-high bugs (BUG-1, BUG-3,
         BUG-4) in 1-2 days. See `.claude/audit/failures/AUDIT_AXLE.md`
         §11.
      2. **LSP Phase 5 salsa** (Priority 2) — unblocked.
      3. **stdlib `Range<T>`** (Priority 3).
      4. **Async refactor** (Priority 4) — TryCatch polling
         unblocks panic propagation; the spawn item set is
         otherwise independent.
      5. **Polling follow-ups** (`readonly` attr, may_throw
         analysis, spawn-thunk coverage) — small wins to land
         before LLVM-EH stricte.
      6. **AUDIT_AXLE sprints 2-6** — code mort + freeze-first +
         dups + renames + god-file splits. Independent PRs.
      7. **Real LLVM-EH** (former Priority 1 strict path) —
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
