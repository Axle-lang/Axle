# Codegen bugs — Array alloc/fill/repeat

**Date:** 2026-06-29

**Lens:** Deep bug hunt sur le codegen d'allocation / fill / repeat / init des tableaux
(`hir_codegen/aggregates/array/{alloc,fill,repeat,init}.rs` + `array_storage.rs`).
Recherche ciblée : off-by-one sur le nombre d'éléments, largeur d'octet du memset
(le `scalar_byte_size` signalé qui ne gère pas `PointerType` → memset/align faux),
bornes de la boucle de remplissage, longueur init-list vs longueur déclarée, stride
d'élément, tableaux de longueur nulle, sur-écriture / sous-écriture du buffer.
Contrainte : audit de consolidation, **aucune édition**, citations `fichier:ligne` réelles,
le contrat de test n'est jamais touché, marquage `(à confirmer)` quand l'invariant sema
n'a pas été lu de bout en bout.

---

## Résumé

**Verdict : aucune corruption mémoire *confirmée* sur HEAD** — les chemins d'allocation
et de remplissage restent cohérents tant que les invariants sema actuels tiennent
(comptes non-négatifs, `StackAlloca`/`Calloc` réservés aux fills byte-replicables/zéro,
longueur de littéral = longueur déclarée). Le sweep a en revanche mis au jour **plusieurs
gardes latentes manquantes et un noyau de drift SSOT** qui transforment une dérive sema —
ou l'ajout d'un type entier non-puissance-de-deux — en sur/sous-écriture silencieuse.

L'hypothèse de la lens (« `scalar_byte_size` ne gère pas `PointerType` → memset corrompu »)
**ne tient pas comme corruption** : la *longueur* du memset retombe toujours sur
`elem_ty.size_of()` (= 8 pour un pointeur, correct). Le seul effet réel est (a) le fast-path
de const-fold non pris pour les tableaux de pointeurs (constexpr `ptrtoint` qui pollue l'IR
à -O0) et (b) un hint `align` = 1 au lieu de 8 (sous-alignement → toujours *sûr*, juste
moins vectorisable). C'est donc un défaut **perf + drift SSOT**, pas un memory-safety.
Le vrai danger est ailleurs (voir F-02, F-03, F-05).

Points saillants :

- **F-01** — `scalar_byte_size` (fill) et `static_size_bytes` (alloc) sont deux tables de
  tailles divergentes pour le *même* sous-système ; la première oublie pointeurs et `half`.
  → perf + canal de drift (doublon, voir §Doublons).
- **F-02** — Le commentaire `// SAFETY:` de `init.rs` **affirme un invariant faux**
  (« alloca typé `[elements.len() x T]` ») alors que l'alloca est typé sur la longueur
  *déclarée* de `array_ty`. Une divergence longueur-littéral / longueur-déclarée ⇒ GEP OOB.
- **F-03** — Le bras `Calloc` de `repeat.rs` **ne vérifie pas** que le fill est nul, contrairement
  au bras `StackAlloca` qui valide `byte_replicable`. Si sema stampe `Calloc` pour un fill
  non-nul → tableau zéro silencieux (miscompile).
- **F-05** — `static_size_bytes` utilise `div_ceil(8)` : pour une largeur non-puissance-de-deux
  (i24/i48…) il **sous-dimensionne** le buffer face au stride ABI de `[N x iK]` → OOB latent.

---

## Findings

### F-01 — `scalar_byte_size` ignore `PointerType` et `half` : fast-path raté + align sous-évalué
**Fichiers :** `fill.rs:129-161` (def), utilisé en `fill.rs:87` (align) et `fill.rs:89-92`
(branche const-fold) ; à comparer à `alloc.rs:376-404` (`static_size_bytes`).
**Sévérité : S3 (perf/qualité, non-fatal).**

`scalar_byte_size` ne reconnaît que les entiers `{1,8,16,32,64}` et `f32/f64` ; tout le reste
(pointeur, `half`, `i128`, largeurs non standard) → `None`. Conséquences sur le chemin memset :

1. `fill.rs:89` — la branche de const-fold `if let (Some(c), Some(s)) = (count.get_zero_extended_constant(), scalar_byte_size(elem_ty))` n'est **pas** prise pour un tableau de pointeurs même à compte constant ; on tombe dans le chemin `elem_ty.size_of()` (`fill.rs:98-116`) qui émet le constexpr `mul (i64 ptrtoint (ptr getelementptr (T,null,1) to i64), i64 N)` — exactement la pollution IR que le reste du fichier s'évertue à éviter. Perf à -O0, pas de bug.
2. `fill.rs:87` — `align = scalar_byte_size(elem_ty).unwrap_or(1)` ⇒ `align = 1` pour un tableau de pointeurs, alors que le buffer est *taggé* `align(8)` par `attach_alloc_align` (`alloc.rs:171-181`, via `static_size_bytes` qui rend 8). Sous-alignement ⇒ **sûr** (LLVM ne peut que moins bien élargir le memset en stores vectoriels).

**Pourquoi ce n'est PAS la corruption suggérée par la lens :** la *longueur* du memset, dans le
chemin non-const, vient de `elem_ty.size_of()` (= taille ABI réelle, 8 pour un pointeur), pas de
`scalar_byte_size`. Buffer (`count * static_size_bytes` = `count*8`) et memset (`count*size_of` =
`count*8`) coïncident. Pas de sur/sous-écriture.

**Fix proposé :** étendre `scalar_byte_size` pour rendre `Some(8)` sur `PointerType(_)` et
`Some(2)` sur `half`, ou mieux — unifier avec `static_size_bytes` (voir §Doublons). Gain : le
fast-path et l'align correct reviennent pour les tableaux de pointeurs (très fréquents :
`Class[N](null)`).

---

### F-02 — `init.rs` : commentaire `// SAFETY:` affirmant un invariant faux → OOB latent
**Fichier :** `init.rs:33-35` (commentaire), `init.rs:19-22` (typage alloca),
`init.rs:36-44` (GEP `[0, i]` + store).
**Sévérité : S2 si la divergence est atteignable, sinon S3 (garde latente).** `(à confirmer)`.

L'alloca est typé sur `array_ty` *déclaré* :
```
let llvm_ty = cg.mcg.type_mapper.map(array_ty)?;   // init.rs:19  → [N_déclaré x T]
let arr_ty  = llvm_ty.into_array_type();            // init.rs:22
```
La boucle stocke `elements.len()` slots avec un GEP `[0, i]`, `i ∈ 0..elements.len()` (`init.rs:25-44`).
Or le `// SAFETY:` (`init.rs:33-35`) justifie l'in-bounds par :

> « the alloca was typed `[elements.len() x T]`, so the `[0, i]` GEP addresses an in-bounds slot »

**C'est factuellement faux** : l'alloca est typé `[N_déclaré x T]`, *pas* `[elements.len() x T]`.
La borne réelle du GEP est `N_déclaré`, pas `elements.len()`. Si jamais
`elements.len() > N_déclaré` (littéral plus long que le type déclaré du site), le GEP `[0, i]`
avec `i ≥ N_déclaré` adresse **hors du backing storage** → store OOB silencieux (pas de garde
de bornes sur ce chemin d'écriture interne).

Aujourd'hui un littéral `[a,b,c]` synthétise `array_ty` avec `N = elements.len()`, donc la
divergence n'arrive pas `(à confirmer côté sema : la longueur de `array_ty` passée à
`array_init` est toujours dérivée de `elements.len()`)`. Le défaut est donc **latent** : le
`// SAFETY:` viole CONV-030 (justification concrète mais *erronée*), et masque le vrai invariant
porteur (« sema garantit `array_ty.len == elements.len()` »). Un refactor qui ferait porter à
`array_ty` une longueur déclarée fixe (ex. `T[5] x = [1,2,3]` partiellement initialisé)
ouvrirait l'OOB sans qu'aucune garde ne le rattrape.

**Fix proposé :** corriger le `// SAFETY:` pour citer le vrai invariant (longueur de `array_ty`
= `elements.len()`, stampée par sema), **et** ajouter un `debug_assert_eq!(arr_ty.len() as usize,
elements.len())` en tête de boucle pour transformer une future divergence en panic de debug
plutôt qu'en OOB silencieux.

---

### F-03 — Bras `Calloc` sans garde « fill nul » : défense asymétrique vs `StackAlloca`
**Fichier :** `repeat.rs:61-70` (bras `LibcCalloc | HugeCalloc`), à comparer à
`repeat.rs:50-60` (bras `StackAlloca`).
**Sévérité : S2 (miscompile silencieux si drift sema), défensif.**

Le bras `StackAlloca` se protège : il appelle `byte_replicable_fill_byte` et **échoue
bruyamment** (`internal_err(ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL)`, `repeat.rs:51-52`)
si le fill n'est pas byte-replicable. Le bras `Calloc`, lui, ne vérifie **rien** : il appelle
`try_calloc_buffer` et **n'appelle jamais** `fill_heap_buffer_with` (`repeat.rs:66-69`). Il
suppose, sans assertion, que le fill est *exactement zéro* (c'est tout ce que `calloc` produit).

Le contrat « sema ne stampe `Calloc` que pour un fill nul » est réel mais **non documenté au
site codegen** (le commentaire `repeat.rs:62-65` ne parle que du tier/free, pas du zéro) et
**non vérifié**. Si `alloc_routing` stampait un jour `LibcCalloc` sur `i32[N](5)`, codegen
rendrait un tableau **zéro** au lieu de cinq, sans diagnostic — la pire classe de drift
(CONV-001 : IR qui diverge des sémantiques vérifiées, sans erreur).

Note connexe : `v` est lowered (`repeat.rs:46-47`) puis **inutilisé** sur ce bras (ses
effets de bord sont émis — correct si le littéral zéro en a, ce qu'il n'a pas — mais la valeur
est jetée). Pas un bug, mais confirme que rien ne relie `v` au choix calloc.

**Fix proposé :** ajouter `debug_assert!(byte_replicable_fill_byte(cg, v).and_then(|b| b.get_zero_extended_constant()) == Some(0), "calloc tier stamped for non-zero fill")` en tête du bras, et documenter l'invariant zéro dans le commentaire — symétrie avec le bras `StackAlloca`.

---

### F-04 — Divergence `sext` (alloc) vs `zext` (fill) sur l'extension du compte dynamique
**Fichier :** `alloc.rs:301-307` (`build_int_s_extend`) vs `fill.rs:102-106`
(`build_int_z_extend_or_bit_cast`).
**Sévérité : S3 (couplage fragile ; corruption évitée par le trap d'alloc).** `(à confirmer)`.

Pour un compte dynamique 32-bit, le chemin malloc l'**étend en signe** :
```
count_i64 = if 64-bit { count_v } else { build_int_s_extend(count_v, i64) }  // alloc.rs:301-307
total     = emit_checked_total_bytes(cg, count_i64, size_v, None)            // alloc.rs:319-320  (trappe sur overflow)
```
Le chemin fill l'**étend en zéro** :
```
count_i64   = build_int_z_extend_or_bit_cast(count, i64)   // fill.rs:102-106
total_bytes = build_int_mul(count_i64, elem_size)          // fill.rs:107-110  (pas de garde overflow)
memset(buffer, align, byte, total_bytes)                   // fill.rs:113-115
```
Pour un compte 32-bit dont le bit 31 est positionné (compte négatif en signé), les deux
interprétations diffèrent : alloc → valeur négative géante → `count*size` overflow →
`emit_checked_total_bytes` **trappe** `(à confirmer : le helper émet bien un trap/abort runtime
avant tout accès)` ; fill → +2³¹ éléments. Le buffer serait alloué *plus petit* (trappé) que ce
que le memset veut écrire → sur-écriture **si le trap n'avait pas lieu**. La sécurité ne tient
donc **que** par le trap d'alloc, qui s'exécute avant le fill (même si codegen émet les deux,
l'abort runtime précède l'accès). Couplage implicite, non documenté, fragile : relâcher le trap
de `emit_checked_total_bytes` rouvre l'OOB.

Pour un compte non-négatif (cas nominal, sema rejette les comptes négatifs littéraux) ou un
compte déjà 64-bit, `sext == zext` (no-op) → identiques, aucun problème.

**Fix proposé :** aligner l'extension — soit fill passe à `sext` (cohérent avec alloc), soit les
deux passent par un helper unique d'extension de compte. Documenter que la sûreté du fill dépend
du trap d'overflow d'alloc.

---

### F-05 — `static_size_bytes` (`div_ceil(8)`) sous-dimensionne les largeurs non-puissance-de-deux
**Fichier :** `alloc.rs:381-386` (bras `IntType` de `static_size_bytes`).
**Sévérité : S3 latent (OOB conditionné à l'ajout d'un type entier non-standard).** `(à confirmer)`.

```
IntType(t) => { let bits = t.get_bit_width(); Some(bits.div_ceil(8) as u64) }
```
Pour un `iK` non-puissance-de-deux (i24 → 3, i48 → 6), `div_ceil(8)` rend la taille *empaquetée*,
**inférieure** à la taille d'allocation ABI que LLVM donne à `[N x iK]` (i24 occupe 4 octets de
stride, i48 occupe 8). Le buffer serait alloué `count * 3` octets mais indexé avec un stride de 4
(GEP typé `[N x i24]`, cf. `memory.md:111-115`) → l'élément `N-1` à l'offset `(N-1)*4` dépasse les
`count*3` octets ⇒ **OOB**. Le bras `StackAlloca` (`alloc.rs:80`) et l'align (`alloc.rs:90`)
souffrent du même biais.

Axle n'expose aujourd'hui que `i8/i16/i32/i64` (+ `bool`→`i8`), toutes puissances de deux, pour
lesquelles `div_ceil(8)` == stride ABI — donc **pas de bug actif** `(à confirmer : aucun type
entier non-standard n'atteint ce codegen)`. C'est une **landmine** : l'ajout d'un `i24`/`i48`
(SIMD packé, bitfields) déclencherait l'OOB sans avertissement.

**Fix proposé :** remplacer `div_ceil(8)` par la taille d'allocation ABI (puissance de deux
supérieure, ou interroger la datalayout) ; ou interdire explicitement les largeurs non-standard
en amont. Idéalement, unifier avec `scalar_byte_size` qui, lui, rejette déjà tout hors
`{1,8,16,32,64}` (`fill.rs:139-145`) — la table d'alloc est *plus permissive et moins correcte*
que la table de fill.

---

### F-06 — `emit_memset_fill` : `saturating_mul` vs `checked_mul` d'alloc
**Fichier :** `fill.rs:93` (`c.saturating_mul(s)`) vs `alloc.rs:232` (`elem_size_const.checked_mul(count_const)`).
**Sévérité : S3 (robustesse ; corruption évitée par le trap d'alloc).**

Le const-fold du memset sature (`fill.rs:93`) ; l'alloc utilise `checked_mul` et retombe sur le
chemin dynamique trappant en cas d'overflow (`alloc.rs:228-232`). Les deux ne divergent que
lorsque `count * sizeof` dépasse `u64::MAX` — cas où alloc a déjà trappé via le chemin dynamique,
rendant le memst saturé inatteignable. Sûr aujourd'hui, mais même reproche que F-04 : la
non-corruption repose sur un trap distant non explicité au site du fill. Préférer `checked_mul`
+ chemin d'erreur cohérent.

---

### F-07 — Paramètre mort `is_zero_fill` dans `try_stack_alloc_buffer`
**Fichier :** `alloc.rs:50-56` (signature), `alloc.rs:91` (`let _ = is_zero_fill;`),
calculé par l'appelant en `repeat.rs:53-56`.
**Sévérité : S4 (dette/clarté).**

`is_zero_fill` est calculé par l'appelant (`repeat.rs:53-56`) et **ignoré** dans
`try_stack_alloc_buffer` (`alloc.rs:91`, « both branches collapse to the same memset call
today »). Argument booléen positionnel mort sur un chemin chaud (frôle CONV-015 : un `bool`
positionnel sans effet). À supprimer ou à utiliser (ex. fold `0` immédiat vs valeur).

---

### F-08 — `init.rs` recharge l'agrégat entier `[N x T]` par valeur
**Fichier :** `init.rs:46-48` (`build_load(llvm_ty, alloca)`).
**Sévérité : S4 (perf, non-fatal).**

Après les stores slot-par-slot, le littéral est rechargé **en entier** comme valeur SSA agrégée.
Pour un grand littéral c'est un load d'agrégat massif (mauvais pour mem2reg/SROA à -O0). Sans
incidence de correction ; noté pour cohérence avec les autres chemins (stack/heap) qui rendent un
pointeur, pas une valeur agrégée.

---

## Responsabilités mal placées

1. **Deux tables de tailles d'éléments dans le même sous-système, à des couvertures
   incohérentes.** `static_size_bytes` (`alloc.rs:376-404`) gère pointeurs (8), `half` (2) et
   les largeurs `div_ceil(8)` ; `scalar_byte_size` (`fill.rs:129-161`) ne gère que
   `{1,8,16,32,64}` + `f32/f64`. Aucune des deux n'est l'autorité : la table d'alloc est *plus
   permissive et moins sûre* (F-05), la table de fill *plus stricte mais incomplète* (F-01). La
   responsabilité « taille statique d'un type LLVM scalaire » devrait vivre **une seule fois**
   (idéalement dans un helper partagé `axle_codegen` ou via la datalayout), consommé par
   l'alloc, le fill et `loops::idiom` (qui partage déjà `scalar_byte_size`, cf. `fill.rs:124-128`).

2. **Le contrat « calloc ⇒ fill nul » vit côté sema sans miroir défensif côté codegen.** Le bras
   `Calloc` (`repeat.rs:61-70`) délègue 100 % à la décision sema sans le `debug_assert` que le
   bras `StackAlloca` possède. La garantie de zéro-fill est une *responsabilité de validation*
   qui devrait au minimum être attestée au site (symétrie de défense entre tiers).

3. **La preuve d'in-bounds du store de littéral est mal attribuée.** Le `// SAFETY:` de
   `init.rs:33-35` attribue l'invariant à la *forme de l'alloca* (« typé `[elements.len() x T]` »)
   alors qu'il appartient à *sema* (« `array_ty.len == elements.len()` »). La justification de
   sûreté pointe la mauvaise source (F-02).

---

## Doublons

| # | Doublon | Sites | Conséquence |
|---|---------|-------|-------------|
| D-1 | **Taille statique d'un type scalaire** calculée par deux fonctions distinctes et divergentes | `alloc.rs:376-404` (`static_size_bytes`) ; `fill.rs:129-161` (`scalar_byte_size`) | Canal de drift : alloc tague `align(8)` un buffer de pointeurs que le fill memst à `align(1)` (F-01) ; alloc accepte `div_ceil` les largeurs que fill rejette (F-05). À fusionner en un SSOT. |
| D-2 | **Classification d'un type flottant** par deux méthodes | `alloc.rs:392-399` (`print_to_string()` → match sur "half"/"float"/"double") ; `fill.rs:147-158` (égalité de contexte `ft == ctx.f32_type()`) | Deux heuristiques pour la même question ; la version `print_to_string` est fragile (dépend du rendu textuel inkwell). Risque de divergence si inkwell change le rendu. |
| D-3 | **Calcul `count * sizeof`** dupliqué avec sémantiques d'overflow opposées | `alloc.rs:232` (`checked_mul` + trap) ; `fill.rs:93` (`saturating_mul`) ; `fill.rs:107-110` (`build_int_mul` non gardé) ; `alloc.rs:319-320` (`emit_checked_total_bytes` gardé) | Quatre façons de calculer la même taille d'octets, dont deux non gardées. La sûreté du fill repose sur le trap d'alloc (F-04/F-06). À canaliser via `emit_checked_total_bytes`. |
| D-4 | **Extension de largeur du compte** en signe vs en zéro | `alloc.rs:301-307` (`sext`) ; `fill.rs:102-106` (`zext`) | Mêmes opérandes, extensions opposées → divergence sur les comptes à bit de signe haut (F-04). |
| D-5 | **GEP in-bounds + `// SAFETY:` de remplissage** | `fill.rs:217-221` (boucle fill, SAFETY correct) ; `init.rs:36-43` (store littéral, SAFETY *incorrect* — F-02) | Même motif de sûreté GEP, mais une seule des deux justifications cite le bon invariant. |

---

## Synthèse priorisée

| Rang | ID | Sévérité | Statut | Action |
|------|------|----------|--------|--------|
| 1 | F-03 | S2 | Défense manquante | Ajouter `debug_assert` zéro-fill + doc au bras `Calloc` (`repeat.rs:61-70`) — symétrie avec `StackAlloca`. Drift sema = tableau zéro silencieux. |
| 2 | F-02 | S2/S3 `(à confirmer)` | `// SAFETY:` faux | Corriger le commentaire (`init.rs:33-35`) pour citer l'invariant sema réel + `debug_assert_eq!(arr_ty.len(), elements.len())`. Latent OOB si longueurs divergent. |
| 3 | F-05 | S3 landmine | Sous-dimensionnement | Remplacer `div_ceil(8)` (`alloc.rs:381-386`) par la taille ABI / interdire les largeurs non-standard. OOB dès qu'un `iK` non-puissance-de-deux apparaît. |
| 4 | F-04 / F-06 | S3 | Couplage fragile | Aligner `sext`/`zext` (F-04) et `saturating`/`checked` (F-06) entre alloc et fill ; documenter la dépendance au trap d'alloc. |
| 5 | F-01 / D-1 / D-2 | S3 | Perf + drift | Unifier `scalar_byte_size` et `static_size_bytes` en un SSOT (gérer pointeur=8, half=2) ⇒ rétablit le fast-path et l'`align` correct des tableaux de pointeurs. |
| 6 | F-07 / F-08 | S4 | Dette | Supprimer/utiliser `is_zero_fill` (`alloc.rs:91`) ; envisager de rendre un pointeur plutôt qu'un agrégat dans `init.rs:46-48`. |

**Note transverse :** aucun finding n'est une corruption *active* sur HEAD — toutes les sur/sous-écritures
possibles sont aujourd'hui bloquées par un invariant sema (comptes non-négatifs, calloc=zéro,
longueur littéral=déclarée) ou un trap runtime d'alloc. Le risque réel est la **fragilité du
couplage** : la sûreté du fill dépend de gardes situées dans l'alloc ou dans sema, jamais
ré-attestées au site du remplissage. Les deux corrections à plus fort levier sont F-03 (garde
calloc) et F-02 (SAFETY honnête), qui transforment un futur drift sema d'un miscompile/OOB
silencieux en une erreur bruyante.
