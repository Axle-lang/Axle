# Codegen bugs — Builtin `sortKey` (clé radix order-preserving)

**Date:** 2026-07-13

**Lens:** Nouveau builtin `sortKey(x) : i64` — clé unsigned dont l'ordre
d'octets reproduit l'ordre total du type (fast path radix LSD de
`ArrayList<T>.sort()`). Chasse : transform bit float order-preserving,
flip du bit de signe entier, gestion NaN, totalité sur les types
non-radix (code mort monomorphisé), et intégration au dispatcher builtin.
Fichier neuf `builtins/sortkey.rs` + `builtins/mod.rs` (row ajoutée) +
`axle_codegen_kernel/builtins.rs` (dispatcher générique inchangé de fond).

Scope lu :
- `crates/axle_codegen/src/hir_codegen/builtins/sortkey.rs` (intégral, neuf)
- `crates/axle_codegen/src/hir_codegen/builtins/mod.rs` (row `SORT_KEY`, arité)
- `crates/axle_codegen_kernel/src/builtins.rs` (`BuiltinDispatcher`)
- appui : `builtins/cmp3.rs` (sibling `compare`, même ordre NaN-last)

---

## Résumé

La transformation est **mathématiquement correcte** sur tous les cas
radix. Entiers signés : sign-extend i64 puis flip du bit 63 — mappe
`[i64::MIN, i64::MAX]` monotone sur `[0, u64::MAX]` (`:83-94`).
`bool`/`char` : zero-extend (déjà unsigned, `:97-107`). Floats : transform
order-preserving standard (`order_preserving`, `:159-174`) — négatifs
flippent tous les bits (`ashr` sign_pos → masque all-ones), positifs
flippent le seul bit de signe — avec forçage NaN→clé max via
`fcmp uno` + `select` (`:122-128` en f64, `:146-152` en f32), cohérent
avec l'ordre NaN-last de `compare`. Le f32 loge sa clé dans les 32 bits
bas et map NaN→`0xFFFF_FFFF` pour rester le plus grand (`:151`). Tout
passe par `cg.ir()` (aucun builder brut), les downcasts sont fallibles
(`expect_int`/`expect_float`, pas de `into_*_value()` paniquant).

Le seul vrai risque est **la totalité par un `0` neutre** sur un opérande
non-radix (`string`/`User(_)`, `:75-79`) : c'est du code mort *par
conception* (le corps radix n'est jamais appelé pour ces `T`, routé vers
l'introsort par `match type T`), mais si ce routage régresse un jour,
`sortKey` rend `0` pour **tout** élément → le radix les traite tous égaux
→ **tri silencieusement faux** (pas un crash). Un abort en code mort
serait plus sûr qu'un `0` qui miscompile en silence sous régression.

Comptage : **0 S1/S2**, **2 S3**, **1 S4**, **1 note**.

---

## Findings

### [S3-001] sortkey.rs:75-79 — l'arm non-radix rend `0` : une régression du routage `match type T` devient un tri faux silencieux
```rust
// Non-radix operand: dead code (the radix body is never called for
// this `T`). A neutral `0` keeps it compilable; the value is never
// observed. See the module doc.
_ => Ok(cg.context.i64_type().const_zero().into()),
```
Le raisonnement est correct : `sortKey` doit être **total** (la classe
stdlib synthétisée émet une fonction par méthode, monomorphisée pour tout
`T` y compris `string`/`User`), et pour un `T` non-radix le corps qui
appelle `sortKey` est du code mort (l'introsort par comparaison est pris
via `match type T`). Le `0` n'est donc jamais observé **tant que le
routage est correct**.

Mais c'est une **bombe à retardement défensive** : si le `match type T`
de `sort()` régresse et route un `ArrayList<String>` vers le radix,
`sortKey(s)` rend `0` pour chaque chaîne → toutes les clés égales → le
tri radix devient un no-op stable → tableau **non trié**, rendu sans
erreur ni crash. C'est précisément la classe de miscompile silencieuse
que la constitution veut éviter (« un fait re-dérivé miscompile en
silence »), ici sous forme d'une valeur sentinelle qui masque la
régression au lieu de la faire éclater.

**Pourquoi S3 :** aucun bug live (le routage est correct aujourd'hui) ;
c'est un durcissement — transformer un code mort silencieux en garde
bruyant.

**Correction :** en code mort, émettre un abort plutôt qu'un `0` : la clé
n'a qu'à *type-checker* comme `i64`, donc `emit_panic_msg(cg, msg::…,
label)` (qui pose `unreachable`) suivi d'un `undef` i64 rend le corps
compilable **et** fait échouer fort si jamais il est réellement atteint —
au lieu de trier faux. Coût nul au runtime (jamais exécuté par
construction), gain : une régression de routage devient un abort
diagnosticable, pas un tableau silencieusement désordonné.

---

### [S3-002] sortkey.rs:68 — `peel_hash_key()` réutilisé pour la clé de tri : peel emprunté à `hash_key`, à valider pour `sortKey`
```rust
let arg_ty = args[0].ty.peel_hash_key().clone();
```
`sortKey` réutilise le predicat d'épluchage d'ownership de `hash_key`
(`peel_hash_key`), justifié dans le doc (`:66-67`) comme « même ABI que la
valeur nue, même peel que `compare`/`hash_key` ». C'est plausible (les
trois opèrent sur un opérande scalaire par valeur), mais `peel_hash_key`
est nommé pour *hash_key* : si son ensemble de wrappers épluchés diverge
un jour des besoins de `sortKey` (p.ex. un wrapper d'ownership que
`hash_key` accepte mais que la clé de tri ne devrait pas), la dépendance
de nom masque le couplage. Le type épluché **détermine le backend**
(`match arg_ty`), donc un peel incorrect route vers le mauvais transform.

**Pourquoi S3 :** pas de bug observé — le peel est vraisemblablement
identique pour les deux ; c'est un couplage implicite par un helper mal
nommé (esprit CONV-016 : la sémantique doit être dans le type/nom, pas
implicite).

**Correction :** soit renommer en un peel partagé neutre
(`peel_scalar_key` / `peel_ownership`) explicitement partagé par
`hash_key`/`compare`/`sortKey`, soit un test verrouillant que les trois
builtins épluchent le même ensemble de wrappers, pour qu'une divergence
future rougisse. **(à confirmer)** que `peel_hash_key` couvre exactement
les wrappers pertinents pour une clé de tri.

---

### [S4-001] sortkey.rs — `LL_NOOP` en label unique pour chaque op ; -0.0 / +0.0 mappent sur des clés distinctes
Deux nits sans impact fonctionnel :

1. Chaque op (`xor`, `or`, `right_shift`, `select`, `bit_cast`,
   `z_extend`) reçoit `labels::LL_NOOP` comme label (`:91-172`). Cosmétique
   (le label ne survit pas à LLVM), mais rend l'IR `-O0` illisible (toutes
   les temporaires nommées pareil). Les autres builtins utilisent des
   labels dédiés (`labels::ll_*`).

2. `order_preserving` mappe `-0.0` (bits `0x8000…0` → masque all-ones →
   xor → `0x7FFF…F`) et `+0.0` (bits `0` → masque signbit → xor →
   `0x8000…0`) sur des clés **distinctes** : `+0.0` trie strictement après
   `-0.0`. Pour un ordre total de tri c'est inoffensif (les deux zéros
   sont adjacents), mais ce n'est pas l'égalité IEEE `-0.0 == +0.0`. À
   vérifier que `compare` (le sibling dont `sortKey` doit reproduire
   l'ordre) traite lui aussi `-0.0 < +0.0`, sinon micro-incohérence entre
   les deux clés du même type.

**Correction :** labels dédiés pour lisibilité `-O0` ; pour les zéros,
aucune action requise (comportement de tri correct) — juste s'assurer que
`cmp3.rs` est cohérent.

---

## Note

### N-1 — dispatch par `args[0].ty` : type-directed (légitime), pas shape-derived (CONV-001)
`lower_sort_key` choisit son backend par `match arg_ty` sur le **type**
de l'opérande (`:70`), pas sur la *forme* d'un `HirExpr` — c'est du
lowering dirigé par le type, aligné sur `compare`/`hash_key`, et hors du
champ de CONV-001 (qui interdit de re-dériver un **fait de forme** stampé
par sema). Le type concret vient de la passe d'instanciation sema. Aucun
`fn(&HirExpr) -> bool/Option/u64` : pas de violation. Noté pour écarter
un faux positif d'audit.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | sortkey.rs:78 | arm non-radix rend `0` → tri faux silencieux si le routage régresse | abort en code mort (`emit_panic_msg` + `undef`) au lieu de `0` |
| S3-002 | 🟡 S3 | sortkey.rs:68 | `peel_hash_key` réutilisé, couplage implicite par nom | peel partagé neutre + test de parité des wrappers |
| S4-001 | 🔵 S4 | sortkey.rs:91+ | `LL_NOOP` partout ; -0.0/+0.0 clés distinctes | labels dédiés ; vérifier cohérence zéros avec `compare` |
| N-1 | note | sortkey.rs:70 | dispatch type-directed, hors CONV-001 | RAS (faux positif écarté) |

**Verdict de la passe :** le transform (flip de signe entier, bit-transform
float order-preserving, NaN-last, largeurs f32/f64) est **correct** et
l'implémentation est propre (tout via `cg.ir()`, downcasts fallibles, pas
de builder brut, pas de `into_*_value()` paniquant). Le seul point qui
mérite action est **S3-001** : la sentinelle `0` en code mort **masque**
une régression de routage au lieu de la faire éclater — un abort serait
fidèle à « fail loud » sans coût runtime. À confirmer côté sema : (a) le
`match type T` de `sort()` ne peut jamais router un `T` non-radix vers le
radix, (b) `peel_hash_key` couvre exactement les wrappers d'une clé de
tri.
