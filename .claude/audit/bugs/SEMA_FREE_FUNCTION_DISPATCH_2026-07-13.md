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
Aucune modification.

---

## Résumé

`unchecked_index` est propre sur l'essentiel : gate `unsafe` (E0708,
l.74-78), arité vérifiée (l.79-84), politique `BoundsCheckPolicy::Elided`
lue par codegen sans nouveau chemin (CONV-001), largeur value checkée côté
`setUnchecked` (l.141-147). Les trouvailles portent sur la **réservation de
nom sans garde** (`getUnchecked`/`setUnchecked` interceptés avant la
résolution user) et un **receiver non-indexable qui échappe au garde
bornes** parce que le chemin unchecked court-circuite `check_index_access`.

`free_function.rs` est robuste : accès `functions.get(fid.0 as usize)`
bornes-safe (l.83, l.106), turbofish sur callee non-générique rejeté
(l.78-92), monomorphisation gardée sur arité (l.101-108) avec `None → make_error`.

---

## Findings

### F1 — [S3] `getUnchecked`/`setUnchecked` hijackent tout appel homonyme, sans garde de déclaration user

`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/free_function.rs:203`
+ `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/unchecked_index.rs:60-78`

**Problème** : `resolve_identifier_target` appelle `try_unchecked_access`
(free_function.rs:203) **avant** la cascade de résolution user/builtin. Tout
appel nommé `getUnchecked`/`setUnchecked` est intercepté par le nom seul. Un
utilisateur définissant `fn getUnchecked(x : i32) : i32 { … }` :
- appelé **hors** `unsafe` → reçoit E0708
  (`unchecked_index_outside_unsafe`) au lieu que sa fonction résolve ou
  qu'un « nom réservé » soit signalé à la **déclaration** ;
- appelé **dans** `unsafe` avec 2 args → son corps est ignoré, l'intrinsèque
  index prend la place (`getUnchecked(arr, i)`).

Aucun diagnostic ne rejette la *déclaration* d'une fonction portant un nom
réservé (contrairement au préfixe `__` interne, gardé à l'appel par
`reserved_internal_identifier`, free_function.rs:191-200). Le résultat est un
message trompeur, pas un crash. Reproduit : sur `fn getUnchecked(x : i32) : i32`
appelée hors `unsafe`, le compilateur rend E0708 *plus* un E0001
« initializer is void », deux messages qui ne nomment ni la fonction déclarée ni
la réservation.

**Correction** : rejeter la déclaration d'une free-fn nommée
`getUnchecked`/`setUnchecked` (diagnostic « nom réservé ») en amont, ou au
minimum n'activer l'interception que si aucune fonction user homonyme n'existe.

**Réf** : parité avec le garde `__`-prefix (free_function.rs:191-200) ;
constantes `GET_UNCHECKED`/`SET_UNCHECKED` (unchecked_index.rs:53-56).

### F2 — [S3] `getUnchecked` sur receiver non-indexable : `Elided` GEP atteint codegen sans aucun garde

`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/unchecked_index.rs:86-105,109-156`

**Problème** : le chemin unchecked pèle `receiver.ty.peel_indexable()` et
dégrade en `HirType::Unit` sur un receiver non-indexable (l.92-96), **par
parité** avec le chemin coché (`collections.rs:467-471`). Mais le chemin
coché passe ensuite par `bounds::check_index_access(&receiver, …)`
(collections.rs:459-465), tandis que le chemin unchecked **hardcode**
`BoundsCheckPolicy::Elided` (l.123, l.152) sans jamais appeler
`check_index_access`. Or `check_index_access` est le seul point qui, pour un
receiver `Array` statique, émet `index_out_of_bounds`/`index_negative`
(bounds/mod.rs:189, :199). Un `getUnchecked(arr, 999)` sur un `T[3]` dans
`unsafe` saute même la borne **prouvable en temps de compilation** — reproduit :
`getUnchecked(arr, 100000)` sur un `i32[3]` compile sans un diagnostic et lit
la mémoire voisine à l'exécution.

Pour un receiver franchement non-indexable (`getUnchecked(someInt, 0)`), le
node `Index` bornes-`Elided` est construit sur un receiver scalaire, typé
`Unit`. Quand sa valeur est liée (`let x : i32 = …`), l'assignabilité tire un
E0001 « initializer is void » — un message qui ne nomme pas la faute. Quand
elle est jetée (l'appel en statement), le node atteint codegen, qui rend
`Internal codegen error: Index receiver is not a pointer or array: I32` : pas
un GEP corrompu, mais une erreur interne à la place d'un E0xxx. Le chemin coché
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

**Réf** : CONV-001 ; le chemin coché de référence (collections.rs:453-481).

---

## Synthèse

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S3 | free_function.rs:203 + unchecked_index.rs:60-78 | noms réservés hijackent l'homonyme user, diag trompeur |
| F2 | S3 | unchecked_index.rs:86-156 | `Elided` inconditionnel saute les bornes *prouvables* + receiver non-indexable |

**Verdict : NEEDS WORK.** Aucun panic survivant, accès table bornes-safe,
turbofish/monomorphisation correctement gardés. Le nouvel intrinsèque
`unchecked_index` est solide sur le gate `unsafe` et l'arité ; ses deux
lacunes sont F1 (réservation de nom sans garde de déclaration) et F2
(l'`Elided` inconditionnel qui court-circuite `check_index_access`, laissant
passer un index prouvablement hors-borne et un receiver non-indexable). À
corriger en routant l'unchecked par `check_index_access` pour les erreurs
prouvables.
