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

## Audit maintenance — sema/hir/codegen (2026-05-04)

Source : `.claude/audit/failures/rapport-audit-axle-sema-codegen.md`
(rapport #1, 2488 L) + `rapport-audit-axle-sema-codegen-2.md`
(rapport #2, 1171 L) + `notation-audit-axle.md` (synthèse 70/100).

Note globale **70/100**. Plan d'action en 4 priorités. Voir la
synthèse chiffrée pour le détail des notes par axe (concurrency
45, num safety 45, tests E2E 35, invariants 20 — zones de
scepticisme actif).

### Priority A1 — fix immédiat (semaine 1, ~5 items) — ✅ ALL SHIPPED (2026-05-05)

| Bug | Crate | Effort | Impact note | Statut |
|---|---|---|---|---|
| **B-CG-12** | codegen | XS | Allocations 70→80 | ✅ `emit_memset_zero` avant stores in `mem/struct_init.rs` + sample `compile_pass/structs/struct_init_partial.axle`. |
| **B-CG-13** | codegen | XS | Concurrency 45→55 | ✅ Thunk receives the LLVM `IntValue<'ctx>` size_of expression directly instead of the u64 round-trip — fallback `0`/`1` impossible. `concurrency/{spawn,thunk}.rs`. |
| **T-02** | codegen | XS | Concurrency ↑ | ✅ `is_native` check added in `spawn::resolve_target` Function arm + `SPAWN_NATIVE_FN` typed diag. |
| **B-CG-01** | codegen | XS | Cleanup orchestration 62→75 | ✅ `synchronized_stmt` pops the frame **before** propagating `body_result?` — keeps `cleanup_stack` balanced on every exit path. RAII guard rejected (Drop can't run `&mut cg` user code). |
| **B-SEMA-10** | sema | S | Stdlib metadata 70→80 | ✅ `lower_type_ref` now `&mut LowerCtx` + `Span` ; pushes `stdlib_metadata_unknown_type` E0001 on User-name resolution failure ; cascade still bounded by `HirType::Error`. |

### Priority A2 — sprint (semaines 2-3, ~6 items) — ✅ ALL SHIPPED (2026-05-05)

| Bug | Crate | Effort | Statut |
|---|---|---|---|
| **B-CG-08** | codegen | XS | ✅ `string_concat` retourne désormais `Err(internal_err(STRING_CONCAT_EMPTY))` sur `parts.is_empty()`. |
| **B-CG-04** | codegen | XS | ✅ Nouvelle helper `resolve_method_with_id` retourne `(FunctionValue, FunctionId)` — `Method` passe `Some(fid)` à `lower_llvm_call` ; `may_throw` skip s'applique aux méthodes pures. |
| **B-CG-11** | codegen | XS | ✅ `casts.rs::reinterpret` `debug_assert_eq!` les bit-widths sur le bras int→int. |
| **B-CG-14** | codegen | S | ✅ `runtime_alloc` prend un `needs_zero: bool` ; Arena/Shared honorent `ctor_initializes_all_fields` comme Heap/Stack. |
| **B-SEMA-01** | sema | XS | ✅ Déjà fixed antérieurement (`stmt_terminates` `Expression(_) => false` + tests `expression_stmt_alone_does_not_terminate_block` + `trailing_expression_stmt_does_not_terminate`). Audit était outdated sur ce point. |
| **B-SEMA-03** | sema | — | ❌ **Skipped** — décision design documentée dans `function/lower_param.rs:28-35`. Axle n'a pas de pass-by-reference ; les params sont des locals copies, mutables par défaut, et l'OwnershipKind couvre la convention d'appel. Le "fix" du rapport casserait l'idiome `while (n > 0) { ...; n = n / 10; }`. À reconsidérer si la spec language change. |

### Priority A3 — refacto sur le mois

**Bugs codegen restants** :
- **B-CG-02** — trois ordres de cleanup chain (`exit.rs` /
  `throw_stmt` / `rethrow`). Rapport #2 R-01 corrige : asymétrie
  délibérée (cleanup avant throw pour synchronized visibility).
  Reste **dette de doc + tests** : centraliser dans
  `cleanup_orchestrator::emit_canonical_exit_chain` + fixture
  `synchronized + defer + throw`.
- **B-CG-03** — `flush_pending_defers` ne nettoie pas son state
  sur `Err` → `assert_per_function_state_clean` panique sur
  fn suivante avec message non-pertinent. Fix : snapshot/restore
  transactionnel. `exit.rs::flush_pending_defers`.
- [x] **B-CG-05** — ✅ `loops/range.rs::for_of_range` utilise désormais `.expect("…must be bound")` ; un futur LocalId-recycling se manifestera immédiatement.
- [x] **B-CG-06** — ✅ Documented invariant : `merge_bb` is freshly allocated per `lower_if` call, never shared with siblings. Future merge_bb sharing for IR-size needs an `is_owned_merge_bb` flag — comment added at the allocation site.
- **B-CG-07** — `decl_types` alias wrapper inutile `{ inner_ty }`, pas de cycle detect.
- **B-CG-09** — `loops/idiom.rs::is_same_buffer` aliasing analysis trop strict ET trop laxe → memcpy sur buffers chevauchants théorique.
- **B-CG-15** — `malloc_array` ne checke pas `count <= 0` runtime.
- [x] **B-CG-16** — ✅ Spec decision documented (matches N-05 wrap semantics) ; `inc_dec.rs` doc-comment cross-references the arith_binary spec note. Code unchanged: emits same `add`/`sub` as `x = x + 1`, no flags. Future `-fno-wrap-int` opt-in would change both sites uniformly.
- [x] **B-CG-17** — ✅ `create_temp_dir` ajoute désormais un suffix nanosecond timestamp au PID — PID reuse après crash ne peut plus contaminer un nouveau build. Pas de dépendance ajoutée (`SystemTime::now`).
- [x] **B-CG-18** — ✅ `LD_LLD_CANDIDATES` étendue à `ld.lld-14..25` (couvre LLVM 21-25 attendus) + message d'erreur ajusté. Switch dynamique vers `glob` reporté.
- **B-CG-19** — pas de timeout sur le linker shellout. Fix : `wait-timeout`.
- [x] **B-CG-20** ✅ `OptLevel::to_inkwell()` maps `O0/O1/O2/O3` → `None/Less/Default/Aggressive` ; threaded through `module_to_binary_with_cpu` / `compile_module_to_object` / `write_module_to_file`. CLI `-O3` now drives both IR passes and the LLVM code-gen scheduler aggressively. Legacy `module_to_binary` keeps `Default` for backwards compat.
- [x] **B-CG-21** — ✅ Already addressed : `emit_body.rs:68` pre-scans the body via `function_body_uses_arena(&f.body)` so the flag is set deterministically from the HIR, not as a side-effect.
- [x] **B-CG-22** — ✅ `gep_value_cache` / `ArithCacheKey.{lhs,rhs}_id` / `GepCacheKey.{base,index,elem_ty}` switched to `u64` ; cache safe on hypothetical 32-bit hosts.

**Bugs sema restants** :
- **B-SEMA-02** — `consume::check` branch-blind (faux-positif E0280 sur if/else qui consomment chacun). Fix : faire de `flow` le check par défaut.
- [x] **B-SEMA-04** — ✅ Documented as a sentinel : every consumer matches `Import(_)` with the wildcard so the id is never observed. A real ImportId table will land alongside Import lowering itself (today `Lambda` + `Import` are jointly Unsupported in codegen).
- **B-SEMA-05** — `IdTable::freeze()` panique en release au lieu d'un `Result`. Fix : retour typé.
- **B-SEMA-06** — flow ownership loop tracker faux-positifs sur boucles avec rebind. Fix : scope-local LocalId tracking dans le `meet`.
- [x] **B-SEMA-07** — ✅ `passes/lower_decls.rs::on_impl_block` utilise déjà `ctx.naming.ids.lookup_function(&key)` ; audit était outdated.
- [x] **B-SEMA-08** — ✅ Already removed : `SemaProgram` doesn't exist in source anymore.
- [x] **B-SEMA-09** — ✅ `is_numeric()` exclut déjà Bool et Char (int + float seulement) ; audit était outdated.
- [x] **B-SEMA-11** — ❌ Skipped : la "fix" proposée (skip loops avec iterable `Error`) causerait un faux-positif E0008 sur un body qui EST dans une loop. La vraie alternative (`flow::check` gaté sur `errors.is_empty()`) est trop invasive pour un sprint A3.

**Sécurité numérique (UB LLVM)** — note 45/100 :
- [x] **N-01** ✅ `srem_abs_peephole` désormais gated sur `is_positive_int_literal(divisor)` — divisor non-littéral / zéro / négatif tombe sur le lowering canonique. Le UB `srem(INT_MIN, -1)` reste ouvert (sema check pour entier littéral non-zéro).
- [x] **N-02** ✅ Sema rejects literal `INT_MIN / -1` and `INT_MIN % -1` for the promoted target type via `division_overflow` E0001. Non-literal pairs still fall through to LLVM (would need flow-sensitive value tracking).
- [x] **N-03** ✅ Sema rejects literal shift counts `< 0` or `>= type_width` via `shift_count_too_wide` E0001 (regression sample `compile_fail/shift_count_overflow.axle`). Non-literal counts still fall through to LLVM poison.
- [x] **N-04** ✅ `division_by_zero` doc-comment now explicitly notes that float `0.0` divisors are NOT rejected per IEEE 754 (`f / 0.0 → ±Inf`, `0.0 / 0.0 → NaN`) and points at `axle_codegen::hir_codegen::ops` for the fdiv emission preserving IEEE semantics.
- [x] **N-05** ✅ `arith_binary` module-level doc-comment now spells out the wrap semantics (no `nsw`/`nuw`, runtime int arith wraps; literal overflow rejected; float follows IEEE 754; future opt-in `-fno-wrap-int` flag noted). `inc_dec` carries a matching cross-reference.

**Thread-safety** — note 45/100 :
- **T-01** `spawn fn(&local, ...)` capture borrow → use-after-free si caller return avant le worker. Sema ne diagnostique pas. Fix : E0001 ou auto-clone-on-heap. (multi-jour)
- [x] **T-02** ✅ Shipped en A1 — `is_native` rejected with `SPAWN_NATIVE_FN`.
- [x] **T-03** ✅ `fence acq_rel` émis avant chaque `axle_spawn_i64` ; soundness garantie au niveau IR.
- **T-04** Double `await` sur la même future non rejeté par sema → double-free / double-join. Fix : analyse linéaire. (multi-jour)

**Portabilité** — note 55/100 :
- [x] **P-01** ✅ Doc + error-message hint added : `locate_windows_linker` doc-comment spells out the two cross-compile escape hatches (clang bundle + `clang -fuse-ld=lld-link` wrapper).
- **P-02** 32-bit hosts non supportés (cf. B-CG-22 partially mitigated by u64 keys).
- [x] **P-03** ✅ `configure_unix_linker` doc-comment notes the glibc + crt1.o assumption and points at the wrapper escape hatch for non-glibc.
- [x] **P-05** ✅ `configure_unix_linker` doc-comment spells out the `-lpthread/-ldl/-lm/-lrt/-lutil` list's musl caveat (rt/util folded into libc) + `clang -static-libgcc` workaround.

**Structurel (note > 60, dette d'archi sans bug fonctionnel)** :
- **S-01** `LowerCtx` 14 champs publics : program-state vs fn-state vs expr-state mélangés. Fix : éclater en `ProgramCtx` + `FunctionCtx<'p>` + `ExprCtx<'f>`.
- **S-02** `program_codegen.rs` 826 L, 6 responsabilités. Fix : éclater en `ctx/{program_codegen, llvm_caches, runtime_decls, llvm_helpers, cleanup_orchestrator}.rs`.
- **S-03** `EmitState` 280 L, 6 caches LLVM aux invariants subtils non testés. Fix : `EmitStateLong` + `EmitStateScoped` + `snapshot/restore`.
- **S-04** `exceptions.rs` 567 L, 5 responsabilités. Fix : éclater en `exceptions/{try_catch, throw, unwind, dispatch, rethrow}.rs`.
- **S-05** `expr/` 24 fichiers à plat. Fix : `expr/{leaves, binary, coerce, access, mem, control, calls}/`.
- **S-06** `hir_codegen/mod.rs` re-exporte `ctx::*` au super:: pour rétrocompat (namespace plat fragile).
- **S-07** HIR ne tracke pas `HirSuperCall.base_class` / `base_ctor` — codegen recalcule.
- **S-08** `callee_keeps_arg` dans escape/collector trop conservateur (default `true`).

**Workflow** :
- [x] **W-02 (partial)** ✅ `crates/axle_sema/tests/invariants.rs` ships with 2 starter cross-pass tests : (a) errors returned in source order, (b) `const_fold` runs before `range_check` (otherwise `arr[2 + 3]` against a 5-element array would miss E0293). Adding more invariants (escape→slot_class, ownership→flow, inline_trivial→may_throw) is incremental.
- [x] **W-03** ✅ `build_with_ctx` calls `sort_errors(&mut errors)` (sort by `(span.start, code)`) before returning Err. LSP / CLI consumers and tests get a deterministic error order.

**Visibilité** — note 52/100 :
- **V-01..05** : `EmitState` / `ProgramCodegen::state` / `IdTable::functions_by_name` / `HirProgram::types` / `stdlib_handle_classes` exposés en `pub(crate)` direct, modifiables sans encapsulation.

**Performance latente** :
- [x] **Perf-02** ✅ `stdlib_handle_new` utilise désormais des borrows — name/methods clones supprimés.
- **Perf-03** `string_concat` O(N²) — runtime variadic `__axle_stdlib_io___string_concat_n` à ajouter.
- **Perf-04** `EmitState::locals/params` HashMap au lieu de `Vec<Option<T>>` (LocalId monotone, dense).
- **Perf-05** `runtime_purity_cache` keying par String au lieu de FunctionId.

**Drift documentation/code** :
- [x] **Doc-01** ✅ Commentaire `fptosi` corrigé : LLVM produit poison (pas saturation) ; `@llvm.fptosi.sat` mentionné comme alternative future.
- [x] **Doc-02** ✅ Commentaire `lower_llvm_call` Method may_throw corrigé : Method DOES carry FunctionId (B-CG-04).
- [x] **Doc-05** ✅ Auto-résolu par B-CG-08 : `parts.is_empty()` retourne désormais Err, alignant code et commentaire.
- [x] **Doc-06** ✅ Audit était outdated : `is_internal` n'a pas de mention "stdlib sources only" — le doc-comment est correct (`starts with __`).
- [x] **Doc-03** ✅ Already documented : `exit.rs` doc-comment explains why `Throw` is genuinely separate from `ExitReason` (synchronized cleanups must fire even on the dispatch path).
- [x] **Doc-07** ✅ `locate_windows_linker` doc-comment spells out the Linux→Windows cross-compile escape hatches.
- [x] **Doc-08** ✅ Crate-level doc-comment now lists the three Compiler entry-point flavours (binary / IR text / bitcode).

**HIR — détails non explorés** :
- **H-01** `HirPattern::Unsupported(&'static str)` — pas de doc-comment listant les patterns non-mappés.
- **H-02** `HirVisit` ne supporte pas les exit hooks (`visit_expr_post`).
- [x] **H-03** ✅ `HirStmtKind::NestedItem` doc-comment now spells out the closure-capture restriction (sema fires E0002 on outer-binding refs) + the Type variant's codegen rejection.
- **H-04** `HirCallTarget::Lambda` / `Import` acceptés en HIR mais rejetés codegen — asymétrie.
- **H-05** ABI symbols cohérence sema (`fn_name::*`) ↔ codegen (`symbol::*`) à audit.

### Priority A4 — dette long terme

- **D-01..06** Doublons : helpers `resolve_local`/`resolve_param`,
  `peel_to_addressable_root`, `ctor_of` lookup, renommage des
  3 variantes `is_assignable`, dédup `pretty_type`.
- **T-01..03** Tests inline : extraire `mod tests` > 50 L vers
  fichiers siblings + `tests/{core/positive, core/negative, per_module, invariants}/`.
- **R-01..08** Conventions Rust : `Vec::with_capacity`, helpers
  test pour `env::set_var`, suppression `_ =>` pour matchs HIR
  exhaustifs, `Cow<'static, str>` pour error messages constants.
- **I-01..05** Infra LLVM/inkwell : pin exact d'inkwell,
  `LLVM_VERSION_MIN` partagée, pass spec typé, audit
  `ScalableVectorType`.

### Tests stress à ajouter (rapport #2 §13)

```
tests/integration_negative/    16 fixtures (B-CG-12, B-CG-16, fptosi NaN/Inf, srem/sdiv INT_MIN, shift overflow, fdiv 0.0, spawn borrow/native, double_await, …)
tests/integration_positive/    8 fixtures (nested try-catch, deep call chain unwind, stack promo post const-fold, memcpy idiom distinct buffers, throw + synchronized, …)
tests/binary_emit/             4 fixtures (linux x86_64, windows MSVC cross, linker timeout, temp dir RAII)
tests/invariants/              7 fixtures (PID reuse, LLVM caches clear on BB change, cleanup chain balance on Err, post-call check pure methods, 32-bit caches keys, no clones in stdlib_handle_new, sync body errors)
tests/concurrency/             5 fixtures (spawn args size padding, race on locals, native rejected, memory barrier, double-await diag)
```

Couverture E2E aujourd'hui 35/100, invariants 20/100. Les fixtures
ci-dessus portent à 75+ chacune.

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

## AUDIT_AXLE cleanup sweep — closed

25 commits landed sur `dev` (`git log e2605e3..HEAD`) couvrent l'intégralité des sprints structurels : 5 bugs sev-high, 3 dead code, 6 bypass IdTable, 8 dups + BUG-6, 5 renames, 7 misplacements, 4 splits god-files (ctx, program_codegen, exceptions + DUP-7, function), regroupement `checks/`. 1122 tests passing / 0 failed.

**Reste cosmétique optionnel** (faible ROI, à reprendre si pertinent) :

- [ ] **RENAME-8** `hir_codegen/expr.rs` & `stmt.rs` → `dispatch_*.rs` (touche 7 sites d'import).
- [ ] **SPLIT-4** `transforms/inline_trivial.rs` (366L) → `inline_trivial/{mod, substitute, tests}.rs` — sous le seuil god-file.

**Bugs informationnels** ✅ DONE (commit `0b76ca9`, `.claude/docs/limitations.md`)

BUG-8 / BUG-9 / BUG-10 + L01..L17 catalogués dans `.claude/docs/limitations.md` avec stable IDs et rationale. Le doc sert de référence stable depuis tout autre doc / review.

---

## Concerns techniques résiduels

Source : `axle_unfinished_audit.md` §3.

- [x] **`panic!()` en chemin de prod sema** — audit (mai 2026) : zéro `panic!()` en chemin prod sema/codegen. Toutes les occurrences `panic!()` restantes (~86) vivent dans `mod tests` ou des fonctions `#[test]`. Item closed.
- [x] **`bounds::check_index_access` ignore les receveurs `Dynamic`** — `arr[-1]` reject désormais sur Dynamic arrays (commit `af7f53c`). Upper-bound check stays gated on static length.
- [x] **`MAX_LOOP_ITERS = 8` widen silencieux** — `debug_assert` ajouté dans `walk_loop_body_fixpoint` (commit `af7f53c`). Surface cap-induced widening en dev ; release reste silencieux (sound).
- [x] **`flow::check_function` gated par `--check-flow-ownership`** — décision documentée dans le doc-comment (commit `8845521`). Reste off par défaut pour policy reasons (rule maturity), pas pour perf — le fixpoint loop existe.
- [ ] **`TypeIndices::compute` non mis en cache** — `OnceCell<TypeIndices<'static>>` créerait un cycle d'auto-référence. Bénéfice marginal (2 calls/compile). À reconsidérer si une 3e site apparaît ou si le profil pointe ce hot-spot.
- [x] **macOS triples obsolètes** — déjà migrés à `x86_64-apple-darwin` / `aarch64-apple-darwin` dans `target.rs:34-35`. Le commentaire `28-33` justifie l'abandon des minima Lion / Big Sur (LLVM 18 libc++ requiert 13+) ; le toolchain choisit un minimum sain par défaut.

---

## Limitations silencieuses (zones grises)

5 / 15 zones grises shipped as typed diagnostics. Source : `axle_unfinished_audit.md` §2 + `.claude/docs/limitations.md`. Les items restants sont gatés sur des features plus larges (Generics, RTTI, Lambdas, async, stdlib `Range<T>`) ou cosmétiques codegen.

- [ ] **L01** `is_covered` (E0005) basé sur le nom seul — décision archi (no RTTI), voir BUG-9 dans `limitations.md`.
- [x] **L02** `type_name` peel maintenant `Nullable` / `ArenaRef` (commit `ab4eaae`).
- [ ] **L03** `lambda::check` ignore les hits sur generic params — gated on Generics.
- [ ] **L04** `async_block` toujours typé `AsyncFuture<Unit>` — gated on async-block lowering.
- [ ] **L05** `Pointer(T)` → `HeapOwned<T>` — Pointer semantics question, pas un bug.
- [x] **L06** `try_resources` / catch push désormais `current_locals` (commit `4abc246`).
- [x] **L07** `super_call` outside method → E0001 typed (commit `103f5da`).
- [ ] **L08** `Downcast` rejeté codegen — gated on RTTI.
- [ ] **L09** `stubs::range_binary` pas optimisé const — gated on stdlib `Range<T>`.
- [ ] **L10** spawn sur stdlib handle classes rejetées — gated on async follow-ups.
- [ ] **L11** `Lambda` / `Import` HirCallTarget Unsupported — gated on Lambda lowering.
- [ ] **L13** `match_expr::Binding` alloca cleanup — codegen follow-up.
- [ ] **L15** `pointer_wrapper_compatible` `T ↔ HeapOwned<T>` — assignability design.
- [x] **L16** `free` non-pointer → E0001 typed (commit `103f5da`).
- [x] **L17** `inc_dec` non-numeric → E0001 typed (commit `103f5da`).

---

## Features manquantes

Source : `axle_unfinished_audit.md` §1. Effort × impact dans le tableau récap au bas.

### Concurrence (fragments restants)

- [ ] **Thread pool + task queue** dans `axle_runtime` ; `axle_spawn_i64` soumet au pool au lieu de `pthread_create`. Bloque la concurrence fine-grained (`for (i of 0..10000) spawn ...`).
- [x] **Spawn avec return type composite** — shipped. Le thunk boxe `Tuple` / `User` struct / `Array<Static>` returns via `axle_raw_alloc(size_of(T))` puis ptrtoint vers i64 ; l'await inttoptr + load + `axle_raw_free`. Sample `compile_pass/concurrency/spawn_struct_return.axle`.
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

### RTTI & `is` runtime — ✅ shipped

- [x] Tag `__type_id: i32` appendé en dernier champ des struct LLVM des classes (préserve les field indices user-visible). Stamped après ctor par `allocation::stamp_type_id` et le thunk spawn ctor.
- [x] `x is T` lowering : `rtti::type_check` charge le tag, émet une chaîne `(tag == c1) || (tag == c2) || …` sur `{ T ∪ descendants(T) }`. Sample `compile_pass/oop/is_check_runtime.axle`.
- [x] Sema peel pointer/nullable wrappers sur le `against` type.
- Downcast : reste bloqué statiquement (E0001 `downcast_needs_rtti`). Si la design évolue vers downcast checked-at-runtime, émettre `is` + `if (!is) throw`.

### Match étendu (~1 semaine)

- [ ] Range pattern `0..10` → `icmp sge + slt`.
- [ ] Struct pattern `Point { x: 0 }` → GEP + comparaisons par champ.
- [ ] Enum variant pattern (dépend des Enums avec données).
- [ ] Guard pattern `n if n > 0`.
- [ ] Sema : vérification d'exhaustivité (dépend Enums).

### Collections sans mutex — ✅ split native shipped

- [x] Splitter `axle_stdlib/native/collections.rs` — landed. `List<T>` / `Map<K,V>` / `Set<T>` (sans mutex, `&mut self`) cohabitent avec `ConcurrentList<T>` / `ConcurrentMap<K,V>` / `ConcurrentSet<T>` (`Arc<Mutex<…>>`, `&self`). `ArrayList<T>` / `HashMap<T>` / `HashSet<T>` restent en alias vers les `Concurrent*` shapes pour préserver les call sites Rust existants.
- [ ] Wiring `.axle` ↔ FFI : remplacer les bodies `throws UnsupportedOperationException` dans `crates/axle_stdlib/axle/collections.axle` par des appels `#[axle_native]` aux impls natives. Couvert par `refonte/stdlib_redesign.md` Phase 5.

### Types Nullable — ✅ shipped end-to-end

- [x] Opérateurs `?.` (safe nav) et `??` (default) dans parser + sema + codegen (commit `3edd3be`).
- [x] Strict null assignability — `null` flue uniquement dans `Nullable<T>`, le flag `permissive_null` retiré (commit `43e65c1`).
- [x] `null` pattern dans `match` — sema exige scrutinee `Nullable<T>` (commit `43e65c1`).
- [x] Smart-narrowing sema : `if (x != null) { x.field }` / `while (x != null) { … }` / `for (…; x != null; …)` (commits `7e1267c`, `30dddb1`).
- [x] Hierarchy-aware `User as User` cast — downcast → E0001 sans RTTI, unrelated → E0001 (commit `f2a0fe0`).
- [x] Polymorphic exception coverage — `catch (Parent e)` couvre tout subclass (commit `cd2f3f0`).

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
| ~~Collections sans mutex~~ | ✅ native split | `List<T>` shape exposée côté Rust ; wiring `.axle` reste pour Phase 5 |
| ~~Spawn return composite~~ | ✅ done | Boxed via `axle_raw_alloc` + `axle_raw_free` ; sample `spawn_struct_return.axle` |
| Thread pool spawn | 1s | Concurrence scalable |
| Generics monomorphisation | 2s | `List<T>`, `fn max<T>` |
| Lambdas + closures | 2s | Callbacks, async, collections fn |
| Enums + match exhaustif | 2s | Algebraic data types |
| ~~Nullable + `?.` / `??`~~ | ✅ done | Null-safety end-to-end (assignability, pattern, smart-narrowing) |
| RTTI + `is` (runtime check) | 1s | `x is T` — partial: cast hierarchy diagnostics shipped, runtime tag still TODO |
| Match étendu | 1s | Pattern matching complet |
| ImplBlock | 1s | Extension de types |

**Séquence optimale** : Generics → Lambdas → Enums (Collections natives shippées, wiring `.axle` ↔ FFI dépend de Phase 5).

---

## SIMD — phases restantes

Source : `axle_simd_spec.md`. Phase 0 (CPU native) et Phase 1 (`@noalias`) DONE.

### Phase 2 — `@vectorize` metadata ✅ MVP shipped

- [x] `axle_common::VectorizeHint { Enable, Disable }` + `abi::loop_hints` constantes.
- [x] Champ `vectorize_hint` sur les 5 variantes AST + 4 variantes Hir loops.
- [x] Parser branche `Token::At` → `parse_vectorize_annotation` → loop parsers.
- [x] Sema : propagation triviale du hint AST → HIR.
- [x] Codegen : `loops::metadata::attach_loop_metadata` attache `!llvm.loop`
      au branch de latch (`for-of` range + générique `while/for/do-while`).
- [x] Sample `tests/samples/compile_pass/control_flow/vectorize_for_of.axle`
      (EXPECTED_EXIT 45) + IR vérifiée (`llvm.loop.vectorize.enable, i1 true`).
- [x] **Follow-up** `@vectorize(width: N)` — `VectorizeHint::Width(u32)`,
      émis comme `!llvm.loop.vectorize.enable=true` + `!llvm.loop.vectorize.width=i32 N`.
- [x] **Follow-up** `@unroll(N)` — `VectorizeHint::Unroll(u32)`,
      émis comme `!llvm.loop.unroll.count=i32 N`.
- [x] ~~Follow-up Sema E0291~~ — décision : laissé côté parser. La
      contrainte est syntaxique (l'annotation ne précède qu'un loop)
      donc `ParseError::Generic` est le bon site ; déplacer en sema
      multiplierait les hops sans gain UX.
- [ ] **Follow-up** Self-référence dans `!llvm.loop` — inkwell 0.6 n'expose pas
      `LLVMMDNodeInContext2` + `replace_all_uses_with` directement ;
      LLVM honore la propriété sans la self-ref pour `LoopVectorize`,
      mais certaines passes dépendent de l'identité de loop.

### Phase 3 — Types vectoriels (~1 semaine)

- [ ] `axle_hir/src/ty.rs` — `HirType::Vec { elem: Box<HirType>, lanes: u32 }`.
- [ ] `axle_sema/src/hir_builder/types.rs` — parser `f32x4`, `f32x8`, `i32x4`, `i32x8`, `i64x2`, `i64x4`, `f64x2`, `f64x4`, `i16x8`, `i16x16`, `i8x16`, `i8x32`, et variantes 512 bits.
- [ ] `axle_sema/src/hir_builder/expr/builtins.rs` — `splat`, `load`, `store`, `fma`, `sum`, `max`, `min`, `select`, `shuffle`.
- [ ] `axle_sema/src/error.rs` — codes E0290 (Vec hors contexte numérique), E0293 (load/store sur tableau de taille insuffisante).
- [ ] `axle_codegen/src/hir_codegen/types.rs` — `HirType::Vec` → `BasicTypeEnum::FloatType(_).vec_type(lanes)` ou `IntType(_).vec_type(lanes)`.
- [ ] `axle_codegen/src/hir_codegen/builtins.rs` — chaque builtin → intrinsic LLVM (`llvm.fma.v8f32`, etc.).
- [ ] Test : dot product `f32x8` manuel → même résultat que scalaire, IR contient `fmuladd`/`llvm.fma.v8f32`.

### Phase 4 — Détection target — ✅ shipped

- [x] `axle_common/src/target_features.rs` — `SimdCapabilities { has_sse2_or_neon, has_avx2, has_avx512f, has_fma }` + `from_feature_string` + `max_f32_lanes()` / `supports_lane_width(N)`.
- [x] `axle_codegen::host_simd_capabilities()` interroge `TargetMachine::get_host_cpu_features()` ; CLI le pipe dans `AnalyzeOptions`.
- [x] Sema rejette `@vectorize(width: N)` quand `N > max_f32_lanes()` via `validate_vectorize_hint` (typed E0001 `vectorize_width_unsupported`).

### Critères de validation

- [ ] Phase 0 : boucle `scale` f32 sur 1M éléments ≥ 4× plus rapide qu'à O0.
- [ ] Phase 1 : `fn copy(a @noalias, b @noalias)` → IR contient `vmovups`.
- [ ] Phase 3 : dot product `f32x8` manuel ≥ 5× plus rapide que scalaire O2.

---

## CLI / tooling — flags `--emit-*`, debug info, sanitizers

Source : `AXLE_PERF_DEBUG_GUIDE.md` §1-2 + §13-15. Les APIs codegen existent (`compile_hir_to_ir_str`, `_bitcode`, `_binary`, `link_with_stdlib`) mais ne sont pas exposées au CLI utilisateur. C'est le **premier item à shipper avant tout benchmarking sérieux**.

### Flags d'émission ✅ DONE

- [x] `axle_cli` — enum `EmitKind { Binary, Llvm, Bitcode, Asm, Object, Hir, Ast }` (commit `68a04d5`).
- [x] `axle build --emit=llvm foo.axle` → `.ll` texte.
- [x] `axle build --emit=bitcode foo.axle` → `.bc`.
- [x] `axle build --emit=asm foo.axle` → `.s` (commit `68a04d5`).
- [x] `axle build --emit=object foo.axle` → `.o` / `.obj` (commit `68a04d5`).
- [x] `axle build --emit=hir foo.axle` → HIR debug dump (provisional `{:#?}`).
- [x] `axle build --emit=ast foo.axle` → AST debug dump (provisional `{:#?}`, commit `68a04d5`).

### Optimisation & debug info

- [x] `-O0` / `-O1` / `-O2` / `-O3` flags via `-O <LEVEL>` (déjà existant).
- [ ] `-g` / `--debug-info` — émettre DWARF (via `inkwell::debug_info::DebugInfoBuilder`).
- [ ] `--no-strip` — ne pas strip les symboles du binaire final.
- [x] `-v` / `--verbose` — count flag, prints per-phase timings (lex/parse/sema). Commit `dd909fa`.
- [x] `--timings` — explicit flag, same per-phase output as `-v` (commit `dd909fa`).
- [x] `--target` triple — override host triple. Commit `a9a69f1`.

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
- [x] ~~Supprimer les stubs `return null` dans `collections.axle`~~ — migrés en `throw new UnsupportedOperationException(...)` dans le commit strict-null (43e65c1) ; les `// Stub` informels sur les booléens / int retours non-throwables (e.g. `return false; // Stub`) restent jusqu'aux vraies impls.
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

- [x] **Opt E** — GEP CSE étendu aux `struct field` GEPs (read +
  lvalue write paths). La clé `GepCacheKey` gagne un bit
  `struct_field` pour ne pas collider avec les array-index entries.
  `mem/field.rs::field` / `safe_field` et `assignment/lvalue.rs::field_lvalue_ptr`
  partagent désormais la cache, donc `obj.x = obj.x + 1` n'émet
  plus qu'un seul `getelementptr`. Tuple init reste hors cache
  (chaque champ est écrit une seule fois sur une alloca fraîche).
  Gain modeste mais net sur les samples class-heavy.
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
- [x] **String literal dedup** — `lower_string_literal` consulte
  désormais le `cstring_cache` partagé : deux `HirStringId`
  distincts portant le même corps réutilisent un unique global,
  et l'intern texte se partage avec les format strings de
  `println` (les `"hello\n"` user-source collapse avec le
  `"%s\n"` auto-généré quand les bytes correspondent).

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
      4. **Polling follow-ups** (`readonly` attr blocked by
         inkwell; spawn-thunk coverage open. `may_throw`
         analysis already landed via Opt H).
      5. **Real LLVM-EH** (former Priority 1 strict path) —
         re-open when inkwell exposes MSVC SEH funclets.

      AUDIT_AXLE sprints 1-6 are all landed (25 commits on `dev`,
      see `.claude/audit/failures/axle_unfinished_audit.md` §5 for
      the residual cosmetic-only items: RENAME-8, SPLIT-4 — both
      deferred).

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
