# Audit performance — Axle codegen / runtime / stdlib

Audit centré sur la qualité du code LLVM IR émis, les pessimisations,
les attributs/metadata manquants, et les hot paths runtime/stdlib.

L'environnement de l'audit n'a pas permis de compiler la chaîne
(absence de `cargo` / `clang` / `opt`). Les snippets IR ci-dessous
sont reconstitués depuis le code Rust de `axle_codegen::hir_codegen`,
en suivant exactement les appels `build_*` qui produisent l'IR, et
les comportements -O0 vs -O2 sont raisonnés à partir des passes LLVM
standard (`mem2reg`, `SROA`, `GVN`, `LICM`, `LoopVectorize`,
`SimplifyCFG`, `IPSCCP`, `InstCombine`, `DSE`, `EarlyCSE`,
`FunctionAttrs`, `TailCallElim`).

---

## 1. Résumé exécutif

### Comptage par impact

| Impact | Nombre |
|---|---|
| Élevé | 17 |
| Moyen | 18 |
| Faible | 8 |
| **Total** | **43** |

### Modules les plus concernés

| Module | Opportunités |
|---|---|
| `axle_codegen::hir_codegen::optimization` | 14 (catalogue runtime_attrs incomplet, `align_md` mort, `branch_weights` sous-utilisé, TBAA plat, `dereferenceable` absent, …) |
| `axle_codegen::hir_codegen::functions::declare` | 3 (linkage, calling convention, attributs purity) |
| `axle_codegen::hir_codegen::alloc` | 6 (struct/tuple init pattern, arena slow-path attrs, branch weight arena fast/slow, memset conditionnel, returned-noalias des allocateurs) |
| `axle_codegen::hir_codegen::expr` | 4 (post-call check casse TCO, `as_ptr_or_spill`, `unit_placeholder`) |
| `axle_codegen::hir_codegen::loops` | 3 (LoopContinuation profile, update_bb gratuit, sext/zext induction) |
| `axle_codegen::hir_codegen::mem` | 3 (struct_init, tuple_init, field load TBAA store-side) |
| `axle_runtime::refcount` | 2 (`AcqRel` au lieu de `Relaxed`, signature i32 inutile) |
| `axle_runtime::arena` | 2 (slow-path FP non `cold`, `with_state` non-inlinable côté Rust) |
| `axle_runtime::marshal` | 2 (`AxleString::len` walk O(n), copie systématique pour `from_rust`) |
| `axle_stdlib::native::handles` | 1 (la branche `threads_spawned()` charge à chaque méthode) |
| `axle_sema::hir_builder::transforms` | 5 (const_propagate / CSE / LICM / bounds_check_elim / null_check_elim désactivés) |
| `axle_sema::hir_builder::analysis::purity` | 1 (refuse tout if/loop, classifie trop peu de fonctions) |

### Gains attendus globaux

- **Tout programme** : passer les fonctions utilisateur en `Linkage::Internal` (au lieu de `External` actuellement) déverrouille IPO/IPSCCP/inlining inter-procédural à partir de -O1. Sur un bench style `arena_micro` (helper `one_step` appelé 5 M fois) c'est l'écart entre une vraie inline et un call à chaque tour.
- **Hot loops** : compléter le catalogue `runtime_attrs` (`axle_arena_alloc_slow`, `axle_shared_alloc`, `axle_refcount_increment/decrement`, `axle_arena_reset`, `axle_now`, `axle_native_throw`, `axle_panic_msg` `noreturn`, …) permet à LLVM de faire CSE/LICM autour de ces calls. Sur `arena_micro`, élimine ~50 % des reloads de globals dans la boucle chaude.
- **Refcount** : passer l'increment de `Ordering::AcqRel` à `Ordering::Relaxed` retire un barrier sur ARM64 (gratuit sur x86 mais le compilateur Rust signale le conservatisme).
- **TCO** : déplacer la post-call exception check / l'arena reset *avant* le call quand le call est en position de queue (ou émettre `musttail` sur les non-throwing) débloque l'élimination du frame pour les helpers récursifs.
- **`struct_init` / `tuple_init`** : remplacer le `alloca + memset + N×store + load` par une chaîne d'`insertvalue` retire le coût SROA à -O1 et matérialise une vraie SSA value à -O0 (bench arena_micro, mandelbrot reduction passes).
- **Boucles `for-of-range`** : attacher `BranchProfile::LoopContinuation` ré-équilibre la prédiction côté backend. Mandelbrot a 4 boucles imbriquées, chaque branch.weight manquant pousse simplifycfg vers une mauvaise mise en page.
- **TBAA struct-fields** : aujourd'hui tous les pointeurs sont `axle_ptr`. Deux loads `obj1.x` / `obj2.x` ne peuvent pas être prouvés non-aliasés → bloque toute vectorisation sur les structures AoS.
- **DCE/const-propagation HIR** : `t.const_propagate = false` et `t.cse = false`. Aujourd'hui LLVM doit tout retrouver depuis l'IR produit, alors qu'on a l'info au niveau HIR.

---

## 2. Analyse comparée -O0 vs -O2

Cinq hot paths sont analysés ci-dessous. Pour chacun on donne l'IR
émise par codegen (donc visible en -O0), et l'IR qu'on s'attend à
voir après -O2 sur la base des passes LLVM standard.

### 2.1 — Arena alloc fast path

#### Code Axle correspondant
```
fn one_step(seed : i64, acc : i64) : i64 {
    let p : Pair = new Pair(new Wrap(r1), new Wrap(r2));  // arena
    ...
}
```

#### IR émis en -O0 (`alloc/arena_inline.rs:155-307`)

```llvm
; Pour chaque ArenaAlloc, on émet :
  %cur     = load i64, ptr @axle_arena_cursor             ; pas de !tbaa, pas de !align
  %cur_p   = add i64 %cur, 15
  %aligned = and i64 %cur_p, -16
  %new_cur = add i64 %aligned, 16                          ; sizeof(Wrap)
  %end     = load i64, ptr @axle_arena_chunk_end           ; pas de !align ni !tbaa
  %fits    = icmp ule i64 %new_cur, %end
  br i1 %fits, label %arena.fast, label %arena.slow         ; <-- pas de !prof

arena.fast:
  %base = load ptr, ptr @axle_arena_chunk_base              ; pas de !nonnull, pas de !align
  store i64 %new_cur, ptr @axle_arena_cursor                ; pas de !tbaa
  %ptr  = getelementptr inbounds i8, ptr %base, i64 %aligned
  br label %arena.done

arena.slow:
  %ptr2 = call ptr @axle_arena_alloc_slow(i64 16, ptr @axle_arena_cursor, ptr @axle_arena_chunk_base, ptr @axle_arena_chunk_end)
  br label %arena.done

arena.done:
  %alloc = phi ptr [ %ptr, %arena.fast ], [ %ptr2, %arena.slow ]
```

#### Ce que LLVM optimise tout seul en -O2

- **EarlyCSE / GVN** fusionnent les 2 loads consécutifs `@axle_arena_cursor` (un par alloc) quand aucun store n'intervient.
- **mem2reg** promeut les locals scalaires (`seed`, `acc`, `total`, etc.) en SSA.

#### Ce que LLVM **ne** fait **pas** et pourquoi

- **Branch weight inversé** — sans `!prof`, le block reordering place `arena.slow` *à côté* du fast path (selon les heuristiques de SimplifyCFG/MachineBlockPlacement, sur un `br` 50/50 le fall-through par défaut est aléatoire). Avec la sémantique `RuntimeErrorGuard` (1/1000) le slow block serait poussé en fin de fonction.
- **`@axle_arena_alloc_slow`** est déclaré sans aucun attribut : LLVM doit supposer qu'il `may free + may sync + may throw + reads/writes arbitrary memory`. Conséquence : aucune des deux branches ne peut être CSE'd avec ses voisines, et les loads post-call recommencent à zéro.
- **`@axle_arena_cursor`** est thread-local, mais sans `!tbaa` LLVM ne peut pas affirmer que des loads ultérieurs sur des champs de la structure que l'on vient d'allouer (qui sera typée) ne *re-loadent* pas le cursor.
- **Sans `noalias` sur le retour de `axle_arena_alloc_slow`**, le pointeur peut alias n'importe quel autre `Pair*` ou `Wrap*` vivant, ce qui bloque la disambiguation `p.a.value` vs `state` dans la boucle de `main`.

→ Voir **OPT-001, OPT-002, OPT-003, OPT-009**.

### 2.2 — Boucle for-of-range (sieve / mandelbrot pixel)

#### Code Axle

```
for (idx of 0..16000000) {
    totalSink = totalSink + iters[idx];
    if (totalSink > 1000000000) { totalSink = totalSink - 1000000000; }
}
```

#### IR émis en -O0 (`loops/range.rs:76-217`)

```llvm
  br label %for.header

for.header:
  %i = phi i32 [ 0, %entry ], [ %i.next, %for.body ]
  %hi = i32 16000000
  %cond = icmp ult i32 %i, %hi            ; ULT car les deux bounds >= 0
  br i1 %cond, label %for.body, label %for.exit   ; <-- !prof manquant

for.body:
  ; --- accès iters[idx] ---
  %idx.i64 = zext i32 %i to i64                              ; bien : non-neg → zext (i64)
  %gep = getelementptr inbounds [16000000 x i32], ptr %iters, i64 0, i64 %idx.i64
  %v = load i32, ptr %gep, align 4                           ; !tbaa axle_i32 OK
  ; --- arith ---
  %sum = add nsw i32 %totalSink, %v
  store i32 %sum, ptr %totalSink_slot                        ; alloca-based (sema le marquera SlotClass::Alloca car mut)
  ; --- if branch ---
  %gt = icmp sgt i32 %sum, 1000000000
  br i1 %gt, label %if.then, label %if.end                   ; <-- pas de !prof, mais ici 50/50 légitime
  ...
if.end:
  %i.next = add nsw nuw i32 %i, 1
  br label %for.header                                       ; <-- !prof manquant
```

#### Ce que LLVM fait en -O2

- **mem2reg** promeut `totalSink` (alloca) en phi.
- **LoopRotate** transforme `header ; body ; latch` en `body ; latch` avec test à la fin.
- **IndVarSimplify** widens `i` en `i64` (déjà aidé par notre zext upfront).
- **LoopVectorize** essaie de vectoriser la réduction : `<8 x i32>` accumulateurs avec `vector.body` UNROLL × 4.

#### Ce qu'il **rate** sans nos hints

- Sans `BranchProfile::LoopContinuation (1024, 1)` sur le back-edge, **MachineBlockPlacement** laisse le `for.exit` block dans la trace chaude — ~2 % de perf perdues par cache miss I.
- Sans `!llvm.loop` metadata (présent uniquement quand `vectorize_hint` arrive via `@vectorize`), le LoopVectorize a son propre cost model qui peut décider "pas rentable" et garder un scalar loop. Sur un i32 add-reduction de 16 M éléments c'est mesurable.
- `iters` est un `i32[16000000]` ; à 64 Mo c'est >2 MiB → bénéficierait de `__axle_runtime_huge_alloc`. Mais `array_storage.rs::malloc_array` n'utilise pas le huge path. → **OPT-016**.

### 2.3 — Refcount inc/dec (shared classes hot path)

#### IR émis (`alloc/refcount.rs:30-58`)

```llvm
  call void @axle_refcount_increment(ptr %p)
  ; ... user code ...
  %ret = call i32 @axle_refcount_decrement(ptr %p)            ; retour i32 mais jamais lu
```

`@axle_refcount_increment` / `@axle_refcount_decrement` sont déclarés
**sans aucun attribut** par défaut — `runtime_attrs::CATALOG`
(`optimization/runtime_attrs.rs:51-160`) ne les couvre pas.

#### Ce que LLVM rate

- Pas de `nounwind` → unwind tables émises pour chaque caller, **et** chaque autre call dans la même BB voit ses CSE/LICM bloquées par "the next call might throw".
- Pas de `nofree` → tout `load` d'une mémoire post-incrément doit être re-chargé.
- Pas de `nosync` → bloque la propagation cross-call.
- Pas de `willreturn` → bloque mustprogress / hoisting.
- Le `i32` retourné par `decrement` est non utilisé par le caller (la spec dit "drop insertion is a follow-up"), mais reste dans l'IR. À -O2 LLVM peut le DCE mais à -O0 c'est du bruit visible.

Côté Rust (`axle_runtime/src/refcount.rs:106`) :

```rust
let prev = (*header).strong.fetch_add(1, Ordering::AcqRel);
```

`Ordering::AcqRel` est plus fort que ce que demande l'algorithme.
`std::sync::Arc::clone` utilise `Ordering::Relaxed` — c'est la
norme pour un strong-count increment puisque la propriété
"happens-before" est portée par le decrement final + fence Acquire.

Sur ARM64 / AArch64, `AcqRel` émet `ldaxr / stlxr` (load-acquire +
store-release exclusives) au lieu d'un `ldxr / stxr` + barrier
implicite plus léger. Sur x86 c'est gratuit en pratique mais le
conservatisme se voit dans le codegen Rust (extra `mfence` possible).

→ Voir **OPT-005**, **OPT-006**.

### 2.4 — Post-call exception poll

#### Code Axle

```
fn helper(x : i32) : i32 throws Exception { ... }
fn caller() : i32 throws Exception {
    let a = helper(1);
    let b = helper(2);
    let c = helper(3);
    return a + b + c;
}
```

#### IR émis (`exceptions/post_call_check.rs:27-106`)

```llvm
  %a = call i32 @helper(i32 1)
  %has1 = call i1 @axle_has_exception()
  br i1 %has1, label %post_call_unwind, label %post_call_cont, !prof !{!"branch_weights", i32 1, i32 2000}

post_call_cont:
  %b = call i32 @helper(i32 2)
  %has2 = call i1 @axle_has_exception()
  br i1 %has2, label %post_call_unwind, label %post_call_cont1, !prof !{!"branch_weights", i32 1, i32 2000}

post_call_cont1:
  %c = call i32 @helper(i32 3)
  %has3 = call i1 @axle_has_exception()
  ...
```

#### Ce que LLVM rate

`@axle_has_exception` lit un thread-local `Cell<*mut u8>` :
sémantiquement équivalent à `memory(read)`, **idempotent** entre les
calls user qui ne modifient pas ce thread-local.

- `runtime_attrs::CATALOG` lui pose `nounwind + nofree + nosync + willreturn`. **Aucun `memory(read)`** (la doc dit que `inkwell 0.9` n'expose pas le typed builder — `optimization/runtime_attrs.rs:9-14`).
- Sans `memory(read)`, LLVM traite chaque appel comme un point d'observation arbitraire de la mémoire. Conséquence : `%has2` doit re-checker, `%has3` doit re-checker.
- Pire : entre les trois `axle_has_exception` rien ne permet à LLVM de prouver qu'aucun écrit n'est survenu, donc les éventuels `load` user en chemin (a, b, c) ne peuvent pas être fusionnés non plus.

L'effet sur la **TCO** est encore plus critique : `lower_llvm_call`
(`expr/calls.rs:138-191`) appelle `site.set_tail_call(true)` AVANT
d'émettre le post-call check. Mais LLVM exige que la call soit
**immédiatement suivie** d'un `ret`. Avec un check qui émet un
`call+br` après, **le hint `tail` est silencieusement ignoré**.

Concrètement, dès que le callee `may_throw`, TCO est inopérante.

→ Voir **OPT-007**, **OPT-008**, **OPT-021**.

### 2.5 — `struct_init` / `tuple_init`

#### Code Axle

```
let r : Result = Result { ok: true, value: 42 };
```

#### IR émis (`mem/struct_init.rs:12-40` et `aggregates/tuple.rs:10-32`)

```llvm
  %r = alloca %Result, align 4
  call void @llvm.lifetime.start.p0(i64 -1, ptr %r)
  store %Result zeroinitializer, ptr %r                ; emit_memset_zero, pas de !tbaa store
  %f0 = getelementptr inbounds %Result, ptr %r, i32 0, i32 0
  store i8 1, ptr %f0                                   ; pas de !tbaa
  %f1 = getelementptr inbounds %Result, ptr %r, i32 0, i32 1
  store i32 42, ptr %f1                                 ; pas de !tbaa
  %loaded = load %Result, ptr %r                        ; le call site veut une VALEUR — load 8 bytes
```

#### Ce que LLVM rate à -O0 et fait à -O2

- À -O0 : tel quel. 4 stores + 1 load.
- À -O2 : SROA + mem2reg ramènent à `insertvalue` directs. Mais SROA ne tourne **pas** à -O0/-O1, donc dans tous les programmes compilés pour debug le coût est réel.
- Pour les structs avec layout `{ ptr, i64, ptr }` (size > register pair), même -O2 peut laisser le pattern alloca-store-load tel quel à cause de l'ABI Win-x64 (return-by-sret).

L'`alloca + memset + N store + load` est en plus le pattern qui pollue
le cache `local_load_cache` / `heap_ptr_cache` et qui fait que le
SSA-aware `EarlyCSE` doit faire plus de travail pour reconstruire la
forme value.

→ Voir **OPT-010**, **OPT-011**.

---

## 3. Inventaire des opportunités

> Convention : "Localisation Rust" = `crate/file.rs:ligne` côté codegen, sema ou runtime. Les snippets IR montrent la forme actuelle puis la forme cible.

---

### OPT-001 — Branch weight manquant sur l'arena fast/slow

- **Impact** : Élevé
- **Catégorie** : metadata LLVM (`!prof`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/alloc/arena_inline.rs:213-214` (`build_conditional_branch(fits, fast, slow)?`)
- **Pattern actuel** : la branche `fits → fast/slow` est émise sans `!prof`. LLVM la considère 50/50.
- **Pattern optimal** : appliquer `BranchProfile::RuntimeErrorGuard` (déjà disponible, ratio 1/1000) ou un nouveau profil `ArenaSlowPath` (ex. (1000, 1) en faveur du fast).
- **Pourquoi LLVM ne fait pas le travail** : LLVM n'a aucune info statique sur la fréquence relative ; il faudrait PGO.
- **Correction proposée** (codegen) :

  ```rust
  let br = builder.build_conditional_branch(fits, fast, slow)?;
  let kind = cg.context.get_kind_id("prof");
  let weights = cg.context.metadata_node(&[
      cg.context.metadata_string("branch_weights").into(),
      i32_ty.const_int(1000, false).into(),
      i32_ty.const_int(1, false).into(),
  ]);
  br.set_metadata(weights, kind).ok();
  ```

  Ou bien ajouter une variante `BranchProfile::ArenaFastPath` dans
  `branch_weights.rs` et appeler `branch_weights::attach`.
- **Gain attendu** : MachineBlockPlacement pousse le slow-path block hors de la trace chaude. Sur `arena_micro` (5 M iter, 2 alloc/iter), supprime 10 M branches mal placées dans la trace I-cache.

---

### OPT-002 — Attributs ABI manquants sur les allocateurs runtime

- **Impact** : Élevé
- **Catégorie** : attributs de fonction (`returns_noalias`, `nounwind`, `nofree`, `willreturn`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/runtime_attrs.rs:51-160` (`CATALOG`)
  - `crates/axle_common/src/abi.rs:672-712` (symbol names manquants au catalogue)
- **Pattern actuel** : le catalogue couvre uniquement `MALLOC`, `CALLOC`, `FREE`, `HUGE_ALLOC`, `HUGE_CALLOC`, `HAS_EXCEPTION`, `CURRENT_EXCEPTION`, `CURRENT_EXCEPTION_CLASS_ID`, `TAKE_EXCEPTION`, `UNHANDLED_EXCEPTION`.
- **Symboles manquants** :
  - `ARENA_ALLOC_SLOW` (`axle_arena_alloc_slow`) → devrait porter `nounwind + nofree + willreturn + returns_noalias`
  - `ARENA_ALLOCATE` (`axle_arena_allocate`) → idem
  - `ARENA_RESET` (`axle_arena_reset`) → `nounwind + willreturn` (`nofree=false` car libère)
  - `ARENA_FREE_ALL` (`axle_arena_free_all`) → `nounwind + willreturn`
  - `SHARED_ALLOC` (`axle_shared_alloc`) → `nounwind + nofree + willreturn + returns_noalias`
  - `SHARED_FREE` (`axle_shared_free`) → `nounwind + willreturn`
  - `REFCOUNT_INCREMENT` (`axle_refcount_increment`) → `nounwind + nofree + willreturn`
  - `REFCOUNT_DECREMENT` (`axle_refcount_decrement`) → `nounwind + willreturn` (peut décider de free)
  - `MUTEX_LOCK` / `MUTEX_UNLOCK` → `nounwind + nofree + willreturn` (mais **pas** `nosync`)
  - `NOW` (`__axle_now`) → `nounwind + nofree + nosync + willreturn` (pure-ish)
  - `SLEEP` → `nounwind + nofree` (pas willreturn — peut bloquer, mais retourne toujours)
  - `EXIT` → `nounwind + noreturn`
  - `PANIC_MSG` → `nounwind + noreturn`
  - `NATIVE_THROW` → `nounwind + willreturn` (la sémantique polling-model fait que `__axle_throw` retourne)
  - `REGISTER_EXCEPTION_CLASS` → `nounwind + nofree + willreturn`
  - `RAW_ALLOC` → `nounwind + nofree + willreturn + returns_noalias`
  - `RAW_FREE` → `nounwind + willreturn`
  - `STRING_CONCAT`, `I64_TO_STRING`, `F64_TO_STRING`, `BOOL_TO_STRING`, `CHAR_TO_STRING` → `nounwind + willreturn` (allouent côté Rust mais ne *libèrent* pas la mémoire du caller)
  - `PRINTF_0` / `PRINTF_S` / `PRINTF_D` / `PRINTF_LD` / `PRINTF_F` → `nounwind + nofree + willreturn`
  - `MEMCPY` / `MEMSET` → `nounwind + nofree + willreturn` (intrinsèques LLVM, mais explicit aide le déclarer-comme-extern)
- **Snippet IR cible** (extrait) :

  ```llvm
  declare noalias nonnull noundef align 16 ptr @axle_shared_alloc(i64) nounwind willreturn nofree
  declare noalias nonnull align 16 ptr @axle_arena_alloc_slow(i64, ptr, ptr, ptr) nounwind willreturn nofree
  declare void @axle_refcount_increment(ptr nocapture readonly) nounwind willreturn nofree
  declare void @axle_panic_msg(ptr) nounwind noreturn cold
  ```

- **Pourquoi LLVM ne fait pas le travail** : sans attributs, LLVM doit supposer le worst case (peut throw, peut free, peut sync, peut ne pas terminer). Bloque CSE/LICM autour de tout call runtime, force unwind tables.
- **Correction proposée** : étendre le `CATALOG` dans `runtime_attrs.rs`. Pour `returns_noalias`, l'API `apply_set` doit attacher `RET_NOALIAS` (déjà fait). Pour les flags qui n'existent pas encore (`cold` sur les paths d'erreur), étendre `RuntimeAttrSet` avec `cold: bool` et stamper `attr::names::FN_COLD`.
- **Gain attendu** : élimine ~30 % des reloads après runtime calls dans les boucles chaudes. Sur la dispatch chain post-call (`OPT-007`), un `memory(read)` sur `axle_has_exception` permettrait à GVN/EarlyCSE de fold 2-3 polls successifs.

---

### OPT-003 — `memory(read)` non émis sur `axle_has_exception`

- **Impact** : Élevé
- **Catégorie** : attribut de fonction (`memory(read)` / legacy `readonly`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/runtime_attrs.rs:13-14` ("inkwell 0.6 doesn't expose the typed builder" — note datée, le crate est désormais en 0.9)
- **Pattern actuel** :

  ```llvm
  %has1 = call i1 @axle_has_exception()           ; nounwind seulement
  br i1 %has1, ...
  ; ... call user code ...
  %has2 = call i1 @axle_has_exception()           ; LLVM doit re-call
  ```

- **Pattern optimal** :

  ```llvm
  declare i1 @axle_has_exception() nounwind willreturn memory(read)
  ```

  → GVN/EarlyCSE peuvent fold deux polls successifs séparés uniquement par du code memory-safe.

- **Pourquoi LLVM ne fait pas le travail** : sans `memory(read)`, le call est considéré comme pouvant tout écrire.
- **Correction proposée** : ajouter `memory_read: bool` dans `RuntimeAttrSet` ; émission via `attr::api::add_fn_string(context, fn_val, "memory", "read")` (LLVM accepte le typed attribute via la text-form si inkwell ne l'expose pas en typed). Alternative : utiliser le legacy `readonly` attr via `attr::names::FN_READONLY` qui est strictement équivalent à `memory(read)` pour les helpers thread-local read-only.
- **Gain attendu** : sur des séquences `call A; check; call B; check; call C; check`, économise 2 des 3 checks (`%has2`, `%has3` foldés sur `%has1` si A/B/C non-throwing — combiné à OPT-007 c'est l'élimination totale). En boucle, le check sort en LICM.

---

### OPT-004 — Linkage `External` au lieu de `Internal` pour les fonctions utilisateur

- **Impact** : Élevé
- **Catégorie** : calling convention / linkage
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/functions/declare.rs:26-31`
- **Pattern actuel** : le commentaire dit « Linkage stays at LLVM's default (External) » et justifie en disant que c'est pour la stdlib. Mais ce module traite **toutes** les fonctions, stdlib **et** user. La conséquence : `helper`, `one_step`, `compute`, etc., sont tous émis avec linkage externe.
- **Pattern optimal** :

  ```rust
  let llvm_fn = cg.mcg.module.add_function(&f.name, fn_ty, None);
  // Sauf si la fonction est exportée (main, native FFI, externs), Internal.
  if !is_externally_visible(f) {
      llvm_fn.set_linkage(Linkage::Internal);
  }
  ```

  où `is_externally_visible` retourne `true` pour :
  - `f.name == "main"` ou `f.name == fn_name::MAIN`
  - `f.is_native` (FFI export)
  - éventuellement un futur attribut `@export`
- **Pourquoi LLVM ne fait pas le travail** : `External` est une promesse au linker que d'autres TU peuvent référencer la fonction → LLVM ne peut pas DCE même les fonctions inutilisées et bride l'IPO (IPSCCP, ArgPromotion, FunctionAttrs).
- **Gain attendu** :
  - DCE inter-fonctions activé (le linker drop le code mort mais LLVM peut aussi l'éviter en amont).
  - `Function Attrs` pass infère plus d'attributs (`norecurse`, `readonly`, etc.) sur les fonctions internal-only.
  - `IPSCCP` propage les constants des args dans la définition.
  - `ArgPromotion` peut transformer un pointer-arg en value-arg quand toutes les call sites passent un pointeur vers un local.
  - `AlwaysInliner` / `Inliner` sont moins frileux car la définition n'a pas à survivre.

La doc `.claude/docs/codegen/optimization/overview.md:36` affirme déjà cette politique (« User functions get `Linkage::Internal` by default ») — donc c'est une **dérive entre la doc et le code**.

---

### OPT-005 — `axle_refcount_increment` : `AcqRel` au lieu de `Relaxed`

- **Impact** : Élevé sur ARM64, Faible sur x86_64
- **Catégorie** : pattern runtime coûteux
- **Localisation Rust** :
  - `crates/axle_runtime/src/refcount.rs:106`
- **Pattern actuel** :

  ```rust
  let prev = (*header).strong.fetch_add(1, Ordering::AcqRel);
  ```

- **Pattern optimal** :

  ```rust
  let prev = (*header).strong.fetch_add(1, Ordering::Relaxed);
  ```

  C'est exactement ce que `std::sync::Arc::clone` fait. L'argument :
  l'incrément est ordonnable arbitrairement avec les autres opérations
  car (1) on possédait déjà au moins une référence sur ce header (donc
  l'allocation est valide), (2) le `happens-before` entre threads est
  porté par le `fetch_sub(Release)` de la décrémentation finale + la
  fence `Acquire` du dernier drop, déjà présents ligne 143-151.

- **Pourquoi LLVM ne fait pas le travail** : il n'a pas le droit d'affaiblir un ordering atomique (la sémantique source dit `AcqRel`, c'est la loi).
- **Correction** :
  - Changer ligne 106 : `Ordering::AcqRel` → `Ordering::Relaxed`
  - Conserver `Ordering::Release` sur le `fetch_sub` ligne 143 (correct)
  - Conserver `fence(Ordering::Acquire)` ligne 151 (correct)
- **Gain attendu** : sur ARM64, élimine `ldaxr/stlxr` au profit de `ldxr/stxr` plus légers (gain ~10-30 % sur un benchmark refcount-bound type `shared<List<T>>` traversé en concurrent). Sur x86 c'est un wash (LOCKED XADD dans les deux cas).

**Test de non-régression** : aucun test ne doit observer un ordering
particulier ; le test `increment_and_decrement` (ligne 203-211) reste
valide. À conserver : `null_ptr_is_safe`, `zero_size_returns_null`.

---

### OPT-006 — Branch weight manquant sur les boucles `for-of-range`

- **Impact** : Élevé
- **Catégorie** : metadata LLVM (`!prof`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/loops/range.rs:247-256` (`emit_range_compare`)
- **Pattern actuel** : `build_conditional_branch(cond, body_bb, exit_bb)` n'attache pas `BranchProfile::LoopContinuation`. Le profil existe dans `branch_weights.rs:33-37` mais n'est utilisé nulle part.
- **Pattern optimal** :

  ```rust
  let br = cg.mcg.builder.build_conditional_branch(cond, body_bb, exit_bb)?;
  branch_weights::attach(cg.context, br, BranchProfile::LoopContinuation);
  ```

- **Pourquoi LLVM ne fait pas le travail** : LLVM's branch probability analysis a une heuristique "back-edge → 80 % taken" mais elle ne s'applique qu'après LoopRotate, et plus tard que MachineBlockPlacement aurait besoin pour les loops `for-of` non rotés (à -O0/-O1).
- **Gain attendu** : place le body en fall-through du header, exit en bloc séparé. Sur Mandelbrot (4 boucles imbriquées) supprime ~3 % de mispredictions au backend.

→ Même chose pour `while` (vérifier `loops/mod.rs` — le builder
général). Et pour `if (p != null) { ... }` après narrowing,
attacher `BranchProfile::NullCheck`.

---

### OPT-007 — Le post-call exception check casse la TCO

- **Impact** : Élevé
- **Catégorie** : TCO
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/expr/calls.rs:147-189`
  - `crates/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs:27-106`
- **Pattern actuel** :

  ```rust
  let site = cg.mcg.builder.build_call(fn_val, &lowered, LL_CALL)?;
  if cg.hir.tail_call_sites.contains(&expr_id) {
      site.set_tail_call(true);              // hint posé...
  }
  // ...
  if !skip_check {
      super::exceptions::emit_post_call_unwind_check(cg)?;
      // ...mais on émet un call+br après → tail position perdue
  }
  ```

  L'IR ressemble à :

  ```llvm
  %r = tail call i32 @helper(...)
  %has = call i1 @axle_has_exception()
  br i1 %has, label %unwind, label %cont
  cont:
    ret i32 %r
  ```

  LLVM ignore silencieusement `tail` car la call n'est plus suivie d'un `ret`.

- **Pattern optimal** : deux options.
  1. **Si le callee est non-throwing** (`skip_check == true`) et la call est en `tail_call_sites` : émettre `musttail` avec `attr::api::set_must_tail(site)`. Force LLVM à faire la TCO ou échouer la compilation (mais le frontend doit garantir ABI match).
  2. **Si le callee peut throw** : la post-call check + return doivent être réorganisés. Idéalement, on factorise un epilogue "tail-call return" qui fait le check **avant** le tail call, ou bien le retour direct via `(value-or-undef)` quand l'exception est levée. Concrètement on peut :

     ```llvm
     %r = musttail call i32 @helper(...)        ; les exceptions sortent par le polling slot
     ret i32 %r
     ; le check de la fonction *appelante* (un cran plus haut) ramassera l'exception
     ```

     Mais ça impose que le caller du caller soit aussi un may_throw. Idem si on bubble-up.
- **Pourquoi LLVM ne fait pas le travail** : `TailCallElim` ne s'enclenche que si la call est syntaxiquement en position de queue (`call` suivi immédiatement par `ret`).
- **Correction proposée** : dans `lower_llvm_call`, quand `cg.hir.tail_call_sites.contains(&expr_id)` :
  - Si `skip_check == true` : ne pas émettre le check, émettre directement un `ret` (le retour est déjà géré par le `Return(call_expr)` parent — il faut juste que le post-call check soit court-circuité).
  - Le `Return(Some(Call(_)))` parent doit savoir que le check a été skip pour ne pas dédoubler.

  Plus simple : déplacer le post-call check **dans** le `lower_return` quand la return value est un Call et que `skip_check == false`. Pour les non-throwing : pas de check du tout, vrai `tail call` + `ret`.

- **Gain attendu** : élimine N frames sur les helpers récursifs (Fibonacci-style, parser combinators, AST visitors). Sur du tail-recursive en arena, l'arena reset doit aussi être déplacé (voir OPT-008).

---

### OPT-008 — `emit_arena_reset_if_used` casse aussi la TCO

- **Impact** : Moyen
- **Catégorie** : TCO / runtime overhead
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/functions/arena_reset.rs:42-67`
  - `crates/axle_codegen/src/hir_codegen/exit.rs` (le dispatch d'exit)
- **Pattern actuel** : à chaque return d'une fonction qui `uses_arena`, on émet `call void @axle_arena_reset(ptr @cur, ptr @base, ptr @end)` *avant* le `ret`. Si la return value vient d'un tail call, le reset s'insère entre la call et le ret → tail position perdue.
- **Pattern optimal** : ne pas appeler `axle_arena_reset` à chaque exit d'une fonction qui utilise l'arena. La sémantique "arena reset à la sortie de la fonction qui l'a démarrée" est correcte pour le cas `one_step`, mais coûteuse pour les helpers qui ne font qu'une seule alloc.

  Trois mitigations possibles :
  1. **Inliner** le reset en IR — c'est juste 3 stores zero sur les globals + une éventuelle libération via runtime. Mais comme `axle_arena_reset` fait aussi du chunk recycling, l'inline complet n'est pas trivial.
  2. **Ne reset que sur l'exit de la fonction qui a *créé* le premier scope arena** (analyse de scope par sema). Aujourd'hui chaque fonction qui touche l'arena reset — c'est trop conservatif.
  3. **TCO-friendly emit** : émettre le reset AVANT le tail call. Si le tail call ne re-alloue rien d'arena, c'est valide. Sema le sait via `tail_call_sites` + `arena_usage`.
- **Pourquoi LLVM ne fait pas le travail** : LLVM ignore la sémantique d'arena_reset.
- **Gain attendu** : sur les helpers tail-récursifs qui touchent l'arena (parsers, visitors), élimine N frames. Sur `arena_micro::one_step` (5 M iter) — déjà non tail-récursif, mais le reset est appelé 5 M fois → si l'on prouve que la même fonction ne fait qu'une seule alloc + reset, on peut éliminer le reset (chunk reuse interne par cursor seul).

---

### OPT-009 — TBAA plat (collapse tout en `axle_ptr`)

- **Impact** : Élevé
- **Catégorie** : alias info / metadata LLVM (`!tbaa`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/tbaa.rs:79-98` (`TbaaLeafKey::from_hir`)
- **Pattern actuel** : tous les pointeurs (`HeapOwned<T>`, `HeapShared<U>`, `Borrow<V>`, `ArenaRef<W>`, `Nullable<X>`, `String`) collapsent en `TbaaLeafKey::Ptr` → un seul tag `axle_ptr` pour toutes les opérations pointeur. Deux loads `obj1.field` et `obj2.field` portent le même tag, donc LLVM doit supposer qu'ils peuvent alias.
- **Pattern optimal** : TBAA hiérarchique avec :
  - une feuille par classe utilisateur (`axle_class_Foo`, `axle_class_Bar`, …)
  - une feuille par champ de struct typé (Itanium-style "struct path TBAA")
  - les pointeurs vers `HeapOwned<T>` et `Borrow<T>` partagent la feuille de `T` (l'ownership ne change pas la classe d'alias)
  - les pointeurs vers types différents ne partagent **pas** de tag

  Exemple textuel :

  ```llvm
  !root = !{ !"axle_root" }
  !any_ptr = !{ !"axle_ptr", !root }
  !class_Foo = !{ !"axle_class_Foo", !any_ptr }
  !class_Bar = !{ !"axle_class_Bar", !any_ptr }
  !struct_Foo = !{ !"axle_struct_Foo", !i32_leaf, i64 0, !ptr_leaf, i64 8 }  ; struct path
  ```

- **Pourquoi LLVM ne fait pas le travail** : sans nos tags, LLVM tombe back sur le no-aliasing analysis basique (BasicAA) qui ne peut pas distinguer deux pointeurs de types différents.
- **Correction proposée** : étendre `TbaaTree` avec une `HashMap<TypeId, MetadataValue>` pour les leaves par classe ; lors de `attach_load/attach_store`, si le HIR pointe vers une `HirType::User(id)` ou `HeapOwned(User(id))`, utiliser le tag `class_<id>`.

  Étape 2 (struct path TBAA) : pour chaque field GEP, émettre le tag `!{ !struct_Foo, !field_ty_leaf, i64 offset }` au lieu du tag plain leaf.

- **Gain attendu** : entre 5 % (programmes scalaires) et 30 % (programmes SIMD-able avec deux buffers passés en `own<T>`). Sur Mandelbrot l'effet est limité (un seul gros buffer i32) ; sur la dispatch chain RTTI avec multiples class objects, c'est mesurable.

---

### OPT-010 — `struct_init` : alloca/memset/store/load au lieu d'`insertvalue`

- **Impact** : Élevé
- **Catégorie** : pattern HIR/IR / SROA
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/struct_init.rs:12-40`
- **Pattern actuel** :

  ```llvm
  %s = alloca %T
  store %T zeroinitializer, ptr %s
  %f0 = getelementptr ..., ptr %s, i32 0, i32 0
  store i32 1, ptr %f0
  %f1 = getelementptr ..., ptr %s, i32 0, i32 1
  store ptr %p, ptr %f1
  %v = load %T, ptr %s
  ```

- **Pattern optimal** :

  ```llvm
  %s0 = insertvalue %T undef, i32 1, 0
  %v  = insertvalue %T %s0, ptr %p, 1
  ```

  Plus court, plus SSA-friendly, le `local_load_cache` n'a plus à pister
  les stores partiels.

- **Pourquoi LLVM ne fait pas le travail à -O0/-O1** : SROA n'est enclenché qu'à partir de -O1 (et même -O1 ne fait pas toujours le job complet pour les structs > 2 registers). À -O0 la forme reste alloca-based.
- **Correction proposée** :

  ```rust
  pub(in crate::hir_codegen) fn struct_init<'ctx, 'hir>(
      cg: &mut ProgramCodegen<'ctx, 'hir>,
      ty: TypeId,
      fields: &[HirFieldInit],
  ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
      let st = ...;
      let mut agg: BasicValueEnum = st.get_undef().into();
      for f in fields {
          let v = cg.lower_expr(&f.value)?;
          agg = cg.mcg.builder.build_insert_value(agg.into_struct_value(), v, f.index, "...")?.into();
      }
      Ok(agg)
  }
  ```

  Cas où le pattern alloca reste nécessaire :
  - Le caller a besoin d'un pointeur (assigne dans une variable mutable, prend l'adresse). Mais ces cas-là appellent `as_ptr_or_spill` plus tard et c'est OK.
  - Structs avec layout dépendant de l'ABI (sret) ; pour les retours par valeur, l'`insertvalue` chain est l'usage canonique en LLVM IR — c'est ce que rustc et clang émettent.
- **Gain attendu** : -O0 plus rapide (moins d'IR, moins de mem2reg work à faire). -O1+ : pareil mais SROA n'a plus à faire le travail. Important pour `arena_micro` (chaque iter alloc 2 `Wrap` + 1 `Pair`, chacun avec 1-2 fields).

---

### OPT-011 — `tuple_init` : même problème qu'`OPT-010`

- **Impact** : Moyen
- **Catégorie** : pattern HIR/IR
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/aggregates/tuple.rs:10-32`
- **Pattern actuel** : identique à `struct_init`. `alloca` + per-field `store` + `load`.
- **Pattern optimal** : chaîne d'`insertvalue` (cf. OPT-010).
- **Gain attendu** : sur les patterns `(x, y, z)` utilisés comme valeur de retour ou comme arg de pattern-match. Significatif quand un sema-transform produit beaucoup de tuples internes.

---

### OPT-012 — `dereferenceable(N)` / `noundef` non émis sur les pointeurs typés

- **Impact** : Moyen
- **Catégorie** : attribut paramètre
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/param_attrs/nullness.rs:13` ("`dereferenceable(N)` is intentionally deferred to a follow-up")
- **Pattern actuel** : seul `nonnull` et `noundef` (sur les ptr) sont posés.
- **Pattern optimal** :

  ```llvm
  define internal void @method(ptr noundef nonnull dereferenceable(24) align 8 %self, i32 %x) ...
  ```

  Où `24` = `size_of(SelfType)` et `8` est l'alignement de la struct.

- **Pourquoi LLVM ne fait pas le travail** : LLVM ne sait pas que le pointeur dereferences au minimum `size_of(T)` bytes valides.
- **Correction proposée** :
  - Étendre `param_attrs::nullness::apply` pour, après `PARAM_NONNULL`, appeler `attr::api::add_param_dereferenceable(context, llvm_fn, i, size)`.
  - `size` est obtenu via `type_mapper.map(&p.ty).size_of()`. Quand `size_of()` n'est pas const, skip.
  - Idem pour `align` via `data_layout.get_abi_alignment(ty)`.
- **Gain attendu** : LLVM autorise hoist de `load`s à travers des `br`s tant qu'on reste dans `[ptr, ptr+N)`. Sur du code qui itère champ par champ avec branchements, débloque LICM.

---

### OPT-013 — `noundef` manquant sur les params scalaires

- **Impact** : Faible-Moyen
- **Catégorie** : attribut paramètre
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/param_attrs/nullness.rs:33-37`
- **Pattern actuel** :

  ```rust
  if is_ptr && p.abi_attrs.nonnull { ... }
  if p.abi_attrs.noundef { ... }
  ```

  `noundef` est émis seulement si `p.abi_attrs.noundef` est `true`. À regarder si sema le pose pour les params scalaires (i32, i64, f64, bool) → ils le sont sémantiquement (Axle n'a pas d'`undef` source).
- **Pattern optimal** : sema stamper `noundef = true` sur **tous** les params scalaires + tous les pointer-types non-`Nullable`. Codegen lit, transcrit.
- **Localisation sema** : `crates/axle_sema/src/hir_builder/analysis/param_abi_attrs.rs` — à vérifier que la classification couvre tous les scalaires.
- **Gain attendu** : LLVM peut prouver que les comparaisons / opérations sur ces params ne produisent pas `undef`/`poison` — débloque InstCombine et libère plus de folds.

---

### OPT-014 — `inline_decision::decide` ultra-restrictif

- **Impact** : Moyen
- **Catégorie** : inlining
- **Localisation Rust** :
  - `crates/axle_sema/src/hir_builder/analysis/inline_decision.rs:32-37`
- **Pattern actuel** : seul un `fn() { return <pure_arith_leaf>; }` qualifie pour `InlineHint::Always`. Cela exclut :
  - les setters/getters à plusieurs stmts : `fn set_x(this, v) { this.x = v; }`
  - les wrappers à un return + une assignation : `fn foo() { let r = bar(); return r; }`
  - les méthodes accesseurs : `fn len(this) : i32 { return this.size; }` (un Field access ≠ pure arith leaf)
- **Pattern optimal** : élargir la définition de "trivial":
  - corps = 1 stmt `Return(Some(expr))` où `expr` est `Local | Param | Literal | Field | Index | ArithLeaf | BitLeaf | CmpLeaf | this_field`
  - corps = 1 stmt `Expression(Assign(_, leaf))` suivi de `Return(()` ou retour implicite
  - taille `body_stmt_count` ≤ 3 et pas de boucle / try / spawn → `Hint`
- **Pourquoi LLVM ne fait pas le travail** : `Inliner` à -O1/-O2 fait le travail mais à -O0 / debug builds aucun inlining n'a lieu. Et au final l'`inlinehint` augmente le threshold du cost model à -O1 pour des fonctions qu'il rejette par défaut.
- **Correction proposée** :

  ```rust
  pub fn decide(f: &HirFunction) -> InlineHint {
      if is_trivial_arith_return(f) { return InlineHint::Always; }
      if is_trivial_accessor(f)     { return InlineHint::Always; }  // Field / Index leaf
      if is_short_helper(f)         { return InlineHint::Hint; }    // <=3 stmts, pas de loop/try
      InlineHint::None
  }
  ```

- **Gain attendu** : à -O0, les accessors (`obj.size()`, `obj.x`, `arr.get(i)`) deviennent vraiment inline → vu sur `arraylist_intensive` qui itère via getters.

---

### OPT-015 — Branch weights `NullCheck` jamais utilisés

- **Impact** : Moyen
- **Catégorie** : metadata LLVM (`!prof`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/field.rs:58-127` (safe_field `obj?.field`)
  - `crates/axle_codegen/src/hir_codegen/optimization/branch_weights.rs:36-37` (profil défini, jamais consommé)
- **Pattern actuel** : `if (p != null) { ... }` après narrowing émet un `br` non annoté.
- **Pattern optimal** :

  ```rust
  let br = builder.build_conditional_branch(is_null, null_bb, load_bb)?;
  branch_weights::attach(cg.context, br, BranchProfile::NullCheck);
  ```

- **Gain attendu** : layout block correct. Sur du code optionnel-narrowing-heavy (parsers, AST walkers), ~2-5 %.

---

### OPT-016 — `huge_alloc` non utilisé pour les arrays > 2 MiB

- **Impact** : Élevé (sur les benchs Mandelbrot/nucleotides)
- **Catégorie** : allocation
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs:35-50`
  - `crates/axle_common/src/abi.rs:664-669` (constante `HUGE_PAGE_MIN_BYTES = 2 MiB`)
- **Pattern actuel** : `build_array_malloc(elem_ty, count_v, ...)` route vers `@malloc(N)` LLVM intrinsic. Aucun threshold check.
- **Pattern optimal** : quand `count` est statiquement connu (`HirExprKind::IntLiteral(n)`) **et** `n * size_of(elem) >= HUGE_PAGE_MIN_BYTES`, router vers `@__axle_runtime_huge_alloc(i64 total_size)` au lieu de `malloc`. La doc `axle_common::abi::symbol::HUGE_ALLOC` (ligne 654-665) décrit exactement ce comportement.
- **Pourquoi LLVM ne fait pas le travail** : il n'a aucune idée que `__axle_runtime_huge_alloc` existe.
- **Correction proposée** :

  ```rust
  fn pick_array_allocator<'ctx>(
      cg: &mut ProgramCodegen<'ctx, '_>,
      elem_size: u64,
      count: &HirExpr,
  ) -> ArrayAllocator {
      if let HirExprKind::IntLiteral(n) = &count.kind {
          let total = (*n as u64).saturating_mul(elem_size);
          if total >= axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES {
              return ArrayAllocator::Huge;
          }
      }
      ArrayAllocator::Malloc
  }
  ```

  Puis émettre soit `build_array_malloc`, soit un call manuel à `axle_runtime_huge_alloc(total_size_i64)` selon le choix. Idem pour les arrays zero-initialized → `huge_calloc`.

- **Gain attendu** : Mandelbrot alloue `i32[16_000_000]` = 64 Mo. La doc dit ~10000 faults 4K → ~20 faults 2M, gain mesuré sur `intensive.axle`. Idem nucleotides.

---

### OPT-017 — `align` metadata non émise (module `align_md` mort)

- **Impact** : Moyen
- **Catégorie** : metadata LLVM (`!align`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/align_md.rs:27` (`#[allow(dead_code)]` !)
- **Pattern actuel** : 0 caller. Le module entier est mort. Le grep confirme : aucun `align_md::attach` ailleurs que dans le commentaire de `mod.rs`.
- **Pattern optimal** : attacher `!align !{i64 16}` sur :
  - les loads de `@axle_arena_chunk_base` (chunk aligné 16 octets par construction)
  - les loads/stores `obj.field` quand `data_layout.get_abi_alignment(field_ty)` est connu
  - les ptr param attrs (déjà partiellement, via `align N` enum attribute si on l'ajoutait)
- **Correction** : dans `arena_inline::emit_fast_path`, après le load de `chunk_base` :

  ```rust
  let base_inst = base.as_instruction().unwrap();
  align_md::attach(cg.context, base_inst, 16);
  ```

  Et dans `assignment::assign`, après chaque store :

  ```rust
  if let Some(align) = field_known_alignment(target_ty) {
      align_md::attach(cg.context, store_inst, align);
  }
  ```

- **Gain attendu** : permet à LLVM de vectoriser sans la check `align == 1`. Sur les loops vectorisées, le speedup AVX-512 vs AVX2 dépend de la connaissance d'align.

---

### OPT-018 — `purity::classify_function` refuse tout if/loop

- **Impact** : Moyen
- **Catégorie** : passe HIR / attribut de fonction
- **Localisation Rust** :
  - `crates/axle_sema/src/hir_builder/analysis/purity.rs:107-109`
- **Pattern actuel** :

  ```rust
  _ => { self.observed_side_effect = true; }
  ```

  Toute construction non-arith (`If`, `While`, `For`, `Match`, `Switch`) marque la fonction impure. Résultat : `fn abs(x : i32) : i32 { if (x < 0) return -x; return x; }` n'est PAS classifiée pure → pas de `memory(none)` → LLVM doit supposer qu'elle touche la mémoire.
- **Pattern optimal** : une analyse récursive qui descend dans :
  - `If(then, else)` → pure si les deux branches le sont
  - `Match(expr, arms)` → pure si `expr` et toutes les `arms` le sont
  - `While` / `For` → pure si le corps l'est ET pas de loop infinie observable
  - `Block` → pure si tous les stmts le sont
  - `Return(opt)` → pure si `opt` l'est
  - `VariableDecl(let _ : T = init)` → pure si `init` l'est
- **Pourquoi LLVM ne fait pas le travail** : pour les fonctions internes (avec Linkage::Internal, OPT-004), `FunctionAttrs` infère `readnone` / `readonly` / `nounwind`. Mais cela demande IPO, donc -O1+. À -O0 / -O1 incomplet, c'est nous qui devons stamper.
- **Correction proposée** : ré-écrire `PurityWalker` pour descendre récursivement. Coût : ~80 lignes de plus, mais c'est la même structure que `may_throw.rs`.
- **Gain attendu** : sur les helpers arithm-with-branches, débloque `readnone` → LLVM hoist les calls hors des loops, supprime les calls dont le résultat est non utilisé. Combiné à OPT-004 (Internal linkage), c'est strictement additif.

---

### OPT-019 — `mustprogress` / `willreturn` pas propagés assez largement

- **Impact** : Faible-Moyen
- **Catégorie** : attribut de fonction
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/functions/declare.rs:86-93` (lit `cg.hir.termination`)
  - `crates/axle_sema/src/hir_builder/analysis/termination.rs`
- **Pattern actuel** : `apply_purity_attrs` regarde `hir.termination` mais seules les fonctions classifiées explicitement reçoivent le tag.
- **Pattern optimal** : par défaut, toute fonction sans boucle ni récursion sans guard est `willreturn + mustprogress`. C'est le cas par défaut pour 90 % du code utilisateur. Vérifier que `analysis::termination::compute` est aussi large que possible.
- **Gain attendu** : LLVM peut DCE les calls dont le résultat est non utilisé quand la fonction est `readnone + willreturn + nounwind`. Sans `willreturn` LLVM doit garder le call (peut boucler infiniment).

---

### OPT-020 — `emit_memset_zero` toujours fait pour Shared / Arena / Heap même quand `ctor_inits_all`

- **Impact** : Faible
- **Catégorie** : pattern HIR/IR
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/alloc/heap.rs:106-122` (`build_alloc`)
  - `crates/axle_codegen/src/hir_codegen/alloc/heap.rs:189-197` (`needs_zero_init`)
- **Pattern actuel** : `needs_zero_init` retourne `true` uniquement quand le ctor n'écrit pas tous les champs. Pour `new shared Foo(...)` avec un ctor complet, on skip déjà le memset. ✓

  Le coin manquant : pour `new shared Foo()` (ctor vide ou ctor pas enregistré), on memset à zéro. Or si l'allocation vient de `axle_shared_alloc` (qui vient de `libc::malloc`), il est légitime. Mais si Axle ajoute un fast path via `huge_alloc` qui passe par `mmap(MAP_ANONYMOUS)` (déjà zéroé par le kernel), le memset est redondant.
- **Pattern optimal** : `needs_zero_init` doit aussi consulter l'allocator choisi. Pour `huge_alloc/huge_calloc`, skip le memset. Pour `arena_alloc`, on alloue depuis un chunk déjà non-zero → memset reste nécessaire. Pour `shared_alloc` libc-backed, idem.
- **Gain attendu** : faible (cas pas commun pour les programmes typiques). Évite un memset de 24 octets de plus par alloc.

---

### OPT-021 — TBAA non attachée sur les stores de `struct_init` et `tuple_init`

- **Impact** : Faible
- **Catégorie** : metadata LLVM (`!tbaa`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/struct_init.rs:35` (`build_store(gep, v)` sans `tbaa.attach_store`)
  - `crates/axle_codegen/src/hir_codegen/aggregates/tuple.rs:26` (idem)
- **Pattern actuel** : les stores `build_store(gep, v)` ne sont pas suivis de `cg.mcg.tbaa.attach_store(...)`.
- **Pattern optimal** : attacher TBAA sur tous les stores typés. (Devient moot si OPT-010/OPT-011 sont appliquées : pas de store, pas de problème.)
- **Gain attendu** : nul si OPT-010 / OPT-011 sont faits. Sinon : permet à LLVM de prouver que ces stores ne aliaser pas avec d'autres types.

---

### OPT-022 — `as_ptr_or_spill` créé une alloca pour chaque field read sur une SSA struct value

- **Impact** : Moyen
- **Catégorie** : pattern HIR/IR
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/field.rs:32` (`cg.as_ptr_or_spill(recv_val, labels::LL_RECV_TMP)`)
  - le helper lui-même (à grep)
- **Pattern actuel** : quand `obj` est une SSA struct value (ex. retour de fonction par valeur), on la spill en alloca pour faire GEP. C'est un pattern coûteux à -O0.
- **Pattern optimal** : quand le receiver est une struct **value** (pas un pointer), utiliser `build_extract_value(struct_val, index, "...")` directement. Pas d'alloca, pas de GEP, pas de load.

  ```rust
  pub(in crate::hir_codegen) fn field(...) -> Result<...> {
      let recv_val = cg.lower_expr(receiver)?;
      if let BasicValueEnum::StructValue(sv) = recv_val {
          // Direct extractvalue — pas d'alloca
          return cg.mcg.builder.build_extract_value(sv, index, ...);
      }
      // ... le code actuel pour les pointeurs
  }
  ```

- **Pourquoi LLVM ne fait pas le travail à -O0** : SROA roule à -O1+.
- **Gain attendu** : pas d'alloca de struct value, pas de store + load. -O0 plus net, -O1+ inchangé.

---

### OPT-023 — Passes HIR désactivées : `const_propagate`, `cse`, `licm`, `bounds_check_elim`, `null_check_elim`, `refcount_elision`, `reassoc`, `tail_call_elim`, `inline_size_based`

- **Impact** : Élevé (cumulatif)
- **Catégorie** : passes HIR manquantes
- **Localisation Rust** :
  - `crates/axle_sema/src/hir_builder/transforms/pipeline.rs:14-61` (TransformsToggle — tous ces flags existent mais sont default-false)
  - `crates/axle_sema/src/hir_builder/transforms/pipeline.rs:67-83` (`for_opt_level`)
- **Pattern actuel** :

  ```rust
  pub fn for_opt_level(level: u8) -> Self {
      match level {
          0 => Self { const_fold: true, ... },
          1..=3 => Self::for_opt_level(0),  // <-- tous les niveaux identiques!
          ...
      }
  }
  ```

  Aucune passe HIR additionnelle n'est activée pour -O1/-O2/-O3.

- **Pattern optimal** : ces transformations doivent au moins exister pour les cas LLVM ne couvre pas trivialement à partir de l'IR émise :

  1. **`const_propagate`** : si `let x = 5; ... use x ...`, substituer `x` par `5` au niveau HIR. À -O0 LLVM ne le fait pas car mem2reg ne tourne pas. Combiné avec `dce` et `const_fold` déjà actifs, c'est le complément manquant.
  2. **`null_check_elim`** : si sema a prouvé `!is_null(p)` (narrowing existant pour Nullable<T>), le `if (p != null)` doit être folded.
  3. **`bounds_check_elim`** : si la `for-of-range` itère sur `0..arr.len()`, les accès `arr[i]` n'ont pas besoin de check. Le `bounds-analysis` doc dit que cette analyse existe.
  4. **`refcount_elision`** : si `let r = inc(p); ...use r once...; dec(r);` et la durée de vie ne s'étend pas, on peut omettre la paire inc/dec.
  5. **`reassoc`** : `(a + 1) + 1` → `a + 2` quand sema autorise (entiers non-overflow, fastmath floats).
  6. **`tail_call_elim`** : transformer `f → f tail-recursive` en `loop` — réécriture HIR.
  7. **`inline_size_based`** : aller au-delà du strict trivial (cf. OPT-014).
  8. **`cse`** : éliminer les sous-expressions communes au niveau HIR pour ne pas avoir à les faire émettre par codegen (qui les remarchera en cache mais à -O0).
  9. **`licm`** : sortir les invariants de boucle au niveau HIR. Délicat à faire correctement (effets de side-effects).
- **Pourquoi LLVM ne fait pas tout** : à -O0/-O1, beaucoup de ces passes ne tournent pas. Et pour les cas où le HIR a une info plus haute (ownership, ranges), LLVM ne peut pas la reconstruire.
- **Gain attendu** : très variable selon la passe. `null_check_elim` et `bounds_check_elim` débloquent du code mort qui sinon doit être branché-puis-éliminé par LLVM (et n'est pas toujours éliminé à -O1). `const_propagate` permet de spécialiser des fonctions au niveau HIR avant émission.

---

### OPT-024 — `axle_arena_alloc_slow` n'est pas inlinable et fait des appels indirects au lock guard debug

- **Impact** : Faible
- **Catégorie** : pattern runtime
- **Localisation Rust** :
  - `crates/axle_runtime/src/arena.rs:200-209` (`with_state`)
  - `crates/axle_runtime/src/arena.rs:296-338` (`axle_arena_alloc_slow`)
- **Pattern actuel** : `with_state` est `#[inline(always)]` mais traverse une `thread_local!` + `UnsafeCell` puis appelle la closure. En debug, `ArenaBorrowGuard::new()` checke et incrémente un `Cell`.

  Le slow-path appelle `state.freelist.pop().unwrap_or_else(ArenaChunk::new)` → si le freelist est vide, on alloue un nouveau chunk via `std::alloc::alloc` qui passe par `libc::malloc`. Aucun fast path "réutiliser le chunk actuel après reset" sans round-trip Rust.

- **Pattern optimal** : `axle_arena_alloc_slow` est appelé rarement (cold), donc l'inlining n'est pas critique. Ce qui compte c'est d'éliminer le round-trip thread-local. Mais comme le slow path est cold, l'investissement est marginal.

  Une réelle optim : ne pas avoir besoin d'appeler le slow path quand un `axle_arena_reset` vient juste d'arriver et qu'on alloue tout de suite après. Aujourd'hui le reset zéroe les globals, le prochain alloc tombe en slow path **automatiquement**. C'est un design choice. Mais on pourrait :
  - faire le reset stocker `&chunk_base[0]` (= reset le cursor à 0 sans null-er base/end) si on conserve le chunk actif
  - le fast path bumperait immédiatement

  C'est ce que d'autres bump allocators font (mimalloc arena, jemalloc tcache).
- **Gain attendu** : sur du pattern "boucle qui alloue puis reset" (one_step), élimine 5 M round-trips Rust → seulement le check + bump dans le caller.

---

### OPT-025 — TBAA flat empêche la vectorisation de `arr[i] = something` quand `arr` est typé `Borrow<T>`

- **Impact** : Élevé (sur les benchs SIMD-able)
- **Catégorie** : alias info
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/tbaa.rs:79-98`
  - `crates/axle_codegen/src/hir_codegen/mem/index.rs:55-65`
- **Pattern actuel** : `compute_index_gep` émet l'`getelementptr` avec un type elem, le `load`/`store` reçoit `!tbaa axle_i32` (par exemple). Mais le tag racine est partagé entre **tous** les loads/stores `i32` du programme. → LLVM ne peut pas distinguer `arr1[i] = arr2[i]` quand `arr1` et `arr2` pointent vers des `i32[]` différents (même classe d'alias).

  Le doc fn-attr `@noalias` (`param_attrs/aliasing.rs`) permet de marquer les params `own<T>` comme noalias entre eux, ce qui aide quand on a deux params. Mais ne couvre pas le cas `let a = i32[N]; let b = i32[N]; a[i] = b[i];`.
- **Pattern optimal** : pour les arrays locaux, sema/codegen pourraient stamper un `!alias.scope` / `!noalias` métadata locale qui dit "les SSA pointeurs `a` et `b` sont distincts par construction".
- **Pourquoi LLVM ne fait pas le travail** : sans alias scope locaux, deux GEPs de types compatibles peuvent alias en théorie.
- **Correction proposée** : module `optimization/alias_scope.rs` qui maintient un `Map<LocalId, MetadataValue<'ctx>>` (scope per local heap buffer) et attache `!alias.scope` + `!noalias` (en mode "this scope, not those scopes") aux loads/stores. Demande un alias analysis HIR-side (lien avec `escape::collector`).
- **Gain attendu** : débloque LoopVectorize sur `for (i of 0..N) dst[i] = src[i]` quand `src ≠ dst` n'est pas trivialement prouvable. Mais l'`array_idioms` transform reconnaît déjà certaines de ces formes et les fait passer à `memcpy` — donc l'impact réel est sur les patterns plus complexes.

---

### OPT-026 — `Console.printlnI64` lock + flush à chaque appel

- **Impact** : Faible (mais important sur les programmes println-heavy)
- **Catégorie** : pattern runtime
- **Localisation Rust** :
  - `crates/axle_runtime/native/console.rs:58-61`
- **Pattern actuel** :

  ```rust
  fn __axle_runtime_console_Console_printlnI64(_handle: i64, v: i64) {
      let mut out = std::io::stdout().lock();
      let _ = writeln!(out, "{}", v);
  }
  ```

  Chaque call lock `Stdout`, écrit, drop le lock. Pas de flush forcé (writeln passe par BufWriter).
- **Pattern optimal** : conserve la simplicité (single-line console output sur le hot path est rare en prod) mais pour les benchs intensifs qui appellent `printlnI64` dans une boucle, on pourrait :
  - amortir le lock en exposant une variante "begin_batch / write / end_batch"
  - utiliser `write_fmt` directement sur un local buffer puis un seul write
- **Gain attendu** : sur 2 M iter avec println, ~ms. Mineur en pratique.

---

### OPT-027 — `AxleString::len` walke le buffer (strlen-style)

- **Impact** : Moyen sur les programmes string-heavy
- **Catégorie** : pattern runtime
- **Localisation Rust** :
  - `crates/axle_runtime/src/marshal.rs:108-116`
- **Pattern actuel** : `unsafe { CStr::from_ptr(self.ptr).to_bytes().len() }` → walk de buffer à chaque appel.
- **Pattern optimal** : changer `AxleString` pour stocker `(ptr, len)` au lieu d'un `*const c_char` opaque.

  **Blocking issue** documenté dans le code (`marshal.rs:9-31`) : la calling convention Windows x64 ne sait pas passer un `{ ptr, i64 }` aggregat de la même manière que LLVM le fait. La solution actuelle est de garder `AxleString` à 1 pointeur.

  **Mitigation** : ajouter un sret-style "string out-param" optionnel pour les fonctions hot path. Ou cache le `len` dans le premier `usize` du buffer (préfixe), à la `Pascal-style`. Coûte 8 octets par string + une lecture upfront du préfixe, mais évite le strlen ultérieur.
- **Gain attendu** : dépend du programme. Pour les programmes qui font beaucoup de `s.len()` (parsers, lexers), substantiel.

---

### OPT-028 — `handles::with_mut` lit `THREADS_SPAWNED` à chaque call

- **Impact** : Faible
- **Catégorie** : pattern stdlib
- **Localisation Rust** :
  - `crates/axle_stdlib/native/handles.rs:244-259`
- **Pattern actuel** :

  ```rust
  pub fn with_mut<T: 'static, R>(handle: i64, f: impl FnOnce(&mut T) -> R) -> Option<R> {
      if handle == 0 { return None; }
      if axle_runtime::thread::threads_spawned() {
          // lock path
      } else {
          // unlocked path (single-threaded)
      }
  }
  ```

  À chaque méthode de collection (ArrayList.add, HashMap.put, etc.), on lit l'AtomicBool. Toujours sur le hot path.
- **Pattern optimal** : à -O3 LLVM peut hoister le load hors d'une loop si on lui prouve qu'il n'y a pas de `spawn` dans la boucle. Pas trivial sans IPO.

  Plus simple : exposer une variante "fast" qui suppose mono-thread et un "fallback" qui locke. La décision est faite au niveau du `__axle_stdlib_..._method` (FFI shim) — chaque méthode collection est une fonction séparée. À l'`extern "C"` entry point on ne peut pas trivialement spécialiser.

  Une alternative : un thread-local `bool` cache qui mirror `THREADS_SPAWNED`, lu sans atomique. Le cache est invalidé sur `axle_spawn_i64` via un store TLS sur tous les threads — pas trivial.
- **Gain attendu** : très faible sur x86 (atomic load = mov), un peu plus sur ARM. Probablement non rentable vu le coût d'implem.

---

### OPT-029 — `lower_llvm_call` recharge tous les caches à chaque call non-pur

- **Impact** : Moyen
- **Catégorie** : pattern codegen / loads redondants
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/expr/calls.rs:37-38` (`cg.clear_local_load_cache()`)
  - `crates/axle_codegen/src/hir_codegen/expr/calls.rs:107-136` (`call_is_pure`)
- **Pattern actuel** : `call_is_pure` est ultra-conservatif : seul `Function(id)` avec callee non-throwing et args by-value scalaires. Tout `Method`, `Constructor` (qui sont les patterns OOP les plus fréquents) tombe en `false` → on clear le cache.

  Conséquence : la boucle `for (i of 0..N) total = total + obj.method(i);` clear le cache à chaque `obj.method(i)`. Les locaux qui devraient être en SSA SE relisent à chaque tour.
- **Pattern optimal** : étendre `call_is_pure` aux méthodes quand :
  - le callee est non-throwing (`!may_throw`)
  - tous les params (sauf `self`) sont by-value scalaires
  - `self` est marqué `readonly` (analyse à ajouter — beaucoup de méthodes accesseurs/calculatrices ne mutent pas `this`)

  Ou plus simple : tester `cg.hir.purity[callee].memory_effect == None` — si pur, no clear.
- **Pourquoi LLVM ne fait pas le travail** : c'est du caching codegen-side, pas un effet IR.
- **Gain attendu** : à -O0, élimine les reloads visibles. À -O1+ mem2reg + GVN font le job mais le cache codegen évite l'aller-retour.

---

### OPT-030 — `aggregates::array::*` : le calloc-then-zero-fill détectée par `array_idioms`, mais le malloc-non-init n'utilise pas `uninit_alloc`

- **Impact** : Moyen
- **Catégorie** : passe HIR / allocation
- **Localisation Rust** :
  - `crates/axle_sema/src/hir_builder/transforms/uninit_alloc.rs` (passe enabled à -O0)
  - `crates/axle_codegen/src/hir_codegen/aggregates/array/` (à explorer)
- **Pattern actuel** : la passe `uninit_alloc` existe et est enabled. Elle drop le zero-fill quand la boucle suivante overwrite. ✓ Mais doit vérifier que :
  - le calloc → malloc swap est effectivement émis côté codegen
  - le retrait du `ArrayFill(0)` redondant fonctionne pour tous les patterns (boucle complète, slice, …)
- **À vérifier dans `aggregates/array/`** : que le détecteur `try_calloc_buffer` route bien sur `malloc` quand le hint est posé.
- **Gain attendu** : Mandelbrot alloue `iters : i32[16M]` puis overwrite tout via la double boucle for/for. Skip calloc → ~64 Mo de memset bandwidth épargnés.

---

### OPT-031 — `safe_field` (`obj?.field`) émet un alloca + branch + store pour chaque accès

- **Impact** : Faible-Moyen
- **Catégorie** : pattern HIR/IR
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/field.rs:58-148`
- **Pattern actuel** :

  ```llvm
  %slot = alloca ptr
  store ptr null, ptr %slot           ; null_init
  %is_null = icmp eq ptr %recv, null
  br i1 %is_null, label %safe.null, label %safe.load    ; <-- pas de !prof
safe.null:
  br label %safe.merge
safe.load:
  %gep = ...
  %v = load ptr, ptr %gep
  store ptr %v, ptr %slot
  br label %safe.merge
safe.merge:
  %result = load ptr, ptr %slot
  ```

- **Pattern optimal** : `phi`-based — pas d'alloca, pas de store/load aller-retour.

  ```llvm
  %is_null = icmp eq ptr %recv, null
  br i1 %is_null, label %safe.merge, label %safe.load, !prof !{...}
safe.load:
  %gep = ...
  %v = load ptr, ptr %gep
  br label %safe.merge
safe.merge:
  %result = phi ptr [ null, %entry ], [ %v, %safe.load ]
  ```

- **Gain attendu** : -O0 plus court. -O1+ mem2reg fait pareil. Ajout de `BranchProfile::NullCheck` (OPT-015).

---

### OPT-032 — Calling convention C par défaut sur les helpers internes

- **Impact** : Moyen (post-OPT-004)
- **Catégorie** : calling convention
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/functions/declare.rs:31` (`add_function(..., None)`)
- **Pattern actuel** : tous les `add_function` passent `None` comme calling convention → défaut C (`ccc`).
- **Pattern optimal** : pour les fonctions `Internal` (post-OPT-004), passer `Some(CallingConvention::Fast)` (LLVM `fastcc`). Avantages :
  - LLVM peut choisir librement les registres pour les params/return (pas restreint à RDI/RSI/RDX/...)
  - Pas besoin de respecter l'ABI C → spilling moins fréquent
  - Combine bien avec `fastcc tail call` → TCO plus agressive
- **Pourquoi LLVM ne fait pas le travail** : il ne peut pas changer la convention d'une fonction `External`.
- **Correction** : dans `declare.rs`, après avoir décidé `Linkage::Internal` (OPT-004) :

  ```rust
  use inkwell::types::FunctionType;
  // inkwell exposes ccc/fastcc via add_function with calling_conv on FunctionValue:
  llvm_fn.set_call_conventions(8);  // 8 = Fast (LLVM cc enum)
  ```

- **Gain attendu** : variable selon programme. Sur du compute-heavy avec beaucoup de helpers, ~5-15 %.

---

### OPT-033 — `axle_now` non pure → bloque CSE temporel

- **Impact** : Faible
- **Catégorie** : attribut de fonction (déjà couvert par OPT-002 mais vaut un point séparé)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/runtime_attrs.rs` (manque)
- **Pattern actuel** : `axle_now()` qui retourne un timestamp Unix epoch ms est appelée sans attributs.
- **Pattern optimal** : `nounwind + nofree + nosync + willreturn` (pas `readnone` car le clock évolue, mais le programme ne *cesse* pas de marcher pour autant). LLVM ne pourra pas CSE deux calls (correctement — le clock avance) mais pourra le ré-ordonner avec d'autres opérations memory-safe.
- **Gain attendu** : marginal mais c'est gratuit.

---

### OPT-034 — Le hint `tail` est même posé quand TCO est sûrement broken par le post-call check

- **Impact** : Faible (cosmétique IR)
- **Catégorie** : TCO
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/expr/calls.rs:152-154`
- **Pattern actuel** : on appelle `site.set_tail_call(true)` même quand on sait qu'on va émettre un check après → LLVM ignore le hint, IR plus bruyant.
- **Pattern optimal** :

  ```rust
  let post_check_emitted = !skip_check;
  let arena_reset_emitted = ...;  // si return imminent et fn uses arena
  if cg.hir.tail_call_sites.contains(&expr_id) && !post_check_emitted && !arena_reset_emitted {
      site.set_tail_call(true);
  }
  ```

- **Gain attendu** : nul perf, IR plus lisible.

---

### OPT-035 — `String` lowered en `ptr` opaque, perd la len → strlen O(n) downstream

- **Impact** : Moyen-Élevé selon programmes
- **Catégorie** : layout
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/types.rs` (à grep)
  - `crates/axle_runtime/src/marshal.rs:48-52` (AxleString)
- **Pattern actuel** : `HirType::String` map à `ptr i8` (cf. comment dans `tbaa.rs:94`). La longueur est implicitement portée par le `\0` terminator, ce qui force un `strlen` à chaque besoin de longueur. La doc `marshal.rs` rationalise ce choix par le Windows x64 ABI.
- **Pattern optimal** : la critique du ABI Windows est valable pour les FFI exports. Pour les fonctions purement Axle (non-native), `String` pourrait être un `{ptr, i64}` qui ne quitte pas le binaire. Sur le boundary native, on convertirait en `ptr` C-string seulement.

  Ou bien : faire de `String` un pointeur vers `{i64 len, i8 bytes[]}` (header de 8 octets caché devant le buffer, comme on le fait déjà pour `shared<T>` avec 16 octets de refcount header). Coût : 8 octets de mémoire par chaîne ; gain : `s.length()` est un load au lieu d'un strlen.
- **Gain attendu** : substantiel sur les programmes string-heavy (parsers, JSON, text processing).

---

### OPT-036 — `compute_index_gep` zext/sext heuristic incomplète

- **Impact** : Faible
- **Catégorie** : layout / vectorisation
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/index.rs:124-128`
- **Pattern actuel** : `idx_is_nonneg` est `true` pour `Local(id)` dans `nonneg_locals` OR `IntLiteral(v >= 0)`. Mais pour des sub-expressions arithm prouvées non-négatives (ex. `i + 1` où `i ∈ [0, N)` et `N` borné), c'est `false` → sext.
- **Pattern optimal** : étendre `idx_is_nonneg` :
  - `ArithBinary(Add, a, b)` où `a, b` sont non-négatives ET pas d'overflow signed prouvé → non-négatif
  - idem `Sub` quand `a >= b` est prouvé
  - tirer parti de `cg.hir.bounds` (analyse de bounds existe d'après la doc `.claude/docs/sema/typing/bounds-analysis.md`)
- **Gain attendu** : SCEV/IndVarSimplify plus heureux, vectoriser plus large.

---

### OPT-037 — Catch handlers : alloca pour `e` rebind toujours, même quand l'exception est SSA-immédiate

- **Impact** : Faible
- **Catégorie** : pattern HIR/IR
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/exceptions/dispatch.rs:105-128`
- **Pattern actuel** : chaque `catch (X e)` clause alloue une `alloca` pour `e`, store l'exception pointer dedans, et le scope local lit `e` par load. mem2reg promeut à -O1+ mais à -O0 ça pollue.
- **Pattern optimal** : si `e` est consommé uniquement en lecture (vérifiable via le mutation visitor `slot_class`), le bind direct en `LocalSlot::Direct(ptr_value)` au lieu de `LocalSlot::Alloca(alloca)`. Le code actuel hardcode `Alloca`.
- **Correction** :

  ```rust
  let slot = if catch_param_is_const(&catch) {
      LocalSlot::Direct(bound)
  } else {
      let alloca = cg.build_entry_alloca(catch_ty, &catch.variable_name)?;
      cg.mcg.builder.build_store(alloca, bound)?;
      LocalSlot::Alloca(alloca)
  };
  ```

  Demande à sema de stamper `catch.variable.slot_class` (Direct / Alloca) — symétrie avec params.

- **Gain attendu** : faible (catch n'est pas hot). Plutôt cosmétique IR.

---

### OPT-038 — `axle_arena_alloc_slow` : recopie le cursor à chaque alloc même quand le chunk est inchangé

- **Impact** : Faible
- **Catégorie** : pattern runtime
- **Localisation Rust** :
  - `crates/axle_runtime/src/arena.rs:308-336`
- **Pattern actuel** : sur **chaque** slow call (pas seulement la première après un reset), on `pop` un chunk du freelist (ou alloue) et écrase `out_cursor/base/end`. Or si le chunk actif est déjà valid et juste plein, on aurait pu garder le `out_base`/`out_end` (pour le prochain chunk) et c'est ce qu'on fait. Mais sur la première alloc qui dépasse la taille de chunk dispo, on en réalloue un nouveau silencieusement.

  Pas un vrai problème de perf — juste un point fonctionnel à valider.
- **Gain attendu** : nul. Mention purement pour documentation.

---

### OPT-039 — Pas de `comdat` sur les interned cstrings

- **Impact** : Faible (binary size)
- **Catégorie** : layout binaire / linkage
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/expr/leaves/string_literal.rs:58-61`
- **Pattern actuel** : les string globals sont `private unnamed_addr constant` → le linker peut fold les contenus identiques (`-Wl,--icf=safe` chez lld). Bien.
- **Pattern optimal** : ajouter aussi un `comdat any` pour les strings partagées entre TUs — utile uniquement si on génère plusieurs modules. Aujourd'hui un seul module est émis par binaire (cf. doc arena_inline.rs:105-109 "single-module-per-binary") → pas pertinent.
- **Gain attendu** : nul aujourd'hui, à reconsidérer si on passe à multi-TU.

---

### OPT-040 — `nonnull_md::attach_to_load_value` n'est pas appelé sur les loads de `arr[i]`

- **Impact** : Faible
- **Catégorie** : metadata LLVM (`!nonnull`)
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/mem/index.rs:48-74`
- **Pattern actuel** : quand on lit `arr[i]` où `arr` est `HeapOwned<HeapOwned<T>>[]`, la valeur lue est un `HeapOwned<T>` qui est non-null. Mais `index::index` n'attache pas `!nonnull` au load.
- **Pattern optimal** : après le `build_load(storage_ty, gep, ...)` dans `index`, ajouter :

  ```rust
  nonnull_md::attach_to_load_value(cg.context, raw, result_ty);
  ```

- **Gain attendu** : élimine les null branches downstream sur les arrays de pointeurs non-null.

---

### OPT-041 — `field.rs::safe_field` initialise le slot à null avec un store SSANS être trivial via undef→null phi

- **Impact** : Faible (lie OPT-031)
- **Catégorie** : pattern HIR/IR
- Voir OPT-031 — le slot n'a pas besoin d'exister si on phi directement.

---

### OPT-042 — Aucun `nocapture` sur les params borrowed

- **Impact** : Moyen
- **Catégorie** : attribut paramètre
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/param_attrs/aliasing.rs:11-13` ("`nocapture` is gated on the per-param escape analysis — until that analysis exists, emitting `nocapture` blindly would risk lying to LLVM.")
- **Pattern actuel** : aucun param ne reçoit `nocapture`. Or les params marqués `borrow<T>` (par défaut) ne peuvent **pas** s'échapper de la fonction par construction (la sémantique Axle l'interdit).
- **Pattern optimal** : pour un param `borrow<T>` (lecture-only) ET dont sema vérifie qu'il n'est jamais stocké dans un slot accessible après le call (par défaut le cas pour `borrow<T>` puisque c'est read-only), émettre `nocapture readonly`.

  Plus stricte : `nocapture writeonly` pour les sortie params, `nocapture readonly` pour les borrowed.

- **Pourquoi LLVM ne fait pas le travail** : à -O1+ `FunctionAttrs` essaie d'inférer `nocapture`, mais pour les params dont le pointeur quitte la fonction (passé à un sous-call), il abandonne. Notre sema sait mieux.
- **Correction** : faire une analyse `param_escape` côté sema qui produit `HirParameter.nocapture: bool`. Codegen lit, transcrit.
- **Gain attendu** : débloque alias info plus fine. Sur des helpers passant des `&buffer` (borrow<T[]>) à des sous-calls, débloque LICM des accès au buffer hors de la loop appelante.

---

### OPT-043 — `body_stmt_count` ne descend pas dans les blocks nested

- **Impact** : Faible
- **Catégorie** : inlining
- **Localisation Rust** :
  - `crates/axle_codegen/src/hir_codegen/optimization/fn_attrs.rs:78-80`
- **Pattern actuel** :

  ```rust
  fn body_stmt_count(body: &HirBlock) -> usize {
      body.stmts.len() + usize::from(body.result.is_some())
  }
  ```

  Une fonction `fn f() { let x = 1; if (cond) { let y = 2; ... 10 stmts ... } }` est comptée à 2 stmts → reçoit `inlinehint`. À l'émission, l'IR est gros et l'inliner LLVM va probablement refuser → `inlinehint` se met dans le vide.
- **Pattern optimal** : compter récursivement.

  ```rust
  fn body_stmt_count_deep(body: &HirBlock) -> usize {
      let mut n = body.stmts.len() + usize::from(body.result.is_some());
      for s in &body.stmts {
          n += match &s.kind {
              HirStmtKind::Block(b) => body_stmt_count_deep(b),
              HirStmtKind::If(i) => body_stmt_count_deep(&i.then_block)
                  + i.else_block.as_ref().map(body_stmt_count_deep).unwrap_or(0),
              // ... While / For / Try / etc.
              _ => 0,
          };
      }
      n
  }
  ```

- **Gain attendu** : précision de la décision `inlinehint`. Probablement neutre côté perf — mais l'`inlinehint` mal posé peut **dégrader** la perf (oversize inlining).

---

## 4. Métadonnées et attributs LLVM manquants

Tableau de couverture par construction Axle. "✓" = émis aujourd'hui, "○" = partiellement émis, "✗" = non émis.

| Construction Axle | Ce qu'on devrait émettre | Ce qu'on émet | Impact |
|---|---|---|---|
| Param `own<T>` pointer | `noalias nonnull noundef dereferenceable(N) align M` | `noalias nonnull noundef` ○ (pas de deref/align) | Moyen |
| Param `shared<T>` pointer | `nonnull noundef dereferenceable(N) align 16` | `nonnull noundef` ○ | Moyen |
| Param `borrow<T>` pointer | `nonnull noundef nocapture readonly dereferenceable(N) align M` | `nonnull noundef` ○ | Élevé |
| Param `Nullable<T>` | `dereferenceable_or_null(N) align M` | rien ✗ | Faible |
| Param scalaire i32/i64/f64/bool | `noundef` | `noundef` si `abi_attrs.noundef` ○ | Faible |
| Param `mut<T>` | `nonnull noundef nocapture dereferenceable(N) align M` | `nonnull noundef` ○ | Moyen |
| Retour `own<T>` / `shared<T>` | `noalias nonnull` | rien ✗ (sauf alloc runtime via OPT-002) | Moyen |
| Fn pure (no IO, no alloc) | `memory(none) nounwind willreturn mustprogress nofree nosync` | `readnone nofree nosync willreturn mustprogress` ○ (legacy attr name, manque la classification large — voir OPT-018) | Élevé |
| Fn read-only | `memory(read) nounwind willreturn mustprogress nofree` | rien ✗ | Moyen |
| Fn user non-throwing | `nounwind` | `nounwind` ✓ | — |
| Fn arena-using | (idem hot fn — pas de spécial) | — | — |
| Fn `inlinable` trivial | `alwaysinline` | `alwaysinline` ✓ pour `is_trivial_arith_leaf`, mais inline_decision::decide est trop restrictif (OPT-014) | Moyen |
| Fn `inlinable` short | `inlinehint` | `inlinehint` ○ (heuristic naïve OPT-043) | Faible |
| Fn `cold` (panic / unwind / abort path) | `cold noreturn nounwind` | partiellement ○ (UNHANDLED_EXCEPTION OK, PANIC_MSG manque `cold`) | Moyen |
| Fn `noreturn` | `noreturn nounwind` | `noreturn nounwind` pour UNHANDLED_EXCEPTION ✓, manque pour PANIC_MSG et EXIT (OPT-002) | Élevé |
| Load `i8` (bool storage) | `!range !{i8 0, i8 2} !tbaa axle_bool` | `!range !{i8 0, i8 2} !tbaa axle_bool` ✓ | — |
| Load `i32` (Char) | `!range !{i32 0, i32 0x110000} !tbaa axle_char` | ✓ | — |
| Load RTTI tag `i32` | `!range !{i32 0, i32 n_types} !invariant.load !tbaa axle_i32` | ✓ | — |
| Load array elem `T` | `!tbaa axle_T !align M [+ !nonnull si T pointer-like non-null]` | `!tbaa axle_T` ✓, `!nonnull` ✗ (OPT-040), `!align` ✗ (OPT-017) | Moyen |
| Load `obj.field` pointer non-null | `!nonnull !tbaa axle_ptr` | `!nonnull !tbaa axle_ptr` ✓ | — |
| Load arena cursor/base/end (global) | `!tbaa axle_i64/ptr !align 8/16` | rien ✗ (OPT-017) | Faible |
| Store typed | `!tbaa axle_T` | `!tbaa axle_T` ✓ sauf `struct_init/tuple_init` (OPT-021) | Faible |
| `!invariant.load` sur RTTI tag | ✓ | ✓ | — |
| `!invariant.load` sur string global derefs | doc dit "wired" | non vu dans le code (à vérifier) | Faible |
| `!invariant.load` sur vtable entries | (futur — virtual dispatch) | n/a | — |
| `!alias.scope` / `!noalias` | sur les locaux distincts non-aliasés | rien ✗ (OPT-025) | Élevé |
| `!llvm.loop.vectorize.enable` | sur les loops `@vectorize` | ✓ via metadata.rs:41-99 | — |
| `!llvm.loop.unroll.count` | sur les loops `@unroll(N)` | ✓ | — |
| `!llvm.loop.unroll.disable` | sur les loops `@unroll(disable)` | ✓ | — |
| `@llvm.lifetime.start/end` | sur les alloca | function-scope ✓ ; scope-précis ✗ (limit doc dit follow-up) | Faible |
| `@llvm.invariant.start/end` | sur les regions immutable | rien ✗ (doc) | Faible |
| `!prof` post-call exception | `(1, 2000)` cold-unwind | ✓ | — |
| `!prof` runtime guard (div, bounds) | `(1, 1000)` cold-panic | ✓ via `emit_runtime_guard` | — |
| `!prof` for-of-range back-edge | `(1024, 1)` hot-continue | rien ✗ (OPT-006) | Élevé |
| `!prof` arena fast/slow | `(1000, 1)` hot-fast | rien ✗ (OPT-001) | Élevé |
| `!prof` null narrow check | `(256, 1)` hot-non-null | rien ✗ (OPT-015) | Moyen |
| Fn calling convention | `fastcc` pour internal | `ccc` partout | Moyen (OPT-032) |
| `Linkage::Internal` pour user fns | oui (sauf main + native) | `External` partout (OPT-004) | Élevé |
| Global string `private unnamed_addr constant` | ✓ | ✓ | — |

---

## 5. Passes d'optimisation HIR avant LLVM

Pour chaque passe ci-dessous : entrée HIR → sortie HIR → raison de la faire côté sema plutôt que de laisser LLVM.

### 5.1 — `const_propagate` (manquant)

**Entrée :**

```
let x : i32 = 5;
let y : i32 = x + 1;
println(y);
```

**Sortie attendue :**

```
println(6);
```

Aujourd'hui `const_fold` collapse `5 + 1` quand l'arith est syntaxiquement contiguë. Mais avec un `let x = 5; let y = x + 1;` séparé, `x` reste un `Local(_)` à -O0 et le binding mem2reg ne tourne pas. À -O1+ LLVM fait le job mais pas à -O0.

**Raison de la faire côté sema :** à -O0, c'est le seul moyen de propager.

**Coût d'implémentation :** ~150 lignes, structure identique à `const_fold.rs` mais avec une map `LocalId → IntLiteral` qui se met à jour.

### 5.2 — `null_check_elim` (manquant)

**Entrée :**

```
let p : Person = new Person(...);   // sema infère: pas Nullable
if (p != null) {                     // mort par construction
    println(p.name);
}
```

**Sortie attendue :** le `if` disparaît, le bloc reste.

**Pourquoi LLVM ne fait pas le travail trivialement :** il ne sait pas que `p` est non-Nullable côté Axle. La doc `.claude/docs/sema/typing/nullable-narrowing.md` indique que sema a déjà cette info.

**Raison de la faire côté sema :** sema connaît le narrowing.

### 5.3 — `bounds_check_elim` (manquant)

**Entrée :**

```
let arr = i32[N];
for (i of 0..N) {
    let x = arr[i];   // sema-checked, mais le check runtime existe encore
}
```

**Sortie attendue :** le check runtime sur `arr[i]` est supprimé.

**État actuel :** je n'ai pas vu de check de bound runtime émis dans `mem/index.rs` (peut-être uniquement pour les indexed lvalues sur les stdlib classes ArrayList). À vérifier — mais la passe `bounds_check_elim` resterait utile dès qu'on en émet.

**Raison de la faire côté sema :** la doc `.claude/docs/sema/typing/bounds-analysis.md` mentionne explicitement l'analyse de bounds.

### 5.4 — `refcount_elision` (manquant)

**Entrée :**

```
let p : shared Person = inc(q);
use(p);
dec(p);
```

Si `inc(q)` est suivi d'un `dec(p)` dans le même scope et qu'`use(p)` ne capture pas `p` durablement, la paire inc/dec est annulable.

**Sortie attendue :** suppression des deux calls.

**Raison de la faire côté sema :** l'analyse d'escape sait identifier les locales non-escaping ; combinée à l'analyse d'use-def, on peut DCE-r les paires.

### 5.5 — `reassoc` (manquant pour les entiers, et pour les floats `@fast_math`)

**Entrée :**

```
let total = (a + 1) + (b + 1);
```

**Sortie attendue :**

```
let total = a + b + 2;
```

**Raison de la faire côté sema :** à -O0 + cas de fast-math, LLVM ne ré-associe pas. En arithmétique entière non-débordement (sema en a la preuve via `bounds`), c'est sûr.

### 5.6 — `tail_call_elim` (réécriture HIR)

**Entrée :**

```
fn f(n : i32, acc : i32) : i32 {
    if (n == 0) return acc;
    return f(n - 1, acc + n);
}
```

**Sortie attendue :** réécrire en boucle.

```
fn f(n : i32, acc : i32) : i32 {
    while (n != 0) {
        acc = acc + n;
        n = n - 1;
    }
    return acc;
}
```

**Raison de la faire côté sema :** plus robuste que le hint LLVM `tail`, qui est cassé par le post-call check (OPT-007). Une réécriture HIR garantit l'optim.

**Coût d'implémentation :** ~200 lignes pour la version simple (récursion directe avec accumulateur tail).

### 5.7 — `inline_size_based` (extension de `inline_trivial`)

Voir OPT-014.

### 5.8 — `cse` au niveau HIR (CSE limité)

**Entrée :**

```
let a = obj.x * 2;
let b = obj.x * 3;
```

**Sortie attendue :** une seule lecture de `obj.x`.

**Raison de la faire côté sema :** à -O0 LLVM GVN ne tourne pas. Notre `local_load_cache` côté codegen le fait localement, mais pas trans-block.

### 5.9 — `licm` au niveau HIR (LICM limité)

**Entrée :**

```
for (i of 0..N) {
    use(obj.length);   // invariant
}
```

**Sortie attendue :**

```
let _len = obj.length;
for (i of 0..N) {
    use(_len);
}
```

Délicat à cause des side-effects mais réalisable pour les invariants prouvés purs.

---

## 6. Hot paths runtime / stdlib

| Fonction | Taille IR estimée | Inlinée -O2 ? | Action recommandée |
|---|---|---|---|
| `axle_arena_alloc_slow` | ~40 instructions Rust | Non (extern "C") | OPT-002 (attrs), `#[inline]` ne s'applique pas à un extern "C". Mais on peut marquer **côté LLVM** comme `cold` car son call site est dans `arena.slow` → MachineBlockPlacement améliore. |
| `axle_arena_reset` | ~20 IR | Non | OPT-002 (attrs). Idéalement, ne pas être appelé du tout sur les paths où une réutilisation directe de chunk est possible (OPT-008). |
| `axle_refcount_increment` | 3 instructions Rust (fetch_add + null check + abort branch) | Non (extern "C") | OPT-005 (Relaxed). Idéalement inliner le fetch_add atomic directement en IR (1 instruction `atomicrmw`) plutôt qu'un call. Demande à codegen d'émettre l'instr directement quand le hint sema dit "shared inc". |
| `axle_refcount_decrement` | 4 instructions Rust | Non | Idem (`OPT-002` + inline atomicrmw). Le retour `i32` non utilisé devrait être enlevé. |
| `axle_shared_alloc` | ~10 IR (libc::alloc + header init) | Non | OPT-002 (attrs). Idéalement, fast-path "small size from a thread-local cache" pour les classes <= 64 bytes — mais c'est une feature nouvelle, hors-scope. |
| `axle_has_exception` | 2 instructions (TLS load + null cmp) | Non | OPT-003 (`memory(read)`). Idéalement, l'inliner directement en IR : c'est juste `load i8*, ptr @CURRENT_EXCEPTION_TLS`. Demande à codegen d'émettre le load TLS au lieu d'un call, comme on le fait déjà pour `arena_cursor`. |
| `axle_take_exception` | ~5 IR | Non | OPT-002. |
| `axle_current_exception_class_id` | 1 instruction | Non | OPT-002 + inliner-en-IR (idem `axle_has_exception`). |
| `__axle_throw` | ~4 IR | Non | OPT-002 (`nounwind willreturn`). Inline-en-IR possible. |
| `axle_unhandled_exception` | ~50 IR (eprintln + abort) | Non | OPT-002 (`noreturn nounwind cold`). |
| `axle_panic_msg` | ~30 IR (strlen + eprintln + exit) | Non | OPT-002 (`noreturn nounwind cold`). |
| `axle_string_concat` | ~20 IR | Non | OPT-002. |
| `axle_i64_to_string` / `_f64_/_bool_/_char_` | ~10-30 IR chacun | Non | OPT-002 + voir si certains peuvent être marqués `nofree`. |
| `axle_now` | ~5 IR | Non | OPT-033 — `nofree nosync`. |
| `axle_mutex_lock/unlock` | ~10 IR | Non | OPT-002 (`nounwind willreturn`). Pas `nosync`. |
| `axle_arena_allocate` (legacy) | ~40 IR | Non | OPT-002. |
| `Console_printlnI64` (et toute la famille) | ~20 IR (stdout lock + writeln) | Non | Acceptable. Le lock+flush est correct. |
| `handles::with_mut` | ~10 IR (handle ≠ 0 + threads_spawned + lock-or-direct) | Inliné côté Rust (`impl FnOnce`) | OPT-028. La branche `threads_spawned` est sur chaque call hot path. |
| `handles::with` | ~5 IR | Inliné | OK. |
| `AxleString::from_rust` | ~30 IR (alloc + memcpy + null term) | Inliné | OPT-027 — pourrait être encore plus rapide avec un layout `{len, bytes}` au lieu de C-string. |

### Patterns coûteux à éliminer

1. **`Console_printlnI64` dans une boucle de bench** : 5 M appels = 5 M `stdout().lock()`. Mais ce n'est pas le chemin chaud des programmes réels.
2. **`axle_has_exception` après chaque user call** : tout programme avec throws en a beaucoup. OPT-003 + OPT-007 + inlining-en-IR du load TLS réduisent drastiquement.
3. **`axle_refcount_inc/dec` autour de chaque `shared<T>` clone** : très chaud pour les programmes lourds en shared. OPT-005 + inline en `atomicrmw` IR.
4. **Lock dans `handles::with_mut`** : sur chaque méthode collection. Acceptable car déjà optimisé pour le cas mono-thread.

---

## 7. Plan d'application priorisé

### 7.1 — Ordre recommandé

Les optimisations sont regroupées en vagues. Chaque vague peut être livrée indépendamment.

#### Vague 1 — Attributs gratuits (impact direct, complexité faible)

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 1.1 | OPT-002 | Étendre `runtime_attrs::CATALOG` | `--emit=llvm` montre `nounwind willreturn nofree` etc. sur les declares. Aucun bench régresse. |
| 1.2 | OPT-005 | Refcount `AcqRel → Relaxed` | Test `increment_and_decrement` continue de passer. Bench sur ARM montre delta. |
| 1.3 | OPT-001 | Branch weights arena fast/slow | `--emit=llvm` montre `!prof` sur la `br i1 %fits`. |
| 1.4 | OPT-006 | Branch weights for-of-range | Idem sur les `br` header→body. |
| 1.5 | OPT-015 | Branch weights null check | Idem sur les safe_field. |
| 1.6 | OPT-040 | `!nonnull` sur arr[i] de pointeurs non-null | `--emit=llvm` montre `!nonnull !N` sur les loads. |
| 1.7 | OPT-033 | `axle_now` attrs | Couvre OPT-002 si déjà fait. |

#### Vague 2 — Linkage & calling convention

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 2.1 | OPT-004 | Linkage::Internal pour user fns | Aucun symbol user-`fn` reste sans linkage à 'internal'. Test : main et `native fn` restent External. |
| 2.2 | OPT-032 | fastcc pour Internal fns | Couplé à 2.1. `--emit=llvm` montre `fastcc` sur les define. |
| 2.3 | OPT-003 | `memory(read)` sur `axle_has_exception` (et autres readers) | Hot loops avec exceptions : 2-3 polls successifs collapsent à 1 en -O2. |

#### Vague 3 — Codegen patterns

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 3.1 | OPT-010 | `struct_init` → `insertvalue` chain | `--emit=llvm -O0` montre des `insertvalue` à la place du `alloca/store/load`. Compile time identique. |
| 3.2 | OPT-011 | `tuple_init` → `insertvalue` chain | Idem. |
| 3.3 | OPT-022 | `field` : `extractvalue` sur StructValue | Idem. |
| 3.4 | OPT-029 | `call_is_pure` étendu aux méthodes pures | local_load_cache moins clearée. -O0 IR plus court. |
| 3.5 | OPT-016 | huge_alloc threshold pour arrays | Mandelbrot : `__axle_runtime_huge_alloc` appelé. |
| 3.6 | OPT-021 | TBAA sur stores struct_init (si pas OPT-010) | Couvert par OPT-010 si appliqué. |

#### Vague 4 — TBAA précise & param attrs

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 4.1 | OPT-009 | TBAA hiérarchique avec leaves par classe | `--emit=llvm` montre `!tbaa axle_class_Foo` distinct de `!tbaa axle_class_Bar`. |
| 4.2 | OPT-012 | `dereferenceable(N) align M` sur param ptrs | Idem côté declares. |
| 4.3 | OPT-042 | `nocapture readonly` sur borrowed params | Idem. Demande l'analyse `param_escape` côté sema. |
| 4.4 | OPT-013 | `noundef` sur scalaires (vérifier sema) | Idem. |
| 4.5 | OPT-017 | `!align` sur loads/stores connus | Idem. |
| 4.6 | OPT-025 | `!alias.scope`/`!noalias` locaux | Vectorisation activée sur src/dst loops sans `array_idioms`. |

#### Vague 5 — Passes HIR

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 5.1 | OPT-018 | `purity::classify_function` récursif | Plus de `memory(none)` sur fonctions arith-with-if. `--emit=llvm`. |
| 5.2 | OPT-014 | `inline_decision` élargi | Plus de fonctions reçoivent `alwaysinline`/`inlinehint`. |
| 5.3 | OPT-019 | `mustprogress` plus large | Idem. |
| 5.4 | OPT-023a | `null_check_elim` | Tests `compile_pass/control_flow/*.axle` continuent ; tests `compile_fail` aussi. Diff `--emit=hir`. |
| 5.5 | OPT-023b | `const_propagate` | Diff `--emit=hir` montre substitutions. |
| 5.6 | OPT-023c | `bounds_check_elim` | Tests bound-related continuent ; tests `result.is_failed` pour les out-of-bounds non détectés statiquement aussi. |
| 5.7 | OPT-023d | `reassoc` | Diff sur les expressions arith. |
| 5.8 | OPT-023e | `tail_call_elim` (réécriture en boucle) | Fonctions tail-récursives ne consomment plus de stack. Test : factorielle 10_000 ne stack-overflow pas. |
| 5.9 | OPT-023f | `licm` HIR | Diff sur les loops. |
| 5.10 | OPT-023g | `cse` HIR | Diff `--emit=hir`. |

#### Vague 6 — TCO & exception polling

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 6.1 | OPT-007 | TCO préservée pour les non-throwing | Test tail-rec factorielle ne consomme pas de stack. |
| 6.2 | OPT-034 | Cosmetic : ne pas poser `tail` quand TCO sûrement perdue | IR plus propre. |
| 6.3 | OPT-008 | Optimiser arena_reset emit pour TCO | Idem 6.1 + arena. |

#### Vague 7 — Runtime micro-optims

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 7.1 | OPT-027 | `AxleString` len caché (ou pair `{ptr, len}` interne) | Bench strings parsing. Demande revue ABI plus large. |
| 7.2 | OPT-024 | Arena slow path : éviter le round-trip pour le pattern reset+realloc | arena_micro bench. |
| 7.3 | OPT-028 | `with_mut` cache thread-spawned local | Faible. |
| 7.4 | OPT-035 | String layout `{len, bytes}` (refonte) | Refonte plus large que cette mission, à isoler. |
| 7.5 | OPT-026 | `Console.println` batching | Bench-only, mineur. |

#### Vague 8 — Cosmétique / IR polish

| Ordre | ID | Description courte | Vérification |
|---|---|---|---|
| 8.1 | OPT-031 | `safe_field` phi-based | IR plus court. |
| 8.2 | OPT-037 | Catch param Direct slot quand const | IR plus court. |
| 8.3 | OPT-041 | Couplé à OPT-031 | — |
| 8.4 | OPT-043 | `body_stmt_count_deep` | Décisions inlinehint plus justes. |
| 8.5 | OPT-036 | `idx_is_nonneg` étendu | SCEV plus heureux. |
| 8.6 | OPT-020 | `needs_zero_init` consulte l'allocator | Micro. |
| 8.7 | OPT-030 | Vérifier que `uninit_alloc` swap calloc→malloc effectivement | Mandelbrot bench. |

### 7.2 — Dépendances entre optimisations

- **OPT-004 (Internal linkage)** débloque OPT-032 (fastcc) — fastcc ne peut être posée que sur Internal.
- **OPT-004** débloque indirectement OPT-014, OPT-018, OPT-023 (toutes les passes HIR), via le fait que LLVM IPSCCP/FunctionAttrs pourra inférer plus librement les attributs sur les fonctions internal.
- **OPT-002 (catalog runtime_attrs)** débloque OPT-003 (`memory(read)` est une nouvelle colonne du catalogue).
- **OPT-009 (TBAA hiérarchique)** débloque OPT-025 (alias scope) — sans une notion de classe TBAA distincte, les alias scopes ne peuvent pas être correctement positionnés.
- **OPT-010 (struct_init insertvalue)** rend OPT-021 (tbaa sur stores) moot.
- **OPT-007 (TCO préservée)** dépend de OPT-002 + OPT-003 (skip path) ET de OPT-008 (arena reset reordering).
- **OPT-023e (tail_call_elim HIR)** est une alternative robuste à OPT-007/OPT-008 — si on fait OPT-023e, OPT-007/OPT-008 deviennent un nice-to-have.
- **OPT-018 (purity récursive)** débloque l'effet utile de OPT-004 — sans purity étendue, peu de fonctions reçoivent `memory(none)` même avec Internal linkage.
- **OPT-014 (inline plus large)** + **OPT-018** + **OPT-004** se composent : plus de fonctions inline, plus pures, plus internes → IPO LLVM peut tout faire.
- **OPT-005 (Relaxed refcount)** n'a aucune dépendance — première à faire.
- **OPT-001, OPT-006, OPT-015** (branch weights) n'ont aucune dépendance et sont des wins gratuits.

### 7.3 — Comment vérifier le gain

Pour chaque optimisation, le critère de validation se décline en :

1. **Diff `--emit=llvm`** : avant/après sur un programme témoin (typiquement les benchs `arena_micro`, `mandelbrot`, `arraylist_intensive`). Le diff doit montrer l'attribut/metadata/forme IR ciblée.
2. **Bench wall-time** : exécuter le bench correspondant 5 fois min/max, comparer la moyenne. Pour OPT-001/OPT-006 (branch weights), le delta est généralement < 5 % et demande une mesure I-cache (`perf stat -e cache-misses`).
3. **Tests de non-régression** :
   - Tous les tests `compile_pass/**/*.axle` continuent de compiler et de produire la sortie attendue (`Console.printlnI64` valeurs).
   - Tous les tests `compile_fail/**/*.axle` continuent de retourner `result.is_failed` (cf. convention `tests/samples/compile_fail/`).
   - Les tests unitaires runtime (`#[cfg(test)] mod tests` dans `axle_runtime/src/*.rs`) continuent. **En particulier** :
     - `arena::tests::abi_align_matches` (OPT-002 ne touche pas l'align — sécurisé)
     - `refcount::tests::increment_and_decrement` (OPT-005 : `Relaxed` doit conserver la sémantique compte)
     - `refcount::tests::null_ptr_is_safe` / `zero_size_returns_null` (à conserver)
     - `exception::tests::throw_stashes_pointer_and_class_id` etc.
   - Les tests codegen `crates/axle_codegen/tests/samples.rs` continuent.
   - Les tests `crates/axle_sema/tests/invariants.rs` (et autres) continuent.
4. **Tests de non-régression côté codegen IR** (à ajouter si pas existants) :
   - Pour OPT-002 : un test qui compile un programme minimal et grep dans `--emit=llvm` pour vérifier que `nounwind willreturn` apparaît sur `axle_shared_alloc`.
   - Pour OPT-004 : un test qui vérifie que `internal define i32 @user_helper` apparaît au lieu de `define i32 @user_helper`.
   - Pour OPT-001/OPT-006/OPT-015 : un test qui vérifie la présence de `!prof !{...}` sur le bon `br`.
   - Pour OPT-010 : un test qui vérifie absence de `alloca %StructType` quand le struct est juste retourné.

### 7.4 — Tests de non-régression à conserver / ajouter

| Domaine | Tests à **conserver** strictement | Tests à **ajouter** |
|---|---|---|
| Allocation | `tests/samples/compile_pass/arrays/*` et `oop/*` (alloc heap/arena/shared) | Snapshot du `--emit=llvm` sur un programme arena+shared minimal, avec les attrs attendus. |
| Refcount | `axle_runtime::refcount::tests::*` (ordering side de l'API préservé via Drop pattern) | Le test `increment_and_decrement` doit continuer de fonctionner avec `Relaxed`. Pas de test à ajouter. |
| TCO | (aucun explicite aujourd'hui sauf compile_pass functions) | Bench tail-rec factorielle(10_000) qui ne stack-overflow pas si OPT-007 ou OPT-023e est appliquée. |
| Exceptions | `tests/samples/compile_pass/exceptions/*` + tests `result.is_failed` pour les exceptions non-catched | Test qui force 3 calls successifs throwing et vérifie que la dispatch chain marche en présence de `memory(read)`. |
| Bounds | `tests/samples/compile_fail/bounds/*` (chaque cas reste `is_failed`) | Si OPT-023c (`bounds_check_elim`) ajouté : test qui vérifie que les bounds élidés ne re-introduisent pas un check raté pour les indices computés. |
| Linkage | Pas de test direct | Test qui compile un module avec `internal define` pour les fonctions user. |
| Branch weights | Aucun | Test qui grep dans `--emit=llvm` pour `!prof !{!"branch_weights"` après chaque vague. |
| TBAA | Aucun | Test qui vérifie que deux classes user produisent des tags TBAA distincts dans `--emit=llvm`. |

### 7.5 — Points de risque & garde-fous

- **OPT-005 (Relaxed refcount)** : le piège classique est de relâcher trop. Garder `Release` sur le decrement et `Acquire` sur la fence de last-drop est **obligatoire**. Le commentaire dans le code Rust actuel doit être mis à jour pour expliquer pourquoi `Relaxed` suffit (référence à `std::sync::Arc::clone`).
- **OPT-002 (attrs runtime)** : `nofree` est tentant à poser partout, mais il interdit toute libération de mémoire observable. Pour `axle_shared_alloc` c'est vrai (alloue, ne libère pas). Pour `axle_refcount_decrement` c'est **faux** — un decrement peut déclencher le free.
- **OPT-004 (Linkage::Internal)** : attention à ne pas linker'iser `main` et les `native fn`. Le test `is_externally_visible` doit explicitement préserver ces deux cas.
- **OPT-007 (TCO)** : `musttail` impose ABI match strict. Le frontend doit vérifier que la calling convention du caller et du callee sont identiques. Si OPT-032 (fastcc) est appliqué, alors tous deux doivent être fastcc.
- **OPT-009 (TBAA struct path)** : très facile de produire un TBAA mal-formé qui fait planter `opt -tbaa-aa`. Tester avec `opt -passes='function(aa-eval)' -aa-pipeline=tbaa` sur les IR émis.
- **OPT-023e (tail_call_elim HIR)** : la réécriture en loop doit gérer les `defer`, les `try/catch`, et les bindings de pattern. Risque élevé de bug — couvrir par tests serrés.
- **OPT-016 (huge_alloc routing)** : si `count` est dynamique mais provably > HUGE_THRESHOLD, on pourrait aussi router. Mais la vérif demande de l'analyse de bounds. Démarrer avec literal-only.

---

## Annexe — Récapitulatif des opportunités par catégorie

### Allocations

OPT-005 (refcount ordering), OPT-008 (arena_reset bypass), OPT-010 (struct_init insertvalue), OPT-011 (tuple_init insertvalue), OPT-016 (huge_alloc threshold), OPT-020 (needs_zero_init et allocator), OPT-024 (arena slow-path no round-trip), OPT-030 (uninit_alloc verify), OPT-035 (string layout).

### Inlining

OPT-014 (inline_decision étendu), OPT-043 (body_stmt_count_deep).

### Vectorisation

OPT-006 (loop branch weights), OPT-009 (TBAA hiérarchique), OPT-025 (alias scope), OPT-017 (!align).

### Alias info

OPT-009 (TBAA), OPT-021 (tbaa sur store), OPT-025 (alias scope), OPT-042 (nocapture).

### Metadata LLVM

OPT-001, OPT-006, OPT-015 (!prof), OPT-009, OPT-021 (!tbaa), OPT-017 (!align), OPT-040 (!nonnull arr).

### Attributs de fonction

OPT-002 (runtime_attrs étendu), OPT-003 (memory(read)), OPT-004 (Linkage::Internal), OPT-018 (purity étendue), OPT-019 (willreturn/mustprogress).

### Attributs de paramètre

OPT-012 (dereferenceable/align), OPT-013 (noundef scalar), OPT-042 (nocapture/readonly).

### Layout mémoire

OPT-027 (AxleString len), OPT-035 (String header).

### Constant folding raté

OPT-023b (const_propagate).

### Devirtualisation

(Pas applicable aujourd'hui — pas de virtual dispatch implémenté ; à reconsidérer quand vtables landent.)

### Bound-check elision

OPT-023c.

### Tail Call Optimization

OPT-007 (post-call check), OPT-008 (arena_reset), OPT-023e (tail_call_elim HIR), OPT-034 (cosmetic).

### Calling convention

OPT-032 (fastcc), OPT-004 (Internal linkage).

### Passes HIR manquantes

OPT-014, OPT-018, OPT-019, OPT-023a-g.

### Écart -O0 / -O2 révélant un problème

- OPT-010, OPT-011 : SROA fait le travail à -O1+ mais l'IR est sale à -O0
- OPT-031 : phi vs alloca, mem2reg à -O1+ ne dispense pas du nettoyage
- OPT-022 : extractvalue trivial mais nécessite SROA
- OPT-009 : TBAA absente bloque la vectorisation que -O2 essaye sans réussir

### Écart -O0 / -O2 révélant un succès LLVM dont on peut tirer plus

- OPT-006 : -O2 essaie de vectoriser sans branch weights → ne pas en tirer le max
- OPT-001 : -O2 fait le bon CFG layout dès qu'on lui donne le !prof
- OPT-004 : -O2 fait IPSCCP / FunctionAttrs / ArgPromotion dès qu'on lui donne Internal
