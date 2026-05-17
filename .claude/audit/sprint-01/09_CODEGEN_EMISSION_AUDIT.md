# CODEGEN_EMISSION_AUDIT — Axle compiler (v2)

> **Closed in dev sprint** :
> - **A-11** (GEP offset 0 sur struct field) — `e393dcec`
> - **A-12** (memset zéro élidé sur struct vide) — `e393dcec`
> - **B-1** (`effective_return_type` retourne `Cow<HirType>`) — `0fe393ae`
> - **B-2** (`function_type` accepte `&[&HirType]`, plus de clone dans `declare`) — `0fe393ae`
> - **C-5** (`BlockCaches` HashMaps pré-dimensionnées) — `9ec1041a`
> - **D-6** (`RuntimeCall::build_basic` retourne `Result<BasicValueEnum>` directement) — `4f813cc1`
> - **I-2** (skip phi quand les deux bras du ternaire partagent une SSA value) — `068242ab`
>
> Les sections détaillées restent pour traçabilité.

> **Périmètre** : qualité d'émission IR par `axle_codegen` — IR redondante, patterns coûteux, caches, runtime call builder, alloc lowering, alignment, exceptions / unwind. Ne couvre PAS : metadata/attrs LLVM (cf LLVM_EMISSION_GAPS), passes HIR (cf HIR_OPTIMIZATIONS_GAPS), bugs critiques (cf BUGS).
>
> **Version 2** : audit v1 + cross-references vers BUGS / MEMORY / LLVM / HIR_OPT pour clarifier les overlap. Précisions sur les patterns critiques.

---

## 1. Résumé exécutif

### Compteurs par catégorie

| Cat. | Sujet | Items |
|------|-------|------:|
| A | IR redondante émise | 12 |
| B | Patterns coûteux algorithmiquement | 9 |
| C | Caches mal utilisés / mal design | 7 |
| D | Call builder / runtime invocation | 6 |
| E | Alloc lowering | 5 |
| F | Alignment / sizeof / offset | 3 |
| G | Exceptions / unwind | 5 |
| H | Loops | 4 |
| I | Match / control flow | 3 |
| **Total** | | **54** |

### Top-10 actions prioritaires

1. **A-2** `match_expr` `merge_alloca + store + load` au lieu de `phi` — débloque LLVM downstream
2. **A-1** `tuple_init`/`struct_init`/`array_init` alloca-memset-store-loop pattern
3. **B-3** `EmitState.bindings` HashMap → Vec<Option<_>> dense
4. **B-4** `string_concat` O(N²) — voir HIR_OPT G.12
5. **A-3** Labels `load.local.N` format! per call — string interning
6. **A-5** Multiple `ret` blocs par fonction (lié roadmap §6.4)
7. **B-1** `effective_return_type` clone HirFunction entière
8. **C-1** `emit_cleanups_above_depth` clone tout le stack
9. **D-1** RuntimeCall + post-call exception polling intégré
10. **A-4 + A-6 + A-7** No-op cast cleanup (sext/trunc/coerce)

### Cross-references avec autres audits

| CODEGEN item | Cross-ref |
|--------------|-----------|
| A-2 phi vs merge | HIR_OPT (decision pending), DRY D1 |
| A-5 multiple ret | Roadmap §6.4 |
| B-4 string_concat | HIR_OPT G.12, BUGS G-08 (analog) |
| C-2 heap_ptr_cache_fn | BUGS C-08 (similar) |
| D-1 RuntimeCall + polling | LLVM A-22 (post-call check) |
| E-3 stamp_type_id | LLVM A-24 (callees) |
| G-1 may_throw skip | BUGS D-06, SEMA I6 |

---

## 2. Catégorie A — IR redondante émise

### A-1 — `tuple_init`, `struct_init`, `array_init` : alloca → memset → store-loop → load

**Sites** :
- `aggregates/tuple.rs::lower_tuple_init`
- `mem/struct_init.rs::lower_struct_init`
- `aggregates/array/init.rs::lower_array_init`

**Pattern actuel** :
```llvm
%tmp = alloca {i32, i32, i32}, align 4
call void @llvm.memset(ptr %tmp, i8 0, i64 12, i1 false)
%g0 = getelementptr inbounds {i32, i32, i32}, ptr %tmp, i32 0, i32 0
store i32 1, ptr %g0
%g1 = getelementptr inbounds {i32, i32, i32}, ptr %tmp, i32 0, i32 1
store i32 2, ptr %g1
%g2 = getelementptr inbounds {i32, i32, i32}, ptr %tmp, i32 0, i32 2
store i32 3, ptr %g2
%result = load {i32, i32, i32}, ptr %tmp
```

**Problème** : alloca + memset + stores séquentiels + load final est 5-8 instructions là où LLVM apprécierait un `constant struct` direct.

**Optimum** :
```llvm
%result = { i32 1, i32 2, i32 3 }
```

OU si les valeurs ne sont pas const :
```llvm
%t0 = insertvalue {i32, i32, i32} undef, i32 %v0, 0
%t1 = insertvalue {i32, i32, i32} %t0, i32 %v1, 1
%result = insertvalue {i32, i32, i32} %t1, i32 %v2, 2
```

**Fix** : refactor pour utiliser `build_insert_value` séquentiellement au lieu de alloca-store-load.

**Risque** : si la struct va escape (taken by `&`), alloca est nécessaire de toute façon. Gate sur escape analysis.

---

### A-2 — `match_expr` utilise `merge_alloca + store + load` au lieu de `phi`

**Site** : `expr/match_expr.rs` autour de l'épilogue match.

**Pattern actuel** :
```llvm
arm.1:
  store i32 %v1, ptr %merge.slot
  br label %merge
arm.2:
  store i32 %v2, ptr %merge.slot
  br label %merge
merge:
  %result = load i32, ptr %merge.slot
```

**Optimum** :
```llvm
arm.1:
  br label %merge
arm.2:
  br label %merge
merge:
  %result = phi i32 [ %v1, %arm.1 ], [ %v2, %arm.2 ]
```

**Gain** : à -O0, LLVM ne fait pas mem2reg → l'alloca-store-load reste. À -O2+, mem2reg refactore mais coûte du compile-time.

**Fix** : refactor pour utiliser `build_phi` directement.

**Decision pending** : si HIR_OPT-side `phi` insertion, alors DRY D1 `MergeAlloca` builder obsolète.

---

### A-3 — Labels `load.local.N`, `f.N`, `a.N`, `idx.N` alloués via `format!` par appel

**Sites** : 20+ sites de `format!("load.local.{}", id)` dans codegen.

**Coût** : chaque format! alloue un String. À -O0, ces strings sont conservées comme noms d'instructions LLVM. À -O3, stripped mais l'allocation reste pendant le codegen.

**Fix** : utiliser `inkwell::values::*` sans noms (vide) en release, ou des labels statiques minimalistes.

```rust
// Avant
let name = format!("load.local.{}", id);
let loaded = builder.build_load(ty, ptr, &name)?;

// Après
let loaded = builder.build_load(ty, ptr, "")?;  // ou "ll" pour minimal
```

Mais : noms utiles pour debug IR. **Trade-off** : gated derrière debug flag.

---

### A-4 — `sext` / `trunc` no-op silencieux

**Site** : `expr/casts.rs::cast`

**Pattern** : `cast(value, from: i32, to: i32)` — appelle `build_int_s_extend(i32 → i32)` → no-op LLVM mais quand même émis.

**Fix** : early return si `from == to`.

---

### A-5 — Multiple `ret` blocs par fonction au lieu d'un unique epilogue

**Site** : `functions/exit.rs`, `exceptions/throw_stmt.rs`, `exceptions/unwind/*`

**Cause** : chaque return / throw émet sa propre séquence cleanup → ret. Plusieurs blocs `ret` dans la même fonction → LLVM duplique le cleanup.

**Fix** : unifier vers un `epilogue` block partagé. Chaque return / throw `br epilogue`.

**Lié** : roadmap §6.4.

---

### A-6 — `coerce_numeric` peut émettre cast no-op

Similar A-4.

---

### A-7 — `build_int_s_extend_or_bit_cast` no-op silencieux

Similar A-4. Helper qui peut émettre un no-op.

---

### A-8 — `LL_FOR_UPDATE_DEAD` block synthétique inutile au -O1+ mais émis

**Site** : `loops/range.rs` autour du for-update.

**Pattern** : un block synthétique est créé pour le for-update step, même s'il est inaccessible (e.g. après early-return dans le body).

**Fix** : skip emission si analyse statique prouve qu'il est unreachable.

---

### A-9 — `cmp_pointers` émet 2 ptrtoint même quand opérandes sont déjà int

**Site** : `expr/casts.rs::cmp_pointers`

**Pattern** :
```llvm
%p1.int = ptrtoint ptr %p1 to i64
%p2.int = ptrtoint ptr %p2 to i64
%cmp = icmp eq i64 %p1.int, %p2.int
```

Si les pointers viennent d'un cast préalable, on a un round-trip int→ptr→int inutile.

**Fix** : `icmp eq ptr %p1, %p2` direct.

---

### A-10 — `entry_alloca_init` émet alloca + store même quand value provient de l'entry param direct

**Site** : `alloc/stack.rs::build_entry_alloca`

**Pattern** : pour chaque param, alloca + store du param. Permet mutation, mais coûte 1 alloca + 1 store par param même si jamais muté.

**Fix** : si sema flag `param.is_read_only`, skip alloca, utiliser le param directement.

---

### A-11 — Multiple `build_in_bounds_gep` avec offset 0 sur le même base

**Sites** : `mem/field.rs`, `mem/index.rs`

**Pattern** : GEP offset 0 = passthrough but still emits an instruction.

**Fix** : skip émission si offset == 0.

---

### A-12 — `memset` size 0 émis pour structs vides

**Site** : `alloc/heap.rs`

**Pattern** : si struct vide (zero fields), `memset(ptr, 0, 0)` émis quand même.

**Fix** : skip si size == 0.

---

## 3. Catégorie B — Patterns coûteux algorithmiquement

### B-1 — `effective_return_type` clone la `HirFunction` entière

**Site** : helpers dans `functions/declare.rs`.

**Fix** : retourner `&HirType` au lieu de `HirType` clone.

---

### B-2 — `param_types: Vec<HirType>` recloné dans `declare::declare`

**Fix** : passer par slice `&[HirType]` ou itérer directement.

---

### B-3 — `EmitState.bindings.{locals,params,heap_buf_sizes,local_slot_classes}` : HashMap<u32, _> dense

**Sites** : `ctx/emit_state.rs`

**Cause** : `LocalId.0` et `ParamId.0` sont denses et monotones. Mais représentés en `HashMap<u32, T>` → lookup O(1) avec hash but pas optimal.

**Fix** : `Vec<Option<T>>` où l'index = id. Lookup O(1) sans hash.

**Risque** : modification d'API interne. Beaucoup de call sites.

---

### B-4 — `string_concat` O(N²) en chaîne LLVM-IR + runtime calls

**Cause** : `a + b + c + d` lower en `concat(concat(concat(a,b),c),d)` → 3 runtime calls + 3 buffers.

**Fix** : lower en 1 call `__axle_stdlib_io___string_concat_n([a,b,c,d], 4)` qui pré-compute la length totale et alloue 1×.

**Cross-ref** : HIR_OPT G.12.

---

### B-5 — `lower_args` re-lower args en `Vec<...>` à chaque call

**Site** : `expr/calls.rs::lower_call`

**Fix** : itérer sans collect.

---

### B-6 — `AbiResolver::new` créé par appel + `resolve_internal/runtime` alloue String

**Cause** : `AbiResolver::new(&meta)` à chaque emission de runtime call → re-build hashmap.

**Fix** : stocker `AbiResolver` dans `ProgramCodegen` au top-level, réutiliser.

---

### B-7 — `meta.clone()` dans `compile_hir_to_module_with_meta`

**Fix** : `Arc<StdlibMeta>` ou borrow.

---

### B-8 — `format!("T.{}")` dans `decl_types` pour chaque struct

Similar A-3.

---

### B-9 — `current_cleanup_depth` recompte la somme à chaque appel

**Fix** : cache derived value sur push/pop.

---

## 4. Catégorie C — Caches

### C-1 — `emit_cleanups_above_depth` clone tout le cleanup_stack

**Fix** : itérer par slice, pas clone.

---

### C-2 — `heap_ptr_cache_fn` jamais clear quand fn change

**Cause** : cache scope = fn, mais reset n'est pas appelé à entry de nouvelle fn → fuite cross-fn.

**Fix** : `enter_fn_scope()` reset le cache.

---

### C-3 — `cstring_cache` use `String` keys, alloue pour insertion

**Fix** : `Cow<'static, str>` ou intern via Arc.

---

### C-4 — `block_caches.rs` n'invalide pas l'arith_cache à toute alias-leaking call

**Cause** : cache d'expressions arithmétiques peut devenir stale après un call qui mute mémoire.

**Fix** : invalidation conservative (clear cache à chaque call non-pure).

---

### C-5 — `gep_cache` non capacity-pinned

**Fix** : `HashMap::with_capacity(...)` à l'init pour éviter rehash.

---

### C-6 — Pas de cache pour `mcg.type_mapper.map(&p.ty)` si même type appelé en boucle

**Fix** : cache lookup par TypeId.

---

### C-7 — `cstring_cache` interact mal avec `string_globals`

**Cause** : deux caches qui peuvent diverger.

**Fix** : unifier en un seul.

---

## 5. Catégorie D — Call builder / runtime invocation

### D-1 — `RuntimeCall` ne gère pas l'appel post-check exception polling

**Cause** : un call à un runtime fn `may_throw=true` nécessite un poll `axle_has_exception` après. Aujourd'hui géré séparément (`post_call_check.rs`). Décentralisé.

**Fix** : `RuntimeCall::build_with_polling(...)` qui émet le poll après le call.

---

### D-2 — `RuntimeCall::arg_int` accepte `IntValue` mais pas float ou struct

**Fix** : étendre à `arg_value(BasicValueEnum)`.

---

### D-3 — `declare_runtime_fn` appelé par `RuntimeCall::build` pour chaque call

**Cause** : un fn runtime utilisée 1000x → 1000 lookups dans la decl table.

**Fix** : cache résultat de declare per-fn-symbol.

---

### D-4 — Sites bypass `RuntimeCall` au lieu de l'utiliser

**Sites** : ~6 sites de `build_call` direct sur runtime functions.

**Fix** : migrer pour cohérence.

---

### D-5 — `arg_int` widening implicite manquant

Si on passe un i32 où le runtime attend i64, build_call peut échouer silencieusement.

**Fix** : widen explicitement.

---

### D-6 — `RuntimeCall::build` retourne `Option<BasicValueEnum>` — convertion en `Result<...>` manuelle partout

**Fix** : retourner `Result<Option<...>>` directement.

---

## 6. Catégorie E — Alloc lowering

### E-1 — `struct_init` n'utilise pas `ctor_inits_all`-equivalent

**Cause** : pour `new Foo(a, b)`, codegen check `ctor_inits_all` pour skipper memset. Mais pour `Foo { a, b }` literal init, pas d'équivalent.

**Fix** : sema flag `struct_init_inits_all: bool` sur StructInit HIR node.

---

### E-2 — `is_stdlib_handle` checked à chaque alloc

**Fix** : cache le résultat par TypeId.

---

### E-3 — `stamp_type_id` toujours émis pour les classes même si pas dispatchées dynamiquement

**Cause** : RTTI tag (`__type_id` field) écrit même pour classes qui ne sont jamais down-castées.

**Fix** : sema flag `class.has_dynamic_dispatch: bool`. Si false, skip stamping.

**Cross-ref** : LLVM A-24 (!callees).

---

### E-4 — `malloc_array` guard `count <= 0` jamais opt-in

**Cause** : guard runtime check `count <= 0` toujours émis. Si bounds prouvent count > 0, peut être skipped.

**Fix** : gate sur `bounds[count]`.

---

### E-5 — `free_stmt` n'invalide pas `heap_ptr_cache_fn`

**Cause** : free invalide le pointer mais le cache (qui suit ce pointer) reste live → potentiel UAF.

**Fix** : invalider l'entrée du cache pour ce pointer.

---

## 7. Catégorie F — Alignment / sizeof / offset

### F-1 — `decl_types` recalcule la layout par appel

**Fix** : cache StructLayout par TypeId.

---

### F-2 — `struct_size_i64` recalculé à chaque alloc

**Fix** : cache.

---

### F-3 — Field offset par GEP non caché à l'échelle module

**Fix** : `field_offset_cache: HashMap<(TypeId, FieldIdx), u64>`.

---

## 8. Catégorie G — Exceptions / unwind

### G-1 — `emit_post_call_unwind_check` skipped via `may_throw` mais branch toujours émis pour `Constructor`

**Cause** : Constructor calls sont treated as can-throw même si user ctor est nothrow.

**Fix** : sema-side : track may_throw per ctor.

**Cross-ref** : BUGS D-06, SEMA I6.

---

### G-2 — `cleanup_stack` clone par throw site

**Fix** : référencier au lieu de cloner.

---

### G-3 — `exception_dispatch_chain` re-émis par catch

**Cause** : si plusieurs throw dans la même try { }, chaque produit son dispatch chain.

**Fix** : émettre une seule dispatch chain partagée.

---

### G-4 — `unhandled_exception_call` toujours marqué avec span de la fn entière

**Fix** : utiliser le span du throw site.

---

### G-5 — `axle_has_exception` poll émis même pour `Constructor` const

Si const-evaluable, pas besoin de poll.

---

## 9. Catégorie H — Loops

### H-1 — `for-of-range` ne reconnaît pas `0..len` comme cas optimal

**Cause** : émet la même séquence pour `0..N` const et `lo..hi` dynamique.

**Fix** : peephole codegen.

---

### H-2 — `loop_var` toujours alloca-backed

**Fix** : si jamais muté hors du loop body, peut être SSA.

---

### H-3 — `while true { break }` génère deux BB

**Fix** : peephole — collapse en BB unique.

---

### H-4 — `continue` dans for-of-range crée BB redundant

**Fix** : merger avec latch.

---

## 10. Catégorie I — Match / control flow

### I-1 — `match` arms avec bodies vides émettent BB inutile

---

### I-2 — `Ternary(c, x, x)` émis comme branch+merge même si arms identiques

**Fix** : sema-side peephole HIR_OPT A.17.

---

### I-3 — `if-else` chain longue émis comme nested br

**Fix** : sema convertit en switch (HIR_OPT A.23).

---

## 11. Plan d'exécution

### Phase 1 — Wins faciles, zéro dep sema (~3-4 jours)

1. A-4, A-6, A-7 — No-op cast cleanup (0.5 j)
2. A-11, A-12 — GEP/memset zero offset/size skip (0.5 j)
3. A-3 — Labels minimalistes en release (1 j)
4. B-1, B-2 — Eliminate HirFunction clones (1 j)
5. C-1, C-2, C-5 — Cache fixes (1 j)

### Phase 2 — Refactors mid-effort (~5-7 jours)

1. A-1 — `tuple/struct/array_init` insertvalue refactor (2 j)
2. A-2 — match phi (decision pending, 2 j)
3. B-3 — EmitState HashMap → Vec (2 j)
4. D-1 — RuntimeCall + polling unified (1.5 j)

### Phase 3 — Cross-pass dependencies (sema-side prérequis)

1. E-1 — struct_init inits_all flag (sema dep)
2. E-3 — has_dynamic_dispatch flag (sema dep, lié devirt)
3. E-4 — malloc_array count guard skip (sema bounds dep)
4. G-1 — Constructor may_throw refine (sema dep, lié SEMA I6)

### Phase 4 — Larger refactors

1. A-5 — Unified epilogue per fn (roadmap §6.4)
2. B-4 — string_concat O(N²) → variadic (lié HIR_OPT G.12)

---

## 12. Annexes

### A. Comptage final

| Phase | Items | Effort |
|-------|------:|--------|
| Phase 1 | ~12 | 3-4 j |
| Phase 2 | ~10 | 5-7 j |
| Phase 3 | ~8 | gated sur sema |
| Phase 4 | ~5 | 1-2 sem |
| **Total** | **~54 items** | **~3-4 semaines** |

### B. Cross-references

| Item CODEGEN | Cross-ref |
|--------------|-----------|
| A-2 phi vs merge | HIR_OPT decision, DRY D1 |
| A-5 multiple ret | Roadmap §6.4 |
| B-4 string_concat | HIR_OPT G.12 |
| C-2 heap_ptr_cache | BUGS C-08 analog |
| D-1 RuntimeCall + polling | LLVM A-22 |
| E-3 stamp_type_id | LLVM A-24 |
| G-1 may_throw skip | BUGS D-06, SEMA I6 |
| H-2 loop_var alloca | HIR_OPT C.3 (slot_class) |

### C. Items rejetés / non-finding

- A-9 `cmp_pointers` deux ptrtoint : valide aujourd'hui si on prend en compte les invariants de types. À garder pour correctness.
- C-6 type_mapper cache : marginal gain, non prio.

### D. Métriques avant/après par fix

| Fix | Métrique | Avant | Cible |
|-----|----------|------:|------:|
| A-2 phi | LOC IR par match | ~12 | ~5 |
| A-3 labels | String alloc per fn codegen | ~50 | ~5 |
| B-3 EmitState | Lookup ns | ~30 | ~5 |
| B-4 string_concat | Runtime calls par "a+b+c" | 2 | 1 |
| C-2 cache | UAF false positive | possible | 0 |
| D-1 RuntimeCall | Source LOC par runtime call | ~8 | ~4 |

---

## 13. Annexe — Codegen patterns coûteux additionnels (ex-`AXLE_AUDIT_OPTIMISATION_COMPLET.md` §3.5)

### 3.5.2 — Arith cache trop limité (intra-BB)
**Statut** : reconnu dans la doc. À étendre cross-BB. Cf. C-4 plus haut.

### 3.5.4 — `lower_args` recalcule des args partagés
**Sévérité** : 🟢 mineur. **Problème** : `f(x.foo, x.foo)` charge `x.foo` 2 fois. Le `local_load_cache` couvre certains cas mais pas les fields.

### 3.5.5 — Constructor calls : ctor + zero-init redondants
Le codegen zéroise puis ctor écrit. Si le ctor écrit tous les fields, le zero-init est dead. Détectable via `ctor_initializes_all_fields` (déjà existant) — bien utilisé ? À auditer. Cf. E-1.

### 3.5.6 — Extra casts unnecessaires (`coerce_numeric`)
**Sévérité** : 🟢 mineur. **Problème** : `coerce_numeric` peut émettre `sext/trunc` même quand src_ty == dst_ty si on n'attrape pas le cas tôt. Cf. A-4, A-6, A-7. À vérifier.

**Statut audit V5** : `coerce_numeric` carry une responsabilité algorithmique (lit HIR types) qui devrait être supprimée — sema doit insérer un `HirExprKind::Cast` explicite et codegen retranscrire. Si la coerce dans `assign`/`compound` se fait contre un type différent, c'est sema qui a raté le cast. Instrumenter avec `assert_eq!(value.ty, target_ty, "expected explicit Cast")` pour identifier les chemins fautifs.

### 3.5.7 — `defer` flush émet des copies redondantes
Pas vérifié à fond — à auditer.

### 3.5.8 — `try_catch` génère trop d'allocas
Voir `try_layout.rs`.

### 3.5.9 — `match` génère des allocas par arm
Voir `match_expr.rs`. Cf. A-2 (utiliser phi au lieu de merge_alloca+store+load).

### 3.5.10 — Spawn thunks sont massifs
Voir `concurrency/thunk.rs` (304 LOC). Probablement un chantier dédié.

### 3.5.11 — Overuse de `i64` pour les sizes
Sur target 32-bit, `i64` size est sub-optimal. ABI agnostic ?

### 3.5.12 — Polling exception state via load + branch (vs setjmp)
Trade-off explicit dans la doc. OK (décision architecturale validée).

### Synthèse §3.5

| # | Item | Catégorie | Sévérité | Gain estimé |
|---|------|-----------|----------|-------------|
| 3.5.2 | Arith cache cross-BB | Codegen | 🟡 | 1–2% (compile-time) |
| 3.5.4 | Field load shared | Codegen | 🟢 | 0.5–1% |
| 3.5.5 | Ctor + zero-init redondant | Codegen | 🟢 | 0.5–1% |
| 3.5.6 | Casts unnecessaires | Codegen | 🟢 | 0.5% |
| 3.5.7 | Defer flush copies | Codegen | 🟢 | 0.5% |
| 3.5.8 | try_catch allocas | Codegen | 🟢 | 0.5–1% |
| 3.5.9 | match arm allocas | Codegen | 🟢 | 0.5–1% |
| 3.5.10 | Spawn thunks size | Codegen | 🟡 | 1–2% (size) |
| 3.5.11 | i64 sizes 32-bit ABI | Codegen | 🟢 | (ABI 32-bit only) |
| 3.5.12 | Polling vs setjmp | Codegen | 🟢 | (trade-off explicit) |
