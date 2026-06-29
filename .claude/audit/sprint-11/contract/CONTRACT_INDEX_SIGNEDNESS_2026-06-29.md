# Contrat sema↔codegen — Signedness d'index

**Date:** 2026-06-29
**Lens:** Contrat de *signedness / non-négativité d'index*. Sema stampe
`idx_signedness` (`HirIndexExpr` / `HirLValue::Index`) et `signedness`
(`HirRangeBinary`) ; codegen lit ces champs pour choisir `zext`/`sext`
(GEP) et `ULT/ULE`/`SLT/SLE` (boucle range), et `BoundsCheckPolicy` pour
émettre — ou non — le garde-fou `icmp uge`. On audite (a) la
**complétude** : toute forme indexable reçoit-elle un stamp ? et (b) le
**drift** : codegen re-dérive-t-il la signedness/non-négativité au lieu
de lire le champ ? avec un œil sur le gap `static_buf_count` Param-vs-Local.

---

## Résumé

Le contrat est **fondamentalement sain**. Les trois témoins ont des
`Default` conservateurs (`Signed` / `Checked` / `MixedSigned`,
`axle_hir/src/expr/signedness.rs:16,33,46`, verrouillés par
`test_*_defaults_to_*`), la preuve de non-négativité est mono-passe et
value-flow-blind (toute écriture démote — `nonneg.rs:18-23,154-181`), et
**codegen ne re-dérive rien** : `gep.rs:73` lit le paramètre
`idx_signedness`, `range.rs:113` lit `range.signedness`, aucun
`fn(&HirExpr)->bool` de signedness côté codegen (CONV-001 respecté). La
robustesse-clé : le garde `Checked` émet un **unique `icmp uge`**
(`gep.rs:166-176,280-285`) qui rattrape même un index négatif mal-stampé
`KnownNonNeg` (le `zext` d'un i32 négatif reste ≥ 2³¹ > toute longueur
réelle → trap). Donc le seul scénario OOB serait `Elided` + index
réellement négatif, ce qui exige une **preuve d'élision non saine** —
hors périmètre strict de cette lens (autre contrat), mais signalé.

Aucune trouvaille **S1**. Les trouvailles sont :
- **S2** : aucune (le contrat ne présente pas de trou OOB sous la lens).
- **S3** : propagation morte/trompeuse de `range.signedness` dans
  `auto_vectorize` (lue *avant* le stamp), et régression perf
  systématique sur la queue scalaire vectorisée.
- **S4** : asymétrie preuve-bounds (riche) vs preuve-nonneg (pauvre)
  ⇒ `zext` raté sur le motif `if i>=0 && i<n { arr[i] }` ; preuve
  type-aveugle (justifiée par l'absence de types non signés) ; corps de
  lambda potentiellement non re-walkés (à confirmer) ; gap
  `static_buf_count` Param (bénin pour cette lens).

---

## Matrice de couverture

### Source d'index → `idx_signedness` → consommateur GEP

| Source de l'index `idx` | Stamp sema (`stamp.rs`) | Consommateur codegen | Correct ? |
|---|---|---|---|
| Littéral ≥ 0 | `KnownNonNeg` (`stamp.rs:68`) | `zext` (`gep.rs:86-90`) | ✓ |
| Littéral < 0 | `Signed` | `sext` + garde `uge` trap | ✓ (+ E0294 `bounds/mod.rs:91`) |
| Local seedé (init litt. ≥0, aucune écriture) | `KnownNonNeg` (via `nonneg.rs:44-47`) | `zext` | ✓ |
| Local seedé puis écrit (`Assign`/`Compound`/`IncDec`/`&l`) | `Signed` (démote `nonneg.rs:154-181`) | `sext` | ✓ |
| Induction `for i of (litt≥0)..hi` | `KnownNonNeg` (seed `nonneg.rs:51-58`) | `zext` | ✓ |
| Induction `for i of n_vec..hi` (post-vectorize) | `Signed` (perte de seed, voir S3-b) | `sext` | ✓ mais perf |
| Param brut (`Param(_)`) | `Signed` toujours (`stamp.rs:66-71`, test l.122) | `sext` + garde | ✓ conservateur |
| Expr arith/field/call (`i+1`, `b[i]`, `f()`) | `Signed` (`idx_is_nonneg` → `_ => false`) | `sext` + garde | ✓ conservateur |
| Écriture nichée dans lvalue (`arr[i=-1]`, `arr[i++]`) | démote (`nonneg.rs:140-150`) | `sext` | ✓ (locké `nonneg.rs:433,452`) |
| `Char` / `Bool` comme index | rejeté (`access.rs:293-299`) | n/a | ✓ gate type |
| Index de type non signé | **N/A** : pas de type non signé (`ty/mod.rs:68-71`) | — | ✓ par construction |
| `Ptr<T>` brut indexé (`unsafe`) | `Signed` (ou `KnownNonNeg` si litt≥0) | GEP plat, non gardé | ✓ (`sext` = bonne arith ptr) |
| Index interne à un `Lambda` | défaut `Signed` si non lifté (à confirmer) | `sext` | ✓ conservateur |

### Range → `signedness` → prédicat de boucle

| Forme `lo..hi` | Stamp (`stamp.rs:31-37`) | `range.rs` | Correct ? |
|---|---|---|---|
| `litt≥0 .. litt≥0` (`[=]`) | `BothNonNeg` | `ULT`/`ULE` (`range.rs:252-257`) | ✓ |
| Une borne non-littérale (`0..n`, `a..b`) | `MixedSigned` | `SLT`/`SLE` | ✓ conservateur |
| `litt<0 .. _` | `MixedSigned` | `SLT`/`SLE` | ✓ |

### Receiver → `BoundsCheckPolicy` → garde

| Receiver | Politique (`bounds/mod.rs`) | Garde codegen (`gep.rs:166-176`) | Correct ? |
|---|---|---|---|
| Tableau statique `T[N]`, `0≤idx<N` prouvé | `Elided` (l.103) | aucun garde, GEP `inbounds [N×T]` | ✓ |
| Tableau statique, index improuvable | `Checked` (l.106) | `uge` vs `N` (du type) | ✓ |
| Tableau dynamique `T[]` | `Checked` | `uge` vs `length` (header `-8`) | ✓ |
| Buffer heap const-count, **Local** (`static_buf_count`) | `Checked` | `uge` vs `N` (`gep.rs:167-171`) | ✓ |
| Buffer heap const-count, **Param** | `Checked` | `static_buf_count`=None ⇒ pas de garde-N (voir S4-d) | ⚠ à confirmer |
| `HeapOwned<T>` scalaire indexé en ptr | `Checked` (`_ =>`, `bounds/mod.rs:74`) | **non gardé** (par design, `gep.rs:155-160`) | ✓ documenté |

---

## Findings

### [S3] — **crates/axle_sema/src/hir_passes/auto_vectorize/mod.rs:256 + emit.rs:219** — propagation morte/trompeuse de `range.signedness`

**Problème.** `analyze` capture `range_signedness: range.signedness`
(mod.rs:256) et `emit_scalar_tail` ré-émet le `RangeBinary` de la queue
avec `signedness: plan.range_signedness` (emit.rs:219). Or
`auto_vectorize` s'exécute en **Stage 4** (`run_post_check`,
`pipeline.rs:289-295`, appelé par `orchestrate.rs:201`) — donc **avant**
`index_signedness` qui ne tourne qu'en Stage 5 (`run_analyses`,
`orchestrate.rs:202` ; ordre confirmé `hir_analyses/mod.rs:125→131`). À
cet instant `range.signedness` vaut encore le `Default` `MixedSigned` :
la valeur copiée est un placeholder.

**Pourquoi.** Le stamp `index_signedness::run` (Stage 5) re-walke tout
`f.body` via `IndexStamper` (`stamp.rs:11-14`, `HirVisitMut`) et
**ré-écrit** le `signedness` de tout `RangeBinary` rencontré, queue
scalaire vectorisée comprise. La propagation d'`auto_vectorize` est donc
**écrasée** : inoffensive en correction, mais elle donne la fausse
impression que la vectorisation *préserve* une signedness calculée, alors
qu'elle recopie un défaut. C'est un smell anti-drift (un champ lu avant la
passe qui le peuple) — exactement le genre d'illusion que CONV-001 veut
éviter.

**Correction.** Soit supprimer `range_signedness` de `VectorPlan` et
émettre `RangeSignedness::default()` dans `emit_scalar_tail` (le stamp
re-calculera) avec un commentaire « re-stampé en Stage 5 », soit déplacer
`index_signedness` *avant* `auto_vectorize` (déconseillé : casse le
contrat « analyses read-only après transforms »). La première option est
la plus propre.

**Réf.** `mod.rs:169,256` ; `emit.rs:215-220` ; `pipeline.rs:289-295` ;
`orchestrate.rs:201-202` ; `hir_analyses/mod.rs:125-132`.

### [S3] — **crates/axle_sema/src/hir_passes/auto_vectorize/emit.rs:207-234** — régression `zext`→`sext` sur la queue scalaire

**Problème.** Avant vectorisation, `for i of 0..hi` seede l'induction `i`
non-négative (`nonneg.rs:51-58`, `lo` littéral 0). Après vectorisation,
`emit_scalar_tail` réécrit la même `LocalId` `plan.induction`
(emit.rs:224) sur un range `n_vec..hi` dont `lo = n_vec` est une
expression arithmétique (`emit.rs:217`, `build_n_vec` l.236+), **non
littérale**. Le seed `nonneg.rs:54` (`literal_nonneg(&r.lo)`) échoue donc
au re-passage Stage 5 ⇒ `i` quitte le set non-négatif ⇒ tous les
`arr[i]` du corps cloné de la queue passent `KnownNonNeg`→`Signed`.

**Pourquoi.** Codegen émet alors `sext` au lieu de `zext`
(`gep.rs:86-93`), perdant la forme unsigned canonique que SCEV /
IndVarSimplify attendent (exactement l'anti-pattern décrit
`gep.rs:50-55`). **Correction-safe** : la queue reste `Elided` (range
⊂ `[0,hi)`) et `i ≥ 0` à l'exécution, donc `sext` d'une valeur positive
< 2³¹ est exact ; pur coût perf sur le reste scalaire d'une boucle déjà
vectorisée.

**Correction.** Si l'on veut préserver l'optimisation : étendre le
seeding `nonneg` pour reconnaître `n_vec = lo + k*width` comme non-négatif
quand `lo` l'est (forme affine produite par `build_n_vec`), ou faire
ré-émettre `auto_vectorize` une induction *fraîche* pour la queue et
laisser `loop_unroll`/SCEV gérer. Faible priorité.

**Réf.** `emit.rs:204-234,236+` ; `nonneg.rs:51-58` ; `gep.rs:50-93`.

### [S4] — **crates/axle_sema/src/hir_analyses/index_signedness/stamp.rs:66-72 vs bounds/mod.rs:78-107** — asymétrie preuve-nonneg / preuve-bounds

**Problème.** `idx_is_nonneg` (stamp.rs:66-72) ne prouve `≥0` que pour un
littéral ≥0 ou un local du set `nonneg` (seedé uniquement par init
littéral / induction `for-of` à `lo` littéral). À l'inverse,
`check_index_access` prouve `0≤idx<N` depuis un `BoundsScope` bien plus
riche (gardes `if i>=0 && i<n`, `constrain_lo/hi`, bind for-of —
`bounds/mod.rs:78-103`, `propagate.rs`). On obtient donc fréquemment
`check == Elided` **et** `idx_signedness == Signed` sur le même accès.

**Pourquoi.** `Elided`+`Signed` est **correct** (sema a prouvé `idx≥0`,
le `sext` d'une petite valeur positive est exact, GEP `inbounds` tient),
mais c'est un `zext` raté : le motif idiomatique `if (i>=0 && i<n)
arr[i]` perd la canonicalisation unsigned SCEV alors que l'info `i≥0`
existe déjà dans le `BoundsScope`. Le fait « non-négatif » est calculé
deux fois, à deux endroits, avec deux puissances différentes — un
demi-drift (sources divergentes pour un même fait).

**Correction.** Faire dériver `idx_signedness` du même `BoundsScope` au
lowering (où l'info est vive), comme l'est déjà `BoundsCheckPolicy` :
quand `check_index_access` prouve `lo≥0`, stamper `KnownNonNeg` sur le
même `HirIndexExpr` plutôt que de laisser une passe Stage 5 plus pauvre
re-trancher. Cela unifie les deux preuves en un seul point (SSOT du fait
« ≥0 ») et supprime l'asymétrie. Priorité moyenne (perf, non correction).

**Réf.** `stamp.rs:56-72` ; `bounds/mod.rs:50-108` ;
`collections.rs:213-233` ; `signedness.rs:20-35`.

### [S4] — **crates/axle_sema/src/hir_analyses/index_signedness/stamp.rs:66-72** — preuve type-aveugle (justifiée, à documenter)

**Problème.** La preuve `idx_is_nonneg` ne consulte **jamais** le type
statique de l'index ; un type intrinsèquement non négatif n'est pas
reconnu non négatif. Dans un langage à types non signés, un index `u8`
valant `200` mal-stampé `Signed` produirait un `sext` → i64 négatif →
miscompile.

**Pourquoi (innocenté).** Axle **n'a pas de types entiers non signés**
(`ty/mod.rs:68-71` : seuls `I8/I16/I32/I64`), et `Char`/`Bool` (seuls
types « toujours ≥0 ») sont **rejetés comme index** par
`require_integer_index` (`access.rs:293-299`). Le scénario de
sur-extension d'un bit de poids fort sur valeur non signée est donc
**impossible par construction**. La preuve value-flow type-aveugle est
suffisante *uniquement* à cause de cette absence ; c'est une dépendance
implicite non documentée.

**Correction.** Ajouter une note dans le `//!` de
`index_signedness/mod.rs` (et `signedness.rs`) : « la preuve ignore le
type car le langage n'a pas d'entiers non signés ; si un type non signé
est introduit, `idx_signedness` devra forcer `KnownNonNeg`/`zext` sur sa
seule base type, indépendamment du value-flow ». Empêche un futur ajout de
type non signé d'ouvrir un trou silencieux.

**Réf.** `stamp.rs:66-72` ; `ty/mod.rs:68-76` ; `access.rs:288-300`.

### [S4] — **crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:119-122** — gap `static_buf_count` Param (bénin sous cette lens)

**Problème.** `static_buf_count` n'est lu que pour
`HirExprKind::Local(id)` (gep.rs:119-122) ; pour un `Param` receiver il
vaut `None`. Un buffer heap à compte constant passé en paramètre ne
recevrait donc ni le GEP typé `[N×T]` ni le garde const-`N` que son
équivalent local obtient.

**Pourquoi (bénin pour la signedness).** (1) Les **tableaux statiques**
`T[N]` en paramètre passent par `direct_array`
(`receiver.ty.peel_array()` filtré `Static`, gep.rs:130-138), pas par
`static_buf_count` — ils gardent GEP typé + garde-N. (2) Les **tableaux
dynamiques** `T[]` en paramètre passent par `is_dynamic_array`
(gep.rs:172-175) → garde sur `length` du header. (3) Reste le
`HeapOwned<T>` scalaire indexé en ptr brut : **délibérément non gardé**
(documenté gep.rs:155-160), et `sext` y est le bon choix (arith ptr).
Donc **aucun trou OOB de signedness** ; juste une asymétrie latente : un
buffer const-count *peut-il même atteindre un paramètre* ? Les params ne
portent que `T[]` dynamique ou des wrappers pointeur, jamais
`static_buf_count` (champ `HirLocal` seulement). **À confirmer** qu'aucune
forme de param ne perd ainsi un garde qu'un local aurait eu.

**Correction.** Si la confirmation révèle un cas réel : porter
`static_buf_count` sur `HirParameter` (passe d'analyse), ou stamper la
longueur const sur le `HirIndexExpr` lui-même (fait lisible par codegen
sans dépendre du porteur Local/Param). Sinon : note d'invariant
documentant que les params ne portent jamais de compte const inline.

**Réf.** `gep.rs:119-176` ; `receiver.rs:48-67` (chemin Param) ;
`signedness.rs:25-35`.

### [S4] — **crates/axle_hir/src/visitor/visit_mut.rs:210 + nonneg.rs:311** — corps de lambda non descendus (à confirmer)

**Problème.** `walk_hir_expr_mut` traite `HirExprKind::Lambda(_)` comme
une feuille sans descente (visit_mut.rs:200-212), et le collecteur
non-nég l'ignore aussi (`nonneg.rs:310-312`). Si les lambdas **ne sont
pas liftées** dans `program.functions` avant le Stage 5, les
`HirIndexExpr` / `HirRangeBinary` internes à un corps de lambda ne sont
**jamais stampés** et conservent les défauts.

**Pourquoi.** Inoffensif : les défauts sont conservateurs
(`Signed`/`Checked`/`MixedSigned`) ⇒ `sext` + garde `uge`, donc jamais
d'OOB, juste un `zext`/`ULT` raté à l'intérieur des closures. Mais si les
lambdas **sont** liftées en fonctions top-level avant Stage 5, elles sont
walkées comme n'importe quelle `f` et la non-descente est correcte. L'un
ou l'autre — à confirmer pour savoir s'il y a une perte perf réelle.

**Correction.** Confirmer le lifting des lambdas (chercher la passe de
closure-conversion). Si non liftées et qu'on veut l'optim : faire que
`index_signedness::run` itère aussi les `HirLambda` (via `visit_lambda`),
ou descendre dans `Lambda` dans le walk. Faible priorité.

**Réf.** `visit_mut.rs:200-212,28,84` ; `nonneg.rs:300-313` ;
`hir_analyses/index_signedness/mod.rs:36-41`.

---

## Canaux de drift

1. **`auto_vectorize` lit `range.signedness` avant qu'il soit stampé**
   (S3-a) — recopie d'un placeholder, ré-écrit ensuite. Pas un drift de
   correction mais un faux signal d'autorité ; à neutraliser.
2. **Deux sources pour le fait « index ≥ 0 »** (S4-asymétrie) :
   `BoundsScope` (riche, au lowering) pour `BoundsCheckPolicy`, et le set
   `nonneg` (pauvre, Stage 5) pour `idx_signedness`. Même fait, deux
   calculs de puissance inégale ⇒ `Elided`+`Signed` fréquent. À unifier
   au lowering (SSOT du fait ≥0).
3. **Longueur reconstruite côté codegen** (gep.rs:167-205) : la *politique*
   `Checked`/`Elided` est stampée, mais la *longueur* `N` est
   re-dérivée du type (`static_array_len`) ou du champ `static_buf_count`.
   Acceptable (driven par le type, porteur légitime) et déjà ainsi par
   design ; signalé pour mémoire car c'est la frontière où un futur
   désaccord type-vs-stamp se logerait.
4. **Pas de re-dérivation de signedness en codegen** : `gep.rs:73`,
   `range.rs:113` lisent le champ ; aucun `fn(&HirExpr)->bool` de
   signedness ; CONV-001/002 respectés (`gep.rs` est dans la whitelist
   CONV-002 pour son `match &receiver.kind`). RAS.

---

## Synthèse priorisée

| # | Sév | Lieu | Essence | Action |
|---|---|---|---|---|
| 1 | S3 | `auto_vectorize/mod.rs:256`,`emit.rs:219` | `range.signedness` lu avant stamp (placeholder écrasé) | émettre `default()` + commentaire « re-stampé Stage 5 » |
| 2 | S3 | `auto_vectorize/emit.rs:207-234` | induction de queue perd le seed nonneg ⇒ `zext`→`sext` | seed affine `lo+k*width`, ou induction fraîche (perf) |
| 3 | S4 | `stamp.rs:66-72` vs `bounds/mod.rs:78-103` | preuve nonneg ⊂ preuve bounds ⇒ `Elided`+`Signed` | dériver `idx_signedness` du `BoundsScope` au lowering (SSOT) |
| 4 | S4 | `stamp.rs:66-72` | preuve type-aveugle, sûre car 0 type non signé | documenter la dépendance dans le `//!` |
| 5 | S4 | `gep.rs:119-122` | `static_buf_count` Local-only | confirmer qu'aucun param const-count ne perd un garde |
| 6 | S4 | `visit_mut.rs:210`,`nonneg.rs:311` | corps de lambda peut-être non stampé | confirmer lifting des lambdas |

**Verdict.** Sous la lens signedness/non-négativité, **zéro trou OOB /
miscompile** : défauts conservateurs + garde `uge` robuste au
mal-stampage + absence de types non signés ferment toutes les portes de
correction. Les six items sont du **perf/debt/anti-drift** (S3/S4). Le
plus rentable est l'item 3 (unifier les deux preuves de « ≥0 » au
lowering) : il supprime à la fois l'asymétrie et un demi-canal de drift,
et récupère le `zext` sur le motif d'index gardé le plus courant. Aucun
changement au contrat de test requis.
