# Sema — Memory Allocation & Tier Routing Audit

**Date:** 2026-06-29
**Auditor:** consolidation pass (read-only, no edits)
**Branch:** feat/type-system-refonte

## Scope

Files read fully:

- `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs` (400 l)
- `crates/axle_sema/src/hir_builder/expr/mem/collections.rs` (510 l, dont ~273 de tests)
- `crates/axle_sema/src/hir_builder/expr/mem/allocation_tests.rs` (205 l)
- `crates/axle_sema/src/hir_builder/expr/mem/mod.rs` (11 l)
- `crates/axle_sema/src/hir_analyses/alloc_routing/mod.rs` (135 l)
- `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs` (270 l)
- `crates/axle_sema/src/hir_analyses/alloc_routing/tests.rs` (290 l)

Contexte (docs lus) : `memory/runtime/allocator-routing.md`, `memory/tiers/overview.md`,
`memory/tiers/stack.md`, `memory/tiers/huge-alloc.md`, `memory/ownership/escape-analysis.md`,
SSOT `crates/axle_common/src/limits.rs`, `crates/axle_common/src/abi/symbol.rs`.

Contrat de référence : « sema decides, codegen transcribes » (CONV-001…004), seuils
partagés dans `axle_common::limits` (CONV-007).

---

## Résumé

| Sévérité | Count | Sujet |
|---|---|---|
| **S1** | 1 | Promotion stack des buffers `T[N]` SANS analyse d'échappement → pointeur stack pendant (use-after-return / field-store) — *à confirmer* |
| **S2** | 2 | Arena alloc saute la validation de signature ctor ; byte-replicability recalculée des deux côtés sema/codegen |
| **S3** | 3 | Double décision-stack (2 seuils, 2 étages) ; bras d'incohérence interne sans diagnostic ; overflow taille `malloc<T>(n)` dynamique (*à confirmer*, hors-scope codegen) |
| **S4** | 2 | Chemin d'import incohérent pour `HUGE_PAGE_MIN_BYTES` ; élément `Unit` d'array vide |
| Positifs | 3 | `checked_mul`/`checked_add`/`saturating_mul` défensifs ; const-asserts d'ordre des tiers ; classifieurs partagés alloc-site/free-site |

**Verdict global** : le cœur du routing (le pass `alloc_routing` qui stampe `HirAllocStrategy`,
les classifieurs purs réutilisés alloc/free, les const-asserts de `limits.rs`) est **solide et
bien défendu**. Un seul point chaud potentiellement fatal : la promotion stack des *buffers de
tableau* (`ArrayRepeat`/`ArrayInit`) court-circuite l'analyse d'échappement. À confirmer en
priorité.

---

## Findings

### [S1] F1 — Promotion stack d'un buffer `T[N]` décidée sur la taille seule, jamais sur l'échappement (à confirmer)

**Fichiers** :
- `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:196-242` (`decide_array_repeat` → `StackAlloca`)
- `crates/axle_sema/src/hir_builder/expr/mem/collections.rs:115-138` (promotion `ArrayInit` littéral)
- contraste : `.claude/docs/memory/ownership/escape-analysis.md:15-43,85-88`

**Le fait** :
`escape::promote_stack_allocations` ne réécrit QUE `HirExprKind::HeapAlloc → StackAlloc`
(escape-analysis.md §StackPromoter, l.42-43) et déclare explicitement *« Doesn't handle dynamic
arrays (MallocArray) — always heap »* (l.88). Le doc ne mentionne **jamais** `ArrayRepeat` ni
`ArrayInit`.

Or la décision stack-vs-heap pour un `ArrayRepeat` est prise **uniquement** par
`decide_array_repeat` (strategy.rs:224) :

```rust
if fill_byte.is_some() && total <= STACK_ALLOC_BYTES_MAX {
    return HirAllocStrategy::StackAlloca;
}
```

— purement sur `total ≤ 32 KiB` + remplissage byte-réplicable. **Aucun test d'échappement.**
De même `collections.rs:123-135` promeut `T[N](v)` en `ArrayInit` (alloca entry-block côté
codegen) sur `count ≤ 64 && total ≤ 512 && littéral`.

**Le risque** : un buffer `T[N]` qui *échappe* sa frame mais dont la taille tombe sous le seuil
devient un `alloca` entry-block dont le pointeur sort de la fonction → **use-after-return /
dangling stack pointer**. Exemples qui semblent passer la promotion :

- `fn f() : i32[4] { return i32[4](0); }` → `decide_array_repeat(0, 4)` : total=16, zero-fill
  réplicable → `StackAlloca`. La valeur a le type `HeapOwned<i32>` (collections.rs:147), donc
  c'est un pointeur, retourné → pend.
- `someHeapStruct.buf = f32[100](0.0)` (store dans un champ = position d'échappement pour un
  `new`, l.20 du doc) : total=400 ≤ 32 KiB, `+0.0` réplicable → `StackAlloca`, pointeur stocké
  dans un objet qui survit à la frame → pend.

Pour un `new T()` ces deux cas SONT capturés par `EscapeCollector` (return / store-in-field,
escape-analysis.md l.16-20). Les buffers `T[N]` empruntent un chemin de décision **parallèle**
(`alloc_routing`) qui ne consulte pas le collecteur d'échappement.

**Pourquoi « à confirmer »** : je ne peux ni compiler ni exécuter. Le bug n'existe que si
(a) le langage autorise réellement à retourner / stocker un `T[N]` par pointeur, et (b) codegen
émet bien l'`alloca` entry-block et en retourne l'adresse sans copie. Si le type-checker rejette
`return i32[4](…)` ou si codegen copie la valeur au retour, le trou est fermé. **C'est le point
n°1 à vérifier** (préoccupation mémoire prioritaire de l'utilisateur).

**Repro suggérée** (pour @debugger / @tests) :
```axle
fn make() : i32[4] { return i32[4](7); }     // ou store dans un champ d'objet heap
fn main() { let a = make(); print(a[0]); }   // lit une frame morte ?
```
`--emit=hir` doit montrer la stratégie stampée ; `--emit=llvm` si l'`alloca` est dans `make`.

**Fix possible** (si confirmé) : faire passer la promotion `StackAlloca` des buffers tableau par
le même ensemble `escaped: HashSet<HirNodeId>` que `StackPromoter`, OU restreindre
`decide_array_repeat → StackAlloca` aux sites prouvés non-échappants par escape analysis
(stamper d'abord un flag `may_escape` sur le `ArrayRepeat`, lu ensuite par le classifieur).

---

### [S2] F2 — La forme `Arena` saute la validation de signature du constructeur

**Fichier** : `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs:156-165` vs `97-155`.

`lower_named_alloc` appelle `check_ctor_signature_on` pour `AllocShape::Heap` (l.111, 134, 145)
et `AllocShape::Shared` (l.111), mais **pas** pour `AllocShape::Arena` (l.156-165 construit
directement le `ArenaAlloc` sans vérifier l'arité ni les types des args).

`arena_allocate` (l.288-296) est `pub(crate)`, prend des `&[AstExpression]` bruts et lower les
args via `convert_expression` — c'est donc un chemin de *lowering depuis l'AST*, pas une réécriture
de HIR déjà validé. Si une syntaxe de surface route vers `arena_allocate`, des args de mauvaise
arité/type atteignent codegen → `assert!`/ABI mismatch (« Call parameter type does not match »),
exactement ce que `check_arg_types` (l.276-284) prévient pour les autres tiers.

**À confirmer** : les sites d'appel de `arena_allocate`. Si la seule source est une promotion
post-validation (escape `StackAlloc → ArenaAlloc`, qui se fait sur HIR et ne repasse pas par
`arena_allocate`), le risque est nul et c'est juste une asymétrie défensive. S'il existe un chemin
de surface (`arena`-keyword), c'est un vrai trou de validation.

**Fix** : appeler `check_ctor_signature_on(ctx, class_name, ty_id, &mut hir_args, span)` aussi dans
le bras `AllocShape::Arena`, comme pour Heap/Shared.

---

### [S2] F3 — Byte-replicability recalculée des deux côtés de la frontière sema/codegen

**Fichier** : `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:122-159` (`byte_replicable_fill_byte`), commentaire l.128-138.

Le commentaire dit explicitement : *« gating with `is_sign_negative` matches codegen's
`byte_replicable_fill_byte` for FloatValue »* — autrement dit la **même logique de
byte-réplicabilité existe en double** : une copie en sema (strategy.rs) pour choisir le tier
`StackAlloca`/`Calloc`, une copie en codegen pour décider memset-vs-boucle au site de remplissage.

C'est l'esprit de CONV-001 inversé : la *stratégie* (tier) est bien stampée et lue par codegen,
mais le *fait sous-jacent* (« ce fill est byte-réplicable, et quel octet ») est recalculé par
codegen au lieu d'être lu. Une divergence (ex. un nouveau littéral réplicable ajouté d'un seul
côté) produit un `StackAlloca` stampé que codegen remplit par boucle, ou pire un désaccord de tier.
Fonctionnellement les deux donnent un résultat correct aujourd'hui, mais c'est un canal de drift.

**Fix** : stamper le `fill_byte: Option<u8>` (ou un `FillKind`) sur le `ArrayRepeat` en même temps
que la stratégie, et faire lire ce champ par codegen au lieu de recalculer
`byte_replicable_fill_byte`. Supprime la copie côté codegen.

---

### [S3] F4 — Deux décisions « stack » indépendantes, deux seuils, deux étages

**Fichiers** :
- `collections.rs:115-138` (`STACK_ARRAY_BYTES_THRESHOLD`=512, `STACK_ARRAY_MAX_COUNT`=64) → `ArrayInit` vs `ArrayRepeat`
- `strategy.rs:224` (`STACK_ALLOC_BYTES_MAX`=32 KiB) → `StackAlloca` vs heap

Un `T[N](v)` byte-réplicable de taille entre 512 et 32 KiB est émis `ArrayRepeat` (heap-typé
`HeapOwned`) par collections.rs, puis stampé `StackAlloca` par alloc_routing → il finit sur la pile
quand même, mais via un *second* mécanisme. Résultat : **deux chemins distincts mènent au même
alloca**, gouvernés par **deux jeux de seuils** dont seul le rapport (512 ≤ 32 KiB) est verrouillé
par const-assert (`limits.rs:205`).

Ce n'est pas un bug (les deux variantes HIR ont une *sémantique de type* différente : `ArrayInit`
→ `HirType::Array{elem,size}` valeur, `ArrayRepeat` → `HeapOwned<elem>` pointeur ; on ne peut donc
pas fusionner trivialement). Mais c'est un piège de maintenance : un dev qui change
`STACK_ARRAY_BYTES_THRESHOLD` en croyant tenir « le » seuil stack n'affecte que l'expansion
littérale, pas le tier réel. Les doc-comments de `limits.rs:50-59` sont bons mais la relation
entre les deux étages n'est documentée nulle part dans `tiers/stack.md`.

**Fix** : ajouter une section « deux décisions stack » dans `tiers/stack.md` (CONV-035) qui dit
explicitement (1) collections.rs décide une *représentation* (matérialisation littérale), (2)
alloc_routing décide le *tier allocateur*, et pourquoi `STACK_ARRAY_BYTES_THRESHOLD <
STACK_ALLOC_BYTES_MAX`.

---

### [S3] F5 — Bras d'« incohérence interne » qui produit un nœud Error sans diagnostic

**Fichier** : `crates/axle_sema/src/hir_builder/expr/mem/allocation.rs:86-89`.

```rust
// Any other instantiated shape is an internal inconsistency
Some(_) => None,
```

Pour ce bras, `resolved = None` → `let Some(ty_id) = resolved else { walk_args; return make_error }`
(l.91-94) construit un `HirExpr::Error` **sans** `ctx.err(...)`. `analyze()` retourne donc `Ok` avec
un nœud `Error` dans le HIR (aucune erreur sema collectée), et le défaut ne surfacera qu'au moment
où codegen atteint `HirExprKind::Error → internal_err(HIR_ERROR_REACHED_CODEGEN)`. C'est un échec
de compilation « sans message sema » — diagnostic tardif et opaque.

(Le bras `Some(HirType::Error) => None`, l.76, est correct : un diagnostic a déjà été émis en amont.)

**Fix** : émettre un `SemanticError` interne explicite (factory `SemanticError::*`) dans le bras
`Some(_)` plutôt que de tomber silencieusement en nœud Error, OU documenter pourquoi c'est
prouvablement inatteignable. Sévérité basse car le cas est censé être inatteignable.

---

### [S3] F6 — Overflow du calcul de taille pour `malloc<T>(n)` dynamique (à confirmer, hors-scope codegen)

**Fichiers** : `allocation.rs:299-344` (`malloc`), `strategy.rs:256-270` (`decide_malloc_array`).

Côté sema, un `malloc<T>(n)` à `n` *constant* est protégé : `decide_malloc_array` fait
`elem_size.checked_mul(count_const)` (l.263) et retombe sur `LibcMalloc` en cas d'overflow. Pour un
`n` *dynamique*, sema stampe `MallocRuntimeCheck::RequireNonZero` (l.257-261) — qui ne vérifie que
`n != 0`, pas l'overflow de `n * sizeof(T)`. Le produit est calculé à l'exécution côté codegen/runtime.

**À confirmer** (hors des fichiers de scope) : que codegen émet bien un multiply *checked* (ou un
`__builtin_mul_overflow`) pour la taille d'un `malloc<T>(n)` dynamique. Sinon un `n` attaquant
proche de `u64::MAX/sizeof(T)` → wrap → sous-allocation → heap overflow à l'écriture. Le mandat
bug-hunter cite explicitement « checked_add absent sur la taille d'alloc » ; ici c'est le multiply.

**Note** : `MallocRuntimeCheck` n'a que `None` / `RequireNonZero` — il n'existe pas de variante
« RequireNonZero + overflow-checked ». Si le check d'overflow runtime n'est pas inconditionnel
côté codegen, il faudrait l'ajouter ici comme fait stampé.

---

### [S4] F7 — Chemin d'import incohérent pour `HUGE_PAGE_MIN_BYTES`

**Fichier** : `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:23` vs `108`.

```rust
use axle_common::limits::{ARRAY_HEADER_SIZE, STACK_ALLOC_BYTES_MAX};  // l.23
...
total_bytes >= axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES           // l.108
```

`STACK_ALLOC_BYTES_MAX` est lu via `limits::`, mais `HUGE_PAGE_MIN_BYTES` via
`abi::symbol::`. Ce n'est **pas** une violation SSOT : `abi::symbol.rs:60` fait
`pub use crate::limits::HUGE_PAGE_MIN_BYTES;` (ré-export, source unique = `limits`). Les deux
seuils de tier viennent donc bien du même module canonique. C'est purement un manque d'uniformité
de lecture (deux chemins pour deux seuils du même fichier). Cosmétique.

**Fix** : lire `HUGE_PAGE_MIN_BYTES` aussi via `axle_common::limits::` (l'ajouter à l'import l.23),
pour que les deux seuils de tier passent par le même chemin. Aligne le code sur ce que disent les
docs (`allocator-routing.md:37`, `huge-alloc.md:30` citent `axle_common::limits::HUGE_PAGE_MIN_BYTES`).

---

### [S4] F8 — Élément `Unit` pour un littéral de tableau vide

**Fichier** : `crates/axle_sema/src/hir_builder/expr/mem/collections.rs:28-31`.

`[]` → `elem_ty = Unit`, type `Array{elem: Unit, size: 0}`. Le doc-comment l.5-7 le reconnaît
(« best-effort »). Inoffensif mémoire (taille 0, jamais alloué), mais un `Unit` élément qui se
propagerait dans un contexte attendant un type stockable (cf. la garde `malloc_unsized_element`,
allocation.rs:324-327) pourrait surprendre. Limitation connue, pas un défaut.

---

## Doublons

1. **Logique de byte-réplicabilité** dupliquée sema (`strategy.rs:122-159`) ↔ codegen
   (`byte_replicable_fill_byte` pour `FloatValue`, cf. commentaire l.128-138). → voir **F3**.
   Candidat n°1 : stamper `fill_byte` plutôt que recalculer.

2. **Concept « est-ce assez petit pour la pile »** dédoublé entre `collections.rs:115-138`
   (seuils 512/64) et `strategy.rs:196-242` (seuil 32 KiB). Pas fusionnable (types HIR distincts),
   mais conceptuellement redondant. → voir **F4**.

3. **`is_side_effect_free` (collections.rs:164-173)** et l'énumération des littéraux dans
   `byte_replicable_fill_byte` (strategy.rs:122-139) listent toutes deux le même petit ensemble de
   variantes littérales (`IntLiteral`/`FloatLiteral`/`BoolLiteral`/`CharLiteral`/`NullLiteral`),
   pour des buts différents (pureté vs réplicabilité). Pas une vraie duplication à factoriser —
   sémantiques distinctes — mais à garder à l'œil si une 3ᵉ apparaît.

4. **Validation ctor** : `check_ctor_signature_on`/`check_arg_types` (allocation.rs:206-284)
   « mirrors `expr::calls::check_call_signature` » (commentaire l.267-268). Spécialisation justifiée
   (pas de receveur implicite), mais c'est une 2ᵉ implémentation du contrôle d'arité+assignabilité.
   Pas d'action requise ; noté pour traçabilité.

---

## Fichiers trop longs / découpage

| Fichier | Total | Production (hors `#[cfg(test)] mod`) | CONV-017 (≤450) |
|---|---|---|---|
| `collections.rs` | 510 | **~236** (mod tests dès l.237) | ✅ OK |
| `allocation.rs` | 400 | ~398 (tests externalisés dans `allocation_tests.rs`) | ✅ OK |
| `allocation_tests.rs` | 205 | 0 (tests) | ✅ |
| `alloc_routing/strategy.rs` | 270 | ~270 | ✅ OK |
| `alloc_routing/mod.rs` | 135 | ~135 | ✅ OK |
| `alloc_routing/tests.rs` | 290 | 0 (tests) | ✅ |

**Correction de la prémisse du brief** : `collections.rs` n'est PAS à découper. Ses 510 lignes
sont à ~54 % du test inline (le `mod tests` commence l.237). La production est ~236 lignes, bien
sous le plafond CONV-017 (qui exclut explicitement les modules de test inline, §11 + helper
`test_boundary.sh`). Un découpage serait du churn sans gain. **Aucun fichier du scope ne viole
CONV-017.**

Nommage : cohérent (`decide_array_repeat`/`decide_malloc_array`/`classify_array_buffer_init`,
verbe-d'abord ; `array_repeat_with_target` explicite). RAS S4 nommage.

---

## Centralisation / SSOT

**Conforme** :
- Tous les seuils de tier viennent de `axle_common::limits` (CONV-007) :
  `STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`, `STACK_ARRAY_BYTES_THRESHOLD`,
  `STACK_ARRAY_MAX_COUNT`, `ARRAY_HEADER_SIZE`. Aucun `const` local dupliqué dans le scope.
- `abi::symbol::HUGE_PAGE_MIN_BYTES` est un **ré-export** (`pub use crate::limits::…`,
  abi/symbol.rs:60), pas un doublon → pas de drift possible.
- **Excellent** : `limits.rs:203-207` verrouille l'ordre des tiers par const-assert :
  `STACK_ARRAY_BYTES_THRESHOLD ≤ STACK_ALLOC_BYTES_MAX < HUGE_PAGE_MIN_BYTES == 2 MiB`.
  Une édition d'un seuil sans les autres casse le build au site, pas au run. À préserver.
- `ARRAY_HEADER_SIZE`/`SHARED_HEADER_SIZE`/alignements liés par const-assert (l.183-194) — le
  doublon de layout header est rendu impossible. Modèle à suivre.
- Le classifieur pur est **réutilisé** entre site d'alloc (`AllocRouter::visit_expr`) et site de
  free (`classify_array_buffer_init` → `buffer_drop`, strategy.rs:51-103) ET le garde
  `array_repeat_freed_when_uninit` (l.174-189) : une seule logique de tier, donc la décision
  free ne peut pas driver de la décision alloc. **C'est exactement la bonne architecture** contre
  le deallocator-mismatch. À préserver.

**À corriger** :
- Uniformiser le chemin de lecture de `HUGE_PAGE_MIN_BYTES` (F7).
- Stamper `fill_byte` pour supprimer la copie codegen (F3).

---

## Points positifs (à ne pas régresser)

1. **Arithmétique défensive partout** : `saturating_mul` (collections.rs:122, commenté « Never
   UB »), `checked_mul`/`checked_add` (strategy.rs:95-96, 205, 263). Le commentaire strategy.rs:244-255
   sur le seuil huge calculé sur le *payload* (pas payload+header) est rigoureux et prouve l'absence
   de mismatch mmap/libc.
2. **Exhaustivité du routeur** : `AllocRouter::visit_expr` (mod.rs:42-132) énumère **toutes** les
   variantes `HirExprKind` au lieu d'un `_ =>`, avec un commentaire (l.69-76) expliquant qu'une
   future variante allouante doit casser le build plutôt que retomber silencieusement sur
   `LibcMalloc` → `libc::free` (deallocator mismatch). Conforme à l'esprit CONV-003/028.
3. **Gardes front-end** : `malloc_count_not_integer` (allocation.rs:311-317) et
   `malloc_unsized_element` (l.324-327) rejettent en sema ce qui sinon serait un internal error
   codegen — bonne application de CONV-001 (sema rejette, codegen transcrit).

---

## Synthèse priorisée

| # | Sév | Action | Effort | Renvoi |
|---|---|---|---|---|
| F1 | **S1** | **Confirmer** qu'un buffer `T[N]` stack-promu ne peut pas échapper (return/field-store) ; sinon brancher la promotion `StackAlloca`/`ArrayInit` sur l'escape set | moyen | `@debugger` puis `@architect` |
| F2 | S2 | Confirmer les sites d'appel de `arena_allocate` ; ajouter `check_ctor_signature_on` au bras Arena si un chemin de surface existe | faible | `@dev` |
| F3 | S2 | Stamper `fill_byte`/`FillKind` sur `ArrayRepeat`, faire lire codegen au lieu de recalculer la byte-réplicabilité | moyen | `@architect` |
| F6 | S3 | Confirmer le multiply checked pour `malloc<T>(n)` dynamique (codegen/runtime) | faible | `@bug-hunter` (runtime) |
| F4 | S3 | Documenter les deux décisions stack dans `tiers/stack.md` | faible | `@dev` (doc) |
| F5 | S3 | Émettre un diagnostic explicite dans le bras `Some(_)` d'incohérence interne | faible | `@dev` |
| F7 | S4 | Lire `HUGE_PAGE_MIN_BYTES` via `limits::` comme les autres seuils | trivial | `@dev` |
| F8 | S4 | (Limitation connue) élément `Unit` pour array vide — laisser tel quel ou affiner via join | trivial | — |

**Le seul vrai bloquant potentiel est F1** : promotion stack de buffer tableau sans analyse
d'échappement. C'est exactement le « mess mémoire/pointeur » que l'utilisateur veut à zéro. Tout le
reste est solide. F1 doit être tranché (repro `--emit=llvm`) avant de considérer ce sous-système clos.
</content>
</invoke>
