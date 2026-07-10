# Perf HIR — Promotion de tier d'allocation

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/escape/{collector, promoter, arena/}`,
`hir_analyses/alloc_routing/`

> Une promotion fausse = use-after-free / use-after-reset. Chaque finding
> cite la garde de soundness qu'il ne faut **pas** retirer.

---

## Changement structurel depuis l'audit

La résolution d'ownership de callee a été extraite dans
`hir_shared/ownership_facts.rs` (`OwnershipFacts`). `resolve_call_fid` et
`callee_retains_arg_async` **n'existent plus** dans `escape/mod.rs` : lire
`OwnershipFacts::resolve` / `retains_arg` / `retains_arg_async`. Toutes les
refs `mod.rs:116-172` de la fiche sont mortes.

---

## État par finding

| # | Finding | État |
|---|---|---|
| F1 | Args de ctor toujours escaping | **DÉJÀ FAIT** (côté arène) |
| F2 | Asymétrie collecteur stack ↔ walker arène | **OUVERT, L** |
| F3 | Tail-expr de bloc marqué frame-escaping | **OUVERT, M** |
| F4 | Branches de conditionnel toujours escaping | **OUVERT, M** — dépend de F3 |
| F5 | `MallocArray` jamais arène-promu | **OUVERT, M** |
| F6 | `ArrayRepeat` fill non byte-réplicable | **BLOQUÉ** — dépendance codegen |
| F7 | Builtins retiennent tout | **OUVERT, S** — gain marginal |
| F8 | La passe arène saute les lambdas | **BLOQUÉ** — analyse de capture absente |
| F9 | `SharedAlloc` → owned | **REFUSÉ** — risque UAF |

---

## F1 — déjà fait, et ce n'était pas la même mécanique

Le « P1-hot, premier à faire » de la fiche est **implémenté** côté arène.
Une table `ctor_ownership` (`ownership_facts.rs:81-90`) + le prédicat
`ctor_retains_arg` (`:156-162`) alimentent `place_ctor_arg`
(`arena/escape.rs:167-173`), qui ne marque `mark_frame` que si le paramètre
du constructeur est `own`, et sinon rattache l'argument à son conteneur.
Deux tests dédiés : `own_ctor_arg_child_stays_heap`,
`borrow_ctor_arg_child_promotes_to_arena`.

Le reliquat — la descente **heap→stack** de ces mêmes arguments — se confond
avec F2 : le collecteur stack n'a pas le fixpoint held-by-container.
Il n'y a plus de travail F1 propre.

---

## F2 — le gros morceau structurel

Le **collecteur stack** (`EscapeCollector`) marque escaping toute valeur
entrant dans un agrégat, sans aucun suivi de durée de vie du conteneur. Le
**walker arène** (`FrameWalker`) est nettement plus fin : il construit un
graphe d'arêtes `held_by_alloc` / `held_by_local` (`place_child`,
`add_alloc_dep`) et propage l'escape par fixpoint kernel (`propagate`).

Comme le stack tourne **avant** l'arène, une alloc dont le conteneur est
lui-même stack-promouvable ne descend **jamais** en stack : elle atterrit au
mieux en arène. Structurel.

Le fix : donner au collecteur stack le même fixpoint, idéalement en fusionnant
les deux walkers en un classifieur paramétré par tier visé. L'`OriginMap` est
déjà partagé. **Effort L, risque de soundness élevé** — c'est le finding le
plus lourd de la fiche.

Gardes à préserver mot pour mot : `is_heap_owned_object` force le heap
(`frame_util.rs:12-14`) ; conteneur d'origine inconnue ⇒ escaping ;
`EnumCtor` / `ShareOwned` / `Spawn` toujours escaping.

## F3 / F4 — les deux trous du même type

`arena/escape.rs:266-276` porte encore son commentaire d'aveu :
*« Conservative: mark frame. (Refinement would require threading a
"is_fn_body_tail" bit through the visitor.) »* Et `OriginMap::resolve`
(`origin.rs:92-109`) ne pèle toujours pas `HirExprKind::Block`.

Idem pour les branches d'un conditionnel-valeur : le classifieur unique
`for_each_branch` les marque inconditionnellement.

F3 d'abord (bit `is_fn_body_tail` + extension de `OriginMap` au `Block`),
puis F4 (mode « tie-to-result » sur le même classifieur, réutilisant
l'`OriginMap` étendu).

**Garde F4 :** sur-approximation obligatoire. Si *l'une* des branches ou le
résultat échappe, **toutes** restent heap. Ne pas promouvoir « à moitié » —
le marquage inconditionnel actuel est la garde anti use-after-return.

---

## Bloqués

**F6.** La voie stack n'émet qu'un `@llvm.memset` ; sema ne peut stamper
`StackAlloca` sur un fill non byte-réplicable que si le lowering array sait
remplir autrement. La garde `byte_replicable_fill_byte`
(`strategy.rs:142-178`) est précisément là pour que sema et codegen
s'accordent. **Dépendance codegen dure.**

**F8.** La capture de lambda est opaque ; toute valeur potentiellement
capturée doit rester heap. Exige une vraie analyse de capture.

**F9 — ne PAS implémenter.** L'escape est explicitement function-local.
Downgrader un `shared` sur une vue locale casserait le refcount dès qu'un
alias hors-vue existe (double-free / UAF). Listé pour traçabilité, classé
non recommandé.

---

## Garde-fous — tous vérifiés présents

`is_heap_owned_object` ; `promoter.rs` skip stdlib-handle ;
`arena/promote.rs` skip classes à dtor ; skip `is_async` / `carried_body` ;
`ShareOwned` / `EnumCtor` / `spawn` escaping ; fixpoint `seal` /
`seal_reassigns` ; `byte_replicable_fill_byte`. Le refactor `OwnershipFacts`
en a même *ajouté* un (`arg_to_async_borrowed_param_stays_heap`).

---

## Ordre d'attaque restant

1. **F3** (M) — le plus rentable des restants et le moins risqué. Débloque
   `let x = { … new T() }`. Prérequis léger de F4.
2. **F4** (M, après F3).
3. **F2** (L) — le vrai gain structurel, une fois F3/F4 rôdés.
4. **F7** (S), **F5** (M), **F6** (bloqué codegen), **F8** (bloqué capture).
5. **F9** — jamais.
