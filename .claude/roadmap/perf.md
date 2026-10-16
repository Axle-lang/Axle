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
  `ctx/cleanup/steps` machinery on the clean side.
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
- **Enum payload read via spill + GEP/load instead of `extractvalue`.**
  `bind_enum_payload` (`expr/match_enum.rs:80-96`) spills the whole enum into
  an entry alloca then `struct_gep` + load for each bound field, each field
  getting its own alloca — though the scrutinee is already an SSA aggregate
  value and every field index is a constant. `extractvalue` reads a field with
  no memory at all (the crate already uses it, `types/nullable.rs`). Strictly
  finer IR on the hot `match` of an interpreter / lexer; no new sema fact.
- **`llvm.lifetime` markers on allocas `mem2reg` will promote.** The `-O0` floor
  emits none (nothing consumes them there); `-O1` and above still emit a
  `start`/`end` pair for **every** entry alloca, including scalars `mem2reg`
  promotes, where the pair is dead once it runs. `entry_slot` has no local in hand
  to read a slot class from, so skipping those slots needs the caller to pass the
  stamped class down rather than codegen re-deriving it. Marginal `(à confirmer)`.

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
est un **paramètre** de constructeur. Le relevé précède le fold des paramètres de
constructeur, donc il ne dit plus *pourquoi* le champ décline ; à remesurer pour
nommer la prémisse qui manque — un site non constant, ou deux sites qui
divergent.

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
entièrement** sur le chemin possédé d'un `new T()` (pas d'un `malloc<T>(n)`, voir §307), et qu'il ne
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

---

#### 125. `Console::print*` paie un aller-retour par appel, et la moitié numérique n'en paie aucun

Les trois écritures de `crates/4-runtime/axle_runtime/axle/console.axle`
(`puts`, `fputs`, `fflush`) bloquent sur un descripteur — une écriture qui remplit
un tube que personne ne draine bloque par la progression d'un tiers exactement
comme une lecture, et la règle tourne sur la nature du descripteur, pas sur le
sens du transfert. La couche en dessous n'est pas dimensionnée pour elles :
**un appel natif par `Console::print`**, c'est-à-dire pour l'appel de débogage le
plus fréquent du langage.

**Et la moitié de la surface imprime par un autre chemin.** `Console::println("x")`
résout vers le `static fn` du fichier ci-dessus et franchit donc la frontière ;
`Console::println(42)` — et `i64`, `f64`, `bool` avec lui — passe par le builtin
de codegen (`axle_codegen::hir_codegen::builtins::print`), qui émet un appel
direct à `axle_printf_*`. Ce chemin n'est **pas une déclaration `extern "C"`** :
les deux bloquent le porteur, mais par deux chemins d'émission que rien ne réunit.

**Le coût est attribué à l'envers.** Le chemin numérique est le seul qui flushe :
`write_stream` (`crates/4-runtime/axle_runtime/src/ffi/printf.rs`) fait `fwrite`
puis `libc::fflush` à **chaque** appel sur stdout. La moitié chaîne passe par
`libc_puts` / `libc_fputs` (`crates/4-runtime/axle_runtime/axle/console.axle`) et
ne flushe pas elle-même : elle se repose sur le tampon de libc, vidé à la ligne
sur un terminal et au remplissage sur un tube. Rien côté programme ne dimensionne
ce tampon, donc le débit d'un programme qui imprime dépend d'un réglage qu'il ne
nomme pas.

**Ce qui le ferme** : une écriture tamponnée pour les deux chemins — un
`axle_print_flush` appelé quand le tampon se vide, plutôt qu'un appel natif par
appel. Le builtin et le `static fn` doivent alors atterrir sur le **même**
mécanisme, ce qui est aussi la façon de réunir les deux chemins.

**Repro** : `Console::println(42)` en boucle dans une tâche pendant qu'une tâche
sœur incrémente un compteur, et le même programme avec `Console::println("x")`.
Le comptage des appels natifs distingue les deux chemins au premier appel.

**Garde** : un test d'IR sur `Console::println(42)` et `Console::println("x")`
qui exige le même appel tamponné pour les deux — ni `axle_printf_*` direct ni
`libc_puts` —, doublé d'un test de `ffi/printf.rs` qui compte les `fflush` :
aucun tant que le tampon n'est pas plein.

---

#### 145. L'injecteur est un `Mutex<VecDeque>` unique, pris par chaque `spawn` de trame

`injector::publish` (`crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/`)
prend un verrou unique sur une file unique, et `take` le reprend : c'est le point
de passage de **tout** `spawn` réparti. Le coût est nul à un ou deux porteurs ; à
N il devient le seul objet sur lequel tous se sérialisent, et il est traversé deux
fois par tâche — une au `publish` du propriétaire, une au `take` du preneur.

**Rien n'est faux, et c'est pourquoi ce n'est pas une entrée `bugs.md`.** Le
verrou est correct, sa fenêtre est courte, et le réveil ciblé qui suit chaque
publication (`carrier_registry::wake_a_taker`, qui pousse la boîte d'un seul
porteur) est ce qui empêche un porteur de tourner à vide. Ce qui manque est un fait : *le porteur qui
publie ne sait pas quel pair prendra*, donc il n'a personne à qui donner le bloc
sans passer par un rendez-vous commun.

**Ce qui le fermerait** : un injecteur par porteur cible — le propriétaire tire un
pair et écrit dans sa file — ce qui suppose de lire la charge, donc un compteur de
profondeur par porteur et une politique de choix. Un cran plus simple :
`scc::Queue` ou une `deque` en verrou tournant par seau, qui échange un verrou
global contre un `atomic` sur le chemin chaud.

**Mesuré, et la réponse est non** : le facteur ne plafonne pas sur le verrou. Le
banc de scalabilité (`tests/bench/concurrency/fan_out_scaling`) donne un rapport
qui suit le nombre d'**ouvriers** — 2,90 à 4 porteurs, 6,23 à 8, ~7,8 à 11 —
c'est-à-dire presque linéaire jusqu'à ce que la granularité des 32 tâches morde
(§149 donne la trace complète). Un verrou global qui sérialiserait tout `spawn`
aurait produit une courbe plate. L'entrée reste donc **théorique**, et le
prérequis qui la retient n'est pas le verrou mais l'absence de politique de
choix de pair.

**Garde** : `fan_out_scaling` à `AXLE_CARRIERS` = 4 et 8, avec un plancher sur
le rapport au porteur seul (au moins celui de la trace §149) — la courbe plate
d'un rendez-vous qui sérialise tout `spawn` est ce qui doit rougir — et
`spawn_burst check` toujours vert, pour que le choix de pair ne défasse pas la
répartition des rafales.

---

#### 146. La fin d'un job d'offload coroutine réveille tous les porteurs parqués sur sa condvar

`offload/pool.rs` signale la fin d'un job d'un client coroutine
(`Completion::Broadcast`) par `completed.notify_all()` sur un `Condvar`
**process-global**, et `Pool::has_pending` décide s'il reste du travail en vol
en lisant un `in_flight` global. Les deux sont des faits partagés par tous les
porteurs parqués sur cette condvar : un réveil de masse à chaque job terminé, et
une lecture globale sur un chemin consulté par chaque attente. Un job de
`blocker::handoff` (`Completion::Kick`) ne réveille, lui, que la boîte du
porteur qui l'a soumis, et n'entre pas dans `in_flight`.

**Rien n'est faux non plus ici** — c'est le même partage que §139 décrit, vu par
le coût plutôt que par la famine. Noter les deux ensemble est le point : élargir
`OFFLOAD_POOL_SIZE` sans toucher au `notify_all` déplace le coût, il ne le
supprime pas.

**Ce qui le fermerait** : une file par ouvrier (`work-stealing`) et un compteur
par seau, donc plus de réveil de masse — le même remède que §145, ce qui donne à
penser qu'ils se construisent ensemble ou pas du tout.

**À mesurer** : le même banc, avec `OFFLOAD_POOL_SIZE` balayé à 1, 4, 8 en même
temps que `AXLE_CARRIERS`.

**Garde** : un test de `concurrency/coro/tests.rs` qui parque plusieurs porteurs
sur l'attente d'offload, termine un seul job `Completion::Broadcast` et compte
les réveils : un seul porteur repart, pas tous.

---

#### 148. Un `spawn` réparti suivi d'un `await` coûte ~44× le même aller-retour local

`tests/bench/concurrency/spawn_await_throughput` mesure 50 000 allers-retours
`spawn`/`await`, une seule tâche en vol à la fois, corps de trois opérations. Au
porteur seul — donc **local**, sans franchissement — l'exécution vaut **26,7 ms**
(0,53 µs par aller-retour). Dès qu'un pair existe, elle vaut **1 160 ms**
(23,2 µs par aller-retour), et **1 004 ms de ce total est du temps système** :
c'est le noyau qui est appelé, pas le programme qui calcule.

Ce n'est pas une régression d'`AXLE_CARRIERS` : le `spawn` d'une trame ordinaire
partait **déjà** chez un pair avant, la garde retirée ne concernait que les
`spawn` imbriqués. Le banc est neuf, le coût ne l'est pas — personne ne l'avait
mesuré.

**Le mécanisme**, deux réveils croisés par aller-retour : la trame appelante
publie le bloc, se parke sur le handle ; un pair est réveillé sur l'injecteur,
prend le bloc, l'exécute, poste le résultat dans l'inbox du propriétaire, puis se
rendort — et le propriétaire doit être réveillé à son tour. Quatre objets de
synchronisation traversés pour trois additions, et le pair qui ne trouve plus
rien rappelle l'attente à échéance.

**Rien n'est faux.** C'est le prix de la répartition, et il est payé sur un
chemin que rien n'obligeait à distribuer : une trame qui `spawn` puis `await`
immédiatement n'a aucun parallélisme à y gagner.

**Ce qui le fermerait** : garder local l'aller-retour **quand le résultat est
demandé par la trame qui l'a lancé** — le fait manquant n'est pas « qui possède
le handle » mais « la trame appelante va-t-elle se parker dessus ». Aucune forme
actuelle ne l'exprime : `spawn` et `await` sont deux nœuds HIR séparés et rien
ne les apparie. Une piste qui n'exige pas ce fait : un `await` sur un handle
dont le bloc est encore dans l'injecteur le **retire** au lieu de se parker —
c'est le même chemin que `take`, donc une course à trancher, mais elle supprime
le réveil du pair entièrement.

**Remesuré** une fois le réveil ciblé en place (un `publish` ne réveille plus que
le porteur qu'il choisit, pas tout le pool) : **852 ms** d'exécution, dont
**~540 ms** de temps système, contre 15 ms au porteur seul — ~55× au lieu de
~44×, parce que le chemin local a lui aussi gagné. Le coût restant est bien celui
décrit plus haut : deux réveils croisés par aller-retour, que seul un `spawn`
gardé local supprime.

**Repro** : `AXLE_CARRIERS=1 ./target/debug/axle bench
tests/bench/concurrency/spawn_await_throughput/spawn_await_throughput.axle`
contre le même sans la variable. L'écart est dans la colonne `system`.

**Garde** : `spawn_await_throughput` avec un plafond sur le rapport entre le
défaut et `AXLE_CARRIERS=1` — quelques fois, pas des dizaines — et une colonne
`system` qui ne domine plus l'exécution ; le même banc à `AXLE_CARRIERS=1`
inchangé, pour que le chemin local ne paie pas la reprise.

---

#### 149. Le porteur qui boote ne court aucune des tâches qu'il lance

`fan_out_scaling` (32 tâches égales, 256 M de pas au total) donne, en ms
d'exécution : **269,0** à 1 porteur, **268,8** à 2, **92,8** à 4, **43,2** à 8,
**34,4** à 11, **30,7** à 12. Le détail explique la marche plutôt qu'une courbe
lisse : une tâche vaut 8,4 ms, et 32 tâches se répartissent en `ceil(32/W)`
tours sur `W` ouvriers. À 2 porteurs le rapport vaut **1,00** — deux porteurs
achètent exactement zéro — parce qu'il n'y a qu'**un** ouvrier.

**Le fait** : `injector::takeable` refuse au propriétaire sa propre tâche, ce qui
est ce qui rend vraie la migration « au plus une fois, et seulement avant d'avoir
tourné ». Le porteur 0 possède tout ce que `main` lance, donc il n'en prend
aucune ; il attend. Un pool de N porteurs est un pool de **N−1 ouvriers**, et le
défaut `cœurs − 1` en laisse donc un de plus sur la table.

**À remesurer** : depuis ces chiffres, le propriétaire **reprend** une tâche
qu'aucun pair n'a prise dans `RECLAIM_AFTER` quand aucun pair ne peut plus la
prendre (`injector::reclaim`, `carrier_registry::a_peer_may_take`). Une tâche
qui n'a pas tourné ne lie aucun fil, donc la reprise ne touche pas à la
garantie qui tient `TASKS` sans verrou, l'arène non partagée et `unsafe impl
Send for SendBlock` — l'interdit est le vol d'une tâche **parquée**. Sur ce banc,
où tous les pairs sont occupés, le porteur 0 doit donc maintenant courir une
part des 32 tâches, et le palier « 2 porteurs = 1,00 » n'est plus établi.

**Ce qui le fermerait**, si la remesure montre encore le palier : **retirer le
porteur 0 du décompte** — démarrer `cœurs` porteurs pour obtenir `cœurs − 1`
ouvriers, ce que la mesure ci-dessus chiffrait à ~11 % sur ce banc (30,7
contre 34,4).

**Mesuré sur ce banc seulement.** Sa trame `main` ne fait que lancer et attendre,
ce qui est le cas qui **maximise** l'inactivité du porteur 0 : une trame qui
travaille elle-même ne le paie pas. L'argument inverse — le pool d'offload et le
réacteur se disputent déjà les cœurs — n'est pas mesuré ici, et c'est lui qui a
tranché le défaut.

**Repro** : `for n in 1 2 4 8 11 12; do AXLE_CARRIERS=$n ./target/debug/axle
bench tests/bench/concurrency/fan_out_scaling/fan_out_scaling.axle; done`.

**Garde** : `fan_out_scaling` à `AXLE_CARRIERS=2` avec un rapport au porteur
seul strictement au-dessus de 1 — le palier « 2 porteurs = 1,00 » est
exactement ce qui doit rougir — et les tests de reprise de
`distribute/injector/` (`test_reclaimable_waits_out_the_grace_and_names_the_owner_only`)
toujours verts, qui tiennent l'interdit du vol d'une tâche parquée.

---

#### 168. Depuis la réservation des porteurs, une équipe de tâches lancée en rafale se tasse de nouveau

**Portée** : une **équipe persistante** lancée par `spawn` en rafale serrée —
N tâches qui se parquent aussitôt sur une primitive et y vivent (la forme de
`crew_fanout task`, d'un pool de workers en `spawn`). Pas les fork/join de
trame : une rafale de `spawn` suivie d'`await` se répartit (`spawn_burst check`
vert sur 11 lancements de 12 ; le douzième a vu 2 jobs sur 1 500 partir après
la part de l'appelant, résidu non expliqué), et voxel-axle fait mieux que 0.14
sur ses quatre passes. Pas voxel-axle non plus aujourd'hui : l'équipe du pool
de smalt est en `Thread::run`. **Régression introduite par la réservation des
porteurs** (`CarrierPhase::Claimed`, `AtomicPhase::claim`, le relais de
`take_from`) — le correctif qui a fait qu'une rafale de `spawn` réveille un
porteur différent par publication au lieu du même : juste avant elle,
`crew_fanout task 0` donnait **11/11** fils sur six lancements sur six
(quatre matrices, `check`, `check fine`).

**Non remesuré depuis** : une réservation se dépense désormais aussi quand le
porteur réservé prend une tâche de sa propre table
(`AtomicPhase::spend_claim`, `injector::pass_on_claim`, qui réveille un autre
preneur), le propriétaire qui voit sa reprise refusée attend au moins
`RECLAIM_AFTER` au lieu de boucler (`reclaim_wait`), et les deux pistes 1 et 2
ci-dessous ont été appliquées telles que leur « ce qui le fermerait » les
décrit. Les tables qui suivent ont été mesurées avant tout cela : l'entrée
reste ouverte jusqu'à ce que son critère de fin soit relu sur une mesure neuve.

**Garde** : `crates/6-tools/axle_cli/tests/task_crew_spread.rs` court le
corpus d'équipe sous le watchdog. Ses deux tests
(`test_task_crew_sample_finishes_with_a_spread_bounded_by_the_crew`,
`test_task_burst_sample_finishes_with_an_overlap_bounded_by_the_burst`) ne
tiennent, sans configuration, que des affirmations indépendantes de
l'ordonnancement — fin sous le watchdog, sortie 0, compte au plus égal au
groupe — et **ne gardent donc pas cette entrée** : l'assertion de placement
exact (chaque ouvrier sur son porteur, toute la rafale en même temps) n'est
armée que sous `AXLE_ASSERT_TASK_PLACEMENT` non vide. La fermeture de cette
entrée est le jour où cette variable peut être posée en CI.

**Le fait mesuré** — AMD Ryzen 9 9900X (23 porteurs au défaut), Windows 11
build 26200, `-O 3`, compilateur et staticlibs construits depuis la branche.
`crew_fanout task 0`, ligne « workers on N/11 OS threads » (fil relevé
une fois par ouvrier, à son démarrage — une tâche ne migre plus ensuite) :

| pool | fils OS de l'équipe | parts en même temps | passe chargée | fan-out vide |
|---|---|---|---|---|
| défaut (23 porteurs), 4 lancements | **8, 9, 8, 9** / 11 | ×6,1 – ×6,6 | 315 – 320 µs | 13 – 15 µs |
| `AXLE_CARRIERS=12`, 3 lancements | **4, 3, 5** / 11 | ×3,2 – ×4,9 | 463 – 621 µs | 4 – 6 µs |
| référence : avant la réservation | 11 / 11 (6 / 6) | ×7,8 – ×8,8 | 376 – 386 µs | 73 – 88 µs |

`crew_fanout check` sort **1** : « FAIL task crew on 6 OS threads, wanted 11 »
au défaut (un lancement sur deux), et à `AXLE_CARRIERS=12` « FAIL task loaded
pass: 466 us, limit 400 us » **et** « FAIL task crew on 4 OS threads, wanted
11 ». Aucun ouvrier sur le fil de `main` (relevé par un banc de travail qui
compare aussi au fil de l'appelant : 0 sur tous les lancements). Le fan-out
vide **baisse** à 12 porteurs (4 – 6 µs) : plusieurs ouvriers partagent un
porteur, et réveiller une tâche du porteur qu'on vient de réveiller est moins
cher — ce n'est pas un gain, c'est le symptôme.

**L'expérience qui localise** : le même banc, avec une attente active de *g* µs
**entre deux `spawn`** de l'équipe (trois lancements par ligne ; le banc de
travail qui l'a mesuré ajoute seulement, dans la boucle de lancement,
`let until = monotonicNanos() + g * 1000; while (monotonicNanos() < until) {}`
après chaque `spawn crewLoop(…)`) :

| écart entre deux `spawn` | défaut (23 porteurs) | `AXLE_CARRIERS=12` |
|---|---|---|
| 0 µs | 9, 11, 9 fils — ×6,0 – ×8,5 | **4, 4, 4** fils — ×3,9 |
| 20 µs | **11, 11, 11** — ×9,5 – ×10,2 | 10, 11, 11 — ×6,2 – ×9,9 |
| 100 µs | 11, 11, 11 — ×8,5 – ×9,3 | 11, 11, 11 — ×8,1 – ×9,5 |
| 1 000 / 5 000 µs | 11, 11, 11 — ×8,9 – ×10,3 | — |

Le tassement est donc une **course pendant la rafale de lancement** — il
disparaît dès que les publications sont plus espacées que le temps d'un réveil
de porteur — et il est **déterministe** quand il y a juste autant de porteurs
libres que d'ouvriers (12 porteurs : 11 pairs pour 11 ouvriers).

**Ce que le code en cours prévoit contre** (`carrier/deference.rs`,
`carrier/load.rs`, `distribute/injector/`) : un porteur `Claimed` n'est plus
candidat au choix mais **attire toujours la déférence** — le commentaire de
`attracts_deference` décrit exactement ce cas (« a burst claims every idle
carrier, and a carrier whose task just parked must not read that as nobody to
leave the next task to ») ; `take_from` défère (`defers_to_peer(owner)`) quand
un pair `Starting` / `Waiting` / `Claimed` tient moins de tâches que lui, et
passe le relais s'il reste une tâche après la sienne. Sur le papier, un porteur
dont l'ouvrier vient de se parquer (`held` = 1) doit donc laisser la tâche
suivante à un pair réservé qui n'en tient aucune. **La mesure dit que ce n'est
pas ce qui se passe** ; la lecture seule ne suffit pas à dire où.

**Pistes** — les deux premières sont appliquées, la troisième reste à vérifier :

1. **une réservation effacée par la sortie d'attente** — *appliquée*. Le `drop`
   du garde `WaitingForWork` (`carrier/load.rs`) appelait
   `phase.enter(CarrierPhase::Busy)` sans condition, ce qui écrasait une
   réservation posée pendant l'attente. Il appelle maintenant
   `AtomicPhase::stop_waiting`, un compare-and-swap `Waiting` → `Busy` qui
   laisse `Claimed` en place ; la réservation se dépense à la file ou au premier
   pas qui court une tâche du porteur (`give_up_claim`) ;
2. **un `held` qui arrive trop tard** — *appliquée*. L'incrément était fait
   après le retour de `injector::take()`, hors du verrou et après le relais de
   `take_from`. Il est maintenant fait par `carrier_registry::note_taken`, sous
   le verrou de l'injecteur, au retrait, avec le passage à `Busy` ;
3. **`Starting` au démarrage du pool.** L'équipe est souvent lancée tôt, quand
   des porteurs sont encore `Starting` : une réservation sur un porteur dont le
   fil n'a pas atteint sa boucle ne le réveille qu'à son arrivée. Moins
   probable : l'écart de 20 µs suffit à tout répartir, ce qui est court pour un
   démarrage de fil, mais à exclure en relançant la mesure après un premier
   fan-out qui a déjà réveillé tout le pool.

**Si la remesure montre encore le tassement** : des compteurs par porteur, lus
à la fin du processus sous une variable d'environnement — réservations reçues,
réservations dépensées par `give_up_claim`, `take` faits avec `held` > 0,
`defers_to_peer` vrai / faux, relais émis par `take_from` et porteur visé — sur
`crew_fanout task 0` à `AXLE_CARRIERS=12`, où le tassement était
déterministe ; puis la piste 3. Toute correction se fait sans rétablir un réveil
de masse (`notify_all`), et sans défaire la répartition des rafales de `spawn` —
un porteur réservé par une publication n'est plus choisi par la suivante.

**Critère de fin** : `crew_fanout check` vert au défaut **et** à
`AXLE_CARRIERS=12`, sans écart entre les `spawn` : équipe sur 11 fils sur 11 à
chaque lancement ; `task_crew_spread` vert sous `AXLE_ASSERT_TASK_PLACEMENT=1` ;
**et** `spawn_burst check` toujours vert, `wake_hops` toujours ~16 µs pour 11
réveils et plat de 12 à 48 porteurs, voxel-axle toujours au niveau de 0.14 ou
mieux.

**Repro** :

```bash
cargo build --release -p axle_cli -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor
./target/release/axle build -O 3 tests/bench/concurrency/crew_fanout/crew_fanout.axle
./crew_fanout task 0                          # « workers on N/11 OS threads »
AXLE_CARRIERS=12 ./crew_fanout task 0         # le cas déterministe
AXLE_CARRIERS=12 ./crew_fanout check          # sort 1 aujourd'hui
```

Même piège que les entrées voisines : les quatre staticlibs avec le
compilateur, et l'exécutable déposé à côté de la source à supprimer après.
L'expérience de l'écart n'est pas dans le banc versionné : la reproduire demande
les deux lignes d'attente active ci-dessus dans sa boucle de lancement.

---

#### 179. La fin d'un job d'offload ne réveille pas un porteur parqué sur sa file d'événements

Une tâche qui attend un job d'offload est réveillée par le regard de chaque tour
(`TaskTable::wake_due`, la surveillance des réglages), pas par l'ouvrier. Quand
le porteur n'a rien d'armé, son parcage inactif attend sur la condvar d'offload
(`ParkDoor::OffloadCompletion`) et la fin du job le réveille aussitôt. Quand il
a aussi un descripteur armé, le parcage attend sur la file d'événements, que la
condvar ne notifie pas : la tâche repart avec jusqu'à `MAX_PARK` de retard.

**Repro** : une tâche qui `await dnsResolveAsync("localhost")` (un job
d'offload court) sur un porteur qui garde un socket armé sans trafic ; mesurer
l'écart entre la fin du job et la reprise.

**Ce qui bloque** : un réveil poussé à la fin du job demande un message de boîte
neuf (« libère les surveillants du dép X ») transporté avec le job —
`post_wake(handle)` réveille la tâche nommée, pas celles qui surveillent — et il
ne peut que **s'ajouter** au regard de chaque tour, qui reste nécessaire contre
la course publication-avant-inscription (`wake_when_settled` s'inscrit après la
soumission).

**Garde** : un test de porteur avec un fd armé et un offload rapide, réveil
attendu bien sous `MAX_PARK`.

---

#### 180. Une échéance de tâche n'est pas retirée quand la tâche repart avant elle

`park_until` (le `.timeout(ms)` d'une tâche) et le bras tâche de
`wait_until_deadline` posent `TaskTable::wake_at(deadline, me)` à chaque tour de
leur boucle et ne retirent jamais l'entrée quand le handle ou la primitive
réveille la tâche d'abord. L'entrée restante réveille plus tard la tâche là où
elle est parquée à ce moment-là — dans une autre attente. Toutes les boucles
d'attente revérifient leur prédicat, donc c'est une bascule perdue, jamais une
mauvaise réponse ; mais `run_step` la compte comme un progrès.

**Repro** : une tâche fait `f.timeout(10000)` sur un futur rapide, puis se
parque sur un canal ; 10 s plus tard elle est basculée une fois sans rien à
lire.

**Ce qui le fermerait** : retirer l'entrée de `task_deadlines` au réveil par la
dépendance (ou la garder sous une clé qui identifie l'attente, pas la tâche).

**Garde** : un test de `task/table_wake.rs` qui vérifie qu'une tâche réveillée
par sa dépendance n'est plus dans `task_deadlines`.

---

#### 181. Un `close()` diffuse l'abandon à tous les fils qui ont une boucle d'événements

Quand `close()` trouve le descripteur partagé par une opération en vol, il poste
le socket à la boîte de **chaque** fil enregistré et réveille chaque réacteur
(`concurrency/coro/io_abandon.rs`), faute de savoir quel porteur l'a armé. Le
coût croît avec le nombre de porteurs, une fois par `close()` concerné. La purge
de la dernière libération (`purge_retired`) paie la même diffusion : elle passe
par chaque boîte dès qu'un avis est en attente quelque part, et se réduirait avec
le même enregistrement.

**Ce qui le fermerait** : un enregistrement par socket du porteur qui l'a armé,
côté réacteur, pour ne poster qu'à lui.

**Garde** : un compteur de réveils de réacteur par `close()`, lu par un test du
contrat `io_poller`.

---

#### 182. Un `ServerSocket.accept()` bloquant garde un ouvrier d'offload et se réveille toutes les 50 ms

L'`accept` synchrone part sur un ouvrier d'offload qui attend la disponibilité
par tranches de `POLL_SLICE_MILLIS` (`native/net/sys/mod.rs`) : un serveur qui
attend un client pendant une heure tient un ouvrier pendant une heure et le
réveille vingt fois par seconde. C'est aussi ce qui rend le plafond de §139
atteignable.

**Ce qui le fermerait** : `accept` comme futur du réacteur, attendu depuis le
natif.

**Ce qui bloque** : il n'existe aucune porte publique du runtime pour attendre
un handle depuis Rust (`carrier::axle_await` est interne au crate).

**Garde** : un sample `accept` qui lit l'occupation du pool pendant l'attente
(même porte de lecture que celle que §139 demande).

---

#### 183. Une lecture ou une écriture sur un socket en mode bloquant prend toujours un ouvrier, un `Vec` et une copie

Un socket non bloquant essaie d'abord sur place (`native/net/stream.rs`) ; un
socket resté en mode bloquant passe à chaque appel par un ouvrier d'offload, un
tampon alloué et une copie vers le tampon de l'appelant.

**Ce qui bloque** : un essai sur place demande un `recv` / `send` non bloquant
**par appel** dans le seam (`MSG_DONTWAIT` ; sur Windows, `FIONREAD` ou un
passage temporaire en non bloquant) ; et la copie reste tant qu'une tâche
démontée en pleine attente peut libérer le tampon de l'appelant sous l'ouvrier.

**Garde** : un compteur d'appels d'offload par lecture, à zéro pour une lecture
qui trouve déjà ses octets.

---

#### 184. Une résolution de nom bornée coûte un ouvrier, un fil détaché et un canal

`timeout::resolve_with_timeout` (`native/net/timeout.rs`) borne une résolution
en la confiant à un fil détaché attendu depuis un ouvrier d'offload avec un
canal à un coup : deux fils et une allocation par recherche, pour que l'attente
ne tienne aucun porteur et ne dure pas au-delà du délai réseau.

**Ce qui bloque** : un transfert runtime avec échéance (un job d'offload que
l'on peut abandonner à l'échéance) qui rendrait le fil détaché inutile.

**Garde** : un compteur de fils créés par `dnsResolve` sur un banc de N
recherches.

---

#### 185. Une tâche qui n'alloue rien dans l'arène mint quand même son `ArenaSlot`

`mem/arena/slot.rs::slot_of` alloue un `Box<ArenaSlot>` à la première entrée de
chaque tâche, que le programme utilise l'arène ou non : un programme sans arène
paie une allocation par tâche.

**Repro** : N `spawn` dans un programme dont `HirProgram::uses_arena` est faux ;
compter les allocations.

**Ce qui bloque** : les deux sites (`carrier/step.rs`, `task/side.rs`) passent
le résultat de `slot_of` directement à `switch_arena`, et `CURRENT` (`slot.rs`)
devrait suivre le contexte d'une tâche dont le slot est nul — sinon
`current_or_mint` rendrait le slot de la trame du porteur à une boucle imbriquée
dans la tâche, une corruption. Il faut une variante « minter au premier usage »
keyée sur l'adresse du champ de la tâche, à travers ces trois fichiers.

**Garde** : les tests de bascule de `carrier/tests.rs` et un test de comptage
sur `slot_of`.

---

#### 186. `build_by_trait` est dérivé trois fois par compilation

`async_check::check` et `may_throw::compute` appellent chacun
`build_by_trait`, et `trait_dispatch_rows::run` refait la même dérivation sous
une autre clé (`build_table`, par paire trait × classe) : trois constructions de
la table trait → implémenteurs par compilation.

**Ce qui bloque** : le programme change entre les trois (transformations,
`trait_box_synth`, instanciation) ; une valeur partagée n'est sûre que si
chaque passe de l'intervalle laisse les tables de classes, de traits et de
méthodes inchangées — une preuve qui est une décision d'ordonnancement.

**Garde** : un run `opt_floor_equivalence` et un test qui asserte
`build_by_trait(avant) == build_by_trait(après)` sur l'intervalle.

---

#### 187. La taille du pool de porteurs ignore le quota CPU d'un cgroup

`host/cpu_count.rs` lit l'affinité du processus (`sched_getaffinity`,
`GetProcessAffinityMask`) mais pas `cpu.max` : dans un conteneur dont le quota
est plus petit que l'ensemble de CPU visibles, le pool démarre plus de porteurs
que le quota n'en fait tourner, et ils se disputent les tranches.

**Ce qui bloque** : lire `/sys/fs/cgroup/cpu.max` depuis un module du runtime
qui n'a pas `std` à cet endroit — il faut une lecture de fichier sans `std` dans
le seam hôte.

**Garde** : un test unitaire de l'analyse de `cpu.max` (`max 100000`,
`200000 100000`), et la règle de taille qui prend le minimum.

---

#### 199. Une lecture ou une écriture de flux en mode bloquant réveille son ouvrier toutes les `POLL_SLICE_MILLIS` au repos

Pour qu'un `close()` atteigne une lecture ou une écriture bloquante sur toutes
les plateformes, le worker attend la disponibilité par tranches de
`POLL_SLICE_MILLIS` (`BlockingWait`, `native/net/sys/blocking_wait.rs`) au lieu
d'un `recv` / `send` qui dort dans le noyau. Une connexion inactive tient donc
un ouvrier qui se réveille vingt fois par seconde — le même coût que l'`accept`
de §182, étendu à chaque flux en mode bloquant.

**Ce qui le fermerait** : la même chose que §182 — une disponibilité attendue
par le réacteur depuis le natif, que la fermeture réveille par l'abandon du
socket plutôt que par un sondage.

**Ce qui bloque** : la porte publique du runtime pour attendre un handle depuis
Rust, absente (§182).

**Garde** : un sample qui laisse une connexion inactive et lit le nombre de
réveils de l'ouvrier pendant l'attente (la même porte de lecture que §139).

---

#### 208. L'injecteur cherche la plus ancienne tâche d'un porteur en balayant la file

Trois regards de `concurrency/distribute/injector/route.rs` parcourent la file
entière sous son verrou : `reclaim` (la première tâche que le porteur a publiée
et que personne n'a prise), `own_reclaim_in` (l'échéance la plus proche parmi les
siennes, pris à **chaque** parcage du porteur) et le balayage d'un `take` dont
les entrées sont au fond. Le compteur par propriétaire (`super::Queues::owned`)
rend exacte la sortie rapide « ce porteur n'a rien ici » — le cas courant, et le
seul que `own_reclaim_in` rencontre dans un programme bien réparti — mais pas
celui où il a des entrées et que la plus ancienne est derrière celles des
autres : le balayage reste O(N) par regard, donc O(N²) sur une rafale que les
pairs ne prennent pas.

**Ce qui le fermerait** : une file par propriétaire — le pair qui prend n'a plus
qu'à choisir une file non vide, un coût borné par le nombre de porteurs (≤ 64) —
la même forme que §145 propose pour le verrou, et elle règle les deux coûts d'un
coup.

**Garde** : un test qui pousse N tâches d'un porteur derrière celles d'un autre
et asserte que `own_reclaim_in` ne touche qu'un nombre borné d'entrées (la forme
de `test_churn_without_a_release_keeps_the_queue_bounded` dans `wait/list.rs`).

---

#### 211. Rien ne peut demander à LLVM de ne pas inliner : un module, tout `internal`, aucune barrière

Le compilateur émet **un seul module LLVM** où 133 des 134 fonctions sont `internal`, avec zéro `optnone`, zéro `noinline` (sauf les trois trampolines `$tail`) et aucun découpage en unités de compilation. L'inliner de LLVM n'a donc aucune frontière où s'arrêter, et l'unroller duplique les boucles à compte constant qu'il vient d'absorber : dans la build Voxel `-O2`, `@GpuBackend.draw` — **une méthode de 347 lignes** — fait **132 657 lignes d'IR, 12,4 Mo, 36,3 % du module**, 14 893 blocs de base, avec **100 sites d'appel à `VkMeshes_fill`** dans la même fonction (cinquante copies du chemin de création, cinquante de la mise à jour). `@AudioManager::__ctor`, 307 lignes de source, fait 2,8 Mo avec sa boucle de 8 variantes déroulée en 138 `fopen`/`fread`/`decode`. Le coût est l'icache de la fonction qui tourne à chaque image, plus le temps de compilation et d'édition de liens.

**Ce qui le fermerait** : un moyen de marquer une frontière — un `@noinline` de langage, un niveau d'optimisation par fonction, ou une politique de découpage en unités (`--codegen-units` existe déjà, mais l'option n'est pas un défaut ni une décision par fonction). Aucun des trois n'existe aujourd'hui ; c'est une décision de conception, pas un correctif d'une passe.

**Garde** : une fois le mécanisme choisi, un test IR qui asserte qu'une fonction marquée conserve son `define` distinct dans le module émis (la mesure qui compte étant la taille de la fonction après `-O2`, pas la présence de l'attribut).

---

#### 212. Le moteur d'invariants n'a pas de forme « un champ ≤ une constante »

Le palier d'invariants de classe (`bounds/relational/invariant/`) dérive et vérifie des relations **entre deux champs** (`len ≤ cap`, `cap == data.length`). Il n'a aucune forme pour un champ borné par une **constante** : `Scene` n'a pas de champ `cap` valant `MAX_POINT_LIGHTS = 8`, `LightFlood` n'a pas de champ valant `QUEUE_CAP = 65536`. Tout ce qui incrémente ces champs les garde (`addLight` fait `if (self.lampCount >= MAX) return false;` avant d'écrire) — le fait manquant est exactement `lampCount ≤ 8`, et il est écrit à chaque site d'écriture.

**Repro** (lecture, build Voxel `-O2`, relevé du 2026-10-16) : 2 sites `axle_panic_oob(…, i64 65536)` — la pop `lq[lqn - 1]` de `floodAdd` et celle de `floodRemove` ; les écritures de `lpush`/`rpush` sont déjà couvertes par leur garde `lqn >= QUEUE_CAP`, que `bounds_dom` consomme. Et 11 sites à littéral `8|16|32` dans `smalt` (`Scene.lightAt` bouclant sous `lightCount()`, `addLight` gardant l'écriture).

**Ce qui le fermerait** : une moitié « un seul champ ≤ constante » dans `field_edges`, dont la source est le garde présent à **chaque** site d'écriture du champ — la forme exacte que `addLight` et `lpush`/`rpush` donnent déjà. Le plafond est un littéral ou une constante de classe, pas un autre champ.

**Garde** : un test unitaire sur la dérivation (un champ borné par une constante à tous ses sites d'écriture produit la relation), plus un échantillon dont l'IR perd la borne.

---

#### 213. Le noyau de différences ne sait pas énoncer un invariant de produit

`RenderTarget.depthAt` lit `depth[(y as i64)*self.w + x]` sous un test explicite `x < w && y < h`. Avec `x ∈ [0,w)` et `y ∈ [0,h)`, l'indice vaut au plus `h*w - 1` : la borne disparaîtrait si le moteur tenait `depth.length == w * h`, ce que font pourtant les deux seuls sites qui allouent le tampon (le constructeur et `resize`, `count = (w as i64)*h`). Le domaine raisonne en différences et en égalités de longueur entre champs ; **un produit de deux champs** n'y est pas une forme qu'il sait écrire.

**Repro** (lecture, build Voxel `-O2`) : `smalt/src/render/soft/target.axle:143-147`, inliné dans `@GpuBackend.draw`.

**Ce qui le fermerait** : une forme produit dans le domaine, ou — moins ambitieux et peut-être suffisant — faire de `length` un **champ** du tampon écrit à chaque allocation, de sorte que la relation redevienne `len == champ` là où le produit serait évalué une fois à l'écriture.

**Garde** : un test du domaine sur `len == w*h` sous `x < w && y < h`, plus l'échantillon dont l'IR perd la borne.

---

#### 217. Cinq branches de garde de refcount par itération, et pourquoi LLVM les garde

Le corps de boucle de `shared_rc_micro` porte deux vérifications de débordement (une par inc fusionné) et trois `switch` de sous-débordement, chacun avec un bras `0 → axle_panic_msg`. Aucune n'est éliminable aujourd'hui : `axle_shared_alloc` est un **appel opaque**, donc LLVM ne peut pas savoir que le bloc qu'il rend porte `strong == 1` et ne peut prouver aucune des vérifications fausse.

Ce n'est pas un défaut à corriger — les gardes sont justes, pondérées froides, et bon marché devant l'allocation. C'est consigné parce que c'est la *raison* pour laquelle les comptes restent improuvables, et parce que ça borne ce que §215 peut rapporter : même la paire éliminée, il reste une décrémentation et son `switch`.

**Repro** : le même banc à `-O3` — `grep -c axle_panic_msg` sur `fn:run`.

**Ce qui le fermerait** : une métadonnée `!range` sur la valeur rendue par l'allocation, ou une porte qui dise à LLVM le compte initial — aucune des deux n'existe. Le repli (`axle_shared_alloc` est délibérément hors du fold native-IR, son `thread_local!` ne franchit pas la frontière) est la contrainte à lever d'abord.

**Garde** : compter les branches de garde par itération dans l'IR de `run`.

#### 240. La boucle de round réalloue son `Vec` de coroutines à chaque passe interne

`run_one_round` (`concurrency/coro/round.rs`) boucle jusqu'à ce qu'une passe
n'avance rien (le short-circuit eager-IO : une machine qui avance sans parker est
re-queue et repêchée à la passe suivante), et appelle `take_runnable_tasks` à
**chaque** passe interne. Le `collect()` de `take_runnable_tasks`
(`concurrency/task/table_write.rs:339`) rend un `Vec<RunnableCoro>` neuf par
passe, puis le drop en fin de passe ; un `RunnableCoro` porte sept champs
(`id`, `resume`, `frame`, `frame_size`, `frame_drops`, `frame_drop_count`,
`result_drop`), donc ce n'est pas un `Vec` trivial.

**Remède** : un scratch buffer `RefCell<Vec<RunnableCoro>>` thread-local remis à
zéro par passe, réutilisé — le même motif que `EVENTS: RefCell<Events>` du
poller (`coro/io_poller.rs`). Sémantique préservée : l'ensemble drainé est
identique.

**Note de re-dérivation** : la fiche d'origine (juillet) comptait **deux** `Vec`
par passe (une liste d'ids puis le `collect`). La table a été réécrite depuis le
modèle stackful — `take_runnable_tasks` draine désormais la queue directement
dans le lookup, sans liste intermédiaire — il n'en reste **qu'un**. Le gain est
donc moindre que la fiche ne le disait ; **mesure à refaire** sur un fan-out
dense de coroutines avant de trancher.

Le S4 d'origine (chaque resume bat les cellules TLS `RESUMING` / `PARK_DEP` ×7
et lit le mot d'état ×2, `round.rs:91-105`) est inchangé et **marginal** : les
accès `thread_local!` sont bon marché et le mot d'état est une ligne de cache
chaude. Ne pas toucher sans un profil qui l'exhibe.

#### 269. Rien ne dit qu'une fonction ne s'exécute qu'une fois 🟡

Dans voxel-axle, `GpuBackend.draw`, `AudioManager::__ctor`, `Game::__ctor` et
`main` sont du code de démarrage ou de rendu d'image. Un `alwaysinline` forcé à
tous les niveaux les avait repliés en corps de 20 000 à 117 000 lignes d'IR (à
-O2, avec le déroulage des boucles de sondage de fichiers : 276 `fseek`, 148
`fopen` inlinés dans un seul constructeur) ; le coût de taille et de compilation
est maintenant tenu par le modèle de coût de LLVM, qui ne sait pas non plus qu'un
constructeur de singleton s'exécute une fois. Un indice de fréquence (`cold` /
`optsize` sur le point d'entrée et sur ce que seul lui appelle) est un fait que
sema pourrait établir (graphe d'appels depuis `main`, hors boucle) et que rien
n'établit.

**Garde** : mesure de taille d'IR et de binaire de voxel-axle à O2 avant/après ;
un test d'IR sur un constructeur appelé une fois qui porte l'attribut.

#### 271. Des comptes de références atomiques dans du code qui ne sort jamais du thread 🟡

173 `atomicrmw` et 85 `fence` subsistent à tous les niveaux dans voxel-axle,
surtout dans les chemins de vérification (`runLightCheck` 61, `main` 46,
`Game::__ctor` 20). `thread_locality` garde les compteurs atomiques parce que le
programme lance un pool de tâches : sa preuve de confinement est par classe, pas
par chemin. Ça ne touche pas le chemin chaud du rendu.

**Garde** : un échantillon dont une classe `Shared` ne franchit jamais un
`spawn` alors que le programme en contient un, et un test d'IR sur l'absence
d'`atomicrmw`.

#### 272. Une base de pointeur qui vient d'un `i64` perd la provenance, et ses accès sont `align 1` 🟡

Un pointeur reconstruit par `inttoptr` depuis un entier est opaque à l'analyse
d'alias ; `ptr_offset` a ramené `(p as i64 + k) as ptr<T>` à un `getelementptr
inbounds`, ce qui rend l'arithmétique visible à SCEV et au vectoriseur, mais la
**base** vient toujours d'un `i64` (l'API `Raw` / `Mem.addressOf` de smalt), donc
deux tampons restent indistinguables. Les accès par pointeur brut sont émis sans
tag d'alias et en `align 1` (le correctif du miscompile de punning, volontaire) :
743 chargements en `align 1` restent à O1 sur le rapport d'IR.

**Garde** : un échantillon de deux tampons `Raw` dont une boucle lit l'un et écrit
l'autre, et un test d'IR sur l'absence d'`alias` ou de rechargement entre les deux.

#### 285. Chaque `FreeArray` prend un verrou global et parcourt un `Vec` 🟢

Sous Linux, `__axle_runtime_huge_free` demande à `mmap_registry` si le bloc est un
mapping : un `Mutex` process-global et un parcours linéaire du `Vec`, à **chaque**
libération de tampon, mapping ou non. Le paramètre `size` est ignoré.

**Garde** : un bench de libérations de petits tampons en fils concurrents avant /
après. Le correctif envisagé — court-circuiter sous `HUGE_THRESHOLD` — n'est sûr
que si la taille recalculée à la libération est toujours celle de l'allocation,
ce que le teardown d'un `T[]` de taille dynamique ne garantit pas : le prouver
d'abord, ou passer à une table de hachage sans pré-filtre.

#### 290. Un `x /= d` flottant garde son test de zéro, même quand `d` est prouvé non nul 🟢

`float_divisor` estampille le plan de garde sur le nœud `ArithBinary`. Le composé
(`x /= d`, `x %= d`) n'a pas de nœud arithmétique propre : `assign::apply_arith_op`
passe donc toujours `Emit`, et `if (d > 0.0) { x /= d; }` garde son `fcmp` et son
bord de panique.

**Repro** : `fn f(x : f64, d : f64) : f64 { let mut y = x; if (d > 0.0) { y /= d; } return y; }`
puis compter `fdiv.guard.rzero` à `-O1`.

**Garde** : un échantillon par paire (prouvé / non prouvé) lu par un test d'IR, comme
`float_div_guard_ir.rs`. Ce qui bloque : un champ de plan sur `HirCompound` (schéma +1),
ou la réécriture du composé en `x = x / d` avant la passe.

#### 291. `range` n'enregistre pas l'intervalle de l'opérande d'un cast 🟢

`float_divisor` prouve `a / (n as f64)` avec la comparaison dominante sur `n`, faute de
pouvoir lire l'intervalle de `n` : `nonneg_values` n'a pas d'entrée pour l'opérande d'un
`Cast`. Un entier borné par l'intervalle seul (`n = k & 0xff`, puis `+ 1`) n'est donc pas
reconnu non nul.

**Garde** : un échantillon `a / ((k & 255) + 1) as f64` dont l'IR n'a plus de garde ;
rouge aujourd'hui. Ce qui bloque : que `bounds/range` consigne l'intervalle de chaque
opérande de cast qu'elle évalue.

---

#### 304. À `-O1`, l'inliner duplique les bornes vives et rien ne les replie 🟡

Les `llvm.assume` que sema émet pour une garde élidée ne sont consommés par
personne au niveau par défaut : la spec de `-O1`
(`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`) ne porte ni
InstCombine, ni CVP, ni GVN. L'inliner à modèle de coût qu'elle vient
d'acquérir duplique alors chaque garde restante dans ses appelants ; `default<O2>`
en duplique moins (voir le relevé ci-dessous).

Mesuré sur voxel (`axle build -O<N> --emit=llvm`, relevé du 2026-10-16). Le
motif `^ *call void @axle_panic_oob` **ne voit pas les `tail call void
@axle_panic_oob`** que le pipeline de `-O2` / `-O3` pose sur chaque trappe : il
compte tout à `-O1` et presque rien au-delà. Les deux motifs, côte à côte :

| niveau | lignes | `call void` ancré | `tail call void` | **trappes `axle_panic_oob`** | `llvm.assume` | `define` |
|---|---:|---:|---:|---:|---:|---:|
| IR brut (`llvm-raw`, tout niveau ≥ 1) | 141 449 | 582 | 0 | **582** | — | — |
| `-O0` | 161 147 | 914 | 0 | **914** | 0 | 1 963 |
| `-O1` | 98 062 | 718 | 0 | **718** | 78 | 262 |
| `-O2` | 99 279 | 137 | 497 | **634** | 10 | 210 |
| `-O3` | 117 982 | 137 | 646 | **783** | 152 | 212 |

Le pipeline **ajoute** donc des trappes à chaque niveau (+136 à `-O1`, +52 à
`-O2`, +201 à `-O3`) par duplication d'inlining, et `-O2` n'en retire pas 454 :
il n'en garde que 84 de moins que `-O1` (634 contre 718, −12 %). Le niveau
par défaut ne paie pas « 5,5× » plus de bornes que le suivant ; l'écart réel est
d'un huitième, et `-O3` en paie **plus** que `-O1`. Ce qui reste vrai : sema émet
des `llvm.assume` pour des gardes qu'il a identifiées sans pouvoir les retirer, et
aucune passe du niveau par défaut ne les consomme (78 à `-O1`) ; à `-O3`, 152
subsistent contre 10 à `-O2`, ce qui est lui-même à expliquer. Le fait manquant
reste celui de §6.8 : ces bornes, sema aurait dû les prouver — elles ne partent
à aucun niveau.

L'exécution suit : sur les sept contrôles sans fenêtre de voxel (sorties
identiques de `-O0` à `-O3`, aucun écart de comportement), `-O0` → `-O1` vaut
×6 à ×8, et `-O1` → `-O3` seulement 10 à 20 % (`--physics-check` 0,60 s / 0,58 s
/ 0,50 s, `--frame-check` 0,76 / 0,73 / 0,67, `--light-check` 1,21 / 1,18 /
1,08 à `-O1` / `-O2` / `-O3`).

**Repro** : dans `voxel-axle`, `for O in 0 1 2 3; do axle build -O $O
--emit=llvm -o /tmp/v.ll; grep -cE 'call void @axle_panic_oob' /tmp/v.ll;
done` — sans ancre `^`, pour que le `tail call` soit compté.

**Deux observations secondaires, non conclues** :

- `VkLayout_verify` (smalt) pèse 3 248 lignes en IR brut, 2,4× la suivante
  (`VkPipelines_makePipeline`, 1 337). Forme du source ou gonflement
  d'émission — non tranché.
- En IR **brut**, `-O1` et `-O2` ne diffèrent pas seulement par
  l'optimisation : dès `-O2` le gate `runs_optimiser()` embarque les corps de
  quatre feuilles stdlib en `available_externally`, ce qui renumérote toutes
  les métadonnées `!tbaa`/`!prof` du module. Un `diff` brut entre `-O1` et un
  niveau ≥ 2 est donc à 99 % du bruit de renumérotation. Le savoir évite d'y
  chercher une régression.

**Garde** : un relevé de trappes par niveau sur un programme réel, comme le
tableau ci-dessus, **tail calls compris** ; rouge si le total à `-O1` ou à `-O3`
se creuse devant celui de `-O2`.

#### 306. `floorDiv` et `wrap` n'ont pas de forme que le compilateur sache borner : un `sdiv` corrigé et deux gardes d'indice par accès 🟡

Le motif de division entière par le bas, tel qu'on l'écrit sans primitive —
`q = a / b; if (a - q * b < 0) { q--; }`, puis `lx = a - q * b` pour le reste — et
son pendant `wrap` (`m = v - (v / s) * s; if (m < 0) { m += s; }`) donnent trois
choses que le compilateur n'établit pas :

1. **Un `sdiv` par une puissance de deux, suivi de sa correction de signe**
   (`sdiv 16`, `shl 4`, `sub`, `ashr 31`, `add`), là où un décalage arithmétique
   `ashr 4` rend le même quotient par le bas. LLVM ne reconnaît pas l'idiome
   « tronqué puis corrigé » comme un `ashr`. Dans voxel, 86 sites `sdiv i32 …, 16`
   à `-O3` (26 à `-O1`, 10 à `-O2`), un par coordonnée et par parcours de l'anneau.
2. **Le reste n'est pas borné.** `lx = x - cx * 16` vaut `[0, 15]` par construction,
   mais le domaine d'intervalles ne le dérive pas de la correction conditionnelle :
   l'index `voxIdx(slot, lx, y, lz)` garde donc sa trappe (`axle_panic_oob(…, 9469952)`,
   86 sites à `-O3`, 40 à `-O2`).
3. **L'index d'anneau n'est pas borné.** `wrap(cz) * 17 + wrap(cx)` vaut `[0, 288]`
   par construction (`wrap` rend `[0, 16]`), et la trappe `axle_panic_oob(…, 289)`
   reste devant chaque `owns` / `offsetOf` / `worldGet` (86 sites à `-O3`, 26 à `-O2`).

Ensemble, c'est environ 170 trappes sur les 783 du module à `-O3`, toutes sur le
chemin le plus chaud du programme (`RingView.worldGet`/`offsetOf`, `LightFlood.setLevel`,
`trySpread`, le mailleur). Le reste de la chaîne est sain : à `-O3` LLVM replie les
trois parcours de `trySpread` en un, mais à `-O2` il laisse six appels non inlinés
dans `floodAdd` (le seuil d'inlining de `-O2` n'atteint pas `trySpread`).

**Repro** (autonome) : `fn slot(t : i32[], x : i32, z : i32) : i32` qui lit
`t[wrap(z) * 17 + wrap(floorDiv(x, 16))]` sur un `malloc<i32>(289)`, appelée dans une
boucle ; `axle build -O2 --emit=llvm` garde `sdiv i32 %sub, 16` et
`axle_panic_oob(i64 %sext.i, i64 289)`. Dans voxel :
`grep -cE 'axle_panic_oob\(i64 %[^,]+, i64 (289|9469952)\)'` sur le `-O3`.

**Ce qui le fermerait** : une primitive de surface plutôt qu'une idiome à reconnaître —
`a.floorDiv(b)` et `a.floorMod(b)` sur les entiers (même convention que `floorToInt`,
`reference.md` §7 ligne 7), que sema estampille : `floorMod` par une constante positive
`c` rend `[0, c-1]` (le fait que `range` consomme), `floorDiv` par `2^k` s'abaisse en
`ashr`. La voie sans surface — faire suivre à `range` la correction conditionnelle
(`r ∈ (-c, c)`, puis `r + c ∈ [0, c)` sur la branche négative) — demande un domaine
relationnel entre `a`, `q` et `r` ; elle est plus générale et beaucoup plus chère.

**Garde** : un échantillon `compile_pass` du `slot` ci-dessus dont l'IR final n'a plus
ni `sdiv` ni trappe `289`, lu par un test d'IR (comme `float_div_guard_ir.rs`) ; rouge
aujourd'hui.

#### 307. Un `malloc<T>(k)` de compte constant qui ne s'échappe pas garde son `malloc`, ses stores morts et son `huge_free` 🟡

```
fn viaMalloc(k : i32) : i32 {
    let mut a : i32[] = malloc<i32>(4);
    a[0] = k;  a[1] = k + 1;
    return a[0] + a[1];
}
```

À `-O1`, `-O2` et `-O3` le corps garde `call @malloc(80)`, son test de nullité avec
sa trappe `axle_panic_msg`, les stores d'en-tête et de contenu, puis
`call @__axle_runtime_huge_free(ptr, i64 0)` — alors que les loads ont été
transmis et que la fonction vaut `2*k + 1`. Un `new P(k)` équivalent disparaît
entièrement. La cause se lit dans le module émis : `@malloc` porte
`allockind("alloc,uninitialized") "alloc-family"="malloc"`, mais
`__axle_runtime_huge_free` ne porte ni `allockind("free")` ni famille
(`memory(argmem: readwrite, inaccessiblemem: readwrite)` seulement). Pour LLVM
l'allocation est donc *utilisée* par un appel opaque, et rien n'autorise à la
supprimer. C'est la cause que §119 donne pour `Shared<T>`, vue ici sur le chemin des
tableaux : `HUGE_FREE` est un **routeur** (il retrouve le tier à l'alignement du pointeur, `refactor.md`), donc
il ne peut pas déclarer une famille sans mentir pour les blocs `huge_alloc`.

Dans voxel, `CloudSky.march` (`malloc<Future<void>>(SKY_CREW - 1)`, 40 octets,
libéré en fin de fonction) et `LightEngine.stepBake` (72 octets) paient la paire à
chaque appel, et `EntityMesh.addBox` trois. La doc des tiers dit que
`malloc<T>(n)` « n'entre jamais dans le diagramme » et reste tas : c'est la décision
à rouvrir pour le cas où `n` est un littéral, la taille tient sous
`STACK_ALLOC_BYTES_MAX` et l'échappement est prouvé.

**Repro** : le bloc ci-dessus ; `axle build -O2 --emit=llvm`, puis
`grep -c 'malloc\|huge_free'` sur la fonction (2 appels, contre 0 pour la variante `new`).

**Ce qui le fermerait** : l'une de deux voies, indépendantes. (a) Quand le compte est
constant et que `size ≤ HUGE_THRESHOLD`, le tableau **sait** qu'il vient de
`malloc` : émettre `free` (famille `malloc`, `allockind("free")`) à la place de
`huge_free`, et LLVM retire la paire de lui-même — la taille recalculée n'est pas en
jeu, elle est ignorée (§285). (b) Router l'allocation en `StackAlloc` par
`escape_promote` quand le compte est constant, local et sans échappement (le journal de
décisions de voxel porte 192 `alloc_routing` `SizeNotStatic` et 192 `escape_promote`
`EscapesFrame` à départager : la part des premiers qui est un littéral déguisé en
constante nommée relève du trou que §6.8 consigne : « une constante nommée défait
tout le chemin des comptes constants »).

**Garde** : un test d'IR sur le bloc ci-dessus (aucun `malloc` ni `huge_free` dans
`viaMalloc` à `-O2`), rouge aujourd'hui ; et un échantillon dont le tableau s'échappe
(retourné) qui garde les deux.
