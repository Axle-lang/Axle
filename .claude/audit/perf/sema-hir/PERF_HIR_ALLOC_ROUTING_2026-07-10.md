# Perf HIR — Promotion de tier d'allocation

**Lens:** perf
**Périmètre:** `hir_passes/escape/{collector/, promoter.rs, arena/, seal.rs,
owned_stack.rs, origin.rs, strategy.rs}`, `hir_analyses/alloc_routing/`,
`axle_hir_facts/src/ownership/retention.rs`

> Une promotion fausse = use-after-free / use-after-reset. Chaque finding
> cite la garde de soundness qu'il ne faut **pas** retirer.

---

## Structure

La résolution d'ownership de callee vit dans
`axle_hir_facts/src/ownership/retention.rs` (`OwnershipFacts`) : lire
`OwnershipFacts::resolve` (`:148`) / `retains_arg` (`:166`) /
`retains_arg_async` (`:198`).

---

## État par finding

| # | Finding | État |
|---|---|---|
| F2 | Asymétrie collecteur stack ↔ walker arène | **OUVERT, L** — forme littérale refusée, alternative bornée cadrée |
| F4 | Branches de conditionnel toujours escaping | **CONSERVATEUR VOULU** |
| F5 | `MallocArray` jamais arène-promu | **REFUSÉ** — pas de tier array-arène en codegen |
| F6 | `ArrayRepeat` fill non byte-réplicable | **BLOQUÉ** — dépendance codegen |
| F7 | Builtins retiennent tout | **DIFFÉRÉ** — hors périmètre (`OwnershipFacts`) |
| F8 | La passe arène saute les lambdas | **BLOQUÉ** — analyse de capture absente |
| F9 | `SharedAlloc` → owned | **REFUSÉ** — risque UAF |

---

## F2 — le gros morceau structurel

Un fixpoint **est** désormais partagé, mais ce n'est pas celui du finding.
`escape/seal.rs` est « the one escape-propagation fixpoint, shared by both
promotion stages » (`:1`, `seal` `:69`, moteur `propagate_bounded` `:16`) : il
ferme les arêtes de **réassignation** (`q = p` blanchit une valeur dans un slot
que l'`OriginMap`, qui n'enregistre que l'origine au `let`, ne voit pas), et le
collecteur stack lui délègue explicitement cette clôture
(`collector/mod.rs:10-11`).

Ce qui reste asymétrique est le suivi de **durée de vie du conteneur**. Le
**collecteur stack** (`EscapeCollector`) marque escaping toute valeur entrant
dans un agrégat, sans aucun suivi du conteneur. Le **walker arène**
(`FrameWalker`, `arena/escape.rs:39`) est nettement plus fin : il construit un
graphe d'arêtes `held_by_alloc` (`:45`) / `held_by_local` (`:49`) via
`place_child` (`:166`) et `add_alloc_dep` (`:196`), et ces deux tables
n'existent **que** dans `arena/escape.rs`.

Comme le stack tourne **avant** l'arène (`escape/mod.rs:123
promote_stack_allocations` puis `:171 promote_arena_allocations`), une alloc
dont le conteneur est lui-même stack-promouvable ne descend **jamais** en
stack : elle atterrit au mieux en arène. Structurel.

Le fix a été cadré et la forme littérale **refusée** :
[`../../../ideas/alloc-routing-f2-unify-design.md`](../../../ideas/alloc-routing-f2-unify-design.md)
conclut **NO-GO** sur « un seul fixpoint held-by-container unifié » — un verdict
d'escape unique ne peut pas choisir le tier, il jette exactement l'information
dont la séparation stack/arène a besoin (§7.1, argument §242-245). L'alternative
retenue est **bornée** (§7.2) : généraliser `owned_stack` et **garder les deux
fixpoints séparés**, en relisant `held_by_alloc` en lecture seule sans changer
son verdict. Rien n'est implémenté ; la passe compte aujourd'hui trois étages
(stack / `owned_stack` / arène).

Gardes à préserver mot pour mot : `is_heap_owned_object` force le heap
(`arena/frame_util.rs:12`) ; conteneur d'origine inconnue ⇒ escaping ;
`EnumCtor` / `ShareOwned` / `Spawn` toujours escaping.

## F4 — conservateur voulu, pas un manque

Le classifieur unique `for_each_branch`
(`axle_hir/src/expr/project.rs:198` — il visite chaque branche de `Ternary`,
chaque corps d'arm de `Match` / `MatchType`, et les deux côtés d'un
`NullCoalesce`) marque **inconditionnellement** escaping toutes les branches
d'un conditionnel-valeur. Ce n'est **pas** à
assouplir : l'`OriginMap` ne peut pas représenter une liaison à deux origines,
donc un « à moitié arénifié » exposerait un use-after-return. Sur-approximation
obligatoire — si *l'une* des branches ou le résultat échappe, **toutes**
restent heap. Le marquage inconditionnel actuel **est** la garde anti
use-after-return ; il reste en place volontairement.

---

## Refusés

**F5 — ne PAS stamper `ArenaBump` sur un `MallocArray`.** Le codegen n'a **pas**
de tier array-arène : `aggregates/array/repeat.rs:103-109` hard-error sur
`HirAllocStrategy::ArenaBump` (avec `SharedAlloc`), verrouillé par test. Router
un `MallocArray` vers l'arène côté sema produirait un miscompile et violerait
« sema décide, codegen transcrit ». `decide_malloc_array`
(`hir_analyses/alloc_routing/strategy.rs:307`) route donc `LibcMalloc` /
`HugeAlloc` — jamais arène. Fermé tant qu'un tier array-arène n'existe pas côté codegen.

**F9 — ne PAS implémenter.** L'escape est explicitement function-local.
Downgrader un `shared` sur une vue locale casserait le refcount dès qu'un
alias hors-vue existe (double-free / UAF). Classé non recommandé.

## Bloqués / différés

**F6.** La voie stack n'émet qu'un `@llvm.memset` ; sema ne peut stamper
`StackAlloca` sur un fill non byte-réplicable que si le lowering array sait
remplir autrement. La garde `byte_replicable_fill_byte` (`strategy.rs`) est
précisément là pour que sema et codegen s'accordent. **Dépendance codegen dure.**

**F7 — différé, hors périmètre.** La rétention des builtins vit dans
`axle_hir_facts::ownership::retention::OwnershipFacts`, hors du périmètre
alloc-routing.
Affaiblir une retention-fact est un risque UAF ; le gain est marginal. Laissé
en l'état.

**F8.** La capture de lambda est opaque ; toute valeur potentiellement
capturée doit rester heap. Exige une vraie analyse de capture.

---

## Garde-fous — présents

`is_heap_owned_object` (`arena/frame_util.rs:12`) ; `promoter.rs` skip
stdlib-handle (`:32`, `:100`, via `stdlib_handle_classes`) ; `arena/promote.rs`
skip classes à dtor — désormais par `ClassFacts::dtor` / la table `teardown`
(`arena/promote.rs:86`, rationale du remplacement de l'ancien bit `has_dtor`
`:66-77`) ; skip `is_async` / `is_native` / `carried_body` (`arena/mod.rs:84`) ;
`ShareOwned` (`arena/escape.rs:478`) / `EnumCtor` (`:430`) / `spawn`
(`:457-460`) escaping ; l'unique fixpoint `seal` (`escape/seal.rs:69`) ;
`byte_replicable_fill_byte` (`hir_analyses/alloc_routing/strategy.rs:164`) ;
`arg_to_async_borrowed_param_stays_heap` (le test, `arena/mod.rs:343` +
`escape/tests.rs:329`). La table `ctor_ownership` (construite par
`build_ctor_ownership`, `arena/mod.rs:397`) + `ctor_retains_arg` alimentent
`place_ctor_arg` (`arena/escape.rs:181`, appelé `:403`, consultation du fait
`:188`) : `mark_frame` (`:115`) seulement si le paramètre du constructeur est
`own`, sinon l'argument est rattaché à son conteneur.

---

## Ordre d'attaque restant

1. **F2** (L) — le seul vrai gain structurel restant (arène→stack généralisé),
   à mener sous la forme **bornée** du design (généraliser `owned_stack`, garder
   les deux fixpoints séparés), la fusion littérale étant refusée.
2. **F6** (bloqué codegen), **F8** (bloqué capture), **F7** (différé).
