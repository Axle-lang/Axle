# Refactor & maintenance 🔧

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette technique iso-comportement. Aucun changement de surface observable.*

---

### 10. Maintenance refactors

#### 10.1 Oversize files (> 400 LoC) — split needed

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/io/io.axle`                 | 1044 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Not caught by `check_file_lengths.sh` (it scans only `.rs`); soft/judgment item. |

(Track new oversize as they appear.)

#### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `slot.rs`, `spill.rs`,
  `array_storage.rs`, `termination.rs`, `exit.rs` under a
  `lowering_helpers/` sub-dir, or rattach to natural family.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

#### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (21 pub fields, `hir_builder/ctx/lower_ctx.rs`)
  further into `ProgramCtx` + `ExprCtx<'f>`. `FunctionCtx` already
  carries the per-function half (the `fn_ctx` field); the cluster
  breakdown and why it cannot be done inside `lower_ctx.rs` alone are
  in [`reference.md`](reference.md) (LowerCtx audit S2).

#### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~150 `cg.state` /
  `self.state` access sites).

#### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

#### 10.6 DRY helpers

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes.

- **`bottom_up_rewriter!` declarative macro** (B1). The sema rewriters
  (≈40 files reach for `walk_hir_expr_mut`) duplicate the
  walk + try-rewrite glue. One macro generates the visitor + recursion.
- **`CurrentFnTrackingVisitor`** (B4). `axle_lsp`'s `goto.rs` and
  `references.rs` each maintain a `current_fn: Option<FunctionId>`
  ad-hoc. Lift to a shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  (`hir_codegen/slot.rs`) through a common trait if a third slot kind
  (e.g. captured / phi-backed) is ever added.

#### 10.7 Naming + visibility opportunistic cleanups

Two low-priority residuals, opportunistic pickup :

- **The 14 remaining `pub fn` in `hir_builder/`**, all in
  `hir_builder/mod.rs` (the `AnalyzeOptions` builder plus
  `build_hir_with_opts` / `build_hir_recovering_with_opts` /
  `build_workspace_with_opts`). The three `build_*` are reached only
  through `axle_sema::lib.rs`'s wrappers, so they can drop to
  `pub(crate)`; the `AnalyzeOptions` presets are consumed by the CLI,
  the LSP and `axle_stdlib/build.rs` and stay `pub`. A caller-audit
  must confirm each flip. S4 priority.
- **Doc-comments cross-crate audit** — `axle_common::abi::fn_name`
  alone carries dozens of `pub const` with no `///` (a trailing `//`
  comment instead). A line-by-line sweep is needed to size the gap.
  S3, sprint séparé.

#### 10.8 Runtime — SSOT mémoire

Résidu de l'audit de responsabilité côté `axle_runtime` : rien d'actif, mais
quatre endroits où la même décision est prise plusieurs fois.

- **Le tier d'allocation est déduit, pas porté.** `mem/memory.rs`
  `__axle_runtime_huge_free` retrouve le tier depuis l'alignement du pointeur.
  Ce **n'est pas un bug** — vérifié : glibc rend `base + 16` pour un chunk
  mmap'é (en-tête de chunk), donc jamais 2 MiB-aligné. Ce qui reste est une
  **dépendance non écrite au layout de glibc** (musl / jemalloc pourraient
  rendre un pointeur aligné). Un bit de tier dans l'en-tête fermerait la
  question, comme `STRING_STATIC_LEN_TAG` le fait déjà pour les chaînes.
- **Trois arrondis à la puissance de deux, deux disciplines d'overflow** :
  `mem/arena.rs::align_up` (plain `+`, borné par `CHUNK_SIZE` — argumenté en
  commentaire), `mem/block_cache.rs::class_bytes` et
  `mem/memory.rs::round_up_to_huge` (saturants tous les deux). Un helper commun
  paramétré par la discipline retirerait le risque qu'une quatrième copie
  choisisse au hasard.
- **Trois caches thread-local divergents** — `mem/arena.rs`
  (`MAX_FREELIST_CHUNKS = 8`), `mem/block_cache.rs` (`DEPTH_CAP = 64`, servant
  `shared_cache`), `mem/frame_pool.rs` (`BUCKET_CAP = 1024`), avec des
  politiques cross-thread différentes (`frame_pool` se désactive dès qu'un
  thread est spawné, le cache de blocs laisse n'importe quel thread recycler).
  Un `BoundedFreeList` commun rendrait la politique explicite par site au lieu
  d'implicite.
- **La classe de taille de `shared_alloc` est recalculée à l'exécution**
  (`mem/block_cache.rs::class_bytes` / `class_index`) alors que `sizeof(T)` est
  une constante LLVM au site d'appel (`alloc/heap.rs`). Les deux sont déjà des
  `const fn` ; ce qui manque est de porter la formule dans
  `axle_common::limits`, la seule table que codegen puisse lire, pour la plier
  au site d'appel.

---

#### 6.6 Other open codegen items

- **`a + b + c` is not flattened, so it keeps the O(N²) path.** The variadic
  O(N) lowering (`axle_string_concat_n`) fires on a *flat* `StringConcat` of ≥ 3
  parts — the wide-interpolation shape. A left-folded chain of binary `+` is
  split by `materialize_temps` into nested 2-part concats, so it still pays the
  prefix recopy. Closing it is a sema-side flattening of the `+`-chain into one
  flat `StringConcat`.
- `inkwell::types::BasicTypeEnum::ScalableVectorType` match arms
  — silent dependency on ARM SVE LLVM types. Wait for inkwell to
  gate behind a feature, or add an
  `unimplemented_unreachable_branch!` macro.
- 32-bit hosts unsupported. The `u64` cache keys mitigate the
  immediate issue; full 32-bit support needs a target sweep.
- Spawn ctor thunk (`concurrency/thunk.rs::emit_ctor_alloc_call`)
  still hand-rolls the `malloc + zero-init + ctor call` sequence
  that `alloc/heap.rs::lower_alloc` owns for the non-spawn `new T()`
  path. The RTTI-tag stamp is already shared (`cg.stamp_tag`) and the
  `malloc` goes through `cg.emit_struct_malloc`, but the zero-init /
  ctor-call steps are duplicated. Full unification is
  gated on decoupling `lower_alloc`'s pipeline from its HIR-arg
  source (the thunk already holds unpacked LLVM values, not HIR).

#### 6.7 Deferred-with-rationale (each has a doc-comment at source)

- `is_same_buffer` (`loops/idiom.rs`) — trivial textual check;
  real alias analysis is gated on the ownership rewrite.
- `malloc_array` (`mem/malloc_array.rs`) — runtime count check
  would panic on every dynamic-count site; gated on opt-in flag.
- Linker subprocess timeout (`binary/linker.rs`) — needs
  `wait-timeout` dep or thread+pipe. lld hangs are rare.
- `IdTable::freeze` (`hir_builder/tables/mod.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.
- `runtime_attrs::CATALOG` keys its attributes by **symbol name**, which reads
  like the name-derived-fact landmine but is not one: it describes the frozen
  runtime library and libc, not a per-program fact, so no sema pass can
  disagree with "`malloc` returns noalias". Its hand-copied golden matrix is
  debt, not a risk — do not re-open it as a CONV-001 violation.

---

#### 15.7 LSP handler taxonomy (optional)

`axle_lsp` keeps its handlers as flat top-level modules. The optional
step is foldering each dispatcher handler into `handlers/{hover,
completion, goto_def, code_action, …}.rs` with a stable internal
contract, so the Salsa layer (§7) can plug in per-handler.

Deliberately deferred, and the reason is the trade, not the priority:
the reorg touches every one of the crate's top-level modules (`lib.rs`'s
`pub mod` list plus every `crate::hover::` / `crate::completion::` / …
call site) for a directory rename with no behavioural payoff — no
`tools/watchdogs/check_*.sh` flags the flat layout, and CONV-017 (≤450
production lines) is satisfied everywhere in the crate. Blind,
uncompilable churn across that many files is a worse trade than leaving
it queued for whoever wires the Salsa per-handler plug-in point (§7):
that work touches the same files anyway and is the natural moment to
fold them.

#### 15.8 Sema↔codegen contract P0 violations

The metadata half of this chantier is down to one item: scoped
`!alias.scope` / `!noalias` (§6.3, A-2), which needs an intra-fn
aliasing analysis before it can stamp an `AliasScope` on the access
nodes.

A codegen-wide sweep of the contract (CONV-001…004) finds
`axle_codegen` free of HIR-shape fact re-derivation: no
`fn(&HirExpr | &HirStmt | &HirBlock) -> bool/Option/int/String`
predicate exists, and every consumed fact (index/range signedness,
bounds policy, tail-position, slot class, refcount atomicity,
`static_buf_count`, zero-init, may-throw, return-unit-ness) reads a
sema-stamped field. Two contract follow-ups remain, each blocked on a
stamp sema does not yet emit — both cross-crate, not codegen-local:

- **`Borrows` refcount skip** (`alloc/refcount/mod.rs`
  `refcount_inc`/`refcount_dec`): the "skip the net-zero count bump"
  decision reads the sema-stamped `param_is_borrows`, but keys it on
  `if let HirExprKind::Param(pid) = &inner.kind` — an emission-shape
  choice gated on the operand's `.kind`. Contract-pure fix: stamp the
  net-zero skip on the `RefcountInc`/`RefcountDec` HIR node (axle_hir +
  sema `refcount_balance`) so codegen reads a bool and drops the `.kind`
  unpack. Note this `if let` form is invisible to
  `check_no_kind_match_outside_dispatcher.sh`, whose pattern matches
  only `match &x.kind` / `matches!(&x.kind`, never
  `if let … = &x.kind` — a mechanical-enforcement gap: a future
  fact-deriving `if let … = &e.kind` would evade the gate. Hardening the
  gate to the `if let` form (with fixtures, per §"a gate is tested or it
  is decoration") + whitelisting this legit variant-unpacker is the
  tooling-side companion.
- **RTTI class-descendant closure**: `x is Class` computes the accept
  set in codegen (`expr/rtti.rs::collect_descendants` / `reaches`,
  walking `cg.indices.class_bases`), while the sibling `x is Trait` path
  reads sema's stamped `trait_impl_closure`. Asymmetric — the
  class-descendant closure could be sema-stamped for parity. Low
  priority: it traverses a resolved inheritance index, not HIR expr
  shape.

### 22.3. Deux recouvrements de longueur devenus redondants, à retirer une fois mesurés 🟢

`malloc<T>(n)` a désormais le type `T[]`, donc son récepteur d'index est
stampé `HirLenSource::Header` dès l'abaissement. Deux mécanismes construits
pour l'époque où il était typé `HeapOwned<T>` — et qui répondaient à la place
du type — n'ont plus rien à répondre :

- **`hir_passes::gather_prefetch::buffers::Buffers`** recouvre la longueur
  depuis l'initialiseur déclarant, et son `len_of` ne consulte cette table que
  lorsque le stamp réel vaut `Unknown`. Sa `DeclScan` ne collecte que des
  déclarations `MallocArray`, dont le récepteur est maintenant toujours
  `Header` : la branche paraît morte. Le retrait est une suppression d'une
  centaine de lignes plus le champ `bufs` de la passe — à faire seulement
  après avoir montré, sur les samples `gather_prefetch_*`, que le hint tire
  exactement autant sans elle. Un hint qui cesse de tirer est une perte
  silencieuse, ce que le corpus ne rougit pas.

- **`hir_analyses::len_source::run`** complète le stamp pour
  `HirExprKind::Index` et `HirLValue::Index`, jamais pour
  `HirExprKind::ArrayLen`. Sur un même buffer à compte littéral, `a[i]` peut
  donc valoir `Const(n)` pendant que `a.length` reste une lecture d'en-tête —
  deux précisions différentes pour une même longueur. Le remède est une visite
  de plus ; la question à trancher d'abord est si `.length` *doit* se plier,
  car `bounds-and-length.md` sépare délibérément « la longueur que la garde
  pèse » de « la valeur que le programme observe ».

### 22.4. Deux descentes HIR→CFG ne sont pas passées sur `cfg_descent` 🟢

`hir_shared::cfg_descent` porte la descente structurée partagée, et deux passes
la pilotent : `drop_insertion::local_cfg` et
`loop_bounds_hoist::every_iteration`. Deux autres pilotent encore le
`StructuredBuilder` du kernel elles-mêmes —
`hir_analyses::bounds_redundancy::scan` et `hir_analyses::relational::cfg` — et
elles **divergent déjà** : ni l'une ni l'autre ne modélise `throw`, `try`,
`do`/`while` ou un `for` à la C, et la relationnelle fait traverser douze
statements de nettoyage inchangés. Trois lectures du même langage.

Ce qui les retient n'est pas le câblage, c'est leur forme en **deux temps** :
chacune parcourt le même corps deux fois — une passe qui *enregistre*, une qui
*estampille* — et apparie les deux par numéro de séquence, en s'appuyant sur le
fait que le n-ième accès du second parcours est le n-ième du premier. Le
`Descend` partagé ne contrôle pas cet ordre : il appelle `node(Part)` par nœud,
et c'est le rappel du consommateur qui descend dans les expressions.

Les migrer demande donc de traiter d'abord l'appariement, pas la descente :
soit un identifiant porté par le nœud plutôt que déduit de l'ordre, soit une
descente unique qui rend un `BuiltCfg` mutable que la seconde phase réécrit.
Et le faire « à comportement identique » veut dire garder leur jeu de refus tel
quel via `Descend::admits` — l'élargir changerait quelles fonctions reçoivent
une réponse, dans une passe d'élision de bornes, ce qui se décide avec ses
propres mesures et pas en effet de bord d'un partage.
