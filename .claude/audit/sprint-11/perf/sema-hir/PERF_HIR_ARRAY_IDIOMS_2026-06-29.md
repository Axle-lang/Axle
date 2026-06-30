# Perf HIR — Idiomes tableau

**Date:** 2026-06-29
**Lens:** perf

Audit de consolidation (lecture seule, aucune édition) sur la
reconnaissance d'idiomes tableau de `axle_sema` :
`crates/axle_sema/src/hir_passes/array_idioms/` (`mod.rs`, `alias.rs`).
Contexte : `.claude/docs/sema/transforms/array-idioms.md`,
`crates/axle_hir/src/array_fill.rs`,
`crates/axle_hir/src/stmt/payloads.rs`.

La passe reconnaît exactement deux formes et les stampe sur le HIR
(`HirStmtKind::ArrayFill` → `@llvm.memset`, `HirStmtKind::ArrayCopy` →
`@llvm.memcpy`), plus un peephole d'élimination de zéro-fill mort après
calloc. Tout le reste reste une boucle scalaire `ForOf` (qui peut ou non
être rattrapée plus tard par `auto_vectorize`, cf. ordering
`pipeline.rs:215` (pre-check) vs `pipeline.rs:294` (post-check)).

Le **lens** : recenser les boucles bulk (fill/copy/move/reduce) qui ne
sont PAS reconnues parce que le motif est trop étroit, et où corriger en
sema. Le garde-fou d'alias (`alias.rs`) est correct mais sa conservatisme
extrême est lui-même la source de plusieurs ratés (copy params, memmove).

Aucune des optimisations proposées ne doit élargir un motif au point de
recouvrir un cas aliasé : un `ArrayCopy` ne se tire que sur non-overlap
prouvé ; un `ArrayFill` est inconditionnel (memset sur un seul buffer est
sûr même aliasé) ; un `ArrayMove` proposé ci-dessous doit cibler
`@llvm.memmove`, pas `memcpy`.

## Résumé

**P1 — chemins chauds, ratés à fort impact**

- **[P1-a]** Seules les boucles `for i of lo..hi` sont reconnues ; la
  boucle C-style `for (i=0; i<N; i++)` (`HirStmtKind::ForLoop`), tout
  aussi idiomatique, n'est jamais matchée → fill/copy restent scalaires.
- **[P1-b]** La valeur de fill doit être un **littéral** ; un
  remplissage par valeur runtime octet-large (`buf[i] = b` avec `buf :
  i8[]`/`bool[]`/`Char[]`) est un memset à octet dynamique parfaitement
  valide mais jamais reconnu.
- **[P1-c]** La copie param→param (`fn copy(dst : T[], src : T[])`), la
  signature de copie la plus courante, n'est jamais réécrite : l'alias
  map ne prouve `provably_distinct` que pour deux allocations `Fresh`,
  jamais pour deux paramètres.

**P2 — fréquents, gain net mais cas plus étroit**

- **[P2-a]** Fill non octet-réplicable (`i32[N]` rempli de `42`) laissé
  totalement scalaire, sans stamp « splat vectorisable ».
- **[P2-b]** Copie affine/décalée (`dst[i] = src[i+1]`) et copie
  chevauchante sur un même buffer (memmove) non reconnues.
- **[P2-c]** Fill/copie 2D imbriquée non coalescée en un seul gros
  memset/memcpy sur une matrice contiguë.
- **[P2-d]** Corps de boucle multi-statements rejeté en bloc (init de
  deux tableaux parallèles dans une boucle perd les deux fills).

**P3 — niche / cosmétique perf**

- **[P3-a]** Idiome de réduction/accumulation (`sum += a[i]`) absent du
  catalogue (délégué entièrement à `auto_vectorize`).
- **[P3-b]** `ArrayFill` n'a pas de `lower_mode` Inline (contrairement à
  `ArrayCopy`) : petits fills statiques ne passent pas par
  `memset.inline`.
- **[P3-c]** `pick_bulk_mode` ne reconnaît un compte statique que via
  `LiteralRef::Int` : une borne const-foldée non littérale force
  `RuntimeIntrinsic` même quand le compte est statiquement connu.
- **[P3-d]** Le double-write documenté (calloc + ArrayFill non-zéro sur
  le même buffer) reste un pessimum non récupéré.

---

## Findings

### [P1-a] — **mod.rs:192-201** — la boucle C-style `ForLoop` n'est jamais reconnue

**Optimisation manquée.** `try_rewrite_for_of` matche exclusivement
`HirStmtKind::ForOf(...)` (mod.rs:193). La boucle indexée classique
`for (let i = 0; i < N; i = i + 1) { arr[i] = 0 }`, qui se lowerise en
`HirStmtKind::ForLoop` (`stmt/mod.rs:182`), n'entre jamais dans le
matcher. Tout fill et toute copie écrits sous la forme C-style restent
des boucles scalaires, même quand ils sont byte-réplicables et
non-aliasants.

**Coût.** Très chaud. La boucle `for (i=0; i<n; i++)` est la forme
d'init/copie la plus répandue en code porté ou écrit par habitude C ;
un memset/memcpy raté sur un gros buffer = O(N) stores scalaires au lieu
d'un intrinsèque vectorisé par le backend. C'est l'écart le plus large
en surface de code.

**Où corriger.** Ajouter un reconnaisseur frère `try_rewrite_for_loop`
dans `mod.rs` qui normalise un `HirForLoopStmt` canonique (init
`i = lo`, cond `i < hi` / `i <= hi`, update `i = i + 1`) vers le même
`HirRangeBinary` + induction `LocalId` déjà consommé par le chemin
`ForOf`, puis réutilise tel quel la suite (`single_index_assign`,
`extract_fill_byte`, garde d'alias). Le gros du code est partageable ;
seul l'extracteur de range/induction est neuf. Attention soundness : ne
matcher que le pas unitaire ascendant et la borne hoistable (mêmes
conditions que le payload `HirArrayFillStmt` documente, payloads.rs:165).

**Gain attendu.** Élargit la couverture memset/memcpy à toute une classe
de boucles aujourd'hui scalaires ; gain identique au chemin `ForOf`
(facteur de vectorisation backend, souvent 4–16× sur le corps) sur les
buffers concernés. **(à confirmer par bench une fois implémenté.)**

ref: `mod.rs:192-201`, `stmt/mod.rs:181-185`, `payloads.rs:160-167`.

---

### [P1-b] — **mod.rs:225** + **array_fill.rs:60-77** — fill par valeur runtime octet-large non reconnu

**Optimisation manquée.** `extract_fill_byte` (array_fill.rs:60) ne
retourne `Some(byte)` que pour un `value.kind` **littéral**
(`IntLiteral`, `BoolLiteral`, `CharLiteral`, `NullLiteral`,
`FloatLiteral`) ; tout le reste → `None` (array_fill.rs:84). Donc
`for i { buf[i] = b }` avec `b` une variable runtime n'est jamais un
`ArrayFill`. Or pour un type d'élément **d'un octet** (`I8`, `Bool`,
`Char` 1 octet — mais `Char` fait 4 octets ici, donc I8/Bool), n'importe
quelle valeur runtime est trivialement « octet-réplicable » : c'est
exactement l'opérande `i8` *dynamique* qu'attend `@llvm.memset`.

**Coût.** Chaud sur les buffers d'octets : remplir un `u8[N]` /
`bool[N]` avec une valeur calculée (octet de padding, sentinelle,
masque) est fréquent et reste aujourd'hui une boucle scalaire de N
stores au lieu d'un seul memset.

**Où corriger.** Deux options, en sema :
1. Étendre `HirArrayFillStmt` d'un mode « octet dynamique » : quand
   `storage_byte_size(elem) == 1` (array_fill.rs:37) et `value` est une
   expression **loop-invariante** (ne référence pas l'induction ni un
   local introduit dans le corps — invariant déjà exigé pour les
   bornes), stamper un `ArrayFill` dont la valeur octet est calculée à
   l'exécution. Codegen passe alors l'i8 runtime à `memset`.
2. A minima reconnaître le cas et déléguer à `auto_vectorize`.

Le champ `fill_byte: u8` actuel (payloads.rs:180) présuppose une
constante ; il faudrait un `enum { Const(u8), Runtime(HirExpr) }` ou un
champ optionnel. Soundness : la valeur doit être prouvée loop-invariante
(sinon le memset changerait la sémantique d'un store dépendant de `i`).

**Gain attendu.** O(N) stores → 1 memset sur tout fill de buffer
d'octets à valeur runtime. Significatif sur les buffers réseau/IO.
**(à confirmer.)**

ref: `array_fill.rs:31-95`, `mod.rs:225-236`, `payloads.rs:174-180`.

---

### [P1-c] — **alias.rs:77-82,127-132** + **mod.rs:280-285** — copie param→param jamais réécrite

**Optimisation manquée.** `receivers_provably_distinct` (mod.rs:280)
exige que `peel_local` réussisse sur les deux côtés (donc des **locals**,
pas des `Param`/`Field`) ET que `AliasMap::provably_distinct` les classe
tous deux `Fresh` distincts (alias.rs:77). Or `is_fresh_array_alloc`
(alias.rs:127) ne marque `Fresh` que `ArrayRepeat` / `MallocArray` /
`ArrayInit`. Un **paramètre** n'est jamais `Fresh` → `root_fresh` rend
`None` → jamais distinct. Résultat : la fonction de copie canonique
`fn copy(dst : T[], src : T[]) { for i { dst[i] = src[i] } }` — le cas
d'usage memcpy par excellence — reste toujours scalaire.

**Coût.** Très chaud : c'est *le* helper de copie générique, appelé sur
de gros buffers. Chaque appel paie N loads+stores scalaires au lieu d'un
memcpy.

**Où corriger.** En sema, dans `alias.rs`, exploiter l'information
d'ownership/aliasing déjà portée par Axle pour qualifier des paramètres
distincts. Deux paramètres `T[]` *ne peuvent pas* être prouvés distincts
en général (ils peuvent aliaser à l'appel), donc memcpy serait
**unsound** — mais :
- un paramètre marqué propriété unique (`own`) est non-aliasé par
  construction et peut être déclaré distinct de tout autre buffer ;
- ou introduire un attribut `noalias` stampé en sema sur les params dont
  l'analyse d'échappement prouve la non-aliasing, puis le lire ici.

C'est le point où l'« alias-gap » demandé par le lens est le plus
coûteux : la prudence est correcte (sans preuve, memcpy est UB) mais
l'absence de tout fait d'ownership remonté dans l'`AliasMap` laisse le
cas le plus fréquent sur le chemin lent. **Fix = enrichir l'analyse, pas
relâcher la garde.**

**Gain attendu.** Transforme tout helper de copie en un memcpy ;
potentiellement le plus gros gain agrégé de cette liste sur du code
réel. **(à confirmer.)**

ref: `alias.rs:45-83,86-132`, `mod.rs:238-285`.

---

### [P2-a] — **mod.rs:225-236** — fill non octet-réplicable laissé scalaire sans stamp vectorisable

**Optimisation manquée.** Quand `extract_fill_byte` rend `None` (ex.
`arr : i32[N]` rempli de `42` = `2A 00 00 00`, non tilé), le code retombe
sur la branche copy puis `None` : la boucle reste un `ForOf` brut. Aucun
stamp « splat fill vectorisable » n'est posé. Le doc
(array-idioms.md:25) assume que codegen émet « a classical splat loop »
mais rien n'oriente le backend vers un store vectorisé large.

**Coût.** Modéré-chaud. Init d'un tableau numérique avec une constante
non-octet (très courant : `i32[N]` à `-1`, `1`, `42`) → boucle scalaire.
Mitigation partielle : `array_idioms` tourne en pre-check
(pipeline.rs:215), `auto_vectorize` en post-check (pipeline.rs:294), donc
le `ForOf` survit jusqu'à `auto_vectorize` qui *peut* le vectoriser. Le
raté n'est donc total que si `auto_vectorize` ne reconnaît pas cette
forme — à vérifier côté `auto_vectorize`.

**Où corriger.** Soit étendre `ArrayFill` d'un mode « pattern » ciblant
`memset_pattern{4,8,16}` (dispo sur certaines cibles) pour la constante
de plus d'un octet ; soit, plus portable, stamper un hint de
vectorisation sur le `ForOf` non réécrit pour garantir que
`auto_vectorize` le prenne. Soundness : triviale (un seul buffer, pas
d'overlap).

**Gain attendu.** Stores larges (16/32 octets) vs stores scalaires sur
les fills constants non-octet. **(à confirmer.)**

ref: `mod.rs:225-236`, `array-idioms.md:25`, `pipeline.rs:215,294`.

---

### [P2-b] — **mod.rs:238-258** + **mod.rs:306-319** — copie affine/décalée et memmove non reconnues

**Optimisation manquée.** `matching_index_load` (mod.rs:306) n'accepte
que `src[i]` avec **exactement** la même induction `i` que la cible
(mod.rs:217 pour la cible, 308 pour la source). Donc :
- `dst[i] = src[i + k]` / `dst[i + k] = src[i]` (copie avec offset
  constant) → non reconnu ;
- `for i { a[i] = a[i+1] }` (décalage à gauche, compaction de buffer) →
  non reconnu ; c'est un **memmove** classique (overlap volontaire),
  jamais émis (le code ne connaît que memcpy non-overlap).

**Coût.** Modéré. La compaction/décalage de buffer est fréquente (file
circulaire, suppression d'élément), aujourd'hui O(N) scalaire.

**Où corriger.** En sema : (1) généraliser `matching_index_load` pour
accepter un index affine `i + c` (c const) côté source et/ou cible, en
calculant l'offset d'octets dans le payload ; (2) introduire un
`HirStmtKind::ArrayMove` → `@llvm.memmove` (qui gère l'overlap) pour le
cas même-buffer décalé. `memmove` étant correct sur opérandes
chevauchantes, **ce cas précis ne requiert pas la preuve de
non-overlap** — c'est l'inverse du gate memcpy : on l'émet *parce que*
les buffers peuvent chevaucher. Bien séparer les deux chemins pour ne
jamais router un overlap vers `memcpy`.

**Gain attendu.** Décalages de gros buffers en un memmove backend.
**(à confirmer.)**

ref: `mod.rs:217-219,238-258,306-319`, `alias.rs:1-13`.

---

### [P2-c] — **mod.rs:87-97** — fill/copie 2D imbriquée non coalescée

**Optimisation manquée.** Le walk est bottom-up (mod.rs:88-92) : la
boucle interne `for j { m[i][j] = 0 }` se replie bien en `ArrayFill`,
mais la boucle externe `for i { ArrayFill(row_i) }` n'est ensuite pas
reconnue comme un memset unique sur toute la matrice contiguë. Sur un
tableau row-major contigu (`i32[R][C]`), R memsets de C octets pourraient
être un seul memset de `R*C*sizeof`.

**Coût.** Modéré, chaud quand R est grand (init de matrices/images). R
appels memset au lieu d'un = R-1 invocations d'intrinsèque + perte de la
contiguïté que le backend exploiterait.

**Où corriger.** En sema : après le repli interne, ajouter un
reconnaisseur « boucle externe dont le corps est un unique
`ArrayFill`/`ArrayCopy` dont `dst` est `base[i]` (i = induction externe)
et dont la range couvre toute la ligne » → coalescer en un
`ArrayFill`/`ArrayCopy` sur le buffer aplati. Soundness : n'autoriser que
si le layout est prouvé contigu (tableau statique multi-dim, pas un
tableau de pointeurs de lignes) — sinon les lignes ne sont pas
adjacentes en mémoire et la coalescence est fausse.

**Gain attendu.** 1 memset au lieu de R, + meilleure forme pour le
backend. **(à confirmer ; dépend de la représentation mémoire 2D — à
confirmer qu'elle est contiguë.)**

ref: `mod.rs:87-97`.

---

### [P2-d] — **mod.rs:287-300** — corps multi-statements rejeté en bloc

**Optimisation manquée.** `single_index_assign` (mod.rs:287) exige
`body.stmts.len() == 1 && body.result.is_none()`. Une boucle qui
initialise deux tableaux parallèles — `for i { a[i] = 0; b[i] = 0 }` — ou
un fill suivi d'un store annexe est rejetée intégralement : **aucun** des
deux fills n'est reconnu.

**Coût.** Modéré. Les init de tableaux parallèles (struct-of-arrays) sont
courants ; tout reste scalaire.

**Où corriger.** En sema, généraliser à un corps de N stores
indépendants chacun de forme fill/copy reconnue, sur des cibles
distinctes, sans dépendance croisée — émettre N `ArrayFill`/`ArrayCopy`
(fission de boucle). Soundness : exiger l'indépendance des stores (cibles
distinctes, aucune lecture d'une cible écrite par un autre store du même
corps) ; conserver la garde d'alias par paire pour les copies.

**Gain attendu.** Couvre les boucles d'init SoA ; N memsets vs N*M
stores scalaires. **(à confirmer.)**

ref: `mod.rs:287-300`.

---

### [P3-a] — réduction/accumulation absente du catalogue d'idiomes tableau

**Optimisation manquée.** `for i { sum = sum + a[i] }` (somme), min/max,
produit scalaire ne font l'objet d'aucun stamp ici ; le catalogue
array_idioms se limite à fill/copy. Ces réductions sont la cible
naturelle de `auto_vectorize`, mais il n'existe pas de variant
`ArrayReduce` qui en ferait un fait stampé exploitable (réduction
horizontale vectorielle, ou appel runtime spécialisé).

**Coût.** Variable ; chaud en calcul numérique. Largement couvert par
`auto_vectorize` si celui-ci reconnaît les réductions — donc raté
*potentiel*, à confirmer côté `auto_vectorize`.

**Où corriger.** Décision d'architecture : soit laisser à
`auto_vectorize` (et vérifier qu'il gère bien les réductions à chaîne de
dépendance), soit ajouter un `HirStmtKind::ArrayReduce` stampé ici. Hors
périmètre strict de array_idioms ; noté pour complétude du lens
« accumulation idioms left scalar ».

**Gain attendu.** Dépend de la couverture actuelle de `auto_vectorize`.
**(à confirmer — analyse croisée requise.)**

ref: catalogue `array-idioms.md` (fill/copy only), `pipeline.rs:289-294`.

---

### [P3-b] — **payloads.rs:168-181** — `ArrayFill` sans `lower_mode` Inline

**Optimisation manquée.** `HirArrayCopyStmt` porte un `lower_mode:
ArrayBulkMode` (payloads.rs:201) qui route les petits comptes statiques
vers `@llvm.memcpy.inline` (`pick_bulk_mode`, mod.rs:347).
`HirArrayFillStmt` n'a pas d'équivalent : tout fill passe par le memset
intrinsèque, y compris un fill de compte statique minuscule qui
bénéficierait de `@llvm.memset.inline` (séquence de stores fixe sans
appel/branche).

**Coût.** Faible. Concerne surtout les très petits fills statiques (perte
d'inline = appel intrinsèque + dispatch de taille runtime).

**Où corriger.** En sema, ajouter un `lower_mode: ArrayBulkMode` à
`HirArrayFillStmt` et appeler `pick_bulk_mode` (déjà générique sur
`range`+`elem_ty`, mod.rs:347) sur le chemin fill (mod.rs:225-236).
Codegen lit le champ comme pour la copie.

**Gain attendu.** Faible mais gratuit ; meilleure forme pour les petits
fills constants. **(à confirmer.)**

ref: `payloads.rs:168-216`, `mod.rs:225-236,347-382`.

---

### [P3-c] — **mod.rs:384-389** — compte statique non littéral force `RuntimeIntrinsic`

**Optimisation manquée.** `const_int` (mod.rs:384) n'accepte qu'un
`LiteralRef::Int`. Si une borne de range est une constante connue mais
non encore repliée en littéral pur (`const N = 256; for i in 0..N`),
`pick_bulk_mode` ne voit pas un compte statique et retombe sur
`RuntimeIntrinsic` (mod.rs:350-352) même quand le compte EST
statiquement déterminé. Dépend de l'ordre vs `const_fold`.

**Coût.** Faible. Perte du chemin `memcpy.inline`/`memset.inline` pour
des copies/fills de taille const-symbolique ; le backend peut souvent
rattraper.

**Où corriger.** S'assurer que `const_fold` tourne avant array_idioms
(vérifier l'ordre dans `pipeline.rs:run_pre_check`), ou faire que
`const_int` consulte la valeur const résolue plutôt que la seule forme
littérale.

**Gain attendu.** Faible ; surtout une régularité du choix Inline.
**(à confirmer — dépend de l'ordre des passes.)**

ref: `mod.rs:347-389`, `pipeline.rs:192-219`.

---

### [P3-d] — **mod.rs:11-27,161-173** — double-write calloc + fill non-zéro non récupéré

**Optimisation manquée (documentée).** Le module documente lui-même un
pessimum (mod.rs:11-27) : pour `let a = T[N]; for i { a[i] = nonzero }`,
le buffer reçoit un memset(0) (le calloc) PUIS l'`ArrayFill` de la valeur
non-nulle — une traversée redondante. Le peephole
`is_dead_zero_fill_after_calloc` (mod.rs:120) ne supprime que le cas
fill-**zéro** après calloc-zéro ; il ne sait pas, lorsqu'il émet un
`ArrayFill` non-zéro *exhaustif*, basculer le `uninit_ok` de
l'`ArrayRepeat` précédent pour supprimer le calloc.

**Coût.** Faible-modéré. Un memset(0) inutile sur tout le buffer avant
chaque init non-zéro exhaustive ; double la bande passante d'écriture de
l'init.

**Où corriger.** En sema : dans le même passage qui émet un `ArrayFill`
exhaustif (range == taille du buffer alloué juste avant), poser
`uninit_ok = true` sur l'`ArrayRepeat` source (mod.rs:165-167) pour que
codegen malloc sans zéro-fill. Soundness : n'autoriser que si l'
`ArrayFill` couvre *tout* le buffer (range == count de l'alloc) — sinon
on exposerait des octets non initialisés (le test
`s08_zero_alloc_then_full_fill.axle` cité mod.rs:27 verrouille la
correction du write doublé et doit rester vert).

**Gain attendu.** Une traversée d'écriture économisée par init non-zéro
exhaustive. **(à confirmer.)**

ref: `mod.rs:11-27,98-173`.

---

## Synthèse priorisée

| Prio | Finding | Effort | Soundness | Localisation du fix |
|---|---|---|---|---|
| **P1-a** | `ForLoop` C-style jamais reconnu | M | normaliser range+induction; bornes hoistables | `mod.rs` (nouveau `try_rewrite_for_loop`, réutilise le reste) |
| **P1-c** | Copie param→param jamais memcpy | M-L | **n'émettre que sur non-alias prouvé** (ownership/noalias stampé) | `alias.rs` (enrichir l'origine des params) |
| **P1-b** | Fill par valeur runtime octet-large | M | valeur loop-invariante; elem 1 octet | `array_fill.rs` + `HirArrayFillStmt` (mode octet runtime) |
| **P2-b** | Copie affine décalée + memmove | M | memmove (pas memcpy) sur overlap; offset const | `mod.rs:306` + nouveau `ArrayMove`→`memmove` |
| **P2-c** | Fill/copie 2D coalescée | M | layout contigu prouvé uniquement | `mod.rs:87-97` |
| **P2-d** | Corps multi-stores (fission) | M | stores indépendants, cibles distinctes | `mod.rs:287` |
| **P2-a** | Splat fill non-octet vectorisable | S-M | trivial (1 buffer) | `mod.rs:225` ou hint vers `auto_vectorize` |
| **P3-a** | Réduction/accumulation | L | décision archi (vs `auto_vectorize`) | hors array_idioms |
| **P3-d** | Double-write calloc+fill non-zéro | S | fill exhaustif (range==count) | `mod.rs:161` (poser `uninit_ok`) |
| **P3-b** | `ArrayFill` sans mode Inline | S | trivial | `payloads.rs` + `mod.rs:225` |
| **P3-c** | Compte const non-littéral | S | dépend ordre `const_fold` | `mod.rs:384` / ordre passes |

**Recommandation.** Attaquer P1-a en premier (plus grande surface de code
à coût modéré, réutilise tout le pipeline existant). P1-c a le plus gros
gain agrégé mais exige de remonter un fait d'ownership/non-alias dans
`AliasMap` — c'est l'endroit où l'« alias-gap » coûte le plus, et le fix
correct est *d'enrichir l'analyse* (en sema, CONV-001), jamais d'assouplir
la garde memcpy. P1-b débloque les buffers d'octets à valeur runtime.

**Note transverse soundness.** Tous les ratés copy proviennent de la
prudence (correcte) de la garde non-overlap ; les élargir exige soit une
preuve plus fine (ownership pour P1-c), soit un intrinsèque tolérant
l'overlap (memmove pour P2-b) — jamais d'étendre `memcpy` à un cas
potentiellement aliasé. Le fill (`memset`) reste inconditionnel et sûr ;
ses ratés (P1-b, P2-a) n'ont aucune contrainte d'alias.

Audit de lecture seule — aucune édition appliquée ; tous les chiffres de
gain restent **(à confirmer)** par `axle bench` une fois chaque fix
implémenté côté sema.
