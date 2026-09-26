# Optimisations — le catalogue, par fait manquant

*Un des sept fichiers thématiques du ledger. Ce qui est livré **sort** d'ici :
c'est une liste de ce qui reste, pas un journal de ce qui a été fait.*

---

## Comment ce fichier se lit

**Une entrée est un fait que le compilateur pourrait établir et n'établit pas.**
Pas un symptôme, pas un niveau d'optimisation, pas un bench : le fait, la passe
qui le stamperait, et ce qui empêche de l'écrire aujourd'hui. Le reste — quel
bench le montre, de combien — sert à trier, pas à classer.

**`-O0` n'est pas un axe de mesure.** À ce niveau *rien* n'optimise : le
pipeline IR de LLVM ne tourne pas du tout (`pass_target_machine` rend `None`),
et côté Axle `AnalyzeOptions::run_optional_passes` est éteint, donc
`TransformsToggle::floor()` ne garde que les transforms de tier `Lower` — celles
sans lesquelles le programme est *faux*, pas celles qui le rendent rapide.
Comparer `-O0` à autre chose mesure donc la présence d'un pipeline, pas la
qualité d'un fait. **La mesure de référence est `-O1`** : le premier niveau où
les deux moteurs tournent.

**La catégorie « -O0 only, LLVM corrige à -O2 » a été retirée**, et il faut dire
pourquoi elle existait : le fichier portait, en tête de deux audits, un « fait
architectural cadrant tout » — *« les transforms HIR sont identiques à tous les
niveaux d'opt, donc tout delta -O0→-O2 vient du backend »*. C'était vrai quand
c'était écrit et ça ne l'est plus depuis que chaque transform déclare un
`PassTier` (CONV-037). Tout le tri des quatre audits en découlait. Ce qui
reste vrai, et qui suffit :

> Une garde que LLVM enlève reste une garde que **nous** aurions dû prouver.
> C'est le fait manquant qui est le sujet, pas la microseconde.

Un item dont le seul effet serait sur la qualité d'émission à `-O0` n'est donc
pas un fait manquant. Il y en a — l'émission inconditionnelle de codegen
(`const_div` et les gardes) tourne à tous les niveaux — et ils sont rassemblés
en §5.6, nommés pour ce qu'ils sont : du confort de build debug.

**Où vit quoi.** Le détail par levier est ici ; les items numérotés `§6.x`
(métadonnées LLVM, tier arène, forme d'émission codegen) vivent dans
[`perf.md`](perf.md), et la table qui dit quel id est dans quel fichier est dans
[`README.md`](README.md). La convention d'architecture — décision en sema,
transcription en codegen — est CONV-001, pas une règle de ce fichier.

**Protocole de mesure**, quand une entrée en réclame une : `axle bench
--min-seconds 15 --warmup 15`, à `-O1` et `-O3`, en alternant l'ordre des deux
variantes à chaque passe et en validant le harnais sur une paire **identique**
d'abord — il doit répondre « bruit ». Écart observé entre passes : ±20 %.

---

## 1. Le domaine de valeurs et de relations — la clé maîtresse

Douze entrées, un seul manque : l'analyse d'intervalles et le domaine
relationnel ne portent pas jusqu'aux endroits qui en auraient besoin. C'est de
loin le plus gros bloc du catalogue, et la plupart des autres sections en
dépendent.

### 1.1 — `mask == len - 1` : la taxe dominante de toute la suite

Le probing SwissTable / open-addressing indexe `slot = X & self.mask` dans des
tableaux à longueur runtime dimensionnés `cap`, avec `mask == cap-1` et
`arr.len == cap` (`ctrl` : `cap+16`). `slot ∈ [0,mask] < len` est prouvable,
mais `mask` (un champ) et `len` (un load du header `-8`) sont deux SSA
indépendants : LLVM ne peut pas les relier.

**Benchs** : `hashmap_int` (2 checks/probe en get, 4-6 en put), `hashmap_string`
(11 sites), `hashset` (data/ctrl, plus le miroir `slot+cap < ctrl.len` via
`ctrl.len == cap+16`), `strmap` (4/probe × 500 k).

**Fait manquant** : l'invariant relationnel `mask + 1 == arr.len` (et
`ctrl.len == cap + 16`), stampé à la construction et au rehash, puis rendu à
codegen comme `llvm.assume(ult (x & mask), len)` — ou un domaine de range
**relationnel**.
**Où** : extension de `hir_analyses/range` aux receveurs à longueur runtime.
**Corollaire** : dériver `arr.len` du `cap` tracké supprime 4 loads de header
par insert (`hashmap_int`), et `ArrayList` `idx % size` contre
`backing_length ≥ size`.

### 1.2 — L'intervalle des **éléments** d'un tableau

Si *toute* écriture d'un tableau tombe dans un intervalle, cet intervalle vaut
pour les **loads**, ce qui élide les checks dérivés et permet un `!range` sur le
load.

**Benchs** : `nucleotides` — `seq` n'est écrit que masqué `& 3`, donc
`seq[i] ∈ [0,3]`, donc `k = Σ seq[i]·cᵢ < 4^L = count.len` (5 checks) ;
`simd_sort` — `counts[key]` où `key = trunc(buf[i]) ∈ [0,2^20)` via FMA borné.

**Fait manquant** : l'intervalle d'élément, sous deux conditions de soundness
(aucun alias qui s'échappe, aucune écriture partielle).
**Où** : `hir_analyses/range` étendu aux éléments, plus `!range` sur les loads
(l'annotation est valide sur un `load`, contrairement à un `srem`).

### 1.3 — Émettre la non-négativité déjà prouvée

`seed % C` sur un flux LCG garde une correction de signe morte
(`sar 63; shr 63; add`) parce que le magic est **signé** : LLVM ne prouve pas
`seed ≥ 0`.

**Benchs** : `hashset` (`%2147483647`, `%800000`, ~3 instructions × 2 mods × 3
boucles × 2 M), `hashmap`, `arraylist` (plus une branche negative-index morte et
un `?? 0` cmov redondant), `strmap`.

**Fait manquant** : rien à prouver — `range` prouve **déjà** `seed ≥ 0` (le
clamp 0-seuil du fixpoint). Seule l'**émission** manque : stamper `!range` sur
les valeurs prouvées non-négatives, et InstCombine choisit le magic non signé.
C'est l'entrée la plus tractable de la section : la preuve existe, il manque le
canal.

Le canal est plus étroit que « les valeurs » : sur un programme entier de compression d'image, le
`!range` **est** stampé et il ne survit nulle part — zéro occurrence dans l'IR
final. Quatre sites de lecture d'un `bool` / `char` le méritent et **un seul
l'obtient** (`p36_bool_array`) ; l'unique producteur est `mem/index/read.rs`, donc
tout autre chemin de lecture d'une valeur dont le domaine est `[0,1]` ou
`[0,255]` ne l'atteint pas. La longueur d'en-tête porte son `!range [0, i64::MAX)`
(`array_length_range_ir`) ; ce sont les valeurs, pas la longueur, qui restent.

### 1.4 — Guard-narrowing et inductions `while`

Une garde de boucle `i < N` borne `i` par le haut ; une induction
`j = i*i; j += i` (init non constante, réassignée dans un `while`) est
prouvablement dans `[i*i, N)`.

**Benchs** : `euler10` `sieve[j]` — la boucle la plus chaude, et le check y est
**redondant avec la garde `j < N` elle-même** ; `arraylist` (LCG) ; `simd_sort`
(`while (i < N)`).
**Fait manquant** : (a) la condition de boucle borne l'induction, (b) les
inductions à init non constante ou réassignées dans un `while`.
**Où** : `hir_analyses/range`.

### 1.5 — L'accumulateur saturant

```
acc += x;
if (acc > 1e9) { acc -= 1e9; }
```

Le `select` du clamp crée une dépendance portée par la boucle sur `acc`, et le
cost model de LLVM refuse alors de vectoriser.

**Fait manquant** : prouver `acc + max_x < 2e9`, tenir l'accumulateur en `i64`
dans la boucle et clamper une seule fois en sortie.
**Débloque** : §2.1 (la réduction vectorielle), qui est le plus gros gain isolé
du catalogue.

### 1.6 — Le plafond d'un paramètre de méthode de classe

`arr.size.ovf` a tout son mécanisme — `nonneg_values` porte l'intervalle,
`read::program::proven_count_ceiling` le lit, `mem/array_size.rs` émet le
produit nu — et il lui manque un plafond sur les comptes réels. Le `newCap` de
`__rehashInto` / `__growTo` est un **paramètre**, et `nonneg_params` ne sème pas
les méthodes de classe.

Le skip `carried_body` de `range` a été soupçonné puis **mesuré inerte** : levé,
il ne change pas d'un caractère l'IR `-O0` de `hashmap_mixed`,
`hashset_intensive` ni `strmap_intensive`.

**Condition de soundness, sans exception** : `lo ≥ 0` prouvé, `hi` fini et
convertible en `u64`, `hi × sizeof(elem) + header` en arithmétique vérifiée sur
**le même** `elem_size` que la requête, et plancher et plafond issus du **même**
intervalle convergé. Un plafond sans plancher retire les deux filets d'un coup.

### 1.7 — La croissance calculée *dans* le helper

Le transfert de croissance prouve `cap' ≥ cap` en lisant le produit
`self.cap * k` **au site d'appel** (`grow.rs` : `GrowHelper` exige que la valeur
vienne d'un paramètre). Un conteneur qui calcule sa nouvelle capacité dans le
helper est invisible à ce transfert. Les deux formes sont dans la stdlib,
mesuré au caractère près sur le même invariant à 16 candidats :

| forme | vérifié | `len ≤ cap` |
|---|---|---|
| `ArrayList.__growTo(self.cap * 2)` | 16 → **7** | oui, plus `len ≤ data.length` |
| `StringBuilder._reserve` (doublement en boucle) | 16 → 6 | **non** |

`len ≤ data.length` est ce qui borne `self.data[self.len]` — d'où les 5
`panic_oob` de `strmap_intensive`. **Aligner la stdlib n'est pas la sortie** :
`_reserve` doit couvrir `need` d'un seul coup, et une boucle d'appels
`__growTo` ferait un malloc + copie par doublement.
**Fait manquant** : l'invariant de boucle monotone `newcap ≥ self.cap` à travers
`while (newcap < need) { newcap = newcap * 2; }` — base et pas, la forme que le
tier whole-program propose déjà (`wp_loop_check`) et que le solve d'invariant de
classe n'a pas.

### 1.8 — Un terme d'interface pour un champ du receveur

Les 5 `panic_oob` de `strmap_intensive` sont dans `StringBuilder._writeI64` /
`._reverseRange` (`text/text.axle`), pas dans le bench. La chaîne attendue est
une postcondition de `_reserve` et une précondition de `_reverseRange` — **deux
relations sur les champs du receveur**. `whole_program/keys.rs` n'énumère que
`Term::Param(i)` et `Term::ContainerSize(Place::Param(i))`, et
`TERMS_PER_PARAM = 3` : le fait ne peut être énoncé dans aucun des deux sens,
alors que `terms::PlaceField` / `PlaceFieldLen` existent déjà.

### 1.9 — La garde div d'euler7

La règle « diviseur monotone » a été retirée parce qu'elle était **non sound**
(les entiers Axle wrappent ; un `let d = 1; d += C` peut atteindre `-1`, et
`INT_MIN % -1` est un UB). Elle coûtait la garde div de `n % i` (~12 ms).

**La récupération sound** : faire consommer à `div_guard` l'intervalle du
diviseur calculé par `hir_analyses::range` (déjà width-safe) — stamper
`div_guard_safe` quand `range` prouve `is_positive()`.
**Prérequis** : exposer la map `HirNodeId → Interval` du range analysis,
aujourd'hui jetée après le stamp des bornes.

### 1.10 — La queue courte de la stdlib porte encore sa décision dans la source

`trip_count` tourne avant `loop_unroll`, qui lit le compte stampé : une boucle
prouvée sous `AUTOVEC_MIN_TRIP_COUNT` reçoit `NoVectorize`. Le mécanisme est en
place. **Ce qui manque est la preuve** : `trip_count` ne prouve que la plage
`for-of` littérale et le `while` qui double. Les queues de `text/hashing.axle`
et `text/text.axle` sont des `while (j < rem)` à pas `+1` contre un local borné
— donc `HirTripCount::Unknown`, et elles gardent leur `@vectorize(disable)`
écrit dans la source.

**Fait manquant** : « pas `+1`, départ constant, sortie contre un local
d'intervalle connu ⟹ `AtMost(hi(rem))` ». `range` calcule cet intervalle
(position 21, avant `trip_count`) mais ne le stocke que pour deux positions —
arguments d'appel et opérandes de division. Il faut une troisième position
stampée, ou que `trip_count` demande l'intervalle au moment où il en a besoin.

### 1.11 — Une preuve de **largeur**, pas de valeur

`HirCastExpr::narrowing_fit` fait émettre `trunc nsw` là où `range` prouve que
l'opérande tient dans la cible, et LLVM replie alors `sext (trunc nsw x)` en
`x` ; 91 troncatures du corpus le portent. **Les sites que les revues d'IR
citent n'en font pas partie** : `dijkstra_heap` (`ArrayList.get(i as i32)` dans
les deux boucles de sift) et `graph_bfs_hashset` (`queue.size() as i64` par
tour) gardent leurs comptes inchangés, parce que leurs valeurs viennent de la
mémoire ou d'une taille de conteneur et qu'aucun intervalle ne les borne.

**Fait manquant** : une taille rendue en `i32` ne peut pas dépasser `i32::MAX`
— ce que `relational/size_ctx.rs:88 size_ceiling` calcule déjà pour les
invariants de classe. Le rendre disponible au témoin de troncature couvrirait
ces sites sans demander un intervalle à la valeur.

### 1.12 — Les trois pièces interprocédurales

Documentées, non attaquées. Les deux premières ferment le gap de
`dijkstra_heap` (1,34× contre C++) :

- **Le join-recovery** intra `if (size < h.size()) set else add` (meet-drop ;
  exige le sous-graphe `size` dans `close_over`).
- **Le pont dataflow → `fault_lower`** pour l'idiome `recv.get(i)` /
  `recv.set(i)` — `fault_lower` est un walk de garde syntaxique et ne lit pas
  la dataflow.
- **Le résumé interprocédural général** (`interface.rs`) : substrat testé, mort.

### 1.13 — La postcondition d'un prédicat de fenêtre n'atteint pas les bornes

`if (!spanFits(buf, offset, len)) { throw … }` établit, sur tout le reste du
corps, `offset ≥ 0`, `len ≥ 0` et `offset + len ≤ buf.length`. Aucune analyse ne
le sait : le tier 0 (`bounds::infer`) ne restreint qu'à partir d'une comparaison
écrite (`.claude/docs/sema/typing/bounds-analysis.md`, table « Tier 0 »), et
`relational` compose des gardes comparatives, pas le résultat d'un appel. Le
prédicat est pourtant une conjonction de comparaisons sur ses paramètres et la
longueur (`std/text` `spanFits`).

Trois sites d'un programme md5 le paient, chacun contourné dans la source :

| site | garde conservée | contournement |
|---|---|---|
| `tail[len - (len / 64) * 64]` sur un `i8[64]` | la borne : `len ≥ 0` inconnu, et l'identité `a - (a / b) * b ∈ [0, b)` n'est pas modélisée | `len & 63`, que la règle du masque borne |
| un mot lu en quatre octets indexés `data[base + 64·blk + 4·k + j]` | quatre gardes contre la longueur d'en-tête par mot | une lecture typée par `ptr<u32>` dans un `unsafe` ; `getU32LE` en fait maintenant un accès vérifié, que le hissage des bornes couvre dans la boucle |
| `self.block[self.blockLen] = 0x80` | `blockLen < block.length` : `update` écrit `blockLen = left` avec `left = len - (len / 64) * 64`, et l'invariant de classe ne se referme pas sans l'identité ci-dessus | aucun — une comparaison par `finish` |

`toHex` ajoute une variante : `out[2 * i]` avec `out.length == 2 * bytes.length`,
une relation à coefficient que le domaine des différences n'exprime pas.

Le même fait manque sous une autre forme dans un tampon d'écriture qui grandit :
`putWord` appelle `reserve(4)` puis écrit un mot à `length`, et la garde
d'étendue de l'écriture survit à chaque site (`length + 4` en `i32` peut boucler,
et rien ne sait que `reserve` a établi `length + count ≤ bytes.length`). C'est une
postcondition de méthode sur un champ, pas une comparaison écrite dans le corps
appelant. Contourné dans la source : `reserve` compare en `i64`, et les écritures
qui la suivent sont non vérifiées sous `unsafe`, justifiées par sa postcondition.

**Fait manquant** : projeter au site `if (!f(args)) { sortie }` la postcondition
d'un prédicat pur dont le corps est une conjonction de comparaisons ; et, dans
`range`, l'intervalle `[0, b)` de `a - (a / b) * b` quand `a ≥ 0` et `b > 0` est
constant ; et, pour le cas `reserve`, la postcondition d'une méthode projetée
sur les champs de son receveur au site d'appel. **Bloqué sur** le premier point
de §1.12 pour les deux projections ; la règle de `range` ne dépend de rien.

---

## 2. La forme des boucles

### 2.1 — La réduction **masquée** n'est pas vectorisée

`euler1` : `sum += i` gardé par `i%3==0 || i%5==0`, 250 M itérations, scalaire.
LLVM dé-sélectionne même la forme branchless en branche. **Le plus gros gain
isolé du catalogue** (~190 ms, 3,75×).

`auto_vectorize` **a** un chemin réduction (`auto_vectorize/reduce.rs`) ; ce
qu'il ne fait pas est la réduction *masquée*, et son corps de boucle est un
`Assign` sur un accumulateur vectoriel, pas un `VectorOp::Store` — d'où le fait
que `loop_unroll::vector_main` l'ait longtemps ignoré.

**Fait manquant** : reconnaître la réduction masquée, et prouver que l'accu i64
ne déborde pas sur un pas vectoriel — **gaté sur §1.5**.

### 2.2 — Unroll conscient des cache-miss

`arr[pos]` avec `pos = pos + 7919 mod N` : chaque accès est un cache miss à
~150 cycles, donc le parallélisme mémoire optimal est 8-16. Codegen déroule 2×,
soit deux chargements en vol.
**Fait manquant** : reconnaître `arr[index-non-affine]` (un `add stride` plus un
`select` de wrap) et stamper le compte d'unroll.

### 2.3 — Plafond d'unroll externe

`for pass of 0..5 { … }` autour d'une boucle chaude est entièrement déroulé :
5 copies d'un corps déjà déroulé 4×, pour 0 % de gain. Un `unroll(disable)` sur
une boucle externe de petit compte (≤ 8) contenant une boucle interne
non triviale. Gain : pas de temps, ~190 lignes d'IR et ~0,5 KB de binaire.

### 2.4 — Fusion de boucles

`nucleotides` relit 136 Mo de `seq` dans chacune de ses 5 boucles : une passe à
fenêtre glissante diviserait le trafic par 5 (`seq` est immuable, les tables de
comptage sont disjointes). Même forme, plus petite, sur `fill` puis `consume`
du même tableau.
**Fait manquant** : la preuve d'absence de dépendance entre les deux corps.

### 2.5 — Le quantiseur n'a aucune forme vectorisable : c'est une transposition

`quantizeBatchScalar` n'est pas bloqué par un pas d'induction mais par la forme
des données. Vectorisé sur `lane`, le store `coefficients[… + 64·lane + …]` est un
scatter à pas 64 (la pire instruction de §2.7) ; vectorisé sur `position`, c'est
la lecture `samples[16·position + lane]` qui devient un gather à pas 16. Aucun
ordre de boucle n'est contigu aux deux bouts : le passage SoA → bloc est une
transposition, et le noyau vectoriel la ferait en registres.

`auto_vectorize` refuse de plus, dans l'ordre où il les teste : l'index de
destination non nu, la source déplacée (`16·position + lane`), le `Cast` et
l'appel `quantizeWith` dans la valeur, les largeurs mixtes (i32 → i16), et un
corps à ternaires, multiplications i64 et décalages variables une fois inliné.
`pmullw` demanderait en outre une preuve d'intervalle 16 bits (§1) et l'idiome
`(a*b)>>16`.

**Fait manquant** : une transposition en registres reconnue ou écrite en
surface (`shuffle` sur des `Vec`), plutôt qu'un vectoriseur de boucle.
Admettre la source déplacée `s[offset + i]` seule ne vectorise qu'une boucle
froide d'un lecteur d'image (le parseur d'en-tête) et casse l'argument « même index » d'absence de
dépendance du module : il faudrait `offset ≥ 0` ou deux tampons prouvés
distincts.

### 2.7 — Le vectoriseur choisit la mauvaise boucle du nid

`BlockBatch.fill` remplit un tableau par blocs (`samples[p · 16 + b]`). À l'IR
brut, la fonction ne contient **aucun** `masked.scatter` ; l'IR final en porte
**252** `vpscatterqd`. C'est LLVM qui les a créés : devant un nid de trois
boucles, il a vectorisé la boucle intérieure `x` (pas 16 en mémoire) au lieu de
la boucle `lane` (pas 1), et une vectorisation à pas 16 est un scatter.
`vpscatterqd` est la pire instruction vectorielle de Zen — centré sur un
`vpscatterqd` matériel, puis sur une boucle scalaire déroulée, pour un
remplissage de huit octets.

**Fait manquant** : un ordre d'échange (`llvm.loop.interleave` / l'échange du
nid) — ou, côté Axle, la reconnaissance que la boucle contiguë du nid est
l'extérieure et le stamp d'un hint en conséquence. `loop_unroll` stampe déjà un
`LoopUnrollDirective` par boucle ; il n'a pas de verdict pour « cette boucle est
la mauvaise ».

---

## 3. Les effets — ce qu'un appel ne fait pas

### 3.1 — Le poll d'exception d'un accès prouvablement non-throwing

`arraylist.set()` poll `axle_has_exception` : 500 k appels PLT, **le coût par
itération le plus élevé du bench**. Une fois les bornes prouvées, `set()` est
prouvablement non-throwing — le poll et la chaîne d'unwind partent.
**Où** : `may_throw` / inférence d'effets. Dépend de §1.1.

### 3.4 — Le chemin froid d'un `catch` n'est pas marqué froid

Toute fonction est `nounwind` et `axle_register_exception_class` porte sa ligne
de catalogue ; restent deux points. Les points d'entrée du `try`/`catch` ne
portent pas d'attributs, et le lowerer n'émet aucun `branch_weights` là où tout
le reste du code en a — la branche d'un `catch` n'est pas marquée froide. Et la
table des classes d'exception est enregistrée une fois par processus dans tout
programme qui contient un `try` — une vingtaine d'appels dans `main` qui
survivent à `-O3`.

**Fait manquant** : pour l'enregistrement, la même question que §7 — *ce
programme peut-il lever cette classe* — posée au moment de l'émission ; pour le
`catch`, un `BranchProfile` sur le test du poll.

---

## 4. Les chaînes

Quatre leviers, un seul fait : la **longueur d'une chaîne** n'est pas un fait
que sema porte.

- Le hash est en **deux passes** (scan du NUL pour la longueur, puis FNV) →
  single-pass, hash jusqu'au NUL.
- `.equals` compare octet par octet → `memcmp` (les longueurs sont déjà égales,
  les buffers sont noalias).
- `byte_len` invariant n'est pas hissé → `speculatable`.
- La longueur devrait être matérialisée **une fois** et réutilisée par le hash
  et par `equals`, au lieu d'un scan plus deux appels FFI.

**Benchs** : `hashmap_string`, `strmap`.

---

## 5. La mémoire, et ce qu'on en dit à LLVM

### 5.1 — TBAA / noalias distincts pour tableaux parallèles

`keys`/`vals`, `ctrl`/`data`, `states`/`values` : may-alias parasite entre des
tableaux dont sema sait qu'ils sont disjoints.

### 5.2 — L'alignement réel des grandes allocations

`huge_calloc` rend des pages ; les vecteurs sont stampés `align 8`, jamais 64.
Le fait existe côté allocateur, il n'est pas stampé.

Le défaut est plus large que les grandes allocations : **toute** allocation
revendique l'alignement de l'**élément** et rien de plus — `align 1` sur un
`u8[]`, `align 2` sur un `i16[]`, `align 4` sur un `i32[]` — alors que `malloc`
garantit 16 et que la table de classes de l'allocateur en garantit davantage au
palier suivant. Le module de `vector_builtins::memory` énonce la règle et la
justifie (la borne basse est *sûre*, la borne haute serait fausse pour un `i`
libre), donc le manque n'est pas dans la formule mais dans le **fait qui
l'alimente** : `align(base)` vaut aujourd'hui « ce que l'allocation a revendiqué »
et devrait valoir « ce que l'allocateur a promis à ce palier ». Un
`load <16 x i32>` sur un `i32[]` sort à `align 4` ; le binaire en contient 1 584.

Et la formule elle-même est conservatrice sur un point que le DCT paie : elle
calcule `gcd(align(base), sizeof(elem))`, correct pour un `i` **libre**, mais
l'index d'une boucle DCT est `i ≡ 0 (mod 16)`. La garantie réelle est alors
`min(align(base), align(elem) << ctz(i))` — le `gcd` ignore les bits bas nuls de
l'index, qui sont exactement l'information disponible.

**Fait manquant** : un stamp `AllocGuarantee` (ce que l'allocateur promet pour ce
palier), lu par `lane_align` à la place de l'alignement revendiqué ; et le
`ctz` de l'index quand il en a un. Même sujet que §6.0 (l'`align(n)` en position
retour, bloqué côté kernel).

### 5.3 — `noalias` au **site d'appel** d'une allocation qui ne s'échappe pas

La déclaration de `malloc` porte `noalias` en retour (catalogue d'attributs) ;
ce qui manque est l'attribut au site, quand sema sait que le résultat ne
s'échappe pas.

### 5.4 — Les deux gardes de `malloc`, et ce qui les bloque

Comptées sur l'`--emit=llvm` des benchs `collections/` :

| motif | hashmap_int | hashmap_string | hashmap_mixed | strmap |
|---|---|---|---|---|
| `arr.size.cmp` (`count < 0`) | 2 | 3 | 2 | 4 |
| `umul.with.overflow` (taille) | 7 | 10 | 9 | 18 |

Les deux mécanismes sont en place et tirent dès qu'une borne existe :
`malloc_check_downgrade` dégrade la garde de signe sur un compte que `range` a
borné, et `proven_count_ceiling` + `array_total_bytes` émettent le produit nu
quand `plafond × sizeof(elem) + header` tient. Les deux gardes restent
**séparées** : la non-négativité est ce qui rend la lecture non signée du
produit *signifiante*, elle ne peut pas décharger le débordement.

**Ce qui les bloque est §1.6** : sur les conteneurs l'argument est
`self.cap * 2`, et le domaine d'intervalles ne borne pas la lecture d'un champ.
Le fait `cap ≥ 1` existe, mais dans l'autre système (le moteur relationnel,
comme invariant de classe). Deux voies : faire suivre les champs à `range`, ou
exporter vers `nonneg_values` la précondition que `grow_precondition` calcule
déjà. La seconde est plus petite et à moitié construite.

### 5.5 — La garde de nullité au teardown

`arr.free.guard.null`, 8 à 12 par programme. Le fait « ce champ reçoit une
allocation fraîche au constructeur et n'est jamais remis à null » n'est stampé
nulle part, et ça touche `synth_dtor`.

### 5.6 — Ce qui ne concerne que le build debug

Rassemblé ici pour ne pas polluer le reste, et nommé pour ce que c'est :
l'émission **inconditionnelle** de codegen tourne à tous les niveaux, `-O0`
compris, donc l'améliorer se voit uniquement là où rien d'autre ne tourne. Ce
n'est pas un fait manquant, c'est du confort de build.

- `const_div` gate le magic-multiply sur `width == 64`, donc un `% C` en i32 /
  i16 / i8 reste un `srem` brut. L'étendre aux largeurs < 64.
- Un `srem` à diviseur constant non-puissance-de-deux pourrait descendre en
  séquence Granlund au niveau HIR.

Le reste de ce que les audits classaient « -O0 only » — pas de mem2reg / LICM /
CSE sur les field-loads, CSE inter-blocs, réductions scalaires, casts non-CSE'd
— **n'est pas une entrée** : c'est la définition de `-O0`.

### 5.7 — Fast-math, en opt-in

`simd_sort` : `fdiv /1000` → multiplication par la réciproque (`arcp`) ; les
fixups NaN de `fmax` → `nnan` ; `fptosi.sat` → `fptosi` quand l'opérande est
borné et non-NaN (divise la chaîne de gardes par lane). Côté `math` :
const-fold de `cbrt`/`hypot`, FFI `readnone` / sans errno, `round` →
`@llvm.round`. Et `Math::sinCos` est **deux appels** (`sin` puis `cos`, pas de
fusion `sincos`) — environ un tiers du temps trigonométrique.

Les réductions **flottantes** ne sont pas ici : la réassociation est illégale
sous `FpMode::Contract`, et c'est `@float(fast)` qui l'ouvre, à la seule source
qui l'écrit.

---

## 6. Le backend et l'éditeur de liens

| Item | Ce qui bloque |
|---|---|
| `stdlib.bc` / `runtime.bc` compilés à `-O0` dans `build.rs` | Changement d'une ligne (`with_opt_level(OptLevel::Os)`), touche `axle_stdlib/build.rs`. |
| `.eh_frame` / `.eh_frame_hdr` émis même pour un binaire 100 % `nounwind` | inkwell 0.9 n'expose aucun seam `TargetOptions` équivalent à `-fno-asynchronous-unwind-tables`. Le fait sema (`may_throw` vide) existe déjà ; seul le canal d'émission manque. |
| `internal_linkage_default` à `false` pour les chemins d'émission hors CLI | Décision de politique (durcir le défaut, ou documenter que tout chemin produisant un exécutable autonome doit l'activer), pas encore prise. |
| Le `.a` runtime est construit `target-cpu=generic`, jamais re-tuné `--native` | Réellement ouvert, mais seulement pour les appels qui restent hors-ligne (inline décliné, cross-compile, ou les exceptions documentées `axle_weak_decrement` / `axle_mutex_lock` / `_unlock`) — une feuille native-IR entièrement inlinée est codegen'd dans le corps host-tuné de son appelant, quels que soient ses propres attributs. Mineur. |
| RELR (`-z pack-relative-relocs`) | Différé délibérément : exige un loader glibc ≥ 2.36, sous le plancher supporté. À revoir si ce plancher monte. |

---

## 7. Bloqué sur un prérequis absent

Ce qui est sorti des fiches sans être implémentable en l'état. Chaque entrée dit
ce qui bloque, pas seulement ce qui manque.

| Item | Prérequis absent |
|---|---|
| CSE : élimination de load redondant (`Key::Field`) | Un fait d'aliasing stampé par une passe `hir_analyses::*`. Aucun n'existe. |
| CSE / GVN inter-bloc (PRE) | Un arbre de dominateurs sur le HIR. Aucun n'existe ; seule brique : `axle_sema_kernel::cfg::CfgGraph` + `forward_dataflow`, utilisée par `drop_insertion` seul. |
| LICM : hoisting de sous-expressions | Le vrai cœur LICM. Minter via `LocalMinter` (**pas** les internals privés de `cse.rs`, qui hardcodent `_cse`). |
| LICM : appels purs invariants | La passe n'a pas accès au `HirProgram` ; la purité vit dans `HirProgram::purity`, **pas** sur `CallEffect`. |
| Escape : fusionner les deux walkers | Le collecteur stack n'a pas le fixpoint « held-by-container » du walker arène. Gain structurel (arène → stack généralisé), risque de soundness élevé. |
| `slot_class` : coalescing d'allocas | `HirLocal` n'a pas de `slot_group` ; exige une analyse de liveness plus une lecture codegen. |
| `slot_class` : locals de lambda | `HirLambda` n'a **structurellement aucun** `locals: Vec` — les locals d'un corps de lambda n'ont aucune entrée `HirLocal` à annoter. |
| memcpy param → param | Deux `T[]` params peuvent aliaser à l'appel : le memcpy serait UB. Exige un fait `own` / `noalias` stampé dans l'`AliasMap`. |
| 2D fill/copy coalescé | Exige de détecter une paire de `ForOf` parfaitement imbriqués, de prouver l'indexation intérieure affine `row * stride + col` avec `stride` égal à la borne intérieure (contiguïté **prouvée**, pas supposée — Axle n'a pas de tableau 2D natif), et de généraliser `recognise_fill_or_copy` à deux niveaux. Passe dédiée, une fois qu'un sample isolant la forme existe. |
| Gather vectoriel | Nouveau `VectorOp` : pas de `Gather` dans l'enum. |
| Récursion mutuelle tail | Analyse de cycle d'appels tail et fusion multi-corps. |

---

## 8. Explicitement refusés

Gardé pour que la raison ne soit pas redécouverte à chaque audit.

| Item | Raison |
|---|---|
| `SharedAlloc` → `HeapOwned` | L'escape est function-local ; un alias hors-vue casserait le refcount (UAF / double-free). |
| `MallocArray` → tier arène | Le codegen n'a **pas** de tier array-arène : `aggregates/array/repeat.rs` hard-error sur `HirAllocStrategy::ArenaBump` (verrouillé par test). Stamper `ArenaBump` serait un miscompile, et violerait CONV-001. |
| `x * (2^k ± 1)` → shift+add | Exact sous wrap, mais le gain dépend de la cible : un `imul` pipeliné bat souvent shift+add sur un cœur OoO. À gater derrière un bench. |
| Réductions flottantes | Réassociation illégale sous `FpMode::Contract` ; `@float(fast)` l'ouvre à la source qui l'écrit. |
| `uninit_alloc` sur compte dynamique | **Finding fantôme.** Sema rejette `T[n]` à compte non littéral (E0001), donc un `ArrayRepeat` symbolique n'existe pas dans un programme valide. Le tableau dynamique est `malloc<T>(n)` → `MallocArray`, routé `LibcMalloc` / `HugeAlloc` — jamais `calloc`. Il n'y a aucun memset à supprimer. |
| `uninit_alloc` : cover multi-store | La preuve de couverture d'index ne vaut pas son coût. |
| `monotonic_break` : ne tuer que le flag libre dans un corps de lambda | Précision résiduelle ; faible fréquence. |
| Acquérir par *store* et non par *appel* | **Chiffré, refusé.** L'acquisition au site d'appel copie à chaque appel ; le callee ne stockait qu'une fois par insertion. Sur `hashmap_string` (500 000 puts, pool de 200 000) : 500 000 copies dont **300 000** libérées aussitôt par le reclaim d'écrasement. Prix mesuré : un écrasement à clé `string` coûte 34 ns contre 4 ns à clé `i64` (3 M d'itérations, un seul slot) — donc ~20 ns pour la copie seule, soit **~6 ms sur 145 ms (~4 %)**. Le récupérer demanderait que le callee sache si l'appelant garde la source : un second contrat de `put` (drapeau par appel, ou `putIfAbsent`), donc un chemin conditionnel — refusé par construction. Et ces copies ne sont pas un handicap *relatif* : le `HashMap<String, i64>` de Rust clone aussi à chaque insert (vérifié dans l'asm), et la charge est à 1,46× **devant** lui malgré elles. Le vrai levier n'est pas un second contrat mais un `string` refcompté — un compteur dans l'en-tête, à l'offset où `Shared<T>` porte déjà le sien — qui remplace chaque copie par un inc. |

---

## 9. Ce que les benchs ne doivent pas faire

Deux gestes qui rendraient des benchs plus rapides sont écartés.

- **Masquer l'index k-mer** (`count8[k & 65535]`) tue les 33 bounds checks du
  dump `-O3`, et le masque est un no-op sémantique. Mais en C et C++ il n'y a
  aucun check à retirer : le masque y **ajoute** un `and`. Le geste transfère un
  coût des langages checkés vers les autres. Et il effacerait le seul signal
  end-to-end de §1.2, qui possède ce check comme chantier.
- **La forme roulante du k-mer** (`k = ((k << 2) | seq[idx]) & mask`) est exacte
  et ~40 % plus rapide dans les quatre langages, mais elle supprime un axe que
  l'en-tête du bench nomme — et elle ne le rend pas « plus bande passante » :
  680 Mo en ~0,3 s font 2,3 Go/s, un dixième d'un débit stream mono-cœur. Le
  bench passerait de borné-ALU à borné-latence-de-récurrence. Si la forme est
  voulue, c'est un bench **à côté**, pas une réécriture de celui-ci.

## Un tableau statique passé par une expression temporaire est copié à chaque site

`array_arg_pointer` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`)
n'a d'adresse à passer que pour un `Local` ou un `Param` ; pour tout autre
tableau statique — un littéral en argument, le résultat d'un appel — il lowere la
valeur et la spille dans une alloca d'entrée. Sémantiquement sain, et un cache
par `HirNodeId` évite le second spill du même nœud dans la fonction ; ce qui
reste est une copie du tableau par site d'appel. À regarder le jour où un site
chaud passe des tableaux temporaires. (Constat repris de la fiche
`codegen-bugs/CODEGEN_VARARGS_ABI`, retirée : c'était son seul résidu.)

