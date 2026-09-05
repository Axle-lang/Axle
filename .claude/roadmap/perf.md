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

#### 6.9 Le plancher d'un binaire : le reactor est lié dans un programme qui n'a pas de socket

Plancher mesuré, cible Windows x86-64, archives `release-libs` (celles qui sont
livrées) : **104 960** octets pour un `fn main() : i32 { return 0; }` dont
l'objet Axle fait 375 octets. `clang -O2` sur `hello.c`, même cible, même
toolchain : 111 104. L'écart au C n'est pas le sujet ; le sujet est ce qui
compose ce plancher.

**Ce chiffre est à re-mesurer**, et il montera. Il a été pris avec
`/ENTRY:main`, qui faisait du `main` Axle le point d'entrée du *programme* et
sautait donc le démarrage et l'extinction du CRT — dont le `atexit` par lequel
`axle profile` écrit son dump et par lequel `stdout` est vidé. La ligne de lien
passe désormais par `mainCRTStartup`, qui les exécute, et le prix est le
démarrage du CRT dans chaque binaire. Le mécanisme, pas la mesure : lier le
même objet vide contre `release-libs` et relire la taille est ce qui donne le
nouveau plancher.

**Le mécanisme, lu dans la carte du linker et non supposé.**
`lld-link /verbose` sur cet objet vide donne la chaîne exacte :

```
Loaded axle_stdlib.lib(axle_runtime…cgu.0.rcgu.o)      for __axle_exit
Loaded axle_stdlib.lib(std…cgu.0.rcgu.o)               for std::sys::thread_local::destructors::list::register
Loaded axle_stdlib.lib(alloc…cgu.0.rcgu.o)             for alloc::raw_vec::handle_error
```

Trois faits qu'il faut avoir en tête avant toute mesure :

1. **C'est `axle_stdlib.lib` qui fournit tout**, y compris le runtime : un
   staticlib embarque ses dépendances, et l'archive du runtime passée en second
   sur la ligne de liaison n'apporte aucun symbole (cf. §6.8). Un garde qui
   inspecterait `axle_runtime.lib` regarderait la mauvaise archive.
2. **« Un staticlib fusionne ses CGU en un objet unique » n'est vrai que sous
   LTO.** En `release-libs` (`lto = "thin"`), `axle_runtime` *est* un objet
   (`axle_runtime….axle_runtime.…-cgu.0.rcgu.o`) — d'où le tout-ou-rien. En
   `debug`, l'archive porte des milliers d'objets et le linker n'en charge
   qu'une poignée ; les deux profils ne se raisonnent pas pareil, et c'est la
   configuration livrée qui décide.
3. **Ce n'est donc pas « une classe » d'API mais un objet.** Lier `__axle_exit`
   charge l'objet entier, et *toutes* ses références indéfinies avec. La
   question n'est pas « quelle API `std` panique » mais « quelles arêtes sortent
   de cet objet ».

**La conséquence à dire avant de commencer : aucun octet ne bouge avant la
dernière.** Tant qu'une seule arête subsiste, l'objet tire `std` et le plancher
est le même. Un correctif qui en retire cinq se mesure sur la *liste*, pas sur
la taille — et une entrée qui ne le dirait pas ferait passer un travail correct
pour un travail sans effet. L'instrument est
[`tools/perf/std_edges.sh`](../../tools/perf/std_edges.sh), qui compte par objet
et nomme les fonctions ; son en-tête porte le même avertissement, parce que
c'est là qu'on le lit au moment de conclure.

**État mesuré** (objets propres, profil `release-libs`) : `axle_runtime` **0**,
`axle_stdlib` **0**. Les deux archives dont ce dépôt écrit le code ne nomment
plus `std`.

**Et le plancher n'a pas bougé d'un octet** — hello world pèse toujours
114 176 octets. Ce n'est pas un démenti de la règle « seule la dernière arête
paie » : c'est que la liste à vider n'était pas celle qu'on comptait.

**La fermeture transitive du lien, mesurée** (objets réellement chargés pour un
`fn main` qui imprime une ligne) : **33 objets**, dont `polling` 16,
`axle_reactor` 7, `axle_runtime` 1, puis `std`, `core`, `alloc`,
`rustc_demangle`, `panic_abort`, `hashbrown`, `compiler_builtins`.

La chaîne, symbole par symbole :

1. l'objet utilisateur demande `__axle_exit` et `axle_printf_s` → charge
   l'unique objet d'`axle_runtime` (**0 arête `std`**) ;
2. cet objet nomme `axle_reactor_{arm,disarm,forget_dropped,has_armed,rearm,`
   `teardown,wait}` **sans condition** — `io_poller` traverse la frontière C
   par symbole — → charge 7 objets d'`axle_reactor` (**0 arête `std`** depuis
   que ses trois accès TLS passent par `try_with`) ;
3. ceux-ci nomment `polling::Poller::wait` et
   `polling::iocp::Events::with_capacity` → chargent 16 objets de `polling` ;
4. **`polling` nomme `std` 17 fois dans un seul de ses objets**, et c'est là
   que l'unité `std` entre, avec le hook de panique, le lecteur de backtrace
   et `rustc_demangle`.

Autrement dit : le sevrage du code de ce dépôt est terminé, et ce qui reste est
une **dépendance Rust externe tirée par une référence dure**. Vider les
archives `axle_reactor.lib` et `axle_tls.lib` ne change rien — `axle_stdlib.lib`
les embarque, donc le reactor entre par elle.

| Archive | Arêtes `std`, par objet |
|---|---|
| `axle_runtime` | **0** |
| `axle_stdlib` (objet propre) | **0** |
| `axle_reactor` (objet propre) | 6, puis `polling` 52 |
| `axle_tls` (objet propre) | 42, puis `rustls` 35 |

**Ce qu'il reste à faire, et ce n'est plus du sevrage mais de la ligne de liaison.**

Ce qu'il reste à faire pour que le plancher bouge, et c'est une question de
**ligne de liaison**, plus de sevrage : `axle_runtime` référence
`axle_reactor_{arm,disarm,forget_dropped,has_armed,rearm,teardown,wait}` en
symboles indéfinis dans son objet, donc l'archive du reactor est chargée
inconditionnellement. Tant qu'elle l'est, `polling` et `std` le sont aussi, et
les zéros ci-dessus ne se voient pas.

Les deux formes de réponse, et elles ne coûtent pas la même chose :

* **Rendre la référence faible ou indirecte** — une table de fonctions que le
  runtime lit et qu'un programme utilisant `net` remplit, plutôt que sept
  symboles nommés à l'édition de liens. Le coût est un appel indirect sur le
  chemin d'E/S asynchrone, où il se perd dans le syscall.
* **Ne passer l'archive que si le programme la référence** — décidé au moment
  où le compilateur construit la ligne de liaison. Se heurte à
  `check_staticlib_set_is_complete.sh`, qui tient aujourd'hui que toute ligne
  nomme les quatre archives ; ce garde existe parce qu'un sous-ensemble
  arbitraire échouait à `RuntimeLibNotFound`, et il faudrait qu'il tienne
  « la ligne nomme les archives que le programme référence » à la place.

Mesure : `llvm-nm -u` sur l'objet propre de chaque archive de
`target/release-libs/`, et la taille de `hello.exe` construit avec
`AXLE_LIB_DIR` pointant dessus.

**Ce que le sevrage a appris sur ce qui reste en Rust.** Trois raisons seulement,
et aucune n'est la plateforme — `@target(os = …)` la couvre :

* **L'UTF-16 de Windows.** L'environnement et la ligne de commande y vivent en
  UTF-16, et seules les entrées `W` les lisent sans perte ; la vue étroite de
  libc est la même table rendue par la page de code ANSI. Axle ne marshalle pas
  l'UTF-16, donc `env` et `argv` gardent une couture Rust.
* **L'agrégat de disposition C.** `posix_spawn_file_actions_t`, `STARTUPINFOW`
  et consorts sont des structs passés par pointeur ; Axle permute la disposition
  de ses propres champs et n'a pas de `sizeof` d'un type étranger. Ajouté à
  `bufferAddr` qui ne prend qu'un `i8[]`, donc pas de `char *const argv[]`
  constructible, c'est ce qui épingle le spawn en Rust.
* **L'état global mutable.** Le seuil de niveau de `system/log.rs`. La langue
  n'a pas de global écrivable — entrée ouverte de `features.md`.

Et deux du côté runtime, signalées et non comblées : `register_io` n'a **pas**
de spelling C-ABI (donc tout l'async de `net/` est épinglé en Rust), et un
`Future` calculé sur un worker d'offload ne peut pas produire sa valeur en Axle.

**Compter sur la bonne unité.** `llvm-nm -u` sur `axle_stdlib.lib` entière
répond à une autre question que celle posée : l'archive embarque aussi les
objets de `polling`, `ring`, `rustls` et — depuis que la stdlib nomme le
reactor — d'`axle_reactor`. Leurs arêtes vers `std` sont réelles mais ne sont
pas les siennes, et un total agrégé bouge quand une dépendance change sans que
le sevrage ait avancé d'un pas. La mesure est **par objet**, ce que
[`tools/perf/std_edges.sh`](../../tools/perf/std_edges.sh) fait déjà : c'est
l'objet `axle_stdlib…cgu.0` qu'il faut lire.

**Ce que le sevrage de la stdlib a appris, et qui change l'ordre.** Les
horloges (`SystemTime::now`, `Instant::now`) et la sortie de processus étaient
des sites **déjà couverts** par `axle_runtime::{os_time, halt}` — cinq et un —
et leur migration ne demandait aucun mécanisme neuf. C'est la famille à épuiser
avant toute autre : elle ne coûte qu'une relecture.

Deux choses que le compte par module cachait :

* **`std::env::consts::OS` / `ARCH` ne sont pas des arêtes.** Ce sont des
  constantes résolues à la compilation, pas des points d'entrée. Un décompte
  fait sur les sources en voit trois de plus que le lien.
* **`AxleError::Io` n'est pas un site indépendant.** Rien ne le construit par
  son nom ; c'est le `?` de `net/` qui le convertit depuis `io::Error`. Le
  variant — et l'unique arête d'`errors.rs` — tombe *avec* `std::net`, jamais
  avant. Le retirer d'abord ne fait que casser la compilation.

**Et `os_env` n'est pas la couture d'`env`.** `sys/env.rs` est le plus gros
bloc restant après `net/`, et le réflexe — le router vers
`axle_runtime::os_env` — est faux : cette couture est bornée à des noms ASCII
lus **avant qu'un second thread existe**, parce que `setenv` libère la chaîne
qu'un lecteur tient (`check_env_read_is_primed.sh` tient cette précondition).
La surface `getProperty` / `setProperty` de la stdlib est arbitraire, appelée à
tout moment, et **porte un écrivain**. Elle demande donc sa propre couture, avec
son verrou, ou un modèle d'instantané documenté — c'est une décision de
conception, pas un routage.

**Ce qui reste côté `axle_runtime`, et qui n'est pas du `std` :**

| Arête | Ce qu'il faudrait |
|---|---|
| `alloc::{handle_alloc_error, raw_vec::handle_error}` | atteint depuis toute croissance de `Vec`/`String`/`HashMap` du crate. Fermer demande des conteneurs faillibles `no_std`, pas une ligne |
| `alloc::sync::Arc::drop_slow` | `Arc<OffloadSlot>`, `Arc<Pool>`, `os_thread::Payload` — réellement partagés entre threads |

**La contrainte vivante laissée par la fermeture de
`std::thread::local::panic_access_error`**, parce qu'elle se rouvre sans bruit :
`TASKS` et consorts sont des `thread_local!` `const`, sans destructeur, donc en
stockage *eager* — leur accesseur est infaillible. Ce qui faisait vivre l'arête
est le bras `Err` de `LocalKey::with` : quand le `R` de la closure porte une
**niche** que l'optimiseur ne peut pas décharger (une enum, un
`io::Result<usize>`), l'aller-retour par `Result<R, AccessError>` laisse une
comparaison vivante sur cette niche et le bras avec. D'où cinq sites sur des
dizaines de `.with`, et d'où les accesseurs rendant un `i64` restés intacts.
**Tout futur `LocalKey::with` dont la closure rend un type à niche rouvre
l'arête** — la sortie retenue est un `Option<R>` à l'accesseur.

**Piège de méthode, à lire avant tout A/B.** Reconstruire `-p axle_runtime`
seul rend une preuve par mutation **silencieusement inopérante** : le lien
résout tout depuis `axle_stdlib.lib`, qui embarque sa propre copie de l'objet
runtime. Rien n'échoue, rien ne rougit, la mutation n'atteint simplement jamais
le binaire. `cargo build -p axle_runtime -p axle_stdlib` est le minimum.

**Trois seams ne sont vérifiés qu'à la compilation.**
`concurrency/sync/sys_unix.rs`, `ffi/fs_shims/` et `ffi/os_env.rs` :
`check_platform_cross.sh` fait un `cargo check`, pas une exécution, donc le
mutex futex, le rwlock futex, l'arithmétique de délai du `FUTEX_WAIT` et le
masquage `S_IFMT` de `stat`/`opendir`/`readlink` n'ont jamais tourné sous ce
gate. Le gate compile bien ces fichiers — vérifié en y plaçant une erreur de
type, rejetée puis retirée — mais compiler n'est pas exécuter ; c'est la moitié
Windows que les tests et le corpus exercent, et la moitié unix que la CI Linux
exécute. Le repli unix-non-Linux, lui, n'est atteint par **aucun** gate : il n'y
a pas de cross-check macOS/BSD dans la suite, donc ce bras n'est ni exécuté ni
même compilé quelque part. `current_exe` a en revanche ses deux sources :
`/proc/self/exe` là où il y a un `procfs`, `_NSGetExecutablePath` sur Darwin,
et un `Unavailable` explicite sur l'unix qui n'a ni l'un ni l'autre — pas de
repli sur `argv[0]`, qui ment plus qu'il n'aide.

**Le cliquet est posé sur le runtime.**
[`check_no_std_in_runtime_leaf.sh`](../../tools/watchdogs/check_no_std_in_runtime_leaf.sh)
interdit `std::{env, fs, io, net, process, thread, time}` en production
d'`axle_runtime`, et **sans allowlist** : chacun de ces modules a déjà sa
couture dans le crate, donc un besoin nouveau est une couture à étendre et non
une exception à accorder — une allowlist serait la porte par laquelle le
plancher revient. Le seul nom de cette liste qui ne coûte rien est `Duration`,
qui est celui de `core` ; il est écrit `core::time::Duration` dans le runtime
pour que le gate n'ait pas à le dire. Les deux fixtures qui le font échouer
sont l'appel qualifié et le `use std::{env, ptr}` groupé — la forme que rustfmt
écrit d'elle-même et qu'un motif en chemin lit sans la voir.

Posé sur `axle_stdlib`, il rougirait sur les sites listés ci-dessus et serait
désactivé dans la semaine — donc il vient sur la stdlib quand cette liste
tombe, et pas avant. La mesure qui l'accompagne : relier le même objet vide
contre `release-libs` et lire la taille.

**La sortie alternative est bloquée, et le blocage est vérifiable en deux
commandes.** `panic_immediate_abort` recompilerait `std` sans son rapport de
panique et couperait le rapport d'un coup — mais il exige `-Z build-std`, donc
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

