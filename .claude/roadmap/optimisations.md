# Optimisations — feuille de route

> Issue de l'audit IR de `tests/debug/intensive.axle` (post-uninit_alloc).
> État baseline : -O2 = 113.31 ms (20 warmups, 20s budget par variante).
>
> Convention : tout l'algorithmique vit dans `axle_sema` ; `axle_codegen`
> ne fait que retranscrire le HIR vers LLVM. Les passes ajoutées
> respectent ce contrat.

---

## Les quatre murs restants du `-O0`, avec leur maillon exact

Établis en lisant le `.ll` des benchs collections. Chaque entrée nomme le
maillon vérifié, pas une hypothèse.

### A. `arr.size.ovf` — le stamp existe, le producteur manque

Le mécanisme complet est en place : `nonneg_values` porte l'intervalle,
`read::program::proven_count_ceiling` le lit, `mem/array_size.rs` émet le
produit nu quand le plafond tient. Ce qui manque est **une borne supérieure sur
les comptes réels**, et deux exclusions de passe l'empêchent :

- **`range` saute tout `carried_body`** (`hir_analyses/range/mod.rs:217` et
  `:248`). Donc `HashMap.__rehashInto` / `HashSet.__rehashInto` /
  `ArrayList.__growTo` n'ont **aucune** entrée dans `nonneg_values` : ni la
  garde de signe ni celle de débordement ne peut tomber, ce qui est
  exactement les 6 `umul` + 6 `uadd` + 6 paniques de `__rehashInto`.
  Le motif documenté du skip est une collision d'ids, et
  `method_clone.rs:229` appelle `refresh_block_ids` — **la collision a été
  supprimée, le skip est resté**. `range/mod.rs:230-238` donne une seconde
  justification qui ne parle que d'élision de bornes et contredit celle de
  `method_clone.rs:223-225`. Lever le skip demande une mesure A/B :
  `assume_utility` émettrait de nouveaux `llvm.assume` dans ces corps.
- **`malloc_check_downgrade` s'abstient sur un build stdlib**
  (`malloc_check_downgrade.rs:47-50`) alors que `range` n'a pas ce gate — donc
  au build stdlib le plafond fonctionne et la garde de signe non.

Et même levé, `newCap` reste un **paramètre** : `nonneg_params` doit pouvoir
semer une méthode de classe, ce qui n'est pas établi.

Ce qu'un nouveau producteur de plafond doit exiger, sans exception : `lo ≥ 0`
prouvé, `hi` fini et convertible en `u64`, `hi × sizeof(elem) + header` en
arithmétique vérifiée sur **le même** `elem_size` que la requête, et plancher
et plafond issus du **même intervalle convergé**. Les deux gardes se couvrent
mutuellement — un plafond sans plancher retire les deux filets d'un coup.

### B. Les 5 `panic_oob` de `strmap_intensive` — le vocabulaire d'interface

Ils sont dans `StringBuilder._writeI64` / `._reverseRange`
(`text/text.axle:1006-1048`), pas dans le bench. La chaîne attendue est une
postcondition de `_reserve` (`self.len + 20 ≤ self.cap`) et une précondition de
`_reverseRange` (`hi ≤ self.data.length`) — **deux relations sur les champs du
receveur**. `whole_program/keys.rs:52-65` n'énumère que `Term::Param(i)` et
`Term::ContainerSize(Place::Param(i))`, et `interface.rs:27` fixe
`TERMS_PER_PARAM = 3` : il n'existe **aucun terme d'interface pour un champ du
receveur ni pour la longueur d'un de ses tampons**, alors que
`terms::PlaceField` / `PlaceFieldLen` existent déjà. Le fait ne peut pas être
énoncé, dans aucun des deux sens. C'est l'item interprocédural déjà garé, pas
une régression.

### C. Les gardes de nullité au teardown — la question à trancher d'abord

`DropArray { has_header: true }` calcule `ptr - 16` et le passe à `libc::free`
**sans garde de nullité** (`alloc/free.rs:76-90`). Or `emit_dec.rs:104-115`
route la **même population de locaux** vers `FreeArray`, qui en porte une. Les
deux ne peuvent pas être justes : soit l'enregistrement de `drop_insertion`
prouve la non-nullité (⇒ la garde de `FreeArray` est morte pour ces locaux,
gratuitement), soit `DropArray` est une corruption de tas préexistante.
Répondre à ça coûte zéro et décide de tout le reste du chantier.

Le fait à stamper, si une passe est nécessaire : « tout store dans ce champ y
écrit un propriétaire frais non-nul, et le constructeur y écrit sur son chemin
dominant ». Défaut = `MaybeNull` = garder la garde ; un `ProvenNonNull` faux
donne `free(ptr - 16)` sur null, une corruption silencieuse jusqu'au `malloc`
suivant. Dépend de `ctor_init` (son gate `!may_throw` couvre l'unwind d'un
`self.field = <expr throwant>`) et doit sauter `is_template_body`.
Le `reclaim.is_null` de `put` est **irréductible** : la distinction
« jamais occupé » / « tombstone » vit dans un tableau d'octets parallèle que
le compilateur ne modélise pas.

### D. Le tier `Never` — ce que la mesure autorise et interdit

Le moteur de décision est unifié (une échelle par question, formes de
reconnaissance supprimées, gardes arena/cycle uniformes). Ce qui reste ouvert est
le tier `noinline`, et la mesure en a déjà borné la forme.

**À `-O0`, aucun budget transitif ne peut démoter quoi que ce soit.** Le seul
inliner qui y tourne est `always-inline`, donc il n'y a aucun modèle de coût pour
peser la croissance de code contre l'appel qu'elle supprime. Mesuré, seuil par
seuil :

| geste | effet mesuré à `-O0` |
|---|---|
| démoter `StringBuilder.append` (own 6, étendu 17) | `churn` **+157 %** |
| démoter `StringBuilder._writeI64` (own 15, étendu 31) | `int_format` **+22 %** |
| démoter `hashStringSeeded` (own 14, étendu 124) | `strmap_intensive` **+7,6 %** |
| *ajouter* un corps au tier `Always` (seuil 16 → 48) | `hashmap_mixed` **+15,7 %** |

La dernière ligne est la plus instructive : inliner **plus** coûte aussi, un gros
corps replié dans une boucle chaude payant davantage en I-cache que l'appel qu'il
remplace. Le tier `Always` est donc calibré, pas conservateur par défaut.

Et aucun plafond ne peut séparer les deux extrêmes : `hashStringSeeded` vaut 124,
`StringBuilder.appendChar` 122. Un `noinline` utile doit donc porter sur autre
chose que la taille — d'où le critère de garde amortie, et son application qui ne
peut mordre qu'à `-O1`+.

**Protocole de mesure.** Un harnais qui fait toujours tourner A en premier a
donné +1,7 % sur des binaires **identiques**. Alterner l'ordre à chaque passe, et
valider le harnais sur une paire identique avant de lui faire confiance : il doit
répondre « bruit ». Étendue par passe observée : ±20 %, biais résiduel ~1 %.

---

## Relationnel — l'index *mis à l'échelle* (2026-08-04, landé + testé, sound)

Lu depuis le `.ll` de `tests/bench/graphs/dijkstra_heap` — le bench restait lent
et la question était de savoir ce qui s'appliquait vraiment. Réponse : le fold
`realloc` s'applique (1 `@realloc` en O3, la boucle de copie disparue), les
divisions sont toutes strength-reduced (0 `sdiv`/`srem`), tout est inliné, la
somme finale est vectorisée. Les 4 `panic_oob` restants sont **honnêtes** :
`adj[slot]`, `dist[node]`, `adj[k]`, `dist[v]` indexent tous par une valeur lue
dans un `i32[]`, dont rien n'énonce l'intervalle.

Le coût réel était ailleurs : ~11 instructions par `h.get(x) ?? 0` dans les
boucles de sift, cinq fois par itération. Cause : l'enfant `2*i + 1` est un
index **mis à l'échelle**, et le domaine ne savait borner qu'un index *pas à
pas*. Ce qui a landé (détail dans `docs/sema/analyses/relational.md`) :

- **`scale_bound`** (kernel, `zone.rs`) — `target := base·k + c ⟹ target ≥
  base + c ≥ 0`, le miroir montant de la règle des quotients. Seul transfert du
  fichier qui peut *échouer* : il décharge ses deux prémisses contre l'état et
  dit laquelle a refusé. La seconde est une **garde de soundness**, pas de
  précision — la multiplication déborde *vers le négatif*, exactement l'inverse
  de ce que le transfert affirme, et rien en aval ne le rattrape (un index
  débordé satisfait n'importe quel `idx < len` justement parce qu'il est très
  négatif). Donc l'état doit prouver un plafond **constant** sur la base.
- **Plafond de taille conteneur** — une classe dont le `.size()` reconnu renvoie
  un `i32` ne peut pas annoncer plus que `i32::MAX`. Injecté par nœud à côté du
  plancher `cs ≥ 0`, c'est lui qui transforme « borné par un conteneur » en
  « borné par une constante », la seule chose qui décharge la prémisse ci-dessus.
- **L'invariant de boucle `κ0 − i ≤ 0`** — jamais proposé auparavant (seule la
  moitié haute l'était). Restreint aux bases d'un scaling / quotient : proposé
  largement, le compte dépasse le cap et **tous** les candidats sont jetés, y
  compris ceux qui marchaient.
- **Le pin de la moitié basse au merge**, perdue au join pour la même raison que
  la moitié haute (deux orthographes de la même relation).
- La décharge de faute get/set ne consultait que le domaine pour sa borne
  inférieure, là où le chemin d'accès tableau juste à côté consulte le domaine
  **et** `nonneg`.

Mesure : boîtes nullables de la boucle de sift 5 → 3 en O3 sur `dijkstra_heap`,
et l'invariant de boucle refusé se vérifie désormais sur ses deux moitiés.

**Ce qui reste ouvert — isolé à une seule inconnue, et une hypothèse corrigée.**

Sur `heap_sift_scaled_index.axle` l'invariant `κ0 − i ≤ 0` **se vérifie** sur ses
deux moitiés (`loopchk … base=true step=true`) et le transfert s'applique
(`product … => Applied`), et pourtant aucun `?? 0` n'est retargeté : le dump HIR
montre les quatre appels intacts dans `sift_down`.

Première hypothèse, **fausse**, notée ici pour qu'elle ne soit pas re-parcourue :
« le corps émis est la copie inlinée, pas celui qui a été analysé ». Non — le
dump HIR est pris *après* la passe et *avant* tout inlining LLVM, et il montre
les appels non transformés. Rien n'a été perdu entre l'analyse et l'émission ;
la décharge n'a simplement jamais eu lieu.

La trace `discharge` (`trace.rs`, ajoutée pour ça) donne la réponse par prémisse
et sur les six sites elle dit la même chose : `lower(guard)=false
lower(nonneg)=false`, avec `upper=true` sur deux d'entre eux. Donc **la borne
inférieure vérifiée au header n'atteint pas les nœuds d'appel du corps**. C'est
la seule inconnue restante, et c'est une question de propagation, pas de preuve :
l'hypothèse est injectée par `meet_at` sur les arcs arrière du header, elle est
vraie là, et elle n'est plus là quelques nœuds plus bas.

Deux pistes déjà **écartées par mesure**, à ne pas re-parcourir :

1. Élargir le pin du merge de `κ0 × idx` à `(κ0 ∪ idx) × idx` : 0 boîte gagnée,
   et ça grossit l'ensemble d'arêtes stockées. Ce n'est donc pas le join du
   header qui perd le fait.
2. Le candidat `κ0 − i ≤ 0` tient au **tour 1** (`base=true step=true`) et meurt
   au **tour 2** (`base=false step=false`). Le point de fixe est un plus-grand-
   point-fixe (`on && holds`), donc un candidat désactivé ne revient jamais :
   quelque chose sur quoi reposait le cas de base a été retiré entre les deux
   tours. C'est *là* qu'il faut regarder, pas dans la propagation.

En cherchant ça, un vrai trou a été bouché au passage (landé, sound, mais
**inerte sur les formes essayées**, donc sans garde-fou dédié) : un actuel
**littéral** ne contribuait aucun fait d'interface. Un littéral n'est pas un
terme suivi, donc la récolte du dataflow ne le nomme pas — et comme une
précondition ne survit que si *tous* les sites l'établissent, un seul
`f(h, n, 0)` à côté d'un `f(h, n, start)` gardé suffisait à couler la
précondition entière. `site_facts` émet maintenant les deux arêtes qui disent
`Param(i) == k`. Vérifié sans régression, mais sur le cas minimal (`read(l, 0)`
+ `read(l, 2)` sur un conteneur grossi 3 fois) la décharge ne bouge toujours pas
alors que `entry_size_bounds read: gained 2 precondition(s)` : donc l'étape
suivante est le **chaînon entre les entry-facts et la graine d'entrée du
dataflow par fonction**, pas la récolte côté appelant.

Tant que ce n'est pas tranché, le garde-fou de ce travail est côté kernel
(5 tests, dont 3 refus) + les deux samples du corpus d'exécution ; il n'y a
**pas** de test IR, parce qu'un test IR qui ne sépare pas les deux samples
certifierait le vide.

---

## Relationnel — bornes interprocédurales (2026-07-30, landé + testé, sound)

Extensions du moteur d'élision de bornes relationnel (`hir_analyses/relational`,
domaine kernel `axle_sema_kernel::relational`). SSOT technique :
[`../docs/sema/analyses/relational.md`](../docs/sema/analyses/relational.md).
Toutes fail-closed (write-monotone : la passe n'écrit que `Elided`) et gardées
repro-first. Détail des garde-fous dans `perf.md` §6.4.

- **Container-size floor `cs ≥ 0`** (`flow.rs` : `cs_floor`). Injecté à chaque
  nœud (comme les nonneg-locals), le fait universel sain `κ0 − ContainerSize(recv)
  ≤ 0`. Un `new C()` frais (`size == 0`) et une taille prouvée `recv.size() ≥ k`
  (depuis `k` appends, via `CsEffect::Shift`) composent `size ≤ recv.size()` **à
  travers κ0** — l'entry-fact interprocédural le lit au site d'appel en `MAX_HOPS`.
  Résultat : l'entry-fact `n ≤ recv.size()` se prouve désormais **depuis la
  croissance concrète du conteneur** (`v.add()×3 ⟹ cs ≥ 3`, `n = 2 ⟹ n < cs`),
  pas seulement d'un guard syntaxique `if (n <= v.size())`. Coût `O(cs_keys)`/nœud,
  zéro régression compile-time (dijkstra_heap -O0 ~0.7 s). Garde :
  `relational_interproc_size_floor_covered` (appel **non-gardé** qui élide) +
  13 tests unitaires kernel (`tests.rs` : composition via κ0, survie au shift
  d'append, non-desserrage à la ré-injection, saturation, cycles, grille
  brute-force avec arête-floor).
- **Cast value-preserving sur un guard de taille** (`size_ctx::size_call_place` :
  `peel_value_preserving_int_cast`). Un guard `if (i < (recv.size() as i64))` — le
  shape courant quand l'index est `i64` et l'accesseur retourne `i32` — était
  ignoré (aucune arête semée). Pèle un cast **élargissant/même-largeur** (une
  taille est ≥ 0, l'ordre est préservé) ; laisse un cast **rétrécissant** en place
  (il peut tronquer → unsound). Garde : `relational_interproc_dataflow_cast_*` +
  le tripwire de soundness `relational_cast_{widening,narrowing}` (le narrowing
  garde le check, sinon OOB).
- **Visibilité de méthode = champ HIR stampé** (`HirFunction::visibility`, dérivé
  du `__` par `Visibility::of_member_name` au build ; schema v20). `is_private`
  lit le champ au lieu de re-parser le nom. Le discharge de positivité (`cap ≥ 1`)
  se gate dessus : un setter **public** peut être appelé avec `0` de partout → son
  discharge est unsound. Garde : `relational_positivity_public_setter_*`.
- **Interproc-fault fail-closed** sur conteneur qui rétrécit (`is_non_shrinking`)
  et échappée trait-dispatch (`TraitMethod` ouvre le monde comme `Indirect`).
- **Place-rooted (params + locaux)** : `arr.data[i]` / `v.data[i]` élide d'un
  invariant de classe instancié sur n'importe quelle place, pas seulement `self`
  (`PlaceField`/`PlaceFieldLen`).
- **Refacto** : le moteur de dataflow extrait en `flow.rs` (CONV-017) ; le module
  de test kernel en `tests.rs`.

**Reste (documenté, non attaqué cette passe — le gros/risqué)** : le join-recovery
intra `if (size < h.size()) set else add` (meet-drop, exige le sous-graphe
size dans `close_over`) **et** le pont dataflow→`fault_lower` pour l'idiome
`recv.get(i)`/`recv.set(i)` (fault_lower est un walk de guard syntaxique, ne lit
pas la dataflow) — les deux ferment le gap perf `dijkstra_heap` (1.34× vs C++).
Plus le résumé interprocédural général (`interface.rs`, substrat testé mais mort).

---

## Audit -O0/-O2 de toute la suite bench (2026-07, 8 benchs analysés)

**Fait architectural cadrant tout** (`hir_passes/pipeline.rs` `TransformsToggle::for_opt_level`,
`_ => for_opt_level(0)`) : **les transforms HIR sont identiques à tous les niveaux d'opt**.
Donc tout delta -O0→-O2 vient **du backend LLVM**. Conséquence de tri :
- « manquant à -O0, présent à -O2 » = LLVM nettoie → un fix sema n'aide **que** le -O0.
- « manquant **même à -O2** » = LLVM ne peut pas (fait source manquant) → **le vrai backlog**.

### LE fil rouge — l'index masqué `x & (len-1)` (survit -O2, taxe dominante)
Le probing SwissTable/HashMap indexe par `slot = (pos+lane) & self.mask`, tableaux dimensionnés
`cap = mask+1`. `slot ∈ [0,mask] = [0,len-1]` prouvable, mais LLVM ne peut pas (mask et la longueur
= load opaque du header `-8` sont indépendants). **Bounds checks survivant -O2** : hashmap_int/string
get (2-4/probe), hashset add/contains (5/op), strmap get/put (4/probe). C'est la **plus grosse taxe
résiduelle de toute la suite**. Aussi : simd_sort `counts[key]` (key=truncToInt, pas de range),
nucleotides `count[k]` (k-mer), euler10 `sieve[j]` (j=i*i, marking-store 60 Mo), euler27/euler7
`sdiv.guard` sur diviseur `d≥3`. **Tous consommateurs du même `analysis/range.rs` inexistant**
(prouver `x&m ∈ [0,m]`, `m+1==len`, ranges LCG/`srem`, `d≥1`, éléments masqués). → S1.1/S1.1b, le master-key.

### Autres leviers survivant -O2 (vrais, hors range.rs)
- **`axle_string_byte_len` sans `readonly`** (hashmap_string, strmap) : LLVM ne peut ni CSE ni hoister
  → strlen recalculé 3×/get. **Cheap et fort impact.** Owner : `hir_analyses/purity.rs`/`call_effects.rs`/
  `load_abi_attrs` → stamper `readonly nounwind willreturn` sur les FFI runtime pures.
- **String `.equals` scalaire byte-à-byte** (pas de `memcmp`) + hash string en 2 passes (strlen+FNV) —
  survit -O2. Owner : idiome codegen `memcmp` + hash single-pass.
- **`Math::sinCos` = 2 appels** (`sin`+`cos`, pas de fusion `sincos`) — ~⅓ du temps trig, survit -O2.
  Owner : `math.axle:300` + idiome `sincos` en intrinsic lowering.
- **euler1 réduction masquée non vectorisée** (~190 ms, 3.75× — le plus gros gain isolé) → S2.6, gaté range.rs.
- **hashset `add` non inliné à -O2** (rehash tail dans le corps → inliner décline) : hot/cold split.
- **simd_sort `fdiv /1000` non reciprocal-mul** (opt-in fast-math `arcp`), vecteurs `align 1` (jamais 32).

### -O0 only (LLVM corrige à -O2 ; pèse sur le run debug)
- i32 `% C` reste `srem` brut à -O0 : `const_div.rs:78` gate le magic-multiply sur `width==64` →
  i32/i16/i8 non couverts (strmap `j%20000`). Étendre const_div/strength_reduce aux largeurs <64.
- Pas de mem2reg/LICM/CSE sur les **field-loads** à -O0 (self.mask/keys/… rechargés/probe ;
  `i*i`, `sext k`, `x+1.0` recalculés) — le `cse`/`licm` sema ne couvre pas les loads de champ lowerés.
- Réductions scalaires à -O0 (LLVM vectorise à -O2) ; casts non-CSE'd (`cse.rs:323` exclut les casts).

### Corrigé cette passe (2026-07, 4 fixes, vérifiés sound + verts)
- **Élision garde div** (`hir_analyses/div_guard.rs` + side-table `div_guard_safe`) : diviseur prouvé ≥1
  (littéral ou local init≥1 + incréments monotones). euler7 `sdiv.guard` 1→0, euler3 peel supprimé.
  **Perf-neutre à -O2** (garde idiv-bound, gratuite) — la « régression euler7 ~12 ms » était du bruit
  de mesure ; euler7 désormais à parité (252 ≈ rust). Gain réel à -O0 + IR propre.
- **`?? const → select`** branchless (flag `HirNullCoalesce.branchless`, prédicat `is_droppable_arith`).
- **pow2 `/2^n`,`%2^n` non-biaisé** quand dividende prouvé ≥0 (`compute_nonneg_locals` réutilisé). -O0.
- **Hygiène** `noalias`/`align`/`dereferenceable_or_null` sur mallocs de tableaux frais. (`!range` sur
  `srem` **abandonné** : LLVM restreint `!range` à load/call/invoke → IR invalide.)

### Notes de correction
- math_intensive : divergence stdout `cbrt`/`hypot` vs cpp/rust (arrondi) — à trancher séparément.
- nucleotides : **pas de régression** (A/B v0.4.1/0.4.2/0.4.3 = 272/278/280 ms, dans le bruit).

---

## Audit profond -O0/-O2 des 10 benchs (2026-07, 10 agents, post-range/purity/i32-mod)

Principe (mandat) : « le sema sait tout ». Pour chaque non-opt, **quel fait le sema peut
calculer et stamper** pour débloquer codegen/LLVM. Priorité aux **survit-O2** (LLVM ne
peut pas sans un fait source) ; le -O0-only est du confort debug. Rangé par master-key.

### M1 — Relationnel `mask == len-1` / longueur-runtime (LA taxe dominante ; survit -O2)
Le probing SwissTable/open-addressing indexe `slot = X & self.mask` dans des tableaux
**runtime-length** dimensionnés `cap`, `mask == cap-1`, `arr.len == cap` (ctrl : `cap+16`).
`slot ∈ [0,mask] < len` prouvable, mais `mask` (champ) et `len` (load header `-8`) sont des
SSA indépendants → LLVM ne peut pas relier. **Benchs** : hashmap_int (2/probe get, 4-6/put),
hashmap_string (11 sites), hashset (data/ctrl + mirror `slot+cap<ctrl.len` via `ctrl.len==cap+16`),
strmap (4/probe ×500k). **Fait sema** : invariant relationnel `mask+1 == arr.len` (et
`ctrl.len == cap+16`), stampé à la construction/rehash → `llvm.assume(ult (x&mask), len)` ou
un domaine de range **relationnel**. **Owner** : extension `hir_analyses/range` (récepteurs
runtime-length + règle masquée). **Impact : le plus large de toute la suite.**
Corollaire (M1b) : dériver `arr.len` depuis le `cap` tracké supprime 4 loads de header/insert
(hashmap_int F7) ; ArrayList `idx % size` vs `backing_length ≥ size` (arraylist F1/F4).

### M2 — Value-range d'**éléments** de tableau (survit -O2)
Toutes les écritures d'un tableau masquées/const → intervalle d'élément → propagé aux **loads**
→ élide les checks dérivés + `!range` sur le load. **Benchs** : nucleotides `count[k]` (seq
écrit `&3` → `seq[i]∈[0,3]` → `k = Σseq[i]·cᵢ < 4^L = count.len`, 5 checks) ; simd_sort
`counts[key]` (buf borné via FMA → `key = trunc(buf[i]) ∈ [0,2^20)`). **Fait sema** : un
tableau dont *toute* écriture tombe dans un intervalle → stamper l'intervalle d'élément (pas
d'alias échappant, pas d'écriture partielle). **Owner** : `hir_analyses/range` étendu aux
éléments + `!range` sur les loads (l'annotation `!range` sur un `load` EST valide, contrairement
à `srem`). **Impact : élevé** (2 benchs, boucles chaudes).

### M3 — LCG non-négatif → magic-mod **non-signé** (drop la correction de signe ; survit -O2)
`seed % C` sur un flux LCG (`seed = (seed*A)%M`, seed∈[0,M)) garde une correction de signe
morte (`sar 63; shr 63; add`) parce que le magic est **signé** — LLVM ne prouve pas `seed≥0`.
**Benchs** : hashset (`%2147483647`, `%800000`, ~3 instr ×2 mods ×3 boucles ×2M), hashmap,
arraylist (branche negative-index morte + `?? 0` cmov redondant), strmap. **Fait sema** :
l'analyse de range prouve DÉJÀ `seed ≥ 0` (clamp 0-threshold du fixpoint) → il suffit de
**stamper `!range`/nneg** sur la valeur → InstCombine choisit le magic non-signé. **Owner** :
`hir_analyses/range` → émettre `!range` sur les valeurs prouvées nonneg. **NOUVEAU, large,
tractable** (la preuve existe déjà, seule l'émission manque).

### M4 — Guard-narrowing + induction `while`/init-non-const monotone (survit -O2 euler10)
Une garde de boucle `i < N` narrow la borne haute de `i` ; une induction `j = i*i; j += i`
(init non-constante, réassignée en `while`) est prouvablement `∈ [i*i, N)`. **Benchs** :
euler10 `sieve[j]` (marking-store, la boucle la plus chaude — le check est redondant avec la
garde `j<N` !), arraylist (LCG), simd_sort (`while (i<N)`). **Fait sema** : extension de
`hir_analyses/range` à (a) **guard-narrowing** (la condition de boucle borne l'induction), (b)
inductions à init non-constante / réassignées en `while`. **Owner** : `hir_analyses/range`.
Débloque aussi les checks -O0 de euler10 `sieve[i]`/`sieve[k]`.

### M5 — Vectorisation de réduction (survit -O2 ; le plus gros gain isolé ~190 ms)
euler1 : `sum += i` gardé par `i%3==0||i%5==0`, 250M iters, **scalaire** (axle-O2 263 vs cpp 70).
LLVM dé-selectionne même la forme branchless -O0 en branche à -O2. **Fait sema** : prouver que
l'accu i64 ne déborde pas sur un pas vectoriel (range analysis) + reconnaître la réduction
masquée. **Owner** : nouveau `transforms/reduction.rs` (S2.6, émet 4 accus i64 + `select`-mask +
`vector.reduce.add` + tail) gaté sur la range. ⚠️ `auto_vectorize` **a** un chemin réduction
(`hir_passes/auto_vectorize/reduce.rs`) : ce qu'il ne fait pas est la réduction **masquée**, et son
corps de boucle est un `Assign` sur un accumulateur vectoriel, pas un `VectorOp::Store` — d'où le
fait que `loop_unroll::vector_main` l'ait longtemps ignoré.

### M6 — Idiomes exception / effet / inline (survit -O2)
- **arraylist `set()` poll `axle_has_exception`** (500K appels PLT, **le coût/iter le plus élevé**) :
  `set()` prouvablement non-throwing (une fois les bornes prouvées) → retirer le poll + la chaîne
  unwind. Owner : `may_throw` / effect-inference.
- **hashset `add` non inliné** (2.5M appels) : outliner la queue grow/rehash en `cold noinline`
  → `add` (réduit à la sonde) s'inline. Owner : hot/cold split (`inline_decision`).

### M7 — Idiomes string (survit -O2 ; hashmap_string, strmap)
Hash string en 2 passes (strlen NUL-scan + FNV) → **single-pass** (hash-to-NUL) ; `.equals`
scalaire byte-à-byte → **`memcmp`** (longueurs déjà égales, buffers noalias) ; `byte_len`
invariant non hoisté → `speculatable` ; longueur string matérialisée **une fois** (réutilisée
par hash + equals au lieu de scan + 2× FFI). Owner : lowering string codegen + fait "longueur
string" en sema.

### M8 — Bande passante / fast-math / attributs (survit -O2)
- **nucleotides fusion 5 boucles** (chacune relit 136 Mo `seq`) → 1 passe fenêtre glissante
  (5× moins de trafic ; `seq` immutable, tables count disjointes ; battrait cpp/rust). `loop_fusion.rs`.
- **simd_sort `fdiv /1000`→ reciprocal-mul** (opt-in `arcp`) ; **fmax NaN-fixups** → `nnan` ;
  **vecteurs `align 8`→64** (stamper l'alignement réel de `huge_calloc`). Fast-math opt-in.
- **simd_sort/math `fptosi.sat`→`fptosi`** quand l'opérande est borné+non-NaN (truncToInt) —
  divise la chaîne de gardes par lane (drive le blow-up code de la boucle round). Range+nnan.
- **TBAA/noalias** distincts pour tableaux parallèles (keys/vals, ctrl/data, states/values) —
  may-alias parasite. **Prefetch** du scatter histogramme (nucleotides 8-mer L2). **Overflow
  guards** `cap*8+16` (froid, range sur `cap`). math : cbrt/hypot const-fold, FFI `readnone`/no-errno,
  `round`→`@llvm.round`.

### -O0-only (LLVM corrige à -O2 ; confort debug uniquement)
mem2reg/LICM/CSE sur field-loads (rechargés/probe), CSE cross-bloc (`i*i`, `x+1.0`, `sext`),
NaN-self-compare `sitofp` mort (math `sign`), double bounds-check sur le même index (simd_sort),
tuple insert/extract (sinCos).

### Une boucle prouvée minuscule ne doit pas être vectorisée

`LoopUnrollDirective::NoVectorize` nomme désormais le fait émis
(`vectorize.enable = false` + `unroll.disable`) et non son unique producteur, donc
un second peut l'énoncer sans mentir. **Ce producteur manque encore** : la queue
de `hashStringSeeded` et celle de `__stringEquals` portent un
`@vectorize(disable)` écrit dans la source stdlib, parce que LLVM assemble sinon
au plus 7 octets avec un décalage vectoriel variable et une réduction OR
horizontale.

Deux verrous, tous deux réels :

- `trip_count` ne prouve que deux formes (une plage `for-of` littérale, un `while`
  qui double). Un `while (j < rem)` à pas `+1` contre un local borné demande de
  lire l'intervalle de `rem` — que `range` calcule (position 21) mais ne stocke
  que pour deux positions (arguments d'appel, opérandes de division).
- `trip_count` tourne **après** `loop_unroll` (131 contre 121). L'échange est sans
  danger a priori — ni l'une ne lit ce que l'autre stampe — mais il touche
  `EXPECTED_ORDER` et ses deux tests.

Le seuil existe déjà et n'a pas à être inventé : `AUTOVEC_MIN_TRIP_COUNT`.

### L'aller-retour `trunc`/`sext` d'une API plus étroite que ses appelants

`HirCastExpr::narrowing_fit` fait émettre `trunc nsw` là où `range` prouve que
l'opérande tient dans la cible, et LLVM replie alors `sext (trunc nsw x)` en `x`.
91 troncatures du corpus le portent. **Les sites que les revues d'IR citent n'en
font pas partie** : `dijkstra_heap` (`ArrayList.get(i as i32)` dans les deux
boucles de sift) et `graph_bfs_hashset` (`queue.size() as i64` par tour) gardent
leurs comptes de `trunc`/`sext` inchangés, parce que leurs valeurs viennent de la
mémoire ou d'une taille de conteneur et qu'aucun intervalle ne les borne.

Le pont manquant est une preuve de **largeur**, pas de valeur : une taille rendue
en `i32` ne peut pas dépasser `i32::MAX` — ce que
`relational/size_ctx.rs:88 size_ceiling` calcule déjà pour les invariants de
classe. Le rendre disponible au témoin de troncature couvrirait ces sites sans
demander un intervalle à la valeur.

### `random_access` sous-détecte par l'orthographe de l'index

`hir_analyses/loop_unroll/random_access.rs:144` et `:155` ne retiennent un index que s'il est un
`HirExprKind::Local` **nu**. La boucle 1-mer de `nucleotides` écrit `count1[seq[idx]]` — l'index est
une `Index`, pas un `Local` — donc elle ne reçoit aucun boost, là où les quatre autres lient
`let k` d'abord et prennent `Boost(8)`. Ce n'est pas un défaut `-O0` : le dump `-O3` montre la
boucle 1-mer non déroulée elle aussi, sans métadonnée `!llvm.loop`. C'est le motif « dériver un fait
de la propriété, jamais de l'orthographe ».

Le fix est d'élargir la détection à l'index composé (`arr[autre[i]]` est un accès aléatoire au même
titre). Sans corollaire de taille : la mesure dit que le facteur paie *le plus* sur les petites
tables (chiffres et méthode dans la doc de `RANDOM_ACCESS_UNROLL_FACTOR`), donc élargir la détection
aux 4 bins de la boucle 1-mer est un gain net, pas un arbitrage.

### Ce que les benchs ne doivent pas faire, et pourquoi

Deux gestes qui rendraient des benchs plus rapides sont écartés, pour que la raison ne soit pas
re-découverte à chaque audit :

- **Masquer l'index k-mer** (`count8[k & 65535]`) tue bien les 33 bounds checks du dump `-O3`,
  et le masque est un no-op sémantique (la séquence est générée en programme, `seq[i] ∈ [0,3]`,
  donc `k` est déjà dans la plage). Mais en C et C++ il n'y a aucun check à retirer : le masque y
  **ajoute** un `and`. Le geste transfère donc un coût des langages checkés vers les autres. Et
  surtout il effacerait le seul signal end-to-end des items M2 / S1.1b, qui possèdent ce check
  comme un chantier de range-analysis sur les éléments d'un tableau.
- **La forme roulante du k-mer** (`k = ((k << 2) | seq[idx]) & mask`) est exacte et ~40 % plus
  rapide dans les quatre langages, mais elle supprime un axe que l'en-tête nomme — et elle ne rend
  pas le bench « plus bande passante » : 680 Mo en ~0,3 s font 2,3 Go/s, soit un dixième d'un débit
  stream mono-cœur. Le bench passerait de borné-ALU à borné-latence-de-récurrence. Si la forme est
  voulue, c'est un bench **à côté**, pas une réécriture de celui-ci.

### Déjà shippé cette session — VALIDÉ firant par l'audit
range bounds-elision sur tableaux **statiques** (nucleotides `seq[idx…idx+7]`, hashmap_string
`keys[seed%keyspace]`, euler10 `sieve[i]`/`[k]` à -O2), div-guard, `readonly` byte_len (présent),
i8/16/32 + i64 const div/mod magic (plus de `srem`/`idiv`), `??`→select branchless, pow2 nonneg,
malloc hygiène, **narrowing-cast qui rentre préserve la range**.

---

## ⛔ S1 — Gros leviers (impact bench mesurable, > 5 ms)

### S1.1 — Saturating reduction → i64 accumulator (range analysis required)

**Pattern observé** dans 4 boucles chaudes (Pass B/D/E) :
```
acc += x;
if (acc > 1e9) { acc -= 1e9; }
```

**Problème** : le `select` issu du clamp crée une dépendance loop-carried
sur `acc` → LLVM rejette la vectorisation (cost model). Pour 50M
itérations × 4 ns/iter scalaire ≈ **200 ms théoriques**, c'est la
**dominante du bench**.

**Fix** : prouver via range analysis que `acc + x ≤ acc + max_x < 2e9`,
tenir l'accumulateur en `i64` à l'intérieur, clamper une seule fois en
sortie de boucle.

- **Sous-système** : `axle_sema/analysis/range.rs` (nouveau)
- **Effort** : ~1 semaine (range analysis = chantier transverse)
- **Gain estimé** : **−30 à −50 ms**
- **Statut** : non implémenté, multi-session

### S1.1b — Bounds-check elimination sur index k-mer (même range analysis)

**Pattern observé** (`nucleotides.axle`, IR -O2) : les checks des lectures
de range (`seq[idx]`, `seq[idx+7]` sur un tableau de longueur connue et un
`idx` de `for-of 0..N`) sont **tous éliminés** (37→5). Les 5 survivants
gardent `count[k] = count[k] + 1` où `k = Σ seq[i]·cᵢ` est un index k-mer :
en range **seulement si** `seq[i] ∈ [0,3]` — le masque `& 3` posé à
l'écriture est perdu à travers le store/load, donc LLVM ne peut prouver
`k < len` et laisse un `icmp ugt k, len-1 → axle_panic_oob` par histogramme.

**Fix** : consommateur direct de `analysis/range.rs` (S1.1) — inférer la
plage des éléments d'un tableau dont **toute** écriture est masquée /
constante (soundness : pas d'alias échappant, pas d'écriture partielle),
propager `[0,3]` au read, faire l'arithmétique de range sur `k`, et stamper
`BoundsCheckPolicy::Skip` quand `max k < len`.

- **Sous-système** : `axle_sema/analysis/range.rs` (nouveau, partagé S1.1) +
  `hir_analyses` bounds (`BoundsCheckPolicy`)
- **Effort** : intégration après S1.1 (le gros est la range analysis)
- **Gain estimé** : 5 checks × ~34M × 5 boucles — modeste (compare+branch
  bien prédit, n'empêche pas la vectorisation : histogramme = scatter
  non-vectorisable de toute façon)
- **Statut** : bloqué sur S1.1 ; **les 5 checks actuels sont CORRECTS** (ne
  pas les retirer sans la preuve de range — ce serait non-sound)

### S1.2 — Cache-miss-aware unroll (Pass C strided hash)

**Pattern observé** (lignes 341-367 de l'IR -O2) :
```
for.body65: ... bigArr[pos] avec pos = pos+7919 mod N ...
```
Codegen actuel : 2× unroll → 2 chargements en vol.
Réalité : chaque accès ≈ 150 cycles cache miss → MLP optimal 8-16.

**Fix** : extension de `auto_hint.rs` pour détecter `arr[non-affine-idx]`
(présence d'un `add stride` + `select wrapping`) et stamper
`!llvm.loop.unroll.count = 8`.

- **Sous-système** : `axle_codegen/hir_codegen/loops/auto_hint.rs`
- **Effort** : 2-3h
- **Gain estimé** : **−15 à −25 ms** sur Pass C (~50 ms actuels)
- **Statut** : à implémenter

### S1.3 — Software prefetch sur indirection (Pass E histogram)

**Pattern observé** (lignes 431-456 de l'IR -O2) :
```
load(bigArr[i]) → compute bin → load+store(hist[bin])
```
4 dépendances chaînées + cache miss probable sur `hist[bin]`.

**Fix** : sema détecte `arr2[f(arr1[i])]`, précalcule le bin pour
`i + K`, insère `@llvm.prefetch(hist + bin_at_iter_N+K)`.

- **Sous-système** : `axle_sema/transforms/prefetch.rs` (nouveau)
- **Effort** : 6-8h
- **Gain estimé** : **−5 à −10 ms** sur Pass E
- **Statut** : à implémenter

---

## 🟥 S2 — Optims classiques

### S2.1 — Outer unroll cap (anti-bloat)

**Pattern observé** : le `for pass of 0..5 { sum 10M }` est fully
unrolled → 5 copies du body 4×-unrollé = ~190 lignes IR pour 0% perf.

**Fix** : auto-hint `unroll(disable)` sur outer-loops de petit count
(≤8) qui contiennent une inner-loop > 5 statements.

- **Sous-système** : `axle_codegen/hir_codegen/loops/auto_hint.rs`
- **Effort** : 30min
- **Gain** : 0% perf, -190 lignes IR, -0.5 KB binaire
- **Statut** : à implémenter

### S2.2 — Loop fusion `fill + consume`

**Pattern observé** : `for.body31` (bigArr fill) puis `for.body47`
(sumSink += bigArr[i]) parcourent les mêmes 10M indices → 40 Mo de
cache miss inutiles sur la 2e boucle.

**Fix** : sema détecte `for(i){ a[i]=…} ; for(i){ … a[i] …}` avec
mêmes bornes, fusionne si pas de dépendance globale.

- **Sous-système** : `axle_sema/transforms/loop_fusion.rs` (nouveau)
- **Effort** : 6-8h
- **Gain estimé** : **−10 à −15 ms** total (bigArr + bigArr2)
- **Statut** : à implémenter

### S2.3 — srem Granlund HIR-level

**Pattern observé** : 4 `srem` avec diviseur constant non-pow2
(`% 1000000`, `% 100`, `% 2500000`).
À -O2+, LLVM le fait au backend. À -O0, `srem` reste tel quel
→ 25 cycles vs 5-8 cycles avec Granlund.

**Fix** : extension de `strength_reduce.rs` pour `srem x, C` constant
non-pow2 → séquence Granlund en HIR.

- **Sous-système** : `axle_sema/transforms/strength_reduce.rs`
- **Effort** : 2-3h
- **Gain estimé** : 0% à -O2, **−5 à −10 ms à -O0**
- **Statut** : à implémenter

### S2.4 — `noalias` / `nofree` sur les malloc internes

**Pattern observé** : `%malloc.arr29 = tail call align 4 ptr @malloc(...)`
sans attribut `noalias` côté retour.

**Fix** : codegen attache `noalias` sur les call sites de `@malloc`
quand sema sait que le résultat ne s'évade pas.

- **Sous-système** : `axle_codegen/hir_codegen/aggregates/array.rs`
- **Effort** : 1h
- **Gain** : marginal (~0.5%) mais hygiène IR
- **Statut** : à implémenter

### S2.5 — `!range` metadata sur srem outputs

**Pattern observé** : `srem i32 %x, 1000000` puis `abs` ; aucun
`!range !{i32 -999999, i32 1000000}` n'est attaché.

**Fix** : codegen calcule la plage statiquement, attache `!range`.

- **Sous-système** : `axle_codegen/hir_codegen/optimization/range_md.rs`
- **Effort** : 1h
- **Gain** : marginal, conditionne S1.1
- **Statut** : à implémenter

### S2.6 — SIMD reduction explicite (gate sur S1.1)

**Pattern** : sans range analysis, on ne peut pas déclamper. Mais on
peut émettre du SIMD partiel : 4 accumulateurs scalaires en parallèle
(unroll-and-jam manuel + reduction finale).

- **Sous-système** : `axle_sema/transforms/reduction.rs` (nouveau)
- **Effort** : 4h après S1.1
- **Gain estimé** : 2-3× combiné avec S1.1
- **Statut** : bloqué sur S1.1

---

## 📊 Synthèse priorisée

| Pass | Effort | Gain estimé | Risque | Ordre |
|------|--------|-------------|--------|-------|
| S2.4 noalias | 1h | marginal | bas | 1 |
| S2.5 !range srem | 1h | marginal | bas | 2 |
| S2.1 outer unroll cap | 30min | 0% (-190L IR) | bas | 3 |
| S2.3 srem Granlund | 2-3h | -O0 only | moyen | 4 |
| S1.2 cache-miss unroll | 2-3h | **−15 à −25 ms** | moyen | 5 |
| S2.2 loop fusion | 6-8h | **−10 à −15 ms** | élevé | 6 |
| S1.3 prefetch | 6-8h | **−5 à −10 ms** | élevé | 7 |
| S1.1 range + sat | ~1 sem | **−30 à −50 ms** | très élevé | 8 |
| S2.6 SIMD reduce | 4h après S1.1 | (combiné) | dépend | 9 |

**Méthodologie** : pour chaque pass, on benche systématiquement avec
`--min-seconds 15 --warmup 15`. Toute régression empirique fait revert.

## Convention d'architecture

- **Détection / décision** : 100 % `axle_sema/transforms/*` ou
  `axle_sema/analysis/*`.
- **Émission LLVM** : `axle_codegen/hir_codegen/*` se contente de
  retranscrire le HIR/HirProgram annoté.
- **Tests unitaires** : chaque pass sema apporte ses fixtures HIR.
- **Bench** : `--min-seconds 15 --warmup 15` minimum pour valider.

---

## Sprint-11 perf — reste à faire

Ce qui est **sorti des huit fiches `audit/perf/sema-hir/`** sans
être implémenté. Chaque entrée dit ce qui bloque, pas seulement ce qui
manque. Les fiches portent le détail par finding.

### Ouverts, effort L — prérequis manquant

| Item | Prérequis absent |
|---|---|
| CSE : élimination de load redondant (`Key::Field`) | Un fait d'aliasing stampé par une passe `hir_analyses::*`. Aucun n'existe. |
| CSE / GVN inter-bloc (PRE) | Un arbre de dominateurs sur le HIR. Aucun n'existe ; seule brique : `axle_sema_kernel::cfg::CfgGraph` + `forward_dataflow`, utilisée par `drop_insertion` seul. |
| LICM : hoisting de sous-expressions | Le vrai cœur LICM. Minter via `LocalMinter` (**pas** les internals privés de `cse.rs`, qui hardcodent `_cse`). |
| LICM : appels purs invariants | La passe n'a pas accès au `HirProgram` ; la purité vit dans `HirProgram::purity`, **pas** sur `CallEffect`. |
| Escape : fusionner les deux walkers | Le collecteur stack n'a pas le fixpoint « held-by-container » du walker arène. Gain structurel (arène→stack généralisé), risque de soundness élevé. |
| `slot_class` : coalescing d'allocas | `HirLocal` n'a pas de `slot_group` ; exige une analyse de liveness + lecture codegen. |
| `slot_class` : locals de lambda | `HirLambda` n'a **structurellement aucun** `locals: Vec` — les locals d'un corps de lambda n'ont aucune entrée `HirLocal` à annoter. |
| memcpy param→param | Deux `T[]` params peuvent aliaser à l'appel : memcpy serait UB. Exige un fait `own` / `noalias` stampé dans l'`AliasMap`. |
| 2D fill/copy coalescé (nested loop → un seul bulk op) | Suite directe d'`array_move` : exige de détecter une paire de `ForOf` parfaitement imbriqués (`row`/`col`), de prouver que l'indexation intérieure est affine `row * stride + col` avec `stride` égal à la borne du `ForOf` intérieur (contiguïté prouvée — pas de trou entre lignes), et de généraliser `recognise_fill_or_copy` (aujourd'hui un seul niveau de boucle) à deux niveaux. Axle n'a pas de type tableau 2D natif (`edge_2d_as_1d_row_major.axle` : c'est un `T[]` 1D indexé à la main `row*w+col`), donc la contiguïté n'est pas structurelle — elle doit être prouvée sur l'expression d'indexation, pas supposée. Effort L, dans une passe dédiée (pas une extension mécanique d'`array_move.rs`), une fois qu'un sample `compile_pass` isolant la forme exacte existe. |
| Gather / convert vectoriels | Nouveaux `VectorOp` (aucun `Gather`, aucun convert lane-wise dans l'enum). |
| Récursion mutuelle tail | Analyse de cycle d'appels tail + fusion multi-corps. |

### Explicitement refusés

| Item | Raison |
|---|---|
| `SharedAlloc` → `HeapOwned` | L'escape est function-local ; un alias hors-vue casserait le refcount (UAF / double-free). |
| `MallocArray` → tier arène (alloc-routing F5) | Le codegen n'a **pas** de tier array-arène : `aggregates/array/repeat.rs` hard-error sur `HirAllocStrategy::ArenaBump` (verrouillé par test). Stamper `ArenaBump` = miscompile, violerait « sema décide / codegen transcrit ». |
| `x * (2^k ± 1)` → shift+add | Exact sous wrap, mais gain target-dépendant : un `imul` pipeliné bat souvent shift+add sur cœur OoO. À gater derrière un bench. |
| Réductions **flottantes** | Réassociation illégale sous `FpMode::Contract`, et `@fast` n'est pas branché : aucune source ne peut opter-in. |
| `uninit_alloc` sur compte dynamique | **Finding fantôme.** Sema rejette `T[n]` à compte non-littéral (`array_repeat_non_const`, E0001), donc un `ArrayRepeat` symbolique n'existe pas dans un programme valide. Le tableau dynamique est `malloc<T>(n)` → `MallocArray`, routé `LibcMalloc` / `HugeAlloc` — jamais `calloc`. Il n'y a aucun memset à supprimer. |
| `monotonic_break` : ne tuer que le flag *libre* dans le corps de lambda | Précision résiduelle (la capture per-closure via `lambda_captured` est en place) ; faible fréquence. |
| `uninit_alloc` : cover multi-store | La preuve de couverture d'index ne vaut pas son coût. |
| Acquérir par *store* et non par *appel* | **Chiffré, refusé.** L'acquisition décidée au site d'appel copie à chaque appel ; le callee ne stockait qu'une fois par insertion. Sur `hashmap_string` (500 000 puts, pool de 200 000) ça fait 500 000 copies dont **300 000** libérées aussitôt par le reclaim d'écrasement. Le prix mesuré : un écrasement à clé `string` coûte 34 ns contre 4 ns à clé `i64` (3 M d'itérations, un seul slot), soit 30 ns pour hash + comparaison + copie + libération, donc ~20 ns pour la copie seule → **~6 ms sur 145 ms, ~4 %**. Le récupérer demande que le callee sache si l'appelant garde la source, c'est-à-dire un second contrat de `put` (drapeau par appel, ou `putIfAbsent` dédié) : un chemin conditionnel, refusé par construction. Et ces 300 000 copies ne sont pas un handicap *relatif* : le `HashMap<String, i64>` de la référence Rust clone lui aussi à chaque insert et laisse tomber la clé passée à l'écrasement, donc les deux côtés les paient (vérifié dans l'asm émis) — la charge est à **1,46× devant** Rust malgré elles. Le vrai levier sur ces 300 000 copies n'est pas un second contrat mais un `string` refcompté — un compteur dans l'en-tête, à l'offset où `Shared<T>` porte déjà le sien — qui remplace chaque copie par un inc. |

### Bugs ouverts trouvés pendant le sprint

- **Spans multi-fichiers, moitié restante.** `axle_project::merge` concatène les fichiers d'un crate en une seule chaîne, donc un `SourceId` couvre un crate entier : le diagnostic nomme le bon crate et montre la bonne ligne de code, mais son *numéro* de ligne compte depuis le texte mergé (marqueur `// ==== module: … ====` par fichier). La numérotation par fichier exige le modèle par-fichier que `axle_project::unit` construit déjà pour la LSP. Le rendu par `SourceId` est en place (`axle_cli::errors::SourceIndex`).

### Value-range : deux trous de soundness trouvés en review, corrigés

Un audit adverse (`@bug-hunter`) a trouvé que la première version du
value-range analysis **raisonnait en arithmétique mathématique** alors que les
entiers Axle **wrappent en complément à deux** (codegen émet `add`/`mul` nus,
sans `nsw`). Deux miscompiles en découlaient, tous deux **corrigés** :

- **Bounds-check (OOB mémoire).** `range/eval.rs` appliquait `+ − × <<` sans
  borner au width du type : un accumulateur i32 `acc = acc*3` gardait
  l'intervalle mathématique `[3, +∞)` (non-négatif) alors qu'il wrappe négatif,
  donc `acc % 16` passait pour `[0,15]` et l'index était élidé → écriture
  hors-bornes. **Fix** : `fit_or_top` confine chaque transfert arithmétique à
  `int_type_range(expr.ty)` — un intervalle qui déborde le type retombe sur ⊤
  (la même discipline que le cast narrowing) ; `env_set` applique le même clamp
  au store, par type déclaré du local.
- **Div-guard (`SIGFPE` / `INT_MIN/-1`).** `div_guard.rs` prouvait un diviseur
  « monotone » (`let d = 1; d += C`) `>= 1`, faux sous wrap. **Fix** : réduit au
  **diviseur littéral ≥ 1** (seul cas non-wrappant ; les littéraux sont de toute
  façon magic-multipliés par `const_div`).

Le gain conservé sans perte : le **widening avec seuils** (`interval::
widen_thresholds`, ladder des `C-1` de chaque `% C` + masques) garde vivante la
borne `M-1` d'un LCG `seed = (seed*A) % M` à travers le fixpoint — donc le LCG
**i64** reste élidé (sound : le produit fitte i64), le LCG **i32** ne l'est plus
(sound : il déborde). Corpus de non-régression :
`tests/samples/compile_pass/range_torture/` (10 samples auto-vérifiants,
identiques `-O0..-O3`).

### Ouvert : re-gagner euler7 (garde div sur diviseur variable) soundment

La règle monotone retirée coûtait la garde div de `n % i` d'euler7 (~12 ms).
La récupération **sound** : faire consommer à `div_guard` l'intervalle du
diviseur calculé par `hir_analyses::range` (déjà width-safe) — stamper
`div_guard_safe` quand `range` prouve le diviseur `is_positive()`. Prérequis :
exposer la map `HirNodeId → Interval` du range analysis (aujourd'hui jetée
après le stamp des bounds).

---

## Sprint-11 perf codegen/linker — reste à faire

Ce qui est **sorti des quatre fiches `audit/perf/linker/`** + la
fiche `audit/perf/codegen/PERF_CODEGEN_METADATA` sans être
implémenté. La majorité des flags/leviers linker de ces fiches sont
**landed** (les fiches elles-mêmes portent l'état à jour finding par
finding) ; ce qui suit est la liste des items qui restent réellement
ouverts, avec ce qui bloque.

| Item | Fiche | Ce qui bloque |
|---|---|---|
| `libaxle_stdlib.a`'s optional `net` feature (reqwest+hyper+rustls) inflates the on-disk archive (~41.5 MB with `net` vs ~30.4 MB with `--no-default-features`, measured) and `axle_stdlib`'s own build time | `PERF_LINKER_BINARY_SIZE` F1 | Measured, not a gap for the shipped binary: a `hello.axle` linked against either variant is **byte-identical** (`--gc-sections` already prunes every unreferenced reqwest/hyper/rustls symbol before the final binary). The remaining cost is on-disk archive size / `axle_stdlib` compile time, a toolchain-distribution tradeoff — `axle_lsp` already opts out via `default-features = false`. No action needed unless the archive size itself (not the shipped binary) becomes the pain point. `libaxle_runtime.a` (the previous framing of this finding) carries no tokio/reqwest at all — that dependency belongs to `axle_stdlib`. |
| `stdlib.bc`/`runtime.bc` compilés à `-O0` dans `build.rs` | `PERF_LINKER_BINARY_SIZE` F6 | Changement d'une ligne (`Compiler::new(..).with_opt_level(OptLevel::Os)`), pas encore fait — touche `axle_stdlib/build.rs`, hors du périmètre `axle_codegen`. |
| RELR (`-z pack-relative-relocs`) | `PERF_LINKER_LLD_FLAGS` P2-5 | Deliberately deferred: needs a glibc ≥ 2.36 loader on the target, below Axle's supported floor. Revisit only if that floor rises. |
| `.a` runtime built `target-cpu=generic`, not re-tuned to `--native` | `PERF_LINKER_RUNTIME_LINKAGE` F7 | Genuinely open, but only for calls that stay out-of-line (inlining declined, `-O0`, cross-compile, or the documented `axle_weak_decrement`/`axle_mutex_lock`/`_unlock` exceptions) — a fully-inlined native-IR leaf is codegen'd as part of the caller's host-tuned function body regardless of the leaf's own (generic) attrs. Minor. |
| `.eh_frame`/`.eh_frame_hdr` emitted even for 100%-`nounwind` binaries | `PERF_LINKER_SECTIONS_STRIP` P2 | inkwell 0.9 exposes no `TargetOptions` seam equivalent to `-fno-asynchronous-unwind-tables`; the sema fact (`may_throw` empty) already exists, only the emission channel is missing. |
| `internal_linkage_default` defaults to `false` for non-CLI emission paths | `PERF_LINKER_SECTIONS_STRIP` P3 | Simple policy call (harden the default vs. document that every self-contained-executable path must opt in), not yet decided. |
| `!range` on general-integer/induction loads (`bounds::infer` data not fed to load sites) | `PERF_CODEGEN_METADATA` P1-1 | Needs a persistent HIR field a load site can read; investigated and found inert against mem2reg until it survives to loads that promotion doesn't strip — reste ouvert. |
| `!invariant.load` on immutable user fields | `PERF_CODEGEN_METADATA` P2-5 | Needs a field-mutability + no-aliased-write analysis (a `Deref`-aliased field stays writable) — soundness-critical, not yet built. |
| `noalias` on disjoint-proved `borrow<T>` params | `PERF_CODEGEN_METADATA` P3-8 | Needs a whole-program call-site aliasing proof, undecidable in the presence of indirect calls. |

**Landed this pass.** Native runtime hot symbols folding into bitcode
(`PERF_LINKER_RUNTIME_LINKAGE` F2, ex-"refcount inc/dec, arena bump never
folded"): refcount inc/dec are an inline guarded `atomicrmw`
(`hir_codegen/alloc/refcount.rs`), the arena bump-alloc fast path is emitted
inline (`hir_codegen/alloc/arena_inline.rs`), and `axle_shared_free` /
`axle_shared_downgrade` / `axle_weak_upgrade` / `axle_string_free` /
`axle_string_byte_len` fold in as `available_externally` and inline at
`-O ≥ 1` via `axle_codegen_kernel::NativeIrRegistry`
(`axle_runtime::RUNTIME_NATIVE_IR`, one
`Compiler::with_native_ir_leaves(...)` call). `axle_weak_decrement` is the
one documented exception (a `mergefunc`/`available_externally` alias
collision, see `axle_runtime::mem::shared_obj`'s module doc); `axle_mutex_lock`/
`_unlock` remain genuine out-of-line runtime calls. Verified by
`crates/axle_cli/tests/integration/native_ir_inline.rs` on the emitted IR
(call counts at `-O0` vs `-O3`), not just exit code.

Items **explicitement non-gaps** (ne pas re-signaler) : `data-sections`
(TLS-flag hazard sur les globales thread-local, documenté dans
`post_link::apply_section_partitioning`), le comdat/`linkonce_odr`
(architecture mono-module), `CodeModel::Small` (déjà le bon choix).

---

## Gardes `-O0` que nos passes devraient discharger

Compté sur le `--emit=llvm -O0` des benchs `tests/bench/collections/`. Ce que le
`-O3` en fait n'entre pas dans le compte : LLVM les enlève presque toutes, et une
garde que LLVM enlève reste une garde que **nous** aurions dû prouver — c'est le
fait manquant qui est le sujet, pas la microseconde.

| motif | hashmap_int | hashmap_string | hashmap_mixed | strmap |
|---|---|---|---|---|
| `arr.size.cmp` (`count < 0`) | 2 | 3 | 2 | 4 |
| `umul.with.overflow` (taille) | 7 | 10 | 9 | 18 |

Les deux mécanismes sont en place, gardés, et tirent dès qu'une borne existe :
`hir_analyses::malloc_check_downgrade` dégrade la garde de signe sur un compte que
`range` a borné, et `read::proven_count_ceiling` + `array_total_bytes` émettent le
produit nu quand `plafond × sizeof(elem) + header` tient. Les deux gardes restent
séparées : la non-négativité est ce qui rend la lecture non signée du produit
*signifiante*, elle ne peut pas décharger le débordement.

**Ce qui les bloque : l'intervalle d'un champ.** Sur les conteneurs l'argument est
`self.cap * 2` ou `self.cap * factor`, et le domaine d'intervalles ne borne pas la
lecture d'un champ — donc ⊤, donc aucune graine. Le fait `cap >= 1` existe, mais
dans l'autre système (le moteur relationnel, comme invariant de classe). Deux
voies : faire suivre les champs à `range`, ou exporter vers `nonneg_values` la
précondition que `grow_precondition` calcule déjà pour un helper de croissance. La
seconde est plus petite et déjà à moitié construite.

## Hors périmètre — les gardes de nullité au teardown

`arr.free.guard.null`, 8 à 12 par programme. Le fait « ce champ reçoit une
allocation fraîche au constructeur et n'est jamais remis à null » n'est stampé
nulle part, et ça touche `synth_dtor`.
