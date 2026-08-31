# Codegen bugs — try/catch imbriqués

**Date:** 2026-07-13

**Lens:** Comportement de l'émission `try { } catch { } finally { }`
**sous imbrication** : allocation du `TryCatchLayout`, empilement des
try-scopes / finally-stack, propagation inter-niveaux, exécution des
`finally` sur chaque arête, et nettoyage des locaux possédés du corps
`try` quand l'exception est attrapée par un niveau **externe**. Lecture :
`hir_codegen/exceptions/{try_catch,try_layout,dispatch,unwind,throw,
post_call_check}.rs`. Consolidation seule. `file:line` réels ; hypothèses
non tranchées **(à confirmer)**.

Sprint-11 (`CODEGEN_EXCEPTIONS`) a couvert F-01 (fuite des locaux `try` sur
l'arête attrapée), F-02 (reset d'arène avant re-stash → UAF), F-03/F-04/
F-05. On ne les ré-instruit pas : on précise le **locus codegen exact** du
plus grave dans le cas imbriqué, et on ajoute les points propres à la
nidification.

---

## Résumé

L'ossature imbriquée est **structurellement correcte** : chaque site de
`try` alloue son propre `value_slot`/`class_slot` en bloc d'entrée
(try_layout.rs:57-60) et son propre `rethrow_bb` (try_layout.rs:67), donc
les niveaux ne s'aliassent pas. La `finally_stack` est poussée avant le
corps et **dépilée avant** l'émission inline du `finally` (try_catch.rs:
28-44), ce qui empêche un `throw`/`return` dans le `finally` de ré-entrer
dans son propre construct. Une trace manuelle d'un `try` externe englobant
un `try` interne sans catch confirme que le `finally` interne s'exécute
une fois (via `emit_rethrow_tail`, dispatch.rs:145-150), puis l'exception
remonte au dispatch externe et le `finally` externe court après le handler
— **une seule exécution de chaque finally, capture correcte**.

Le trou réel est le même que sprint-11 F-01/F-03, mais on peut en **nommer
le locus** : sur l'arête « exception attrapée par un niveau », le chemin
try-scope (`post_call_check.rs:99-113`) émet les
`finally` et les *cleanups* (`synchronized`/`defer`) mais **jamais** les
reclaims des locaux possédés (`emit_call_site_unwind_cleanups`), lesquels
ne courent que sur le chemin de propagation sans try (post_call_check.rs:
130). Sous imbrication, la fuite se répète à chaque niveau qui attrape.

Comptes : **0 S1**, **1 S2 (precise F-01)**, **2 S3**, **1 S4**.

---

## Findings

### [S2 — précise F-01] post_call_check.rs:99-113 vs 130 — les locaux possédés du corps `try` ne sont PAS libérés sur l'arête attrapée
`emit_post_call_unwind_check` distingue deux branches sur hit d'exception :

- **avec try-scope** (lignes 99-113) : `emit_finallies_above_depth` +
  `emit_cleanups_above_depth(scope.cleanup_depth)` + `store_and_branch`
  vers le dispatch. Aucun appel à `emit_call_site_unwind_cleanups`.
- **sans try-scope** (lignes 114-139) : `emit_finallies_above_depth(0)`
  **puis** `emit_call_site_unwind_cleanups(cg, unwind_cleanups)` (ligne
  130) — les reclaims des locaux possédés vivants au site d'appel — puis
  `emit_unwind_propagation`.

Autrement dit : les `Drop*` stampés pour les locaux possédés d'un corps
`try` ne sont émis **que** quand l'exception quitte la frame. Dès qu'un
`catch` (au même niveau ou à un niveau **externe**) l'intercepte, on route
vers le dispatch sans rejouer ces reclaims → **fuite** de tout local
possédé alloué dans le corps `try` avant l'appel qui lève. Le `throw`
direct in-scope, lui, est couvert autrement : sema stampe le drop comme
statement HIR juste avant le `throw` (`free_array(local#1); throw new
Boom(...)`), donc l'absence de rejeu dans `throw.rs:41-70` ne fuit pas.

Sous **imbrication**, c'est cumulatif : un `throw` interne attrapé par le
`catch` externe traverse le dispatch interne (rethrow_tail →
`rethrow_exception` → `store_and_branch` externe) sans jamais rejouer les
reclaims du corps interne **ni** ceux de la portion du corps externe déjà
exécutée. Chaque niveau attrapé ajoute sa propre fuite.

Sûr contre le double-free (l'arête attrapée ne repasse jamais par le
chemin normal des mêmes locaux), donc **fuite, pas corruption**.
`drop_insertion` ne relève pas ces `dec` au point de merge du `catch` : le
contrat du champ le dit lui-même (`call_effect.rs:105-113` — « when the
callee throws and the exception leaves the frame **with no enclosing
try-scope** »). Un `Guard` à `drop()` compteur déclaré dans le corps `try`
et laissé par un appel qui lève sort du `catch` avec son compteur à 0 ; le
même programme sans throw le laisse à 1. Sous imbrication (`try` externe,
`try` interne, un `Guard` dans chacun), les deux compteurs restent à 0.

**FIX** (aligné sur la reco sprint-11) : stamper en sema la liste des
`dec` internes au try et la rejouer sur l'arête in-try du dispatch (et sur
le `throw` in-scope), OU faire courir `emit_call_site_unwind_cleanups`
aussi sur la branche try-scope avant `store_and_branch`.

### [S3] try_catch.rs:28-52 — `finally_stack` dépilée avant `emit_rethrow_tail`, correct mais couplage à 3 sites
Le `finally` est poussé (try_catch.rs:29), les handlers sont émis avec la
frame active (ligne 36), puis **dépilé** (ligne 39) *avant*
`emit_rethrow_tail` (ligne 44) qui ré-émet le corps `finally` inline. La
complétion normale le ré-émet une **troisième** fois (lignes 48-52). Le
corps `finally` est donc lowered à trois emplacements distincts (rethrow
tail, bloc `finally_bb` normal, et inline sur chaque sortie abrupte via
`emit_finallies_above_depth`). Correct mais fragile : toute évolution de
l'ordre push/pop doit rester cohérente sur les trois. Un `finally` non
trivial est ré-généré N fois — coût de code, et surtout N chances de
diverger si un site oublie le dépilement.

**FIX** : centraliser « émettre le corps finally » derrière un seul helper
qui garantit l'invariant pop-avant-emit, plutôt que trois call-sites
`lower_block(fb)`.

### [S3] dispatch.rs:82,86 — `TypeId::new(expected_id)` reconstruit depuis un id déballé
`emit_dispatch_chain` fait `read::class::catch_accepts(cg, TypeId::new(expected_id))`
(ligne 86) où `expected_id = ty.peel_class_id().map(|t| t.0)` (ligne 82). L'id vient
d'un vrai type de classe (jamais le sentinelle 0), donc pas de violation
CONV-025 en pratique, mais c'est une reconstruction d'un newtype à partir
de son `.0` déballé au lieu de propager le `TypeId` d'origine. Sous
imbrication de multi-catch (`X | Y`) la boucle réunit les sous-classes de
chaque membre (lignes 72-100) — logique correcte ; le nit est le
déballage/reconstruction du newtype.

**FIX** : propager `ty.peel_class_id()` (le `TypeId`) directement dans
`catch_accepts` sans passer par `.0` puis `TypeId::new`.

### [S4] try_layout.rs:26-32 — le commentaire sur l'unicité des labels vise le mauvais mécanisme
Le doc de `rethrow_bb` (lignes 26-32) justifie l'allocation par-site par
« sharing the `LL_TRY_RETHROW` literal across nested try-catches would let
LLVM auto-rename the collisions and break the per-block CSE identity
assumed by the cache subsystems ». Or les caches GEP/cast clés sur des
`as_value_ref()` d'SSA (cf. gep.rs:169, gep.rs:304-305), **pas** sur des
noms de bloc : l'auto-rename LLVM des labels de bloc (`try.rethrow`,
`try.rethrow1`, …) est inoffensif pour la CSE. Les labels
`LL_TRY_DISPATCH`/`LL_TRY_EXIT`/
`LL_TRY_VALUE`/`LL_TRY_CLASS` (try_layout.rs:58-62) sont d'ailleurs eux
aussi réutilisés tels quels à chaque site imbriqué et auto-renommés sans
conséquence. Le commentaire décrit un risque qui n'existe pas ; l'allocation
par-site reste néanmoins la bonne pratique (un bloc = un site).

**FIX** : corriger le commentaire (l'unicité par-site est une hygiène de
CFG, pas une contrainte de CSE).

---

## Canaux de drift

- **Reclaims possédés ⟷ chemin d'unwind** : la liste
  `call_site_unwind_cleanups` (stampée par `drop_insertion`, lue via
  `CallEffect::unwind_cleanups()`, call_effect.rs:144) n'est consommée
  que sur une des deux branches. Toute nouvelle sortie d'exception doit
  décider explicitement si elle rejoue ces reclaims — sinon fuite (arête
  attrapée) ou double-free (si un jour jouée deux fois). Trois sites
  décident aujourd'hui (throw in-scope, poll in-scope, propagation) et
  seuls les chemins « sans try » les jouent.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix |
|---|-----|------|----------|-----|
| S2-001 | 🟠 | post_call_check.rs:99-113 vs 130 | reclaims des locaux `try` non joués sur l'arête attrapée (cumulatif sous imbrication) | rejouer `emit_call_site_unwind_cleanups` sur la branche try-scope, ou stamp sema des `dec` in-try |
| S3-001 | 🟡 | try_catch.rs:28-52 ; dispatch.rs:146-152 | corps `finally` lowered à 3 sites, invariant pop-avant-emit dispersé | helper unique d'émission finally |
| S3-002 | 🟡 | dispatch.rs:82,86 | `TypeId::new(expected_id)` reconstruit depuis `.0` | propager le `TypeId` |
| S4-001 | 🔵 | try_layout.rs:26-32 | commentaire pointe la CSE au lieu de l'hygiène CFG | corriger le commentaire |

**Verdict de la passe : NEEDS WORK.** L'imbrication elle-même est saine
(slots/blocs par-site, une exécution de finally par arête, capture
correcte du niveau externe). Le seul risque mémoire reste le F-01 de
sprint-11, dont on nomme ici le locus exact (`post_call_check.rs:99-113` vs
`:130`) et dont l'imbrication amplifie l'effet — une **fuite** par niveau
attrapé, pas une corruption. Prioriser le stamp sema des `dec` internes
au `try`.
