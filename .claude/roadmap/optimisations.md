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
d'abord — il doit répondre « bruit ». L'écart entre passes peut être large : le harnais doit être validé avant toute conclusion.

---

## Index

Une ligne par entrée. `statut` : *ouvert* = le fait n'est pas établi ;
*partiel* = une part est établie (la garde nomme la preuve), le reste est listé
dans l'entrée ; *bloqué* = le prérequis est dans une autre entrée ou une autre
couche. Les numéros sont stables (`README.md`).

| n | fait manquant | coût | statut |
|---|---|---|---|
| 1.1 | Miroir `ctrl` et store indexé par la sonde masquée | 🔴 | partiel (lecture établie) |
| 1.2 | Intervalle des éléments d'un tableau modifiable | 🟡 | partiel (tables scellées) |
| 1.3 | Émettre la non-négativité déjà prouvée | 🔴 | ouvert |
| 1.4 | Garde de boucle et inductions `while` | 🟡 | partiel (`for-of` établi) |
| 1.5 | Accumulateur saturant | 🔴 | ouvert |
| 1.6 | Plafond d'un paramètre de méthode de classe | 🟡 | ouvert |
| 1.7 | Croissance calculée dans le helper | 🟡 | ouvert |
| 1.8 | Terme d'interface pour un champ du receveur | 🟡 | bloqué (§1.12) |
| 1.9 | numéro retiré | — | — |
| 1.10 | Queue courte : `trip_count` sans intervalle de borne | 🟢 | ouvert |
| 1.11 | Preuve de largeur sur les tailles de conteneur | 🟢 | partiel (`narrowing_fit` émis) |
| 1.12 | Trois pièces interprocédurales | 🟡 | ouvert, non attaqué |
| 1.13 | Postcondition d'un prédicat de fenêtre | 🟡 | bloqué (§1.12) |
| 2.1 | Réduction masquée non vectorisée | 🔴 | bloqué (§1.5) |
| 2.2 | numéro retiré (cache-miss : `decide.rs` et `RANDOM_ACCESS_UNROLL_FACTOR` établis) | — | — |
| 2.3 | Plafond d'unroll externe | 🟢 | ouvert |
| 2.4 | Fusion de boucles : absence de dépendance | 🟡 | ouvert |
| 2.5 | Quantiseur : transposition en registres | 🟡 | bloqué (forme des données) |
| 2.6 | numéro retiré | — | — |
| 2.7 | Le vectoriseur choisit la mauvaise boucle du nid | 🔴 | ouvert |
| 2.8 | La conversion couleur (trois stores, lectures à pas 3) reste scalaire : deux tiers de l'écart `-O1` → `-O3` | 🟡 | ouvert |
| 3.1 | numéro retiré | — | — |
| 3.2 | numéro retiré | — | — |
| 3.3 | numéro retiré | — | — |
| 3.4 | Chemin froid d'un `catch` et enregistrement des classes | 🟢 | partiel |
| 3.5 | Un spawn à résultat boxé paie un poll même quand la cible ne lève pas | 🟢 | ouvert |
| 3.6 | La chaîne de catch est une cascade `icmp eq`/`or` en O(sous-classes) | 🟢 | ouvert |
| 4 | Longueur d'une chaîne comme fait porté par sema | 🟡 | ouvert |
| 5.1 | TBAA / `noalias` pour tableaux parallèles | 🟡 | partiel (arbre struct-path établi) |
| 5.2 | Alignement promis par l'allocateur | 🟡 | ouvert |
| 5.3 | `noalias` au site d'une allocation non échappée | 🟡 | partiel (retour `noalias` établi) |
| 5.4 | Les deux gardes de `malloc` | 🟡 | bloqué (§1.6) |
| 5.5 | Garde de nullité au teardown | 🟢 | ouvert |
| 5.6 | Ce qui ne concerne que le build debug | 🟢 | hors fait manquant |
| 5.7 | Fast-math en opt-in | 🟡 | ouvert |
| 5.8 | Tableau statique temporaire copié à chaque site d'appel | 🟢 | ouvert |
| 5.9 | Un récepteur de type valeur-tableau se rematérialise à chaque site d'accès | 🟢 | ouvert |
| 6 | Backend et éditeur de liens | 🟢 | ouvert, table |
| 7 | Bloqué sur un prérequis absent | — | bloqué, table |
| 8 | Explicitement refusés | — | refusé, table |
| 9 | Ce que les benchs ne doivent pas faire | — | garde-fou |

---

## 1. Le domaine de valeurs et de relations — la clé maîtresse

Le fait commun : l'analyse d'intervalles (`range`) et le domaine relationnel ne
portent pas jusqu'aux sites qui en auraient besoin, ou ne le font que pour une
partie des cas. Les entrées 1.2 et 1.11 sont partiellement établies ; 1.1 l'est
pour la lecture. C'est le plus gros bloc du catalogue, et la plupart des autres
sections en dépendent.

### 1.1 — Le probing masqué : le miroir `ctrl` et la moitié « put »

Le probing SwissTable / open-addressing indexe `slot = X & self.mask` dans des
tableaux à longueur runtime dimensionnés `cap`, avec `mask == cap-1` et
`arr.len == cap` (`ctrl` : `cap+16`). `slot ∈ [0,mask] < len` est prouvable, et
la **lecture** masquée d'un champ l'est : le moteur relationnel infère
`buf.length == cap` et `mask == cap - 1` à la construction **et au rehash**
(`relational/invariant/class_invariant.rs`, publié en `HirProgram::class_invariants`), et
les consomme — `relational_consume.rs::test_masked_field_index_elides_under_a_capacity_guard`
élide `self.buf[pos & self.mask]`. La preuve passe par la garde
`probed < self.cap`, qui donne `cap >= 1` puis `mask >= 0` ; sans cette garde le
même accès garde son check
(`test_masked_field_index_keeps_check_without_a_capacity_guard`), ce qui est la
frontière de soundness — `x & mask` n'est borné que si `mask >= 0`.

**Ce qui reste manquant** :

- le miroir `ctrl.len == cap + 16` : la borne `slot + cap < ctrl.len` n'est
  énonçable dans aucun des vocabulaires d'invariants de classe ;
- la moitié « put » : un **store** indexé par la même sonde n'a pas la route de
  consommation que la lecture a.

**Benchs** : `hashmap_int`, `hashmap_string`, `hashset`, `strmap`.

### 1.2 — L'intervalle des **éléments** d'un tableau

Si *toute* écriture d'un tableau tombe dans un intervalle, cet intervalle vaut
pour les **loads**, ce qui élide les checks dérivés et permet un `!range` sur le
load.

**Benchs** : `nucleotides` — `seq` n'est écrit que masqué `& 3`, donc
`seq[i] ∈ [0,3]`, donc `k = Σ seq[i]·cᵢ < 4^L = count.len` (les checks dérivés) ;
`simd_sort` — `counts[key]` où `key = trunc(buf[i]) ∈ [0,2^20)` via FMA borné.

**Établi pour les tables scellées** : `Interval::cell_contents` joint les valeurs
stockées et l'initialiseur, et `hir_analyses/bounds/range/sealed_tables/` porte
le résultat (test `test_element_ranges_element_literal_is_the_join_of_its_elements`).

**Fait manquant (résidu)** : l'intervalle d'élément d'un tableau *modifiable*,
sous deux conditions de soundness (aucun alias qui s'échappe, aucune écriture
partielle), et son émission en `!range` sur les loads : aujourd'hui le seul
`!range` d'élément est celui des `bool` et `char`
(`optimization/metadata/range_md.rs`, `attach_for_hir_load`).
**Où** : `hir_analyses/bounds/range/sealed_tables/` étendu aux tableaux non scellés.
> **À reconfirmer :** la portée exacte de `sealed_tables` (quels tableaux il couvre
> aujourd'hui) avant d'écrire la passe.

### 1.3 — Émettre la non-négativité déjà prouvée

`seed % C` sur un flux LCG garde une correction de signe morte
(`sar 63; shr 63; add`) parce que le magic est **signé** : LLVM ne prouve pas
`seed ≥ 0`.

**Benchs** : `hashset` (`%2147483647`, `%800000`, le modulo sur un flux LCG),
`hashmap`, `arraylist` (plus une branche negative-index morte et un `?? 0` cmov
redondant), `strmap`.

**Fait manquant** : rien à prouver — `range` prouve **déjà** `seed ≥ 0` (le
clamp 0-seuil du fixpoint). Seule l'**émission** manque : stamper `!range` sur
les valeurs prouvées non-négatives, et InstCombine choisit le magic non signé.
C'est l'entrée la plus tractable de la section : la preuve existe, il manque le
canal.

Le canal est plus étroit que « les valeurs ». Sur un programme de compression
d'image, le `!range` est stampé et ne survit pas jusqu'à l'IR final ; les lectures
d'un `bool` / `char` ne l'obtiennent que sur une partie des chemins. La longueur
d'en-tête porte déjà son `!range` (`array_length_range_ir`) ; ce sont les valeurs
qui restent.
> **À reconfirmer :** l'entrée supposait un unique producteur (`mem/index/read.rs`).
> `optimization/metadata/range_md.rs::attach_for_hir_load` est désormais le point
> de dispatch unique pour `Bool` et `Char` ; vérifier quels chemins de lecture
> l'appellent avant de conclure où le canal se perd.

### 1.4 — Guard-narrowing et inductions `while`

Une garde de boucle `i < N` borne `i` par le haut ; une induction
`j = i*i; j += i` (init non constante, réassignée dans un `while`) est
prouvablement dans `[i*i, N)`.

**Fait manquant** : (a) la condition d'un `while` borne l'induction, (b) les
inductions à init non constante ou réassignées dans un `while`. Le premier
volet est établi pour `for-of` : le graphe relationnel pose `lo <= v < hi` sur
la garde vraie de l'en-tête (`hir_analyses/bounds/relational/graph/cfg/stmt.rs`,
`range_guard`, test `test_cfg_forof_range_seeds_the_induction_bounds`).

**Où** : `hir_analyses/bounds/relational/graph/cfg/stmt.rs` (écriture de la
garde) et `hir_analyses/bounds/range` (intervalle de l'induction).
> **À reconfirmer :** que la garde d'un `while` ne soit pas déjà consommée par
> le même chemin `assume` ; le test ci-dessus ne couvre que `for-of`.

**Ce qui bloque** : l'induction à init non constante n'a pas d'intervalle
d'entrée, et le `while` n'a pas de forme d'en-tête reconnue par `range_guard`.

**Bench / repro** : `euler10` `sieve[j]` — la boucle la plus chaude, et le check y est
**redondant avec la garde `j < N` elle-même** ; `arraylist` (LCG) ; `simd_sort`
(`while (i < N)`).
**Garde** : à écrire — un sample `compile_pass` où le check de `sieve[j]`
disparaît sous `-O1`, et un contre-exemple où l'induction n'est pas bornée et le
check reste.
**Coût** : 🟡.
**Dépendances** : aucune.

### 1.5 — L'accumulateur saturant

```
acc += x;
if (acc > 1e9) { acc -= 1e9; }
```

Le `select` du clamp crée une dépendance portée par la boucle sur `acc`, et le
cost model de LLVM refuse alors de vectoriser.

**Fait manquant** : prouver `acc + max_x < 2e9`, tenir l'accumulateur en `i64`
dans la boucle et clamper une seule fois en sortie.
**Où** : la preuve de borne vient de `hir_analyses/bounds/range` ; le
réemballage est un transform sema, `hir_passes/loops/auto_vectorize/reduce.rs`
(`analyze_reduction`) qui ne reconnaît aujourd'hui que l'accumulateur nu.
**Ce qui bloque** : aucun intervalle n'est établi sur la somme portée par la
boucle, et la forme avec clamp conditionnel est refusée comme corps non
réduction.
**Bench / repro** : la forme du corps ci-dessus (`acc += x` suivi d'un clamp).
**Garde** : à écrire — un test de `reduce.rs` qui voit la réduction vectorisée
sous la forme clampée, et qui échoue sans la preuve.
**Coût** : 🔴.
**Dépendances** : débloque §2.1 (la réduction vectorielle), le plus gros gain isolé
du catalogue.

### 1.6 — Le plafond d'un paramètre de méthode de classe

`arr.size.ovf` a tout son mécanisme — `nonneg_values` porte l'intervalle,
`read::program::proven_count_ceiling` le lit (`hir_codegen/read/program.rs`),
`mem/array_size.rs` émet le produit nu — et il lui manque un plafond sur les
comptes réels. Le `newCap` de `__rehashInto` / `__growTo` est un **paramètre**,
et `nonneg_params` ne sème pas les méthodes de classe.

**Fait manquant** : un plafond fini, prouvé, sur le paramètre `newCap` d'une
méthode de classe, pour que le produit `newCap × sizeof(elem) + header` tienne.

**Où** : l'écriture est `hir_analyses/bounds/range` (sème `nonneg_params`) ; la
lecture est `read/program.rs::proven_count_ceiling`, déjà en place.
> **À reconfirmer :** le point exact où `nonneg_params` est semé, et qu'il
> n'exclut que les méthodes de classe.

Le skip `carried_body` de `range` a été soupçonné puis **mesuré inerte** : levé,
il ne change pas d'un caractère l'IR `-O0` de `hashmap_mixed`,
`hashset_intensive` ni `strmap_intensive`.

**Condition de soundness, sans exception** : `lo ≥ 0` prouvé, `hi` fini et
convertible en `u64`, `hi × sizeof(elem) + header` en arithmétique vérifiée sur
**le même** `elem_size` que la requête, et plancher et plafond issus du **même**
intervalle convergé. Un plafond sans plancher retire les deux filets d'un coup.

**Ce qui bloque** : les méthodes de classe ne reçoivent pas de semis de
paramètre non négatif, donc le plafond n'a rien à lire.
**Bench / repro** : `hashmap_mixed`, `hashset_intensive`, `strmap_intensive`
(les gardes de `malloc` de `arr.size.*`, voir §5.4).
**Garde** : à écrire — un sample où le produit de `__growTo` passe en `mul`
nue, et un contre-exemple sans plancher où la garde reste.
**Coût** : 🟡.
**Dépendances** : débloque §5.4.

### 1.7 — La croissance calculée *dans* le helper

Le transfert de croissance prouve `cap' ≥ cap` en lisant le produit
`self.cap * k` **au site d'appel** (`grow.rs` : `GrowHelper` exige que la valeur
vienne d'un paramètre). Un conteneur qui calcule sa nouvelle capacité dans le
helper est invisible à ce transfert. Deux formes coexistent dans la stdlib. `ArrayList.__growTo(self.cap * 2)` rend
la croissance lisible au site d'appel, et `len ≤ data.length` se prouve ;
`StringBuilder._reserve`, qui double en boucle, ne le permet pas.

`len ≤ data.length` est ce qui borne `self.data[self.len]` — la source des
`panic_oob` de `strmap_intensive`. **Aligner la stdlib n'est pas la sortie** :
`_reserve` doit couvrir `need` d'un seul coup, et une boucle d'appels
`__growTo` ferait un malloc + copie par doublement.
**Fait manquant** : l'invariant de boucle monotone `newcap ≥ self.cap` à travers
`while (newcap < need) { newcap = newcap * 2; }` — base et pas, la forme que le
tier whole-program propose déjà et que le solve d'invariant de classe n'a pas.

**Où** : `hir_analyses/bounds/relational/trace.rs::wp_loop_check` (forme base /
pas, établie au tier whole-program) ; `grow.rs` (transfert de croissance, côté
site d'appel).
**Ce qui bloque** : le solve d'invariant de classe ne reconnaît pas la boucle de
doublement comme un pas monotone.
**Bench / repro** : `strmap_intensive` (`panic_oob` sur `self.data[self.len]`).
**Garde** : à écrire — un sample `compile_pass` où `_reserve` ne laisse plus de
garde sur `data[len]`, et un contre-exemple où `need` n'est pas borné.
**Coût** : 🟡.
**Dépendances** : aucune. Une correction par alignement de la stdlib est refusée
(voir le texte ci-dessus).

### 1.8 — Un terme d'interface pour un champ du receveur

Les 5 `panic_oob` de `strmap_intensive` sont dans `StringBuilder._writeI64` /
`._reverseRange` (`text/text.axle`), pas dans le bench. La chaîne attendue est
une postcondition de `_reserve` et une précondition de `_reverseRange` — **deux
relations sur les champs du receveur**. `whole_program/keys.rs` n'énumère que
`Term::Param(i)` et `Term::ContainerSize(Place::Param(i))`, et
`TERMS_PER_PARAM = 3` : le fait ne peut être énoncé dans aucun des deux sens,
alors que `terms::PlaceField` / `PlaceFieldLen` existent déjà.

**Fait manquant** : énoncer, dans le domaine relationnel, une relation sur un
champ du receveur (`PlaceField` / `PlaceFieldLen`) au lieu du seul paramètre.
**Où** : `whole_program/keys.rs` (énumération des termes), `TERMS_PER_PARAM`.
> **À reconfirmer :** le chemin exact de `whole_program/keys.rs` sous `hir_analyses/bounds/`.
**Ce qui bloque** : `keys.rs` n'énumère que `Term::Param(i)` et
`Term::ContainerSize(Place::Param(i))` ; le fait ne s'énonce dans aucun sens.
**Bench / repro** : `strmap_intensive` (5 `panic_oob` dans
`StringBuilder._writeI64` et `._reverseRange`, `text/text.axle`).
**Garde** : à écrire — un sample où la postcondition de `_reserve` couvre
`_reverseRange`.
**Coût** : 🟡.
**Dépendances** : bloqué sur §1.12.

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

**Où** : `hir_analyses/loops/trip_count.rs` (`record_trip`) et
`hir_analyses/shared/mul_induction.rs::while_trip_count` (seul le `while` qui
double y est prouvé) ; le verdict `HirTripCount` vit dans
`crates/0-base/axle_hir/src/stmt/trip_count.rs`.
**Ce qui bloque** : `range` ne stocke l'intervalle de `rem` qu'à deux positions.
**Bench / repro** : les queues de `text/hashing.axle` et `text/text.axle` (`while
(j < rem)` à pas `+1`, `@vectorize(disable)` écrit dans la source).
**Garde** : à écrire — un sample où la queue n'a plus de `@vectorize(disable)` et
un test `trip_count` qui rend `AtMost`.
**Coût** : 🟢.
**Dépendances** : aucune.

### 1.11 — Une preuve de **largeur**, pas de valeur

Établi : `HirCastExpr::narrowing_fit` (stampé par `hir_analyses/bounds/range/carry.rs`,
lu par `expr/casts.rs::narrow`) fait émettre `trunc nsw` là où `range` prouve que
l'opérande tient dans la cible. LLVM ne replie pas `sext (trunc nsw x)` à partir du
drapeau : `narrowing_roundtrip` (sema) retire la paire de l'arbre.
**Les sites que les revues d'IR citent n'en font pas partie** : `dijkstra_heap` (`ArrayList.get(i as i32)` dans
les deux boucles de sift) et `graph_bfs_hashset` (`queue.size() as i64` par
tour) gardent leurs comptes inchangés, parce que leurs valeurs viennent de la
mémoire ou d'une taille de conteneur et qu'aucun intervalle ne les borne.

**Fait manquant (résidu)** : une taille de conteneur rendue en `i32` ne dépasse
pas `i32::MAX`. Le calcul de plafond existe pour les invariants de classe
(`relational/interproc/size_ctx.rs`, `size_ceiling`) ; le rendre disponible au
témoin de troncature couvrirait ces sites sans demander un intervalle à la valeur.
> **À reconfirmer :** la ligne `size_ctx.rs:88` citée auparavant, et que
> `size_ceiling` soit appelable depuis `narrowing_fit`.

### 1.12 — Les trois pièces interprocédurales

Documentées, non attaquées. Les deux premières ferment le gap de
`dijkstra_heap` :

- **Le join-recovery** intra `if (size < h.size()) set else add` (meet-drop ;
  exige le sous-graphe `size` dans `close_over`).
- **Le pont dataflow → `fault_lower`** pour l'idiome `recv.get(i)` /
  `recv.set(i)` — `fault_lower` est un walk de garde syntaxique et ne lit pas
  la dataflow.
- **Le résumé interprocédural général** (`interface.rs`) : substrat testé, mort.

**Fait manquant** : les trois faits ci-dessus, chacun une projection de l'état
relationnel ou dataflow vers le site qui l'utilise.
**Où** : `hir_analyses/bounds/relational/` (join-recovery, `close_over`) ;
`fault_lower` (walk syntaxique de garde, sans lecture de la dataflow).
> **À reconfirmer :** les chemins exacts de `fault_lower` et de `interface.rs`.
**Ce qui bloque** : deux de ces pièces ne sont pas câblées ; la troisième n'a
aucun appelant.
**Bench / repro** : `dijkstra_heap` (`recv.get(i)` / `recv.set(i)` dans la boucle
de sift).
**Garde** : à écrire — un sample `dijkstra_heap`-like où le contrôle de borne
disparaît sous `-O1`.
**Coût** : 🟡.
**Dépendances** : bloque §1.8 et §1.13.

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
sur les champs de son receveur au site d'appel.

**Où** : la lecture de référence est `.claude/docs/sema/typing/bounds-analysis.md`
(table « Tier 0 ») ; l'écriture serait dans `hir_analyses/bounds/range` pour la
règle `a - (a / b) * b`, et dans `hir_analyses/bounds/relational` pour les deux
projections.
**Ce qui bloque** : les deux projections attendent §1.12 ; la règle de `range`
ne dépend de rien et peut partir seule.
**Bench / repro** : le programme `tests/programs/md5` (`tail[len - (len / 64) * 64]`,
`self.block[self.blockLen] = 0x80`, `putWord` après `reserve(4)`).
**Garde** : à écrire — une règle de `range` sur `a - (a / b) * b` et un sample
qui ne garde plus `tail[…]`.
**Coût** : 🟡.
**Dépendances** : §1.12 pour les deux projections ; la règle de `range` est libre.

### 1.14 — Un champ borné dont l'adresse est prise, et le bras mort de `r.inclusive`

Deux restes de la lecture des fenêtres de champ et des ranges tenus. (1) Un champ borné dont l'adresse
est prise (`&c.v`) se lit encore comme sa fenêtre, alors qu'une écriture par cette adresse saute la porte de
stockage ; un paramètre a le même précédent, un local est empoisonné sur `&`. Il faut un ensemble
`AddrOf(Field)` du programme entier. (2) `for (i of r)` sur un range tenu écrit deux boucles sous
`if (r.inclusive)` ; le bras inclusif est mort à l'exécution quand le constructeur est un `lo..hi`, mais
`0..=4` sur un `i32[4]` y garde son test. **Repro** : `let r = 0..4; for (i of r) { s += a[i]; }`, premier
`Index` du HIR `Checked`. **Fait manquant** : la valeur de `r.inclusive` connue au constructeur et la notion
de bras inatteignable dans l'interpréteur. **Garde** : à écrire. **Coût** : 🟡.

### 1.15 — Les stamps de range arrivent après les transforms qui les liraient

Ce que `range` prouve est un fait de flux, posé en phase 5 après `cse`, `licm` et `auto_vectorize` : ces trois
rangées ne le voient pas (un diviseur borné seulement par `range`, comme l'induction de `for (d of 1..n)`,
n'est ni hissé ni fusionné), et le plafond que `range` stampe sur un `for` (`range/counter.rs`) arrive après
`loop_unroll` et `auto_vectorize/legality.rs`, donc il n'atteint que le poids `!prof`. `index_signedness` tourne
avant `range` et ne lit pas ses intervalles : `seed & 255` reste `Signed` et un `lo..hi` borné par `range`
reste `MixedSigned`. **Repro** : `let i : i32 = seed & 255; a[i]` attend un `zext` ; `for (i of 0..n)` avec
`n` seulement borné par les sites d'appel garde son `loop_unroll` d'origine.

**Ce qui est décidé.** Faire tourner `range` avant les mouvements est **faux** : un fait de flux est vrai à
la position du nœud, et `licm` déplace un `let` vers un préheader de boucle qui peut ne jamais tourner (un
diviseur `≥ 1` seulement sous `while (d > 0)`, hissé, devient un `sdiv` par 0). Tant que la dernière
rangée de mouvement n'a pas tourné, le HIR ne porte que des faits **indépendants de la position** :
littéraux, et fenêtres déclarées de slots que le corps n'écrit ni ne prend par adresse (`BoundedSlots`, qui
alimente déjà `div_guard`, `trip_count`, `LaneSpan::is_profitable` et `window_seed`). Les faits de flux restent
posés après les mouvements, sur le nœud, par `range`.

**Ce qui reste (P, zéro interprétation de plus).** `range` relève sur le nœud, monotone et par une porte
chacune : `idx_signedness` vers `KnownNonNeg` et `RangeBinary.signedness` vers `BothNonNeg`. Rejetés : une
passe d'intervalles avant les transforms (non sûre), la même passe deux fois (double le coût de `range`), une
pré-passe incrémentale (le `len_source` manque avant). **Garde** : à écrire, un test où `range` relève
`idx_signedness` sans jamais l'abaisser. **Mesure avant de commencer** : temps de compilation sur
`tests/programs/jpeg`, `md5`, `mario3d` (`axle build -O 2 --timings`, médiane de 5) et `--emit=decisions`
avant/après. **Coût** : 🟡.

### 1.16 — Ce que le plafond d'une boucle n'atteint toujours pas

Le `trip_count` est stampé depuis les intervalles pour un `for` (`range/counter.rs`), mais
`short_trip` ne raffine que `while` ; `auto_vectorize/bounds.rs` (`owed_prechecks`) refuse un départ runtime
même `i32<0..3>` et ne retire pas le precheck quand `n : i32<0..N>` couvre le buffer ; `array_move.rs` refuse
tout memset/memmove à borne runtime ; `bind_induction_range` ne lie que des bornes littérales ;
`mul_induction.rs` ignore la fenêtre de la variable ; `licm/load_hoist.rs` traite tout `Index` comme
trappant même `Elided`. **Repro** : `for i of 0..n { t = t + a[i]; }` avec `n : i32<0..6>` puis `memmove`
sur la même plage. **Fait manquant** : lire l'intervalle de `hi` dans chacun. **Piège** : `AtMost` est un
majorant ; un range vide se clampe. **Coût** : 🟡.

### 1.17 — La non-négativité est réécrite, et `range` n'alimente pas `index_signedness`

`range` enregistre maintenant les indices et les bornes de boucle prouvés `≥ 0` dans `nonneg_values`, et une
fenêtre `lo >= 0` sème `index_signedness` ; rien ne lit encore ces entrées. Restent : l'ordre
(`index_signedness` tourne avant `range`, voir 1.15), et les lectures littérales seules de
`strength_reduce.rs` (`dividend_is_nonneg`), `loop_bounds_hoist/exactness.rs` et `keys.rs`. **Repro** :
`let i : i32 = seed & 255; a[i]` attend un `zext`. **Fait manquant** : que `index_signedness` lise le fait
d'intervalle par la porte unique `nonneg_facts`. **Coût** : 🟡.

### 1.19 — Les faits que LLVM ne reçoit pas

Trois restes. (1) `NarrowingFit` n'a pas de lecture non signée : un `UnsignedValue` donnerait `trunc nuw`
quand l'intervalle de l'opérande tient dans `[0, 2^N − 1]`, quel que soit le signe du type source, et
`range/carry.rs::narrowing_fit` (`settle_value_fit(fits: bool)`) est le seul écrivain, à étendre à trois
verdicts ; `casts.rs::narrow` lirait la variante. **Repro** : `let b : u8 = (n & 255) as u8` avec `n : u64`
sort `trunc` sans `nuw`. **Fait manquant** : la variante et son stamp, un opérande dont l'intervalle est
non négatif étant le seul cas où la lecture non signée égale la lecture signée. (2) Un champ borné ne porte
aucun `!range` à la lecture, délibérément : une écriture étrangère ou `unsafe`, et le zéro d'un objet neuf,
fausseraient la promesse ; il dépend de §1.21. (3) La fenêtre n'est annoncée que sur une fonction que seuls
des appels directs atteignent (`HirFunction::windows_are_kept`) : une valeur-fonction, une ligne de dispatch
de trait ou une cible de `spawn` n'en reçoit pas, bien que leurs appelants passent par la même porte
(`check_indirect_signature`, l'égalité exacte des signatures de trait et d'une valeur-fonction). **Repro** :
`fn f(c : i32<0..28>) : i32 { … } let g = f; g(3)` — `f` sort sans `range`. **Fait manquant** : une preuve que
chaque appelant émis hors du coercer d'arguments (la table de dispatch, le thunk de `spawn`, le pilote de
coroutine) passe des valeurs déjà tenues à la fenêtre. **Coût** : 🟡.

### 1.20 — Décisions de langage que les fenêtres rendent possibles

À ne pas décider seul. `match` sur `i32<0..2>` sans `_` (l'exhaustivité ne lit aucune fenêtre ; la couverture
d'intervalles vit au kernel, `Window::declared`) ; `E::from(r)` avec `r` dans l'ensemble des discriminants
(le `null` final est inatteignable) ; plafond d'un `new T[n]` connu (`CountCeiling`) pour choisir la pile
(`alloc_routing` tourne avant `range`) ; champs bornés empaquetés (`i32<0..28>` en un octet, impact ABI
`extern "C"`) ; `E0809` levé pour `i32<0..28>[]` et `Range<i32<0..28>>` ; surface stdlib en `Range<T>` (aucun
`Range<` dans la stdlib). **Coût** : 🟠 par point.

### 1.21 — Un champ borné dont la fenêtre exclut 0 n'est pas une prémisse

Un objet naît à zéro : une classe sans constructeur qui l'affecte, ou `var s : S;` pour un struct laissé
par défaut, écrit 0 dans le champ sans passer par la porte de stockage. Une fenêtre `[1, 5]` est donc fausse
au premier instant, et `range` ne lit une fenêtre de champ que si elle contient 0. **Repro** :
`class Cell { pub v : i32<1..5>; } … a[new Cell().v - 1]` indexait −1 quand le champ était lu `[1, 5]`.
**Fait manquant** : exiger, pour un tel champ, une affectation à chaque constructeur (le contrôle d'E0740
sur les champs dont le zéro est un propriétaire pendant, étendu au zéro hors fenêtre) ou une valeur par
défaut, et refuser `var s : S;` d'un struct qui en porte un. Alors la fenêtre devient une prémisse pour tout
champ. **Garde** : un `compile_fail` pour l'affectation manquante et l'échantillon
`bounded_field_window_without_zero_stays_checked`. **Coût** : 🟡.

### 1.22 — Dettes de forme laissées par le travail sur les fenêtres

`range/eval.rs` est à 447 lignes de production (plafond 450) avec un `eval` d'environ 400 lignes : le
couper par famille (arithmétique, conteneurs, contrôle, appels, champs). `HirUnaryExpr.exactness` n'a de
sens que pour `Neg` entier mais chaque unaire le porte : une charge utile de négation. La signature
exportée d'un module de la stdlib perd `Bounded` (`build_modules/metadata.rs`, `build/metadata.rs`) : un
appelant lit le type de base et saute le contrôle sur lequel repose la prémisse du paramètre ; inerte tant
qu'aucune source de la stdlib n'emploie de type borné, à refuser à la porte d'export le jour où une le
fera. `tables/builtin_properties.rs::code_property` est une fonction libre (CONV-041). **Coût** : 🟢.

---

## 2. La forme des boucles

### 2.1 — La réduction **masquée** n'est pas vectorisée

`euler1` : `sum += i` gardé par `i%3==0 || i%5==0`, scalaire. LLVM
dé-sélectionne même la forme branchless en branche. **Le plus gros gain isolé du
catalogue** (chiffre dans le bench, non recopié ici).

`auto_vectorize` **a** un chemin réduction (`hir_passes/loops/auto_vectorize/reduce.rs`,
`ReducePlan`) ; ce
qu'il ne fait pas est la réduction *masquée*, et son corps de boucle est un
`Assign` sur un accumulateur vectoriel, pas un `VectorOp::Store` — d'où le fait
que `loop_unroll::vector_main` l'ait longtemps ignoré.

**Fait manquant** : reconnaître la réduction masquée, et prouver que l'accu i64
ne déborde pas sur un pas vectoriel — **gaté sur §1.5**.

**Où** : `hir_passes/loops/auto_vectorize/reduce.rs` (`analyze_reduction`, qui
refuse un corps qui n'est pas une seule affectation d'accumulateur).
**Ce qui bloque** : le corps masqué n'est pas une affectation d'accumulateur nue,
et la borne de débordement du pas vectoriel n'est pas prouvée (§1.5).
**Bench / repro** : `euler1` (`sum += i` gardé par `i%3==0 || i%5==0`).
**Garde** : à écrire — un test de `reduce.rs` où la réduction masquée est
vectorisée, rouge sans la reconnaissance.
**Coût** : 🔴.
**Dépendances** : §1.5.

### 2.3 — Plafond d'unroll externe

`for pass of 0..5 { … }` autour d'une boucle chaude est entièrement déroulé :
copies d'un corps déjà déroulé, sans gain.

**Fait manquant** : un verdict « pas de déroulement » pour une boucle externe de
petit compte (≤ 8) qui contient une boucle interne non triviale.
**Où** : `hir_analyses/loops/loop_unroll/mod.rs` (stampe `LoopUnrollDirective` sur
chaque boucle) ; le verdict est `crates/0-base/axle_hir/src/stmt/loop_unroll.rs`.
> **À reconfirmer :** que l'heuristique de `loop_unroll` ne traite pas déjà ce
> cas, avant d'écrire la règle.
**Ce qui bloque** : aucun verdict n'existe pour « boucle externe de petit compte ».
**Bench / repro** : la forme `for pass of 0..5` décrite ci-dessus, dans un bench
à boucle interne chaude.
**Garde** : à écrire — un test de `loop_unroll` qui voit `Disable` sur la boucle
externe.
**Coût** : 🟢 (gain en taille d'IR et de binaire, pas en temps d'exécution).
**Dépendances** : aucune.

**Mesure (blockland, 2026-11-12).** Le cas n'est pas traité, et il se compose : la directive est
posée à **chaque niveau** d'un nid, donc les facteurs se multiplient. `McLight.copyNibble`
(`ludax/games/blockland/src/render/render_light.axle`, 17 lignes : quatre boucles imbriquées
`sec`, `ly`, `lz`, `lx`, les trois internes de compte 16, un corps de deux accès) sort de codegen
en 194 lignes d'IR dont les quatre latches portent `!{!"llvm.loop.unroll.count", i32 8}`. Après
`-O 3` : 284 527 lignes, 25 914 blocs, 8^4 = 4 096 copies du corps (8 194 gardes
`axle_panic_oob`, 17 408 stores). C'est 36 % des lignes du module et, passé par `llc -O3`,
1 501 793 octets de code sur les 3 285 653 du programme entier, soit 46 % du texte pour une
fonction qui tourne deux fois par colonne éclairée. Même forme, plus petite : `pkShrink`
(`ludax/src/render/pathlight/pathlight_post.axle`, deux latches stampés) passe de 184 à 15 632
lignes et 100 Ko ; `McView.fillCache` (trois latches stampés) de 403 à 27 509 lignes. Relevé sur
`axle 0.20.0-dev` (`cc52237` puis `9dff274`) et identique sur la release `0.20.0`. Le coût n'est
donc pas que de la taille : le temps de build (`-O 3` : 59 s pour le binaire) et le cache
d'instructions du fil qui exécute 1,5 Mo de code linéaire sont à mesurer, et la ligne **Coût**
ci-dessus à relever en conséquence. Règle minimale que la mesure suggère : ne pas stamper un
compte sur une boucle qui contient une boucle elle-même stampée.

### 2.4 — Fusion de boucles

`nucleotides` relit `seq` dans chacune de ses boucles : une passe à
fenêtre glissante diviserait le trafic par 5 (`seq` est immuable, les tables de
comptage sont disjointes). Même forme, plus petite, sur `fill` puis `consume`
du même tableau.
**Fait manquant** : la preuve d'absence de dépendance entre les deux corps.
**Où** : aucun fait de ce type n'est stampé aujourd'hui ; l'écriture serait une
passe `hir_analyses/loops`, le verdict étant lu par `loop_unroll`.
**Ce qui bloque** : il n'existe pas d'analyse de dépendance inter-boucles, et
`seq` n'est pas identifié comme immuable à travers les deux boucles.
**Bench / repro** : `nucleotides` (`seq` relu dans chaque boucle).
**Garde** : à écrire — un sample où les deux boucles sont fusionnées, et un
contre-exemple où un `seq` écrit entre elles interdit la fusion.
**Coût** : 🟡.
**Dépendances** : aucune.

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

**Où** : `hir_passes/loops/auto_vectorize` (refus énumérés, dans l'ordre du
test) ; la transposition en registres serait une écriture de surface (`shuffle`
sur des `Vec`, `crates/0-base/axle_hir/src/expr/vector_op.rs`).
**Ce qui bloque** : aucun `VectorOp` ne transpose, et la forme SoA → bloc n'est
pas reconnue.
**Bench / repro** : `quantizeBatchScalar`.
**Garde** : à écrire — un sample `simd` qui transpose 16 lanes et compare au
scalaire.
**Coût** : 🟡.
**Dépendances** : bloqué sur la forme des données, pas sur une passe ; §1.3 pour
`pmullw` (preuve d'intervalle 16 bits, §1).

### 2.7 — Le vectoriseur choisit la mauvaise boucle du nid

`BlockBatch.fill` remplit un tableau par blocs (`samples[p · 16 + b]`). À l'IR
brut, la fonction ne contient **aucun** `masked.scatter` ; l'IR final en porte
des `vpscatterqd`. C'est LLVM qui les a créés : devant un nid de trois
boucles, il a vectorisé la boucle intérieure `x` (pas 16 en mémoire) au lieu de
la boucle `lane` (pas 1), et une vectorisation à pas 16 est un scatter.

**Où** : `hir_analyses/loops/loop_unroll/strided.rs` (détecteur de scatter à pas
non constant, qui stampe un directive) et `loop_unroll/mod.rs` (un
`LoopUnrollDirective` par boucle, sans verdict sur l'ordre du nid).
**Ce qui bloque** : aucun fait ne dit « cette boucle est la mauvaise » ; le
détecteur ne regarde qu'une boucle à la fois.
**Bench / repro** : `BlockBatch.fill` (remplissage par blocs de 16).
**Garde** : à écrire — un test d'IR où la boucle `lane` porte le hint et la
boucle `x` ne vectorise plus en scatter.
**Coût** : 🔴.
**Dépendances** : aucune.
`vpscatterqd` est la pire instruction vectorielle de Zen — centré sur un
`vpscatterqd` matériel, puis sur une boucle scalaire déroulée, pour un
remplissage de huit octets.

**Fait manquant** : un ordre d'échange (`llvm.loop.interleave` / l'échange du
nid) — ou, côté Axle, la reconnaissance que la boucle contiguë du nid est
l'extérieure et le stamp d'un hint en conséquence. `loop_unroll` stampe déjà un
`LoopUnrollDirective` par boucle ; il n'a pas de verdict pour « cette boucle est
la mauvaise ».

---

### 2.8 — Un corps à plusieurs stores n'est pas vectorisé, et c'est la conversion couleur

`auto_vectorize` n'admet qu'un corps d'**une** écriture, indexée comme ses sources :
« the body is not one `d[i] = <expression>` », 39 des 70 refus que le journal de
décisions enregistre sur `tests/programs/jpeg` (22 autres tombent sur « a bound is not a
literal », 2 sur « not a same-index rebuild »).
La conversion RGB → YCbCr de `convertRowsScalar` est trois stores et trois lectures à
pas 3 (`pixels[3x]`, `[3x+1]`, `[3x+2]`) : elle est refusée. À `-O3`, LLVM la vectorise
lui-même — `<48 x i8>` chargé, trois `shufflevector` à pas 3, la multiplication fixe en
`<16 x i32>`, lisible entre l'entrée et `convertRowsScalar.exit` de `transformMcuRow`.
À `-O1`, où le vectoriseur de LLVM ne tourne pas (`vector.body` : zéro dans l'IR `-O1`
de jpeg), elle reste scalaire.

**Mesure.** `tests/programs/jpeg`, kodim01, `-q 75 --sampling 420 --bench 7`, par
duplication de l'appel (le second passage réécrit le même résultat) : l'étape couleur
coûte 0,625 ms à `-O1` contre 0,220 ms à `-O3`, sur un encodage qui passe de 1,49 à
0,90 ms. Deux tiers de l'écart `-O1` → `-O3` tiennent donc à cette seule boucle, et
`-O1` est le niveau par défaut.

**Fait manquant** : les deux faits que sema sait déjà énoncer séparément et n'emploie
pas ensemble — la boucle a une borne commune aux trois stores, et les trois tableaux
de destination ne s'aliassent pas (chacun est le champ d'un objet distinct). Le second
est la preuve d'alias que §5.1 réclame.

**Où** : `hir_passes/loops/auto_vectorize/` (le refus « one store ») ; le cadre existe
déjà (résidu scalaire, version de réduction).
**Ce qui bloque** : admettre un corps multi-store demande une preuve de non-alias entre
destinations, que le module ne sait pas lire (§5.1). La source déplacée `s[3·i + k]`
est déjà reconnue par le vectoriseur de LLVM ; c'est l'alias qui manque.
**Bench / repro** : `tests/programs/jpeg` (`bench/run_matrix.ps1`), l'oracle scalaire
étant déjà écrit (`src/color/ycbcr_scalar.axle`).
**Garde** : un sample qui compare la conversion vectorisée à l'oracle scalaire sur
trois largeurs (multiple de 16, résidu, 1 pixel).
**Coût** : 🟡.
**Dépendances** : §5.1 (fait d'alias) ; §1.3 si la largeur 16 bits (`pmullw`) est
visée.

---

## 3. Les effets — ce qu'un appel ne fait pas

### 3.4 — Le chemin froid d'un `catch` n'est pas marqué froid

Partiellement établi : `branch_weights.rs` porte un `BranchProfile::ExceptionUnwind`
(`!prof`) sur la branche de levée après le poll `axle_has_exception`
(`optimization/metadata.md`, section `!prof`). Restent deux points. Les points
d'entrée du `try`/`catch` ne portent pas d'attributs. La table des classes
d'exception est enregistrée une fois par processus dans tout programme qui
contient un `try`, et ces appels survivent à `-O3`.

**Fait manquant (résidu)** : pour l'enregistrement, décider à l'émission si ce
programme peut lever cette classe (la question que pose la section 7 pour
l'appel de levée). Pour le `catch` lui-même, un `BranchProfile` sur le test du poll,
à distinguer de `ExceptionUnwind`.
> **À reconfirmer :** que la branche `catch` (et non seulement le chemin de
> levée) reste non pondérée, et que l'enregistrement de la table soit émis
> inconditionnellement.

---

### 3.5 — Un spawn à résultat boxé paie un poll d'exception même quand la cible est prouvée non-throwing

`widen_call_result` émet `axle_has_exception()` avant de boxer tout résultat
composite (`Tuple`, `Array`, `User` non-handle), sans consulter le fait
`may_throw` du callee — alors que le fid est disponible sur les deux formes
(`ConstructorLaunch.ctor_fid`, `resolve_callee`). Tous les autres sites du
fichier sanctionnent leur poll par le stamp ; la règle documentée dans
`exceptions.md` (« codegen skips the check for calls proven non-throwing »)
n'est pas suivie ici.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/thunk.rs` (`widen_call_result`).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md`, `.claude/docs/codegen/lowering/concurrency.md`.

**Ce qui manque** : rien — le fait existe (`callee_may_throw`), c'est la lecture
qui n'est pas faite sur ce site. Le coût est un appel runtime non pliable par
spawn à résultat composite non-throwing.

**Garde** : un test IR-text : un spawn d'une fonction prouvée non-throwing à
résultat boxé n'émet pas `axle_has_exception`.

### 3.6 — La chaîne de catch construit une cascade `icmp eq`/`or` en O(sous-classes) par clause

Chaque clause `catch` compare le type id de l'exception contre chaque
sous-classe attrapable par une chaîne d'`icmp`/`or` — O(classes) par clause,
O(clauses × classes) par site. Le même fichier sait faire autrement : le
dispatch de trait construit déjà un `TagSwitch` en O(1) par bras.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs` (chaîne de catch).

**Docs** : `.claude/docs/codegen/lowering/exceptions.md`.

**Ce qui manque** : le switch sur les ids pour la chaîne de catch — la forme
existe dans le fichier, la clause de catch ne l'utilise pas.

**Garde** : un test IR-text sur un catch multi-classes : le bras est un
`switch`, pas une cascade d'`icmp`.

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

**Fait manquant** : une longueur de chaîne matérialisée une fois par sema et lue
par le hash et par `equals`.
**Où** : aucun stamp de longueur n'est trouvé ; le lowering des chaînes est
`hir_codegen/` (à reconfirmer avant d'écrire la passe).
> **À reconfirmer :** le chemin exact qui calcule aujourd'hui la longueur au
> hash et à `equals`.
**Ce qui bloque** : la longueur n'est pas un fait de `HirProgram` ; le hash
rescanne le NUL.
**Garde** : à écrire — un test d'IR sur le hash : un seul scan.
**Coût** : 🟡.
**Dépendances** : aucune.

---

## 5. La mémoire, et ce qu'on en dit à LLVM

### 5.1 — TBAA / noalias distincts pour tableaux parallèles

`keys`/`vals`, `ctrl`/`data`, `states`/`values` : may-alias parasite entre des
tableaux dont sema sait qu'ils sont disjoints.

**Fait manquant** : la disjonction de deux tableaux d'un même objet, stampée par
sema, pour que codegen la transcrive en `noalias` ou en tag distinct.
**Établi** : l'arbre TBAA struct-path existe (`tbaa/tree.rs::field_tag`, un tag
`{struct, feuille, offset}` par champ) : deux **champs** d'un même type sont
donc déjà distincts. Le résidu est le cas des tableaux parallèles, qui sont des
pointeurs `T[]` de même élément, donc de même feuille.
**Où** : l'écriture serait une passe `hir_analyses` (la disjonction), la lecture
`hir_codegen/optimization/metadata/tbaa/`.
> **À reconfirmer :** que la disjonction de `keys`/`vals` ne soit pas déjà
> portée par l'`AliasMap`.
**Ce qui bloque** : aucun fait de disjonction entre deux `T[]` d'un même objet.
**Bench / repro** : les paires `keys`/`vals`, `ctrl`/`data`, `states`/`values`.
**Garde** : à écrire — un test d'IR où deux loads de tableaux parallèles portent
des tags distincts.
**Coût** : 🟡.
**Dépendances** : aucune.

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
`load <16 x i32>` sur un `i32[]` sort à `align 4`.

Et la formule elle-même est conservatrice sur un point que le DCT paie : elle
calcule `gcd(align(base), sizeof(elem))`, correct pour un `i` **libre**, mais
l'index d'une boucle DCT est `i ≡ 0 (mod 16)`. La garantie réelle est alors
`min(align(base), align(elem) << ctz(i))` — le `gcd` ignore les bits bas nuls de
l'index, qui sont exactement l'information disponible.

**Fait manquant** : un stamp `AllocGuarantee` (ce que l'allocateur promet pour ce
palier), lu par `lane_align` à la place de l'alignement revendiqué ; et le
`ctz` de l'index quand il en a un. Même sujet que §6.0 (l'`align(n)` en position
retour, bloqué côté kernel).

**Établi** : le transport d'un alignement prouvé existe (`ProvenAlignment` dans
`axle_codegen_kernel/src/attributes/align.rs`, et `lane_align` dans
`vector_builtins/memory.rs`, qui lit l'alignement de l'élément).
**Où** : l'écriture serait un stamp `AllocGuarantee` côté `hir_analyses`, lu par
`lane_align`.
**Ce qui bloque** : aucun stamp ne porte ce que l'allocateur promet par palier.
**Bench / repro** : un `load <16 x i32>` sur un `i32[]`, qui sort à `align 4`.
**Garde** : à écrire — `tests/integration/vector_access_align_ir.rs` étendu au
cas d'un palier, rouge sans le stamp.
**Coût** : 🟡.
**Dépendances** : §6.0 de `perf.md` (l'`align(n)` en retour, côté kernel).

### 5.3 — `noalias` au **site d'appel** d'une allocation qui ne s'échappe pas

La déclaration de `malloc` porte `noalias` en retour (catalogue d'attributs) ;
ce qui manque est l'attribut au site, quand sema sait que le résultat ne
s'échappe pas.

**Établi** : le `noalias` de retour n'est posé que sur une allocation prouvée
fraîche (`.claude/docs/codegen/optimization/attrs-param.md`, « noalias on the
return » ; `axle_codegen_kernel/src/attr_plan.rs::allocator_plan`).
**Fait manquant (résidu)** : le même attribut au site d'appel, quand l'objet ne
s'échappe pas, décidé par sema et non au lowering.
**Où** : l'écriture serait dans `hir_analyses/escape` ; la lecture au site
d'appel dans `hir_codegen/mem/`.
> **À reconfirmer :** le point exact du site d'appel où l'attribut serait posé.
**Ce qui bloque** : l'escape analysis ne stampe pas un fait « non échappé » lisible
au site.
**Garde** : à écrire — un test d'IR sur un `malloc` non échappé qui porte
`noalias` au site.
**Coût** : 🟡.
**Dépendances** : aucune.

### 5.4 — Les deux gardes de `malloc`, et ce qui les bloque

Deux motifs subsistent dans l'IR des benchs `collections/` : la garde de signe du
compte (`arr.size.cmp`) et le produit de taille vérifié (`umul.with.overflow`).
Les deux mécanismes sont en place et tirent dès qu'une borne existe :
`array_count_check_downgrade` dégrade la garde de signe sur un compte que `range` a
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

`arr.free.guard.null` subsiste à chaque libération de champ tableau. Le fait « ce champ reçoit une
allocation fraîche au constructeur et n'est jamais remis à null » n'est stampé
nulle part, et ça touche `synth_dtor`.

**Où** : `hir_builder/synth_dtor/mod.rs` (le destructeur synthétisé, testé par
`synthesises_dtor_for_owned_array_field`) ; la garde est émise par
`hir_codegen/mem/`.
**Ce qui bloque** : aucun fait « champ alloué au constructeur, jamais remis à
null » n'est stampé ; le destructeur ne peut pas l'omettre.
**Bench / repro** : `arr.free.guard.null` dans l'IR des benchs `collections/`.
**Garde** : à écrire — un test d'IR où le destructeur d'un champ tableau
n'émet plus la garde.
**Coût** : 🟢.
**Dépendances** : aucune.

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
const-fold de `cbrt`/`hypot`, `round` → `@llvm.round`. Et `Math::sinCos` est **deux appels** (`sin` puis `cos`, pas de
fusion `sincos`).

Les réductions **flottantes** ne sont pas ici : la réassociation est illégale
sous `FpMode::Contract`, et c'est `@float(fast)` qui l'ouvre, à la seule source
qui l'écrit.

**Établi** : `FpMode` (`crates/0-base/axle_hir/src/program/model/function.rs`) et
le refus des sommes flottantes sans `FpMode::Fast` (`auto_vectorize/reduce.rs`).
**Fait manquant** : les transformations ci-dessus, chacune sous un fait stampé
par sema, pour qu'un `@float(fast)` ouvre la voie sans que codegen la redécide.
**Où** : `hir_passes/` (le stamp) et `optimization/intrinsics/fast_math.rs`
(la lecture, pilotée par `HirFunction.fp_mode`).
**Ce qui bloque** : `arcp`, `nnan` et `fptosi.sat` ne sont pas stampés par sema.
**Bench / repro** : `simd_sort` (`fdiv /1000`, fixups NaN de `fmax`) ; `math`
(`cbrt`, `hypot`, `round`).
**Garde** : à écrire — un test d'IR où `fdiv` par constante porte `arcp` sous
`@float(fast)` seulement.
**Coût** : 🟡.
**Dépendances** : aucune.

---

### 5.8 — Un tableau statique passé par une expression temporaire est copié à chaque site

`array_arg_pointer` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`)
n'a d'adresse à passer que pour un `Local` ou un `Param`. Pour tout autre tableau
statique — un littéral en argument, le résultat d'un appel — il lowere la valeur
et la spille dans une alloca d'entrée, une fois par occurrence. Sémantiquement
sain ; le reste est une copie du tableau par site d'appel.

**Fait manquant** : que sema stampe, pour l'argument, qu'il est un tableau
temporaire dont l'adresse peut être passée sans copie (ou qu'il est un `Local`
après matérialisation). Aujourd'hui la décision se prend au lowering.
**Où** : `expr/args.rs::array_arg_pointer` (lecture) ; l'écriture du stamp
serait dans `hir_passes` / `hir_analyses`, selon CONV-001.
**Bench / repro** : aucun site chaud connu ; à reprendre le jour où un site chaud
passe des tableaux temporaires.
**Garde** : `test_array_arg_pointer_spills_each_computed_argument_for_itself`
(`expr/args.rs`) tient qu'une occurrence a sa propre spill ; à remplacer par le
test du stamp quand il existe.
**Coût** : 🟢.
**Dépendances** : aucune.

---

### 5.9 — Un récepteur de type valeur-tableau se répand dans une alloca d'entrée par site d'accès

Pour un récepteur de type valeur-tableau non-`Local`/`Param`, chaque accès
`arr[i]` matérialise le récepteur dans sa propre alloca d'entrée (alloca +
copie), sans CSE inter-sites : `arr[i]` et `arr[j]` sur la même expression
calculée dupliquent le spill.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/receiver.rs` (`entry_alloca_init` par site).

**Docs** : `.claude/docs/codegen/lowering/memory.md`.

**Ce qui manque** : un fait « ce récepteur d'accès est déjà matérialisé dans ce
bloc » (la famille de caches par bloc de `ctx/cache/` est la porte) ; le
prérequis est de prouver que l'expression réceptrice est pure et sans effet de
bord entre les deux sites — un fait que le decision journal pourrait porter.

**Garde** : un test IR-text : deux accès sur le même récepteur calculé partagent
une alloca.

## 6. Le backend et l'éditeur de liens

| Item | Ce qui bloque |
|---|---|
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
| CSE / GVN inter-bloc (PRE) | Un arbre de dominateurs sur le HIR. Aucun n'existe ; seule brique : `axle_sema_kernel::cfg::CfgGraph` + `solve_forward`, utilisée par `drop_insertion` seul. |
| LICM : hoisting de sous-expressions | Le vrai cœur LICM. Minter via `LocalMinter` (**pas** les internals privés de `cse.rs`, qui hardcodent `_cse`). |
| LICM : appels purs invariants | La passe n'a pas accès au `HirProgram` ; la purité vit dans `HirProgram::purity`, **pas** sur `CallEffect`. |
| Escape : fusionner les deux walkers | Le collecteur stack n'a pas le fixpoint « held-by-container » du walker arène. Gain structurel (arène → stack généralisé), risque de soundness élevé. |
| `slot_class` : coalescing d'allocas | `HirLocal` n'a pas de `slot_group` ; exige une analyse de liveness plus une lecture codegen. |
| `slot_class` : locals de lambda | `HirLambda` n'a **structurellement aucun** `locals: Vec` — les locals d'un corps de lambda n'ont aucune entrée `HirLocal` à annoter. |
| memcpy param → param | Deux `T[]` params peuvent aliaser à l'appel : le memcpy serait UB. Exige un fait `own` / `noalias` stampé dans l'`AliasMap`. |
| 2D fill/copy coalescé | Exige de détecter une paire de `ForOf` parfaitement imbriqués, de prouver l'indexation intérieure affine `row * stride + col` avec `stride` égal à la borne intérieure (contiguïté **prouvée**, pas supposée — Axle n'a pas de tableau 2D natif), et de généraliser `recognise_fill_or_copy` à deux niveaux. Passe dédiée, une fois qu'un sample isolant la forme existe. |
| Gather vectoriel | Nouveau `VectorOp` : pas de `Gather` dans l'enum (`crates/0-base/axle_hir/src/expr/vector_op.rs`). |
| Récursion mutuelle tail | Analyse de cycle d'appels tail et fusion multi-corps. |

---

## 8. Explicitement refusés

Gardé pour que la raison ne soit pas redécouverte à chaque audit.

| Item | Raison |
|---|---|
| `SharedAlloc` → `HeapOwned` | L'escape est function-local ; un alias hors-vue casserait le refcount (UAF / double-free). |
| `NewArray` → tier arène, hors du cas confiné scalaire | Seul un `new T[n]` confiné à sa trame (`HirNewArray::lives_in_arena` : éléments scalaires, jamais agrandi, déclaré hors de toute boucle, taille hors du créneau de pile) va à l'arène ; tout autre garde libc. Une boucle est refusée parce que le rembobinage par itération est décidé après la libération ; des éléments qui se libèrent attendent un finaliseur par tableau (`§671`). `ArrayRepeat` reste refusé : `aggregates/array/repeat.rs` hard-error sur `ArenaBump` (verrouillé par test). |
| `x * (2^k ± 1)` → shift+add | Exact sous wrap, mais le gain dépend de la cible : un `imul` pipeliné bat souvent shift+add sur un cœur OoO. À gater derrière un bench. |
| Réductions flottantes | Réassociation illégale sous `FpMode::Contract` ; `@float(fast)` l'ouvre à la source qui l'écrit. |
| `unzeroed_alloc` : cover multi-store | La preuve de couverture d'index ne vaut pas son coût. |
| `monotonic_break` : ne tuer que le flag libre dans un corps de lambda | Précision résiduelle ; faible fréquence. |
| Acquérir par *store* et non par *appel* | **Refusé.** L'acquisition au site d'appel copie à chaque appel ; le callee ne stockait qu'une fois par insertion. Sur `hashmap_string`, une part des copies est libérée aussitôt par le reclaim
d'écrasement. Le coût est réel et sa mesure est dans le bench, non recopiée ici. Le récupérer demanderait que le callee sache si l'appelant garde la source : un second contrat de `put` (drapeau par appel, ou `putIfAbsent`), donc un chemin conditionnel — refusé par construction. Et ces copies ne sont pas un handicap *relatif* : le `HashMap<String, i64>` de Rust clone aussi à chaque insert (vérifié dans l'asm), et la charge reste **devant** lui malgré elles. Le vrai levier n'est pas un second contrat mais un `string` refcompté — un compteur dans l'en-tête, à l'offset où `Shared<T>` porte déjà le sien — qui remplace chaque copie par un inc. |

---

## 9. Ce que les benchs ne doivent pas faire

Deux gestes qui rendraient des benchs plus rapides sont écartés.

- **Masquer l'index k-mer** (`count8[k & 65535]`) supprime les bounds checks du
  dump `-O3`, et le masque est un no-op sémantique. Mais en C et C++ il n'y a
  aucun check à retirer : le masque y **ajoute** un `and`. Le geste transfère un
  coût des langages checkés vers les autres. Et il effacerait le seul signal
  end-to-end de §1.2, qui possède ce check comme chantier.
- **La forme roulante du k-mer** (`k = ((k << 2) | seq[idx]) & mask`) est exacte
  et plus rapide dans les quatre langages, mais elle supprime un axe que
  l'en-tête du bench nomme — et elle ne le rend pas « plus bande passante » :
  le débit de lecture reste loin d'un débit stream mono-cœur. Le
  bench passerait de borné-ALU à borné-latence-de-récurrence. Si la forme est
  voulue, c'est un bench **à côté**, pas une réécriture de celui-ci.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §883 — Final Linux executables bind external calls lazily: no opt-in `-z now`, `-fno-plt`, or explicit RELRO 🟡

The final ELF executable is linked non-PIE (`RelocMode::Static`, `-no-pie`; `crates/3-codegen/axle_codegen/src/compiler/mod.rs`), and libc/libm/pthread stay dynamic. The Unix link argv (`crates/3-codegen/axle_codegen/src/binary/linker/argv.rs`) passes no `-z now`, no `-fno-plt`, and no RELRO directive (the only `-z` is `noexecstack`). Each external call of a hot loop (libm `sin`/`cos`/`pow`) therefore goes through a PLT stub and lazy resolution, and the RELRO level is whatever the local driver defaults to, so two build machines can differ.

Repro: a loop of one million `pow` calls in an `axle bench` program; compare its `nm`/`objdump` output (a PLT call, lazy binding) with a link that adds `-Wl,-z,relro,-z,now -fno-plt`.

MISSING FACT: a performance mode, opt-in and measured, that adds `-Wl,-z,relro,-z,now` and `-fno-plt` on the Linux executable path, and an explicit RELRO level chosen by the mode rather than by the distribution. The `pin_reloc_flags` guard (module flags follow the `RelocMode`) must not change.

**Guard**: a link-argv test that the opt-in mode emits `-z now` and `-fno-plt` and that the default mode does not change its argv; a bench that shows the gain on a libm-heavy program.
**Where**: `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs`, `crates/3-codegen/axle_codegen/src/compiler/mod.rs` (`reloc_mode`), `crates/3-codegen/axle_codegen_kernel/src/target.rs` (`pin_reloc_flags`), `.claude/docs/codegen/binary/linker.md`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_PIE_RELRO_2026-07-13.md` (S3 lazy binding, S3 RELRO).

### §890 — A `match` over dense integers or enum tags lowers to a compare cascade, not to an LLVM `switch` 🟠

`match_expr` (`crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs`) tests the arms one by one: each arm emits an `icmp eq` and a `cond_br` to the next arm, so a `match` over 32 opcodes costs 32 comparisons for its last arm. `SimplifyCFG` rebuilds a `switch` only from a chain of equality tests on one value with no binding, guard or composite pattern; the arms of `match_expr` carry those forms (binders, guards, or-patterns, ranges, struct patterns), so the cascade stays. The `switch` primitive already exists (`FnBuilder::switch` in `crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs`) and serves the enum drop (`stmt/drop_enum.rs`) and the trait dispatch (`expr/trait_dispatch.rs`), but no sema pass stamps a "dense dispatch" fact that a `match` could read; a search of `crates/2-sema` finds no such fact.

Repro: a `match op { 0 => …, …, 31 => … }` in a bytecode loop; `axle build --emit=llvm` shows a chain of 32 `icmp`/`br` instead of one `switch`.

MISSING FACT: a sema stamp on the `Match` node, "every arm is a single distinct discriminant without guard" (integer literal, bool, char, enum tag without binding), read by codegen, which then emits `cg.ir().switch(...)` with one block per arm; arms with a payload keep their destructuring inside their own block. The same stamp covers the enum match (which today does not share the enum drop's `switch`) and lets the merge be a `phi` instead of the per-match merge slot.

**Guard**: a sample whose IR shows one `switch` for a dense opcode `match` (IR test), and a `compile_pass` sample where a guard or a binding in one arm keeps the cascade (no behaviour change, the non-dense case).
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_expr.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs`, `crates/3-codegen/axle_codegen_kernel/src/builder/ops.rs` (`switch`), `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/match_expr/mod.rs` (the stamp).
**Size**: L
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_SWITCH_TABLE_2026-07-13.md` (S1, S3, S3; the audit names S1 "the highest-value codegen item of the campaign").

### §920 — A `match` on an enum is a chain of tests, not a jump table 🟠

REPRO (read in the code, not run): `hir_codegen/expr/match_enum.rs` and `match_expr.rs` emit one `cond_br` per arm; a `switch` is built only in `drop_enum` and `trait_dispatch`. No density fact is stamped by sema.

**Guard**: an IR-text test on a dense six-variant `match`: the arm selection is a `switch`, not a cascade of `icmp`.
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/expr/match_enum.rs`, `match_expr.rs`; the fact is stamped in sema (`hir_analyses`).
**Size**: L.
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_SWITCH_TABLE_2026-07-13.md`; `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` §21 (lever "dense match as a jump table").

### §921 — No devirtualisation on sealed classes 🟡

REPRO (hypothesis, to be confirmed by running it): a trait call on a receiver whose class has no descendant keeps the `switch` over `__type_id`. `hir_passes/dispatch/sole_class_bodies.rs` removes that `switch` only when every descendant shares one body.

**Guard**: an IR-text test: a call on a class with no descendant is a direct call; a test that adding an override brings the `switch` back.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/dispatch/sole_class_bodies.rs` (the fact); read on the codegen side.
**Size**: M.
**Source**: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` §21 (lever "devirtualisation on sealed types").

### §922 — No profile-guided optimisation (PGO) input is consumed 🟢

REPRO (searched, not run): `grep -ri "pgo\|profile-guided"` over `crates/` and `.claude/roadmap/` returns no entry; the pipeline reads no profile.

**Guard**: a build flag that reads a profile, and an IR-text test that a hot arm receives a branch weight taken from it.
**Where**: `crates/6-tools/axle_cli/src/pipeline/`, `crates/3-codegen/axle_codegen/src/config.rs` (the pass spec).
**Size**: L.
**Source**: `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` §21 (lever "Profile-Guided Optimization").
