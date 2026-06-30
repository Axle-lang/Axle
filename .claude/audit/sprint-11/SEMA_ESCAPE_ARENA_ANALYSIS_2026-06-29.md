# Sema — Escape, Arena-Scope & Uninit Analysis Audit

**Date:** 2026-06-29

**Auditeur:** bug-hunter (consolidation, lecture seule — aucune édition de code)

**Scope (lu intégralement):**

- `crates/axle_sema/src/hir_passes/escape/mod.rs` — orchestration stack→arena + helpers partagés (`callee_retains_arg`, `resolve_call_fid`, tables de lookup)
- `crates/axle_sema/src/hir_passes/escape/collector.rs` — `EscapeCollector` (passe stack, heap→stack)
- `crates/axle_sema/src/hir_passes/escape/promoter.rs` — `StackPromoter`
- `crates/axle_sema/src/hir_passes/escape/origin.rs` — `OriginMap` (LocalId → alloc d'origine)
- `crates/axle_sema/src/hir_passes/escape/arena/mod.rs` — `promote_arena_allocations`
- `crates/axle_sema/src/hir_passes/escape/arena/escape.rs` — `FrameWalker` / `collect_frame_escape`
- `crates/axle_sema/src/hir_passes/escape/arena/promote.rs` — `ArenaPromoter`
- `crates/axle_sema/src/hir_analyses/loop_arena_scope.rs` — `compute` (stampe `arena_per_iteration`)
- `crates/axle_sema/src/hir_passes/uninit_alloc/{mod,detect,local_uses}.rs`

**Contexte croisé lu:** `escape-analysis.md`, `tiers/arena.md`, `transforms/escape-promote.md`, `hir_passes/pipeline.rs`, `hir_analyses/alloc_routing/{mod,strategy}.rs`. Ordonnancement confirmé via `hir_analyses/mod.rs:95/120` et `hir_passes/pipeline.rs:223`.

`escape/tests.rs` non lu pour findings (noté en couverture).

---

## Résumé

| Sévérité | Compte | Verdict |
|---|---|---|
| **S1 — UAF / corruption mémoire / miscompile** | **1** | ⛔ |
| **S2 — soundness partielle / drift maintenance** | **2** | ⛔ |
| **S3 — debt / découpage / dup mécanique** | **3** | ⚠️ |
| **S4 — naming / lisibilité** | **2** | ℹ️ |

**VERDICT: BLOCKED** — 1 S1 confirmé (use-after-free du reset arena per-itération sur toute allocation arène *auto-promue*) + 2 S2.

**Confirmations positives** (rien à corriger):
- `uninit_alloc` : passe correcte. Le garde-fou anti-fuite (`array_repeat_freed_when_uninit`) et la preuve d'écriture exhaustive sont solides et conservateurs (détails §Findings/non-issues).
- SSOT respecté : tous les seuils (`STACK_ALLOC_BYTES_MAX`, `ARRAY_HEADER_SIZE`, `HUGE_PAGE_MIN_BYTES`) viennent de `axle_common` — aucun seuil arène/tier en dur (CONV-007 OK).
- Aucun `.unwrap()` / `panic!` / `unreachable!` / `Span::dummy()` / `TypeId::new(0)` en code de **production** dans le périmètre (les occurrences sont toutes sous `#[cfg(test)]`).
- Marche HIR : aucune passe du périmètre n'implémente `HirVisit` *dans codegen* ; les walks à la main de `loop_arena_scope`/`uninit_alloc` sont enumérés sans `_` (CONV-003/028 OK) — voir §Findings pour le seul angle mort (S2-01).

---

## Findings

### 🔴 [S1-01] `loop_arena_scope.rs` — reset arène per-itération unsound : détection d'évasion aveugle aux allocations *auto-promues* → use-after-free

**Fichiers:** `crates/axle_sema/src/hir_analyses/loop_arena_scope.rs:146-341` (qualification + `Checker`), root cause à la frontière `loop_arena_scope` ↔ `escape/arena/promote.rs:67-69`.

**Le défaut, en une phrase:** la qualification d'une boucle pour le reset per-itération détecte « cet ArenaAlloc existe » **par le `kind`** (`has_arena_alloc`, `loop_arena_scope.rs:212` et `:282`), mais détecte « cet arena-ref s'échappe de l'itération » **par le `type`** `HirType::ArenaRef` (`is_arena_typed`, `:232-234`, consommé en `:288, :294, :322, :328, :333`). Or l'arena-promotion automatique **ne retype jamais** : elle réécrit `HeapAlloc`→`ArenaAlloc` en conservant `.ty = HeapOwned<T>` (`promote.rs:67-69`, commentaire explicite « Type annotation stays as the original HeapOwned<T> »).

Confirmé par recherche : `HirType::ArenaRef` n'est construit hors-test qu'en **2 sites** — l'allocation arène *explicite* écrite par l'utilisateur (`hir_builder/expr/mem/allocation.rs:158`, `AllocShape::Arena`) et le lowering de types stdlib (`stdlib_class/type_ref.rs:51`). **Aucune passe ne stampe `ArenaRef` sur une valeur auto-promue.**

**Conséquence:** pour le chemin *dominant* (la promotion arène automatique — l'exemple canonique `Pair`/`Wrap` de `tiers/arena.md`), tout `Local` lisant une valeur arène a `.ty = HeapOwned`, donc :
- `has_arena_alloc` → **true** (kind `ArenaAlloc` vu),
- toutes les portes d'évasion `is_arena_typed(&value.ty)` → **false** (type `HeapOwned`, pas `ArenaRef`),
- → seules les portes *structurelles* restent (Return/Throw `:243`, boucle imbriquée avec arène `:257-272`),
- → la boucle **qualifie** et `arena_per_iteration = true` est stampé,
- → codegen entoure le corps de `axle_arena_mark()` / `axle_arena_reset_to_mark(mark)` (cf. `tiers/arena.md:95-100`),
- → toute valeur arène d'une itération *référencée à l'itération suivante* via un local **de frame mais hors-corps** est libérée puis relue → **USE-AFTER-FREE**.

**Repro minimal (légal, sans frame-escape donc bien auto-promu en arène):**

```axle
fn f(n : i64) : i64 {
    let prev : Wrap = new Wrap(0);   // local outer (in-frame, jamais retourné)
    let total : i64 = 0;
    let i : i64 = 0;
    while (i < n) {
        let cur : Wrap = new Wrap(prev.value + i); // auto → ArenaAlloc, .ty = HeapOwned
        total = total + cur.value;
        prev = cur;                  // reassign d'un local OUTER : smuggle inter-itération
        i = i + 1;
    }
    return total;
}
```

Vérification que `cur` est bien arena-promu (donc pas gardé heap par hasard) : dans `FrameWalker::handle_assign` (`arena/escape.rs:199-208`), `prev = cur` est un `HirLValue::Local` → `record_local_reassign`. `seal_reassigns` (`:131-161`) n'escalade `cur` en frame-escape que si le slot `prev` est dans `escaped_local_slots`. Or `prev` n'est lu qu'en `prev.value` (un `Field`, pas un `Local` nu, et passé à de l'arithmétique non-retenante) → `record_escaped_slot` (`:99-108`) ne capture pas un `Field` → `prev` non-escaped → `cur` **reste ArenaAlloc**. La promotion fait donc exactement son travail ; c'est `loop_arena_scope` qui rate le smuggle.

Côté `loop_arena_scope`, l'assign `prev = cur` : `a.value` est un `Local(cur)` de type `HeapOwned` → `is_arena_typed` false → porte `:294` muette ; `prev` est pourtant un *outer local* (déclaré avant la boucle) — mais on n'arrive jamais au test `safe_target` (`:300-305`). La boucle qualifie. Au runtime, l'itération k+1 lit `prev.value` alors que le `cur` de l'itération k a été libéré par `reset_to_mark` à la fin de l'itération k. **UAF.**

**Pourquoi le cas commun ne plante pas:** dans l'exemple canonique de la doc, `p`/`Wrap` sont tous body-locals → aucun smuggle inter-itération → le reset per-itération est correct. Le bug exige un alias inter-itération via un local *outer-mais-in-frame* (pattern « garder l'élément précédent », mémoïsation, construction incrémentale sans champ-objet). C'est rare mais légal et réaliste.

**FIX (sema décide, sur le bon critère):** la détection d'évasion doit reposer sur le **même critère que la promotion** — l'origine `ArenaAlloc` (kind / origine via `OriginMap`), pas le type `ArenaRef`. Concrètement :
1. Construire dans `body_qualifies` un `OriginMap::build(body, OriginVariants::AllFour)` (déjà partagé, `escape/origin.rs`) et considérer « arène » tout `Local` dont l'origine résout à un `HirExprKind::ArenaAlloc`, **plus** tout expr de type `HirType::ArenaRef` (pour couvrir l'arène explicite). 
2. Garder les portes d'évasion existantes (`Assign` vers outer-local, `Call` arg, `StructInit`/`ArrayInit`/`TupleInit`/`AddrOf`) mais les déclencher sur ce prédicat élargi.
3. Alternative minimale et sûre : si `has_arena_alloc` voit un `ArenaAlloc` de type ≠ `ArenaRef` (i.e. auto-promu) et qu'un *quelconque* `Assign`/`Call`/aggregate touche un local outer ou sort de la frame, refuser la qualification (conservateur). Le coût est une RSS d'une itération en plus — la doc elle-même (`loop_arena_scope.rs:26-29`) pose ce trade-off : « skipping a legitimate per-iter candidate costs one iteration's worth of arena footprint, whereas mis-firing on an escaping ref is a use-after-free ». Le code actuel **mis-fire** précisément sur le cas qu'il prétend protéger.

**À confirmer:** que `arena_per_iteration` est bien consommé par codegen pour `While`/`DoWhile`/`ForLoop` (la doc l'affirme ; `ForOf` est forcé `false` en `:90`). Si oui — et c'est le contrat documenté — le S1 tient tel quel.

---

### 🟠 [S2-01] `loop_arena_scope.rs` — détection d'évasion incomplète même pour les arena-refs *explicites* (`Checker::visit_expr`)

**Fichier:** `crates/axle_sema/src/hir_analyses/loop_arena_scope.rs:285-338`

Même pour les valeurs *explicitement* typées `ArenaRef` (le seul cas que la passe couvre aujourd'hui), la détection d'évasion par `Checker` a des angles morts que les deux autres passes d'évasion (`collector.rs`, `arena/escape.rs`) n'ont pas :

1. **Branches conditionnelles non couvertes.** `collector.rs:192-194` et `arena/escape.rs:287-289` routent chaque branche de `Ternary`/`If`/`Match`/`MatchType`/`??` via `expr.as_control_flow().for_each_branch(...)`. `Checker::visit_expr` n'a **aucun** équivalent : un arena-ref matérialisé comme branche d'un ternaire puis affecté/retourné échappe à la détection. Le `walk_hir_expr` final descend bien dans les sous-expressions, mais ne *classe* pas la branche comme position de valeur sortante.
2. **Receveur de méthode.** La porte `Call` (`:286-293`) n'itère que `call.args`. Si le receveur d'un appel méthode `arenaObj.keep()` n'est pas matérialisé dans `call.args` (à confirmer selon la représentation `HirCallTarget::Method`), un arena-ref receveur qu'un callee retiendrait n'est pas vu.

Sévérité S2 (et non S1) car l'arène *explicite* (`ExpressionKind::ArenaAllocate`) est un chemin minoritaire vs l'auto-promotion ; mais c'est une vraie faille de soundness sur ce chemin. **FIX:** réutiliser le classifieur `for_each_branch` (comme les deux autres passes le font déjà — c'est le mécanisme anti-drift cité en `collector.rs:189-191`) et inclure le receveur de méthode dans la porte `Call`.

---

### 🟠 [S2-02] `collector.rs` ↔ `arena/escape.rs` — deux walkers d'évasion quasi-identiques, divergence latente

**Fichiers:** `crates/axle_sema/src/hir_passes/escape/collector.rs:155-306` et `crates/axle_sema/src/hir_passes/escape/arena/escape.rs:248-386`

Les deux passes implémentent un walker de positions d'évasion qui énumère le **même** ensemble de positions (`Return`/`Throw`/`SuperCall`/`TryResources` en `visit_stmt` ; `Call` via `callee_retains_arg_async` ; `StructInit`/`EnumCtor`/`ArrayInit`/`TupleInit`/`ArrayRepeat` ; `Spawn` + args ; `ShareOwned` ; branches conditionnelles ; tracking des reassign + `seal`). Les helpers bas-niveau sont déjà factorisés (`callee_retains_arg_async`, `resolve_call_fid`, `OriginMap`, l'`alias_source_local`/`reassign_source`) — bon. Mais la **liste des positions d'évasion** est dupliquée avec deux sémantiques de marquage (`mark_if_heap` vs `mark_frame`/`place_child`).

Risque concret (c'est pourquoi S2, pas S3) : l'ajout d'une nouvelle position d'évasion HIR (ou d'un nouveau variant `HirExprKind` portant un pointeur) doit être répliqué **dans les deux**. Un oubli dans l'un produit soit une fuite (alloc gardée heap à tort, perf) soit — pire côté `arena/escape.rs` — une alloc promue arène alors qu'elle frame-escape → UAF. La parité est aujourd'hui maintenue *par commentaire* (« Mirror of the STACK pass », `arena/escape.rs:286, :359`) et non *par construction*.

**FIX (non trivial, à cadrer avec @architect):** extraire un trait/itérateur `EscapePositions` qui énumère les positions une fois ; chaque passe fournit son `mark`. Sinon, à défaut, un test de parité qui vérifie que toute position marquée par l'un est considérée par l'autre. À mettre en regard du risque : ne pas fusionner trop agressivement (les sémantiques *diffèrent* réellement — la passe stack marque le nœud alloc, la passe frame distingue conteneur-tenu vs frame-escape via `place_child`/`alloc_stack`).

---

### 🟡 [S3-01] `loop_arena_scope.rs` — deux détecteurs d'`ArenaAlloc` redondants

**Fichier:** `crates/axle_sema/src/hir_analyses/loop_arena_scope.rs:202-222` (`block_has_arena_alloc`, struct `Detector` imbriqué dans la fn) vs `:282` (`Checker.has_arena_alloc`).

Deux walks distincts détectent « le bloc contient un `ArenaAlloc` ». Le `Detector` est un `HirVisit` ad-hoc redéfini dans le corps de fonction. **FIX:** un seul helper `block_has_arena_alloc(block) -> bool` réutilisé par `Checker` (qui peut le court-circuiter) — ou exposer le helper et supprimer le flag dupliqué. Mécanique, sans impact comportemental.

### 🟡 [S3-02] `escape/arena/escape.rs` — proche du plafond CONV-017 (444 lignes de production)

**Fichier:** `crates/axle_sema/src/hir_passes/escape/arena/escape.rs` — 444 lignes, **sans module de test** ⇒ 444 lignes de production, à **6 lignes** du plafond de 450 (CONV-017). Pas (encore) une violation, mais le fichier mêle deux responsabilités séparables : `FrameWalker` + `handle_assign`/`place_child` (collecte des arêtes) d'une part, et `collect_frame_escape` + le fixpoint de propagation (`:392-444`) d'autre part. **FIX:** scinder le fixpoint dans un sous-module `fixpoint.rs` avant le prochain ajout. (NB: la prémisse « 444 = trop long » du brief est exacte ici, contrairement aux 3 autres fichiers — voir §Fichiers trop longs.)

### 🟡 [S3-03] `collector.rs` / `arena/escape.rs` — `visit_block` marque la queue de *tout* bloc imbriqué comme évadante

**Fichiers:** `collector.rs:156-163` et `arena/escape.rs:249-259`.

`visit_block` traite le `block.result` (queue-expression) comme une valeur de retour pour *chaque* bloc, pas seulement le corps de fonction. `arena/escape.rs:251-254` le reconnaît explicitement (« Conservative: mark frame. Refinement would require threading a "is_fn_body_tail" bit »). **Sound** (sur-approximation), mais coûte en perf : des allocs qui pourraient être stack/arène restent heap dès qu'elles sont la queue d'un bloc interne `{ … }`. Debt/perf, pas correctness. À garder tel quel sauf besoin perf mesuré (→ @perf).

---

### ℹ️ [S4-01] `loop_arena_scope.rs` — fichier monolithique (~342 lignes prod, responsabilités mêlées)

Le driver d'annotation (`annotate_block`/`annotate_stmt`, `:50-138`), les helpers de collecte de locals (`collect_body_locals`/`collect_block_decls`, `:160-200`) et le `Checker` de qualification (`:146-341`) cohabitent. Sous le plafond, mais une scission driver / checker clarifierait. Cosmétique.

### ℹ️ [S4-02] `arena/escape.rs` — champ `held_by_local` & nommage du fixpoint

Les noms `held_by_alloc` / `held_by_local` / `escaped_local_slots` / `reassigned_into` sont corrects mais le fixpoint à double boucle (`seal_reassigns` puis le fixpoint conteneur en `:419-442`) gagnerait un `//!`/doc d'invariant indiquant *pourquoi* `seal_reassigns` doit précéder la propagation conteneur (c'est dit en `:413-415` en commentaire de ligne ; à promouvoir en doc de la fonction). Lisibilité.

---

### Non-issues vérifiés (passe `uninit_alloc` — la plus sensible côté mémoire non-initialisée)

Analyse complète : `uninit_alloc/{mod,detect,local_uses}.rs`. La passe est **correcte et conservatrice**. Points vérifiés :

- **Garde anti-fuite (correctness, pas perf):** `decl_array_zero_count` (`detect.rs:54`) refuse le flip si `array_repeat_freed_when_uninit` est faux. Ce dernier (`strategy.rs:174-189`) évalue le tier *pré-flip* (`uninit_ok=false`) : un buffer `StackAlloca` (≤ `STACK_ALLOC_BYTES_MAX`) n'enregistre aucun free dans `drop_insertion`, donc flipper ferait `malloc` un buffer jamais libéré → fuite. Le garde le refuse. Test `stack_tier_buffer_keeps_calloc` couvre ce cas. ✔
- **Preuve d'écriture exhaustive:** `for_loop_writes_all` (`detect.rs:63-135`) exige `for-of` sur range *exclusif* littéral `0..N` avec `N` == count littéral, refuse `block_can_divert` (`break`/`continue`/`return`/`throw`, `local_uses.rs:71-99`), refuse la mutation de l'index (`stmts_mutate_local`), exige **exactement un** store top-level `local[idx]=rhs` avec `rhs` ni lecture de `local` ni non-read-only (`!rhs.is_read_only_expr()` → refus, ferme l'abort mid-fill par exception d'un call en RHS). Tout store imbriqué ou toute autre référence à `local` → refus. ✔
- **Idempotence:** refus si `uninit_ok` déjà vrai (`detect.rs:35`). ✔
- **`n < 0` refusé** (`detect.rs:46`) ; `n == 0` inoffensif (0 élément). ✔
- **Marche exhaustive sans `_` prématuré** dans `alloc_routing/mod.rs:77-131` (tous les variants énumérés, commentaire CONV-003-like). ✔

Aucun chemin observé n'expose de mémoire non-initialisée au code utilisateur.

---

## Doublons

| # | Doublon | Emplacements | Reco |
|---|---|---|---|
| D1 | Walker de positions d'évasion (liste des positions) | `collector.rs:155-306` ↔ `arena/escape.rs:248-386` | Voir S2-02 — unifier l'énumération, garder le `mark` spécifique. Risque de drift = soundness. |
| D2 | Détecteur `ArenaAlloc`-dans-bloc | `loop_arena_scope.rs:202-222` (`Detector`) ↔ `:282` (`Checker.has_arena_alloc`) | Voir S3-01 — un seul helper. |
| D3 | Classification de branche conditionnelle | `collector.rs:192` & `arena/escape.rs:287` utilisent `for_each_branch` ; `loop_arena_scope` **ne l'utilise pas** (S2-01) | Réutiliser le même classifieur → supprime un angle mort *et* un futur doublon. |
| D4 | Helpers de pelage Cast/AddrOf/Local→origine | `OriginMap::resolve` (`origin.rs:92`), `collect_alloc_ids` (`arena/escape.rs:70`), `alias_source_local` (`:27`), `reassign_source` (`collector.rs:145`) | Quatre pelages voisins. Partiellement justifiés (filtres de variant différents) ; surveiller, pas urgent. |

Bonne factorisation déjà en place (à ne pas casser) : `callee_retains_arg_async`/`resolve_call_fid`/tables de lookup dans `mod.rs`, `OriginMap` partagé via `OriginVariants`.

---

## Fichiers trop longs / découpage

**Important — correction de la prémisse du brief :** CONV-017 plafonne les lignes de **production** (hors `#[cfg(test)]`). Les comptes bruts du brief incluent les tests :

| Fichier | Lignes brutes | Début tests | **Prod** | Verdict CONV-017 |
|---|---|---|---|---|
| `loop_arena_scope.rs` | 607 | `:343` | **~342** | OK (sous 450) — mais mêle 3 responsabilités → S4-01 |
| `uninit_alloc/mod.rs` | 484 | `:100` | **~99** | OK largement — le gros est du test |
| `escape/arena/escape.rs` | 444 | aucun test | **444** | **À 6 lignes du plafond** → S3-02 (scinder le fixpoint) |
| `escape/arena/mod.rs` | 376 | `:107` | **~106** | OK largement |

**Conclusion:** un seul fichier (`arena/escape.rs`) est réellement proche de la limite et mérite une scission préventive (`FrameWalker` / `fixpoint`). Les trois autres ne sont **pas** des violations — les rapporter comme « trop longs » serait une sévérité gonflée.

---

## Centralisation / SSOT

- ✔ **Seuils tier mémoire** tous dans `axle_common` : `STACK_ALLOC_BYTES_MAX`, `ARRAY_HEADER_SIZE` (`strategy.rs:23`), `HUGE_PAGE_MIN_BYTES` (`strategy.rs:108` via `axle_common::abi::symbol`). Le garde `array_repeat_freed_when_uninit` réutilise les **mêmes** classifieurs (`decide_array_repeat`/`buffer_drop`) que le site d'alloc et que `drop_insertion`, donc zéro seuil dupliqué (CONV-007 respecté, commentaire `strategy.rs:171-173`). 
- ✔ `checked_mul`/`checked_add` présents sur les calculs de taille (`strategy.rs:95-96, :205`) — pas de wrap d'offset header.
- ✔ `ArenaId::new(0)` : sentinelle fixe documentée (« single per-function arena », `promote.rs:60-64`) — pas un seuil en dur.
- ⚠️ **Aucun** seuil/constante arène n'est hardcodé dans le périmètre — bon. Le seul « magic » résiduel est la conservativité structurelle (constantes 0/1), acceptable.

---

## Synthèse priorisée

1. **[S1-01] BLOQUANT — UAF du reset arène per-itération.** `loop_arena_scope` qualifie par `kind` (`ArenaAlloc`) mais détecte l'évasion par `type` (`ArenaRef`) ; l'auto-promotion ne stampe jamais `ArenaRef` (`promote.rs:67-69`, confirmé : seuls 2 sites hors-test produisent `ArenaRef`, tous deux côté arène *explicite*). Toute valeur arène auto-promue référencée d'une itération à la suivante via un local outer-in-frame est libérée par `reset_to_mark` puis relue. **Fix:** détecter l'arène par origine (`OriginMap`/kind), pas par type ; ou refuser conservativement la qualification dès qu'un `ArenaAlloc` non-`ArenaRef`-typé est touché par un assign/call/aggregate sortant du corps.

2. **[S2-01] BLOQUANT — détection d'évasion incomplète sur le chemin arène explicite.** `Checker` ne route pas les branches conditionnelles via `for_each_branch` (contrairement aux 2 autres passes) et n'inspecte pas le receveur de méthode. Même fix structurel que S1-01 (réutiliser `for_each_branch`).

3. **[S2-02] BLOQUANT — drift latent entre les deux walkers d'évasion** (`collector.rs` / `arena/escape.rs`). Parité maintenue par commentaire, pas par construction ; un oubli côté `arena/escape.rs` = UAF. Cadrer une extraction `EscapePositions` ou un test de parité (→ @architect).

4. **[S3-01/02/03] À corriger** — détecteur `ArenaAlloc` dupliqué (loop_arena_scope), `arena/escape.rs` à scinder avant 450 lignes, `visit_block` sur-conservateur (perf only).

5. **[S4-01/02] Lisibilité** — scission driver/checker de `loop_arena_scope`, doc d'invariant du double-fixpoint.

**Escalade:** S1-01 + S2-01 → fix de soundness localisé dans `loop_arena_scope.rs` (faisable par @dev une fois le critère arrêté). S2-02 → @architect (frontière des deux passes d'évasion). S3-03 → @perf si la sur-conservativité de `visit_block` pèse sur un bench.

**Couverture de test à renforcer:** aucun test de `loop_arena_scope` ne couvre une alloc *auto-promue* (type `HeapOwned`) smugglée inter-itération — les fixtures (`mk_arena_alloc`) fabriquent toutes des valeurs `ArenaRef`-typées, ce qui masque exactement le S1-01. Ajouter un sample/test où l'`ArenaAlloc` porte `.ty = HeapOwned<T>` et est affectée à un local outer (→ @tests, doit rester non-qualifiant après fix).
