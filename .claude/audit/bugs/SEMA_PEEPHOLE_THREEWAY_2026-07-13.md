# Sema bugs — Peephole three-way (`compare(a,b) <OP> 0` → `a <OP> b`)

**Date:** 2026-07-13

**Lens:** Chasse aux bugs sur la passe peephole three-way
(`hir_passes/peephole/three_way.rs`, modifiée récemment) : le fold qui
reconnaît `compare(a, b) <OP> 0` (et le miroir `0 <OP> compare(a, b)`) et le
réécrit en comparaison directe `a <OP> b` pour économiser le lowering 3-way à
-O0. On traque : accès `args[..]` non gardés, divergence de sémantique
(signedness, NaN, char), duplication de node-ids / d'effets, et re-dérivation
d'un fait que sema devrait stamper (CONV-001).

---

## Résumé

Le fichier est **remarquablement sain**. Le fold est défensif là où il faut :
`as_compare_call` exige `call.args.len() == 2` (three_way.rs:89) **avant** tout
`args[0]`/`args[1]` (:52), donc les index sont sûrs. Les exclusions
sémantiques sont correctes et **documentées avec précision** : float exclu
(ordre total NaN-last ≠ IEEE `fcmp`), char exclu (le builtin lowere `char` en
`unsigned`, mais un `CmpBinary` synthétisé serait re-stampé `Signed` →
divergence sur les codepoints ≥ 2³¹), string/bool/user exclus (sema ne lowere
pas d'ordre dessus). `a.ty != b.ty` refuse les types mixtes (:54). Le miroir
flippe l'op correctement (`flip_cmp`, :99-108). La réécriture est un **move**
(les operandes `a`/`b` sont clonés dans le nouveau nœud, l'ancien `Call` est
jeté avec `expr.kind`) → pas de duplication de `HirNodeId` dans l'arbre final.

**Verdict : APPROVED.** Aucun S1/S2. Deux couplages implicites load-bearing à
verrouiller par un test (S3), et deux notes cosmétiques (S4). La correction de
la sprint précédente (fold `compare(a,b) <op> 0`) est solide.

---

## Findings

### [S3] La sûreté de tout le fold repose sur `is_integer()` excluant `char`

**Problème.** Le doc-comment (three_way.rs:110-120) explique longuement
pourquoi `char` doit être exclu : le builtin `compare` lowere `char` en
**unsigned** (`icmp ult`), mais un `CmpBinary` synthétisé est re-stampé
`Signed` par `scalar_signedness` (`Char.scalar_signedness() == Signed`) → le
fold émettrait `icmp slt` et **divergerait** du builtin sur les codepoints
≥ 2³¹. Or la garde réelle est une seule ligne :

```
fn is_directly_comparable(ty: &HirType) -> bool { ty.is_integer() }   // :121-123
```

Toute la correction du fold dépend donc de `HirType::is_integer()` renvoyant
**false** pour `Char`. Ce contrat vit dans un autre fichier (`axle_hir`), sans
aucun test dans `three_way.rs` qui le verrouille. Le jour où `is_integer()`
inclurait `char` (par ex. une refonte qui range `char` parmi les entiers), la
divergence signedness décrite dans le doc **s'activerait silencieusement** —
un miscompile sur les codepoints hauts, sans qu'aucun test de la passe ne
tombe.

**Correction.** Ajouter un test dans `three_way.rs` :
`test_fold_refuses_char_operands` (un `compare(c1, c2) < 0` sur `char` ne doit
**pas** folder), qui casse dès que `is_integer()` changerait de verdict sur
`Char`. Verrouille l'invariant au point de dépendance.

**Réf.** three_way.rs:110-123.

---

### [S3] `signedness` re-dérivé localement — dépend de la ré-stampe post-transform

**Problème.** Le fold calcule lui-même `signedness = unified_ty.scalar_signedness()`
(three_way.rs:66) pour le `CmpBinary` synthétisé, en reproduisant « le témoin
que le `a <OP> b` normal porte ». Le commentaire (:63-65) affirme que
« `scalar_signedness` re-stampe à l'identique après chaque transform ». La
correction repose donc sur le fait que l'analyse `scalar_signedness` **tourne
bien après** ce peephole et **écrase** la valeur posée ici.

Si l'ordonnancement des passes plaçait un jour ce peephole **après** la
dernière exécution de `scalar_signedness`, la valeur locale deviendrait
load-bearing — et elle est correcte seulement parce que `is_integer()` exclut
`char` (finding précédent). C'est une micro-dérivation d'un fait
(signedness) au sein d'une transform, à la frontière de CONV-001 : bénigne
tant que l'analyse re-stampe, fragile sinon.

**Correction.** Documenter au site l'ordre requis (peephole **avant**
`scalar_signedness`), ou laisser `signedness` à `Default` et compter
explicitement sur la ré-stampe (le rendant non load-bearing). Un test
d'invariant « scalar_signedness runs after peephole » sécuriserait l'ordre.

**Réf.** three_way.rs:62-66 ; cf. `hir_analyses::scalar_signedness`.

---

### [S4] Identité du builtin `compare` par nom seul, sans garde sur la sémantique 3-way

**Problème.** `as_compare_call` valide la cible par
`name_for(id) == Some(fn_name::COMPARE)` + arité 2 (three_way.rs:89). Aucune
vérification que ce `compare` est bien la variante 3-way -1/0/1 attendue
(hypothèse implicite du fold). Tant que `COMPARE` désigne un seul builtin,
c'est exact ; si un jour `compare` était surchargé / réutilisé pour une autre
sémantique, le fold s'appliquerait à tort.

**Correction.** Aucune action tant que `COMPARE` est unique ; le noter comme
hypothèse. Un test « fold n'agit que sur le compare 3-way » documenterait la
frontière.

**Réf.** three_way.rs:82-94.

---

### [S4] Accès `args[0]`/`args[1]` par index — sûr mais implicite

**Problème.** `let (a, b) = (&call.args[0], &call.args[1]);` (three_way.rs:52)
indexe directement. C'est **sûr** car `as_compare_call` a déjà exigé
`args.len() == 2` (:89), mais le lien entre la garde et l'usage est à distance
(deux fonctions). Un refactor qui relâcherait la garde d'arité rendrait ces
index panic-ants (hors du filet `check_no_unwrap`, car un index de slice n'est
pas un `.unwrap()`).

**Correction.** Cosmétique : `if let [a, b] = call.args.as_slice()` rend la
garde d'arité locale et immunise contre un refactor de `as_compare_call`.

**Réf.** three_way.rs:52, :82-94.

---

## Synthèse

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| 1 | S3 | three_way.rs:110-123 | Sûreté du fold suspendue à `is_integer()` excluant `char`, non testé ici | Test `refuses_char_operands` verrouillant l'invariant |
| 2 | S3 | three_way.rs:62-66 | `signedness` re-dérivé, dépend de la ré-stampe post-transform (frontière CONV-001) | Documenter l'ordre / laisser à `Default` + test d'ordre |
| 3 | S4 | three_way.rs:82-94 | Identité `compare` par nom seul, pas de garde sémantique 3-way | Hypothèse à noter / test de frontière |
| 4 | S4 | three_way.rs:52 | `args[0/1]` par index (sûr via garde distante) | `if let [a, b] = …` pour localiser la garde |

**Aucun bug de correction actif.** Le fold est mathématiquement correct sur son
domaine (entiers, mêmes types), avec des exclusions justes et bien
argumentées, et sa réécriture ne duplique ni node-id ni effet. Le seul travail
est de **verrouiller par des tests** les deux invariants inter-fichiers dont il
dépend (`is_integer()` ∌ `char`, `scalar_signedness` après le peephole) — pour
qu'une évolution lointaine ne réactive pas la divergence signedness que le doc
décrit déjà.
