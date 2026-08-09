# Codegen bugs — GEP d'accès champ (`obj.field`)

**Date:** 2026-07-13

**Lens:** GEP d'accès **champ** de struct/classe : index physique vs
logique, décalage de l'en-tête `__type_id`, court-circuit du GEP field-0,
cache de forwarding de load de champ, chemin null-guardé `obj?.field`, et
attributs `!nonnull` / `!dereferenceable`. **Distinct** de MEM_INDEX_GEP
(sprint-11, indexation `arr[i]`) et d'AGGREGATES_STRUCT (sprint-11,
construction). Ici : la **lecture** de champ et son adressage.

Scope lu :
- `crates/axle_codegen/src/hir_codegen/mem/field.rs` (`field`, `safe_field`)
- `crates/axle_codegen/src/hir_codegen/mem/index/field_gep.rs`
  (`cached_struct_field_gep`)
- `crates/axle_codegen/src/hir_codegen/rtti_tag.rs` (`phys_field_index`)
- `crates/axle_codegen/src/hir_codegen/ctx/cache_api.rs` (invalidation)
- `crates/axle_codegen/src/hir_codegen/assignment/assign.rs`
  (`record_gep_store_forwarding`)

---

## Résumé

L'adressage de champ est **cohérent** : `phys_field_index`
(`rtti_tag.rs:74`) est l'unique point de traduction logique→physique
(décalage `CLASS_HEADER_SLOTS` pour une classe à en-tête, 1:1 pour struct
/ classe throwable), le forwarding de load de champ est correctement
**invalidé** sur toute écriture `Field`/`Deref` (`cache_api.rs:274-281`
vide `field_load_cache`) et sur tout appel non-préservant
(`clear_local_load_cache`, `:116`), et le court-circuit field-0
(`field_gep.rs:45-48`) est sûr (le champ 0 d'un struct LLVM est à
l'offset 0 par définition). Le chemin `obj?.field` scelle bien son
diamant (slot zéro-init, branches null/load/merge terminées) et rejette
proprement un champ scalaire non-pointeur (`Unsupported`).

Le point dur : `safe_field` émet le test de nullité via
`cg.mcg.builder.build_is_null` (`field.rs:155-158`) — **builder brut hors
`cg.ir()`**, pas un GEP, donc hors de l'exemption de
`check_no_burst_builder.sh` — mais l'appel, **splitté sur plusieurs lignes**
par rustfmt, **évade** le grep ligne-à-ligne du watchdog. Secondairement,
`attach_dereferenceable` est appliqué dans le chemin `?.` sur le champ
interne chargé, ce qui n'est sain que si l'interne est prouvé non-null.

Comptage : **1 S3 (gate-évadant)**, **1 S3**, **1 note**.

---

## Findings

### [S3-001] field.rs:155-158 — `build_is_null` via builder brut, hors `cg.ir()`, **évadant** `check_no_burst_builder.sh`
```rust
let is_null = cg
    .mcg
    .builder
    .build_is_null(recv_ptr, labels::LL_SAFE_ISNULL)?;
```
`check_no_burst_builder.sh` interdit tout `cg.mcg.builder.build_*` sauf
les deux GEP `unsafe`. `build_is_null` n'est pas un GEP : l'op contourne
les gardes terminateur/φ/type du kernel `FnBuilder`, alors que tout le
reste de `safe_field` passe par `cg.ir()` (`cond_br`, `position`, `br`,
`typed_load`…). C'est le **seul** `.builder` brut du diamant.

Aggravant identique à STRING_OPS S3-001 : le scan du gate est
ligne-à-ligne (`cg\.mcg\.builder\.build_`), mais rustfmt a scindé
`cg` / `.mcg` / `.builder` / `.build_is_null` sur 4 lignes → **aucune
ligne ne porte le motif** → la CI dit « OK » à tort. Deux usages de
builder brut non-GEP (celui-ci + `build_int_z_extend` dans
`builtins/strings.rs`) prouvent que l'angle mort multi-ligne du watchdog
est réellement exploité, pas théorique.

**Pourquoi S3 :** `build_is_null` lui-même est correct (pas d'UB) ; c'est
la violation du contrat « tout op via `cg.ir()` » **et** la brèche du
watchdog qui comptent.

**Correction :** exposer un wrapper `cg.ir().is_null(ptr, label)` sur le
`FnBuilder` du kernel et l'utiliser ici (le kernel `#![forbid(unsafe_code)]`
n'a aucune raison de refuser `is_null`, qui n'est pas un GEP). Puis
durcir `check_no_burst_builder.sh` pour normaliser les retours à la ligne
avant le grep (ou scanner en mode `-z`), sinon la brèche reste.

---

### [S3-002] field.rs:174-176 — `!dereferenceable` attaché dans le chemin `?.` sur le champ interne : sain seulement si l'interne est non-null
Dans `safe_field`, après le load du champ interne :
```rust
let loaded = cg.typed_load(inner_llvm, gep, inner_hir, labels::LL_FIELD_LOAD)?;
nonnull_md::attach_from_stamp(cg.context, loaded, load_attrs);
attach_dereferenceable(cg, loaded, load_attrs);
```
`!dereferenceable(N)` **implique la non-nullité** pour LLVM (contrairement
à `dereferenceable_or_null`) : LLVM peut supprimer un test de null aval
sur `loaded`. Or on est sur le chemin `obj?.field` — la garde `?.` couvre
la nullité du **receveur** `obj`, pas celle du **champ** chargé. Si
`load_attrs.dereferenceable` est `Some(pointee)` alors que le champ
interne peut légitimement être null (p.ex. un champ lui-même nullable
préservé par sema, `result_ty == Nullable(inner)` où `inner` est déjà un
pointeur nullable), attacher `!dereferenceable` est **incorrect** et peut
faire éliminer un check de null protecteur → miscompile.

C'est sain **si et seulement si** sema ne stampe `load_attrs.dereferenceable`
que pour des champs prouvés non-null. Le chemin eager `field()` (`:85-86`)
partage la même paire d'attributs sur la même hypothèse.

**Pourquoi S3 :** dépend entièrement de la garantie de stamp sema. **(à
confirmer)** que `hir_analyses::load_abi_attrs` ne pose jamais
`dereferenceable` sur un champ dont l'interne peut être null (en
particulier dans le contexte `?.` où le champ traverse un `Nullable`).
Si le stamp peut fuiter sur un champ nullable, promouvoir en S2
(élimination de null-check → UB).

**Correction :** dans `safe_field`, ne pas propager `dereferenceable` (ou
le dégrader en `dereferenceable_or_null`) quand `inner_hir` reste un type
potentiellement null ; ou verrouiller côté sema l'invariant « pas de
`dereferenceable` sous une projection `?.` ».

---

## Note

### N-1 — le court-circuit field-0 est sûr, mais l'identité de cache dépend d'une invariance de layout LLVM
`cached_struct_field_gep` (`field_gep.rs:45-48`) retourne `recv_ptr` tel
quel pour `index == 0`, s'appuyant sur « field 0 @ offset 0, pas de
prologue de struct en LLVM » — vrai pour tout struct LLVM. Le décalage
d'en-tête est déjà absorbé en amont par `phys_field_index` (une classe à
en-tête n'atteint jamais `index == 0` pour un champ *utilisateur* : son
champ 0 logique devient physique 1). Donc field-0 ne concerne que les
structs / classes throwable (1:1), où c'est correct. Aucun bug ; noté car
c'est le seul endroit où l'invariant « offset 0 » est implicite plutôt
que matérialisé par un GEP. Le cache (`field_load_cache` keyé sur
l'identité SSA du GEP) reste cohérent : pour field-0 la clé est
`recv_ptr`, distincte de toute autre projection (chaque autre champ passe
par un `struct_gep` produisant un SSA distinct).

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | field.rs:155 | `build_is_null` builder brut, **évade** le watchdog (split multi-ligne) | wrapper `cg.ir().is_null` + durcir le gate multi-ligne |
| S3-002 | 🟡 S3 | field.rs:176 | `!dereferenceable` sous `?.` sain seulement si champ interne non-null | ne pas propager / `deref_or_null` ; confirmer stamp sema |
| N-1 | note | field_gep.rs:45 | court-circuit field-0 sûr mais offset-0 implicite | RAS (invariant LLVM) |

**Verdict de la passe :** l'adressage de champ (traduction physique via
`phys_field_index`, invalidation du forwarding sur écriture/appel, diamant
`?.` scellé) est **correct**. Deux points : **S3-001** (violation CONV +
brèche du watchdog, jumelle de STRING_OPS S3-001) et **S3-002** (soundness
de `dereferenceable` sous `?.` conditionnée au stamp sema). À trancher
côté sema : `load_abi_attrs` peut-il poser `dereferenceable` sur un champ
nullable atteint via `?.` ?
