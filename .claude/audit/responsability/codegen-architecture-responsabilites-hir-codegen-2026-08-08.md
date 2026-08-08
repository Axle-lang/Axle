# Rapport 4 — `axle_codegen` : architecture, responsabilités, `hir_codegen`

> Périmètre : `crates/3-codegen/axle_codegen/src/**`, hors kernel codegen et
> hors métadonnées LLVM (rapport 5). Branche `enrichssment`.
> Antécédent : `.claude/roadmap/responsibility-audit.md` §P2/§P3 — ce rapport
> **approfondit et élargit**, il ne recopie pas.
> Index du chantier : `.claude/audit/responsability/00-index-chantier-responsabilite-2026-08-08.md`.

---

## Périmètre & méthode

### Ce que ce rapport possède

| Zone | Chemin |
|---|---|
| Lowering HIR→IR | `src/hir_codegen/{expr,stmt,ops,builtins,vector_builtins}` |
| Mémoire & agrégats | `src/hir_codegen/{mem,aggregates,alloc,assignment}` |
| Contrôle & effets | `src/hir_codegen/{loops,exceptions,concurrency,closures,functions,runtime}` |
| Porteurs d'état | `src/hir_codegen/ctx/**` |
| Racine `hir_codegen` | `types.rs`, `decl_types.rs`, `slot.rs`, `spill.rs`, `nullable.rs`, `rtti_tag.rs`, `array_storage.rs`, `exit.rs`, `termination.rs`, `mod.rs` |
| Pilote & sortie | `src/compiler/**`, `src/binary/**`, `src/post_link.rs`, `src/bitcode_link.rs` |
| Socle | `src/lib.rs`, `src/config.rs`, `src/target.rs`, `src/abi_resolver.rs`, `src/labels.rs`, `src/error/**` |

### Ce qui appartient au rapport 5 (non traité ici)

`src/hir_codegen/optimization/**` (attributs LLVM, intrinsics, métadonnées,
TBAA, `runtime_attrs.rs`) et `crates/3-codegen/axle_codegen_kernel/**`.
Les renvois y sont explicites quand un constat les touche.

### Méthode

1. Lecture intégrale des 228 `.rs` du crate (fichiers de test exclus des
   verdicts mais lus pour juger de la couverture).
2. Balayages mécaniques sur l'arbre de production (`tests.rs`, `*_tests.rs`,
   `src/tests/` écartés) : `.unwrap()`, famille `panic!`, `.expect(`,
   `Span::dummy`, `format!` de label, `ends_with`/`starts_with`/`== "…"` sur un
   nom, `print_to_string`, `_ =>` fourre-tout, `fn(&Hir…) -> scalaire`.
3. Confrontation de chaque site au contrat : **le fait est-il déjà connu de
   sema ?** Si oui, codegen ne doit pas le recalculer — il lit un champ.

### La grille de verdict

| Verdict | Définition |
|---|---|
| `transcrit` | Ne lit que des champs déjà stampés, émet. Aucune décision de forme. |
| `décide` | Prend au moins une décision de forme (classification, seuil, routage) que sema devrait avoir stampée. |
| `mixte` | Majoritairement transcription, avec un ou deux sites de décision isolés. |
| `à découper` | Indépendamment du verdict précédent : dépasse 450 lignes de production ou porte plusieurs responsabilités. |

### Les trois questions posées à chaque fichier

```
   ┌─ Q1 : d'où vient le fait qu'il utilise ?
   │        champ HIR stampé ────────────────▶ transcrit
   │        forme d'un HirType ──────────────▶ décide   (redérivation)
   │        nom d'un symbole / suffixe ──────▶ décide   (le pire cas)
   │        seuil local / heuristique ───────▶ décide
   │
   ├─ Q2 : ce fait est-il déjà porté ailleurs ?
   │        oui, sur le HIR ─────────────────▶ miroir  (CONV-004)
   │        oui, dans une autre fonction ────▶ doublon
   │
   └─ Q3 : que se passe-t-il si les deux divergent ?
            IR invalide ────────────────────▶ P1
            double-free / fuite / UB ───────▶ P0
```

---

## Cartographie exhaustive

228 fichiers `.rs`, 50 728 lignes. Les modules de test (`tests.rs`, `*_tests.rs`,
blocs `#[cfg(test)] mod`) sont lus mais ne portent pas de verdict.
Colonne « lignes » : `total` ou `prod / total` quand un bloc de test inline
change le chiffre qui compte pour CONV-017.

### Socle du crate (racine `src/`)

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `lib.rs` | 269 | Surface publique, init LLVM par triple, `pin_module_layout` / `pin_reloc_flags`, cache de datalayout | transcrit |
| `config.rs` | 206 | `OptLevel` : seuils de passes, spec de pipeline, `wants_*` | transcrit |
| `target.rs` | 213 | `TargetSpec` / `Arch` / `Platform`, triples, `from_triple_str` | transcrit |
| `abi_resolver.rs` | 233 | Rôle interne → symbole LLVM ; `resolve_runtime(&str)` | **décide** (C3) |
| `labels.rs` | 1052 / 1401 | 491 constantes `LL_*` + 48 fabriques `ll_*` | transcrit — allowlisté, **à découper** |
| `post_link.rs` | 275 | `internalize` · `prune_dead_externals` · partition de sections | transcrit |
| `bitcode_link.rs` | 117 | Lecture d'un blob `.bc` depuis un fichier | transcrit |
| `tests.rs` | 831 | Suite de tests du crate | — |

### `compiler/` — piloter une compilation

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `compiler/mod.rs` | 344 | Le builder `Compiler` et ses points d'entrée | transcrit |
| `compiler/pipeline.rs` | 419 / 486 | `compile_module` → `prepare_user_module`, machines cibles, `run_passes`, `verify_module` | transcrit |
| `compiler/emit.rs` | 303 | Émission IR texte / bitcode / objet, chronométrage | transcrit |

### `binary/` — produire un artefact

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `binary/mod.rs` | 28 | Câblage | transcrit |
| `binary/object.rs` | 384 | Module → `.o`, machine d'émission, tempdir RAII | transcrit |
| `binary/linker.rs` | 409 / 637 | Sélection du linker par cible, drive `lld-link` / `cc -fuse-ld=lld` | transcrit — **à découper** |
| `binary/linker/flags.rs` | 134 | Drapeaux de link par plateforme | transcrit |
| `binary/lib_lookup.rs` | 179 | Recherche des staticlibs runtime / stdlib | transcrit |

### `error/` — diagnostics

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `error/mod.rs` | 204 | `CodegenError` (5 variantes) + constructeurs + `From<IrError>` | transcrit — `span()`/`hint()` morts (C9) |
| `error/msg/mod.rs` | 44 | Index plat des huit sous-modules | transcrit |
| `error/msg/invariants.rs` | 540 / 724 | Violations d'invariant sema↔codegen + constantes `Unsupported` | transcrit — allowlisté |
| `error/msg/builtin.rs` | 410 | Builtin / système / printf / spawn / await | transcrit |
| `error/msg/linker.rs` | 359 | PassManager / linker / bitcode / objet | transcrit |
| `error/msg/exception.rs` | 256 | `throw` / `free` / `?.` / `Namespace::variant` | transcrit |
| `error/msg/runtime.rs` | 96 | Runtime / ABI / `super` / `self` | transcrit |
| `error/msg/layout.rs` | 85 | Tables d'id, layouts de struct | transcrit |
| `error/msg/gate_violations.rs` | 73 | Formes qu'une porte sema aurait dû rejeter | transcrit |
| `error/msg/cast.rs` | 49 | Cast / coercion | transcrit |

### `hir_codegen/` racine

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `hir_codegen/mod.rs` | 235 | Câblage + points d'entrée `compile_hir_to_module*` + 6 alias de modules | transcrit — alias (C10) |
| `hir_codegen/types.rs` | 417 / 512 | `HirType` → type LLVM, cache ; `is_pointer_class_param` | **mixte** (C18) |
| `hir_codegen/decl_types.rs` | 182 | Passe 1 : déclaration des structs LLVM, ordre topologique | transcrit |
| `hir_codegen/rtti_tag.rs` | 137 | Emplacement du slot `__type_id` (tête / queue / absent) | **mixte** (C19) |
| `hir_codegen/nullable.rs` | 124 | `T \| null` scalaire → struct taggé | transcrit |
| `hir_codegen/array_storage.rs` | 107 | `bool` i1 ↔ i8 aux frontières de tableau | transcrit |
| `hir_codegen/slot.rs` | 109 / 180 | `LocalSlot` / `ParamSlot` | transcrit |
| `hir_codegen/spill.rs` | 33 | Valeur → pointeur | transcrit |
| `hir_codegen/exit.rs` | 240 | `emit_function_exit` — la chaîne de sortie propre | **mixte** (C15, C21) |
| `hir_codegen/termination.rs` | 57 | `current_block_is_terminated` / `branch_if_live` | transcrit |

### `hir_codegen/ctx/` — porteurs d'état

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `ctx/program_codegen.rs` | 437 / 724 | `ProgramCodegen` + `ModuleCg`, driver 3 passes, `should_skip_body_emission` | transcrit |
| `ctx/emit_state.rs` | 436 / 453 | `EmitState` = `BindingState` + `ScopeStacks` + `BlockCaches` | **mixte** — miroirs (C7) |
| `ctx/cache_api.rs` | 450 | API des caches CSE (load / heap-ptr / GEP / arith / cast) | transcrit — **pile à la limite** |
| `ctx/cleanup_chain.rs` | 303 / 407 | Flush cleanup / defer / ffi-string / finally, `push_loop_context` | transcrit |
| `ctx/llvm_helpers.rs` | 263 | `cg.ir()`, `typed_load` / `typed_store`, `loaded_pointer_alignment` | **mixte** (C18) |
| `ctx/resolve.rs` | 206 | Résolution fonction / méthode / local / param | transcrit |
| `ctx/block_caches.rs` | 147 | `BlockCacheRegistry::rotate_for_new_block` — 9 caches énumérés à la main | transcrit (rapport 5 pour `BlockScopedCache`) |
| `ctx/cache_api_array_spill.rs` | 125 | Cache du spill d'argument tableau statique | transcrit |
| `ctx/attr/api.rs` | 104 | `MemoryEffect` → `MemoryEffectSpec` | transcrit |
| `ctx/local_index.rs` | 103 | Index O(1) `LocalId` → position (non-miroir, justifié) | transcrit |
| `ctx/cache_keys.rs` | 87 | `CastCacheKey` / `ArithCacheKey` / `GepCacheKey` | transcrit |
| `ctx/emit_fn_ctx.rs` | 67 | Garde RAII de reset par fonction | transcrit |
| `ctx/predicates.rs` | 54 | `is_stdlib_handle` / `is_thread_local_shared` / `callee_may_throw` | transcrit |
| `ctx/cleanup/unwind_chain.rs` | 54 | Séquence canonique d'unwind + `is_empty` | transcrit — dupliquée (C21) |
| `ctx/mod.rs` | 49 | Câblage | transcrit |
| `ctx/attr/names.rs` | 46 | Constantes `allockind` / `alloc-family` | transcrit |
| `ctx/module_target.rs` | 38 | Pin triple / datalayout avant toute IR | transcrit |
| `ctx/cleanup/mod.rs` | 38 | Câblage | transcrit |
| `ctx/runtime_attrs.rs` | 36 | Shim vers le catalogue `optimization::runtime_attrs` | transcrit |
| `ctx/cleanup/dispatch.rs` | 35 | Dispatcher exhaustif `Cleanup` | transcrit |
| `ctx/attr/mod.rs` | 20 | Câblage | transcrit |

### `hir_codegen/expr/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `expr/casts.rs` | 270 / 710 | Lowering `Cast` par `CastKind` stampé | transcrit |
| `expr/args.rs` | 481 | Vecteurs d'arguments, ABI tableau-par-pointeur, `assume` non-négatif ⌘ | transcrit |
| `expr/match_expr.rs` | 393 / 470 | Lowering `match` (chaîne de compares), dispatch sur `HirPattern` | transcrit |
| `expr/control.rs` | 348 | Ternaire / if-expr / block-expr / `??`, diamants CFG | transcrit |
| `expr/range_value.rs` | 112 / 302 | `Range` en valeur, const-fold | transcrit |
| `expr/dispatcher.rs` | 279 | ⌘ routeur exhaustif `HirExprKind` — n'émet rien | transcrit |
| `expr/strings.rs` | 121 / 280 | `StringConcat` binaire / variadique | transcrit |
| `expr/calls.rs` | 272 | Lowering `HirCallTarget::*` | transcrit |
| `expr/logic.rs` | 203 | `&&` / `\|\|` court-circuit | transcrit |
| `expr/trait_dispatch.rs` | 170 | Dispatch trait par RTTI via `trait_vtables` stampé | transcrit |
| `expr/rtti.rs` | 149 | `x is T` : load du tag + accept-set | **décide** (C12) |
| `expr/numeric.rs` | 129 / 149 | Coercion numérique de largeur | transcrit |
| `expr/leaves/string_literal.rs` | 137 | Globals string + `intern_cstring` | transcrit |
| `expr/fn_value.rs` | 134 | `FnValue` → paire `{code, env}` + adaptateur | transcrit |
| `expr/match_enum.rs` | 93 | Pattern `EnumVariant` : compare de tag + extraction | transcrit |
| `expr/diamond.rs` | 93 | Helpers de diamant CFG | transcrit |
| `expr/leaves/literals.rs` | 65 | Littéraux scalaires | transcrit |
| `expr/leaves/locals.rs` | 63 | Lecture `Local` / `Param` par slot | transcrit |
| `expr/super_call.rs` | 62 | `super(args)` — repli de résolution si `base_ctor` absent | **mixte** (C20) |
| `expr/mod.rs` | 53 | Câblage | transcrit |
| `expr/leaves/globals.rs` | 40 | Lecture de constante globale stampée | transcrit |
| `expr/stubs.rs` | 28 | Stubs `internal_err` pour `Lambda` / `AsyncBlock` | transcrit |
| `expr/leaves/mod.rs` | 27 | Câblage | transcrit |

### `hir_codegen/stmt/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `stmt/drop_enum.rs` | 241 | `DropEnumPayload` : switch de tag + teardown par `EnumPayloadDrop` stampé | transcrit — doc (C11) |
| `stmt/dispatcher.rs` | 192 | ⌘ routeur exhaustif `HirStmtKind` | transcrit |
| `stmt/var_decl.rs` | 113 | `let` : `SlotClass` stampé | transcrit |
| `stmt/cleanup.rs` | 108 / 272 | `StringFree` / `MutexDestroy` / `CloseStdlibHandle` / `StackDtor` | transcrit — duplication (C17) |
| `stmt/if_stmt.rs` | 83 / 177 | `if` / `else` / `else if`, poids de branche par `ColdArm` stampé | transcrit |
| `stmt/break_continue.rs` | 69 | `break` / `continue` + chaîne de libération | **mixte** (C4) |
| `stmt/mod.rs` | 42 | Câblage | transcrit |
| `stmt/return_stmt.rs` | 32 | `return` → `emit_function_exit` | transcrit |

### `hir_codegen/ops/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `ops/arith.rs` | 447 | Dispatch arith int / float / vecteur, cache CSE, garde div-mod | **décide** (C14) |
| `ops/mod.rs` | 251 | Bitwise + unaire, réconciliation de largeur | transcrit |
| `ops/const_div.rs` | 248 | Réduction de force par diviseur constant | **mixte** (C16) |
| `ops/cmp.rs` | 198 | Dispatch de comparaison | transcrit |
| `ops/magic_div.rs` | 189 | Magic-multiply sur diviseur invariant de boucle | **décide** (C16) |
| `ops/cmp/strings.rs` | 144 | Comparaison de contenu de chaîne | transcrit |
| `ops/cmp/nullable.rs` | 122 | Comparaison `Nullable<T>` taggé | transcrit |
| `ops/vector_div_guard.rs` | 116 | Garde de diviseur lane-wise | transcrit |
| `ops/float_intrinsic.rs` | 70 | `@llvm.<op>.f64` depuis `IntrinsicLowering` stampé | transcrit |
| `ops/guard_msg.rs` | 31 | Constantes de messages de panique | transcrit |

### `hir_codegen/mem/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `mem/index/gep.rs` | 388 | ⌘ dispatch GEP lecture/écriture `arr[i]` + garde de bornes | **décide** (C13) |
| `mem/malloc_array.rs` | 361 | `malloc<T>(count)` — allocation de tableau typé | transcrit — duplication (C17) |
| `mem/index/receiver.rs` | 241 | ⌘ résolution du pointeur de base + cache heap-ptr | transcrit |
| `mem/field.rs` | 182 | `obj.field` / `obj?.field` | transcrit |
| `mem/array_size.rs` | 158 | `header + count*sizeof(T)` avec garde d'overflow | transcrit |
| `mem/reclaim_slot.rs` | 86 | Libération d'un slot avant écrasement — dispatch sur `ArrayElementCleanup` stampé | transcrit (exemplaire) |
| `mem/index/field_gep.rs` | 52 | GEP de champ de struct + cache CSE | transcrit |
| `mem/index/read.rs` | 47 | Lecture `arr[i]` | transcrit |
| `mem/mod.rs` | 45 | Câblage | transcrit |
| `mem/struct_init.rs` | 36 | Littéral `StructName { … }` | transcrit |
| `mem/index/mod.rs` | 27 | Câblage | transcrit |

### `hir_codegen/aggregates/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `aggregates/array/alloc.rs` | 421 | Allocation de buffer (stack / calloc / malloc / huge) | **décide** (C6) |
| `aggregates/enum_ctor.rs` | 107 / 376 | `EnumCtor` — construction de l'union interne | transcrit |
| `aggregates/array/concat.rs` | 323 | `ArrayConcat` — concaténation dynamique | transcrit — duplication (C17) |
| `aggregates/array/fill.rs` | 182 / 232 | Remplissage memset / boucle | transcrit |
| `aggregates/array/repeat.rs` | 180 | `T[count](v)` — orchestrateur de tier | transcrit — 2 bools nus (C22) |
| `aggregates/array/init.rs` | 122 | Littéral `[a, b, c]` (repli constante LLVM) | transcrit |
| `aggregates/enum_boundary.rs` | 98 | Normalisation tag nu ↔ wrapper d'énum | transcrit |
| `aggregates/array/heap_init.rs` | 61 | `HeapArrayInit` — littéral vers `T[]` | transcrit |
| `aggregates/enum_layout.rs` | 53 | Layout du struct de payload de variante | transcrit |
| `aggregates/tuple.rs` | 48 | Tuple littéral / accès | transcrit |
| `aggregates/scoped_path.rs` | 43 | `Namespace::variant` | transcrit |
| `aggregates/array/mod.rs` | 42 | Câblage | transcrit |
| `aggregates/mod.rs` | 39 | Câblage | transcrit |
| `aggregates/self_expr.rs` | 36 | Lecture de `self` | transcrit |

### `hir_codegen/alloc/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `alloc/refcount/mod.rs` | 444 | `RefcountInc` / `RefcountDec` inlinés | **mixte** (C5) |
| `alloc/heap.rs` | 368 | Pipeline heap / stack / arena / shared ; `stdlib_handle_new` | **décide** (C2) |
| `alloc/array_free.rs` | 325 | `FreeArray` + boucle de nettoyage par élément | transcrit |
| `alloc/arena_inline.rs` | 320 | Globals d'arène + mark / reset | transcrit |
| `alloc/arena_alloc.rs` | 254 | Bump-pointer d'arène inliné | transcrit |
| `alloc/transitions.rs` | 246 | `Shared::wrap` / `try_unwrap` / `downgrade` / `upgrade` | transcrit — messages (C8) |
| `alloc/stack.rs` | 155 | Helpers d'alloca en bloc d'entrée | transcrit |
| `alloc/tier_resolver.rs` | 132 | Table unique tier → allocateur / désallocateur | transcrit (exemplaire) |
| `alloc/free.rs` | 90 | `free` / `DropOwnedObject` / `DropArray` | transcrit |
| `alloc/refcount/nullability.rs` | 37 / 60 | Classification de non-nullité statique | **mixte** (C5) |
| `alloc/mod.rs` | 33 | Câblage | transcrit |

### `hir_codegen/assignment/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `assignment/assign.rs` | 382 / 427 | `=` et affectations composées | transcrit |
| `assignment/mod.rs` | 118 | ⌘ `addr_of` / `deref` | transcrit |
| `assignment/lvalue.rs` | 117 | `HirLValue` → pointeur | transcrit |
| `assignment/inc_dec.rs` | 96 | `++` / `--` | transcrit |

### `hir_codegen/loops/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `loops/idiom.rs` | 398 / 675 | memset / memcpy / memmove pour `ArrayFill` / `Copy` / `Move` | **mixte** |
| `loops/mod.rs` | 398 | `HirLoopBuilder` (while / do-while / for) | **mixte** (C23) |
| `loops/range/mod.rs` | 320 | Moteur `for x of lo..hi`, induction en φ | **mixte** (C23) |
| `loops/range/latch.rs` | 181 | Incrément + back-edge + `!llvm.loop` | transcrit — positionnels (C22) |
| `loops/metadata.rs` | 123 | `!llvm.loop` depuis `VectorizeHint` stampé | transcrit |
| `loops/range/compare.rs` | 83 | ⌘ `unpack_range_pattern` + `emit_range_compare` | transcrit |
| `loops/precheck.rs` | 51 | Bounds-prechecks hoistés (`HirBoundsPrecheck`) | transcrit |

### `hir_codegen/exceptions/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `exceptions/dispatch.rs` | 282 | Corps de try, chaîne de dispatch class-id, handlers, rethrow | transcrit |
| `exceptions/post_call_check.rs` | 231 | Poll `axle_has_exception` après chaque call | **mixte** (C24) |
| `exceptions/throw.rs` | 189 | `throw` ; `stdlib_exception_name` (peeling de type) | **décide** (C20) |
| `exceptions/unwind.rs` | 124 | Terminateur d'unwind, propagation, rethrow | transcrit |
| `exceptions/try_layout.rs` | 83 | Allocas + BBs d'un site try / catch | transcrit |
| `exceptions/mod.rs` | 67 | Câblage | transcrit |
| `exceptions/try_catch.rs` | 56 | Orchestrateur `try` / `catch` / `finally` | transcrit |

### `hir_codegen/concurrency/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `concurrency/thunk.rs` | 385 | Thunk de thread : unpack, dispatch, `widen_value_to_i64` | **décide** (C18) |
| `concurrency/join_resume.rs` | 346 | Machine d'état join-resume synthétisée | transcrit — duplication (C21) |
| `concurrency/await_op.rs` | 327 | `await` ; `narrow_i64_to_hir_type` | **décide** (C18) |
| `concurrency/spawn.rs` | 299 | ⌘ `spawn_expr`, `resolve_target`, pack d'arguments | transcrit |
| `concurrency/coro_create.rs` | 257 | `CoroCreate` : frame + `result_drop_descriptor` | **décide** (C20) |
| `concurrency/join_create.rs` | 135 | `JoinCreate` (`Async::all`) : frame + `axle_coro_create` | transcrit |
| `concurrency/mod.rs` | 104 | Câblage | transcrit |
| `concurrency/spawn_args_layout.rs` | 93 | `SpawnArgsLayout` — layout partagé pack / unpack | transcrit (exemplaire) |
| `concurrency/raw_alloc.rs` | 28 | `alloc_raw_struct` | transcrit |

### `hir_codegen/closures/`, `functions/`, `runtime/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `closures/mod.rs` | 254 | `lower_closure` / `lower_env_capture` / `lower_drop_closure_env` | transcrit |
| `functions/mod.rs` | 37 / 427 | Câblage passes 2 et 3 | transcrit |
| `functions/declare.rs` | 308 | Signature LLVM + attributs ; `abi_param_slice` | **décide** (C1) |
| `functions/emit_body.rs` | 214 | Driver de la passe 3 | transcrit — écrit les miroirs (C7) |
| `functions/main_prologue.rs` | 82 | Init SIMD + enregistrement des classes d'exception | transcrit |
| `functions/return_policy.rs` | 69 | `effective_return_type`, `emit_default_return` | **mixte** (C19) |
| `functions/arena_scope.rs` | 70 | Mark / rewind d'arène | transcrit — lit le miroir (C7) |
| `functions/bind_params.rs` | 60 | Dispatch `Direct` / `Alloca` sur `slot_class` stampé | transcrit |
| `runtime/call_builder.rs` | 298 / 374 | `RuntimeCall`, `emit_panic_msg`, `emit_runtime_guard` / `emit_oob_guard` | transcrit — positionnels (C22) |
| `runtime/synchronized.rs` | 72 | `synchronized(lock) { … }` + pile de cleanup | transcrit |
| `runtime/mod.rs` | 21 | Câblage | transcrit |

### `hir_codegen/builtins/` et `vector_builtins/`

| Fichier | Lignes | Rôle | Verdict |
|---|---|---|---|
| `builtins/mod.rs` | 149 / 900 | Table de routage + `BuiltinDispatcher` kernel | transcrit |
| `builtins/bits.rs` | 313 | `cttz` / `ctlz` / `popcnt` / `bitreverse` / `bswap` / rotate | transcrit |
| `builtins/print.rs` | 241 | `print` / `println` — spec printf par `HirType` | **mixte** (C14) |
| `builtins/cmp3.rs` | 210 | `compare(a, b)` — 5 backends par forme de type | **décide** (C14) |
| `builtins/sortkey.rs` | 171 / 399 | `sortKey(x)` — 4 backends par forme de type | **décide** (C14) |
| `builtins/hash.rs` | 284 | `hash_key(k)` — 4 backends par forme de type | **décide** (C14) |
| `builtins/strings.rs` | 113 / 263 | `__string_byte_at` / `__string_byte_len` | transcrit |
| `vector_builtins/reduce.rs` | 202 / 376 | `Sum` / `Max` / `Min` | transcrit — arité (C25) |
| `vector_builtins/fma.rs` | 141 / 301 | `Fma` — trampoline runtime ou intrinsèque | transcrit — arité (C25) |
| `vector_builtins/mod.rs` | 128 | Dispatch `VectorOp` → lowering | transcrit |
| `vector_builtins/mask.rs` | 111 / 254 | `Movemask` / `EqMovemask` | transcrit — arité (C25) |
| `vector_builtins/memory.rs` | 102 | `Load` / `Store` typés | transcrit — arité (C25) |
| `vector_builtins/blend.rs` | 84 / 308 | `Select` / `Shuffle` | transcrit — arité (C25) |
| `vector_builtins/cmp.rs` | 58 / 148 | `Eq` lane-wise | transcrit — arité (C25) |
| `vector_builtins/splat.rs` | 64 | `Splat` / `LiteralConstruct` | transcrit — arité (C25) |
| `vector_builtins/extract.rs` | 31 | `extractelement` | transcrit — arité (C25) |
| `vector_builtins/insert.rs` | 28 | `insertelement` | transcrit — arité (C25) |

### `hir_codegen/optimization/` — rapport 5

23 fichiers (`attrs/`, `intrinsics/`, `metadata/`, `tbaa/`) hors périmètre de ce
rapport. Seul renvoi utile ici : `optimization/attrs/call_conv.rs:46` matche
`f.kind: HirFunctionKind`, pas un `HirExprKind` — il ne relève pas de CONV-002.

### Le compte des verdicts

| Verdict | Fichiers de production | Part |
|---|---|---|
| `transcrit` | 132 | 79 % |
| `mixte` | 22 | 13 % |
| `décide` | 13 | 8 % |
| `à découper` (en plus du verdict) | 2 (`labels.rs`, `binary/linker.rs`) | — |

**Lecture du compte.** Ce crate est majoritairement conforme. Les treize
fichiers `décide` ne sont pas de la dette diffuse : ce sont **treize décisions
nommables**, chacune remplaçable par un champ. C'est ce qui rend le chantier
fini plutôt qu'infini.

---

## Architecture actuelle

### Légende (commune aux deux schémas)

```
  ──▶     flux de données / appel
  ═══▶    flux principal (le chemin qu'emprunte tout programme)
  ┄┄▶     lecture d'un champ HIR déjà stampé  (le bon cas)
  ⚠       codegen DÉCIDE ici — une forme, un seuil, un nom
  ⛔      codegen DÉCIDE une question de SÛRETÉ MÉMOIRE (refcount / drop / free)
  ▣       miroir d'état : re-stocke ce que le HIR porte déjà (CONV-004)
  ◇       cache (per-block ou per-fn)
  ⟦…⟧     porteur d'état (struct)
  ⌘       dispatcher déclaré (whitelist CONV-002)
```

### Le flux `HirProgram → binaire`

```
                          axle_cli / axle_lsp  (L4)
                                    │
                                    ▼
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ Compiler  (compiler/mod.rs — builder : opt_level, target, reloc,          │
 │            extra_bitcodes, native_ir, linkonce_ir, stdlib_meta)           │
 └──────────────────────────────────────────────────────────────────────────┘
        │  compile_hir_to_{binary,ir_str,bitcode}
        ▼
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ compiler/pipeline.rs                                                     │
 │  compile_module ─▶ prepare_user_module                                   │
 │    ├─ pin_module_layout (lib.rs:148) + pin_reloc_flags (lib.rs:191)      │
 │    ├─ link_extra_bitcodes  (stdlib.bc / runtime.bc)                      │
 │    ├─ import_native_ir     (available_externally + linkonce)             │
 │    ├─ prune_dead_externals / internalize_post_link  (post_link.rs)       │
 │    ├─ strip_dead_globals   (globaldce autonome)                          │
 │    └─ verify_module        ← la seule porte partagée par tous les emits  │
 └──────────────────────────────────────────────────────────────────────────┘
        │
        ▼  hir_codegen::compile_hir_to_module_with_meta_and_opts (mod.rs:183)
 ┌──────────────────────────────────────────────────────────────────────────┐
 │ ⟦ProgramCodegen<'ctx,'hir>⟧  (ctx/program_codegen.rs)                     │
 │   context  ·  hir: &HirProgram  ·  indices: TypeIndices                  │
 │   stdlib_meta ──▶ AbiResolver (abi_resolver.rs)  ⚠ resolve_runtime(&str) │
 │   ⟦ModuleCg⟧ : module · builder · type_mapper ◇ · functions[FunctionId]  │
 │                string_globals ◇ · arena_globals · cstring_cache ◇        │
 │                tbaa ◇ · thunk_counter · frozen                          │
 │   ⟦EmitState⟧ : bindings ▣ · scopes · caches ◇                           │
 └──────────────────────────────────────────────────────────────────────────┘
        │
        ├── PASSE 1 ── decl_types::declare_all      (ordre topologique)   ⚠
        │              rtti_tag / enum_layout : forme du tag redérivée
        │
        ├── PASSE 2 ── functions::declare           puis mcg.freeze()
        │              ├─ signature (types.rs — map HirType → LLVM)       ⚠
        │              ├─ self ABI  (declare.rs:135 — SUFFIXE DE NOM)     ⛔
        │              ├─ linkage / call_conv
        │              └─ attributs  ──▶ optimization/** (rapport 5)
        │              TypeIndices::compute(hir)
        │
        └── PASSE 3 ── functions::emit_body  (par fonction)
                        │
                        ├─ reset_per_function_state ▣ (uses_arena,
                        │    is_program_entry, fp_mode, current_class…)
                        ├─ entry block + bind_params (alloc/stack.rs)
                        ├─ arena_scope (mark)   ▣ current_fn_uses_arena
                        │
                        ▼
              ┌───────────────────────────────────────────────────────┐
              │ ⌘ stmt/dispatcher.rs   (match &stmt.kind, exhaustif)   │
              └───────────────────────────────────────────────────────┘
                 │        │         │          │          │        │
                 ▼        ▼         ▼          ▼          ▼        ▼
              var_decl  if_stmt  loops/**  exceptions/** assignment cleanup
                 │        │         │          │          │        │
                 └────────┴─────────┴────┬─────┴──────────┴────────┘
                                         ▼
              ┌───────────────────────────────────────────────────────┐
              │ ⌘ expr/dispatcher.rs   (match &expr.kind, exhaustif)   │
              └───────────────────────────────────────────────────────┘
                 │      │      │      │       │       │      │      │
                 ▼      ▼      ▼      ▼       ▼       ▼      ▼      ▼
              leaves  ops/**  mem/** aggregates alloc/** concurrency builtins
                                        /**              /**       vector_builtins
                 │      │      │      │       │       │      │      │
                 └──────┴──────┴──────┴───┬───┴───────┴──────┴──────┘
                                          ▼
                        ┌────────────────────────────────────┐
                        │ cg.ir() → FnBuilder  (L0 kernel)   │
                        │ terminateurs / φ / alloca gardés   │
                        └────────────────────────────────────┘
                                          │
                                          ▼
                        exit.rs : emit_function_exit
                        finally → defer(LIFO) → cleanup_chain →
                        owned_ffi_strings → arena rewind →
                        lifetime.end → terminateur
                                          │
                                          ▼
                        binary/object.rs ─▶ binary/linker.rs ─▶ exe
```

### Où le fait naît, et où il devrait naître

```
   sema (L2)                    HIR (L1)                 codegen (L3)
 ┌────────────┐            ┌──────────────┐          ┌───────────────┐
 │ escape     │──stampe──▶ │ slot_class   │ ┄┄┄┄┄┄▶  │ alloc/tier_   │  ✔ bon
 │ index_sign │──stampe──▶ │ idx_signedn. │ ┄┄┄┄┄┄▶  │ mem/index/gep │  ✔ bon
 │ len_source │──stampe──▶ │ len_source   │ ┄┄┄┄┄┄▶  │ bornes        │  ✔ bon
 │ ffi_string │──stampe──▶ │ owns_ffi_str │ ┄┄┄┄┄┄▶  │ exit.rs       │  ✔ bon
 └────────────┘            └──────────────┘          └───────────────┘

 ┌────────────┐            ┌──────────────┐          ┌───────────────┐
 │  (aucune)  │            │   (rien)     │          │ phys_index    │  ⚠ 10 sites
 │  (aucune)  │            │   (rien)     │          │ descendants   │  ⚠ rtti.rs
 │  (aucune)  │            │   (rien)     │          │ nullability   │  ⛔ refcount
 │  (aucune)  │            │   (rien)     │          │ atomicity     │  ⛔ closures
 │  (aucune)  │            │   (rien)     │          │ self_abi      │  ⛔ suffixe
 │  (aucune)  │            │   (rien)     │          │ async_res_drop│  ⛔ coro
 │  (aucune)  │            │   (rien)     │          │ VectorDispatch│  ⚠ simd
 │  (aucune)  │            │   (rien)     │          │ stdlib_exc_nm │  ⚠ throw
 └────────────┘            └──────────────┘          └───────────────┘
      ▲                                                      │
      └──────────── ce rapport propose de déplacer ──────────┘
```

### Le point de rupture, en une phrase

Les quatre faits marqués `⛔` conditionnent un `refcount inc/dec`, un `drop`,
un `free`, ou la forme d'un paramètre ABI. Ils sont dérivés **localement**, à
l'endroit de l'émission, sans qu'aucune passe sema ne les ait posés. Une
divergence n'y produit pas un IR invalide que `module.verify()` attraperait :
elle produit un binaire qui compile, qui se lie, et qui libère deux fois.

---

## Architecture cible

### Les quatre règles de la cible

1. **Un dossier nomme une action sur une construction du langage**, pas un type
   Rust ni une commodité. `mem/` et `alloc/` décrivent tous deux la mémoire mais
   par des angles différents (adresser / allouer) — la cible les réunit sous
   `memory/` et les sépare par **action** : `address/`, `tier/`, `refcount/`,
   `release/`.
2. **Aucun dossier fourre-tout.** Les onze fichiers actuellement à la racine de
   `hir_codegen/` (`nullable.rs`, `slot.rs`, `spill.rs`, `rtti_tag.rs`,
   `array_storage.rs`, `termination.rs`, `types.rs`, `decl_types.rs`, `exit.rs`,
   `mod.rs`, `array_storage.rs`) sont exactement ce motif : une racine qui
   accueille ce qui n'a pas trouvé de dossier.
3. **`read/` est le seul endroit qui touche au HIR.** Un nouveau dossier
   `read/` expose **une fonction par fait stampé**, avec sa signature figée. Un
   lowerer n'accède plus à `cg.hir` : il appelle `read::tier_of(cg, local)`,
   `read::phys_index(cg, field)`, `read::self_abi(cg, f)`. C'est ce qui rend le
   contrat **mécanisable** : le watchdog n'a plus à chercher des motifs, il
   vérifie que `cg.hir.` n'apparaît que sous `read/`.
4. **`mod.rs` = câblage seul.** Les ré-exports aliasés de
   `hir_codegen/mod.rs:81-91` (`free_stmt`, `allocation`, `alloca`,
   `dispatch_expr`, `dispatch_stmt`, `runtime_call`, tous sous
   `#[allow(unused_imports)]`) disparaissent : deux orthographes pour le même
   module, dont on ne sait plus lesquelles sont mortes.

### Arborescence cible

```
crates/3-codegen/axle_codegen/src/
│
├── driver/                        ── piloter une compilation
│   ├── mod.rs                        Compiler (builder)
│   ├── pipeline.rs                   compile_module → prepare_user_module
│   ├── passes.rs                     run_passes / target machines / caches
│   └── emit.rs                       ir_str / bitcode / object
│
├── link/                          ── produire un artefact
│   ├── object.rs                     module → .o
│   ├── executable.rs                 (ex-binary/linker.rs) sélection + drive
│   ├── flags/                        windows.rs · unix.rs   (ex-linker/flags.rs)
│   ├── lookup.rs                     (ex-lib_lookup.rs)
│   └── post_link.rs                  internalize · prune · section partitioning
│
├── machine/                       ── décrire la cible
│   ├── target.rs                     TargetSpec / Arch / Platform
│   └── opt_level.rs                  (ex-config.rs)
│
├── naming/                        ── nommer, une seule fois
│   ├── label/                        (ex-labels.rs, 1052 lignes → 8 fichiers)
│   │   ├── alloc.rs   control.rs   memory.rs   aggregate.rs
│   │   ├── exception.rs  concurrency.rs  intrinsic.rs  factory.rs
│   └── abi.rs                        (ex-abi_resolver.rs) — clés typées, plus
│                                     de `resolve_runtime(&str)`
│
├── diagnostic/                    ── (ex-error/)
│   ├── mod.rs                        CodegenError + constructeurs
│   └── msg/                          par domaine, inchangé sauf découpe
│
└── hir_codegen/
    │
    ├── read/                      ◀── NOUVEAU. Le seul accès à `cg.hir`.
    │   ├── mod.rs                    une fn par fait, signature figée
    │   ├── memory.rs                 tier_of · nullability_of · atomicity_of
    │   ├── layout.rs                 phys_index · storage_size · alias_class
    │   ├── function.rs               self_abi · async_result_drop · may_throw
    │   ├── class.rs                  descendants · base_chain · vtable_slot
    │   └── vector.rs                 dispatch_of
    │
    ├── program/                   ── (ex-ctx/) porteurs d'état
    │   ├── carrier/                  program_codegen.rs · module_cg.rs
    │   │                             emit_state.rs · emit_fn_ctx.rs
    │   ├── scope/                    loop.rs · defer.rs · try.rs
    │   │                             cleanup.rs · unwind.rs
    │   └── cache/                    block.rs · api.rs · keys.rs · spill.rs
    │
    ├── declare/                   ── passes 1 et 2
    │   ├── types.rs                  (ex-decl_types.rs) ordre topologique
    │   ├── layout/                   struct.rs · enum.rs · rtti_tag.rs
    │   ├── signature.rs              (ex-functions/declare.rs) — lit read::self_abi
    │   └── linkage.rs                linkage · call_conv
    │
    ├── expr/                      ── passe 3, côté valeur
    │   ├── dispatch.rs            ⌘  routeur exhaustif, n'émet rien
    │   ├── leaf/                     literal.rs · local.rs · global.rs · string.rs
    │   ├── operator/                 (ex-ops/) arith.rs · cmp/ · div/ · float.rs
    │   ├── call/                     direct.rs · method.rs · trait.rs · super.rs
    │   │                             args.rs · fn_value.rs
    │   ├── cast/                     numeric.rs · pointer.rs · rtti.rs
    │   ├── control/                  if_expr.rs · logic.rs · match/ · diamond.rs
    │   └── range.rs
    │
    ├── stmt/                      ── passe 3, côté effet
    │   ├── dispatch.rs            ⌘
    │   ├── binding.rs                (ex-var_decl.rs)
    │   ├── branch.rs                 (ex-if_stmt.rs)
    │   ├── jump.rs                   (ex-break_continue.rs) — un seul chemin
    │   └── release.rs                (ex-cleanup.rs, drop_enum.rs)
    │
    ├── memory/                    ── (ex-mem/ + alloc/)
    │   ├── address/                  gep.rs · field.rs · index.rs · receiver.rs
    │   │                             bounds.rs
    │   ├── tier/                     stack.rs · arena.rs · heap.rs · shared.rs
    │   │                             route.rs   (lit read::tier_of, ne choisit pas)
    │   ├── refcount/                 inc.rs · dec.rs · transition.rs
    │   │                             (lit read::nullability_of + read::atomicity_of)
    │   └── release/                  free.rs · array_free.rs · reclaim.rs
    │
    ├── aggregate/                 ── (ex-aggregates/)
    │   ├── array/                    alloc.rs · init.rs · fill.rs · repeat.rs
    │   │                             concat.rs · storage.rs
    │   ├── enum/                     ctor.rs · layout.rs · boundary.rs
    │   ├── struct/                   init.rs · self_expr.rs
    │   └── tuple.rs
    │
    ├── loop/                      ── (ex-loops/)
    │   ├── mod.rs · range/ · idiom/ · metadata.rs · teardown.rs ◀ NOUVEAU
    │
    ├── exception/                 ── (ex-exceptions/)
    │   ├── throw.rs · try/ · dispatch.rs · unwind.rs · post_call.rs
    │
    ├── concurrency/
    │   ├── spawn/ · async/ · join/ · frame/  ◀ frame/ = pack/unpack partagé
    │
    ├── closure/
    │
    ├── intrinsic/                 ── (ex-builtins/ + vector_builtins/)
    │   ├── scalar/                   print.rs · bits.rs · hash.rs · cmp3.rs
    │   │                             string.rs · sortkey.rs
    │   └── vector/                   splat.rs · fma.rs · reduce.rs · mask.rs
    │                                 blend.rs · cmp.rs · memory.rs
    │                                 (routage lu via read::dispatch_of)
    │
    ├── function/                  ── (ex-functions/)
    │   ├── emit_body.rs · bind_params.rs · prologue.rs · exit.rs
    │   └── return_policy.rs
    │
    └── runtime/                      call_builder.rs · synchronized.rs
```

### Le flux cible — chaque lowerer ne fait que lire et émettre

```
   HirProgram (immuable, riche)
        │
        │  ┄┄┄┄ le SEUL chemin de lecture ┄┄┄┄
        ▼
  ┌──────────────────────────────────────────────────────┐
  │ read/   « quel est le fait ? »                        │
  │                                                        │
  │  read::memory::tier_of(local)      -> AllocTier        │
  │  read::memory::nullability_of(e)   -> PointerNullability│
  │  read::memory::atomicity_of(e)     -> RefcountAtomicity │
  │  read::layout::phys_index(f)       -> PhysFieldIndex    │
  │  read::function::self_abi(f)       -> SelfAbiKind       │
  │  read::function::async_drop(f)     -> AsyncResultDrop   │
  │  read::class::descendants(t)       -> &[TypeId]         │
  │  read::vector::dispatch_of(c)      -> VectorDispatch    │
  │                                                        │
  │  Chaque fn : lecture d'UN champ. Zéro `match` de forme.│
  │  Chaque champ : Stamped<T> — la valeur ET sa raison.   │
  └──────────────────────────────────────────────────────┘
        │                        ▲
        │ valeur typée           │ si le champ manque : erreur typée,
        │ (enum total)           │ jamais un défaut silencieux
        ▼                        │
  ┌──────────────────────────────────────────────────────┐
  │ lowerer   « comment l'écrire en IR ? »                 │
  │   match le fait (exhaustif, pas de `_`)                │
  │   → cg.ir() : FnBuilder gardé (L0)                     │
  │   n'ouvre jamais `cg.hir`                              │
  └──────────────────────────────────────────────────────┘
        │
        ▼
      LLVM IR
```

### Ce que la cible rend mécanisable

| Invariant | Aujourd'hui | Cible |
|---|---|---|
| codegen ne dérive pas | 2 watchdogs de motif (`hir_walker`, `hir_visit`) | `grep 'cg\.hir\.'` hors `read/` = échec |
| un fait = un lecteur | prose | la signature de `read::*` est le point unique |
| match total | `_ =>` toléré | chaque `read::*` rend un enum ; le `_` devient inutile |
| provenance d'un fait | perdue | `Stamped<T>` : `by: PassId`, `why: Reason`, lisible en `--emit=hir` |

### Le watchdog qui garde la cible

`tools/watchdogs/check_hir_read_is_confined.sh` — un seul motif, deux fixtures :

```
   rejeté :  crates/3-codegen/axle_codegen/src/hir_codegen/mem/field.rs
             contenant  `cg.hir.type_def(...)`
   accepté : le même accès sous  hir_codegen/read/layout.rs
```

Il remplace à lui seul le `check_no_hirtype_classifier_in_codegen.sh` proposé
par l'audit précédent : chercher `fn(&HirType) -> …` attrape la forme d'une
signature ; confiner `cg.hir.` attrape **l'accès**, qui est le fait réel.

---

## Constats

> Priorités : `P0` = sûreté mémoire ou correction du binaire produit ·
> `P1` = structure / anti-drift · `P2` = hygiène.
> Chaque constat porte **Symptôme / Preuve / Risque / Correction / Garde**.
> Une garde n'est acceptée que si elle **échoue sans le fix**.

### Ce qui est déjà propre — à ne pas rouvrir

Trois contrats souvent violés ailleurs sont ici **tenus**, vérifiés
mécaniquement sur l'arbre de production :

- **CONV-002 respecté à 100 %.** Les dix `match &…kind` du crate sont tous dans
  la whitelist : `expr/dispatcher.rs:24`, `stmt/dispatcher.rs:52`,
  `assignment/mod.rs:49`, `concurrency/spawn.rs:135`, `expr/args.rs:159`,
  `loops/range/compare.rs:28`, `mem/index/gep.rs:61`,
  `mem/index/receiver.rs:36,117`. Le onzième
  (`optimization/attrs/call_conv.rs:46`) matche `f.kind: HirFunctionKind`, pas
  un `HirExprKind` — hors périmètre de la règle.
- **CONV-017 respecté.** Trois seuls fichiers dépassent 450 lignes de
  production : `labels.rs` (1052), `error/msg/invariants.rs` (540),
  `optimization/attrs/runtime_attrs.rs` (866) — les trois sont dans
  l'`ORGANIC_ALLOWLIST` de `tools/watchdogs/check_file_lengths.sh:26-48` avec
  leur justification. Les gros fichiers restants (`hir_codegen/mem/tests.rs`
  1412, `assignment/tests.rs` 1012) sont des modules de test.
- **CONV-021 / CONV-023 respectés en production.** Zéro `.unwrap()`, zéro
  `panic!`/`unreachable!`/`todo!` hors `#[cfg(test)]` et hors
  `optimization/attrs/runtime_attrs.rs` (rapport 5). Zéro `Span::dummy()` hors
  fixtures.

Le problème de ce crate n'est donc **pas** l'hygiène de surface : c'est
**l'origine des faits**.

---

### C1 — `abi_param_slice` décide l'ABI du `self` natif depuis un **suffixe de nom** — `P0`

**Symptôme.** La forme de la signature LLVM d'un constructeur de classe-handle
stdlib — avec ou sans le `self` synthétique en position 0 — est décidée dans
codegen par un prédicat à trois termes dont le premier est une comparaison de
chaîne sur le nom de la fonction.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs:129-145`

```rust
fn abi_param_slice<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    f: &'hir HirFunction,
) -> &'hir [axle_hir::HirParameter] {
    let is_handle_ctor = f.is_native
        && f.name.ends_with(axle_common::abi::stdlib_naming::CTOR_METHOD_SUFFIX)
        && matches!(f.params.first(),
            Some(p) if matches!(&p.ty, HirType::User(tid)
                if cg.hir.stdlib_handle_classes.contains(tid)));
    if is_handle_ctor { &f.params[1..] } else { &f.params }
}
```

Le second lecteur du même fait est ailleurs et l'exprime autrement :
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/program_codegen.rs:434-436`
`should_skip_body_emission(f) = f.is_native || f.is_template_body`.
Le lien entre les deux est **de la prose** :
`crates/3-codegen/axle_codegen/src/hir_codegen/functions/bind_params.rs:9-19`
l'écrit en `//!`, et le pin est un
`debug_assert_eq!` (`bind_params.rs:35-42`) — donc rien en release.

**Risque.** Aujourd'hui la sûreté tient par accident : `abi_param_slice` exige
`f.is_native`, et `should_skip_body_emission` skippe tout `f.is_native`, donc
un corps n'est jamais émis contre une signature amputée. Le jour où l'un des
deux prédicats bouge — un ctor de handle non-`native`, un `is_native` retiré au
profit d'un `link_name`, un renommage de `CTOR_METHOD_SUFFIX` côté stdlib —
`bind_parameters` lie `f.params[0]` (`self`, un pointeur de classe) au slot LLVM
0 qui contient le **premier argument utilisateur**. En debug le
`debug_assert_eq!` tombe ; en release `get_nth_param(len-1)` rend `None` et
produit un `param_index_missing` typé. La dégradation est donc *bruyante*, pas
silencieuse — mais elle repose sur une coïncidence de comptage, pas sur un
invariant énoncé.

Le vrai danger est le troisième terme : `f.name.ends_with(CTOR_METHOD_SUFFIX)`.
Une fonction Axle utilisateur nommée `parser_new` dans un module dont la
mangling produit un symbole finissant par le même suffixe, avec un premier
paramètre typé sur une classe-handle, satisfait le prédicat. Le nom n'est pas
une propriété — c'est une orthographe.

**Correction.** Un champ `self_abi: Stamped<SelfAbiKind>` sur `HirFunction`,
écrit par la passe qui *fabrique* ces ctors
(`stdlib_class::register_synthetic_ctor`) — elle sait, par construction, ce
qu'elle vient de synthétiser.

```rust
/// Comment le `self` d'une fonction traverse la frontière ABI.
pub enum SelfAbiKind {
    /// Pas de `self` — fonction libre ou méthode statique.
    None,
    /// `self` est un paramètre LLVM réel en position 0.
    Passed,
    /// `self` existe côté HIR (pour la vérification d'arité de
    /// `new C(args)`) mais la shim FFI l'alloue et le retourne : il
    /// n'apparaît pas dans la signature LLVM.
    SynthesizedByCallee,
}
```

Codegen devient `read::function::self_abi(f)` avec un `match` total, et
`bind_params` interroge le même champ au lieu de faire confiance à un skip
distant.

**Garde.** Un sample `tests/samples/compile_pass/stdlib/handle_ctor_arity.axle`
qui construit une classe-handle **et** appelle une fonction utilisateur libre
dont le nom mangle vers le même suffixe, avec `// EXPECTED_EXIT: <n>`. Preuve
d'échec sans le fix : forcer `abi_param_slice` à rendre `&f.params[1..]` pour
cette seconde fonction fait tomber l'arité et le sample sort en code d'erreur
au lieu de `<n>`. Le corpus `compile_pass` fait déjà tourner 896 de ses 941
samples avec assertion sur le code de sortie
(`crates/6-tools/axle_cli/tests/integration/samples.rs:128`,
`support.rs:80` pour l'annotation `// EXPECTED_EXIT:`) — le mécanisme est là,
il suffit de l'employer.

---

### C2 — `stdlib_handle_new` cherche le constructeur **par suffixe de nom** — `P1`

**Symptôme.** Le même motif que C1, à l'autre bout : pour émettre
`new Foo(args)` sur une classe-handle, codegen retrouve le `FunctionId` du
ctor en balayant `methods` et en testant le **nom** de chaque fonction.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs:320-331`

```rust
let ctor_suffix = axle_common::abi::stdlib_naming::CTOR_METHOD_SUFFIX;
let new_fid = methods.iter().copied()
    .find(|&fid| cg.hir.functions.get(fid.0 as usize)
        .map(|f| f.name.ends_with(ctor_suffix)).unwrap_or(false))
    .ok_or_else(|| internal_err(msg::stdlib_class_no_new_ctor(class_name)))?;
```

Le commentaire (`heap.rs:315-319`) assume explicitement le compromis : « Look it
up by suffix — more robust than hard-coding `methods.last()` ». Les deux options
sont mauvaises pour la même raison : la classe **sait** quel de ses `methods`
est son constructeur, et ce fait n'est pas porté.

**Risque.** Une classe-handle exposant deux méthodes dont les noms finissent
par le suffixe (`Foo_new`, `Foo_from_raw_new`) résout vers la première rencontrée
dans l'ordre de `methods` — un ordre que rien ne fixe. L'appel `new Foo(a, b)`
part alors vers la mauvaise shim FFI, avec la bonne arité mais la mauvaise
sémantique. Silencieux : ça compile, ça se lie, ça tourne.

**Correction.** `HirTypeDef::Class` porte déjà `methods: Vec<FunctionId>` ;
lui ajouter `handle_ctor: Option<FunctionId>`, écrit par
`stdlib_class::register_synthetic_ctor` au moment même où elle pousse le
`FunctionId` dans `methods`. Le lecteur devient
`read::class::handle_ctor(cg, ty)` — un `Option`, pas une recherche.

**Garde.** Une classe-handle stdlib avec deux méthodes suffixées `_new` dans
un sample `compile_pass` qui appelle la seconde et compare le résultat ;
sans le fix, le sample résout vers la première et sort avec une valeur
différente.

---

### C3 — `AbiResolver::resolve_runtime` route un symbole runtime **par une chaîne** — `P1`

**Symptôme.** Le point d'entrée dynamique vers les symboles runtime prend un
`&str` et le compare à 22 constantes, avec une branche fourre-tout finale.

**Preuve.** `crates/3-codegen/axle_codegen/src/abi_resolver.rs:90-120`

```rust
pub fn resolve_runtime(&self, key: &str) -> Result<String, CodegenError> {
    let resolved = match key {
        fn_name::THROW | fn_name::AXLE_THROW => symbol::THROW.to_string(),
        …  // 20 autres arms
        other => return Err(internal_err(msg::unknown_runtime_key(other))),
    };
```

Appelé depuis les sites qui choisissent un allocateur/désallocateur par tier :
`alloc/tier_resolver.rs`, `alloc/refcount/mod.rs`, `alloc/array_free.rs`
(le `//!` de `abi_resolver.rs:24-28` les nomme).

**Risque.** Le `match` sur `&str` n'est pas exhaustif au sens du compilateur :
ajouter une constante à `axle_common::abi::fn_name` ne rougit rien. Elle tombe
dans `other =>` et devient une erreur *à l'exécution du compilateur*, sur un
programme utilisateur, avec le message « unknown runtime key ». Le compilateur
Rust ne peut pas être le gardien d'une table de chaînes.

Aggravant : les appelants tiennent en réalité une **intention** (« l'allocateur
du tier Shared », « le désallocateur d'un tableau arena »), pas une chaîne. La
chaîne est une perte d'information volontaire, juste pour retraverser une table.

**Correction.** Une clé typée, et le `match` redevient total :

```rust
/// Primitive runtime que codegen sait nommer à la compilation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RuntimePrimitive {
    Throw, Free, Malloc,
    ArenaAllocate, ArenaReset, ArenaMark, ArenaResetToMark,
    RefcountIncrement, RefcountDecrement,
    SharedAlloc, SharedFree, SharedDealloc, SharedDowngrade,
    WeakDecrement, WeakUpgrade,
    HugeFree, StringFree, SdivMagic,
    SystemExit, SystemSleep, SystemNow,
}

impl AbiResolver<'_> {
    pub fn resolve(&self, p: RuntimePrimitive) -> &'static str  // plus de Result
}
```

Le `Result` disparaît avec la branche d'échec : un `RuntimePrimitive` est
toujours résoluble. Les sites qui choisissent par tier reçoivent en amont un
`AllocTier` (déjà stampé) et le projettent vers `RuntimePrimitive` par un
`match` total, en un seul endroit.

**Garde.** Le compilateur Rust lui-même : ajouter une variante à
`RuntimePrimitive` sans l'ajouter au `match` de `resolve` ne compile pas.
C'est la seule garde qui ne peut pas dériver. Complétée par le test existant
`abi_resolver.rs:211 all_defaults_resolve_without_error`, réécrit pour boucler
sur toutes les variantes de l'enum.

---

### C4 — `break` et `continue` dupliquent verbatim une chaîne de libération dont **l'ordre est le contrat** — `P0`

**Symptôme.** `lower_break` et `lower_continue` contiennent la même séquence de
six étapes, recopiée. Elles ne diffèrent que par le bloc cible et le message
d'erreur.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/stmt/break_continue.rs:21-44` et
`:46-69`. Les deux corps, dans l'ordre :

```
1. emit_finallies_above_depth(target.finally_depth)
2. if current_block_is_terminated() { return Ok(()) }     ← sortie anticipée
3. flush_pending_defers_above_depth(target.defer_depth)
4. emit_owned_ffi_string_frees_above_depth(target.ffi_string_depth)
5. emit_cleanups_above_depth(target.cleanup_depth)
6. if let Some(mark) = target.arena_mark { emit_arena_reset_to_mark(mark) }
7. br(target.{break|continue}_block)
```

**Risque.** Cet ordre porte une sémantique observable. Un
`synchronized(m) { defer close(f); break; }` doit fermer `f` **avant** de
relâcher `m` (étape 3 avant étape 5) ; l'inverse relâche le mutex avec la
ressource encore ouverte. Une correction appliquée à `lower_break` et oubliée
sur `lower_continue` produit deux ordres de libération différents selon la
façon dont on quitte la boucle — un bug que ni `module.verify()` ni un test
d'IR ne voient, et qui ne se manifeste que sous contention.

Le point 2 est le plus fragile : la sortie anticipée sur bloc terminé
n'intervient **qu'après** les `finally`, jamais avant. Deux copies, deux
occasions de la déplacer.

**Correction.** Un helper unique, l'ordre énoncé une fois :

```rust
/// L'arête par laquelle un saut abrupt quitte le corps de boucle.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_codegen) enum LoopEdge { Break, Continue }

/// Émettre la chaîne de libération bornée à la frame de boucle courante,
/// puis brancher sur le bloc de `edge`. L'ordre est le contrat : les
/// `finally` d'abord (ils peuvent terminer le bloc et supplanter le saut),
/// puis les `defer`, puis les `AxleString` possédés, puis les cleanups
/// LLVM, puis le rembobinage d'arène.
pub(in crate::hir_codegen) fn unwind_to_loop_edge(
    cg: &mut ProgramCodegen<'_, '_>,
    edge: LoopEdge,
) -> Result<(), CodegenError>;
```

Fichier hôte : `hir_codegen/loop/teardown.rs` dans la cible
(`hir_codegen/stmt/jump.rs` si la réorganisation n'est pas faite).
`lower_break` / `lower_continue` deviennent une ligne chacune.

**Garde.** Un sample qui **tourne** :
`tests/samples/compile_pass/loops/break_releases_defer_before_mutex.axle`,
un `synchronized` englobant un `defer` qui écrit un marqueur, quitté par
`break` puis par `continue`, avec `// EXPECTED_EXIT:` encodant l'ordre observé.
Sans le fix, désynchroniser les deux copies fait diverger les deux chemins et
le code de sortie change. Un test d'IR ne le verrait pas — les deux ordres
produisent un IR également valide.

---

### C5 — `PointerNullability::of` est une classification de type **hébergée dans codegen** — `P1`

**Symptôme.** La question « ce pointeur de refcount peut-il être nul ? »
— qui décide de l'émission ou non de la branche gardée `is_null` autour d'un
`inc`/`dec` — est répondue par une fonction `fn(&HirType) -> enum` vivant dans
`axle_codegen`.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/refcount/nullability.rs:29-35`

```rust
pub(in crate::hir_codegen) fn of(ty: &HirType) -> Self {
    if ty.is_nonnull_pointer() { Self::ProvenNonNull } else { Self::MaybeNull }
}
```

**Nuance importante — ce n'est pas la violation que l'audit précédent décrit.**
`.claude/roadmap/responsibility-audit.md:128` le range parmi les faits à
stamper « nullabilité refcount ». En lecture directe, `of` ne redérive rien :
c'est une projection à un terme du prédicat SSOT `HirType::is_nonnull_pointer`,
qui vit dans `axle_hir` et adosse déjà l'attribut LLVM `nonnull` et la
métadonnée `!nonnull`. Le `//!` du module (lignes 1-12) argumente correctement
ce point.

**Risque réel, donc, plus étroit.** Le danger n'est pas la divergence de
classification — il y a un seul prédicat. C'est que **l'enum de sortie vit du
mauvais côté de la frontière**. Tant que `PointerNullability` est
`pub(in crate::hir_codegen)`, aucune passe sema ne peut *affiner* la réponse :
un pointeur typé `Nullable<Shared<T>>` mais prouvé non-nul par le flot
(dominé par un `if x != null`) garde sa branche gardée pour toujours, et sema
n'a aucun endroit où écrire ce qu'elle sait. Le fait est plafonné par son
domicile.

**Correction.** Le même traitement que `enum_payload_drop()` et `alias_class()`
ont déjà reçu (cf. `responsibility-audit.md:44-58`) : déplacer l'enum et sa
projection dans `axle_hir` (`ty/nullability.rs`), exposer
`HirType::pointer_nullability() -> PointerNullability`, et ajouter le champ
affinable `nullability: Stamped<PointerNullability>` sur `HirRefcountInc` /
`HirRefcountDec`, dont le défaut est la projection de type et que
`thread_locality` / le flot peut resserrer. Codegen lit
`read::memory::nullability_of(op)`.

**Garde.** Le test existant
(`nullability.rs:45,56`) déménage avec l'enum. Le sample qui prouve l'affinage :
`tests/samples/compile_pass/memory/weak_upgrade_dominated_nonnull.axle`, un
`Weak::upgrade` suivi d'un `if r != null` puis d'un `inc` dans la branche —
avec `// EXPECTED_EXIT:` sur un compteur de refcount observé. Sans le champ, la
branche gardée subsiste et le compte final diffère.

---

### C6 — La taille d'un scalaire est redérivée en **imprimant le type LLVM en chaîne** — `P0`

**Symptôme.** Pour connaître la taille en octets d'un élément de tableau
statique, codegen sérialise le type LLVM en texte et compare la chaîne à
`"float"` / `"double"`.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/alloc.rs:387-390`

```rust
// kind. inkwell exposes `print_to_string` only via
let s = t.print_to_string().to_string();
```

C'est le seul `print_to_string()` de production hors `compiler/emit.rs`
(qui, lui, produit légitimement le texte IR demandé par `--emit=llvm`) et hors
`types.rs:481` (test). Le balayage complet le confirme.

**Risque.** `HirType::storage_size_bytes()` existe et fait autorité. Deux tables
de tailles, dont l'une est un parseur de la représentation textuelle d'LLVM :
un changement d'impression côté LLVM (`half`, `bfloat`, `x86_fp80`, un type
vectoriel scalable) rend une taille fausse. La taille alimente une allocation ;
une taille sous-estimée est un débordement de tas silencieux.

L'aveu est dans le corpus : un test dédié existe
(`hir_codegen/aggregates/array/fill.rs:199`) **uniquement** pour empêcher les
deux tables de diverger. Un test dont la raison d'être est de synchroniser deux
sources est la preuve qu'il ne devrait y en avoir qu'une.

**Correction.** Supprimer `static_size_bytes` et lire
`HirType::storage_size_bytes()` via `read::layout::storage_size(ty)`. Le test
de `fill.rs:199` disparaît avec la seconde table — il n'a plus rien à garder.

**Garde.** Un sample qui alloue un tableau de `f32` et un de `f64`, écrit le
dernier élément et le relit, avec `// EXPECTED_EXIT:` sur la valeur relue.
Preuve d'échec sans le fix : forcer `static_size_bytes` à rendre 4 pour un
`double` fait déborder l'allocation et change le code de sortie (ou segfault).
Un test d'IR ne suffit pas — c'est une taille d'allocation, elle se voit à
l'exécution.

---

### C7 — `EmitState::current_fn_uses_arena` est un miroir déclaré comme tel — `P1`

**Symptôme.** Un booléen de `BindingState` recopie
`HirFunction::uses_arena` à l'entrée de chaque corps, et son propre commentaire
le nomme « mirror ».

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/emit_state.rs:197-199`

```rust
/// Per-function arena-usage flag, mirrored from
/// [`axle_hir::HirFunction::uses_arena`] at `emit_body` entry.
pub(crate) current_fn_uses_arena: bool,
```

La doc d'aire l'annonce aussi comme un miroir :
`.claude/docs/codegen/pipeline/state-carriers.md:83`.
Écrit à `functions/emit_body.rs:81`, lu à `functions/arena_scope.rs:35`
(sites relevés par l'audit précédent, `responsibility-audit.md:136-139`).

**Risque.** Contrairement aux autres champs de `BindingState`, celui-ci n'est ni
une valeur SSA (`current_fn_arena_mark`, justifié ligne 206-209) ni un index de
position (`local_index`, justifié ligne 189-195) : c'est un **fait sema
dupliqué**, exactement ce que CONV-004 interdit et ce que
`tools/watchdogs/check_no_state_mirror_in_emit_state.sh` cherche — sans
l'attraper, parce que la porte liste des noms (`nonneg_locals`,
`heap_buf_sizes`, `local_slot_classes`, `owned_ffi_string_locals`) et pas la
propriété.

Le mode de défaillance est étroit mais réel : le champ est écrit une fois par
fonction, et `reset_per_function_state` le remet à `false`. Un chemin
d'émission qui atteint `arena_scope` sans être passé par ce point d'écriture —
une fonction synthétisée par codegen, un thunk de `spawn`, une fixture de test
— lit `false` là où le HIR dit `true`, et **le rembobinage d'arène n'est pas
émis**. C'est une fuite d'arène par appel, pas un crash.

**Correction.** Supprimer le champ. `arena_scope.rs` lit
`cg.current_function().uses_arena` (le `current_fn_id` de `BindingState:187`
existe précisément pour ça, et sa propre doc, lignes 183-186, cite l'anti-miroir
comme raison d'être).

Le champ jumeau `current_fn_is_program_entry` (`emit_state.rs:221-225`) relève
du même traitement — il mirroite `HirFunction::is_program_entry()`, une méthode
qui n'a même pas de coût de recalcul. Sa doc, au passage, contredit encore
`state-carriers.md:88-90` qui parle de `name == fn_name::MAIN` : le
refactor `is_program_entry` a laissé la doc d'aire derrière (CONV-035).

**Garde.** Étendre `check_no_state_mirror_in_emit_state.sh` : au lieu d'une
liste de noms interdits, rejeter tout champ de `BindingState` dont le doc-
comment contient `mirror` / `mirrored from` **sans** une justification
explicite (`local_index` et `current_fn_arena_mark` portent déjà la leur, en
toutes lettres). Fixture rejetée = un champ documenté « mirrored from
`HirFunction::x` » ; fixture acceptée = `local_index` tel quel. Plus la
suppression du champ, qui rougit `arena_scope.rs` jusqu'à ce qu'il lise le HIR.

---

### C8 — Deux `unsupported(…)` portent leur message en clair au site d'appel — `P2`

**Symptôme.** Deux diagnostics contournent `error/msg/*` et écrivent leur texte
sur place, contre CONV-008.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/transitions.rs:65`
`.ok_or_else(|| unsupported("Shared::wrap requires a class payload type"))?;`
`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/transitions.rs:118`
`.ok_or_else(|| unsupported("Shared::try_unwrap requires a class payload type"))?;`

Tous les autres sites `unsupported(` du crate passent par une constante ou une
factory (`msg::SPAWN_CLASS_NO_CTOR`, `msg::DOWNCAST_NEEDS_RTTI`,
`msg::call_target_not_implemented`, `msg::safe_field_non_pointer`, …).

**Risque.** Faible en soi. Le vrai coût est qu'il s'agit de deux messages
**presque identiques** : le jour où la formulation change, l'un des deux reste.
Et le watchdog `check_no_format_in_diag.sh` ne les voit pas — il cherche un
`format!` multi-ligne, pas un littéral simple.

**Correction.** `msg::shared_transition_needs_class_payload(op: SharedTransition)`
dans `error/msg/runtime.rs`, avec `SharedTransition::{Wrap, TryUnwrap}` — un
message, deux appelants.

**Garde.** Un test dans `error/msg/runtime.rs` qui vérifie que les deux
variantes rendent des textes distincts et contiennent chacune le nom de
l'opération (motif déjà en place : `error/mod.rs:187`
`test_method_out_of_range_keeps_id_order`).

---

### C9 — `CodegenError` ne porte **aucun span**, et son API le prétend — `P2`

**Symptôme.** Toute erreur de codegen s'affiche sans localisation dans la
source. Les accesseurs prévus pour ça rendent `None` inconditionnellement.

**Preuve.** `crates/3-codegen/axle_codegen/src/error/mod.rs:62-72`

```rust
pub fn span(&self) -> Option<axle_diagnostics::Span> { None }
pub fn hint(&self)  -> Option<String>                { None }
```

Aucune des cinq variantes de `CodegenError` (`error/mod.rs:21-52`) ne porte de
champ `span`.

**Risque.** Un `internal_err(msg::…)` déclenché par un programme utilisateur —
et il y en a : `expr/casts.rs:55` (`CastKind::Downcast`),
`expr/match_expr.rs:194` (motif non supporté), `mem/field.rs:129` (`?.` sur un
non-pointeur) — affiche « Internal codegen error: … » sans une ligne, sans un
caret. L'utilisateur ne sait pas où regarder. CONV-024 impose un `Span` réel à
tout diagnostic ; le crate se conforme à la lettre (zéro `Span::dummy()`) parce
qu'il n'a aucun span du tout.

**Correction.** Deux temps, indépendamment livrables :
1. `CodegenError::Internal { message, span: Option<Span> }` et
   `Unsupported { feature, span: Option<Span> }` — les deux variantes qu'un
   programme utilisateur peut atteindre. `span()` rend le champ.
2. Les lowerers ont l'`HirExpr` / `HirStmt` sous la main : `expr.span` est
   disponible à chaque site listé ci-dessus. `internal_err_at(span, msg)` à
   côté d'`internal_err`.

**Garde.** Un sample `compile_fail` avec `// EXPECT_ERROR:` qui déclenche
`DOWNCAST_NEEDS_RTTI`, plus une assertion du harnais sur la présence d'une
ligne dans la sortie. Sans le fix, la sortie ne contient pas de numéro de
ligne.

---

### C10 — `hir_codegen/mod.rs` maintient deux orthographes pour six modules — `P2`

**Symptôme.** Un bloc de ré-exports aliasés sous `#[allow(unused_imports)]`
donne à six modules un second nom, et l'`allow` empêche de savoir lesquels sont
morts.

**Preuve.** `crates/3-codegen/axle_codegen/src/hir_codegen/mod.rs:81-91`

```rust
#[allow(unused_imports)]
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount, stack as alloca};
#[allow(unused_imports)]
pub(crate) use expr::{calls, casts, control, dispatcher as dispatch_expr, logic,
                      match_expr, numeric, range_value, rtti, strings, stubs, super_call};
#[allow(unused_imports)]
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
#[allow(unused_imports)]
pub(crate) use stmt::dispatcher as dispatch_stmt;
```

Le commentaire (lignes 75-80) l'assume : « let the file tree be reorganised
without churning every call site. New imports should prefer the canonical
nested path ».

**Risque.** L'intention est bonne — découpler l'arborescence des sites d'appel —
mais le moyen supprime le seul signal qui dirait quand la migration est finie.
`#[allow(unused_imports)]` éteint le compilateur exactement sur la question
« ce nom sert-il encore ? ». Un lecteur cherchant `alloca` trouve
`alloc::stack` ; un autre cherchant `alloc::stack` ne trouve pas les sites qui
disent `alloca`. Le grep, qui est ici la seule discipline (`mod.rs:21-22` dit
explicitement « enforced socially — no CI watchdog »), cesse de fonctionner.

**Risque aggravant** : la réorganisation proposée en §Architecture cible passe
par ces alias. Les garder pendant la migration, c'est garantir qu'ils survivront
après.

**Correction.** Retirer les quatre `#[allow(unused_imports)]`, laisser le
compilateur nommer les alias morts, les supprimer, puis réécrire les sites
restants sur le chemin canonique. Zéro alias à l'arrivée.

**Garde.** L'absence de l'`allow` : le build rougit sur le premier alias
inutilisé. C'est la garde la moins chère du rapport.

---

### C11 — Le commentaire qui documente un correctif raconte l'histoire du bug — `P2`

**Symptôme.** Le doc-comment de `collect_owning_variants` — le correctif P0 déjà
livré sur la classification des payloads d'énum — narre l'état antérieur du
code, ce que CONV-031 interdit.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/stmt/drop_enum.rs:204-211`

> « […] the `drop_insertion` collector and this collector **previously agreed by
> convention** — codegen **re-derived** the partition with its own `if matches!`
> chain and a `debug_assert!` **asking a future reader** to keep the two in
> step. »

**Risque.** CONV-031 est catégorique : « le code décrit ce qui *est* ». Ce
paragraphe ne se comprend que pour qui a connu l'avant. Dans six mois, un
lecteur cherche le `if matches!` décrit et ne le trouve pas. La narration
historique appartient au CHANGELOG et à l'annotation de tag, pas au `//`.

C'est un cas instructif : le correctif d'un constat P0 a introduit une
violation P2 en documentant sa propre valeur. Le motif se reproduira à chaque
constat de ce rapport qu'on corrigera — d'où sa présence ici.

**Correction.** Réécrire au présent, en énonçant l'invariant et non son
histoire :

> « La classification vient de `HirType::enum_payload_drop`. Une seule forme
> lue par la porte de déclaration, le collecteur de `drop_insertion` et ce
> collecteur : le désaccord n'est pas représentable. »

**Garde.** `tools/watchdogs/check_no_temporal_marker.sh` attrape les marqueurs
de processus (`audit B.7`, `TODO`) mais pas la narration au passé — CONV-031
le dit lui-même (« historical narration, which collides with legitimate
present-tense English when grepped mechanically »). Étendre la porte à un motif
étroit et sans faux positif : `previously ` / `no longer ` / `used to ` en début
de proposition dans un `///` ou `//!`. Fixture rejetée = le paragraphe
ci-dessus ; fixture acceptée = un `///` employant « previous » comme adjectif
(`the previous block`).

---

### C12 — La fermeture des descendants d'une classe est **reconstruite par un parcours de graphe** à l'émission — `P1`

**Symptôme.** Pour `x is Class`, l'ensemble des `TypeId` que le test doit
accepter est calculé sur place par un parcours du graphe d'héritage, alors que
le chemin jumeau — `x is Trait` — lit une fermeture stampée par sema.

**Preuve.** `crates/3-codegen/axle_codegen/src/hir_codegen/expr/rtti.rs`

```
:106  fn accept_set(cg, against: TypeId) -> Vec<TypeId>
:108      branche trait  → cg.hir.trait_impl_closure(against)      ← lit un stamp
:117  fn collect_descendants(cg, target: TypeId) -> Vec<TypeId>    ← parcourt
:137  fn reaches(cg, start: TypeId, target: TypeId) -> bool        ← parcourt
```

L'asymétrie **dans la même fonction** est le signal : rien n'empêche sema de
stamper la fermeture des descendants de classe comme elle stampe déjà celle des
implémentations de trait. C'est un oubli, pas une impossibilité.

**Risque.** Deux modes, l'un lent, l'autre faux.
*Lent* : `collect_descendants` est un parcours borné par
`MAX_INHERITANCE_DEPTH` **refait à chaque site `is`**. Une hiérarchie profonde
testée dans une boucle chaude paie le parcours à chaque compilation du site.
*Faux* : sema possède déjà une passe de fermeture de sous-classes
(`subclass_closure.rs`, qui ne couvre que `Exception` — cf.
`.claude/roadmap/responsibility-audit.md:127`). Le jour où elle est étendue,
il y a **deux** fermetures — une stampée, une recalculée — et un `x is Base`
peut accepter un ensemble et un `catch e : Base` un autre. Les deux
constructions posent pourtant la même question.

**Correction.** Une passe jumelle de `subclass_closure` qui stampe
`class_descendant_closure` sur `HirProgram`, et
`read::class::descendants(cg, ty) -> &[TypeId]` côté codegen.
`collect_descendants` et `reaches` disparaissent.

**Garde.** Un sample à trois niveaux d'héritage (`A ← B ← C`) qui teste
`c is A`, `b is A`, `a is C`, et compte les succès dans le code de sortie.
Sans le fix, tronquer `MAX_INHERITANCE_DEPTH` à 1 change le compte — avec le
fix, la fermeture stampée est complète et le compte tient.

---

### C13 — La **forme d'adressage** et la **borne de la garde** viennent de deux sources indépendantes — `P0`

**Symptôme.** Dans le GEP d'un `arr[i]`, la forme d'adressage (`[0, i]` typé
inline contre `[i]` plat) est dérivée du **type du receveur** par codegen, alors
que la longueur employée par la garde de bornes vient de `len_source`, **stampé
par sema**. Rien ne lie les deux.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs`

```
:174   let direct_array = receiver.ty.peel_array().filter(|t| t.is_static_array());
:237   let shape: ElemGep = if let Some(arr_hir) = direct_array {
           ElemGep::Inline(...)                          ← forme, dérivée du TYPE
       } else if let HirLenSource::Const(n) = len_source {
           ...                                           ← borne, STAMPÉE
```

Le fichier documente lui-même le danger, lignes 219-230 : « deux prédicats qui
s'accordent par coïncidence sont un canal de drift (CONV-001) ». Le
commentaire vise la paire garde/forme — mais `direct_array` est exactement ce
prédicat coïncident, et il n'est confronté à `len_source` nulle part.

**Risque — corruption de pile silencieuse.** Si `len_source` est un jour stampé
`Header` (ou `Unknown`) pour un receveur dont `receiver.ty` reste un tableau
statique `T[N]`, alors :
1. `direct_array` gagne la première branche → adressage `[0, i]` **inline**, sur
   un buffer de pile sans en-tête ;
2. la garde, elle, appelle `load_dynamic_array_len`, qui lit 8 octets **avant**
   ce buffer — un tableau statique n'a pas d'en-tête `[cap|len]`.

La longueur lue est un mot de pile arbitraire. Si elle est grande, un index
réellement hors bornes passe la garde et le GEP inline écrit **hors de
l'allocation, sur la pile** — écrasement d'un slot voisin, d'une adresse de
retour, sans aucun diagnostic. Si elle est petite, un accès légitime panique.

Le scénario n'est pas actif aujourd'hui : la passe `len_source` et le type de
nœud s'accordent. Mais l'accord n'est vérifié par rien, et la conséquence d'un
désaccord n'est pas un IR invalide — c'est un binaire qui écrit à côté.

**Correction.** Un seul fait porte les deux questions. `HirLenSource` gagne la
forme d'adressage qui lui correspond, ou — plus simple et plus honnête — un
champ `addressing: ArrayAddressing` sur `HirIndexExpr` / `HirLValue::Index`,
stampé par la même passe que `len_source`, avec un `match` total :

```rust
/// Comment l'adresse d'un élément se calcule, et d'où vient sa borne.
/// Les deux voyagent ensemble parce qu'ils décrivent le même buffer.
pub enum ArrayAddressing {
    /// `[N x T]` inline : GEP `[0, i]`, borne = `N` (constante).
    StaticInline { len: u64 },
    /// Buffer à en-tête `[cap|len]` : GEP `[i]` plat, borne lue à `base-8`.
    Headered,
    /// Buffer nu de longueur connue : GEP `[i]` plat, borne constante.
    FlatConst { len: u64 },
    /// Borne non prouvable : GEP `[i]` plat, garde depuis une longueur passée.
    FlatDynamic,
}
```

Le désaccord devient **non représentable** : une seule valeur choisit la forme
*et* la borne. C'est le traitement qu'`enum_payload_drop()` a déjà reçu.

**Garde.** Un sample qui **tourne** :
`tests/samples/compile_pass/arrays/static_inline_guard_reads_no_header.axle` —
un tableau statique local `T[8]` indexé par une variable, précédé sur la pile
d'un local dont on lit la valeur **après** l'accès, avec `// EXPECTED_EXIT:` sur
cette valeur. Sans le fix, forcer `len_source` à `Header` pour ce nœud fait lire
un mot de pile arbitraire comme longueur : soit le sample panique, soit il
écrase le local voisin et le code de sortie change. Un test d'IR ne voit rien —
les deux formes sont un IR parfaitement valide.

---

### C14 — Quatre builtins **choisissent leur algorithme** depuis la forme du type, hors dispatcheur déclaré — `P1`

**Symptôme.** `compare`, `hash_key`, `sortKey` et `print` sélectionnent chacun
un backend complet en matchant `HirType`, dans des fichiers qui ne figurent pas
dans la whitelist CONV-002.

**Preuve.**

| Site | Fonction | Ce qui est choisi |
|---|---|---|
| `builtins/cmp3.rs:66-92` | `lower_compare` | deux `icmp` signés / non signés, `fcmp` NaN-last, `__stringCompare`, ou identité de pointeur |
| `builtins/hash.rs:100-137` | `lower_hash_key` | `hash_string`, mix i64 inline, widen + mix, `ptrtoint` + mix |
| `builtins/sortkey.rs:60-79` | `lower_sort_key` | clé entière signée / non signée, clé f64, clé f32, `_ => Ok(0)` |
| `builtins/print.rs:109-160` | `coerce_print_arg` | spec printf + coercion `sext`/`zext`/`fpext`/`ptrtoint` |

Le module-doc de `cmp3.rs` revendique le choix (« dispatched here at codegen
rather than in sema ») — l'argument étant la monomorphisation « oblivious ».
C'est un argument recevable ; ce qui ne l'est pas, c'est qu'il soit **implicite**.
La whitelist CONV-002 existe précisément pour que les exceptions soient nommées.

Cas voisin, plus fin — `crates/3-codegen/axle_codegen/src/hir_codegen/ops/arith.rs:102-109` :

```rust
let signedness = if matches!(op, ArithOp::Div | ArithOp::Mod)
    && cg.hir.nonneg_values.contains_key(&lhs.id)
    && cg.hir.nonneg_values.contains_key(&rhs.id)
{ ScalarSignedness::Unsigned } else { signedness };
```

Ici codegen **outrepasse** le stamp `signedness` reçu en paramètre, par une
inférence combinant deux entrées d'une *autre* table sema. Le raisonnement est
juste (deux opérandes prouvés non négatifs → `udiv` équivaut à `sdiv` et est
plus court), mais c'est sema qui devait le tirer : elle a les deux faits.

**Risque.** Faible en correction, réel en évolution. Une variante `HirType`
ajoutée (un entier 128 bits, un flottant demi-précision) tombe dans le
`_ => Ok(0)` de `sortkey.rs:78` — une clé de tri constante, donc un tri qui ne
trie plus, sans erreur. Les trois autres rendent un `internal_err`, ce qui est
correct mais tardif : sema aurait pu refuser à la déclaration.

**Correction.** Deux gestes indépendants :
1. **Nommer les exceptions.** Ajouter `builtins/{cmp3,hash,sortkey,print}.rs` à
   la whitelist CONV-002 avec la justification (« monomorphisation oblivious :
   un seul `BuiltinId` sert tous les types ; le backend est une propriété du
   type de l'argument, pas du programme »). Une exception déclarée n'est plus
   une dérive.
2. **Supprimer le `_` de `sortkey.rs:78`.** Énumérer chaque variante et rendre
   `internal_err` pour les non supportées, comme les trois autres. Le
   `_ => Ok(0)` est le seul silence de la famille.
3. Pour `arith.rs:102-109` : la question « cette division peut-elle être non
   signée ? » est un fait sema. `hir_analyses::index_signedness` calcule déjà la
   non-négativité ; qu'elle stampe `div_signedness` sur le nœud `Arith`.

**Garde.** Pour le point 2 : un test unitaire qui appelle `lower_sort_key` avec
chaque variante scalaire de `HirType` et vérifie qu'aucune ne rend `Ok(0)` sans
avoir été explicitement listée. Sans le fix, ajouter une variante fait passer le
test en silence.

---

### C15 — Le même lookup « la fonction en cours » est réécrit **sept fois** — `P2`

**Symptôme.** `cg.hir.functions.get(fid.0 as usize)` est réimplanté à la main à
sept endroits, alors que `ctx/resolve.rs` existe pour centraliser exactement ce
motif — mais seulement pour `mcg.functions` (la table LLVM), pas pour
`hir.functions`.

**Preuve.**
`hir_codegen/exit.rs:180` (`current_fn_is_main`) ·
`exit.rs:200` (`wrap_enum_return`) ·
`exit.rs:216` (`async_resume_logical_ty`) ·
`exit.rs:231` (`zero_for_promoted_return`) ·
`ctx/resolve.rs:105` (`current_async_frame`) ·
`concurrency/coro_create.rs:84` ·
`concurrency/spawn.rs:149` (`resolve_target`).
Six de ces sept lisent `current_fn_id` juste avant.

**Risque.** Le motif lui-même est sûr (`.get()` borné). Le coût est ailleurs :
c'est **l'accès direct à `cg.hir` disséminé** qui rend le contrat non
mécanisable. Tant que sept fichiers ouvrent la table du HIR, aucun watchdog ne
peut dire « seul `read/` lit le HIR » — la règle proposée en §Architecture cible
est inapplicable sans ce nettoyage.

**Correction.** `ProgramCodegen::current_fn(&self) -> Option<&'hir HirFunction>`
dans `ctx/resolve.rs`, à côté de `resolve_function`. Les sept sites deviennent
`cg.current_fn()?`. C'est aussi le premier pas concret vers `read/`.

**Garde.** Le watchdog `check_hir_read_is_confined.sh` de la §Architecture
cible, activé sur ce seul motif d'abord : `cg.hir.functions.get(` interdit hors
`ctx/resolve.rs`. Fixture rejetée = un des sept sites tel quel ; fixture
acceptée = `resolve.rs` lui-même.

---

### C16 — La sélection du backend de division est décidée par **sept prédicats combinés** dans codegen — `P1`

**Symptôme.** Le remplacement d'une division par un shift ou par une
multiplication magique est décidé par une conjonction de sept conditions
hétérogènes — deux stamps sema, trois options de compilation, deux formes de
valeurs LLVM — évaluée à l'émission.

**Preuve.** `crates/3-codegen/axle_codegen/src/hir_codegen/ops/magic_div.rs:74`

```rust
let eligible = matches!(op, ArithOp::Div | ArithOp::Mod)
    && matches!(result_ty, HirType::I64)
    && signedness.is_signed()
    && cg.opts.runtime_div_magic_ok
    && !cg.hir.nonneg_values.contains_key(&lhs.id)
    && cg.opts.opt_level.wants_runtime_div_magic()
    && cg.hir.loop_invariant_divisors.contains(&node_id)
    && ri.get_sign_extended_constant().is_none();
```

La fonction porte `#[allow(clippy::too_many_arguments)]` (7 paramètres) — le
signal était déjà là. Son voisin
`crates/3-codegen/axle_codegen/src/hir_codegen/ops/const_div.rs:39-122`
`const_int_div_strength_reduce` fait le même genre de choix, mais depuis la
**valeur constante LLVM** du diviseur (`is_power_of_two`, `c ∈ {-1, 0, 1}`).

**Risque, et une distinction à trancher.** Les deux sites ne sont pas de même
nature :
- `const_div.rs` classe une **constante LLVM déjà matérialisée**. C'est une
  optimisation backend classique — LLVM ferait la même. Aucune passe sema n'a
  d'avis à donner. **Ce n'est pas une violation** ; c'est le travail de codegen.
- `magic_div.rs` mélange trois registres : des faits sema
  (`nonneg_values`, `loop_invariant_divisors`), des options de build
  (`runtime_div_magic_ok`, `wants_runtime_div_magic`), et des formes. La partie
  sema n'a rien à faire dans cette conjonction : sema sait déjà si un diviseur
  est invariant de boucle et si le dividende est non négatif — elle peut donc
  répondre à « ce site est-il éligible au magic-multiply ? » et le stamper.

Le risque concret : la mémoire du projet enregistre un piège proche
(`div_guard_elision_wrapping_landmine` — élider la garde de division depuis un
« diviseur local croissant » est **non sound**, l'addition Axle *wrappe*, donc
le diviseur peut atteindre `-1` et `INT_MIN % -1` est un UB). Une conjonction de
sept termes dispersée entre codegen et sema est exactement le terrain où ce
genre de raisonnement se refait mal.

**Correction.** Un champ `div_lowering: Stamped<DivLowering>` sur le nœud
`Arith`, écrit par une passe sema qui possède les deux faits :

```rust
/// Comment une division / un modulo entier est abaissé.
pub enum DivLowering {
    /// `sdiv` / `srem` avec la garde runtime.
    Guarded,
    /// `udiv` / `urem` : les deux opérandes sont prouvés non négatifs.
    Unsigned,
    /// Éligible au magic-multiply runtime : diviseur invariant de boucle,
    /// non constant, dividende non prouvé non négatif.
    LoopInvariantMagic,
}
```

Les trois options de build (`runtime_div_magic_ok`,
`wants_runtime_div_magic`) restent côté codegen — ce sont des propriétés de la
*cible* et du *niveau*, pas du programme ; codegen a le droit de refuser
`LoopInvariantMagic` et de retomber sur `Guarded`. La conjonction passe de sept
termes à deux : `read` le fait, puis « la cible le permet-elle ? ».

**Garde.** Le corpus a déjà `crates/6-tools/axle_cli/tests/integration/loop_invariant_divisor.rs`.
Le compléter par un sample **qui tourne** : une division par un diviseur
invariant valant `-1` avec un dividende `i64::MIN`, `// EXPECTED_EXIT:` sur le
code de panique attendu. Sans le fix, une éligibilité mal recomposée émet le
magic-multiply au lieu de la garde et le programme ne panique pas.

---

### C17 — Six séquences d'émission recopiées, dont une qui perd une métadonnée — `P1`

**Symptôme.** Plusieurs séquences d'IR identiques sont réécrites en plusieurs
exemplaires. Dans un cas, les copies divergent déjà.

**Preuve, par séquence.**

**(a) Chargement de l'en-tête `[capacity | length]` — 4 implémentations.**
L'implémentation canonique est
`mem/index/gep.rs:295-312` `load_dynamic_array_len`, **seule à attacher
`!invariant.load`**. Les trois autres l'omettent :
`aggregates/array/concat.rs:214-232` (`spread_len`) ·
`alloc/array_free.rs:249-261` (`emit_element_walk`) ·
`aggregates/array/repeat.rs:161-174` (`array_repeat_headered`).
Une quatrième variante encore différente charge directement depuis `base` sans
passer par `header_slot` : `alloc/array_free.rs:174-179`.
La divergence est **déjà réalisée** : trois chargements sur quatre interdisent à
LLVM de hisser la longueur hors d'une boucle. C'est le seul cas du rapport où
le doublon a déjà coûté quelque chose.

**(b) Séquence d'allocation — 6 sites.**
`déclarer l'allocateur → appeler → attach_alloc_align → attach_dereferenceable
→ expect_ptr(call_site_basic(…))` :
`mem/malloc_array.rs:154-206` (`emit_buffer_realloc`) ·
`:221-262` (`emit_buffer_alloc`, branche huge) ·
`:319-345` (`emit_libc_malloc`) ·
`aggregates/array/alloc.rs:99-141` (`try_calloc_buffer`) ·
`:198-259` (`malloc_array_buffer`, deux branches inline).
Le côté **libération**, lui, est unifié : `alloc/tier_resolver.rs:110-132`
`emit_buffer_free`. L'asymétrie montre que le helper est faisable — il a été
écrit d'un côté seulement.

**(c) Diamant de garde `is_null` — 7 sites.**
`append_in ×2 → is_null → cond_br → repositionner` :
`alloc/refcount/mod.rs:192-205` · `:283-299` ·
`mem/reclaim_slot.rs:45-58` ·
`alloc/array_free.rs:81-90` · `:307-308` ·
`alloc/free.rs:57-65` ·
`mem/field.rs:151-163`.
Le diamant *panic* équivalent est pourtant déjà centralisé
(`runtime/call_builder.rs` `emit_runtime_guard`).

**(d) Appel runtime `void(ptr)` — 2 sites verbatim.**
`stmt/cleanup.rs:18-32` (`lower_string_free`) et `:37-51`
(`lower_mutex_destroy`) : `lower_expr → expect_pointer → RuntimeCall::new(…)
.arg_ptr(ptr).build(…)`. Seuls le symbole et deux labels changent.

**(e) GEP plat mono-index + store d'élément — 2 sites.**
`aggregates/array/heap_init.rs:50-58` (inline) et
`aggregates/array/concat.rs:236-255` (`store_slot`, factorisé localement mais
non partagé).

**(f) Coercions d'argument printf — 3 jumelles.**
`builtins/print.rs:165-177` (`sext_to_i32`), `:181-193` (`zext_to_i32`),
`:200-213` (`fpext_to_f64`) : même squelette, seule l'extension change.

**Risque.** (a) est une perte de performance déjà encaissée et un précédent :
une métadonnée ajoutée au canonique n'atteindra pas les copies. (b) et (c)
n'ont pas encore divergé, mais chaque site est une occasion d'oublier
`attach_dereferenceable` (LLVM perd alors le droit de spéculer le chargement)
ou de mal repositionner le builder après le diamant.

**Correction.** Cinq helpers nommés, dans leur fichier de la cible :

```rust
// hir_codegen/memory/address/header.rs
/// Longueur d'un buffer à en-tête, chargée depuis `base - 8` avec
/// `!invariant.load` : l'en-tête est écrit une fois à l'allocation.
pub(in crate::hir_codegen) fn load_headered_len<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>, base: PointerValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError>;

// hir_codegen/memory/tier/route.rs
/// Émettre un appel d'allocation et stamper les attributs que LLVM
/// attend sur son résultat (`align`, `dereferenceable`).
pub(in crate::hir_codegen) fn emit_buffer_alloc<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>, plan: &BufferAllocPlan<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError>;

// hir_codegen/memory/release/guard.rs
/// Exécuter `body` seulement si `ptr` est non nul. Le builder ressort
/// positionné sur le bloc de continuation, quel que soit le chemin.
pub(in crate::hir_codegen) fn when_non_null<'ctx, F>(
    cg: &mut ProgramCodegen<'ctx, '_>, ptr: PointerValue<'ctx>,
    labels: NullGuardLabels, body: F,
) -> Result<(), CodegenError>
where F: FnOnce(&mut ProgramCodegen<'ctx, '_>) -> Result<(), CodegenError>;

// hir_codegen/runtime/call_builder.rs
/// Abaisser `operand` en pointeur et appeler `symbol(ptr) -> void`.
pub(in crate::hir_codegen) fn emit_void_ptr_call<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>, operand: &HirExpr,
    symbol: &'static str, labels: VoidCallLabels,
) -> Result<(), CodegenError>;

// hir_codegen/aggregate/array/store.rs
/// GEP plat `[i]` + store de `value`, sur un buffer sans en-tête typé.
pub(in crate::hir_codegen) fn store_flat_elem<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>, base: PointerValue<'ctx>,
    elem_ty: BasicTypeEnum<'ctx>, index: IntValue<'ctx>,
    value: BasicValueEnum<'ctx>,
) -> Result<(), CodegenError>;
```

**Garde.** Pour (a), la seule qui ait déjà coûté : un test d'IR est ici
**légitime** parce que la propriété *est* une métadonnée —
`crates/6-tools/axle_cli/tests/integration/` gagne un cas qui compte les
`!invariant.load` sur les quatre chemins de chargement de longueur et exige
qu'ils soient quatre. Sans le fix, le compte est de un.

---

### C18 — La traduction `HirType` ↔ ABI est éparpillée en **cinq classificateurs indépendants** — `P1`

**Symptôme.** Cinq fonctions différentes, dans quatre fichiers, matchent
`HirType` pour répondre à des variantes de la même question : comment cette
valeur traverse-t-elle une frontière ABI ?

**Preuve.**

| Site | Fonction | Question posée |
|---|---|---|
| `concurrency/thunk.rs:295-363` | `widen_value_to_i64` | valeur → `i64` (zext / sext / bitcast / ptrtoint / box) |
| `concurrency/await_op.rs:219-297` | `narrow_i64_to_hir_type` | `i64` → valeur (l'inverse exact) |
| `concurrency/thunk.rs:158-169` | `widen_call_result` | scalaire ou boxé ? (`Tuple` / `User` / `Array` → boxé) |
| `hir_codegen/types.rs:84-92` | `is_pointer_class_param` | un `User(class)` passe-t-il par pointeur ou par valeur ? |
| `ctx/llvm_helpers.rs:214-231` | `loaded_pointer_alignment` | ce load mérite-t-il `!align` ? |

Les deux premiers portent chacun un commentaire disant qu'ils doivent rester
symétriques (`thunk.rs:293-294`, `await_op.rs:216-217`) — **treize arms tenus en
phase par une phrase**. `is_pointer_class_param` combine trois ensembles
peuplés séparément (`class_value_type_ids`, `trait_type_ids`,
`stdlib_handle_classes`).

**Risque.** L'asymétrie widen/narrow est le mode de défaillance le plus direct
du crate : un type ajouté au widen mais pas au narrow produit une valeur
correctement empaquetée dans le thunk et **mal dépaquetée** à l'await. Pour un
`HeapOwned<T>`, cela veut dire un pointeur reconstruit depuis le mauvais chemin
— déréférencement d'une valeur qui n'est pas une adresse, ou pire, une adresse
plausible. Aucun `module.verify()` ne l'attrape : les deux côtés sont des `i64`.

**Correction.** Un encodeur/décodeur unique, où la symétrie est **structurelle
et non documentaire** :

```rust
/// Comment une valeur Axle est encodée dans le mot `i64` de l'ABI
/// de tâche. Une seule table : `encode` et `decode` en sont les deux
/// projections, donc l'asymétrie n'est pas représentable.
pub enum Abi64Encoding {
    /// Entier signé de N bits, sign-étendu.
    SignExtend { bits: u32 },
    /// Entier non signé de N bits, zéro-étendu.
    ZeroExtend { bits: u32 },
    /// Flottant, réinterprété bit à bit.
    Bitcast { bits: u32 },
    /// Pointeur, `ptrtoint` / `inttoptr`.
    Pointer,
    /// Agrégat : alloué sur le tas, l'`i64` est l'adresse de la boîte.
    Boxed { layout: HeapStructLayout },
    /// Unit : la valeur est zéro et n'est jamais relue.
    Unit,
}

impl Abi64Encoding {
    /// Encodage d'un type — la SEULE classification. Vit dans `axle_hir`.
    pub fn of(ty: &HirType) -> Result<Self, ...>;
    pub fn encode<'ctx>(&self, cg: …, v: BasicValueEnum<'ctx>) -> Result<IntValue<'ctx>, …>;
    pub fn decode<'ctx>(&self, cg: …, w: IntValue<'ctx>) -> Result<BasicValueEnum<'ctx>, …>;
}
```

`widen_call_result` devient `matches!(Abi64Encoding::of(ty)?, Boxed { .. })`.
`is_pointer_class_param` devient un champ `param_abi: ParamAbi` stampé sur
`HirParameter` (sema possède les trois ensembles).

**Garde.** Un test de round-trip **exhaustif sur l'enum**, pas sur une liste :
pour chaque variante de `Abi64Encoding`, `decode(encode(v)) == v` sur une valeur
témoin. Sans le fix, il n'existe aucun endroit où écrire un tel test — c'est
précisément le symptôme. Doublé d'un sample qui `spawn` puis `await` une
fonction rendant chaque forme de type, avec `// EXPECTED_EXIT:` sur une somme
de contrôle des valeurs reçues.

---

### C19 — Deux faits sont **recomposés par combinaison de champs** au lieu d'être lus — `P2`

**Symptôme.** Deux décisions structurelles sont reconstituées à l'émission en
croisant plusieurs champs, alors qu'elles pourraient être un seul enum stampé.

**Preuve.**

`crates/3-codegen/axle_codegen/src/hir_codegen/rtti_tag.rs:49-64` —
l'emplacement du slot `__type_id` (tête / queue / absent) est calculé en
combinant trois faits sema indépendants :

```rust
self.class_def(ty).is_some()
    && !self.hir.class_is_throwable(ty)
    && !self.hir.tagless_classes.contains(&ty)
```

`crates/3-codegen/axle_codegen/src/hir_codegen/functions/return_policy.rs:60-62` —
le fait « `main` a été promu vers `i32` » est reconstitué en comparant deux
champs :

```rust
let main_promoted = matches!(f.return_type, HirType::Unit)
    && f.is_program_entry()
    && f.effective_return_type != f.return_type;
```

**Risque.** Modéré, et honnêtement plus faible que ce que la forme suggère.
`rtti_tag.rs` est le **point d'entrée unique** appelé à la fois par
`decl_types.rs` (qui déclare le layout) et par `alloc/heap.rs::stamp_type_id`
(qui écrit le tag) — il n'y a donc pas de double dérivation désynchronisée. Le
défaut est de forme : une décision de layout structurel devrait être un enum,
pas une conjonction booléenne reconstituée.

Pour `return_policy.rs`, le commentaire assume le raccourci (« Detect by
comparing the two — no need to re-check `f.name == "main"` »). Il a raison de
ne pas comparer le nom ; il a tort de comparer des types. Si un jour la
promotion rend un type *égal* au `return_type` déclaré pour une autre raison,
le prédicat répond faux.

**Correction.**

```rust
/// Où vit le slot RTTI `__type_id` dans le layout d'une classe.
pub enum RttiTagPlacement {
    /// Slot 0 — classe normale.
    Leading,
    /// Dernier slot — classe throwable (le préfixe est l'en-tête runtime).
    Trailing,
    /// Aucun slot : la classe est déclarée sans tag.
    Absent,
}
```

stampé sur `HirTypeDef::Class` par la passe de layout, et
`return_promotion: ReturnPromotion { None, MainToI32 }` sur `HirFunction`,
écrit par `main_signature::run` — la passe qui *fait* la promotion.

**Garde.** Pour `RttiTagPlacement` : le compilateur Rust, via un `match` total
aux deux sites lecteurs. Pour `ReturnPromotion` : le sample `exit_code.axle`
existant (`tests/samples/compile_pass/exit_code.axle`) couvre déjà le chemin
promu ; ajouter le cas `main` déclaré `-> i32` explicitement, qui ne doit **pas**
être marqué promu.

---

### C20 — Trois stratégies de teardown / routage sont classées depuis la **forme du type** — `P0`

**Symptôme.** Trois décisions qui gouvernent une libération de ressource ou le
choix d'un chemin d'exception sont prises en matchant la forme d'un `HirType` à
l'émission.

**Preuve.**

**(a) `concurrency/coro_create.rs:186-206` — `result_drop_descriptor`.**

```rust
match return_ty.peel_nullable() {
    HirType::String     => (ASYNC_RESULT_DROP_STRING, …),
    HirType::HeapShared(_) => (ASYNC_RESULT_DROP_SHARED, …),
    HirType::HeapOwned(_)  => (ASYNC_RESULT_DROP_OWNED, …),
    _ => (ASYNC_RESULT_DROP_NONE, None),
}
```

Ce descripteur est transmis au runtime : il décide **comment le résultat d'une
tâche async abandonnée est libéré**. Le `_ => NONE` est le point de rupture.

**(b) `exceptions/throw.rs:109-130` — `stdlib_exception_name`.**
Pèle récursivement `HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` /
`ArenaRef` / `Nullable` pour extraire un `HirType::User(id)`, puis teste
l'appartenance à `stdlib_exception_classes`. Le résultat choisit entre
`emit_native_throw_and_unwind` et `emit_runtime_throw` — deux chemins de
propagation différents. Or `HirThrowStmt` porte **déjà** `thrown_class`, écrit
par le même peeling côté sema (`throw.rs:38-39` le lit).

**(c) `expr/super_call.rs:24-42` — repli de résolution.**
Quand `sc.base_ctor` (le stamp sema) est `None`, codegen re-résout la chaîne
classe-base → constructeur à la main via `cg.indices.class_bases` /
`cg.indices.constructors` (lignes 30-40). Documenté « diagnostic-only path » —
mais c'est bien codegen qui reconstruit une décision faute de stamp.

**Risque — (a) est le plus grave du rapport avec C13.**
Une variante de type ajoutée (un futur `HeapArena<T>` possédant, un
`Nullable<Nullable<T>>`, un agrégat contenant une `String`) tombe dans
`_ => ASYNC_RESULT_DROP_NONE`. Le runtime ne libère alors **rien** pour le
résultat d'une tâche abandonnée : une fuite par tâche, proportionnelle à la
charge, invisible en test court. C'est exactement le motif que le correctif
`enum_payload_drop` a éliminé ailleurs
(`.claude/roadmap/responsibility-audit.md:46-53` : « un champ classé possédant
en amont mais non matché là produisait un `DropEnumPayload` qui ne libérait
rien »). Le même bug vit encore ici, sur le chemin async.

Pour (b), le risque est un double chemin de throw pour une même exception selon
le point de vue — un `catch` qui ne s'arme pas.

**Correction.**
- (a) `async_result_drop: Stamped<AsyncResultDrop>` sur `HirFunction`, écrit par
  `async_lowering` (à côté d'`async_owned_string_fields`, qui fait déjà ce
  travail) :

```rust
/// Comment le runtime libère le résultat d'une tâche async abandonnée.
pub enum AsyncResultDrop {
    /// Résultat scalaire ou emprunté : rien à libérer.
    None,
    /// `AxleString` possédée : `axle_string_free`.
    String,
    /// `Shared<T>` : décrément de refcount, libération si dernier.
    Shared { class: TypeId },
    /// `own T` : libération directe.
    Owned { class: TypeId },
}
```

  Le `match` devient total, et **une variante de type ajoutée rougit sema**,
  qui est le bon endroit pour trancher.
- (b) `stdlib_exception_name` disparaît : `HirThrowStmt` gagne
  `stdlib_exception: Option<StringId>`, écrit par le même peel qui écrit déjà
  `thrown_class`.
- (c) Le repli disparaît. `base_ctor == None` sur un `super(…)` atteignant
  codegen est une violation de contrat sema → `internal_err`, pas une seconde
  résolution.

**Garde.** Pour (a), la seule qui compte : un sample qui **tourne** —
`tests/samples/compile_pass/concurrency/abandoned_task_result_freed.axle`,
une tâche async rendant une `String` possédée, abandonnée dans une boucle de
N itérations, avec un `// EXPECTED_EXIT:` sur une lecture de la mémoire résidente
(ou, plus simple et plus robuste : sur un compteur de `axle_string_free`
exposé par le runtime en build de test). Sans le fix, forcer le descripteur à
`NONE` fait diverger le compteur — et le sample rougit. Un test d'IR ne voit
rien : le descripteur est une constante `i64` passée à `axle_coro_create`.

---

### C21 — Deux chaînes de libération jumelles, tenues en phase **par un commentaire** — `P0`

**Symptôme.** La séquence de libération de fin de fonction existe en deux
exemplaires : un pour la sortie normale, un pour l'unwind. Elles doivent avoir
le même ordre. Rien ne le vérifie.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cleanup/unwind_chain.rs:32-38`

```rust
cg.flush_pending_defers()?;
cg.emit_pending_cleanups()?;
cg.emit_owned_ffi_string_frees()?;
cg.emit_arena_rewind_if_used()?;
```

`crates/3-codegen/axle_codegen/src/hir_codegen/exit.rs:86-89` — les **mêmes
quatre appels**, réécrits, **plus** la boucle `lifetime_slots` (`exit.rs:96-99`)
que le chemin d'unwind n'a pas.

Le module d'unwind le dit lui-même, `unwind_chain.rs:15-21` : « Ordering matches
the clean-exit chain in `crate::hir_codegen::exit` ». C'est une demande adressée
au futur lecteur, pas un invariant.

Même motif ailleurs : `concurrency/join_resume.rs:49-50` documente être un
miroir de `thunk::build_thunk` (« Mirrors `thunk::build_thunk`'s add-function /
append / position dance ») — et les deux séquences
`thunk.rs:56-69` / `join_resume.rs:55-68`, puis
`thunk.rs:142-144` / `join_resume.rs:284-286`, sont effectivement identiques.

**Risque.** Un cinquième maillon ajouté à la sortie propre et oublié sur
l'unwind produit une ressource libérée quand la fonction retourne mais **pas**
quand elle lève. C'est la classe de fuite la plus difficile à observer : elle
n'apparaît que sur le chemin d'exception, que les tests courts n'exercent que
rarement. La différence actuelle (`lifetime_slots`) est bénigne — la métadonnée
`@llvm.lifetime.end` est best-effort — mais elle prouve que les deux chaînes
peuvent différer sans que quiconque le remarque.

**Correction.** Une seule chaîne, paramétrée par ce qui diffère réellement :

```rust
/// Par quel chemin la fonction quitte sa frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_codegen) enum ExitPath {
    /// Retour normal — la fermeture des lifetimes d'alloca est émise.
    Clean,
    /// Propagation d'exception — les lifetimes ne sont pas fermés
    /// (le chemin est abandonné, la métadonnée est best-effort).
    Unwind,
}

/// L'ordre canonique de libération de fin de frame. Énoncé ici, une fois :
/// defers, puis cleanups LLVM, puis chaînes FFI possédées, puis rembobinage
/// d'arène, puis — seulement sur `Clean` — fermeture des lifetimes.
pub(in crate::hir_codegen) fn emit_frame_release(
    cg: &mut ProgramCodegen<'_, '_>,
    path: ExitPath,
) -> Result<(), CodegenError>;
```

Et pour `thunk` / `join_resume` :

```rust
/// Synthétiser une fonction interne `i64(ptr)` et y positionner le builder.
/// Rend la fonction et le bloc où le builder était, à restaurer par l'appelant.
pub(in crate::hir_codegen) fn open_synth_i64_fn<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>, name: &str,
) -> Result<(FunctionValue<'ctx>, Option<BasicBlock<'ctx>>), CodegenError>;
```

**Garde.** Un sample qui **tourne**, exerçant les deux chemins sur la même
fonction : un corps avec un `defer` qui écrit un marqueur, une chaîne FFI
possédée, et un `synchronized`, appelé deux fois — une fois en retour normal,
une fois en levant — avec `// EXPECTED_EXIT:` sur la somme des marqueurs. Sans
le fix, retirer un maillon d'une seule des deux chaînes fait diverger la somme.
C'est la garde que le commentaire de `unwind_chain.rs:15-21` aurait dû être.

---

### C22 — Quatre signatures où deux arguments interchangeables se suivent — `P1`

**Symptôme.** Des `bool` nus ou des scalaires de même type se suivent en
position, sans que le compilateur puisse détecter une inversion.

**Preuve, par ordre de danger.**

**(a) Deux `bool` nus — `aggregates/array/repeat.rs:28-36`.**

```rust
pub(in crate::hir_codegen) fn array_repeat<'ctx, 'hir>(
    cg, value: &HirExpr, count: &HirExpr,
    uninit_ok: bool, strategy: HirAllocStrategy,
    fill_byte: Option<u8>, headered: bool,
) -> …
```

Site d'appel — `expr/dispatcher.rs:84-86` :
`aggregates::array_repeat(cg, value, count, *uninit_ok, *strategy, *fill_byte, *headered)`.
Inverser `uninit_ok` et `headered` compile. Le premier décide si le buffer peut
rester non initialisé ; le second, s'il porte un en-tête `[cap|len]`. Un buffer
« non initialisé » traité comme « à en-tête » lit une longueur non initialisée.

**(b) Trois `IntValue` puis trois `&str` — `runtime/call_builder.rs:236-244`.**

```rust
pub(in crate::hir_codegen) fn emit_oob_guard<'ctx, 'hir>(
    cg, bad: IntValue<'ctx>, index: IntValue<'ctx>, len: IntValue<'ctx>,
    panic_bb_label: &str, ok_bb_label: &str, call_label: &str,
) -> …
```

Site : `loops/precheck.rs:40-48`. Inverser `index` et `len` produit un message
de panique qui accuse les mauvaises valeurs — un diagnostic qui ment.
Voisin : `emit_runtime_guard` (`call_builder.rs:220-231`) enchaîne **quatre**
`&str`.

**(c) Un groupe qui voyage — `loops/range/latch.rs`.**
`(i_value, header_bb, vectorize_hint, nuw)` traverse `emit_range_update`
(`:90-97`, 5 positionnels), `emit_range_increment_in_body_tail` (`:151-158`, 6)
et `emit_latch` (`:109-115`, 4). Le fichier **voisin**, `range/compare.rs:44-56`,
applique déjà le remède avec `RangeCompare { … }` pour sept champs — la
convention est connue et appliquée à un mètre de là.

**(d) `bool` nu parmi cinq — `mem/malloc_array.rs:59-67`.**
`zero_data: bool` en cinquième position ; sites d'appel
`aggregates/array/heap_init.rs:39` et `aggregates/array/concat.rs:136` passent
un `false` nu, sans indication de sens.

Cas déjà reconnu mais non corrigé : `aggregates/array/concat.rs:261-270`
`copy_spread`, huit paramètres, annoté `#[allow(clippy::too_many_arguments)]`.

**Risque.** (a) est le seul à conséquence mémoire directe. (b) dégrade un
diagnostic. (c) et (d) sont de la charge de lecture.

**Correction.** CONV-014/015, avec les porteurs déjà en usage ailleurs dans le
crate (`SpawnArgsLayout`, `TryCatchLayout`, `RangeCompare`, `IndexAccess`,
`FmaInputs`) comme précédents :

```rust
/// Ce qui décrit le buffer d'un `T[count](v)`.
pub(in crate::hir_codegen) struct ArrayRepeatPlan {
    pub strategy: HirAllocStrategy,
    pub fill: ArrayFill,          // Uninit | Byte(u8) | Value
    pub header: BufferHeader,     // Headered | Bare
}

/// Les trois labels d'un diamant de garde.
pub(in crate::hir_codegen) struct GuardLabels {
    pub panic_bb: &'static str,
    pub ok_bb: &'static str,
    pub call: &'static str,
}

/// L'état d'induction qui traverse le latch d'une boucle de range.
pub(in crate::hir_codegen) struct InductionState<'ctx> {
    pub value: BasicValueEnum<'ctx>,
    pub header_bb: BasicBlock<'ctx>,
    pub vectorize_hint: Option<VectorizeHint>,
    pub nuw: InductionNuw,
}
```

**Garde.** Pour (a), le type lui-même : `ArrayFill::Uninit` et
`BufferHeader::Headered` ne sont pas interchangeables, l'inversion cesse de
compiler. C'est la seule garde qui ne dérive pas. Pour (b), un test de message
qui vérifie que le texte de panique cite l'index avant la longueur — motif déjà
en place à `error/mod.rs:187`.

---

### C23 — Le teardown de fin d'itération existe en deux exemplaires, un par moteur de boucle — `P1`

**Symptôme.** Les deux moteurs de boucle — le général (`while` / `do-while` /
`for`) et celui des ranges — répètent la même séquence de gestion d'itération.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/loops/mod.rs:185-205`
(`HirLoopBuilder::build`) et
`crates/3-codegen/axle_codegen/src/hir_codegen/loops/range/mod.rs:290-318`
(`emit_range_body`). Séquence identique dans les deux :

```
mark d'arène (si arena_per_iteration)
  → push_loop_context(continue, exit, mark)
  → lower_block(body)
  → si le bloc n'est pas terminé :
       emit_owned_ffi_string_frees_above_depth(ffi_depth)
       emit_arena_reset_to_mark(mark)
  → loop_stack.pop()
```

Seule la provenance des blocs de base diffère.

**Risque.** Même famille que C4 et C21 : le contenu du teardown par itération
est un contrat mémoire (une chaîne FFI allouée dans le corps doit être libérée à
chaque tour, sinon la boucle fuit proportionnellement au nombre d'itérations).
Deux copies, deux occasions d'oublier un maillon dans une seule.

Le lien avec C4 est direct : `lower_break` / `lower_continue` émettent la
**même** libération depuis un troisième endroit. Trois sites au total pour une
seule notion — « ce qui doit être relâché en quittant un tour de boucle ».

**Correction.** Un point d'entrée unique qui prend les sites de blocs et le
corps :

```rust
/// Les blocs d'un tour de boucle, quel que soit le moteur qui les a créés.
pub(in crate::hir_codegen) struct LoopSites<'ctx> {
    pub continue_bb: BasicBlock<'ctx>,
    pub exit_bb: BasicBlock<'ctx>,
}

/// Abaisser le corps d'une boucle avec son teardown par itération.
/// La libération de fin de tour est énoncée ici et nulle part ailleurs —
/// `break` et `continue` (`unwind_to_loop_edge`, C4) la partagent.
pub(in crate::hir_codegen) fn run_loop_body(
    cg: &mut ProgramCodegen<'_, '_>,
    sites: LoopSites<'_>,
    body: &HirBlock,
    arena_per_iteration: bool,
) -> Result<(), CodegenError>;
```

Fichier hôte : `hir_codegen/loop/teardown.rs`, avec `unwind_to_loop_edge` de C4.

**Garde.** Un sample qui **tourne** : une boucle de N tours allouant une chaîne
FFI possédée dans son corps, quittée par fall-through pour l'un des cas et par
`continue` pour l'autre, avec `// EXPECTED_EXIT:` sur un compteur de libérations.
Sans le fix, retirer la libération d'un seul des trois sites fait diverger le
compte. Ce sample garde C4, C21 et C23 d'un coup.

---

### C24 — `is_bare_unwind_edge` combine quatre conditions à tenir en phase avec un cinquième prédicat — `P2`

**Symptôme.** L'optimisation « cette arête d'unwind n'émet rien, donc je peux
la court-circuiter » repose sur une conjonction de quatre conditions
hétérogènes, dont l'une délègue à un prédicat distinct qui doit rester d'accord.

**Preuve.**
`crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs:160-167`

```rust
fn is_bare_unwind_edge(cg: &ProgramCodegen, call_id: Option<HirNodeId>) -> bool {
    cg.state.scopes.try_catch_stack.is_empty()
        && cg.current_finally_depth() == 0
        && call_id.and_then(|id| cg.hir.call_site_unwind_cleanups.get(&id))
                  .is_none_or(|s| s.is_empty())
        && unwind_chain::is_empty(cg)
}
```

**Risque.** Ce n'est pas une dérivation de fait sémantique — c'est une
optimisation locale honnête. Le danger est de **cardinalité** : le jour où une
cinquième source de cleanup apparaît, elle doit être ajoutée **ici** *et* dans
`ctx/cleanup/unwind_chain.rs:is_empty`. Deux endroits, aucun lien de compilation.
Si elle n'est ajoutée que dans `is_empty`, `is_bare_unwind_edge` répond `true`
sur une arête qui devait libérer quelque chose — la ressource fuit sur le
chemin d'exception.

Aggravant : `call_site_unwind_cleanups` est une `HashMap<HirNodeId, _>` sur
`HirProgram`, et la mémoire du projet enregistre que `HirNodeId(0)` est un id
**réel et mintable**, pas une sentinelle
(`hir_node_id_zero_not_sentinel`) — l'inlining et la monomorphisation
renumérotent les nœuds, donc l'entrée peut devenir orpheline en silence. Une
entrée orpheline fait répondre `is_none_or(…) == true` : l'arête est jugée nue
alors qu'elle porte des cleanups. L'audit précédent liste déjà cette table
parmi les trois à migrer vers un champ de nœud
(`.claude/roadmap/responsibility-audit.md:113-115`).

**Correction.** Deux gestes :
1. `unwind_chain::is_empty` devient la **seule** source : elle absorbe les
   quatre conditions, `is_bare_unwind_edge` l'appelle. Un maillon ajouté n'a
   qu'un endroit où l'être.
2. Migrer `call_site_unwind_cleanups` vers un champ sur le nœud d'appel
   (`HirCallExpr::unwind_cleanups`), comme `idx_signedness` et `len_source`
   l'ont été pour la même raison.

**Garde.** Un sample qui **tourne** : une fonction avec un `synchronized`
englobant un appel susceptible de lever, dont le corps est ensuite inliné
(`inline_trivial` actif), avec `// EXPECTED_EXIT:` sur l'état du mutex après la
levée. Sans le fix, la renumérotation post-inlining orpheline l'entrée et
l'arête est jugée nue — le mutex reste verrouillé et le programme se bloque ou
sort différemment.

---

### C25 — La garde d'arité des builtins vectoriels est recopiée **quatorze fois**, sans SSOT — `P1`

**Symptôme.** Chaque lowerer de builtin vectoriel vérifie lui-même l'arité de
ses arguments, avec un littéral codé en dur — alors que le chemin scalaire
jumeau centralise cette vérification.

**Preuve.** La séquence
`if args.len() != N { return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA)); }`
à quatorze endroits :
`blend.rs:29` · `blend.rs:61` · `cmp.rs:38` · `extract.rs:22` · `fma.rs:42` ·
`insert.rs:21` · `mask.rs:32` · `mask.rs:65` · `memory.rs:46` · `memory.rs:82` ·
`reduce.rs:46` · `reduce.rs:94` · `splat.rs:23` · `splat.rs:47`.

Le contraste est net : les builtins **scalaires** passent par
`builtins/mod.rs` et son `BuiltinDispatcher` kernel, qui lit l'arité depuis la
table SSOT `axle_hir::builtins::BUILTINS` (`arity_for`) **avant** d'atteindre le
lowerer. Le chemin `HirCallTarget::VectorBuiltin` n'a pas cet étage.

**Risque.** Deux modes. Un nouveau `VectorOp` dont le lowerer oublie la garde
laisse passer un `args[1]` sur un slice d'un élément → panique d'indexation en
`ProgramCodegen`, donc un crash du compilateur (et non un diagnostic). Un
lowerer qui se trompe de `N` refuse un appel légitime ou accepte un appel
malformé. Aucun des deux n'est détectable par relecture : le littéral est correct
ou faux, rien ne le confronte à la spécification de l'op.

**Correction.** Donner au chemin vectoriel le même étage que le scalaire : une
arité par `VectorOp` dans `axle_hir` (à côté de `builtins::BUILTINS`), vérifiée
une fois dans `vector_builtins/mod.rs` avant le dispatch. Les quatorze gardes
disparaissent ; les lowerers reçoivent un slice dont la longueur est garantie.

```rust
// axle_hir::vector_builtins
/// Arité déclarée de chaque opération vectorielle — la source unique
/// que sema vérifie et que codegen n'a plus à revérifier.
pub const fn arity_of(op: VectorOp) -> Arity;
```

**Garde.** Un test qui boucle sur **toutes** les variantes de `VectorOp` et
vérifie que `arity_of` est définie pour chacune — le `match` total dans
`arity_of` fait rougir le build à l'ajout d'une variante. C'est la même garde
que le chemin scalaire possède déjà via la longueur compilée `[…; 18]` de
`builtins/mod.rs:61`.

---

## Champs HIR à créer

Chaque champ naît en `Stamped<T>` (`crates/0-base/axle_hir/src/stamp.rs` —
`{ value, by: PassId, why: Reason }`), pour que `--emit=hir` dise **quelle passe
a décidé et pourquoi**. Les champs peuplés par analyse absorbent
`..Default::default()` (CONV-026).

| # | Fait | Champ | Type / enum | Nœud porteur | Passe écrivante | Sites lecteurs actuels |
|---|---|---|---|---|---|---|
| 1 | ABI du `self` natif | `self_abi` | `SelfAbiKind { None, Passed, SynthesizedByCallee }` | `HirFunction` | `stdlib_class::register_synthetic_ctor` | `functions/declare.rs:133-139` ; contrainte implicite à `ctx/program_codegen.rs:434`, `functions/bind_params.rs:35` |
| 2 | constructeur d'une classe-handle | `handle_ctor` | `Option<FunctionId>` | `HirTypeDef::Class` | `stdlib_class::register_synthetic_ctor` | `alloc/heap.rs:321-331` |
| 3 | forme d'adressage + borne d'un tableau | `addressing` | `ArrayAddressing { StaticInline{len}, Headered, FlatConst{len}, FlatDynamic }` | `HirIndexExpr`, `HirLValue::Index` | la passe qui écrit déjà `len_source` | `mem/index/gep.rs:174`, `:237` |
| 4 | drop du résultat async | `async_result_drop` | `AsyncResultDrop { None, String, Shared{class}, Owned{class} }` | `HirFunction` | `async_lowering` (à côté d'`async_owned_string_fields`) | `concurrency/coro_create.rs:186-206` |
| 5 | exception stdlib levée | `stdlib_exception` | `Option<StringId>` | `HirThrowStmt` | `stmt::exceptions` (même peel qui écrit `thrown_class`) | `exceptions/throw.rs:109-130` |
| 6 | fermeture des descendants | `class_descendant_closure` | `HashMap<TypeId, Vec<TypeId>>` | `HirProgram` | passe jumelle de `subclass_closure.rs` | `expr/rtti.rs:117`, `:137` |
| 7 | nullabilité d'un refcount | `nullability` | `PointerNullability { ProvenNonNull, MaybeNull }` — enum **déplacé dans `axle_hir`** | `HirRefcountInc`, `HirRefcountDec` | défaut = `HirType::pointer_nullability()`, affiné par `thread_locality` / le flot | `alloc/refcount/nullability.rs:29`, lu à `refcount/mod.rs:169`, `:255`, `transitions.rs:139` |
| 8 | atomicité d'une capture | `atomicity` | `RefcountAtomicity` | `Capture`, `OwnedEnvField` | passe d'escape | `cg.refcount_atomicity(…)` — `closures/mod.rs:79`, `:205`, `aggregates/array/concat.rs:104` |
| 9 | index physique de champ | `phys_index` | `PhysFieldIndex(u32)` (newtype, CONV-016) | `HirFieldExpr`, `HirLValue::Field` | `rtti_layout` | 10 sites : `assignment/lvalue.rs:96`, `mem/field.rs:67`, `:170`, `mem/struct_init.rs:27`, `expr/match_expr.rs:226`, `mem/index/receiver.rs:132`, + 2 dans `optimization/metadata/tbaa/plan.rs` (rapport 5) |
| 10 | emplacement du tag RTTI | `rtti_tag` | `RttiTagPlacement { Leading, Trailing, Absent }` | `HirTypeDef::Class` | passe de layout | `rtti_tag.rs:49-64` |
| 11 | promotion du type de retour | `return_promotion` | `ReturnPromotion { None, MainToI32 }` | `HirFunction` | `main_signature::run` | `functions/return_policy.rs:60-62` |
| 12 | encodage ABI 64 bits | `abi64` | `Abi64Encoding { SignExtend{bits}, ZeroExtend{bits}, Bitcast{bits}, Pointer, Boxed{layout}, Unit }` — dans `axle_hir` | projection de `HirType` | — (fonction totale sur le type) | `concurrency/thunk.rs:295`, `:158`, `concurrency/await_op.rs:219` |
| 13 | ABI d'un paramètre classe | `param_abi` | `ParamAbi { ByValue, ByPointer, Handle }` | `HirParameter` | passe qui peuple `class_value_type_ids` / `stdlib_handle_classes` | `hir_codegen/types.rs:84-92` |
| 14 | abaissement d'une division | `div_lowering` | `DivLowering { Guarded, Unsigned, LoopInvariantMagic }` | nœud `Arith` | passe possédant `nonneg_values` + `loop_invariant_divisors` | `ops/arith.rs:102-109`, `ops/magic_div.rs:74` |
| 15 | cleanups d'une arête d'unwind | `unwind_cleanups` | `Vec<CleanupId>` — **champ de nœud**, plus une `HashMap<HirNodeId, _>` | nœud d'appel | passe existante d'unwind | `exceptions/post_call_check.rs:163` |
| 16 | routage SIMD | `dispatch` | `VectorDispatch { Intrinsic, RuntimeKernel{symbol} }` | `HirCallTarget::VectorBuiltin` | résolveur vector | `vector_builtins/mod.rs:111` `has_runtime_kernel` |
| 17 | arité d'une op vectorielle | — (const fn, pas un champ) | `Arity` | `axle_hir::vector_builtins::arity_of(op)` | — | 14 gardes recopiées (C25) |

### Deux enums à **déplacer**, pas à créer

`PointerNullability` (#7) et `Abi64Encoding` (#12) existent déjà, du mauvais
côté de la frontière. Les déplacer dans `axle_hir` suit exactement le précédent
posé par `HirType::enum_payload_drop()` et `HirType::alias_class()`
(`.claude/roadmap/responsibility-audit.md:46-58`) : la classification devient un
`match` total **côté sema**, où le compilateur Rust est le gardien — ce qu'un
`_ => Unknown` dans codegen ne peut pas être.

### Trois suppressions de miroir

| Miroir | Écrit | Lu | Remplacer par |
|---|---|---|---|
| `BindingState::current_fn_uses_arena` | `functions/emit_body.rs:81` | `functions/arena_scope.rs:35` | `cg.current_fn()?.uses_arena` |
| `BindingState::current_fn_is_program_entry` | `functions/emit_body.rs:82` | `exceptions/unwind.rs:41` | `cg.current_fn()?.is_program_entry()` — et `exit.rs:176-183` `current_fn_is_main`, qui répond **déjà** ainsi, disparaît |
| `aggregates/array/alloc.rs:387-390` `static_size_bytes` | — | dimensionnement d'alloca, `memset` | `HirType::storage_size_bytes()` ; le test de synchronisation `array/fill.rs:199` disparaît avec |

`current_class`, `current_self`, `current_fp_mode` sont des miroirs de la même
famille (copies de `f.kind.class()`, `f.kind.self_param()`, `f.fp_mode`), mais
leurs lecteurs sont hors de ce périmètre (`aggregates::self_expr`,
`optimization::fast_math`). Ils suivent le même remède ; ils ne sont pas
bloquants.

---

## Plan algorithmique

### Vue d'ensemble — où chaque question est posée, une seule fois

```
compile(hir)
│
├─ PASSE 1 ── declare::types::declare_all(cg)
│   │   pour chaque HirTypeDef en ordre topologique :
│   ├─ Struct   → declare::layout::struct_layout(fields)
│   ├─ Class    → declare::layout::class_layout(fields, read::layout::rtti_tag(ty))
│   │              match RttiTagPlacement { Leading | Trailing | Absent }  ← total
│   ├─ Enum     → declare::layout::enum_layout(variants)
│   ├─ Trait    → declare::layout::trait_layout(methods)
│   └─ Alias    → résolution, aucune déclaration
│   ERREUR : cycle de dépendance → internal_err(msg::type_cycle)
│
├─ PASSE 2 ── declare::signature::declare_all(cg)
│   │   pour chaque HirFunction :
│   ├─ params  ← match read::function::self_abi(f)              ← total, #1
│   │            None                  → &f.params
│   │            Passed                → &f.params
│   │            SynthesizedByCallee   → &f.params[1..]
│   ├─ chaque param → match read::function::param_abi(p)        ← total, #13
│   │            ByValue | ByPointer | Handle
│   ├─ retour  ← match read::function::return_promotion(f)      ← total, #11
│   │            None → f.return_type ; MainToI32 → i32
│   ├─ linkage ← f.is_exported / opts.internal_linkage_default
│   ├─ attributs → optimization::attrs::*                        (rapport 5)
│   └─ mcg.declare_function(llvm_fn)
│   PUIS TypeIndices::compute(hir) ; PUIS mcg.freeze()
│   ERREUR : type non déclaré en passe 1 → internal_err(msg::struct_layout_missing)
│
└─ PASSE 3 ── function::emit_body(cg, f)  pour chaque f où
              !(f.is_native || f.is_template_body)
    │
    ├─ EmitFnCtx::open(cg, f)         ← RAII : reset + current_fn_id, rien d'autre
    ├─ entry_bb ; bind_params(cg, f)  ← match p.slot_class { Direct | Alloca }
    ├─ si f.is_program_entry() → function::prologue::main(cg)
    ├─ si read::function::uses_arena(f) → arena mark
    │
    ├─ stmt::dispatch::lower(cg, stmt)  ⌘  exhaustif, n'émet rien lui-même
    │   ├─ VarDecl        → stmt::binding
    │   ├─ Assign         → assignment::dispatch  ⌘
    │   ├─ If             → stmt::branch
    │   ├─ Loop/While/For → loop::run_loop_body(cg, sites, body, arena_per_iter)
    │   │                     └─ teardown de fin de tour — ÉNONCÉ ICI (C23)
    │   ├─ Break/Continue → loop::teardown::unwind_to_loop_edge(cg, edge)  (C4)
    │   │                     └─ MÊME chaîne que ci-dessus, bornée à la frame
    │   ├─ Return         → function::exit::emit_frame_release(cg, Clean)  (C21)
    │   ├─ Throw          → exception::throw
    │   │                     match read::exception::stdlib_name(t)  ← total, #5
    │   │                       Some(n) → native throw + unwind
    │   │                       None    → runtime throw
    │   ├─ TryCatch       → exception::try
    │   ├─ Defer          → push sur defer_stack
    │   ├─ DropEnumPayload→ stmt::release::drop_enum
    │   │                     match t.enum_payload_drop()          ← total (fait)
    │   ├─ RefcountInc/Dec→ memory::refcount::{inc,dec}
    │   │                     match read::memory::nullability_of(op) ← total, #7
    │   │                     match read::memory::atomicity_of(op)   ← total, #8
    │   ├─ FreeArray      → memory::release::array_free
    │   ├─ StringFree     ┐
    │   ├─ MutexDestroy   ├→ runtime::emit_void_ptr_call(cg, op, sym, labels) (C17d)
    │   ├─ CloseHandle    ┘
    │   ├─ StackDtor      → stmt::release::stack_dtor
    │   ├─ Expr           → expr::dispatch::lower, résultat jeté
    │   └─ (variantes que sema abaisse ou rejette) → internal_err nommé
    │
    ├─ expr::dispatch::lower(cg, expr)  ⌘  exhaustif
    │   ├─ Literal/Local/Param/Global/StringLit → expr::leaf::*
    │   ├─ Arith  → expr::operator::arith
    │   │            match read::ops::div_lowering(e)   ← total, #14
    │   │              Guarded            → sdiv/srem + garde runtime
    │   │              Unsigned           → udiv/urem
    │   │              LoopInvariantMagic → si la cible le permet : magic
    │   │                                   sinon → Guarded  (repli explicite)
    │   ├─ Cmp    → expr::operator::cmp     (match sur le type unifié stampé)
    │   ├─ Index  → memory::address::index
    │   │            match read::memory::addressing(i)  ← total, #3
    │   │              StaticInline{len} → GEP [0,i], borne = len
    │   │              Headered          → GEP [i],   borne = load_headered_len
    │   │              FlatConst{len}    → GEP [i],   borne = len
    │   │              FlatDynamic       → GEP [i],   borne = longueur passée
    │   │            LA FORME ET LA BORNE VIENNENT DU MÊME MATCH  (C13)
    │   ├─ Field  → memory::address::field
    │   │            index ← read::layout::phys_index(f)   ← #9, plus de calcul
    │   ├─ Call   → expr::call::*
    │   │            match target { Function | Method | Trait | Constructor
    │   │                         | Builtin | VectorBuiltin | Indirect | Import }
    │   │            VectorBuiltin : arité vérifiée UNE fois ici (C25)
    │   │                            match read::vector::dispatch_of(c)  ← #16
    │   ├─ Alloc  → memory::tier::route
    │   │            match read::memory::tier_of(a)     ← total (slot_class)
    │   │              Stack  → alloca en bloc d'entrée
    │   │              Arena  → bump inline
    │   │              Owned  → emit_buffer_alloc(malloc)     (C17b)
    │   │              Shared → emit_buffer_alloc(shared)     (C17b)
    │   ├─ Is     → expr::cast::rtti
    │   │            accept ← read::class::descendants(t)  ← #6, plus de parcours
    │   ├─ Spawn  → concurrency::spawn
    │   │            encode ← Abi64Encoding::of(ty)?.encode()  ← #12
    │   ├─ Await  → concurrency::await
    │   │            decode ← Abi64Encoding::of(ty)?.decode()  ← #12, MÊME table
    │   └─ (Lambda / AsyncBlock : rejetés par sema) → internal_err
    │
    └─ function::exit::emit_frame_release(cg, ExitPath::Clean)
        │  L'ORDRE EST LE CONTRAT, énoncé ici et nulle part ailleurs :
        ├─ 1. finally actifs        (emit_finallies_above_depth)
        ├─ 2. defers (LIFO)         (flush_pending_defers)
        ├─ 3. cleanups LLVM         (emit_pending_cleanups)
        ├─ 4. AxleString possédées  (emit_owned_ffi_string_frees)
        ├─ 5. rembobinage d'arène   (emit_arena_rewind_if_used)
        ├─ 6. si Clean : @llvm.lifetime.end        ← la SEULE différence
        └─ 7. terminateur : ret void | ret v | unreachable
        Le chemin Unwind appelle la MÊME fonction avec ExitPath::Unwind (C21)
```

### Les trois fonctions dont chaque cas doit être traité

Ces trois-là portent le risque. Leur `match` doit être **total**, sans `_`, pour
que le compilateur Rust devienne le gardien.

```
read::memory::addressing(i: &HirIndexExpr) -> ArrayAddressing        [C13, #3]
│
├─ StaticInline { len }
│   ├─ GEP     : [0, i]   sur le type `[len x T]`
│   ├─ borne   : constante `len`
│   └─ ERREUR  : aucune — la longueur est dans le type
├─ Headered
│   ├─ GEP     : [i]      plat
│   ├─ borne   : load_headered_len(base)  avec !invariant.load   [C17a]
│   └─ ERREUR  : base nul → garde is_null en amont
├─ FlatConst { len }
│   ├─ GEP     : [i]      plat
│   ├─ borne   : constante `len`
│   └─ ERREUR  : aucune
└─ FlatDynamic
    ├─ GEP     : [i]      plat
    ├─ borne   : la longueur passée au site (paramètre, champ)
    └─ ERREUR  : longueur absente → internal_err(msg::len_source_missing)
                 ← aujourd'hui ce cas n'existe pas : il tombe dans une branche
                   qui choisit quand même une forme (C13)

Abi64Encoding::of(ty) -> Result<Abi64Encoding>                       [C18, #12]
│  UNE table, deux projections — l'asymétrie n'est pas représentable
├─ Bool | Char | I8 | I16 | I32 | I64  → SignExtend | ZeroExtend { bits }
│     encode : sext/zext vers i64        decode : trunc vers bits
├─ F32 | F64                            → Bitcast { bits }
│     encode : bitcast + zext            decode : trunc + bitcast
├─ String | HeapOwned | HeapShared
│  | HeapWeak | Borrow | ArenaRef       → Pointer
│     encode : ptrtoint                  decode : inttoptr
├─ Nullable(inner)
│     si inner est taggé → Boxed         sinon → l'encodage de inner
├─ Tuple | User | Array | Vec           → Boxed { layout }
│     encode : alloc + store champs      decode : load champs + free
├─ Unit                                 → Unit
│     encode : const 0                   decode : valeur unit
└─ Error | TypeParam                    → Err(internal_err(msg::abi64_unresolved_type))
      ← aujourd'hui : deux `match` de 13 arms tenus d'accord par un commentaire

read::function::async_result_drop(f) -> AsyncResultDrop               [C20, #4]
├─ None            → descripteur runtime ASYNC_RESULT_DROP_NONE
├─ String          → ASYNC_RESULT_DROP_STRING
├─ Shared { class }→ ASYNC_RESULT_DROP_SHARED + le TypeId
├─ Owned  { class }→ ASYNC_RESULT_DROP_OWNED  + le TypeId
└─ pas de branche par défaut : un type de retour non classable rougit SEMA,
   qui est le seul endroit où l'on sait quoi en faire
   ← aujourd'hui : `_ => NONE`, donc une fuite par tâche abandonnée
```

### Arbre d'appel de la libération — trois entrées, une définition

```
                    ┌──────────────────────────────────────────┐
                    │  release::chain(cg, scope, floor)        │
                    │  L'ORDRE VIT ICI. Une fois.              │
                    │   1. finally  > floor.finally            │
                    │   2. defer    > floor.defer      (LIFO)  │
                    │   3. cleanup  > floor.cleanup            │
                    │   4. ffi_str  > floor.ffi_string         │
                    │   5. arena mark (si présent)             │
                    └──────────────────────────────────────────┘
                       ▲                ▲                ▲
                       │                │                │
        ┌──────────────┘                │                └──────────────┐
        │                               │                               │
 unwind_to_loop_edge            run_loop_body                 emit_frame_release
 (break / continue)             (fin de tour)                 (return / unwind)
   floor = frame de              floor = entrée                 floor = 0
   la boucle courante            du corps                       + lifetime.end
   puis br(edge)                 puis fall-through              si ExitPath::Clean
        C4                             C23                            C21

  Aujourd'hui : trois copies de la liste, dont deux se contredisent déjà
  (exit.rs a `lifetime_slots`, unwind_chain.rs ne l'a pas).
```

---

## Ordre de bataille

Six phases. Chacune est **indépendamment vérifiable** : `cargo fmt --check`,
`cargo clippy --workspace --all-targets`, `cargo test --workspace -j 2`, les 30
watchdogs, `test_watchdogs.sh`, et surtout
`cargo test -p axle_cli --test integration` — le corpus compile-and-run, la
seule tripwire fiable contre un double-free (il se voit au code de sortie).

> Note poste : `-j 2` obligatoire ici, sans quoi `cargo test --workspace` échoue
> en `os error 1455` (fichier de pagination).

### Phase A — les deux dérivations par nom (C1, C2) — `P0`

Elles sont indépendantes de tout le reste et suppriment le pire motif du crate.

1. `HirTypeDef::Class` gagne `handle_ctor: Option<FunctionId>` ; écrit par
   `register_synthetic_ctor`. `alloc/heap.rs:321-331` le lit.
2. `HirFunction` gagne `self_abi: Stamped<SelfAbiKind>` ; écrit par la même
   passe. `functions/declare.rs:133-139` devient un `match` total ;
   `bind_params.rs` interroge le champ au lieu de faire confiance à un skip
   distant, et son `debug_assert_eq!` devient une vérification en toute
   configuration.
3. Le sample de C1 (deux fonctions dont le nom mangle vers le même suffixe) et
   celui de C2 (deux méthodes `_new`) entrent au corpus.

**Vert quand** : `grep -rn 'ends_with' crates/3-codegen/axle_codegen/src --include='*.rs' | grep -v tests`
ne rend plus que `binary/linker.rs:181` (`lib.ends_with(".lib")` — un nom de
fichier, légitime).

### Phase B — l'adressage et la borne fusionnés (C13) — `P0`

La correction la plus lourde, et la plus payante : elle ferme le seul chemin du
rapport qui mène à une écriture hors allocation sur la pile.

1. `ArrayAddressing` dans `axle_hir`, stampé par la passe qui écrit déjà
   `len_source`.
2. `mem/index/gep.rs` : un seul `match`, forme et borne au même endroit.
   `direct_array` disparaît.
3. Le sample `static_inline_guard_reads_no_header.axle`.

**Vert quand** : `peel_array()` et `is_static_array()` n'apparaissent plus dans
`mem/index/`.

### Phase C — les libérations unifiées (C4, C21, C23, C17) — `P0`

Trois copies d'une même liste ordonnée deviennent une définition.

1. `release::chain(cg, scope, floor)` et les trois entrées
   (`unwind_to_loop_edge`, `run_loop_body`, `emit_frame_release`).
2. Les cinq helpers de C17 : `load_headered_len` (avec `!invariant.load` sur les
   quatre chemins), `emit_buffer_alloc`, `when_non_null`, `emit_void_ptr_call`,
   `store_flat_elem`.
3. Le sample de C23 (boucle + `continue` + chaîne FFI possédée) garde les trois
   d'un coup ; celui de C21 (retour normal *et* levée sur la même fonction) garde
   la symétrie.

**Vert quand** : la séquence des quatre `emit_*` n'apparaît qu'une fois dans
l'arbre, et le compte de `!invariant.load` sur les chargements de longueur passe
de 1 à 4.

### Phase D — les classifications de teardown (C20, C5) — `P0`

1. `async_result_drop` sur `HirFunction`, `match` total, plus de
   `_ => NONE`. Le sample `abandoned_task_result_freed.axle`.
2. `stdlib_exception` sur `HirThrowStmt` — le peel disparaît de codegen.
3. `super_call.rs` : le repli devient un `internal_err`.
4. `PointerNullability` déménage dans `axle_hir`, avec son champ affinable.

**Vert quand** : aucun `match` sur `HirType` ne subsiste dans
`concurrency/coro_create.rs` ni dans `exceptions/throw.rs`.

### Phase E — l'ABI unifiée et les miroirs (C18, C7, C15) — `P1`

1. `Abi64Encoding` dans `axle_hir`, `encode` / `decode` comme deux projections
   d'une table. `widen_value_to_i64` et `narrow_i64_to_hir_type` disparaissent.
   Le test de round-trip exhaustif sur l'enum.
2. `param_abi` sur `HirParameter` ; `is_pointer_class_param` disparaît.
3. `ProgramCodegen::current_fn()` ; les sept lookups manuels s'y rangent.
4. Les deux miroirs de `BindingState` sont supprimés ; `current_fn_is_main`
   disparaît avec.
5. `check_no_state_mirror_in_emit_state.sh` passe d'une liste de noms à la règle
   « un champ documenté *mirrored from* est rejeté sauf justification explicite ».

**Vert quand** : `cg.hir.functions.get(` n'apparaît que dans `ctx/resolve.rs`.

### Phase F — structure et hygiène (C3, C6, C8…C12, C14, C16, C19, C22, C24, C25) — `P1`/`P2`

Livrable par petits morceaux indépendants, dans n'importe quel ordre :

- `RuntimePrimitive` typé (C3) — le `Result` de `resolve` disparaît.
- `storage_size_bytes()` (C6) — `print_to_string` sort de la production.
- Messages centralisés (C8), spans sur `CodegenError` (C9).
- Les quatre `#[allow(unused_imports)]` retirés (C10).
- Le doc-comment de `drop_enum.rs` réécrit au présent (C11).
- Whitelist CONV-002 étendue aux quatre builtins + `_ =>` de `sortkey.rs`
  supprimé (C14).
- `div_lowering` stampé (C16) ; `RttiTagPlacement` et `ReturnPromotion` (C19).
- Les quatre porteurs de C22 (`ArrayRepeatPlan`, `GuardLabels`,
  `InductionState`, `BufferAllocPlan`).
- `unwind_cleanups` migré vers un champ de nœud (C24).
- `arity_of(op)` pour les builtins vectoriels (C25).

### Phase G — la réorganisation et son watchdog

Seulement après A→F : déplacer des fichiers avant d'avoir supprimé les accès
directs à `cg.hir` ne ferait que déplacer le problème.

1. L'arborescence de la §Architecture cible, `read/` créé en dernier avec les
   dix-sept lecteurs.
2. `tools/watchdogs/check_hir_read_is_confined.sh` + ses deux fixtures, câblé
   dans `test_watchdogs.sh`.
3. `labels.rs` découpé par taxonomie ; sa ligne quitte l'`ORGANIC_ALLOWLIST`.

### Ce qui n'est pas verrouillé aujourd'hui

Le corpus est **plus solide que la moyenne** : 896 des 941 samples
`compile_pass` portent `// EXPECTED_EXIT:` et sont compilés **puis exécutés**
avec assertion sur le code de sortie
(`crates/6-tools/axle_cli/tests/integration/samples.rs:128`,
`support.rs:80`). C'est le bon mécanisme, et il faut s'en servir.

Ce qui manque :

| Constat | Ce qui garde aujourd'hui | Ce qui manque |
|---|---|---|
| C13 (adressage / borne) | rien | un sample qui écrase un local voisin si la borne est fausse |
| C20a (drop async) | rien | un sample qui compte les libérations sur tâches abandonnées |
| C21 (deux chaînes) | un commentaire (`unwind_chain.rs:15-21`) | un sample exerçant retour **et** levée sur la même fonction |
| C4 / C23 (teardown de boucle) | rien | un sample `synchronized` + `defer` + `break`, ordre observé au code de sortie |
| C1 (self ABI) | `debug_assert_eq!` — rien en release | un sample d'arité de ctor de handle |
| C18 (widen / narrow) | un commentaire ×2 | un round-trip exhaustif sur l'enum + un sample spawn/await par forme |
| C6 (taille scalaire) | `array/fill.rs:199` — un test qui **synchronise** deux tables | un sample f32/f64 dont la valeur relue change si la taille est fausse |

**La règle appliquée partout ici.** Douze des ~28 tests d'intégration existants
sont des `*_ir.rs` — des assertions sur le texte de l'IR. C'est le bon outil
pour une **métadonnée** (C17a : compter les `!invariant.load` est légitime,
la propriété *est* la métadonnée). C'est le mauvais outil pour un **teardown**
ou une **élision** : deux ordres de libération différents produisent un IR
également valide, et un test d'IR les accepte tous les deux. Pour ces
constats-là, la garde est un programme qui **tourne** et dont le code de sortie
change quand le fait est faux.

Précédent à ne pas répéter :
`crates/6-tools/axle_cli/tests/integration/fast_float_reduction.rs` — sa moitié
de contrôle se replie sur `__axle_exit(0)` à `-O3`, donc ses deux assertions
tenaient sur un corps vide. Un test doit être **montré rouge sans le fix** avant
d'être compté comme garde.

---

## Hors périmètre / décidé

### Traité par le rapport 5

`hir_codegen/optimization/**` (23 fichiers) : attributs de fonction et de
paramètre, intrinsics, métadonnées, TBAA. Et `axle_codegen_kernel` en entier,
avec les moteurs sous-pilotés que l'audit précédent liste
(`.claude/roadmap/responsibility-audit.md:149-196`) : `ElemGep`,
`BlockScopedCache`, `Diamond::seal`, `DenseMap`, `AttrPlan`, `HeapStructLayout`.

Deux renvois d'interface, à traiter par le rapport 5 mais visibles d'ici :
- `ctx/block_caches.rs:52` `rotate_for_new_block` énumère neuf caches à la main.
  Un cache oublié = une valeur périmée réutilisée d'un bloc à l'autre.
- `optimization/attrs/runtime_attrs.rs:929-2149` porte les seuls
  `panic!` de production du crate (`unwrap_or_else(|| panic!("catalog missing
  entry for {name}"))`, six sites). Ils sont dans une table figée décrivant la
  libc et le runtime, mais ils violent CONV-023 à la lettre.

### Décidé — ne pas rouvrir

- **`runtime_attrs.rs::CATALOG` keye par nom de symbole.** Ça ressemble au
  motif recherché ; ce n'en est pas un. La table décrit la bibliothèque runtime
  figée et la libc, pas un fait par programme : aucune passe sema ne peut être
  en désaccord avec « `malloc` retourne `noalias` ». Sa matrice recopiée à la
  main reste de la dette, pas un risque
  (`.claude/roadmap/responsibility-audit.md:245-249`).
- **`loops/idiom.rs:230` `is_same_buffer`** teste l'identité SSA de deux
  pointeurs. Sema ne voit que l'identité textuelle : le fait est indérivable en
  amont. Exception légitime.
- **`ops/const_div.rs:39-122` `const_int_div_strength_reduce`** classe une
  constante LLVM **déjà matérialisée** (`is_power_of_two`, `c ∈ {-1, 0, 1}`).
  Aucun fait sema n'y participe ; LLVM ferait le même travail. C'est le métier
  de codegen — à distinguer nettement de `magic_div.rs`, qui mélange trois
  registres (C16).
- **`binary/linker.rs:181` `lib.ends_with(".lib")`** teste une extension de
  **fichier**, pas un identifiant du programme. Aucun rapport avec la
  dérivation par nom de C1/C2.
- **`post_link.rs:39` `f.get_name().to_str() == fn_name::MAIN`** compare un
  symbole LLVM après que le HIR a disparu. À ce stade il n'y a plus que des
  symboles : c'est le seul discriminant disponible.
- **`aggregates/array/init.rs`** décide sur des **valeurs déjà abaissées** (un
  littéral se replie-t-il en constante LLVM ?), pas sur une forme HIR. Le
  fichier le documente et l'argument tient.
- **`expr/match_expr.rs`** matche `HirPattern`, pas `HirExprKind` — hors du
  périmètre littéral de CONV-002, et le dispatch y est exhaustif.
- **`defer_stack: Vec<Vec<HirStmt>>` et `finally_stack: Vec<HirBlock>`** clonent
  du **code** HIR, pas un fait stampé : `EmitState` est `'ctx`-only et ne peut
  pas tenir une `&'hir HirBlock`. Ce n'est pas un miroir CONV-004. La contrainte
  de durée de vie est réelle ; la lever est un autre chantier.

### Constaté et volontairement non traité ici

- **`ctx/cache_api.rs` est à 450 lignes de production exactement**, sans bloc de
  test inline. Le prochain ajout de méthode déclenche
  `check_file_lengths.sh`. Ce n'est pas une violation aujourd'hui ; c'est une
  échéance. Découpe naturelle : un fichier par famille de cache (load / GEP /
  arith-cast / heap-ptr).
- **`ctx/program_codegen.rs` est à 437 lignes de production**, après avoir déjà
  été scindé trois fois (`predicates.rs`, `resolve.rs`, `attr/*`). Même
  échéance.
- **`binary/linker.rs` à 409 lignes** mêle deux plateformes dans un fichier ;
  la §Architecture cible les sépare (`link/flags/{windows,unix}.rs`), mais la
  correction n'a aucune urgence.
