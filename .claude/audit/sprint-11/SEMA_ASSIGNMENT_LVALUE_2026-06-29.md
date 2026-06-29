# Sema — Assignment & Lvalue Audit

**Date:** 2026-06-29

**Scope.** Consolidation audit (lecture seule, aucune modification) du lowering
sema des affectations et des lvalues / accès membres :

- `crates/axle_sema/src/hir_builder/expr/assignment.rs` (`=`, `+=`, `|=`, `&&=`, `++`, …)
- `crates/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs` (AST cible → `HirLValue`)
- `crates/axle_sema/src/hir_builder/expr/access_grp/access.rs` (`obj.field`, `obj?.field`, `tuple.N`, lookups partagés)
- `crates/axle_sema/src/hir_builder/expr/access_grp/pointer_ops.rs` (`&x`, `*p`, `RefcountInc/Dec`)
- `crates/axle_sema/src/hir_builder/expr/access_grp/mod.rs` (wiring)

Docs de référence lues : `.claude/docs/memory/ownership/transitions.md`,
`.claude/docs/memory/tiers/shared-refcount.md`. Faits transverses vérifiés par
recherche read-only dans `axle_sema`/`axle_codegen` (passes
`hir_analyses::index_signedness`, `hir_passes::refcount_balance`,
`hir_passes::drop_insertion`, codegen `assignment/assign.rs`, enum `AssignContext`,
`HirType::is_integer`).

---

## Résumé

| Sévérité | Compte | Verdict |
|---|---|---|
| S1 (crash/mémoire/miscompile certain) | 0 | — |
| S2 (logique / drift sema↔codegen) | 2 | **À RÉSOUDRE** (dont 1 critique mémoire à confirmer) |
| S3 (convention / dette / SSOT) | 3 | À corriger |
| S4 (nommage / idiome / micro-dup) | 4 | Cosmétique |

**État global :** les fichiers de *scope* font correctement leur travail
(production de `HirLValue` bien formés, portant `origin`/`index`/`receiver` pour
que codegen retrouve les types de champ/élément ; pas de `unwrap`/`panic`/
`Span::dummy()` en prod ; gates anti-cascade propres). **Aucun bug certain dans
les fichiers de scope.** Le point chaud est *adjacent* : l'équilibrage refcount
des écritures **champ/index** de valeurs `HeapShared`/`own` (S2-1), qui touche
`refcount_balance` + codegen et entre en conflit apparent avec
`shared-refcount.md:94` — à trancher définitivement (une note mémoire le déclare
« verified sound », d'où le `(à confirmer)`).

**Précision CONV-017 :** `assignment.rs` (644 l) et `lvalue.rs` (533 l) dépassent
450 *lignes totales*, mais le cap CONV-017 exclut les modules de test inline. Les
lignes de **production** sont 377 (`assignment.rs`, tests dès l.378) et 285
(`lvalue.rs`, tests dès l.286) — **sous le cap**. Donc **pas de violation
CONV-017** ; le découpage proposé en S4 est optionnel.

---

## Findings

### [S2-1] Écriture champ/index d'une valeur refcountée : pas d'inc/dec apparent (drift doc↔impl)

**Fichier:ligne** — produit dans le scope :
`access_grp/lvalue.rs:111-116` (`HirLValue::Field`), `access_grp/lvalue.rs:151-156`
(`HirLValue::Index`) ; consommé hors scope :
`hir_passes/refcount_balance.rs:254-260` (Local **uniquement**),
`axle_codegen/.../hir_codegen/assignment/assign.rs:20-45` (store + coercion, **sans**
opération refcount). Référence doc : `.claude/docs/memory/tiers/shared-refcount.md:94`.

**Problème.** `assign()` (`assignment.rs:55-62`) émet un `HirExprKind::Assign`
uniforme pour toutes les formes de cible. Pour une cible `Local`, l'équilibrage
est fait (`refcount_balance.rs:258` `RefcountInc(new)` puis `:260`
`RefcountDec(old)`), gardé par `if let HirLValue::Local(dst) = a.target`
(`:254`). Pour `obj.sharedField = x` (`HirLValue::Field`) et
`arr[i] = sharedVal` (`HirLValue::Index`), la recherche read-only ne trouve
**ni** inc/dec dans `refcount_balance`, **ni** dans `drop_insertion`, **ni** dans
le codegen `assign.rs:20-45` — alors que `shared-refcount.md:94` affirme que
« per-store `RefcountInc(new) / RefcountDec(old)` fires through
`assignment/assign.rs::lower_assign` for any `arr[i] = x` where the element
carries an ownership header ».

**Pourquoi (impact).** Si le déséquilibre est réel : l'**ancienne** valeur du
champ/élément n'est jamais décrémentée (fuite : son strong count ne retombe
jamais à 0), et la **nouvelle** n'est jamais incrémentée (use-after-free :
quand la source RHS est dec'ée en sortie de scope, le bloc est libéré alors que
`obj.field`/`arr[i]` le référence encore). C'est exactement la classe de
corruption mémoire la plus coûteuse (silencieuse, dépendante du run-time).

**Correction proposée.** Trancher définitivement :
1. soit l'inc/dec champ/index *existe* dans un chemin codegen non vu par la
   sonde (p. ex. un lowering store dédié hors `assign.rs:20-45`) → alors mettre
   à jour la sonde et **fermer** ce point ;
2. soit il n'existe **pas** → c'est un **S1 mémoire** : étendre
   `refcount_balance` (ou le store codegen) pour décrémenter l'ancienne valeur
   et incrémenter la nouvelle sur `HirLValue::Field`/`Index` à élément porteur
   d'un header d'ownership (`peel_class_id` sur `HeapShared`/`HeapOwned`), et
   aligner `shared-refcount.md:94` ;
3. soit ces affectations sont rejetées en amont (E05xx) → documenter la règle.

**Note mémoire contradictoire.** `MEMORY.md → refcount-shared-aliasing-sound.md`
enregistre : « recurring audit false-positive : refcount_balance VariableDecl-only
is NOT a bug ; reassign/field-store paths verified sound ». Ce finding **est**
ce faux-positif récurrent — d'où le `(à confirmer)`. Mais la sonde 2026-06-29
montre `assign.rs:20-45` = store seul ; il faut une preuve *écrite* (lien vers le
chemin qui équilibre, ou test compile-and-run anti-double-free/anti-leak sur
`obj.sharedField = …`) pour clore, sinon la note mémoire ne suffit pas à lever
le doute. CONV-001/035 (drift doc↔impl). **(à confirmer)**

---

### [S2-2] `AssignContext::VariableInit` réutilisé pour la *réaffectation*

**Fichier:ligne** — `assignment.rs:48` (`assign`), `:122` (`compound` arith),
`:158` (`compound` bit), `:247` (`logical_compound`) ; enum :
`crates/axle_sema/src/assignability/mod.rs:96-129`.

**Problème.** Les quatre gates d'assignabilité passent
`AssignContext::VariableInit`, alors que `x = v` / `x += v` sont des
**réaffectations**, pas des initialisations. L'enum `AssignContext` ne possède
**aucune** variante `Reassignment` (variantes existantes : `VariableInit`,
`CallArgument`, `Return`, `TernaryBranch`, `MatchArm`).

**Pourquoi.** Le nom de contexte porté dans le diagnostic et, surtout, les
règles de coercition appliquées par `is_assignable_in` pour `VariableInit`
peuvent différer de celles attendues pour une réaffectation (p. ex. nullable
widening, narrowing de littéral, sous-typage de classe). Si elles coïncident,
c'est seulement un *smell* de nommage ; si elles divergent, une réaffectation
accepte/refuse au mauvais contexte.

**Correction proposée.** Confirmer que `is_assignable_in(_, _, VariableInit)`
encode bien les règles voulues pour une réaffectation. Si oui, renommer la
variante en quelque chose de neutre (`AssignContext::DirectAssign`) ou ajouter
un alias documenté ; si non, introduire `AssignContext::Reassignment` et router
les quatre sites. CONV-015 (un drapeau sémantique explicite). **(à confirmer)**

---

### [S3-1] `require_integer_index` ré-énumère les variantes entières au lieu de `HirType::is_integer()`

**Fichier:ligne** — `access_grp/access.rs:293-296`.

**Problème.** Le garde d'index écrit en dur
`HirType::I8 | I16 | I32 | I64 | Unit | Error`, alors que le reste de la base
utilise `HirType::is_integer()` (p. ex. `assignment.rs:333`
`is_integer_or_deferred`). Vérifié : aujourd'hui `is_integer()` est *signed-only*
(`axle_hir/src/ty/classify.rs:24-51`, pas de type non signé dans le système), donc
les deux listes coïncident — **pas de bug live**.

**Pourquoi.** C'est un canal de drift : l'ajout d'une largeur entière à `HirType`
mettrait à jour `is_integer()` en un point, mais `require_integer_index`
rejetterait silencieusement le nouveau type sur le chemin d'écriture
(`arr[i] = …`), créant une asymétrie lecture/écriture et un refus injustifié.

**Correction proposée.** Remplacer le `matches!` codé en dur par
`idx.ty.is_integer() || matches!(idx.ty, HirType::Unit | HirType::Error)`. SSOT
de la classification entière (esprit CONV-007 / DRY).

---

### [S3-2] Gate d'assignabilité dupliqué 4×

**Fichier:ligne** — `assignment.rs:48-52`, `:122-126`, `:158-162`, `:247-251`.

**Problème.** Le bloc identique
« `if !ctx.is_assignable_in(&rhs.ty, &ty, VariableInit) { let rhs_p = …; let lv_p
= …; ctx.err(SemanticError::assignment_type_mismatch(…)) }` » est recopié à
quatre endroits (plain assign, arith compound, bit compound, logical compound).

**Pourquoi.** Quatre copies à maintenir en phase ; toute évolution de la règle
(contexte, message, pretty) doit être propagée manuellement — risque de
divergence silencieuse entre les familles d'affectation.

**Correction proposée.** Extraire un helper privé
`fn check_assignable(ctx, found: &HirType, target: &HirType, span: Span)` dans
`assignment.rs` et l'appeler aux quatre sites. (Soft — `reviewer` ; le message
reste centralisé via `SemanticError::assignment_type_mismatch`, conforme CONV-008.)

---

### [S3-3] `lvalue_type` : trois replis silencieux vers `HirType::Unit`

**Fichier:ligne** — `assignment.rs:356-376` (Field `:367`, Index `:372`, Deref
`:373`, plus Local/Param `:358-359`).

**Problème.** En cas de table manquante / index hors plage / type non pelable,
`lvalue_type` retombe sur `HirType::Unit` sans diagnostic. Le commentaire
justifie : un chemin d'erreur amont a déjà dropé le binding. Pour `Field`, c'est
solide (le champ a été validé par `access::lookup_field` avant la construction du
`HirLValue::Field`). Pour `Index`/`Deref`, le repli masque un éventuel type
récepteur incohérent.

**Pourquoi.** Le `Unit` se propage comme type de l'expression d'affectation et
peut produire en aval un mismatch d'assignabilité « fantôme » (déjà neutralisé
par les gates `Unit/Error`, mais fragile). C'est de la dette défensive, pas un
bug actif.

**Correction proposée.** Conserver le repli, mais en `debug_assert!` sur le
chemin Field (l'index a déjà été validé) pour figer l'invariant côté tests, et
documenter explicitement que Index/Deref s'appuient sur les gates amont
(`require_integer_index`, `deref_non_pointer`) — pas d'action prod requise.

---

### [S4-1] Court-circuit `HirLValue::Error` dupliqué 3×

**Fichier:ligne** — `assignment.rs:41-43` (`assign`), `:112-114` (`compound`),
`:296-298` (`inc_dec`).

**Problème.** Le motif
`if matches!(lv, HirLValue::Error) { return ctx.make_error(span, HirType::Unit); }`
est répété tel quel.

**Correction proposée.** Helper `fn bail_on_error_lvalue(ctx, lv, span) ->
Option<HirExpr>` ou early-return centralisé. Micro — `reviewer`.

---

### [S4-2] Deux marcheurs de projection quasi identiques

**Fichier:ligne** — `lvalue.rs:191-203` (`has_addressable_root`) et
`lvalue.rs:228-243` (`const_root_name`).

**Problème.** Les deux descendent la même chaîne de projections
(`Field`/`SafeField`/`Index`/`Deref`) jusqu'à la racine — l'un pour tester
l'adressabilité, l'autre pour récupérer le nom de la racine `Const`. La logique
de descente est dupliquée. (`assignment.rs:269-283` `lvalue_is_pure` /
`expr_is_pure_chain` est un *troisième* marcheur de chaîne, sur `PlaceRef`.)

**Correction proposée.** Factoriser un `fn root_of(expr: &HirExpr) ->
&HirExpr` (ou un itérateur de racine) partagé par les deux helpers de `lvalue.rs`.
Soft — `reviewer`.

### [S4-3] Littéraux de diagnostic dupliqués

**Fichier:ligne** — `"(non-object type)"` en `lvalue.rs:96-99` **et**
`access.rs:159-162` ; replis `"<local>"` (`lvalue.rs:231`) / `"<param>"`
(`lvalue.rs:235`).

**Problème.** La chaîne `"(non-object type)"` passée à `field_not_found` existe
en deux exemplaires dans deux fichiers du scope.

**Correction proposée.** Une `const NON_OBJECT_TYPE: &str` (ou une fabrique
`SemanticError::field_not_found_on_non_object(field, span)`) côté `access.rs`,
réutilisée par `lvalue.rs`. Mineur SSOT (esprit CONV-008).

### [S4-4] Découpage optionnel des deux gros fichiers (PAS une violation CONV-017)

**Fichier:ligne** — `assignment.rs` (644 l total / **377 prod**), `lvalue.rs`
(533 l total / **285 prod**).

**Problème.** Aucun : production sous le cap de 450 (tests inline exclus).
Proposition d'ergonomie seulement.

**Correction proposée (optionnelle).**
- `assignment.rs` : extraire les tables `classify_arith` / `classify_bit` /
  `classify_logical` + `LogicalCompound` + `logical_compound` dans un sous-module
  `assignment/compound.rs`, en gardant `assign`/`inc_dec`/`lvalue_type` dans le
  parent.
- `lvalue.rs` : déplacer `check_const_root` / `const_root_name` /
  `name_of_local` / `name_of_param` / `has_addressable_root` dans
  `lvalue/roots.rs`.
Aucune urgence — CONV-017 est satisfait.

---

## Doublons

| Doublon | Emplacements | Reco | Réf |
|---|---|---|---|
| Gate d'assignabilité (4 copies) | `assignment.rs:48-52,122-126,158-162,247-251` | helper `check_assignable` | S3-2 |
| Court-circuit `HirLValue::Error` (3 copies) | `assignment.rs:41-43,112-114,296-298` | helper / early-return | S4-1 |
| Marche de chaîne de projection (3 variantes) | `lvalue.rs:191-203`, `lvalue.rs:228-243`, `assignment.rs:269-283` | `root_of` partagé | S4-2 |
| Littéral `"(non-object type)"` (2 copies, 2 fichiers) | `lvalue.rs:96-99`, `access.rs:159-162` | const / fabrique d'erreur | S4-3 |
| Re-énumération des entiers vs `is_integer()` | `access.rs:293-296` | `idx.ty.is_integer()` | S3-1 |

**Bon point (déjà factorisé, ne pas toucher) :** `self_field_ref` /
`lookup_field` / `field_is_readonly` / `require_integer_index`
(`access.rs:218-300`) sont des helpers partagés rvalue↔lvalue propres — c'est la
factorisation attendue. `idx_signedness` est estampillé **et** sur le rvalue
(`hir_analyses/index_signedness/stamp.rs:26-30`) **et** sur le lvalue
(`stamp.rs:43-53`) : pas de drift signedness sur le chemin d'écriture.

---

## Fichiers trop longs / découpage

**Aucune violation CONV-017.** Le cap (≤450 lignes de *production*, modules de
test inline exclus — cf. `tools/lib/test_boundary.sh`) est respecté :

| Fichier | Total | Prod (avant `#[cfg(test)] mod tests`) | Cap 450 | Verdict |
|---|---|---|---|---|
| `assignment.rs` | 644 | 377 (tests dès l.378) | OK | conforme |
| `lvalue.rs` | 533 | 285 (tests dès l.286) | OK | conforme |
| `access.rs` | 417 | 301 (tests dès l.302) | OK | conforme |
| `pointer_ops.rs` | 215 | 100 (tests dès l.101) | OK | conforme |

Découpages **optionnels** (lisibilité, pas obligation) : voir S4-4. Le nommage
`access_grp/` est justifié dans `mod.rs:1-5` (évite le clash avec le module
`access` importé ailleurs) — conserver.

---

## Centralisation / SSOT

1. **Classification entière** (S3-1) — `require_integer_index`
   (`access.rs:293-296`) doit déléguer à `HirType::is_integer()`
   (`axle_hir/src/ty/classify.rs:24-51`) plutôt que ré-énumérer les variantes.
2. **Messages** — conforme : tous les diagnostics passent par
   `SemanticError::*` (factories), aucun `format!` multi-ligne sur site, aucun
   `{:?}` sur type (CONV-008/009 OK). Seul résidu : le littéral
   `"(non-object type)"` dupliqué (S4-3).
3. **Index field/GEP** — l'index de champ vient d'une seule source
   (`access::lookup_field` via `.enumerate()` sur `field_layouts`, `access.rs:218-229`),
   relu de manière cohérente par `lvalue_type` (`assignment.rs:360-367`). Pas de
   double dérivation : bon.
4. **Refcount inc/dec** — voir S2-1 : la *politique* d'équilibrage est répartie
   entre `refcount_balance` (Local) et codegen (champ/index présumé) ; la doc
   (`shared-refcount.md:94`) en est la SSOT prosaïque et doit être réalignée sur
   l'implémentation réelle une fois S2-1 tranché (CONV-035).

---

## Synthèse priorisée

1. **[S2-1] (à confirmer — priorité absolue)** Équilibrage refcount des écritures
   **champ/index** de valeurs `HeapShared`/`own`. La sonde montre
   `refcount_balance` *Local-only* (`:254`) et codegen `assign.rs:20-45` *store
   seul*, contre `shared-refcount.md:94`. Si confirmé absent ⇒ **S1 mémoire**
   (fuite + UAF). Action : produire la preuve écrite (chemin codegen qui équilibre
   **ou** test anti-leak/anti-double-free sur `obj.sharedField = …` et
   `arr[i] = sharedVal`), puis aligner doc/impl. La note mémoire
   « verified sound » ne suffit pas à clore sans ce lien.
2. **[S2-2] (à confirmer)** `AssignContext::VariableInit` utilisé pour la
   réaffectation, sans variante dédiée. Vérifier l'équivalence des règles de
   coercition ; sinon introduire/renommer.
3. **[S3-1]** `require_integer_index` → `is_integer()` (SSOT, anti-drift).
4. **[S3-2]** Extraire le gate d'assignabilité (4 copies → 1 helper).
5. **[S3-3]** `lvalue_type` : `debug_assert!` sur le repli Field, documenter
   Index/Deref.
6. **[S4-1..4]** Micro-dups (Error short-circuit, marcheurs de chaîne, littéral
   `"(non-object type)"`) et découpage optionnel — cosmétique.

**Sain et confirmé** (ne pas régresser) : gates anti-cascade sur `HirLValue::Error`
/ `Unit` ; rejets mémoire `raw_ptr_op_outside_unsafe` (lvalue.rs:75-81, 128-134,
164-169) et `deref_non_pointer` (lvalue.rs:175-181) ; `check_const_root` couvrant
les projections (lvalue.rs:215-243) ; `cannot_mutate_temporary_field`
(lvalue.rs:88-91) ; estampillage `idx_signedness` lvalue+rvalue ; aucun `unwrap`/
`panic`/`Span::dummy()` en production dans le scope.
