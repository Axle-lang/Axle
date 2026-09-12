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
- `BasicTypeEnum::ScalableVectorType` / `BasicValueEnum::ScalableVectorValue`
  match arms — a silent dependency on ARM SVE LLVM types. They live in
  `axle_codegen_kernel/src/builder/{consts,downcast,call_args}.rs`, the only
  crate that still names inkwell's enums; `axle_codegen` cannot reach them.
  Repro: `grep -rn ScalableVector crates/3-codegen/axle_codegen_kernel/src`
  — every arm is a `None` / `Err(shape)` the kernel must spell because the
  enum is exhaustive. Wait for inkwell to gate the variants behind a feature,
  or add an `unimplemented_unreachable_branch!` macro.
- **Nineteen `error::msg::*` factories in `axle_codegen` have no caller.**
  `ARRAY_FILL_VALUE_NOT_REPLICABLE`, `CALLOC_RETURNED_NO_VALUE`,
  `FFI_STRING_FREE_NON_PTR`, `LVALUE_BINDING_HAS_NO_TYPE`,
  `REALLOC_RETURNED_NO_POINTER`, `REFCOUNT_DEC_VOID_RETURN`,
  `REFCOUNT_OP_NOT_POINTER`, `arith_coerce_non_numeric_for_float`,
  `builtin_name_unregistered`, `free_operand_not_pointer`,
  `index_lvalue_non_indexable`, `no_system_signature`,
  `sort_key_unsupported_ty`, `spawn_return_type_unsupported`,
  `struct_pattern_field_idx_oor`, `system_fn_returned_void` and their
  siblings. `pub` items in `error::msg`, so `dead_code` never reports them.
  Repro: for each `pub const` / `pub fn` in `src/error/msg/*.rs`, grep
  `msg::<name>` over `src/` and `tests/` — a zero count is a message no
  program can ever read. Several are only kept alive by the `assert_ne!`
  tests that compare two sibling factories, which is a pair of dead
  factories checking each other. Deleting one means deleting its test; the
  guard against re-introduction is that same grep, run as a gate.
- **`byte_gep` is still the raw `unsafe` door while every element GEP carries
  a proof.** `element_addr` takes an `IndexProof`, so no spelling reaches
  `inbounds` on an element without evidence. A byte-granular step has no such
  door: six sites open `unsafe { cg.ir().byte_gep(...) }` —
  `alloc/arena_alloc.rs`, `builtins/strings.rs` (×2),
  `builtins/string_clone.rs` (×2), `loops/idiom.rs`. Each carries a concrete
  `// SAFETY:`, so no rule is broken; what is missing is the mechanism that
  makes the claim checkable instead of written. Repro:
  `grep -rn "unsafe {" crates/3-codegen/axle_codegen/src` — every hit is a
  `byte_gep` (plus the env-var sets in `binary/lib_lookup.rs`'s tests).
  Closing it means extending the kernel's `bounds` to a byte offset, which is
  a design change and not a cleanup. The guard once it exists: the same lint
  shape as `raw-cond-br-outside-region`, over `byte_gep`.
- **`LocalSlot::read` is dead behind an `#[allow(dead_code)]`.**
  `hir_codegen/slot.rs`, with a doc that says so: "Today's only call site is
  `expr::load_local`, which prefers to inline the match". It does not call it
  either. Repro: `grep -rn "\.read(" crates/3-codegen/axle_codegen/src` —
  the five hits are all `ParamSlot::read`, one of them a test. Kept "for
  symmetry with `ParamSlot::read`", which is the shape CLAUDE.md §6 names: no
  dead code kept in case. Either delete it, or give `expr::load_local` a
  reason to route through it.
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

### 22.4. Deux descentes HIR→CFG ne sont pas passées sur `cfg::descent` 🟢

`axle_hir_facts::cfg::descent` porte la descente structurée partagée, et deux passes
la pilotent : `drop_insertion::local_cfg` et
`loop_bounds_hoist::every_iteration`. Deux autres pilotent encore le
`StructuredBuilder` du kernel elles-mêmes —
`hir_analyses::bounds_redundancy::scan` et `hir_analyses::relational::cfg` — et
elles **divergent déjà** : ni l'une ni l'autre ne modélise `throw`, `try`,
`do`/`while` ou un `for` à la C, et la relationnelle fait traverser douze
statements de nettoyage inchangés. Trois lectures du même langage.

**Ce qui les retient n'est pas le même obstacle**, et ce n'est pas non plus le
câblage. Vérifié dans les deux fichiers :

- **`bounds_redundancy::scan` est bien en deux temps.** Il parcourt le corps
  deux fois — un parcours qui *enregistre* chaque accès indexé, un qui
  *estampille* la `BoundsCheckPolicy` de ceux que la dominance a élus — et
  apparie les deux par **numéro de séquence**, en s'appuyant sur le fait que le
  n-ième accès du second parcours est le n-ième du premier. `descend` ne rend
  qu'un `BuiltCfg` sur un corps **immuable** : il n'a pas de seconde phase
  mutable, et la donner en dupliquant l'ordre d'évaluation dans un jumeau
  `DescendMut` recrée la divergence qu'on retire. Il faut un seul ordre décrit
  une fois, consommé dans les deux sens.

- **`relational::cfg` n'est *pas* en deux temps** — son propre `//!` le dit :
  « the payload is assembled first and the builder mints the node for it, so no
  id is ever computed here », il n'y a pas de seconde liste à tenir en phase. Ce
  qui le retient est le **vocabulaire de `Part`** : la relationnelle a besoin de
  nœuds d'hypothèse *polarisés* (`if (i < n)` prouve `i < n` dans une branche et
  `i ≥ n` dans l'autre, cf. `cfg::wire::assume_payload(cond, truth)`), et
  `cfg::descent` frappe `guard_true`, `guard_false`, `exit_join` et les jonctions
  de branche toutes sous le même `Part::Synthetic` opaque. Un consommateur ne
  peut pas distinguer « l'arme vraie de cette condition » d'« une jonction ».
  L'ouvrir demande une variante qui nomme la garde et sa polarité (`Part::Guard
  { cond, truth }`), ce qui est une extension petite et bien définie — et c'est
  le prérequis réel de cette migration-là.

Et le faire « à comportement identique » veut dire garder leur jeu de refus tel
quel via `Descend::admits` — l'élargir changerait quelles fonctions reçoivent
une réponse, dans une passe d'élision de bornes, ce qui se décide avec ses
propres mesures et pas en effet de bord d'un partage. La garde de cette mesure
existe : `bounds_redundancy_ir.rs` et `relational_bound_ir.rs` côté intégration,
qui doivent rendre le **même** nombre de gardes élidées avant et après.

## §31. `int_eval` dérive un fait partagé depuis `hir_builder` 🟢

`hir_builder/int_eval/` (456 l.) plie une expression littérale en `i64` sous une
politique de débordement, et `hir_passes/const_fold` la lit précisément pour que
« les mêmes règles de débordement / division par zéro qui pilotent le contrôle
de débordement d'un `let` décident aussi ce qui est plié » — une exigence de
réponse unique, énoncée en prose et tenue par le seul `use`.

Il ne descend pas dans `axle_hir_facts` tel quel : la politique de débordement
*est* une décision, et le critère (2) de ce crate la refuse. Ce qui descendrait
est la partie qui n'en est pas une — le pliage lui-même — la politique restant
un paramètre du site appelant. À trancher avant de bouger quoi que ce soit.

## §32. `HirProgram` porte 39 tables annexes 🟡

52 champs publics, dont 39 collections, dont **10 clées par `HirNodeId`** —
portant notamment un `Interval` et trois `Dbc`, c'est-à-dire de l'état de
domaine abstrait sur le crate de contrat.

`axle_hir::verdict` argumente contre exactement cette forme : « a side table
keyed by `HirNodeId` does not travel with a cloned subtree — the clone gets
fresh ids the table has no entry for (the fact is lost) while the old id may be
reissued to an unrelated node (the fact is transplanted onto it) ». Le crate
héberge l'argument et le contre-exemple.

Scinder `HirProgram` / `HirFacts` ne règle rien : ce sont les mêmes tables avec
les mêmes clés, donc le même danger, et seul le nom de la responsabilité change.
Le travail utile est **table par table**, une question chacune : pourquoi ce
fait n'est-il pas un champ sur le nœud ? La réponse est parfois bonne (codegen a
besoin d'une recherche à l'échelle du programme, `call_site_unwind_cleanups`),
parfois non. Les dix ne se traitent pas ensemble.

## §35. Une dérivation à l'échelle du programme est refaite jusqu'à neuf fois 🟢

`axle_hir_facts::ownership::retention::OwnershipFacts::build` parcourt tout le
programme (résolution d'appel, table de propriété par paramètre, plus la
saturation interprocédurale de `param::store_away`) et est reconstruite à **9**
sites de production, dont deux dans `escape` seul (`escape/mod.rs:109` et
`:124`). `axle_hir::query::indices::TypeIndices::compute` l'est **5** fois
(`zero_init.rs:32`, `exception_check.rs:55`, `no_constructor.rs:24`,
`drop_insertion/mod.rs:305`, `collectors.rs:895`).

Ce n'est pas une divergence — c'est la même réponse recalculée, donc le coût
est du temps de compilation et rien d'autre. La forme du correctif n'est pas
un cache : c'est une place où le fait vit une fois pour la durée d'un run.
`OwnershipFacts` est le cas dur, et pour une raison énoncée
(ledger S3-001) : il garde un snapshot autonome parce qu'il survit à un emprunt
mutable du programme.

## §40 — Un registre vivant ne traverse pas deux passes

`field_reclaim` et `drop_insertion` libèrent toutes deux de la mémoire atteinte
par un champ. Chacune a **son** registre, construit par fonction, donc les deux
espaces de backing sont disjoints : un `claim` de l'une ne peut pas répondre
`Held` à l'autre.

**Ce qui est fermé.** Les deux passes partagent désormais le *vocabulaire de
place* (`axle_hir_facts::place::receiver` — `PlaceRoot`,
`projection_field_key`, `lvalue_field_key`), donc elles ne peuvent plus diverger
sur ce qu'est un receveur. Et `field_reclaim` modélise le store comme un
`rebind` : une place porte une **suite de générations**, un store termine celle
qu'il déplace et commence la suivante, et la dernière est remise au teardown par
`withhold(HeldByTeardown)` en fin de parcours. La répartition entre les deux
producteurs est donc un fait que le registre porte, par génération.

**Ce qui reste.** Le plafond *entre* les deux. Il demande un registre unique,
vivant pendant les deux parcours — donc soit une passe unique, soit un état qui
survit entre deux rangs de la table, là où chaque passe prend aujourd'hui
`&mut HirProgram` et ne transmet rien.

**Deux corrections à la formulation d'origine de cette entrée :**

1. *Partager `Withheld` / `ReleasePlan` n'est pas souhaitable.* `ReleaseLedger`
   est générique sur `R` et `P` précisément pour que chaque producteur garde son
   vocabulaire : les motifs de `drop_insertion` (`MovedOut`, `CallerOwned`, …)
   et ceux de `field_reclaim` (`NotEligible`, `ValueReadsField`, …) répondent à
   des questions différentes. Ce qui devait être partagé, c'est la **clé**, et
   ça l'est.
2. *Amorcer le registre de `drop_insertion` avec les dépôts de `field_reclaim`
   ferait fuir.* Un `withhold` est collant et porte sur la place ; le teardown
   se verrait alors refuser la libération de la valeur **finale**. Ce n'est
   correct que sous une identité par valeur, c'est-à-dire sous le `rebind`
   ci-dessus, et donc sous un parcours unique et ordonné.

**Risque.** Réécriture d'une passe mémoire. Branche à soi, `--alloc-stats` sur
tout le corpus des deux côtés.

---

## §80. Un type LLVM est minté au site de lowering, pas demandé au mapper 🟡

`hir_codegen/types.rs::HirTypeMapper` est la porte `HirType` → `BasicTypeEnum`
— elle porte le cache des layouts nommés, les classes-handle (`i32` de
registre), les `T | null` tagués, les traits sans layout propre. Elle n'est pas
la seule à produire des types LLVM.

Comptés sur `axle_codegen/src` :

| forme | sites |
|---|---|
| `context.iN_type()` / `bool_type()` / `ptr_type()` | 269 |
| `.fn_type(…)` — une signature construite sur place | 125 |
| `.struct_type(…)` | 12 |

**Ce n'est pas une violation de CONV-001**, et il faut le dire pour que
l'entrée ne soit pas relue comme telle : CONV-001 admet explicitement qu'un
`&HirType` est une donnée que codegen lit pour choisir ses types LLVM. Le coût
est ailleurs — une signature assemblée à la main peut nommer une largeur et en
construire une autre, ce qui n'est signalé qu'au `module.verify()`, loin du
site. `builtins/bits.rs` a livré exactement cette forme.

**Ce qui est désormais tenu** : les en-têtes d'objet runtime, et les 38 symboles
que `abi::runtime_fn` catalogue. Un en-tête de tableau, de chaîne ou de
`Shared<T>` se lit par une porte du kernel qui prend son offset *et* sa largeur
au même bloc de `axle_common::limits`, donc aucun site ne peut plus atteindre la
bonne fente à la mauvaise largeur. Le tag `__type_id` suit la même règle par des
portes côté codegen (`rtti_tag`), le kernel ne pouvant pas décider quelle fente
le porte sans nommer une famille de classes — ce que R-09 lui refuse.
`declare_runtime` construit la signature depuis la ligne du tableau au lieu de
la recevoir du site. Le garde entre sites qui existait déjà ne voyait pas ce
cas-là : il compare une déclaration à ce que le *premier* site avait demandé,
donc tous les sites d'accord entre eux et tous en désaccord avec le runtime
passaient. Reste ouvert ce que le tableau ne couvre pas — les intrinsèques LLVM
et les symboles SIMD par forme, qui n'ont pas de ligne et n'en veulent pas.

**Ce qui le bloque** : rien de conceptuel, mais le périmètre n'est pas un seul
geste. Les 269 `iN_type()` ne sont pas tous la même chose — certains sont la
traduction d'un `HirType` (à faire passer par le mapper), d'autres sont la
largeur *de l'ABI runtime* (`i64` de slot, `i32` de compteur de refcount, `i1`
de prédicat), qui ne vient d'aucun `HirType` et n'a rien à faire dans le mapper.
Trier les deux est le travail ; poser une porte avant de l'avoir fait
déplacerait simplement le problème.

**Et la question à ne pas confondre avec celle-là** : faire parler le kernel en
`HirType` est refusé par R-09, et pas pour la forme. `axle_codegen_kernel` vaut
ce qu'il vaut parce que ses tests montent un module LLVM jouet en dix lignes ;
s'il nommait `HirType`, tester une région de blocs demanderait de fabriquer du
HIR, et un bug du φ se cacherait derrière un bug de la politique sema.

## §81. Une entrée `pub` d'une table SSOT meurt sans que rien ne rougisse 🟢

`labels.rs` et `error/msg/*` sont les deux tables que CONV-005…009 rendent
obligatoires : un label LLVM et un message de diagnostic s'écrivent là et nulle
part ailleurs. Leurs entrées sont `pub` dans un `pub mod`, donc `dead_code` ne
les voit jamais. Quand le dernier site qui lisait une entrée disparaît, l'entrée
reste, et le prochain lecteur de la table croit qu'elle décrit un chemin vivant.

Une vingtaine d'entrées sont dans cet état, toutes antérieures à la campagne
des portes du kernel :

| fichier | entrées |
|---|---|
| `labels.rs` | `LL_MCALL`, `LOOP_PREFIX_WHILE` / `_DO` / `_FOR` / `_INFINITE`, `LL_FOR_BIND`, `LL_LOOP_BODY`, `LL_LOOP_EXIT`, `LL_ALLOC_SIZE`, `LL_HEAP_ALLOC`, `LL_ARENA_ALLOC`, `LL_TRY_UNWRAP_IS_UNIQUE`, `LL_ARR_DATA_BYTES`, `LL_ARR_TOTAL_BYTES`, `LL_FPTOSI`, `LL_CPD`, `LL_ID`, `LL_JOIN_RESUME_STATUS` |
| `error/msg/invariants.rs` | `FFI_STRING_FREE_NON_PTR`, `REALLOC_RETURNED_NO_POINTER`, `LVALUE_BINDING_HAS_NO_TYPE`, `ARRAY_FILL_VALUE_NOT_REPLICABLE`, `REFCOUNT_OP_NOT_POINTER`, `REFCOUNT_DEC_VOID_RETURN` |
| `error/msg/cast.rs` | `arith_coerce_non_numeric_for_float` |

**Repro** — une passe de fréquence d'identifiants sur `crates/**/*.rs` : une
entrée dont le nom n'apparaît qu'à sa propre ligne de définition n'est lue par
personne. Deux minutes en Python, et c'est aussi ce qui a trouvé celles que la
campagne des portes venait d'orphaniner.

**Le garde qui le tiendrait fixé** : un `check_*` qui compte les occurrences de
chaque `pub const LL_*` / `pub const *: &str` de ces deux arbres et refuse celles
qui n'en ont qu'une. Écrit contre la forme rustfmt (`pub const NOM:` en début de
ligne), avec une fixture qui porte une entrée morte et doit être rejetée. Le
nettoyage sans le garde ne vaut qu'une fois : la table repart en dette à la
prochaine campagne qui remplace un chemin d'émission.
