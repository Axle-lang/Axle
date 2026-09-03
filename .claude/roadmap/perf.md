# Perf ⚡

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Gains de débit ; sains par omission aujourd'hui (aucune régression de correction). Le catalogue détaillé, avec le prérequis qui bloque chaque levier, vit dans [`optimisations.md`](optimisations.md).*

---

#### 6.0 Métadonnées LLVM — les leviers bloqués côté moteur

Trois faits que `axle_sema` prouve déjà n'ont **aucun véhicule LLVM
atteignable depuis `axle_codegen`**. Chacun est bloqué sur une primitive
absente, pas sur une preuve absente.

- **`range(iN lo, iN hi)` en attribut de paramètre de site d'appel
  (LLVM 19+).** C'est le seul véhicule *sain* pour un intervalle
  flow-sensible : il est porté par l'appel, pas par la définition de la
  valeur, donc il ne survit pas à un hoisting comme le ferait un `!range`
  sur un load. Le fait existe (`CallEffect::arg_range`, aujourd'hui
  annoncé par deux `icmp` + deux `@llvm.assume` dans `expr::args`) ;
  l'attribut le rendrait gratuit. **Bloqué** : c'est un attribut
  ConstantRange (`LLVMCreateConstantRangeAttribute`) — inkwell n'expose
  que `create_enum_attribute` / `create_type_attribute` /
  `create_string_attribute`, et `AttrKind` n'a pas de variante `range`.
  Débloquer demande un ajout au kernel **et** un accès llvm-sys.
- **`align(n)` en position retour.** Le fait est le même que celui déjà
  projeté sur les paramètres (`AbiLayout::abi_alignment` du pointee).
  **Bloqué** : le kernel expose `apply_param_align` /
  `apply_call_param_align` mais pas `apply_return_align`, et
  `ReturnAttrPlan` ne porte pas de champ d'alignement.
- **`!range` sur un tag d'énumération** (le levier table-de-saut que le
  doc-comment de `range_md` promet). **Bloqué par la représentation, pas
  par un fait** : un enum se charge comme le struct `{ iN }` complet et
  le tag en sort par `extractvalue` — or LLVM n'accepte `!range` que sur
  un `load` / `call` / `invoke`. Il faudrait charger le tag par un
  `struct_gep` + `load` dédié pour que la métadonnée ait un porteur.

Ce qui reste **volontairement non émis**, et pourquoi : `!alias.scope` /
`!noalias` scopés et `!llvm.loop.parallel_accesses` (aucune passe sema de
disjonction ni d'analyse de dépendance portée par la boucle — une
assertion fausse y est le pire miscompile du catalogue) ; `hot` (aucun
écrivain, pas de jumeau de `cold_fn`) ; `!callees` (exige un ensemble de
callees *prouvé complet*, sinon dévirtualisation vers le mauvais callee).

#### 6.1 Tier arène — élargir la promotion du graphe possédé (Phase 3)

Le cas dominant (conteneur qui possède ses enfants) est promu par inlining
de ctor. Restent, **chaque cas à mesurer isolément** avant de garder :

- **Transitivité.** Un enfant qui est lui-même un conteneur possédant est
  exclu par le gate `ctor_inline` (il refuse un enfant à dtor : promu en
  arène il fuirait ses propres enfants). L'inliner récursivement.
- **Branches conditionnelles** moins conservatrices — aujourd'hui chaque
  branche `if` / `match` frame-escape (`escape/arena`).
- **Éléments de conteneurs** dont le type est une classe dtor-less /
  synth-only.

**Hors périmètre, et pourquoi.** Une valeur qui échappe la frame ne peut
jamais être arène (le rewind la libère) : `toString()`, concat de strings,
tout retour. Collections natives = handles `i64` opaques à l'escape (§3.1).
Là où la pile suffit, la pile gagne — la passe pile tourne d'abord.

#### 6.1b Tier arène — dette résiduelle

- **`axle_arena_reset` (free-all) est du code ABI mort.** Codegen ne
  l'émet plus ; seuls le fuzz target et un test runtime l'appellent. Le
  retirer réordonne `InternalRole` (l'ordre des variantes **est** le
  format bincode de `stdlib_meta.bin`), donc : bump de
  `CURRENT_SCHEMA_VERSION` + régénération du blob. Volontairement hors du
  commit de sûreté.
- **Deux curseurs sur les mêmes octets.** `ArenaChunk::legacy_cursor` sert
  `axle_arena_allocate`, le bump inline avance `@axle_arena_cursor`, et
  `axle_arena_alloc_slow` remet `legacy_cursor` à 0 en donnant un chunk au
  chemin inline. Mélanger les deux chemins sur un même chunk ferait aliaser
  deux allocations. Inatteignable aujourd'hui (aucun site codegen n'appelle
  `axle_arena_allocate`), mais c'est un piège armé : à traiter avec §3.2,
  qui veut justement exposer `axle_arena_allocate` au `.axle`.

#### 6.2 Sema → HIR enrichment (move decisions out of codegen)

The "sema decides, codegen reads" contract (CONV-001) holds: every
divergeable fact (nonnull on params / field loads / local loads,
auto-vectorize / loop hints, `tail_position` via `CallEffect`) is
sema-stamped and read off the field; the per-callee facts (`purity`,
`termination`, `arena_usage`, `throws`) are program maps read at
declaration time, not call-node facts.

The residual leaf-classification facts — TBAA leaf
(`optimization/metadata/tbaa/`), pointer alignment, Bool/Char range — are
matched on `&HirType`/the registered layout but are a pure total function
of the type (no competing sema decision), so there is nothing to diverge
today. Path-aware struct-field TBAA (per-`(type name, field offset)`
access tags, clang's struct-path scheme) is landed codegen-locally in
`tbaa/plan.rs`: the offsets come from the same `TargetData` oracle the
field GEPs use, so the tag can never claim an offset the GEP disagrees
with. The node is keyed on the type's declaring module plus its declared
name and never on its `TypeId`, because a `TypeId` is minted per
compilation and this metadata outlives one — LLVM unifies TBAA type nodes
by name after the stdlib's per-module blobs are merged
(`check_no_local_id_in_metadata_label.sh`). The remaining "sema decides" win is scoped `noalias` (§6.3): once
an aliasing analysis stamps disjoint-provenance facts, stamp an
`AliasScope` on the access nodes and thread it to
`typed_load`/`typed_store`.

#### 6.3 LLVM metadata polish

Two high-value annotations missing from codegen's emission path:

- **`!dereferenceable` on the remaining load sites** (A-18, residual).
  `!align` is stamped on every pointer-valued `typed_load` and
  `!dereferenceable` on class field-pointer loads (`dereferenceable_md.rs`);
  the residual is array-indexing element loads and parameter dereferences,
  which still carry no `!dereferenceable`. Expected +1–2% at -O2.
- **`!alias.scope` / `!noalias` scoped metadata** (A-2). Intra-fn
  alias scope on distinct `calloc` / `arena_alloc` results so LLVM
  can vectorise loops over independent buffers without falling
  back to runtime checks. Expected +1–3% on matmul / GEMV.
  Open, gated on infrastructure: a wrongly-emitted `!noalias` is a
  miscompile `module.verify` does not catch, so this needs a real
  per-pointer alias oracle (the missing intra-fn provenance analysis)
  before any scope is stamped — not a metadata-only change. Return-
  position `noalias` (the fact the ownership system already proves)
  is the shipped subset; the scoped-load version waits on the oracle.

#### 6.4 Codegen perf (open)

Medium difficulty, real gains:

- `!alias.scope` / `!noalias` metadata on distinct calloc
  results — extends Opt A. Gain: matmul vectorisable even when
  LLVM-O2 hesitates.
- **Loop strength reduction at sema** — detect
  `(loop_var * const) + invariant`. Gain: **20-40%** on matmul /
  Pascal / GoL at -O0. ~1 day in sema.
- **Widen the fixed-size stack-array promotion.** An `ArrayRepeat`
  with a literal count is already materialised as a stack aggregate at
  lowering (`hir_builder/expr/mem/collections.rs`), but only under
  `STACK_ARRAY_MAX_COUNT` (64 elements) **and**
  `STACK_ARRAY_BYTES_THRESHOLD` (512 B), and only for a
  side-effect-free fill of a non-`headered` slot. Raising the caps
  toward the `STACK_ALLOC_BYTES_MAX` ceiling needs an escape proof the
  lowering site does not have — it decides before `hir_passes::escape`
  runs. Gain: **20-30%** on temporary arrays above the current caps.

Multi-day:

- **True mem2reg sema-side** — phi-node SSA construction at the
  header of each loop. **The** big bottleneck at -O0. Expected
  gain **2-3×** on the O0/O2 ratio.
- **Inline expansion non-trivial** — extend `inline_trivial` to
  2-3 statement bodies.

HIR optimisation passes, open long tail :

- **Dead-store elimination (DSE)** (§A.1). Suppress stores
  immediately overwritten without intervening read while
  preserving side-effecting RHS. Gain : +1–3%.
- **CSE — beyond intra-block** (§A.9/A.10). Intra-block pure-arith CSE
  ships (`hir_passes/cse`); open: memory-read CSE behind an invalidation
  table, and cross-block / dominator-based CSE (→ GVN, needs liveness
  across block boundaries).
- **LICM — beyond top-level invariants** (§B.1). Scalar top-level
  `let x = <invariant>` hoisting, an invariant **sub-expression** spliced
  out of a larger still-variant term (a synthesised preheader temp via
  `LocalMinter`, staying inside the `trivial_leaf_children` family so no
  `Call` / `Field` / `Index` / `Match` boundary is ever crossed), and a
  `Call` to a function proven pure (`memory(none)`) + non-throwing all
  ship (`hir_passes/licm`); open: `ForIn`, and invariance through pointer
  stores (still gated behind the coarse `body_writes_memory` veto — no
  alias analysis).
- **Reduction recognition beyond `+`** (§B.15). `hir_passes::auto_vectorize`
  recognises the additive accumulator (`acc = acc + <elementwise>`) and
  splits it into per-lane partials plus a horizontal fold
  (`auto_vectorize/reduce.rs`); any other op — `max` / `min` /
  `Product` / `Sub` — leaves the loop scalar regardless of element type
  or `FpMode`. Each additional op needs its own identity seed and its
  own horizontal-reduce lowering. Gain : +3–8% + vectorisation unlock.
- **Refcount inc/dec elision** (§C.1). Drop the pair when a local
  is provably unique-owned (no aliasing read). Gain : +2–5%.

#### 6.5 Codegen emission shape

Each refactor changes the IR shape codegen emits, with no surface
behaviour change.

- **Aggregate init via `insertvalue` chains** (A-1). Today
  tuple / struct / fixed-size array inits emit
  `alloca + memset + N stores`. When escape-analysis proves no
  address leak, lower to `insertvalue` chains (or const aggregate
  when fully literal) so LLVM keeps the aggregate in registers.
- **Unified function epilogue** (A-5). Replace the N `ret`
  blocks per function (one per exit path) with a single
  `epilogue` block all paths branch to. Reuses the now-unified
  `ctx/cleanup/unwind_chain` machinery on the clean side.
  Risk : the spawn thunk (`concurrency/thunk.rs`)
  **deliberately** bypasses the chain (see its top doc) ; any
  unified-epilogue implementation must preserve that escape
  hatch.
  Its unwind half rides the same proof and must not be attempted apart from it
  (12 duplicated `post_call.unwind` edges in `dijkstra_heap` at `-O0`); the
  three constraints a shared epilogue must satisfy are in
  [`../docs/codegen/lowering/exceptions.md`](../docs/codegen/lowering/exceptions.md).
  The gain is binary size, not runtime — those edges already carry
  `BranchProfile::ExceptionUnwind` (1/2000).
- **Skip `stamp_type_id` on never-downcast classes** (E-3).
  Add `has_dynamic_dispatch: bool` to `HirTypeDef::Class`, set by
  a sema scan ; codegen elides the type-id store at the alloc
  site when false. Saves 8 B per instance for value-only classes.
  Open, soundness-critical: the "never downcast" scan must also
  clear every class the exception machinery type-matches on
  (`catch (e : T)` reads the stored type-id), so the scan spans the
  exception-dispatch surface — do it with that owner, not in
  isolation. The read is at the object-init/alloc site, not an
  attribute.
- **Positive divisor with a possibly-negative dividend** (E-4, divisor
  half — residual). `positive_range` only reaches a divisor that is in
  `nonneg_values`, and the range engine puts it there only when it also
  proved the *dividend* non-negative at that site (`mark_nonneg` couples
  the two operands). Marking the divisor independently in `range/eval.rs`
  is the sound extension that recovers the rest of the variable-divisor
  guard elisions.
- **Skip `malloc_array` count<=0 guard when provably positive**
  (E-4, malloc half — open). The guard codegen now emits is
  `count >= 0` (a `count == 0` empty allocation is valid), so the
  `≥ 0` `nonneg` fact already suffices; the gap is that
  `decide_malloc_array` only elides on a literal count
  (`count.as_int_literal()`), never on a `Local` the range analysis
  proved `>= 0`. Wiring the proven interval into `decide_malloc_array`
  (as `positive_range` now does for `div_guard_safe`) closes it. A
  real `-O0` win — LLVM does not const-fold the surviving branch at
  `-O0`.

#### 6.8 Le temps de build est le backend LLVM, et le backend est les bounds-checks

Mesuré sur `netaudit` (release, à chaud, min de 3), avec les compteurs
désormais séparés — `axle build --verbose` :

| étage | temps | part du build |
|---|---:|---:|
| front-end (`lex` + `parse` + `sema`) | 356 ms | 28 % |
| `ir-build` | 37 ms | 3 % |
| `llvm-opt` | 120 ms | 9 % |
| **`obj-emit` → `backend`** | **769 ms** | **61 %** |
| `obj-emit` → `verify` | 6,5 ms | 0,5 % |
| `obj-emit` → `machine` | 30 µs | — |
| `link` | 78 ms | 6 % |
| **total** | **1,26 s** | |

**Le linker est hors de cause.** `lld-link` seul, chronométré à part, fait
41 ms. Et l'archive `axle_runtime.lib` que la ligne de commande passe en
second n'apporte **aucun** symbole que `axle_stdlib.lib` ne définisse déjà
(12 386 sur 12 386 en doublon, `llvm-nm --defined-only` comparés par
`comm`) — mais les archives se lisent paresseusement, alors la retirer
mesure **~1 ms**. C'est de l'hygiène de ligne de commande, pas un levier ;
qui la retire ne doit rien promettre.

**Aucune passe LLVM ne se comporte mal.** `llc -time-passes` sur le même
module : sélection d'instructions X86 DAG→DAG 30 %, ordonnanceur machine
13 %, allocateur de registres greedy 9 %, coalescer 5 %, live intervals
4 %. Ce sont exactement les passes dont le coût suit le nombre
d'instructions et de blocs. Le module est simplement gros.

**Ce qui le rend gros.** 65 fonctions — le DCE fait son travail, il ne
reste aucun résidu stdlib — pour **89 636 lignes d'IR, 11 669 blocs de
base, 9 687 branchements et 2 614 appels**. Sur ces 2 614 appels,
**1 555 sont `axle_panic_oob`** : 60 % de tous les appels du programme
sont des trappes de bounds-check. Chacune coûte un GEP d'en-tête, un
`load`, un `icmp`, un branchement et un **bloc dédié** — soit ~13 % des
blocs et ~16 % des branchements du programme. Deux fonctions concentrent
42 000 lignes : `run()` (21 299 lignes, 2 947 blocs, 370 `axle_panic_oob`)
et `drawCard()`.

**Et elles ne se déchargent pas toutes seules.** Sur un cas idéal
(`for (i of 0..n) a[i]` avec `a = malloc<i64>(n)`) les passes `bounds_dom`
/ `bounds_redundancy` / `range` en laissent **1**. Sur netaudit elles en
laissent 1 555, et LLVM à `-O2` n'en retire que 167 de plus (11 %) pour
+3,5 s de compilation. Ni sema ni LLVM ne savent borner ces indices : le
levier existe mais il se paie en travail sema par forme d'accès, pas en
réglage.

**La distribution, mesurée.** `axle_why not:"bounds check"` sur netaudit —
chaque passe de bornes dépose une `Decision`, et `Declined(Blocker)` nomme la
prémisse manquante. **3 909 refus, sur 765 sites HIR distincts** :

| `Blocker` | refus | sites | ce qui débloquerait |
|---|---:|---:|---|
| `NoRecognisedLengthAccessor` | 2 448 | 671 | un accesseur de taille que l'analyse reconnaît |
| `ObligationNeverPosed` | 799 | 0 | rien — l'accès n'a jamais atteint le domaine |
| `NoUpperRelation` | 590 | 580 | relier l'index à la borne (garde, ou précondition d'appelant) |
| `LoopContainsCall` | 71 | 71 | hisser l'appel, ou accepter la garde par itération |
| `BoundNotLoopInvariant` | 1 | 1 | empêcher le corps d'écrire ce que la borne lit |

Par passe (appliqué / refusé) : `range` 26/1 777, `len_source` 0/799,
`bounds_dom` 0/685, `relational` 5/556, `loop_bounds_hoist` 41/86,
`bounds_redundancy` 1/6. Aucun mélange — chaque passe file un blocker dominant
unique.

**Quatre choses que cette mesure corrige au-dessus.**

1. **« Classer les 1 555 » supposait une correspondance 1:1 qui n'existe pas.**
   Un refus est filé *par passe et par obligation* : six passes posent la
   question sur le même accès. Lire 3 909 comme « le nombre d'accès à
   travailler » surestime d'un facteur ~5.
2. **765 sites HIR pour ~1 555 trappes émises.** Le facteur ~2 est de la
   duplication en aval du HIR — un site inliné est émis une fois par copie. Le
   levier n'est donc pas 1 555 preuves à faire, c'est **765 sites**.
3. **Et 671 d'entre eux échouent sur la même prémisse.**
   `NoRecognisedLengthAccessor` fait 63 % des refus : ce n'est pas « ni sema ni
   LLVM ne savent borner ces indices », c'est *sema ne sait pas lire la longueur
   du receveur*. Un seul chantier couvre 671 des 765 sites — un ordre de
   grandeur plus favorable que « payer par forme d'accès ».
4. **Un cinquième des refus n'est localisable par rien.** `len_source` dépose
   799 verdicts sans nœud (« no local in this function carries a known element
   count »), et `decision_json` n'expose pas le champ `function` — donc
   `distinct_sites` vaut 0 pour eux. C'est un défaut de l'instrument, pas du
   programme, et il est à corriger avant de s'appuyer sur cette ligne.

**L'émission est parallélisée, et c'était le levier orthogonal que cette entrée
ne voyait pas.** Il n'y avait aucun parallélisme dans `axle_codegen` : un
`write_to_file` sur un module. Le découpage est au niveau HIR (le `Context`
d'inkwell n'est pas `Send`), donc `ir-build`, `llvm-opt` **et** `obj-emit` se
parallélisent. netaudit, release, à chaud, min de 3 :

| étage | CU=1 | auto (4 unités) |
|---|---:|---:|
| `llvm-opt` | 123,9 ms | 44,7 ms |
| `obj-emit` → backend | 896,5 ms | 344,3 ms |
| `link` | 63,8 ms | 64,4 ms |
| **codegen** | **1,14 s** | **542 ms** |
| **total** | **1,33 s** | **733 ms** |

2,10× sur codegen à `-O1`, **3,8× à `-O2`** (où `llvm-opt` pèse 2,83 s et tombe
à 673 ms). Le balayage du compte plafonne à ~340 ms dès 4 unités : c'est la plus
grosse fonction seule, et aucun découpage ne la divise — le plafond annoncé.
`link` reste plat, le linker reste hors de cause.

Trois choses que la mise en œuvre a apprises, et qui valent plus que le chiffre :

* **Le poids d'une fonction n'est pas la taille de son corps.** `drawCard` fait
  36 lignes de HIR et 20 550 lignes d'IR, exactement comme `groupRow` (36 →
  2 327) : c'est l'expansion des callees `alwaysinline` qui décide. Le poids est
  donc estampé par `hir_analyses::inline_decision`, qui construisait déjà la
  table et la jetait.
* **90 % du HIR émissible est mort.** 799 fonctions, 78 survivent au
  `globaldce`. Garder tout en `External` pour permettre l'appel inter-unité
  aurait décuplé le code émis ; le chemin binaire construit donc d'abord le
  module whole-program, lit les symboles qui restent, et ne partitionne que
  ceux-là — ce qui rend aussi `--codegen-units=1` littéralement l'ancien chemin.
* **Deux globals sont de l'état, pas de la donnée** : les curseurs d'arène et
  les deux mots de clé de hash. Deux curseurs distribuent de la mémoire qui se
  recouvre, deux clés rendent introuvable une clé insérée ailleurs — de l'IR
  valide, sans diagnostic. Le doc-comment d'`arena_inline.rs` l'avait écrit
  d'avance ; `GlobalScope` le tient.

**La longueur est lue, et ce que ça rend.** `field_len` (analyse `Optimise`)
prouve qu'un champ dont *toute* assignation alloue le même compte constant porte
ce compte dans chaque instance, et `bounds_dom` clé désormais sur le **prédicat
émis** plutôt que sur la forme du receveur : pour un `Const(n)`, le pointeur de
base est dans le GEP et jamais dans la comparaison, donc une garde contre `n`
couvre tout accès ultérieur contre le même `n`, quel que soit le tableau lu — ce
n'est pas une preuve nouvelle, c'est la même comparaison des deux mêmes valeurs.
`range` lit l'estampe au lieu de redériver la longueur du type (CONV-001 :
c'était un canal de dérive à côté du champ sur lequel codegen dispatche).

| netaudit | avant | après |
|---|---:|---:|
| trappes `axle_panic_oob` (IR brut) | 696 | **498** (−28 %) |
| chargements d'en-tête `%idx.len` | 2 701 | **337** (−87 %) |
| trappes après pipeline `-O2` | 1 424 | **611** (−57 %) |

`Endpoints.copySlot` passe de 48 à 2. `Rhythm.copyFrom` reste à 10 : sa capacité
est un **paramètre** de constructeur, correctement disqualifiée.

Deux trous trouvés en chemin : **une constante nommée défait tout le chemin des
comptes constants** — `malloc<i64>(MAX_ENDPOINTS as i64)` s'abaisse en
`Cast(Global)` et `static_array_count` n'accepte qu'un `IntLiteral` nu ;
`HirLocal::static_buf_count` a le même trou. Et `HirFieldExpr::origin` porte le
type **statique** du receveur, pas la classe déclarante, donc sous héritage un
même champ physique se clé différemment dans une méthode de base et dans une
sous-classe — d'où la disqualification en bloc de toute classe ayant une base ou
étant la base d'une autre.

Reste ouvert, et c'est maintenant le chantier principal :

1. **Les invariants de classe `count <= capacity`** — ce que la mesure désigne
   désormais : 601 sites lisent leur longueur et ne savent toujours pas borner
   leur index, parce que celui-ci est un champ scalaire séparé.
2. **Ne pas chercher le gain côté forme d'émission.** Fusionner les blocs de
   panique en un par fonction demanderait deux φ à ~24 entrées en moyenne et
   garderait `idx` et `len` vivants jusqu'au point de jonction : c'est de la
   pression de registres échangée contre des blocs, dans la passe qui coûte
   déjà 9 %.
3. `axle_matrix` n'accepte que `inline` / `file` : il ne sait pas mesurer un
   programme multi-crate, donc la comparaison HIR↔IR sur netaudit ne lui est pas
   accessible. À élargir avant de vouloir chiffrer ce qu'une passe a gagné sur
   ce programme.
4. Le découpage réduit l'inlining inter-unité de LLVM à `-O2`/`-O3`, compromis
   classique des CGU. Les corps `alwaysinline` sont protégés par réplication —
   sans elle le binaire rétrécit de 4,5 %, parce que des appels restent
   out-of-line là où le build mono-module inline. Le reste ne l'est pas, et
   aucun garde par code de sortie ne verrait cette régression : c'est de la
   qualité de code généré, pas du comportement.

Piste non explorée, sans rapport avec ce qui précède : LLD **en
processus**. `lldCOFF.lib` (3,0 Mo) et `lldCommon.lib` sont présents dans
`C:\LLVM-21\lib` et le dépôt n'en a aucune trace. Plafond du gain : les
78 ms de `link` moins les 41 ms de travail réel, soit ~37 ms de création
de processus. À mettre après le reste.

---

#### 6.9 Le plancher d'un binaire : 27 arêtes vers `std`, et rien ne bouge avant la dernière

Plancher mesuré, cible Windows x86-64, archives `release-libs` (celles qui sont
livrées) : **104 960** octets pour un `fn main() : i32 { return 0; }` dont
l'objet Axle fait 375 octets. `clang -O2` sur `hello.c`, même cible, même
toolchain : 111 104. L'écart au C n'est pas le sujet ; le sujet est ce qui
compose ces 105 Ko.

**Le mécanisme, lu dans la carte du linker et non supposé.**
`lld-link /verbose` sur cet objet vide donne la chaîne exacte :

```
Loaded axle_stdlib.lib(axle_runtime…cgu.0.rcgu.o)      for __axle_exit
Loaded axle_stdlib.lib(std…cgu.0.rcgu.o)               for std::sys::thread_local::destructors::list::register
Loaded axle_stdlib.lib(alloc…cgu.0.rcgu.o)             for alloc::raw_vec::handle_error
```

Trois faits que la version précédente de cette entrée n'avait pas :

1. **C'est `axle_stdlib.lib` qui fournit tout**, y compris le runtime : un
   staticlib embarque ses dépendances, et l'archive du runtime passée en second
   sur la ligne de liaison n'apporte aucun symbole (cf. §6.8). Un garde qui
   inspecterait `axle_runtime.lib` regarderait la mauvaise archive.
2. **« Un staticlib fusionne ses CGU en un objet unique » n'est vrai que sous
   LTO.** En `release-libs` (`lto = "thin"`), `axle_runtime` *est* un objet
   (`axle_runtime….axle_runtime.…-cgu.0.rcgu.o`) — d'où le tout-ou-rien. En
   `debug`, l'archive porte 2 515 objets et le linker n'en charge qu'une
   poignée ; les deux profils ne se raisonnent pas pareil, et c'est la
   configuration livrée qui décide. Ce qui reste vrai des deux côtés : l'archive
   compte des milliers d'objets au total, parce qu'elle embarque ceux de ses
   dépendances — seuls les CGU **du crate** sont fusionnés.
3. **Ce n'est donc pas « une classe » d'API mais un objet.** Lier `__axle_exit`
   charge l'objet entier, et *toutes* ses références indéfinies avec. La
   question n'est pas « quelle API `std` panique » mais « quelles arêtes sortent
   de cet objet ».

**La conséquence à dire avant de commencer : aucun octet ne bouge avant la
dernière.** Tant qu'une seule arête subsiste, l'objet tire `std` et le plancher
est le même. Un correctif qui en retire cinq se mesure sur la *liste*, pas sur
la taille — et une entrée qui ne le dirait pas ferait passer un travail correct
pour un travail sans effet.

**La liste**, `llvm-nm --undefined-only` sur l'objet `cgu.0` de
`release-libs/axle_runtime.lib`. **28 au départ, 5 aujourd'hui**, et le
plancher n'a pas bougé — c'est le comportement annoncé.

| Arête | État |
|---|---|
| `std::time::SystemTime::*`, `std::thread::sleep`, `std::process::{exit, abort}`, `std::io::stderr`, `std::env::{_var, _var_os}` | ✅ `ffi/os_time.rs`, `ffi/os_env.rs`, `diag.rs` |
| `std::fs::*`, `std::sys::fs::*`, `std::path::Path::is_dir`, `std::env::{current_dir, current_exe}`, les deux `alloc::wtf8` | ✅ `ffi/fs_shims/` sur syscalls bruts, deux blocs `sys` |
| `std::sys::thread_local::destructors::list::register` | ✅ `BlockCache` perd son `Drop`, `shared_cache`/`string_cache` drainent depuis `thread_teardown::run`. **Plus aucun thread-local du crate ne porte de glue de destruction** |
| `std::sys::random::hashmap_random_keys`, `std::hash::random::RandomState` | ✅ `hash::FxBuildHasher`, un hasher pour le crate |
| `std::time::Instant::{now, checked_add}` | ✅ fermée **avec** `parking_lot`. Le `Condvar` de `concurrency/sync/` prend un délai **relatif** (`SleepConditionVariableSRW` / `FUTEX_WAIT`), donc aucune horloge n'est lue. `polling` ne la portait pas, contrairement à ce que cette ligne disait : mesure intermédiaire, verrous remplacés et `polling` encore en place — les deux `Instant` avaient déjà disparu, les six `polling::*` étaient toujours là |
| `parking_lot::{raw_mutex, raw_rwlock, condvar}::*` (9 symboles) | ✅ `concurrency/sync/` — `Mutex` / `RwLock` / `Condvar` maison, tous `const`-constructibles (donc aucun `Once` rouvert), deux blocs `sys` : `SRWLOCK` + `CONDITION_VARIABLE` (kernel32) sur Windows, `futex(2)` sur unix. `parking_lot` quitte les dépendances d'`axle_runtime`. `WaitOnAddress` écarté : sa DLL d'API-set n'a pas toujours d'import library sous `windows-gnu`. `SYS_futex` étant Linux-only et `libc::PTHREAD_*_INITIALIZER` publiquement inaccessible sur apple (libc 0.2.189, déplacé sous `src/new/apple/…` derrière un `pub(crate) use`), l'unix non-Linux prend le même primitif avec une sieste bornée à la place du park — correct (tout waiter reboucle sur sa condition), moins efficace, et **exécuté nulle part** |
| `std::io::error::Error::new` | l'API `io::Result` de `polling`, dans `io_poller::{arm, rearm}` |
| `std::sys::sync::once::futex::Once::call` | ✅ Deux des trois n'avaient pas besoin d'initialisation paresseuse — `HashMap::with_hasher` et les `Mutex`/`RwLock` de `parking_lot` sont `const`, donc `mutex::KEYS` et `registry` sont des `static` construits à la compilation, et une map vide n'alloue rien. Seul `offload::POOL` en a besoin (le démarrer lance quatre threads) : verrou tenu **à travers** `Pool::start`, sinon deux appelants concurrents démarrent deux pools et le perdant laisse quatre workers garés sur une file inatteignable |
| `std::thread::local::panic_access_error` | ✅ `with_tasks<R> -> Option<R>` (+ `thread::file_into_tasks` pour les appelants qui n'écrivent que) **et** `io_poller::with_poller<R> -> Option<R>` |
| `polling::{Poller, iocp}::*` (6 symboles) | gardée sciemment : réécrire IOCP à la main est du risque Windows sans gain d'octets |
| `alloc::{handle_alloc_error, raw_vec::handle_error}` | atteint depuis toute croissance de `Vec`/`String`/`HashMap` du crate. Fermer demande des conteneurs faillibles `no_std`, pas une ligne |
| `alloc::sync::Arc::drop_slow` ×2 | `Arc<OffloadSlot>`, `Arc<Pool>`, `os_thread::Payload` — réellement partagés entre threads |
| `alloc::fmt::format::format_inner` | ✅ `stackfmt::StackStr`, sorti de `diag.rs` plutôt que réécrit. Un piège trouvé par un test rouge contre la première version : ajouter une ellipse à un tampon qui a tronqué est un no-op — un tampon qui a jeté des octets est par définition plein — donc le marqueur s'écrit **par-dessus** la queue, en reculant sur une frontière de caractère |
| `alloc::ffi::c_str::to_string_lossy` | ✅ et **sans changement de comportement**, contrairement à ce que l'entrée proposait. `push_lossy` reproduit `from_utf8_lossy` exactement — un `U+FFFD` par séquence invalide, **la queue toujours imprimée** — en écrivant droit dans le tampon de sortie. Un décodeur qui s'arrêterait à la première mauvaise séquence perdrait le reste d'une ligne, et `bytesToString` sur des octets arbitraires est un chemin réel. **Le décompte de l'entrée était faux** : 2 sites de production, tous deux dans `printf.rs` ; `axle_native_throw` et `axle_register_exception_class` utilisaient déjà `to_str()` |

**Le diagnostic de `panic_access_error` était faux deux fois**, et la correction
est ce qui rouvre l'arête si on l'oublie.

D'abord le compte : `TASKS` en portait **4** des 5. Le cinquième était `POLLER`
(`io_poller::wait_ready`), qui ne touche jamais la table de tâches. Séparés par
une sonde jetable — router `with_tasks` par `try_with` en abandonnant dans le
bras d'erreur, signature inchangée : 5 → 1, et le survivant était bien celui du
poller.

Ensuite le mécanisme, qui n'est pas de la glue TLS du tout. `TASKS`, `POLLER` et
`EVENTS` sont des `thread_local!` `const`, sans destructeur, donc en stockage
*eager* : leur accesseur est infaillible, et le désassemblage montre un
`_tls_index` direct sans vérification d'état. Ce qui survit est le bras `Err` de
`LocalKey::with` : quand le `R` de la closure porte une **niche** que
l'optimiseur ne peut pas décharger (une enum comme `Consumed`, un
`io::Result<usize>`), l'aller-retour par `Result<R, AccessError>` laisse une
comparaison vivante sur cette niche et le bras avec. D'où 5 sites sur des
dizaines de `.with`, et d'où `RESUMING` / `PARK_DEP` — qui rendent un `i64` —
intacts quel qu'en soit le nombre d'appels. **Tout futur `LocalKey::with` dont
la closure rend un type à niche rouvre l'arête.**

La sortie retenue est `Option<R>` aux deux accesseurs, avec un repli décidé
appel par appel : les dix-neuf appelants qui n'écrivent que passent par un seul
`thread::file_into_tasks` (un effet non classé laisse sa poignée **absente**, et
tout verbe consommateur répond à une clé absente par un `IllegalStateException`
— la panne est bruyante là où un programme peut l'attraper, jamais un park qui
ne finit pas) ; les consommateurs répondent bruyamment (`Missing`, `Unknown`) ou
conservativement dans une direction écrite au site (`axle_future_cancel` rend
`None` : il **fuit plutôt que de double-libérer**).

**Piège de méthode, à lire avant tout A/B.** Reconstruire `-p axle_runtime`
seul rend une preuve par mutation **silencieusement inopérante** : le lien
résout tout depuis `axle_stdlib.lib`, qui embarque sa propre copie de l'objet
runtime. Rien n'échoue, rien ne rougit, la mutation n'atteint simplement jamais
le binaire. `cargo build -p axle_runtime -p axle_stdlib` est le minimum.

**La réserve unix vaut maintenant pour deux seams.** `concurrency/sync/sys_unix.rs`
rejoint `fs_shims` : `check_platform_cross.sh` fait un `cargo check`, pas une
exécution, donc le mutex futex, le rwlock futex et l'arithmétique de délai du
`FUTEX_WAIT` n'ont jamais tourné. Le gate compile bien le fichier — vérifié en y
plaçant une erreur de type, rejetée puis retirée — mais compiler n'est pas
exécuter. Et le repli unix-non-Linux n'est atteint par **aucun** gate : il n'y a
pas de cross-check macOS/BSD dans la suite, donc ce bras n'est ni exécuté ni même
compilé quelque part. C'est la moitié Windows que les tests et le corpus
exercent.

**`axle_stdlib` dépend toujours de `parking_lot`** (`collections.rs`,
`concurrent.rs`, `net.rs`). C'est un autre objet, hors de la mesure de cette
entrée, qui porte sur le CGU d'`axle_runtime`.

**Deux réserves sur `fs_shims`.** Le bloc `sys` unix est *vérifié à la
compilation seulement* — `check_platform_cross.sh` fait un `cargo check`, pas
une exécution — donc `stat`/`opendir`/`readlink` et le masquage `S_IFMT` n'ont
jamais tourné ; les tests et les samples exercent la moitié Windows. Et
`current_exe` répond « indisponible » hors Linux : `/proc/self/exe` n'existe pas
sur macOS, et un repli sur `argv[0]` ment plus qu'il n'aide.

**Le garde, et il vient en dernier.** Un `check_no_std_in_runtime_leaf.sh`
interdisant `std::{env, fs, io, time, process, thread}` en production
d'`axle_runtime` hors seams déclarés ne peut être ajouté qu'une fois la liste
vide — posé plus tôt il rougirait sur vingt sites légitimes et serait désactivé.
La mesure qui l'accompagne : relier le même objet vide de 375 octets contre
`release-libs` et lire la taille.

**La sortie alternative est bloquée, et le blocage est vérifiable en deux
commandes.** `panic_immediate_abort` recompilerait `std` sans son rapport de
panique et couperait les ~99 Ko d'un coup — mais il exige `-Z build-std`, donc
nightly, et :

```
rustc +1.92.0 --version --verbose | grep LLVM   # LLVM version: 21.1.3
rustc +nightly --version --verbose | grep LLVM  # LLVM version: 22.1.6
```

`rust-toolchain.toml` épingle 1.92.0 précisément parce que son LLVM doit
correspondre au LLVM 21 contre lequel Axle lie : c'est ce qui rend le bitcode
LTO d'`axle_runtime` consommable par le lien inkwell/lld-21. Construire les
staticlibs sous nightly produirait du bitcode LLVM 22 pour un lien LLVM 21 —
exactement la divergence que l'épinglage existe pour empêcher.

Ce qui rouvrirait la piste : un nightly daté dont le LLVM est encore 21 (les
nightlies autour du point de branchement de 1.92), au prix d'une date figée dans
la CI qui périme sans rien dire ; ou la montée d'Axle à LLVM 22, qui est un autre
chantier. Aucune des deux n'est un détour.

**Donc la liste ci-dessus est le chemin**, et pas un des deux chemins. Ce n'est
pas une aggravation : le sevrage est ce qui réduit réellement la dépendance,
`panic_immediate_abort` n'en aurait retiré aucune ligne.

#### 5.8 Scalar-optimisation transform follow-ups

The post-check scalar optimisers (`self_tail_call`, `licm`, `cse`,
peephole) landed conservatively; each leaves a documented "not wired"
edge worth a future increment. Docs:
[`transforms/tail-call-tre.md`](../docs/sema/transforms/tail-call-tre.md),
[`licm.md`](../docs/sema/transforms/licm.md),
[`cse.md`](../docs/sema/transforms/cse.md).

- **TRE** — handles only *direct* self-recursion with by-value scalar
  params. Open: mutual tail-recursion (needs an SCC over the call graph);
  non-tail self-calls left as recursion; non-scalar params (would need the
  per-iteration drop/refcount machinery to be re-runnable).
- **LICM** — hoists a whole top-level `let x = <invariant>` binding, an
  invariant subexpression buried inside a larger still-variant term
  (synthesised temp + in-place rewrite, via `LocalMinter`), and a call to
  a function proven pure (`memory(none)`) + non-throwing. Open: non-scalar
  invariants (gated on drop-order reasoning); invariance through pointer
  stores (needs alias analysis).
- **CSE** — intra-block only, pure non-trapping arithmetic. Open:
  inter-block CSE across a control-flow merge (needs liveness across block
  boundaries); div/mod candidates (gated on a trap-position analysis).
- **Peephole** — the `x % 1` / `c ? x : x` collapses are purity-gated to
  literal/local/param/`this` leaves. Open: extend the purity oracle to
  recognise more provably-pure subtrees (e.g. a call to a `purity`-stamped
  `nofree`/`readnone` function) so the collapse fires on them too.

These are throughput wins, not correctness gaps — each is sound by
omission today.

#### 15.9 Perf opportunities catalogue (sprint-02 PERF_AUDIT)

Source : sprint-02 perf audit (git history) — opportunities + LLVM
attributes missing + HIR optimisation passes, with a prioritised
plan ordering ~30 opportunities by gain / cost ; the top-line items already
land in §6.3 / §6.4 here, but the long tail (escape→TBAA,
loop-unroll heuristics, partial inlining, branch hinting from
profile data) deserves a dedicated tracking pass when -O0 perf
work resumes.

---

#### 6.10 La densité d'une hiérarchie de classes est laissée sur la table

`field_layout` ne permute plus **aucun** des deux bouts d'une arête
d'héritage : une méthode de base adresse ses champs via la disposition de
la base et tourne sur une instance dérivée, donc deux permutations
indépendantes plaçaient un champ hérité à deux offsets (miscompile
silencieux, corrigé — garde
`compile_pass/oop/inherited_field_write_survives_the_return.axle`).

Le prix est le rembourrage : toute classe d'une hiérarchie est disposée
telle que déclarée. La densité se récupère sans rouvrir le bug en
permutant les champs **propres** de la dérivée tout en épinglant le
préfixe hérité sur la disposition de la base — ce qui demande que
`slots_for` prenne un préfixe imposé et que la base soit traitée avant
ses dérivées (un tri topologique sur `base`). Ni mesuré ni chiffré ici :
l'entrée existe pour que la conservativité soit un choix visible plutôt
qu'un oubli.

---

