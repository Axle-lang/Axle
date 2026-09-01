# Codegen bugs — GEP d'accès champ (`obj.field`)

**Date:** 2026-07-13

**Lens:** GEP d'accès **champ** de struct/classe : index physique vs
logique, décalage de l'en-tête `__type_id`, court-circuit du GEP field-0,
cache de forwarding de load de champ, chemin null-guardé `obj?.field`, et
attributs `!nonnull` / `!dereferenceable`. **Distinct** de MEM_INDEX_GEP
(sprint-11, indexation `arr[i]`) et d'AGGREGATES_STRUCT (sprint-11,
construction). Ici : la **lecture** de champ et son adressage.

Scope lu :
- `crates/3-codegen/axle_codegen/src/hir_codegen/mem/field.rs` (`field`, `safe_field`)
- `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/field_gep.rs`
  (`cached_struct_field_gep`)
- `crates/3-codegen/axle_codegen/src/hir_codegen/rtti_tag.rs` (`phys_field_index`)
- `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/cache_api.rs` (invalidation)
- `crates/2-sema/axle_sema/src/hir_analyses/load_abi_attrs.rs` (stamp `load_attrs`)

---

## Résumé

L'adressage de champ est **cohérent** : `phys_field_index`
(`rtti_tag.rs:94`) est l'unique point de traduction logique→physique
(décalage `CLASS_HEADER_SLOTS` pour une classe à en-tête, 1:1 pour struct
/ classe throwable), le forwarding de load de champ est correctement
**invalidé** sur toute écriture `Field`/`Deref` (`cache_api.rs:274-281`
vide `field_load_cache`) et sur tout appel non-préservant
(`BlockCacheRegistry::clear_for_alias_leaking_call`, `block_caches.rs:59,
96`), et le court-circuit field-0 (`field_gep.rs:47-50`) est sûr (le champ
0 d'un struct LLVM est à l'offset 0 par définition). Le chemin
`obj?.field` scelle bien son diamant (slot zéro-init, branches
null/load/merge terminées) et rejette proprement un champ scalaire
non-pointeur (`Unsupported`).

Le point dur est ailleurs : `safe_field` propage `!nonnull` et
`!dereferenceable` sur le load du champ interne (`field.rs:186-187`)
alors que la garde `?.` ne couvre que la nullité du **receveur**. Sur un
champ dont le type de stockage est lui-même nullable, les deux
métadonnées mentent et LLVM supprime le test de null aval.

Comptage : **1 S1**, **1 note**.

---

## Findings

### [S1-001] field.rs:186-187 — `!nonnull` / `!dereferenceable` attachés dans le chemin `?.` sur un champ interne qui peut être null
Dans `safe_field`, après le load du champ interne :
```rust
let loaded = cg.typed_load(inner_llvm, gep, inner_hir, labels::LL_FIELD_LOAD)?;
nonnull_md::attach_from_stamp(cg.context, loaded, load_attrs)?;
attach_dereferenceable(cg, loaded, load_attrs)?;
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

Le stamp fuit exactement là. `load_abi_attrs` pèle le `Nullable` pour un
`SafeField` (`load_abi_attrs.rs:135-138`) puis calcule `nonnull` et
`dereferenceable` sur le type pelé (`:141-147`). Sur un champ déclaré
`Leaf | null` — type HIR `Leaf*?` — `obj?.field` porte un seul niveau de
`Nullable`, le pelage rend `Leaf*`, et les deux métadonnées sont posées
sur un load qui rend légitimement null. Le chemin eager `field()`
(`:99-100`) partage la même paire d'attributs, mais son `expr.ty` reste
`Nullable` et `deref_class` (`load_abi_attrs.rs:51-59`) l'écarte : le
trou est propre au pelage `SafeField`.

Reproduction : une classe `Node { leaf : Leaf | null }` construite avec
`self.leaf = null`, atteinte par `node?.leaf` sur un receveur lui-même
`Node | null` issu d'un appel opaque, suivie de `if (l == null)`. `-O0` /
`-O1` rendent la bonne branche, `-O2` / `-O3` la branche opposée — l'IR
`-O0` porte `!nonnull !8, !dereferenceable !9` sur le `%f.load`, et LLVM
fusionne le test aval avec celui du receveur.

**Correction :** côté sema, ne peler le `Nullable` d'un `SafeField` que
lorsque le type de stockage du champ n'est pas lui-même nullable — la
nullité que `?.` retire est celle du receveur, pas celle du champ. Un
`compile_pass` sous `tests/samples/optimize/` qui compare la branche
prise à -O0 et à -O2 verrouille le résultat.

---

## Note

### N-1 — le court-circuit field-0 est sûr, mais l'identité de cache dépend d'une invariance de layout LLVM
`cached_struct_field_gep` (`field_gep.rs:47-50`) retourne `recv_ptr` tel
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
| S1-001 | 🔴 | field.rs:186-187 ; load_abi_attrs.rs:135-147 | `!nonnull`/`!dereferenceable` sous `?.` sur un champ nullable → branche inversée à -O2 | ne peler le `Nullable` que si le champ n'est pas nullable |
| N-1 | note | field_gep.rs:47 | court-circuit field-0 sûr mais offset-0 implicite | RAS (invariant LLVM) |

**Verdict de la passe : REJECTED.** L'adressage de champ (traduction
physique via `phys_field_index`, invalidation du forwarding sur
écriture/appel, diamant `?.` scellé) est **correct**. Le bloquant est le
stamp : `load_abi_attrs` pose `nonnull` et `dereferenceable` sur un champ
nullable atteint via `?.`, et le programme rend la mauvaise branche
au-dessus de -O1.
