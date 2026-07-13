# Perf HIR — Promotion de tier d'allocation

**Lens:** perf
**Périmètre:** `hir_passes/escape/{collector, promoter, arena/}`,
`hir_analyses/alloc_routing/`, `hir_shared/ownership_facts.rs`

> Une promotion fausse = use-after-free / use-after-reset. Chaque finding
> cite la garde de soundness qu'il ne faut **pas** retirer.

---

## Structure

La résolution d'ownership de callee vit dans
`hir_shared/ownership_facts.rs` (`OwnershipFacts`) : lire
`OwnershipFacts::resolve` / `retains_arg` / `retains_arg_async`.

---

## État par finding

| # | Finding | État |
|---|---|---|
| F2 | Asymétrie collecteur stack ↔ walker arène | **OUVERT, L** |
| F4 | Branches de conditionnel toujours escaping | **CONSERVATEUR VOULU** |
| F5 | `MallocArray` jamais arène-promu | **REFUSÉ** — pas de tier array-arène en codegen |
| F6 | `ArrayRepeat` fill non byte-réplicable | **BLOQUÉ** — dépendance codegen |
| F7 | Builtins retiennent tout | **DIFFÉRÉ** — hors périmètre (`OwnershipFacts`) |
| F8 | La passe arène saute les lambdas | **BLOQUÉ** — analyse de capture absente |
| F9 | `SharedAlloc` → owned | **REFUSÉ** — risque UAF |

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
(`frame_util.rs`) ; conteneur d'origine inconnue ⇒ escaping ;
`EnumCtor` / `ShareOwned` / `Spawn` toujours escaping.

## F4 — conservateur voulu, pas un manque

Le classifieur unique `for_each_branch` marque **inconditionnellement**
escaping toutes les branches d'un conditionnel-valeur. Ce n'est **pas** à
assouplir : l'`OriginMap` ne peut pas représenter une liaison à deux origines,
donc un « à moitié arénifié » exposerait un use-after-return. Sur-approximation
obligatoire — si *l'une* des branches ou le résultat échappe, **toutes**
restent heap. Le marquage inconditionnel actuel **est** la garde anti
use-after-return ; il reste en place volontairement.

---

## Refusés

**F5 — ne PAS stamper `ArenaBump` sur un `MallocArray`.** Le codegen n'a **pas**
de tier array-arène : `aggregates/array/repeat.rs` hard-error sur
`HirAllocStrategy::ArenaBump`, verrouillé par test. Router un `MallocArray` vers
l'arène côté sema produirait un miscompile et violerait « sema décide, codegen
transcrit ». `decide_malloc_array` route donc `LibcMalloc` / `HugeAlloc` — jamais
arène. Fermé tant qu'un tier array-arène n'existe pas côté codegen.

**F9 — ne PAS implémenter.** L'escape est explicitement function-local.
Downgrader un `shared` sur une vue locale casserait le refcount dès qu'un
alias hors-vue existe (double-free / UAF). Classé non recommandé.

## Bloqués / différés

**F6.** La voie stack n'émet qu'un `@llvm.memset` ; sema ne peut stamper
`StackAlloca` sur un fill non byte-réplicable que si le lowering array sait
remplir autrement. La garde `byte_replicable_fill_byte` (`strategy.rs`) est
précisément là pour que sema et codegen s'accordent. **Dépendance codegen dure.**

**F7 — différé, hors périmètre.** La rétention des builtins vit dans
`hir_shared::ownership_facts::OwnershipFacts`, hors du périmètre alloc-routing.
Affaiblir une retention-fact est un risque UAF ; le gain est marginal. Laissé
en l'état.

**F8.** La capture de lambda est opaque ; toute valeur potentiellement
capturée doit rester heap. Exige une vraie analyse de capture.

---

## Garde-fous — présents

`is_heap_owned_object` ; `promoter.rs` skip stdlib-handle ;
`arena/promote.rs` skip classes à dtor ; skip `is_async` / `carried_body` ;
`ShareOwned` / `EnumCtor` / `spawn` escaping ; fixpoint `seal` /
`seal_reassigns` ; `byte_replicable_fill_byte` ;
`arg_to_async_borrowed_param_stays_heap`. La table `ctor_ownership` +
`ctor_retains_arg` (`ownership_facts.rs`) alimentent `place_ctor_arg`
(`arena/escape.rs`) : `mark_frame` seulement si le paramètre du constructeur est
`own`, sinon l'argument est rattaché à son conteneur.

---

## Ordre d'attaque restant

1. **F2** (L) — le seul vrai gain structurel restant (arène→stack généralisé),
   à mener avec le fixpoint held-by-container donné au collecteur stack.
2. **F6** (bloqué codegen), **F8** (bloqué capture), **F7** (différé).
