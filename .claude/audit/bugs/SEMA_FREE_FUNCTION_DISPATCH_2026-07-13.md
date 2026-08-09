# Bugs — Dispatch de free-function & calls (sema)

**Date:** 2026-07-13
**Lens:** Sweep sur le lowering des appels de fonction libre
(`hir_builder/expr/dispatch/calls/free_function.rs`, `mod.rs`) et le nouvel
intrinsèque `unchecked_index.rs` (`getUnchecked`/`setUnchecked`). Focale :
noms réservés qui hijackent des fonctions user, index bornes-`Elided` mal
stampé, monomorphisation retargetée sur mauvais fid, receiver non-indexable
qui atteint codegen. `getUnchecked`/`setUnchecked` posent un `inbounds` GEP
sans garde OOB — un mauvais stamp = accès mémoire hors-borne sans diagnostic.

Périmètre lu : `calls/{free_function.rs,mod.rs,unchecked_index.rs}`,
`expr/mem/collections.rs` (chemin index vérifié), `hir_builder/bounds/mod.rs`.
Aucune modification. Citations `fichier:ligne` sur `sortSimd`.
**(à confirmer)** = non tranchable sans exécuter.

---

## Résumé

`unchecked_index` est propre sur l'essentiel : gate `unsafe` (E0708,
l.73-77), arité vérifiée (l.78-83), politique `BoundsCheckPolicy::Elided`
lue par codegen sans nouveau chemin (CONV-001), largeur value checkée côté
`setUnchecked` (l.139-145). Les trouvailles portent sur la **réservation de
nom sans garde** (`getUnchecked`/`setUnchecked` interceptés avant la
résolution user) et un **receiver non-indexable qui échappe au garde
bornes** parce que le chemin unchecked court-circuite `check_index_access`.

`free_function.rs` est robuste : accès `functions.get(fid.0 as usize)`
bornes-safe (l.66, l.89), turbofish sur callee non-générique rejeté
(l.64-74), monomorphisation gardée sur arité (l.88-91) avec `None → make_error`.

---

## Findings

### F1 — [S3] `getUnchecked`/`setUnchecked` hijackent tout appel homonyme, sans garde de déclaration user

`crates/axle_sema/src/hir_builder/expr/dispatch/calls/free_function.rs:186`
+ `crates/axle_sema/src/hir_builder/expr/dispatch/calls/unchecked_index.rs:59-77`

**Problème** : `resolve_identifier_target` appelle `try_unchecked_access`
(free_function.rs:186) **avant** la cascade de résolution user/builtin. Tout
appel nommé `getUnchecked`/`setUnchecked` est intercepté par le nom seul. Un
utilisateur définissant `fn getUnchecked(x : i32) : i32 { … }` :
- appelé **hors** `unsafe` → reçoit E0708
  (`unchecked_index_outside_unsafe`) au lieu que sa fonction résolve ou
  qu'un « nom réservé » soit signalé à la **déclaration** ;
- appelé **dans** `unsafe` avec 2 args → son corps est ignoré, l'intrinsèque
  index prend la place (`getUnchecked(arr, i)`).

Aucun diagnostic ne rejette la *déclaration* d'une fonction portant un nom
réservé (contrairement au préfixe `__` interne, gardé à l'appel par
`reserved_internal_identifier`, free_function.rs:175-182). Le résultat est un
message trompeur, pas un crash.

**Correction** : rejeter la déclaration d'une free-fn nommée
`getUnchecked`/`setUnchecked` (diagnostic « nom réservé ») en amont, ou au
minimum n'activer l'interception que si aucune fonction user homonyme n'existe.

**Réf** : parité avec le garde `__`-prefix (free_function.rs:175-182) ;
constantes `GET_UNCHECKED`/`SET_UNCHECKED` (unchecked_index.rs:53-55).

### F2 — [S3] `getUnchecked` sur receiver non-indexable : `Elided` GEP atteint codegen sans aucun garde

`crates/axle_sema/src/hir_builder/expr/dispatch/calls/unchecked_index.rs:85-104,108-125`

**Problème** : le chemin unchecked pèle `receiver.ty.peel_indexable()` et
dégrade en `HirType::Unit` sur un receiver non-indexable (l.91-95), **par
parité** avec le chemin coché (`collections.rs:389-393`). Mais le chemin
coché passe ensuite par `bounds::check_index_access(&receiver.ty, …)`
(collections.rs:382), tandis que le chemin unchecked **hardcode**
`BoundsCheckPolicy::Elided` (l.122, l.150) sans jamais appeler
`check_index_access`. Or `check_index_access` est le seul point qui, pour un
receiver `Array` statique, émet `index_out_of_bounds`/`index_negative`
(bounds.rs:95-108). Un `getUnchecked(arr, 999)` sur un `T[3]` dans `unsafe`
saute même la borne **prouvable en temps de compilation**.

Pour un receiver franchement non-indexable (`getUnchecked(someInt, 0)`), le
node `Index` bornes-`Elided` est construit sur un receiver scalaire, typé
`Unit`, et atteint codegen — qui suppose un pointeur/array. **(à confirmer)**
si codegen émet un `internal_err` propre ou un GEP corrompu ; le chemin coché
a le même trou (aucun des deux n'émet un « cannot index non-array » en sema),
donc c'est une lacune **partagée**, aggravée côté unchecked par l'absence de
la borne prouvable.

**Pourquoi c'est en partie intentionnel** : `unchecked` = « le caller
assure `0 ≤ i < len` » ; sauter la borne runtime est le contrat. Sauter la
borne **prouvablement fausse** et accepter un **receiver non-indexable** ne
l'est pas — ce sont des erreurs de programme, pas des optimisations.

**Correction** : router `getUnchecked`/`setUnchecked` par `check_index_access`
pour émettre les erreurs *prouvables* (index littéral négatif / hors borne
statique, receiver non-array), puis forcer `Elided` uniquement sur les cas
non-prouvables — au lieu d'un `Elided` inconditionnel.

**Réf** : CONV-001 ; le chemin coché de référence (collections.rs:353-404).

### F3 — [S4] `idx_signedness: IndexSignedness::default()` posé au lowering, resigné par une passe ultérieure

`crates/axle_sema/src/hir_builder/expr/dispatch/calls/unchecked_index.rs:121,149`

**Problème** : le node `Index`/lvalue `Index` unchecked pose
`idx_signedness: IndexSignedness::default()` — identique au chemin coché
(collections.rs:400), la signedness réelle étant stampée par la passe
`hir_analyses::index_signedness` (CONV-001). C'est correct **si** cette
passe ré-estampe aussi les nodes `Index` à politique `Elided`. À vérifier :
si la passe filtre sur `BoundsCheckPolicy::Checked` ou ignore certains
nodes, un index unchecked garderait la signedness `default()` → mauvaise
extension de signe du GEP. **(à confirmer)** que la passe couvre les nodes
`Elided`.

**Correction** : confirmer la couverture de la passe `index_signedness` sur
les nodes bornes-`Elided` (ajouter un sample `getUnchecked` avec index `i64`
signé négatif-safe si non couvert).

**Réf** : CONV-001 ; miroir exact du chemin coché (parité présumée sound).

### F4 — [S4] `module_alias_call` construit la clé qualifiée en incluant le root alias

`crates/axle_sema/src/hir_builder/expr/dispatch/calls/free_function.rs:298-312`

**Problème** : `segments.join("::")` (l.305) inclut le segment root (l'alias
de module, ex. `math`) dans la clé passée à `lookup_function`. La résolution
n'est correcte que si `synthesize_module_namespace` a pré-synthétisé les
entrées **avec** le root inclus. Si la table qualifiée est indexée sans le
root, tout appel `math::sqrt(x)` échoue en `undefined_function`.
**(à confirmer)** par lecture de `synthesize_module_namespace` (hors
périmètre lu) — noté comme point de vérification, pas comme bug prouvé.

**Réf** : free_function.rs:250-264 (commentaire décrivant la pré-synthèse).

---

## Synthèse

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S3 | free_function.rs:186 + unchecked_index.rs:59-77 | noms réservés hijackent l'homonyme user, diag trompeur |
| F2 | S3 | unchecked_index.rs:85-125 | `Elided` inconditionnel saute les bornes *prouvables* + receiver non-indexable |
| F3 | S4 | unchecked_index.rs:121,149 | signedness `default()` — dépend de la couverture de la passe |
| F4 | S4 | free_function.rs:298-312 | clé qualifiée incluant le root alias (à vérifier) |

**Verdict : NEEDS WORK.** Aucun panic survivant, accès table bornes-safe,
turbofish/monomorphisation correctement gardés. Le nouvel intrinsèque
`unchecked_index` est solide sur le gate `unsafe` et l'arité ; ses deux
lacunes sont F1 (réservation de nom sans garde de déclaration) et F2
(l'`Elided` inconditionnel qui court-circuite `check_index_access`, laissant
passer un index prouvablement hors-borne et un receiver non-indexable). À
corriger en routant l'unchecked par `check_index_access` pour les erreurs
prouvables. F2/F3 partiellement **(à confirmer)** côté codegen.
