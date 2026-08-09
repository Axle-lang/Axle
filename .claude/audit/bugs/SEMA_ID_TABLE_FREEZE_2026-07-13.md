# Sema bugs — Contrat write-once des tables d'id (CONV-027, côté sema)

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur le contrat write-once des tables d'id côté sema
(CONV-027) : `IdTable` (name → id) figée par `freeze()`, les vecteurs
`program.{types,functions,globals}` adressés par `TypeId.0` / `FunctionId.0`,
le double compteur de node-ids synchronisé au freeze, et le `LocalMinter`
(`next_local_id`) — dont la sprint-11 a noté un miscompile (induction `for-of`
sans `HirLocal`, dc4969f0). On traque : push post-freeze, adressage par index
dans un vecteur à trous, collision d'ids fraîchement mintés. Fichiers :
`hir_builder/tables.rs`, `passes/preregister_ids.rs`,
`pipeline/orchestrate.rs`, `function/builder.rs`,
`axle_codegen/.../ctx/local_index.rs`.

---

> **Fermé depuis (vérifié 2026-08-09)** : le S2 — deux compteurs de node-ids
> synchronisés au seul `freeze()` — n'existe plus. `LowerCtx` utilise le
> `NodeIdAllocator` partagé et implémente `NodeBuilder` ; le compteur `u32` parallèle
> a été supprimé, les deux moitiés de sema mintent depuis un seul mécanisme.


## Résumé

Le rempart est réel : `IdTable::insert_*` trippe un `assert!` (release **et**
debug) post-freeze (tables.rs:154-161), avec 6 tests `should_panic`. Le côté
lecture des locals est **défensif** : `current_local` renvoie `None` sur un
id hors-plage (local_index.rs:41-45), donc l'id d'induction `for-of` qui
n'entre jamais dans `f.locals` (builder.rs:415-417) ne provoque plus
d'aliasing — le miscompile dc4969f0 est neutralisé côté codegen.

**Mais le contrat write-once est asymétrique.** Seule l'`IdTable` (les maps
name → id) est gelée par `assert!`. Les **vecteurs** `program.types` /
`program.functions` / `program.globals` — ceux qu'on adresse par `TypeId.0` /
`FunctionId.0` — n'ont **aucune** garde de freeze : des passes post-freeze y
poussent (dtors synthétisés, instances génériques). Les push étant des
*append* (aucun id existant ne bouge), c'est sain — mais la garantie « any
post-freeze write panics by construction » que CONV-027 proclame n'est vraie
que pour l'`IdTable` et le `ModuleCg` codegen, **pas** pour les vecteurs sema.
Rien n'empêche structurellement un push à index calculé de corrompre.

**Verdict :** pas de crash actif ; une asymétrie de contrat (S3), un
double-compteur de node-ids à un seul point de synchro (S2-latent), et un
invariant load-bearing non défendu sur le minting de locals frais (S3).

---

## Findings

### [S3] Contrat write-once asymétrique : vecteurs `program.*` non gelés

**Problème.** CONV-027 affirme « any post-freeze write panics by
construction ». C'est vrai pour `IdTable::insert_*` (assert!, tables.rs:154)
et pour `ModuleCg::declare_function` côté codegen. Ce n'est **pas** vrai pour
`HirProgram::push_type` / `push_function` / `push_global` : ils n'ont
**aucune** garde de freeze et sont sciemment appelés post-freeze
(`synthesize_destructors`, orchestrate.rs:172 et :240-249 : « Runs after
`freeze` — the appended functions take fresh `FunctionId`s »).

Les *append* sont sains (aucun index observé ne se décale). Mais la promesse
structurelle est illusoire : un futur push à **index calculé** (au lieu d'un
append), ou une passe qui aurait mis en cache `functions.len()` avant les
dtors puis itère jusqu'à cette borne, corromprait / raterait des ids sans
qu'aucun `assert!` ne parle. La seule protection est la discipline
« append-only », non matérialisée.

**Correction.** Soit exposer un `program.freeze_tables()` posant un flag
vérifié par un `debug_assert!(is_append)` dans `push_*` (l'id retourné ==
ancienne longueur), soit — a minima — corriger CONV-027 pour restreindre la
garantie à l'`IdTable` + `ModuleCg` et documenter que les vecteurs sema sont
« append-only post-freeze » (pas « immuables »).

**Réf.** tables.rs:119-121 ; orchestrate.rs:240-249 ;
program/mod.rs:374 (`push_function`), :410 (`push_type`).

---

### [S3] Minting de locals frais : invariant `next_local_id` non défendu

**Problème.** Les ids d'induction `for-of` (et les binders de lambda) sont
mintés depuis `next_local_id` **au-delà** de `f.locals.len()` et **n'entrent
jamais** dans `f.locals` (builder.rs:415-417) : `f.locals` a donc des **trous**
dans l'espace `LocalId`. `HirFunction.next_local_id` porte le high-water
séparément. Le côté lecture est robuste (`current_local` → `None` sur un
trou, local_index.rs:41-45 ; `build_local_index` dimensionne à `max_id+1` et
pré-remplit `LOCAL_INDEX_NONE`, :55-74).

Le hasard restant : toute passe qui **minte un local frais post-hoc** (async
lowering, materialize-temps) **doit** repartir de `f.next_local_id`, **jamais**
de `f.locals.len()` — qui est *inférieur* aux ids d'induction/lambda. Un
minting depuis `locals.len()` réattribuerait un id déjà pris par une variable
d'induction → `build_local_index` fait « last-writer-wins » (local_index.rs:70-73)
→ **aliasing** de deux locals distincts → miscompile. Aucun `assert!` ne
défend cet invariant.

**Correction.** Encapsuler le minting derrière une méthode unique
`HirFunction::mint_local()` qui incrémente `next_local_id` (interdisant tout
`locals.len()` comme source d'id), et ajouter un `debug_assert!` de non-collision
dans `build_local_index`.

**Réf.** builder.rs:415-417 ; local_index.rs:41-45, :55-74.

---

### [S4] `debug_assert_eq!` de non-drift des placeholders évaporé en release

**Problème.** `take_type` / `take_fn` vérifient `id.0 == table.len()-1` par
**`debug_assert_eq!`** (preregister_ids.rs:49-53, :82-86). En release la
garde disparaît : si un `push_*` retournait un id ≠ `len-1` (impossible par
construction actuelle, mais non garanti si `push_*` évolue), le décalage
serait silencieux — alors que l'`IdTable` post-freeze, elle, est gardée par un
vrai `assert!` (release inclus, tables.rs:154-161). Incohérence de niveau de
garde pour deux invariants de la même famille write-once.

**Correction.** Promouvoir en `assert!` (le coût est nul, la garde est un
invariant structurel, pas une hypothèse hot-path), pour aligner sur le choix
release de l'`IdTable`.

**Réf.** preregister_ids.rs:49-53, :82-86 ; tables.rs:154-161.

---

### [S4] `try_insert_*` écrit malgré la collision (last-wins)

**Problème.** `try_insert_function` / `try_insert_type` (tables.rs:189-216)
retournent `taken=true` sur collision **mais insèrent quand même**
(last-writer-wins). Un appelant qui oublierait de lever `E0003` sur le `true`
écraserait silencieusement le binding id → biais de résolution vers la
dernière déclaration (le commentaire de `on_variable`, preregister_ids.rs:330-336,
décrit exactement ce piège pour les globals). La sûreté repose sur chaque
appelant qui vérifie le booléen.

**Correction.** Faire de `try_insert_*` un no-op sur collision (n'écrire que si
libre), pour que l'oubli du booléen ne corrompe pas la table.

**Réf.** tables.rs:189-216 ; preregister_ids.rs:330-336.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | **S2** (à conf.) | orchestrate.rs:234-238 | Deux compteurs de node-ids ; collision si synthèse post-freeze | Confirmer / unifier le minting sur `program.next_node_id` |
| 2 | S3 | tables.rs:119 ; program/mod.rs:374,410 | Vecteurs `program.*` non gelés ; CONV-027 « panics by construction » faux pour eux | Flag + `debug_assert!(append)` ou corriger CONV-027 |
| 3 | S3 | builder.rs:415-417 ; local_index.rs:70-73 | Minting local frais doit venir de `next_local_id`, non défendu → aliasing | `mint_local()` unique + assert non-collision |
| 4 | S4 | preregister_ids.rs:49,82 | `debug_assert_eq!` évaporé en release (vs assert! de l'IdTable) | Promouvoir en `assert!` |
| 5 | S4 | tables.rs:189-216 | `try_insert_*` écrit malgré collision (last-wins) | No-op sur collision |

**Aucun push post-freeze fautif ni trou de local exploité à HEAD** : les
append sont sains et la lecture de local est défensive (dc4969f0 neutralisé).
Le travail est de **matérialiser** les invariants qui ne tiennent aujourd'hui
que par discipline : freeze réel (ou contrat corrigé) des vecteurs, minting de
local canalisé, node-ids à compteur unique.
