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
  ships (`hir_passes/redundancy/cse`); open: memory-read CSE behind an invalidation
  table, and cross-block / dominator-based CSE (→ GVN, needs liveness
  across block boundaries).
- **LICM — beyond top-level invariants** (§B.1). Scalar top-level
  `let x = <invariant>` hoisting, an invariant **sub-expression** spliced
  out of a larger still-variant term (a synthesised preheader temp via
  `LocalMinter`, staying inside the `trivial_leaf_children` family so no
  `Call` / `Field` / `Index` / `Match` boundary is ever crossed), and a
  `Call` to a function proven pure (`memory(none)`) + non-throwing all
  ship (`hir_passes/loops/licm`); open: `ForIn`, and invariance through pointer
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
  (as `positive_range` does for the divisor's signed UB guard) closes it. A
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

**Le linker est hors de cause**, et l'est davantage depuis qu'il tourne dans
le processus du compilateur plutôt que derrière un `lld-link.exe` à lancer.
L'archive `axle_runtime.lib` que la ligne de commande passe en second n'apporte
par ailleurs **aucun** symbole que `axle_stdlib.lib` ne définisse déjà (12 386
sur 12 386 en doublon, `llvm-nm --defined-only` comparés par `comm`) — mais les
archives se lisent paresseusement, alors la retirer ne rend presque rien. C'est
de l'hygiène de ligne de commande, pas un levier ; qui la retire ne doit rien
promettre.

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
4. **Un cinquième des refus paraissait n'être localisable par rien, et c'était
   l'instrument.** `len_source` dépose ses verdicts sans nœud (« no local in this
   function carries a known element count ») : ils concluent sur une fonction
   entière. `distinct_sites` ne comptait que les nœuds et rendait donc 0 pour
   eux, ce qui se lit comme « ces refus ne désignent aucun endroit » alors que
   seul le localisateur fin manquait. Un verdict sans nœud est désormais placé
   par sa fonction, et `decision_json` imprime les deux localisateurs — la
   ligne est lisible, et un verdict qui ne porte ni l'un ni l'autre ne compte
   toujours pour rien, parce qu'il est réellement impossible à situer.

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

---

#### 6.9 Le plancher d'un binaire : ce qui reste après le sevrage

Le plancher est tenu par `panic = "immediate-abort"` sur les quatre archives
(`tools/build-libs.sh`), qui retire le rapport de panique de `std`. Ce qui suit
est ce que ce levier **ne** couvre pas.

**La mesure, et son piège.** L'unité est l'**objet**, pas l'archive :
`axle_stdlib.lib` embarque `polling`, `ring`, `rustls` et `axle_reactor`, dont
les arêtes vers `std` sont réelles mais ne sont pas les siennes. C'est l'objet
`axle_stdlib…cgu.0` qu'il faut lire, ce que fait
[`tools/perf/std_edges.sh`](../../tools/perf/std_edges.sh). Et rien ne bouge
avant la **dernière** arête : un correctif qui en retire cinq se mesure sur la
*liste*, jamais sur la taille.

Second piège, plus coûteux : reconstruire `-p axle_runtime` seul rend toute
preuve par mutation silencieusement inopérante — le lien résout tout depuis
`axle_stdlib.lib`, qui embarque sa propre copie de l'objet runtime. Rien
n'échoue, rien ne rougit, la mutation n'atteint jamais le binaire.
`-p axle_runtime -p axle_stdlib` est le minimum.

**État par objet** : `axle_runtime` **0**, `axle_stdlib` **0**,
`axle_reactor` 3 (`io::Error::new`), `polling` 52, `axle_tls` 42 puis
`rustls` 35. Le cliquet
[`axle_internal_lint` `std-in-runtime-leaf`](../../crates/7-dev/axle_internal_lint/src/passes/no_std_in_runtime_leaf.rs)
tient le runtime, sans allowlist. Il vient sur la stdlib quand la liste
ci-dessous tombe, pas avant : posé aujourd'hui il serait rouge à l'arrivée et
désactivé dans la semaine.

**Ce qui reste côté `axle_runtime`, et qui n'est pas du `std` :**

| Arête | Ce qu'il faudrait |
|---|---|
| `alloc::{handle_alloc_error, raw_vec::handle_error, RawVec::grow_one}` | atteint depuis toute croissance de `Vec`/`String`/`HashMap`. Fermer demande des conteneurs `no_std` faillibles — ~75 `Vec<`, 113 `String`, 21 `HashMap`, 8 `VecDeque`, concentrés dans `concurrency/`. C'est ce qui rendrait le `no_std` atteignable **sans nightly** |
| `alloc::sync::Arc::drop_slow` | `Arc<OffloadSlot>`, `Arc<Pool>`, `os_thread::Payload` — réellement partagés entre threads |

**Trois raisons seulement de rester en Rust**, et aucune n'est la plateforme —
`@target(os = …)` la couvre :

* **L'UTF-16 de Windows.** L'environnement et la ligne de commande y vivent en
  UTF-16, et seules les entrées `W` les lisent sans perte. Axle ne marshalle
  pas l'UTF-16, donc `env` et `argv` gardent une couture Rust.
* **L'agrégat de disposition C.** `posix_spawn_file_actions_t`, `STARTUPINFOW`
  sont des structs passés par pointeur ; Axle permute la disposition de ses
  propres champs et n'a pas de `sizeof` d'un type étranger. Avec `bufferAddr`
  qui ne prend qu'un `i8[]` — donc pas de `char *const argv[]` constructible —
  c'est ce qui épingle le spawn en Rust.
* **L'état global mutable.** Le seuil de niveau de `system/log.rs`. La langue
  n'a pas de global écrivable — entrée ouverte de `features.md`.

Et deux du côté runtime, signalées et non comblées : `register_io` n'a **pas**
de spelling C-ABI (donc tout l'async de `net/` est épinglé en Rust), et un
`Future` calculé sur un worker d'offload ne peut pas produire sa valeur en Axle.

**`os_env` n'est pas la couture d'`env`.** `sys/env.rs` est le plus gros bloc
restant après `net/`, et le réflexe — le router vers `axle_runtime::os_env` —
est faux : cette couture est bornée à des noms ASCII lus **avant qu'un second
thread existe**, parce que `setenv` libère la chaîne qu'un lecteur tient
(`axle_internal_lint` `env-read-is-not-primed` tient cette précondition). La surface
`getProperty` / `setProperty` est arbitraire, appelée à tout moment, et **porte
un écrivain**. Elle demande sa propre couture, avec son verrou ou un modèle
d'instantané documenté — une décision de conception, pas un routage.

**La contrainte vivante laissée par la fermeture de
`std::thread::local::panic_access_error`**, parce qu'elle se rouvre sans bruit :
`TASKS` et consorts sont des `thread_local!` `const`, sans destructeur, donc en
stockage *eager* — leur accesseur est infaillible. Ce qui faisait vivre l'arête
est le bras `Err` de `LocalKey::with` : quand le `R` de la closure porte une
**niche** que l'optimiseur ne peut pas décharger (une enum, un
`io::Result<usize>`), l'aller-retour par `Result<R, AccessError>` laisse une
comparaison vivante sur cette niche et le bras avec. **Tout futur
`LocalKey::with` dont la closure rend un type à niche rouvre l'arête** — la
sortie retenue est un `Option<R>` à l'accesseur.

**Trois seams ne sont vérifiés qu'à la compilation.**
`concurrency/sync/platform/unix.rs`, `ffi/fs_shims/` et `ffi/os_env.rs` :
`check_platform_cross.sh` fait un `cargo check`, pas une exécution, donc le
mutex futex, le rwlock futex, l'arithmétique de délai du `FUTEX_WAIT` et le
masquage `S_IFMT` de `stat`/`opendir`/`readlink` n'ont jamais tourné sous ce
gate. Le repli unix-non-Linux n'est atteint par **aucun** gate : il n'y a pas
de cross-check macOS/BSD dans la suite, donc ce bras n'est ni exécuté ni même
compilé quelque part.

**Le reactor écrit à la main n'est pas un levier de taille.** Retirer
`polling` et `axle_reactor` des archives — A/B fait par `llvm-ar d` plus un
objet C muet — laisse le binaire **au même octet près**. Leur code n'est même
pas dans l'image : `/OPT:REF` l'a déjà jeté, et il n'y a ni chaîne `Afd`, ni
`epoll`, ni import `ws2_32`. Un epoll/IOCP `no_std` à la main (~2 400 lignes
dont l'essentiel est l'interface NT non documentée) est un prérequis lointain
du `no_std`, jamais une réponse à la taille.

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

#### 6.11 Le LTO inter-langage : inliner le cache d'allocation dans le code utilisateur

**Ce qui est déjà inliné, et n'a pas besoin du LTO.**
`axle_runtime/build.rs` porte `NATIVE_IR_LEAVES` : chaque entrée est un fichier
Rust compilé **seul** en IR, qu'`axle_codegen` plie dans le module utilisateur
en `available_externally`. C'est par fonction, donc sans couplage de version
LLVM. Vérifié à `-O2` : `axle_shared_alloc` n'est plus un `declare`, son corps
est inliné. Le gate est `-O ≥ 1` (`pipeline.rs::import_native_ir`) — une
lecture faite à `-O0` conclut à tort que rien n'est inliné.

**La frontière que ce mécanisme ne peut pas franchir.** L'en-tête de
`mem/recycle/shared_cache.rs` la nomme : le cache thread-local ne peut pas être un
leaf, parce qu'un `thread_local!` de crate porte un symbole mangué avec le hash
du crate — compilé isolément, le leaf en nommerait un **autre** que celui du
staticlib lié. Deux caches, corruption. D'où les deux symboles `#[no_mangle]`
`axle_shared_cache_{alloc,free}` et un appel hors ligne délibéré.

**Ce que le franchir vaut.** Prototypé à la main sur
`tests/bench/memory/shared_rc_micro` (5 M allocations `shared` avec
retain/release réels), sortie identique :

| variante | temps | taille |
|---|---|---|
| sans LTO | 46,2 ms | 118 272 |
| **avec LTO** | **36,0 ms (−22 %)** | **24 576** |

C'est un **plafond** : le bench est saturé en allocation. Sur `voxel`, qui ne
l'est pas, l'effet serait proche de zéro — le levier vise le code alloc-bound,
pas le programme moyen.

**Et sur un vrai programme, il ne rapporte peut-être rien.** `voxel` à `-O2`
laisse 35 symboles indéfinis vers le runtime, et
`axle_shared_cache_{alloc,free}` **n'en font pas partie** : il n'alloue pas de
`Shared` sur ses chemins chauds. Le gain ci-dessus lui est étranger. Ce qu'il
appelle vraiment, par nombre de sites : `axle_panic_oob` 1432 et
`axle_panic_msg` 368 — mais ce sont des **trappes froides**, qui coûtent de la
taille (§6.8) et pas du temps — puis `axle_string_pool_free` 366,
`axle_has_exception` 160, `__axle_runtime_huge_free` 145.

**Le motif que ça révèle, et qui ferme la porte aux demi-mesures.** Des trois
derniers, deux sont bloqués par la même chose que le cache :
`axle_string_pool_free` tient un `CACHE.with(…)` et `axle_has_exception` un
`CURRENT_EXCEPTION.with(…)`. Ce n'est pas une coïncidence : **ce qui reste
chaud derrière la frontière l'est parce que c'est un cache ou un slot par
thread**, et le `thread_local` est exactement ce qui interdit d'en faire un
leaf. L'ensemble « encore chaud » et l'ensemble « hors de portée des leaves »
sont le même. On ne grignote pas ce mur en ajoutant des leaves.

La seule exception est `__axle_runtime_huge_free`, qui ne touche aucun TLS et
pourrait être un leaf — mais son corps se réduit sous Windows à
`if (p) free(p)`, donc l'inliner sur 145 sites échange de la taille de code
contre un gain de temps que **rien ne chiffre** : le profil instrumenté — le
défaut sur les deux plateformes, `profile/instrumented.rs` — pose ses crochets
sur les fonctions Axle (`prof_hooks.rs`, appelé depuis `emit_body`), donc la
charge d'un appel de feuille runtime reste chez son appelant et n'est jamais
séparée ; et le chemin échantillonné qui la séparerait demande une session ETW
élevée sous Windows. Un troc à l'aveugle contre ce que §6.8 identifie comme le
coût dominant : à ne pas faire sans une mesure qui le chiffre.

**Ce qui est en place.**
[`import_bitcode_as_available_externally`](../../crates/3-codegen/axle_codegen_kernel/src/link.rs)
prend un blob bitcode entier et le plie en `available_externally`, globales
comprises. `available_externally` **et pas** une fusion verbatim suivie
d'`internalize` : les deux passent le lien, une seule est correcte. Internaliser
donne au module utilisateur sa propre copie de l'état du runtime à côté de celle
de l'archive — le thread-local du cache de blocs avec — et deux caches sur un
thread n'est ni une erreur de lien ni un plantage : les blocs migrent en
silence et le teardown n'en draine qu'un.

Deux pièges payés en route, gardés parce qu'ils se represcrivent seuls. Le
relabel ne traitait que les **fonctions** : un leaf d'un fichier ne porte pas de
globale à initialiseur, un crate entier si, et la première tentative est morte
sur `duplicate symbol: axle_runtime::RUNTIME_BITCODE`. Et le bitcode est
**délimité par sa longueur**, aligné sur quatre octets : ses zéros de fin sont
du padding, pas un terminateur. Lui en ajouter un décale la longueur et donne
`Invalid bitcode signature` — un message qui ressemble à une incompatibilité de
version sans en être une.

**Reste à construire :** la source du bitcode (livrée à côté des archives, dans
la **même** compilation pour qu'elle ne puisse pas dériver), son chargement
depuis `AXLE_LIB_DIR`, et l'appel dans `prepare_user_module` — l'architecture
s'y prête, elle fusionne déjà le bitcode de la stdlib et importe déjà les
leaves. Trois questions restent ouvertes, et deux sont des mesures :

* **Le coût en temps de compilation** de fusionner 39 644 lignes d'IR dans
  chaque module à `-O ≥ 2`.
* **L'effet sur un vrai programme.** Voxel ne touche pas le cache ; le gain
  mesuré est un plafond obtenu sur un microbench saturé en allocation.
* **Un cinquième artefact livré, avec un mode de panne inédit.** Une release
  qui oublie le `.bc` compile, lie et tourne — sans LTO. Les quatre archives
  échouent bruyamment à `RuntimeLibNotFound` ; celui-ci ne dit rien.
  `check_staticlib_set_is_complete.sh` tient quatre stems, pas cinq.

*Gap d'outillage bloquant la deuxième mesure :* `--emit bitcode` ne porte pas
la stdlib Axle fusionnée — un programme appelant `std::sys::process::argc`
échoue au lien sur `__axle_stdlib_process_argc`. Tant qu'il tient, l'effet sur
voxel ne se mesure qu'en ayant implémenté le reste, ce qui est l'ordre inverse
du bon.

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

### 119. Un `Shared<T>` qui ne franchit aucun fil paie quand même le chemin partagé 🟡

**Le fait.** `new shared Cell(i)` dans une boucle, dont le `Shared<Cell>` ne
quitte pas l'itération et ne franchit aucun fil, est quand même abaissé sur
l'allocateur partagé : `axle_shared_alloc`, un compteur de références à deux
mots, la paire inc/dec, et `axle_shared_dealloc` sur la branche à zéro.
`hir_analyses::thread_locality` prouve déjà, par classe, qu'aucune instance ne
franchit un fil, et en tire des compteurs non atomiques
(`RefcountAtomicity::Plain`) ; ce fait n'atteint pas le choix de l'allocateur,
qui reste le chemin partagé.

**Ce que LLVM en fait, et pourquoi ça ne suffit pas.** À `-O3` le pipeline
replie `axle_shared_cache_alloc` (elle est `available_externally`) et le corps de
la boucle devient : allocation depuis le cache de classes de taille, deux
`store atomic … monotonic`, un store de longueur, un store de la charge utile,
la libération vers le cache — l'objet naît et meurt dans le même bloc de base
sans que son adresse s'échappe. C'est exactement la forme que LLVM **élide
entièrement** sur le chemin possédé (`new T()` / `malloc<T>(n)`), et qu'il ne
peut pas élider ici : l'allocateur partagé est un `declare` opaque dans le
module final, choisi opaque pour être appelable depuis plusieurs fils. **Le prix
n'est donc pas la sûreté du compteur, c'est l'élision d'allocation** — plus deux
stores atomiques par instance, là où le chemin possédé n'en émet aucun.

**Mesure** : `p27_shared_local_no_escape.axle` — 1000 tours, un `Cell` d'un
`i32`, aucun partage. La boucle de l'IR final porte encore l'allocation et la
libération.

**Pour le fermer** : un fait d'échappement **inter-fils** — ce `Shared<T>`
atteint-il un `spawn`, un `await`, un champ qu'un autre fil lit, ou sort-il de la
fonction ? `escape_promote` répond déjà à une question voisine pour un autre
consommateur, et c'est le bon endroit pour le verdict. La correction n'est pas
« changer d'allocateur » : c'est **changer le tier** d'un `Shared<T>` local, donc
un fait stampé que le lowerer de `new shared` lit (CONV-001), pas un choix
d'émission.

**Garde** : un `compile_pass` sur `p27` doublé d'un test d'IR — aucun
`axle_shared_alloc` dans un module où aucun `Shared<T>` ne franchit un fil. Le
compteur `--alloc-stats` ne voit pas ce chemin (il instrumente le module de
l'utilisateur, pas le cache du runtime) : la moitié IR est la seule qui rougisse.

---

#### 95. Aucune mesure de dérive du tas dans la durée

Le slot `#[global_allocator]` est pris, et pour une raison écrite : `axle_runtime` y
installe `global_alloc::LibcAlloc` afin qu'il n'y ait qu'un allocateur pour tout
le processus — le tas d'Axle passe déjà par libc, et un bloc qui traverse la
frontière FFI entre deux allocateurs est un free mal apparié — et pour ne pas
traîner le chemin de report de panique de std dans chaque binaire (cf. §6.9).
Les recycleurs (`string_cache`, `shared_cache` sur `block_cache`) changent la
*fréquence* des appels à ptmalloc sans changer l'allocateur derrière. Est-ce que
le RSS dérive sur un `tests/http_server/` tenu des heures ? Rien dans l'arbre ne
l'enregistre : `tests/http_server/` lit un pic sur une course courte, et un pic
n'est pas une dérive.

**Toute réponse doit garder un seul allocateur pour le processus.** Un second
rouvre le free mal apparié que `global_alloc.rs` existe pour fermer — ce qui
disqualifie la forme « poser jemalloc dans `#[global_allocator]` », puisqu'elle
laisse le `malloc` émis par codegen sur libc et déplace le seul tas de Rust.

**Garde qui le tiendrait fermé** : `crates/4-runtime/axle_runtime/tests/allocator_stability.rs`
— une charge qui alloue et libère selon une distribution stable, RSS échantillonné
dans la durée, et un plafond de dérive.
