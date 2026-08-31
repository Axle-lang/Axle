# Sema bugs — Contrat write-once des tables d'id (CONV-027, côté sema)

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur le contrat write-once des tables d'id côté sema
(CONV-027) : `IdTable` (name → id) figée par `freeze()`, les vecteurs
`program.{types,functions,globals}` adressés par `TypeId.0` / `FunctionId.0`,
et le `LocalMinter`
(`next_local_id`) — le minting de locals frais au-delà de `f.locals`. On
traque : push post-freeze, adressage par index
dans un vecteur à trous, collision d'ids fraîchement mintés. Fichiers :
`hir_builder/tables/mod.rs`, `hir_builder/passes/preregister_ids.rs`,
`hir_builder/pipeline/orchestrate.rs`, `hir_builder/function/builder.rs`,
`axle_codegen/.../hir_codegen/ctx/local_index.rs`.

---

## Résumé

Le rempart est réel : `IdTable::insert_*` trippe un `assert!` (release **et**
debug) post-freeze (tables/mod.rs:196-209), avec 6 tests `should_panic`. Le côté
lecture des locals est **défensif** : `current_local` renvoie `None` sur un
id hors-plage (local_index.rs:39-45), donc l'id d'induction `for-of` qui
n'entre jamais dans `f.locals` (builder.rs:437-439) ne provoque aucun
aliasing côté codegen.

**Mais le contrat write-once est asymétrique.** Seule l'`IdTable` (les maps
name → id) est gelée par `assert!`. Les **vecteurs** `program.types` /
`program.functions` / `program.globals` — ceux qu'on adresse par `TypeId.0` /
`FunctionId.0` — n'ont **aucune** garde de freeze : des passes post-freeze y
poussent (dtors synthétisés, lowering async). Les push étant des
*append* (aucun id existant ne bouge), c'est sain — mais la garantie « any
post-freeze write panics by construction » que CONV-027 proclame n'est vraie
que pour l'`IdTable` et le `ModuleCg` codegen, **pas** pour les vecteurs sema.
Rien n'empêche structurellement un push à index calculé de corrompre.

**Verdict :** pas de crash actif ; une asymétrie de contrat (S3) et une
collision d'ids non vérifiée à la construction de l'index de locals côté
codegen (S3).

---

## Findings

### [S3] Contrat write-once asymétrique : vecteurs `program.*` non gelés

**Problème.** CONV-027 affirme « any post-freeze write panics by
construction ». C'est vrai pour `IdTable::insert_*` (assert!, tables/mod.rs:202)
et pour `ModuleCg::declare_function` côté codegen. Ce n'est **pas** vrai pour
`HirProgram::push_type` / `push_function` / `push_global` : ils n'ont
**aucune** garde de freeze et sont sciemment appelés post-freeze
(`synth_dtor::run`, orchestrate.rs:196-214 : « Runs after `freeze` — the
appended functions take fresh `FunctionId`s » ; `async_lowering`,
orchestrate.rs:291, qui pousse fonctions **et** types).

Les *append* sont sains, et le sont par construction : les trois `push_*`
calculent eux-mêmes l'id depuis `len()`, donc un push à **index calculé** est
inécrivable par cette porte. Ce qui reste non gardé est ce qui la contourne :
`functions` / `types` / `globals` sont des champs `pub`, donc un
`program.functions.push(..)` direct ne rencontre rien, et une passe qui aurait
mis en cache `functions.len()` avant les dtors puis itère jusqu'à cette borne
raterait des ids sans qu'aucun `assert!` ne parle. La seule protection est la
discipline « append-only », non matérialisée.

**Correction.** Soit exposer un `program.freeze_tables()` posant un flag
vérifié par un `debug_assert!(is_append)` dans `push_*` (l'id retourné ==
ancienne longueur), soit — a minima — corriger CONV-027 pour restreindre la
garantie à l'`IdTable` + `ModuleCg` et documenter que les vecteurs sema sont
« append-only post-freeze » (pas « immuables »).

**Réf.** tables/mod.rs:167-169 ; orchestrate.rs:196-214 ;
program/mod.rs:757 (`push_function`), :793 (`push_type`), :886 (`push_global`).

---

### [S3] Index de locals côté codegen : collision d'ids non défendue

**Problème.** Les ids d'induction `for-of` (et les binders de lambda) sont
mintés depuis `next_local_id` **au-delà** de `f.locals.len()` et **n'entrent
jamais** dans `f.locals` (builder.rs:437-439) : `f.locals` a donc des **trous**
dans l'espace `LocalId`. `HirFunction.next_local_id` porte le high-water
séparément. Le côté lecture est robuste (`current_local` → `None` sur un
trou, local_index.rs:39-45 ; `build_local_index` dimensionne à `max_id+1` et
pré-remplit `LOCAL_INDEX_NONE`, :79-98).

Le minting côté sema est canalisé : `LocalMinter` (hir_passes/mod.rs:83-132)
part de `mint_seed(f) = max(f.next_local_id, max(locals)+1)` (:65-71), son doc
interdit explicitement `locals.len()` comme graine, et `auto_vectorize` seede
sa propre `fresh_local` sur le même `mint_seed` (mod.rs:149, emit.rs:412-427).
Ce qui reste non défendu est le **consommateur** : `build_local_index` écrit
son index en « last-writer-wins » sans rien vérifier (local_index.rs:93-98).
Deux `HirLocal` portant le même `LocalId` — ce qu'un minting depuis
`locals.len()` produirait — y **aliasent** silencieusement, et le seul témoin
est un commentaire.

**Correction.** Ajouter un `debug_assert!` de non-collision dans
`build_local_index`, la seule place qui voit les deux entrées en conflit.

**Réf.** builder.rs:437-439 ; hir_passes/mod.rs:65-71, :83-132 ;
local_index.rs:39-45, :93-98.

---

### [S4] `debug_assert_eq!` de non-drift des placeholders évaporé en release

**Problème.** `take_type` / `take_fn` vérifient `id.0 == table.len()-1` par
**`debug_assert_eq!`** (preregister_ids.rs:55-59, :88-92). En release la
garde disparaît : si un `push_*` retournait un id ≠ `len-1` (impossible par
construction actuelle, mais non garanti si `push_*` évolue), le décalage
serait silencieux — alors que l'`IdTable` post-freeze, elle, est gardée par un
vrai `assert!` (release inclus, tables/mod.rs:196-209). Incohérence de niveau de
garde pour deux invariants de la même famille write-once.

**Correction.** Promouvoir en `assert!` (le coût est nul, la garde est un
invariant structurel, pas une hypothèse hot-path), pour aligner sur le choix
release de l'`IdTable`.

**Réf.** preregister_ids.rs:55-59, :88-92 ; tables/mod.rs:196-209.

---

### [S4] `try_insert_*` écrit malgré la collision (last-wins)

**Problème.** `try_insert_function` / `try_insert_type` (tables/mod.rs:237-270)
retournent `taken=true` sur collision **mais insèrent quand même**
(last-writer-wins). Un appelant qui oublierait de lever `E0003` sur le `true`
écraserait silencieusement le binding id → biais de résolution vers la
dernière déclaration (le commentaire de `on_variable`, preregister_ids.rs:343-350,
décrit exactement ce piège pour les globals). La sûreté repose sur chaque
appelant qui vérifie le booléen.

**Correction.** Faire de `try_insert_*` un no-op sur collision (n'écrire que si
libre), pour que l'oubli du booléen ne corrompe pas la table.

**Réf.** tables/mod.rs:237-270 ; preregister_ids.rs:343-350.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | S3 | tables/mod.rs:167 ; program/mod.rs:757,793,886 | Vecteurs `program.*` non gelés ; CONV-027 « panics by construction » faux pour eux | Flag + `debug_assert!(append)` ou corriger CONV-027 |
| 2 | S3 | local_index.rs:93-98 | `build_local_index` last-writer-wins : deux `LocalId` égaux aliasent en silence | `debug_assert!` de non-collision |
| 3 | S4 | preregister_ids.rs:55,88 | `debug_assert_eq!` évaporé en release (vs assert! de l'IdTable) | Promouvoir en `assert!` |
| 4 | S4 | tables/mod.rs:237-270 | `try_insert_*` écrit malgré collision (last-wins) | No-op sur collision |

**Aucun push post-freeze fautif ni trou de local exploité à HEAD** : les
append sont sains et la lecture de local est défensive. Le travail est de
**matérialiser** les invariants qui ne tiennent aujourd'hui que par
discipline : freeze réel (ou contrat corrigé) des vecteurs, et non-collision
vérifiée à la construction de l'index de locals.
