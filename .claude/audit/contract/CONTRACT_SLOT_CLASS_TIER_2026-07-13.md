# Contrat sema↔codegen — Classe de slot / tier mémoire

**Date:** 2026-07-13
**Lens:** CONTRACT de la classe de slot / tier mémoire (stack/heap/arena/shared)
côté `HirLocal`, lu par codegen alloc. **Angle : complétude du stamp** — chaque
liaison qui atteint codegen porte-t-elle un tier résolu, ou codegen peut-il voir
un défaut/non-résolu et mal-allouer ? Distinct de la fiche sprint-11
`CONTRACT_ALLOC_TIER` (qui traitait le dispatch de routage par variant d'expr).
CONSOLIDATION — aucune édition.

---

## Résumé

L'angle « complétude » révèle d'abord que **la prémisse est architecturalement
inversée** : il n'existe **aucun champ `tier` sur `HirLocal`**. La décision
stack/heap/arena/shared vit à l'**expression d'allocation** (le variant
`HirExprKind::StackAlloc / ArenaAlloc / HeapAlloc / SharedAlloc`, +
`HirAllocStrategy` en sous-champ) et, secondairement, sur le **type**
(`HeapOwned → Heap`, `HeapShared → Shared`, `ArenaRef → Arena` ;
`tier.rs:150-154`). `HirLocal` ne porte qu'un `slot_class` (`Direct`/`Alloca`,
`binding.rs:238`) — un **axe orthogonal** (registre SSA vs alloca d'entrée), pas
le tier. Le mode d'échec redouté par la lens (« un local atteint codegen avec un
tier non-résolu → mal-alloué ») n'a donc pas la forme supposée.

La complétude est **sûre-par-défaut** : le tier non-résolu par défaut est
**Heap / `LibcMalloc`** (`alloc_strategy.rs:63-69`), toujours correct (jamais un
use-after-free), seulement plus lent. La promotion (`escape/promoter.rs`) ne fait
que **descendre** `HeapAlloc → StackAlloc` pour le sous-ensemble prouvé
non-échappant ; elle ne remonte jamais. `slot_class` défaut = `Alloca`
(conservateur). Un local que l'analyse n'a jamais touché s'alloue sur le tas —
correct.

Le **seul vrai risque** (S2, contenu aujourd'hui) est une **divergence
kind-vs-type délibérée** sur les locals stack-promus : le promoteur garde le type
`HeapOwned` tout en réécrivant l'expression en `StackAlloc`
(`promoter.rs:80-82`). Donc `alloc_tier(expr) = Stack` **contredit**
`type_tier(type) = Heap` par conception. Tout consommateur qui re-dériverait le
tier depuis `HirType::type_tier()` au lieu du variant d'expr mal-classerait un
stack-promu en heap → `free()` errant sur une alloca (UB). Codegen et
`drop_insertion` lisent aujourd'hui le variant d'expr (sûr), mais c'est le fait
à épingler.

---

## Matrice de couverture

| Axe / stamp | Où il vit | Producteur (sema) | Consommateur codegen | Défaut sûr ? |
|---|---|---|---|---|
| **Tier** (Stack/Arena/Heap/Shared) | variant d'expr `*Alloc` + `HirAllocation.strategy` | `escape::promote_stack/arena_allocations` (`escape/mod.rs:93,142`) ; `alloc_routing::run` (`alloc_routing/mod.rs:31`) stampe la strategy | dispatcher par kind (`expr/dispatcher.rs:104-107`) ; `tier_resolver::resolve_tier` (`alloc/tier_resolver.rs:61`) | ✅ défaut `HeapAlloc`/`LibcMalloc` (jamais UAF) |
| **Tier** (secondaire) | `HirType::{HeapOwned,HeapShared,ArenaRef}` | builder / ownership | `type_tier()` (`tier.rs:150-154`) | ⚠️ **pas** autoritatif après stack-promotion (F1) |
| `slot_class` (`Direct`/`Alloca`) | `HirLocal.slot_class` / `HirParameter.slot_class` | `hir_passes::slot_class::run` (`slot_class/mod.rs:43-50`) | `stmt/var_decl.rs:38-45` ; `functions/bind_params.rs:47` | ✅ défaut `Alloca` (forme correcte) |
| `HirAllocStrategy` (calloc/malloc/huge/…) | `HirAllocation.strategy` | `alloc_routing` (post-cond : tout site a une strategy non-défaut, `mod.rs:11-12`) | `tier_resolver.rs:61` (symbole alloc/free) | ✅ défaut `LibcMalloc` |

**Il n'y a pas de tier à mirrorer dans `EmitState`** (CONV-004 sans objet), car
il n'y a pas de champ tier per-local. `ctx/local_index.rs` / `ctx/emit_state.rs`
indexent les stamps sema (`slot_class`, `owns_ffi_string`, …), sans les dupliquer.

---

## Findings

> **Revérifié le 14 septembre 2026.** F1/D1 se réduit à son résidu : la
> divergence kind-vs-type sur une allocation promue en pile est intacte et
> voulue, mais la clause « non documentée, non épinglée » est morte —
> `HirType::type_tier` porte une section « What this cannot answer » qui énonce
> la règle dans les termes de la fiche (« A caller deciding **what to emit** must
> therefore read the node, never this »), et le seul lecteur hors tests est le
> hover du LSP, exactement l'exemption « décrire, pas décider » qu'elle carve.
> Reste qu'aucun mécanisme n'empêche une re-dérivation future.


### F1 — Divergence kind-vs-type sur les stack-promus : le type n'est PAS une source de tier autoritative (S2, contenu)
`escape/promoter.rs:80-82` réécrit `HeapAlloc → StackAlloc` **en gardant le type
`HeapOwned`** (« Type annotation is intentionally kept as HeapOwned: codegen
dispatches on kind, not ty »). Résultat : pour un local stack-promu,
`alloc_tier()` (expr) = `Stack` mais `type_tier()` (type) = `Heap` — les deux
sources divergent **par conception**. Aujourd'hui c'est contenu :
- codegen dispatche sur le **kind** (`expr/dispatcher.rs:104-107`) ;
- la voie free lit aussi le kind (`alloc_routing/strategy.rs` classe
  `init.kind` ; `buffer_drop`/`tier_resolver` refuse les tiers storage-only avec
  `internal_err`, `tier_resolver.rs:90-94`) ;
- `drop_insertion` lit le kind.

Mais tout futur site (nouvelle passe, nouveau lowerer) qui re-dériverait le tier
via `HirType::type_tier()` mal-classerait un stack-promu en heap → émettrait un
`free()`/dtor sur une alloca de frame → **UB** (double-libération / corruption
de pile). C'est le canal CONV-001 le plus vif du domaine : *le type d'un local
n'est pas une source de tier valide après promotion — seul le variant d'expr
l'est*. À épingler et à protéger (idéalement un helper unique `tier_of(alloc_expr)`
sans surcharge `type_tier` accessible sur ce chemin).

### F2 — Complétude sûre-par-défaut : le non-résolu est Heap, pas Stack (info, rassurant)
`HirAllocStrategy::default() = LibcMalloc` (`alloc_strategy.rs:63-69`, « the most
conservative strategy — always correct, not always fastest ») et le builder émet
`HeapAlloc` par défaut. La promotion ne **descend** que ce qu'elle prouve
non-échappant (`promoter.rs:71-73` `is_promotable`) ; elle ne remonte jamais.
`escape_promote` est un toggle de schedule à défaut `true`
(`pipeline.rs:23,101`, testé `:241`), planifié en phase pre-check bien avant
codegen. Même désactivé, le défaut Heap tient. Donc un local que l'analyse rate
sur-alloue (heap) au lieu de mal-allouer (stack échappant) — **l'inverse** du
risque UAF de la lens. La complétude n'est pas un trou de sûreté ici.

### F3 — `slot_class` : complétude et défaut Alloca (info)
`slot_class::run` (`slot_class/mod.rs:43-50`) visite **toutes** les fns et
lambdas et ne fait que **descendre** `Alloca → Direct` pour les liaisons non
mutées / non address-taken **et** SSA-compatibles (`apply_locals:85`
`!l.ty.fits_in_ssa_value() ⇒ Alloca`). Le défaut `Alloca` (`binding.rs:29`) est
la forme correcte. Côté codegen, `var_decl.rs:38-40` retombe sur `Alloca` pour
un local absent de la table (« match-arm binders never go through var_decl ») —
sûr. Un local minté tardivement (`LocalMinter::fresh`, `hir_passes/mod.rs:110`,
`drop_insertion`, `refcount_balance`, `auto_vectorize`) naît `..Default::default()`
⇒ `slot_class: Alloca`, et son tier suit l'expression d'init (parcourue par
`alloc_routing` sur tout le corps). Pas de local orphelin de tier.

### F4 — Codegen force `Alloca` sur les locals owned-`AxleString` : lecture de deux stamps, pas re-dérivation (S4)
`var_decl.rs:42-45` : `if matches!(slot_class, Direct) && !owns_ffi_string { … Direct … }`
— codegen **surcharge** un `Direct` stampé par sema en `Alloca` quand
`owns_ffi_string` (autre stamp sema) est vrai, car la voie de free d'exit a besoin
d'un pointeur stable. C'est une **combinaison de deux faits sema** (`slot_class`
+ `owns_ffi_string`), pas une re-dérivation de forme HIR — donc conforme
CONV-001 en esprit. Note de vigilance : la règle « owned-string ⇒ Alloca » est
codée côté codegen ; si sema gagnait un jour la garantie que `slot_class == Alloca`
pour tout `owns_ffi_string`, cette surcharge deviendrait morte (à consolider
alors en une seule décision sema).

### F5 — Pas de panic ; refus typé des tiers storage-only (info)
Aucun `panic!`/`unwrap`/`unreachable!`/`TypeId::new(0)` dans
`crates/axle_codegen/src/hir_codegen/alloc/` (grep clean). `tier_resolver.rs:90-94`
refuse `StackAlloca | ArenaBump | StdlibFfiHandle` (tiers sans paire de symboles
runtime) via `internal_err(msg::TIER_RESOLVER_NON_HEAP_STRATEGY)` plutôt qu'un
collapse silencieux vers libc. CONV-023 OK.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D1 | `alloc_tier(expr)` ↔ `type_tier(type)` sur stack-promus | promoteur garde `HeapOwned` mais réécrit l'expr en `StackAlloc` (`promoter.rs:80-82`) | S2 (contenu) | tous les lecteurs actuels (codegen, free, drop_insertion) lisent le **kind** ; le type n'est jamais consulté pour le tier sur ce chemin |
| D2 | défaut Heap/LibcMalloc ↔ passe escape non exécutée | promotion ne descend que le prouvé-non-échappant | (sûr) | défaut = Heap (over-alloc), jamais Stack échappant |
| D3 | `slot_class` sema ↔ surcharge codegen owned-string | codegen force `Alloca` en combinant 2 stamps sema | S4 | lecture de stamps, pas re-dérivation ; règle isolée à `var_decl.rs:45` |

---

## Synthèse

- **S1 :** aucun. Le non-résolu par défaut est Heap (sûr) ; codegen dispatche sur
  le variant d'expr et refuse typé les tiers non-heap au resolver.
- **S2 :** **F1/D1** — divergence kind-vs-type **délibérée** sur les
  stack-promus : le type `HeapOwned` n'est pas une source de tier valide après
  promotion. Contenu aujourd'hui (tous les lecteurs lisent le kind), mais toute
  re-dérivation future via `type_tier()` sur ce chemin serait une miscompile
  (free sur alloca). C'est le fait à protéger.
- **S4 :** **F4/D3** surcharge codegen owned-string (combinaison de stamps,
  conforme mais à consolider un jour côté sema).

**Verdict :** contrat **respecté**, et la complétude est un **non-problème** dans
le sens redouté : il n'y a pas de champ tier per-local à laisser non-résolu, et
le défaut d'allocation est Heap (sûr). L'unique dette structurelle est la
divergence intentionnelle kind-vs-type (F1) : à documenter en gras — *dispatcher
sur le variant d'expression d'allocation, jamais sur `HirType::type_tier()`, pour
tout choix de tier post-promotion*.

**Confiance :** haute — enum `Tier`/`HirAllocStrategy`, absence de champ tier sur
`HirLocal`, passes `escape`/`alloc_routing`/`slot_class`, et lecteurs codegen
(dispatcher, `tier_resolver`, `var_decl`, `bind_params`) tous tracés sur le code.
