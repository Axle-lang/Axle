# Contrat sema↔codegen — RTTI / TypeId à l'exécution

**Date:** 2026-07-13
**Lens:** CONTRAT du RTTI runtime (`x is T`, `x as T`). Comment sema calcule
le sous-typage (`assignability::is_subclass_of`) et comment codegen le
matérialise à l'exécution (load `__type_id`, comparaison à un *accept set*).
Angle : la relation de sous-typage lue à l'exécution est-elle **stampée par
sema** (CONV-001) ou **re-dérivée par codegen** ? `MAX_INHERITANCE_DEPTH`
est-il réellement partagé (CONV-007) ? Le `as` (downcast) est-il **vérifié**
au runtime ou fait-il confiance à une preuve statique ? Sentinelle
`TypeId(0)` (CONV-025) ?

---

## Résumé

**Constat central (corrige toute intuition de « table de parents runtime ») :
il n'y a AUCUNE table `parent_of[type_id]` émise ni chaîne walkée à
l'exécution.** La relation de sous-typage pour `is`/`as` est **entièrement
déroulée au codegen** : le check charge le tag `__type_id` (i32) et compare
contre un *accept set* de `TypeId` concrets, une disjonction
`(tag == c1) || (tag == c2) || …` (`expr/rtti.rs:48-82`). LLVM replie la
chaîne en switch/icmp sous `-O1+`.

Trois faits solides :

1. **`MAX_INHERITANCE_DEPTH` réellement partagé (CONV-007 ✅).** Une seule
   SSOT L1 (`axle_common/src/limits.rs:13`, `= 64`), lue par sema
   (`assignability/mod.rs:106`, re-export `:61`) **et** par codegen
   (`expr/rtti.rs:142`).
2. **Sentinelle `TypeId(0)` neutralisée (CONV-025 ✅).** Un `is`/`as` sur un
   type non-user est **rejeté** en sema plutôt que de retomber sur un id
   sentinelle (`type_ops.rs:290-309`, « rejected here rather than falling
   back to a sentinel id that would silently reference whichever type
   occupies slot 0 »). Le stamp runtime écrit toujours le tag du type le
   plus dérivé après ctor — `rtti::tag_for_name` du nom qualifié pour une
   classe normale, plus `ty.0` depuis que le tag doit survivre au passage
   d'une compilation à l'autre — (`rtti_tag.rs:133-150`, `alloc/heap.rs:201,309-319`,
   `concurrency/thunk.rs:275-283`) → aucun tag « 0 non initialisé ». Le stamp
   n'est pas *inconditionnel* : il est gaté sur `class_carries_tag`
   (`rtti_tag.rs:61-64,142-144`), donc omis exactement là où le layout omet
   le slot (voir D7).
3. **Placement du tag à source unique.** `rtti_tag.rs` détient seul l'offset —
   **trois** familles, pas deux : leading@0 pour classe normale, trailing pour
   throwable, et **aucun slot** pour une classe monomorphe (`rtti_tag.rs:5-23`).
   La décision « en-tête conservé ou non » a un lecteur unique,
   `read::class::keeps_rtti_header` (`read/class.rs:239-244`), qui sert à la
   fois le layout (`decl_types.rs:212-222`) et l'adressage (`rtti_tag.rs`), donc
   les deux ne peuvent pas diverger. `is` sur un receveur classe route par
   `tag_slot_ptr` (gère le trailing), `is`/dispatch sur receveur polymorphe lit
   offset 0, sûr par E0609 (throwable ne peut implémenter un trait).

**Mais** l'accept set des trois formes de `is` n'a **pas la même source**, ce
qui constitue le finding principal : `is Trait` **lit** `trait_impl_closure`
(sema-stampé, CONV-001 ✅) ; le catch d'exception **lit** `subclass_closure`
(sema-stampé, CONV-001 ✅) ; mais **`is Class` (classe normale) RE-WALKE** la
hiérarchie depuis l'index **codegen** `cg.indices.class_bases`
(`rtti.rs:119-151`) — une re-dérivation, faute d'un closure de descendants
stampé pour les classes normales (S3). Second finding : le **`as` (downcast)
est non vérifié au runtime** (S3, confiance totale en la preuve `is`
statique). Verdict **NEEDS WORK** (asymétrie CONV-001 à refermer).

---

## Matrice de couverture

| Forme | Accept set | Source | CONV-001 | Réf |
|---|---|---|---|---|
| `x is Trait` | clôture des implémenteurs concrets | **sema-stampé** `trait_impl_closure` | ✅ lit | `rtti.rs:108-110` ; `hir_analyses/trait_impl_closure.rs:40-50` |
| `catch(E)` (dispatch exception) | `{E} ∪ sous-classes(E)` | **sema-stampé** `subclass_closure` | ✅ lit | `program/mod.rs:222-225` ; `queries.rs:61-66` |
| `x is Class` (normale) | `{C} ∪ descendants(C)` | **codegen re-walk** `class_bases` | ⚠️ re-dérive | `rtti.rs:108-137` |
| `is_subclass_of` (statique, sema) | walk chaîne `base` bornée | `types[].base` (sema) | n/a | `assignability/mod.rs:80-129` |
| placement tag | leading@0 / trailing | `rtti_tag.rs` (unique) | ✅ | `rtti_tag.rs:35,57-95` |
| `MAX_INHERITANCE_DEPTH` | borne walk | `axle_common::limits:13` | ✅ partagé | sema `:106` / codegen `rtti.rs:142` |
| stamp tag | `tag_for_name` du type le plus dérivé | post-ctor, gaté sur `class_carries_tag` | ✅ | `rtti_tag.rs:133-150` |

---

## Findings

> **Revérifié le 14 septembre 2026.** F2 se réduit à sa moitié échantillon :
> la question ouverte — une réassignation entre le `is` et le `as` — est
> tranchée, le narrowing est clé sur `Local`/`Param` et `TypeScope::clear` le
> lâche à la réassignation (épinglé par
> `clear_reassign_drops_narrowing_across_frames`). Ce qui manque est le
> `compile_fail` qui l'exerce. Sur F1, le site d'atterrissage existe désormais :
> `ClassFacts::descendants` a la sémantique exacte du fix — et n'a ni écrivain
> ni lecteur.


### [S3] F1 — Asymétrie CONV-001 : `is Class` re-dérive le set de descendants, `is Trait` et le catch le lisent stampé

**Problème.** Trois formes de RTTI ont besoin d'un *accept set* dérivé de la
hiérarchie, mais deux le **lisent** d'une table sema-stampée et une le
**re-calcule** :
- `is Trait` → `cg.hir.trait_impl_closure(against)` (sema, `rtti.rs:110`) ;
- `catch(E)` → `subclass_closure[E]` (sema, `program/mod.rs:222-225`,
  `queries.rs:61-66`) ;
- `is Class` (classe normale) → `collect_descendants(cg, target)` qui **walke
  `cg.indices.class_bases`** (l'index **codegen**), `rtti.rs:119-137`.

La raison est structurelle : `subclass_closure` n'est peuplé **que pour les
classes `Exception`** (`hir_analyses/subclass_closure.rs:29`, filtre
`HirTypeDef::Exception`), donc il n'existe **aucun** closure de descendants
stampé pour les classes normales. Codegen n'a d'autre choix que de re-walker.

**Pourquoi.** CONV-001 : « codegen ne dérive aucun fait de la forme HIR ; le
fait est stampé par une analyse sema et lu ». Ici, le set de descendants
d'une classe normale — un fait de hiérarchie — est **re-dérivé côté codegen**
depuis un **second index** (`class_bases`) de la même relation que sema
connaît via `types[].base`. Deux index de la même relation qui doivent rester
cohérents ; la seule chose matériellement partagée est
`MAX_INHERITANCE_DEPTH`, pas la relation elle-même. Un jour où `class_bases`
(codegen) et `types[].base` (sema) divergeraient (construction distincte),
`is C` accepterait/rejetterait le mauvais set → miscompile silencieux du
prédicat. C'est exactement le canal que la lecture stampée ferme pour les
deux autres formes.

**Correction.** Stamper un `class_subclass_closure` en sema pour **toutes**
les classes (miroir de `subclass_closure` pour les exceptions et de
`trait_impl_closure` pour les traits), et faire lire `is Class` dessus —
supprimant la dernière re-dérivation et unifiant les trois sources d'accept
set sur des tables sema-stampées. À arbitrer par @architect (petit ajout
d'analyse, gain de cohérence CONV-001 net).

**Réf.** `crates/axle_codegen/src/hir_codegen/expr/rtti.rs:108-137` ;
`crates/axle_sema/src/hir_analyses/subclass_closure.rs:29` ;
`crates/axle_hir/src/program/mod.rs:222-225`.

### [S3] F2 — Le `as` (downcast utilisateur) est non vérifié au runtime : confiance totale en la preuve `is` statique

**Problème.** Un downcast `x as Derived` sur des classes apparentées n'émet
**aucune vérification de tag au runtime** : sema exige une preuve `is`
statique (`downcast_without_is_proof`, `type_ops.rs:98-100`) et, cette preuve
acquise, le `as` devient une **ré-interprétation** de pointeur (les pointeurs
opaques rendent le reinterpret gratuit). La sûreté repose entièrement sur la
**dataflow d'analyse de preuve `is`** de sema.

**Pourquoi.** Contrairement à `is` (qui, lui, teste le tag à l'exécution), le
`as` fait confiance à la garantie statique. Si l'analyse de preuve `is` était
**incomplète ou non-sound** (un chemin où la preuve est considérée valide
alors que le flot réel peut amener une autre classe concrète — ex. réassignation
entre le `is` et le `as`, aliasing, branche non couverte), le `as`
ré-interpréterait un pointeur d'une **mauvaise classe concrète** → confusion
de type (accès à des champs/vtable inexistants) → corruption. Le runtime n'a
aucun filet.

**Pourquoi (mitigation actuelle).** Le risque est confiné à la robustesse de
la preuve `is` de sema — un downcast non prouvé est rejeté à la compilation
(`type_ops.rs:98-103`, `downcast_without_is_proof` / `cast_unrelated_classes`),
donc l'exposition dépend de la solidité de ce dataflow, pas d'un défaut de
codegen. C'est un contrat « statiquement sûr » assumé, pas un bug actif.

**Correction.** À confirmer : quelle est la portée/robustesse de l'analyse de
preuve `is` face à une réassignation entre le `is` et le `as`, ou à un `is`
sur un alias ? Si la robustesse n'est pas verrouillée par des samples
compile_fail (downcast « prouvé » mais invalidé par réassignation), en
ajouter. Option défensive (coût runtime) : émettre, sous un mode debug, un
check de tag au `as` qui abort sur mismatch (miroir du bras default du trait
dispatch).

**Réf.** `crates/axle_sema/src/hir_builder/expr/coerce/type_ops.rs:98-103,232-264`.

### [S4] F3 — Borne `reaches()` : consistance dépendante de la garantie sema « profondeur ≤ 64 »

**Problème.** `reaches()` (`rtti.rs:139-151`) et `is_subclass_of`
(`assignability/mod.rs:105-128`) bornent tous deux leur walk à
`MAX_INHERITANCE_DEPTH` (64). Une classe légitimement liée à `target` mais
au-delà de la profondeur 64 serait **exclue** de l'accept set → `is` rendrait
faussement `false`.

**Pourquoi.** Non atteignable : le check d'héritage de sema
(`inheritance_check.rs`) rejette une profondeur > 64, donc aucune hiérarchie
valide n'excède la borne. La consistance `is`/`is_subclass_of` tient donc par
la **même** borne partagée (CONV-007) appliquée à la **même** limite en
amont. Point vérifié sain, noté pour complétude — la correction repose sur le
couplage « borne du walk == limite rejetée par le check d'héritage ».

**Correction.** Aucune. Le partage de `MAX_INHERITANCE_DEPTH` entre le check
d'héritage, `is_subclass_of` et le walk RTTI est précisément ce qui rend la
troncature inoffensive.

**Réf.** `crates/axle_codegen/src/hir_codegen/expr/rtti.rs:139-151` ;
`crates/axle_sema/src/assignability/mod.rs:105-128` ;
`crates/axle_common/src/limits.rs:13`.

---

## Canaux de drift

| # | Relation | Source sema | Source codegen | Risque si divergence | Statut |
|---|---|---|---|---|---|
| D1 | descendants(`C`) pour `is Class` | `types[].base` (mais **pas** de closure stampé pour classes normales) | re-walk `cg.indices.class_bases` (`rtti.rs:121,144`) | accept set faux → `is` miscompile | **re-dérivation** (F1) — à stamper |
| D2 | implémenteurs de trait pour `is Trait` | `trait_impl_closure` stampé | lit (`rtti.rs:110`) | — | **Sain** ✅ (CONV-001) |
| D3 | sous-classes d'exception pour `catch` | `subclass_closure` stampé | lit (`queries.rs:61-66`) | — | **Sain** ✅ (CONV-001) |
| D4 | offset du tag (leading@0 vs trailing) | `class_is_throwable` stampé | `rtti_tag.rs` (unique) | tag lu au mauvais offset | **Sain** ✅ (propriétaire unique + E0609) |
| D5 | validité du downcast `as` | preuve `is` (dataflow) | reinterpret non vérifié | confusion de type si preuve non-sound | **confiance statique** (F2) |
| D6 | borne walk | `MAX_INHERITANCE_DEPTH` (limits) | même const | classe > 64 exclue | **Sain** ✅ (borne partagée + check héritage) |
| D7 | en-tête `__type_id` présent ou absent | `hir_analyses::rtti_layout` (`rtti_layout.rs:56-100`) → `ClassFacts::rtti` / `HirProgram::tagless_classes` | `read::class::keeps_rtti_header` (`read/class.rs:239-244`), consommé par `decl_types.rs:212-222`, `rtti_tag.rs:80-86,106-113` et le stamp `:142-144` | tag lu à l'offset 0 d'une classe sans tag = champ 0 relu comme type id | **Sain** ✅ — ensemble **négatif** (défaut : toute classe garde son en-tête), un seul lecteur, une seule source ; les receveurs de `is`, les implémenteurs de trait, toute classe avec base ou sous-classe et les throwables sont forcés à le garder (`rtti_layout.rs:73-77,110-146`) |

Le canal **D1** est le seul en re-dérivation (les deux formes sœurs D2/D3
sont stampées) ; **D5** est le seul où un défaut d'analyse **amont** (preuve
`is`) se traduirait en corruption runtime sans filet.

---

## Synthèse priorisée

| Prio | ID | Sév. | Sujet | Action |
|---|---|---|---|---|
| 1 | F1 / D1 | S3 | `is Class` re-walke `class_bases` alors que `is Trait`/`catch` lisent un closure stampé | Stamper un `class_subclass_closure` en sema, le faire lire par `is Class` (referme la dernière re-dérivation) |
| 2 | F2 / D5 | S3 | `as` downcast non vérifié au runtime, confiance totale en la preuve `is` | Verrouiller la robustesse de la preuve `is` par samples compile_fail ; option debug-check de tag au `as` |
| 3 | F3 / D6 | S4 | Consistance `reaches()` dépendante de « profondeur ≤ 64 » | Aucune (couplage borne walk ↔ limite héritage, sain) |

**Points sains confirmés :** `MAX_INHERITANCE_DEPTH` réellement partagé
(CONV-007) ; `TypeId(0)` neutralisé — `is`/`as` non-user rejeté en sema,
stamp post-ctor gaté sur le même fait que le layout (CONV-025) ; placement du
tag à propriétaire unique (`rtti_tag.rs`) gérant le trailing throwable **et**
l'absence d'en-tête sur une classe monomorphe ; `is Trait` et le catch
d'exception lisant des closures **stampés** (CONV-001) ; accept set déroulé
statiquement (pas de table de parents runtime) et trié pour reproductibilité.

**Verdict : NEEDS WORK** — le RTTI est sûr et bien gouverné sur la mémoire
(tag, sentinelle, offset), mais l'accept set de `is Class` reste une
re-dérivation codegen (F1) là où ses deux formes sœurs sont déjà stampées :
refermer cette asymétrie unifierait le contrat CONV-001 du RTTI.
