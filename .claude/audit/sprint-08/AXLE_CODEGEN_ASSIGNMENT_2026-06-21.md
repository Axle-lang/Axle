# Audit — `axle_codegen::hir_codegen::assignment` (lowering des assignations)

**Thématique** : lowering du store / compound / inc-dec, cohérence read↔write des
GEP, gestion du refcount sur réassignation d'owned, sûreté de typage des stores.
**Sévérité dominante** : S1 (un chemin de panique inkwell sur compound bit ill-typé)
**Risque de régression des corrections proposées** : faible — les findings S1/S2 portent
sur des chemins que sema laisse aujourd'hui passer (donc non couverts par les samples
verts) ; le durcissement proposé est iso-sémantique sur tout programme déjà accepté.

Périmètre lu intégralement : `assignment/mod.rs`, `assign.rs`, `lvalue.rs`,
`inc_dec.rs`, `tests.rs`. Lectures croisées : `array_storage.rs`, `expr/numeric.rs`,
`ctx/llvm_helpers.rs` (`typed_store`/`typed_load`), `slot.rs`, `types.rs`
(`array_elem_storage_type`/`map`), `mem/index/read.rs`, `alloc/refcount.rs`,
`stmt/var_decl.rs`, et côté sema `hir_builder/expr/assignment.rs`,
`hir_builder/expr/binary/bit.rs`, `hir_passes/drop_insertion/{mod,handle_stmt}.rs`.

---

## Finding 1 — `apply_bit_op` panique (`into_int_value`) sur un compound bit à type flottant

### Le fait

`compound` route un `CompoundOp::Bit(_)` vers `apply_bit_op`, qui coerce les deux
opérandes vers `result_ty` puis appelle inconditionnellement `into_int_value()` :

```rust
// assign.rs:87-98
fn apply_bit_op<'ctx, 'hir>( … result_ty: &HirType ) -> … {
    let lhs = coerce_numeric(cg, lhs, result_ty)?;
    let rhs = coerce_numeric(cg, rhs, result_ty)?;
    let b = &cg.mcg.builder;
    let l = lhs.into_int_value();   // <-- panique si result_ty est F32/F64
    let r = rhs.into_int_value();
```

Pour `result_ty = F32|F64`, `coerce_numeric` produit une `FloatValue`
(`expr/numeric.rs:30`, `coerce_to_float`), et `BasicValueEnum::into_int_value()`
panique en dur dans inkwell. Or rien en amont n'interdit `f &= g` : côté sema,
`hir_builder/expr/assignment.rs:138-160` (`compound`, branche `classify_bit`) ne
vérifie **que** `is_assignable_in(rhs.ty, lv_ty)` — il n'exige pas que les opérandes
soient entiers, contrairement au chemin de l'opérateur bit autonome
`hir_builder/expr/binary/bit.rs:21-25` qui rejette explicitement floats/bools/etc.
avec E0001. Le compound bit court-circuite donc cette garde.

Reproduction conceptuelle : `var f : f64 = 1.0; f &= 2.0;`
→ sema accepte (Bool/float assignable à lui-même) → HIR `Compound{Bit(And)}`,
`result_ty=F64` → codegen `apply_bit_op` → `into_int_value()` → panique compilateur.

### Pourquoi c'est un risque ou un bug

Une panique du compilateur (et non une `Result<_, Vec<CodegenError>>`) viole
CONV-023 / CONV-021 : c'est une erreur masquée qui crashe le process au lieu de
remonter un diagnostic. L'unwind peut traverser la frontière FFI inkwell. C'est la
divergence la plus coûteuse du contrat « sema décide, codegen transcrit » : le chemin
autonome (`BitBinary`) rejette proprement, le chemin compound l'accepte et explose.

### Correction / durcissement proposé (iso-sémantique)

Cause racine **côté sema** (le vrai correctif) : dans
`hir_builder/expr/assignment.rs`, la branche `classify_bit` doit réutiliser la même
garde d'intégrité que `binary/bit.rs` (rejeter via `SemanticError::bitwise_non_integer`
quand `lv_ty`/`rhs.ty` ne sont pas entiers). Cela aligne les deux formes et n'altère
aucun programme déjà accepté (un programme avec `f &= g` est aujourd'hui un crash, pas
un binaire correct).

Durcissement **dans le périmètre** (défense en profondeur, iso-sémantique) :
`apply_bit_op` ne doit pas supposer l'entier. Ajouter une garde qui transforme le
mismatch en `internal_err` propagé au lieu d'une panique — p. ex. extraire l'`IntValue`
via une garde explicite (`BasicValueExt`-style) renvoyant `Err(internal_err(
msg::COMPOUND_BIT_NON_INTEGER))` si l'opérande n'est pas `IntValue`. Réutiliser le
helper `expect_*` plutôt que `into_int_value()` brut.

### Sévérité : **S1** (panique compilateur / erreur masquée)

---

## Finding 2 — Compound/inc-dec sur élément de tableau `Bool` : store i1 dans un slot i8 (type mismatch)

### Le fait

Le slot de stockage d'un élément `bool[]` est **i8**
(`types.rs:119-121`, `array_elem_storage_type` ; confirmé côté lecture par
`mem/index/read.rs:46` qui charge `array_elem_storage_type` puis `narrow_to_hir`).
Le chemin `assign` gère ce décalage : il appelle `is_array_element_target` +
`widen_to_storage` avant le store (`assign.rs:35-40`).

Mais `compound` et `inc_dec` **n'appliquent pas** ce widening :

```rust
// assign.rs (compound) :60-76
let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;             // Bool -> i1 (pas i8)
let current = cg.typed_load(llvm_ty, ptr, result_ty, …)?;     // load i1 depuis slot i8
…
let store_inst = cg.typed_store(ptr, combined, result_ty)?;   // store i1 dans slot i8
```

```rust
// inc_dec.rs:35-39 + 57
let llvm_ty = cg.mcg.type_mapper.map(result_ty)?;
let current = cg.mcg.builder.build_load(llvm_ty, ptr, …)?;    // idem
…
let store_inst = cg.mcg.builder.build_store(ptr, new_val)?;
```

Aucun appel à `array_storage::is_array_element_target` / `widen_to_storage` /
`narrow_to_hir` sur les chemins compound et inc-dec. Pour un `bool[]`, un
`arr[i] &= flag` (compound bit) charge un i1 depuis un slot i8 et y restocke un i1 —
divergence de largeur read↔write : le tampon est en i8, le store n'écrit qu'un i1.

Note : `inc_dec` exige un type numérique (sema `inc_dec` rejette le non-numérique,
`assignment.rs:283`), donc `bool[i]++` n'est pas atteignable — le risque inc-dec se
limite à un futur type scalaire dont le storage diffère de la map. Le risque **réel
aujourd'hui** est le compound bit sur `bool[]` (le compound bit sur bool est lui-même
non-gardé en sema, cf. Finding 1).

### Pourquoi c'est un risque ou un bug

Read et write doivent rester en lock-step sur la forme de stockage (c'est l'invariant
documenté de `array_storage.rs`). Le chemin `assign` l'honore ; `compound`/`inc_dec`
le contournent. Sur `bool[]`, on lit/écrit la mauvaise largeur — au mieux un
`module.verify()` rejette l'IR, au pire un octet de stockage mal initialisé. C'est un
décalage exactement du type que `record_gep_store_forwarding` suppose résolu : ce
dernier reçoit `combined`/`new_val` en forme HIR (i1), et le seeder de lecture
(`read.rs`) suppose une valeur **storage-shaped** qu'il `narrow_to_hir` — incohérence
de cache en plus du mismatch de store.

### Correction / durcissement proposé (iso-sémantique)

Factoriser la séquence load/op/store des trois callers (`assign`, `compound`,
`inc_dec`) pour qu'ils passent tous par le couple `array_elem_storage_type` (côté load)
et `widen_to_storage` (côté store) quand `is_array_element_target(target)`, exactement
comme `assign`. Concrètement, dans `compound`/`inc_dec` :
- charger via `array_elem_storage_type(result_ty)` puis `narrow_to_hir` (au lieu de
  `map(result_ty)` brut) ;
- avant le store, `widen_to_storage(combined/new_val, result_ty)` si
  `is_array_element_target(target)` ;
- passer la valeur **storage-shaped** à `record_gep_store_forwarding` (cohérent avec
  `assign` et avec le seeder de lecture).

Iso-sémantique : pour tout type dont storage == map (tous sauf Bool), `widen_to_storage`
/ `array_elem_storage_type` sont des no-ops ; le seul comportement modifié est le cas
`bool[]` aujourd'hui incorrect.

### Sévérité : **S2** (miscompile / IR invalide sur un chemin atteignable via Finding 1)

---

## Finding 3 — Duplication de la séquence load → op → store entre `compound` et `inc_dec`

### Le fait

`compound` (`assign.rs:50-81`) et `inc_dec` (`inc_dec.rs:28-70`) répètent la même
chorégraphie : `lvalue_ptr` → load → `drop_pending_local_store(id)` → calcul →
`typed_store`/`build_store` → `refresh_local_cache_after_store` →
`track_pending_store_for_dse` → `record_gep_store_forwarding`. Les seules différences
sont l'opérande RHS (valeur évaluée vs constante 1) et l'op (dispatch compound vs
add/sub). `inc_dec` utilise `build_load`/`build_store` bruts là où `compound` utilise
`typed_load`/`typed_store` (donc inc-dec **perd** l'attache TBAA/`!align`/`!noundef`
que `typed_load`/`typed_store` posent — voir `llvm_helpers.rs:112-154`).

### Pourquoi c'est un risque ou un bug

Deux copies de la même séquence read-modify-write divergent déjà (TBAA/metadata
présents sur compound, absents sur inc-dec ; widening storage absent des deux — cf.
Finding 2). Toute correction (ex. le widening du Finding 2) doit être appliquée à deux
endroits, ce qui est précisément le canal de drift que la constitution combat. La perte
de TBAA sur le load/store d'inc-dec est une régression d'optimisation silencieuse
(l'aliasing analysis voit moins d'info sur `x++` que sur `x += 1`).

### Correction / durcissement proposé (iso-sémantique)

Introduire un helper partagé `read_modify_write(cg, target, result_ty, f)` (porté par
le module `assign`, là où vivent déjà `apply_arith_op` / `refresh_local_cache_after_store`
/ `record_gep_store_forwarding`) qui encapsule : résolution du ptr, load typé
(+ narrow storage), `drop_pending_local_store`, application de la closure `f` sur
`(current, …)`, store typé (+ widen storage), et les trois refresh de cache.
`compound` et `inc_dec` se réduisent à fournir leur closure. Iso-sémantique ;
bénéfice : un seul site pour le widening (Finding 2) et la metadata typée.

### Sévérité : **S3** (dette / duplication, canal de drift)

---

## Finding 4 — `addr_of` fallback : alloca temporaire sans identité stable, jamais testé

### Le fait

```rust
// mod.rs:53-62 (branche _ de addr_of)
_ => {
    let v = cg.lower_expr(operand)?;
    let ty = cg.mcg.type_mapper.map(&operand.ty)?;
    let tmp = cg.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?;
    Ok(tmp.into())
}
```

Le commentaire reconnaît lui-même « Not ideal semantically (no stable identity across
re-evaluations) ». Aucun test de `tests.rs` n'exerce `addr_of` (ni `deref`) ; le suite
couvre assign/compound/inc-dec/field, pas `AddrOf`/`Deref`.

### Pourquoi c'est un risque ou un bug

Si sema autorise un `&expr` non-lvalue dont l'identité de l'adresse importe, ce fallback
matérialise une adresse jetable : deux prises d'adresse de la « même » expression
donnent deux allocas distincts, et l'adresse ne survit pas une ré-évaluation. C'est un
état potentiellement illégal selon ce que sema garantit : soit sema interdit déjà
`&non-lvalue` (et alors la branche est morte → la rendre `internal_err` documente
l'invariant), soit il l'autorise (et alors la sémantique d'aliasing est douteuse et
non testée). L'absence de test laisse le contrat implicite.

### Correction / durcissement proposé (iso-sémantique)

1. Vérifier côté sema quels `HirExprKind` peuvent atteindre la branche `_` (en l'état,
   `AddrOf` n'est émis que sur lvalues : si c'est garanti, transformer le fallback en
   `internal_err(msg::ADDR_OF_NON_LVALUE)` — rend l'état illégal non-représentable,
   conforme au reste du module qui « fails loudly » sur les slots `Direct`).
2. Sinon, ajouter au minimum un test unitaire happy-path + un test du fallback dans
   `tests.rs` pour figer la sémantique retenue (CONV-033 : aucun cas d'erreur couvert
   ici aujourd'hui).

### Sévérité : **S3** (état implicite + lacune de test ; potentiellement S2 si sema
autorise réellement `&non-lvalue`)

---

## Finding 5 — Lacunes de tests unitaires sur le périmètre

### Le fait

`tests.rs` couvre : assign local, compound add, field-write (heap ptr + value-struct),
post-inc, store-forwarding (assign/var-decl), DSE collapse. Manquent :
- **compound bit** (`|=`/`&=`/`^=`/`<<=`/`>>=`) — pourtant le chemin `apply_bit_op` /
  `CompoundOp::Bit` n'a aucune couverture codegen (le seul test bit est côté sema).
- **compound/inc-dec sur `Index`** (`arr[i] += …`, `arr[i]++`) — le cœur du
  Finding 2 (widening storage) n'est exercé par aucun test.
- **assign/compound sur `bool[]`** — le widening i1→i8 côté `assign` n'est pas testé en
  unité (seulement, d'après le commentaire de `tests.rs`, en e2e via les samples).
- **`Deref` / `addr_of`** — aucun test (cf. Finding 4).
- **cas d'erreur** : `HirLValue::Error` → `lvalue_ptr` doit renvoyer
  `internal_err(HIR_LVALUE_ERROR_REACHED_CODEGEN)` ; `INC_DEC_NON_NUMERIC` sur llvm_ty
  pointeur. Aucun `is_err()` n'est asserté dans le module (CONV-033 demande au moins un
  cas d'erreur par unité).

### Pourquoi c'est un risque ou un bug

Les Findings 1 et 2 sont précisément dans les zones non testées (compound bit, index
storage). Une régression future sur ces chemins ne serait pas attrapée. CONV-032/033
imposent happy-path **et** cas d'erreur par unité.

### Correction / durcissement proposé (iso-sémantique)

Ajouter à `tests.rs`, sur le même modèle `compile_hir_to_module` + `m.verify()` :
`compound_bit_or_assign_compiles`, `compound_add_assign_to_array_element_compiles`
(avec assertion sur la largeur i8 du store pour `bool[]`), `post_inc_array_element`,
`deref_store_compiles`, et deux tests d'erreur
(`lvalue_error_surfaces_internal_err`, `inc_dec_non_numeric_surfaces_internal_err`).
Purement additif.

### Sévérité : **S3** (couverture / CONV-033)

---

## Axes vérifiés et jugés SAINS (pour éviter une « correction » destructrice)

- **Refcount manquant sur réassignation d'owned — pas de UAF / double-free.**
  La question centrale du brief. `assign.rs` est volontairement un store pur : il
  n'émet **aucun** refcount, conformément au contrat (sema décide). Le modèle est
  documenté dans `hir_passes/drop_insertion/mod.rs` : `Shared<T>` garde un
  `RefcountDec` **de fin de scope** par alias ; une réassignation `s = autre` ne
  décrémente **pas** l'ancienne valeur — c'est un **leak délibéré et memory-safe**
  (cf. `handle_stmt.rs:71-105`, « `a`'s previous backing becomes unreachable and leaks
  — memory-safe »). Il n'existe donc ni dec manquant créant un UAF, ni double-free :
  le risque évoqué dans le brief ne se matérialise pas en corruption mémoire. Le leak-
  on-reassign est une dette **hors périmètre** (sema `drop_insertion`), pas un bug de
  `assignment/`. Ne rien changer ici dans codegen : ajouter un dec dans `assign`
  violerait le contrat et créerait un vrai UAF (la valeur ré-assignée est alias-suivie
  par le scope-exit dec côté sema).

- **Invariant DSE / store-forwarding sur compound & inc-dec : correct.** Les deux
  chemins font `drop_pending_local_store(id)` après le load (`assign.rs:68-70`,
  `inc_dec.rs:44-46`) pour empêcher la DSE d'effacer le store dont le load dépend. Les
  tests `compound_add_assign_compiles` et `post_inc_compiles` figent l'invariant (le
  store d'init survit). Solide.

- **Cohérence read↔write des GEP (Index/Field) : correct.** `lvalue_ptr` route `Index`
  via le **même** `mem::compute_index_gep` que la lecture (`lvalue.rs:85-101`,
  `read.rs:34`) et `Field` via `cached_struct_field_gep` partagé — pas de drift de
  forme entre lecture et écriture. `record_gep_store_forwarding` traite correctement
  les trois cas (Index → record, Field/Deref → invalidation conservatrice faute
  d'alias analysis, Local/Param → no-op).

- **`lvalue_ptr` sur slots `Direct` : fail-loud correct.** `as_alloca` renvoie un
  `internal_err` typé (jamais une panique) si sema a laissé un binding mutable en
  `Direct` (`slot.rs:67-72`), testé dans `slot.rs`.

- **Match exhaustifs (CONV-003).** `record_gep_store_forwarding`,
  `refresh_local_cache_after_store`, `lvalue_ptr`, `apply_arith_op`/`apply_bit_op`
  énumèrent toutes les variantes sans bras `_` masquant (les `Error` sont nommés). Un
  nouveau variant `HirLValue`/`BitOp` casserait la compilation — bien.

- **SSOT labels / messages (CONV-005..009).** Aucun littéral de label/symbole/message
  inline dans le périmètre : tout passe par `labels::LL_*` et `msg::*`/`internal_err`
  (vérifié par grep). `apply_arith_op` délègue au chemin autonome `ops::arith_int`/
  `arith_float` pour que la garde div-par-zéro et le label canonique restent uniques.

- **`coerce_numeric` avant store (CONV-001).** `assign`/`compound`/`inc_dec` coercent
  à la largeur de slot avant le store, ce qui est requis par LLVM ; le fait de largeur
  vient du type stampé (`target_ty`/`result_ty`), pas re-dérivé. Conforme.

- **Documentation `//!` / doc pub.** Chaque module porte un `//!` situant son rôle et
  ses invariants ; les fonctions `pub(super)`/`pub(in …)` sont documentées (intent +
  why), conforme CONV-029/030. Aucun marqueur temporel/process détecté (CONV-031).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Nature | Effort fix |
|---|---------|---------------|----------|--------|-----------|
| 1 | `apply_bit_op` panique `into_int_value` sur compound bit flottant (sema ne garde pas le compound comme l'opérateur autonome) | `assign.rs:87-98` + `hir_builder/expr/assignment.rs:138-160` | **S1** | panique compilateur / erreur masquée | moyen (fix sema + garde codegen) |
| 2 | compound/inc-dec ne widen pas vers le storage (store i1 dans slot i8 sur `bool[]`) | `assign.rs:60-76`, `inc_dec.rs:35-57` | **S2** | miscompile / IR invalide | moyen |
| 3 | Duplication load→op→store compound vs inc-dec (inc-dec perd TBAA/metadata) | `assign.rs:50-81`, `inc_dec.rs:28-70` | **S3** | dette / drift + perte d'opt | moyen |
| 4 | `addr_of` fallback : alloca jetable, état implicite, non testé | `mod.rs:53-62` | **S3** (→S2 si sema autorise `&non-lvalue`) | état illégal potentiel + lacune test | faible |
| 5 | Lacunes tests : compound bit, index storage, deref/addr_of, cas d'erreur | `tests.rs` | **S3** | couverture CONV-033 | faible |

**Verdict** : le module `assignment/` est globalement sain et bien structuré
(cohérence read↔write, DSE/store-forwarding corrects, SSOT respecté, refcount
volontairement absent par contrat). Le point dur est l'absence de garde sur le
**compound bit** : sema le laisse passer pour des opérandes non-entiers, ce qui fait
paniquer codegen (S1) et, sur `bool[]`, produit un store mal typé (S2). Le correctif
principal est sema (aligner `classify_bit` sur `binary/bit.rs`) ; le durcissement
codegen (garde `apply_bit_op` + widening storage factorisé) ferme la défense en
profondeur sans toucher au comportement d'aucun programme aujourd'hui valide.
