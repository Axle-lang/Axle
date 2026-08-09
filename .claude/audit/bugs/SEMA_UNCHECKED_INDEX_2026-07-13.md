# Sema bugs — `unchecked_index` (getUnchecked / setUnchecked)

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur la nouvelle feature `unchecked_index` — les
intrinsics `getUnchecked(arr, i)` / `setUnchecked(arr, i, v)` qui sautent la
garde de bornes et stampent `BoundsCheckPolicy::Elided`. On vérifie le gate
`unsafe` (E0708, jumeau d'E0707 raw-ptr), la symétrie avec le chemin checké
`arr[i]`, et surtout ce que le gate `unsafe` **couvre réellement** vs. les
hasards qu'il laisse passer. Fichiers : `expr/dispatch/calls/unchecked_index.rs`
(nouveau), `error/msg/memory.rs` (E0707/E0708), et les deux samples
`compile_fail/unsafe/unchecked_index_outside_unsafe.axle` /
`compile_pass/unsafe/unchecked_index.axle`.

---

## Résumé

Le gate `unsafe` fonctionne : hors `unsafe {}` les deux intrinsics lèvent
E0708 (unchecked_index.rs:73-77) et le sample `compile_fail` le verrouille.
Aucun `.unwrap()` / `panic!` / `Span::dummy()` de production. Les accès
`args[0..2]` sont gardés par le check d'arité en amont (:78-83).

**Mais le contrat de sûreté que le gate `unsafe` transporte est plus étroit
que ce que la feature expose.** Le module-doc lui-même (unchecked_index.rs:27-37)
reconnaît que le côté **lecture** d'un `getUnchecked` sur un élément
`Shared<T>` **double-free** — et que c'est pour ça qu'il a été retiré
d'`ArrayList`. Or `getUnchecked` est désormais une **intrinsic appelable par
l'utilisateur** (le sample `compile_pass` l'utilise dans `main`), et **rien**
ne gate son usage sur un tableau d'éléments possédés : le `unsafe` licencie
l'OOB (le hasard documenté), pas la corruption d'ownership silencieuse sur un
accès *dans les bornes*.

**Verdict :** le gate `unsafe` est correct ; la faille est le **périmètre de
la promesse `unsafe`** — une double-free d'`Shared<T>` reste atteignable en
code user via `getUnchecked` (S2, à confirmer). Deux dettes secondaires : le
nom réservé hijacké silencieusement (S3) et la preuve d'OOB constant jetée (S3).

---

## Findings

### [S2] Double-free d'`Shared<T>` atteignable en code user via `getUnchecked` (à confirmer)

**Problème.** Le module-doc admet noir sur blanc (unchecked_index.rs:27-37) :

> « The genuine double-free hazard is on the *read/return* … side … a
> `getUnchecked` read returned as a co-owned element … transfers ownership the
> shape-driven rewrites do not see. Verified empirically — a tried-and-reverted
> `getUnchecked` in `ArrayList` `get` / `__growTo` double-freed `Shared<T>`
> elements, so those stay plain checked `arr[i]`. »

L'argument de sûreté qui suit ne couvre **que** le cœur de tri stdlib :
« its methods are generic `carried_body` functions … compiled against a
non-refcounted `TypeParam(0)`, so no inc/dec is ever baked in ». Mais
`try_unchecked_access` accepte l'intrinsic dans **n'importe quel** corps user
en `unsafe` (unchecked_index.rs:59-104). Un utilisateur qui écrit

```
let arr : Shared<Foo>[] = …;
unsafe { let f = getUnchecked(arr, 0); }   // f co-possède l'élément
```

produit un `HirExprKind::Index{check: Elided}` sur un `Shared<Foo>` concret
(donc refcounté) : les rewrites d'ownership pilotés par la **forme**
(`insert_element_incs` / `insert_reclaim_and_mark_moves`) ne voient pas le
transfert co-owned → même double-free qu'`ArrayList` avait empiriquement
constaté. Le `lower_unchecked_get` (:108-125) ne pose **aucune** garde sur
l'ownership de l'élément.

**Pourquoi c'est grave.** Le mot-clé `unsafe` en Axle documente le hasard
**OOB** (E0708 : « skips the array bounds guard … prove `0 ≤ i < arr.length` »).
Il ne dit **rien** d'un double-free sur un accès *pourtant dans les bornes* et
d'index *correct*. L'utilisateur qui a honoré son contrat (index valide) subit
quand même une corruption mémoire — hors de la promesse qu'il a signée. C'est
une corruption `Shared<T>` (double-free / use-after-free), pas une simple
fuite.

**Correction.** Soit (a) gate sema : rejeter `getUnchecked` / `setUnchecked`
dont l'élément peelé est `Shared<T>` / owned (un E0xxx « unchecked access on a
reference-counted element type is not supported ») — ce que la stdlib fait
déjà *de facto* en restant sur `arr[i]` ; soit (b) faire tirer les mêmes
rewrites d'ownership sur le nœud `Index{Elided}` (le doc affirme qu'ils sont
« blind to `BoundsCheckPolicy` », donc à vérifier qu'ils couvrent bien la
lecture co-owned). Tant que ce n'est pas tranché, la surface user devrait se
limiter aux éléments primitifs / non-possédés.

**Réf.** unchecked_index.rs:27-37, :91-98, :108-125 ; memory.rs:19-26 (E0708).

---

### [S3] Nom d'intrinsic réservé hijacké silencieusement

**Problème.** `try_unchecked_access` intercepte **tout** appel nommé
`getUnchecked` / `setUnchecked` **avant** la cascade de résolution de
fonction libre (unchecked_index.rs:59-69, appelé en tête de dispatch). Un
utilisateur qui déclare sa propre `fn getUnchecked(...)` la voit **shadowée**
sans diagnostic ; si l'arité coïncide (2 / 3), son appel est **détourné** vers
un index élidé unsafe. Aucun `SemanticError` « nom réservé » n'est levé.

**Pourquoi.** Contraste net avec le traitement des noms de prélude, qui, eux,
lèvent `prelude_name_reserved` à la pré-registration
(passes/preregister_ids.rs:99-103). `getUnchecked`/`setUnchecked` sont des
noms réservés *de fait* mais non protégés : ni réservation, ni collision, ni
message.

**Correction.** Réserver les deux noms au même endroit que le prélude
(`prelude_has` / `prelude_name_reserved`), ou lever un diagnostic dédié quand
un top-level user les redéclare. Au minimum, documenter qu'ils sont
inconditionnellement interceptés par nom.

**Réf.** unchecked_index.rs:53-69 ; preregister_ids.rs:99-103.

---

### [S3] Preuve d'OOB à index constant jetée sur le chemin unchecked

**Problème.** Le chemin checké fait tourner `bounds::check_index_access`, qui
émet `index_out_of_bounds` (E0293) quand l'index est une **constante prouvée
hors bornes** sur un tableau à taille statique (bounds/mod.rs:47-54). Le
chemin unchecked ne l'appelle **jamais** : il code en dur
`BoundsCheckPolicy::Elided` (unchecked_index.rs:121, :150). Donc
`getUnchecked(arr4, 10)` avec un littéral `10` sur un tableau de 4 — un OOB
que sema **pourrait** prouver à la compilation — est accepté en silence.

**Pourquoi.** C'est le but de l'intrinsic (opt-out du check runtime), mais
sema tient ici la **preuve statique** d'un accès fautif et la jette. Rust ne
*peut pas* le savoir statiquement ; Axle si, pour un index constant sur un
tableau fixe. Laisser passer un OOB prouvé-à-la-compilation est un footgun
gratuit.

**Correction.** Sur un index littéral prouvé hors bornes, émettre au moins un
diagnostic (même en unchecked : un OOB *constant* n'est jamais l'intention
légitime d'un `getUnchecked`, dont le sens est « index dynamique dont je
garantis la validité »).

**Réf.** unchecked_index.rs:121, :150 ; bounds/mod.rs:47-54.

---

### [S4] `require_integer_index` non fatal + `IndexSignedness::default()` hardcodé

**Problème.** `require_integer_index` (unchecked_index.rs:87) émet un
diagnostic mais **ne stoppe pas** : un index non entier construit quand même le
nœud `Index` (symétrique au chemin checké). Par ailleurs les deux lowerers
codent `IndexSignedness::default()` en dur (:121, :149) et **dépendent** de la
ré-stampe ultérieure par l'analyse `hir_analyses::index_signedness` — une
dépendance load-bearing non signalée au site.

**Correction.** Cosmétique : commenter le fait que le signedness est
re-stampé (CONV-001), pour qu'un lecteur ne prenne pas le `default()` pour la
valeur finale.

**Réf.** unchecked_index.rs:87, :121, :149.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | **S2** (à conf.) | unchecked_index.rs:91-125 | `getUnchecked` sur `Shared<T>[]` en code user → double-free (hors promesse `unsafe`) | Gate sema sur élément possédé, ou tirer les rewrites d'ownership sur `Index{Elided}` |
| 2 | S3 | unchecked_index.rs:53-69 | Nom réservé hijacké sans diagnostic (vs prelude_name_reserved) | Réserver le nom / lever une collision |
| 3 | S3 | unchecked_index.rs:121,150 | OOB à index constant prouvé → silencieux (preuve jetée) | Diagnostiquer un OOB littéral même en unchecked |
| 4 | S4 | unchecked_index.rs:87,121,149 | `require_integer_index` non fatal + signedness re-stampé implicitement | Note de dépendance sur l'analyse |

**Gate `unsafe` correct, mais promesse trop étroite** : E0708 couvre l'OOB
que l'utilisateur s'engage à éviter ; il ne couvre pas le double-free
d'`Shared<T>` sur un accès dans les bornes. La feature devrait, jusqu'à
résolution, restreindre sa surface aux éléments non-possédés — c'est déjà ce
que la stdlib s'impose, mais rien ne l'impose au code user.
