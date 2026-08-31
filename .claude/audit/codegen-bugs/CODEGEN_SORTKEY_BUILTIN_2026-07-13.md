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
- `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/sortkey.rs` (intégral, neuf)
- `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/mod.rs` (row `SORT_KEY`, arité)
- `crates/3-codegen/axle_codegen_kernel/src/builtins.rs` (`BuiltinDispatcher`)
- appui : `builtins/cmp3.rs` (sibling `compare`, même ordre NaN-last)

---

## Résumé

La transformation est **mathématiquement correcte** sur tous les cas
radix. Entiers signés : sign-extend i64 puis flip du bit 63 — mappe
`[i64::MIN, i64::MAX]` monotone sur `[0, u64::MAX]` (`:102-115`).
`bool`/`char` : zero-extend (déjà unsigned, `:81`). Floats : transform
order-preserving standard (`order_preserving`, `:165-178`) — négatifs
flippent tous les bits (`ashr` sign_pos → masque all-ones), positifs
flippent le seul bit de signe — avec forçage NaN→clé max via
`fcmp uno` + `select` (`:127-136` en f64, `:152-158` en f32), cohérent
avec l'ordre NaN-last de `compare`. Le f32 loge sa clé dans les 32 bits
bas et map NaN→`0xFFFF_FFFF` pour rester le plus grand (`:157`). Tout
passe par `cg.ir()` (aucun builder brut), les downcasts sont fallibles
(`expect_int`/`expect_float`, pas de `into_*_value()` paniquant).

Le seul vrai risque est **la totalité par un `0` neutre** sur un opérande
non-radix (`string`/`User(_)`, `:84-87`) : c'est du code mort *par
conception* (le corps radix n'est jamais appelé pour ces `T`, routé vers
l'introsort par `match type T`), mais si ce routage régresse un jour,
`sortKey` rend `0` pour **tout** élément → le radix les traite tous égaux
→ **tri silencieusement faux** (pas un crash). Un abort en code mort
serait plus sûr qu'un `0` qui miscompile en silence sous régression.

Comptage : **0 S1/S2**, **2 S3**, **1 S4**, **1 note**.

---

## Findings

### [S3-001] sortkey.rs:84-87 — l'arm non-radix rend `0` : une régression du routage `match type T` devient un tri faux silencieux
```rust
// Non-radix operand: dead code (the radix body is never called for
// this `T`). A neutral `0` keeps it compilable; the value is never
// observed. See the module doc.
_ => Ok(cg.ir().const_i64(0).into()),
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

### [S4-001] sortkey.rs:165-178 — -0.0 / +0.0 mappent sur des clés distinctes, là où `compare` les dit égaux
`order_preserving` mappe `-0.0` (bits `0x8000…0` → masque all-ones →
xor → `0x7FFF…F`) et `+0.0` (bits `0` → masque signbit → xor →
`0x8000…0`) sur des clés **distinctes** : en ordre unsigned `-0.0` trie
strictement avant `+0.0`. `compare`, lui, utilise des `fcmp` ordonnés et
suit l'égalité IEEE `-0.0 == +0.0` : `compare(-0.0, 0.0)` rend `0`. Les
deux clés du même type ne décrivent donc pas le même ordre sur les zéros.
Inoffensif pour un tri (les deux zéros sont adjacents et indiscernables à
la lecture), mais c'est une divergence entre deux primitives dont le
contrat est de reproduire le même ordre total.

**Correction :** aucune action fonctionnelle requise ; si la parité des
deux ordres doit être un contrat, la verrouiller par un test qui compare
`sign(compare(a, b))` et l'ordre unsigned de `sortKey(a)` / `sortKey(b)`
sur une table de valeurs incluant les deux zéros et les NaN.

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
| S3-001 | 🟡 S3 | sortkey.rs:87 | arm non-radix rend `0` → tri faux silencieux si le routage régresse | abort en code mort (`emit_panic_msg` + `undef`) au lieu de `0` |
| S3-002 | 🟡 S3 | sortkey.rs:68 | `peel_hash_key` réutilisé, couplage implicite par nom | peel partagé neutre + test de parité des wrappers |
| S4-001 | 🔵 S4 | sortkey.rs:165 | -0.0/+0.0 clés distinctes là où `compare` les dit égaux | test de parité des deux ordres, zéros et NaN inclus |
| N-1 | note | sortkey.rs:70 | dispatch type-directed, hors CONV-001 | RAS (faux positif écarté) |

**Verdict de la passe :** le transform (flip de signe entier, bit-transform
float order-preserving, NaN-last, largeurs f32/f64) est **correct** et
l'implémentation est propre (tout via `cg.ir()`, downcasts fallibles, pas
de builder brut, pas de `into_*_value()` paniquant). Le seul point qui
mérite action est **S3-001** : la sentinelle `0` en code mort **masque**
une régression de routage au lieu de la faire éclater — un abort serait
fidèle à « fail loud » sans coût runtime. Le routage de `sort()`
(`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`, `match type T`
sur `i8|i16|i32|i64|bool|char|f32|f64`) envoie bien tout autre `T` à
l'introsort. Reste ouvert : `peel_hash_key` est nommé et documenté pour
`hash_key` alors que trois builtins l'appellent, sans test de parité.
