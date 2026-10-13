# Refactor & maintenance 🔧

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Dette technique iso-comportement. Aucun changement de surface observable.*

---

### 10. Maintenance refactors

#### 10.1 Oversize files (> 450 LoC) — split needed

The cap is `axle_internal_lint` `file-too-long`'s (CONV-017), which scans only
`.rs`; a `.axle` file over the cap is invisible to the rule, so the ones taken up
here are read off the stdlib by hand. The demo programs under `tests/programs/`
also exceed the cap and are not listed: they are sample sources, not shipped
surface.

Repro for the whole table: `for f in $(find crates/5-stdlib/axle_stdlib/axle -name '*.axle'); do n=$(wc -l < "$f"); [ "$n" -gt 450 ] && echo "$n $f"; done | sort -rn`.

A verdict of **one subject** means the file reads as a single responsibility the
cap misprices; a verdict naming a seam is a CONV-018 split, and is soft
(judgement, not a rule the lint can hold).

| Fichier                                       | LoC | Recommandation |
|-----------------------------------------------|-----|----------------|
| `axle_stdlib/axle/text/text.axle`             | 1330 | One subject: the free functions over the primitive `string` its module doc names. Its single class, `StringBuilder` (a mutable byte buffer, the last third), is where a seam would be if one were wanted; the free functions are not. |
| `axle_stdlib/axle/io/io.axle`                 | 1066 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Soft/judgment item. |
| `axle_stdlib/axle/text/json.axle`             | 843 | CONV-018 split along the two surfaces its own module doc names: validation (`jsonValidate` + the recursive-descent parse) and the stringification helpers (escape / quote / primitive converters). Soft/judgment item. |
| `axle_stdlib/axle/collections/hashmap.axle`   | 656 | One subject: one pure-Axle SwissTable `HashMap<K, V>`; the private `__*` helpers are its own internals. |
| `axle_stdlib/axle/net/net.axle`               | 615 | One subject: the TCP transport (`Wire`, `Socket`, `ServerSocket`, `InetAddress`) plus the two stream adapters, whose whole job is to carry `std/io`'s method shapes exactly so conformance stays a one-word change — adapters beside the socket that mints them. |
| `axle_stdlib/axle/collections/arraylist.axle` | 597 | One subject: one `ArrayList<T>`; the `__introsort*` / `__radixSort` family is the private sort backend of the same buffer. |
| `axle_stdlib/axle/text/boxing.axle`           | 581 | One subject: the radix (binary / hex / octal) surface the primitive-method table has no row for, plus the two static-utility facades (`Float`, `Char`) it likewise does not admit. |
| `axle_stdlib/axle/io/path.axle`               | 572 | One subject: `Path` and the lexical helpers it is built from; the ISO C stdio bindings are a confinement inside it, not a second subject. |
| `axle_stdlib/axle/concurrent/concurrent.axle` | 569 | CONV-018 split along the five groups its section banners name (async, locks & conditions, channels, atomics, synchronization aids): 10 classes + 2 traits in one file. Soft/judgment item. |
| `axle_stdlib/axle/time/datetime.axle`         | 508 | One subject: UTC calendar time over `i64` millis, with `LocalDateTime` as its single class. |
| `axle_stdlib/axle/text/version.axle`          | 489 | One subject: SemVer 2.0.0 parse / validate / compare — free functions over one grammar, no class. |
| `axle_stdlib/axle/text/url.axle`              | 455 | One subject: RFC 3986 percent-encoding plus best-effort component decomposition — free functions, no class. |
| `axle_stdlib/axle/net/httpcall.axle`          | 451 | One subject: one request built and sent, with `HttpRequest` as its single class. |

#### 10.2 Folder re-clustering proposed

**Les deux items d'origine sont clos le 2026-10-01, et l'un des deux l'était
déjà.** Le premier visait la racine de `hir_codegen/` (`slot.rs`, `spill.rs`,
`array_storage.rs`, `termination.rs`, `exit.rs` → `lowering_helpers/`) : la
racine ne contient plus que `mod.rs`, le déménagement ayant été fait sous une
autre forme par le lot FLAT-6 (`state/{slot,spill,shared_state}` +
`exit/termination` + `types/array_storage`), `hir_codegen/mod.rs` gardant les
anciens noms plats vivants par ré-export. Le second (`ctx/attr/` « dans son
propre dossier sous optimization ») portait une **forme fausse** : un
`optimization/attr/` aurait créé deux dossiers pour une seule famille, à côté
du `optimization/attrs/` qui l'attendait déjà. Exécuté en **fusion** —
`ctx/attr/names.rs` → `optimization/attrs/names.rs`, `ctx/attr/api.rs` →
`optimization/attrs/memory_effect.rs` (le nom `api` ne disait rien, CONV-039) —
et `optimization/attrs/mod.rs` absorbe le `//!` qui expliquait la glue. Aucune
visibilité élargie : les items déplacés étaient `pub`, et `memory_effect_spec`
est `pub(in crate::hir_codegen)`, une portée **absolue** que la profondeur ne
touche pas.

Ce qui reste, trouvé en chemin :

- `axle_codegen/src/hir_codegen/ctx/` — `cleanup/` (le dispatcher `Cleanup` et
  l'ordre partagé des chaînes de sortie propre et de déroulement) et
  `cleanup_chain.rs` (les méthodes de vidage sur `ProgramCodegen`) sont un
  **mécanisme**, pas un carrier : leur famille naturelle est `exit/`, où vit
  déjà la chaîne de sortie de corps. Ce qui les retient est la portée — leurs
  lecteurs sont `runtime/synchronized.rs` et
  `exceptions/{throw,unwind,post_call_check}.rs`. Repro :
  `git grep -ln 'cleanup_chain\|ctx::cleanup' -- crates/3-codegen/axle_codegen/src`.

#### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (114 `cg.state` /
  `self.state` access sites in `axle_codegen/src`, `git grep
  -c 'cg\.state\|self\.state'`).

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
  (45 files under `crates/2-sema` reach for `walk_hir_expr_mut`; repro:
  `git grep -l walk_hir_expr_mut -- crates/2-sema | wc -l`) duplicate the
  walk + try-rewrite glue. One macro generates the visitor + recursion.
- **`CurrentFnTrackingVisitor`** (B4). `axle_lsp`'s `goto.rs` and
  `references.rs` each maintain a `current_fn: Option<FunctionId>`
  ad-hoc. Lift to a shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  (`hir_codegen/slot.rs`) through a common trait if a third slot kind
  (e.g. captured / phi-backed) is ever added.
- **`#[allow(clippy::too_many_arguments)]` — five sites left.** The most
  cited, `emit_range_compare`, is done (it takes a `RangeCompare`); the rest
  still take a flattened argument list. Each is a group that travels
  together and wants a named `XxxPlan` / `XxxSpec` / `XxxLayout` (CONV-014) —
  the gain is not lines but the inversion made impossible. Repro:
  `grep -rn "too_many_arguments" crates/2-sema crates/3-codegen`.

#### 10.7 Naming + visibility opportunistic cleanups

Two low-priority residuals, opportunistic pickup :

- **`hir_builder/mod.rs`'s three free `pub fn`** —
  `build_hir_with_opts` / `build_hir_recovering_with_opts` /
  `build_workspace_with_opts`. All three are reached only through
  `axle_sema::lib.rs`'s wrappers, so they can drop to `pub(crate)`. The
  `AnalyzeOptions` builder is the file's other `pub` surface and stays
  `pub` at every method: its consumers are outside the crate (the CLI, the
  LSP, `axle_stdlib/build.rs`), which is what a builder's `pub` means.
  A caller-audit must confirm each of the three flips. S4 priority.
- **Doc-comments cross-crate audit** — `axle_common::abi::fn_name`
  alone carries dozens of `pub const` with no `///` (a trailing `//`
  comment instead). A line-by-line sweep is needed to size the gap.
  S3, sprint séparé.

#### 10.8 Runtime — SSOT mémoire

Résidu de l'audit de responsabilité côté `axle_runtime` : rien d'actif, mais
quatre endroits où la même décision est prise plusieurs fois.

- **Le tier d'allocation est déduit, pas porté.** `mem/heap/memory.rs`
  `__axle_runtime_huge_free` retrouve le tier depuis l'alignement du pointeur.
  Ce **n'est pas un bug** — vérifié : glibc rend `base + 16` pour un chunk
  mmap'é (en-tête de chunk), donc jamais 2 MiB-aligné. Ce qui reste est une
  **dépendance non écrite au layout de glibc** (musl / jemalloc pourraient
  rendre un pointeur aligné). Un bit de tier dans l'en-tête fermerait la
  question, comme `STRING_STATIC_LEN_TAG` le fait déjà pour les chaînes.
- **Trois arrondis à la puissance de deux, deux disciplines d'overflow** :
  `mem/arena/chunk.rs::align_up` (plain `+`, borné par `CHUNK_SIZE` — argumenté en
  commentaire), `mem/recycle/block_cache.rs::class_bytes` et
  `mem/heap/memory.rs::round_up_to_huge` (saturants tous les deux). Un helper commun
  paramétré par la discipline retirerait le risque qu'une quatrième copie
  choisisse au hasard.
- **Trois caches thread-local divergents** — `mem/arena/chunk.rs`
  (`MAX_FREELIST_CHUNKS = 8`), `mem/recycle/block_cache.rs` (`DEPTH_CAP = 64`, servant
  `shared_cache`), `concurrency/frame_pool.rs` (`BUCKET_CAP = 1024`), trois
  plafonds et trois structures pour une même politique (n'importe quel thread
  recycle dans son propre cache, borné). Un `BoundedFreeList` commun rendrait
  la politique explicite par site au lieu d'implicite.
- **La classe de taille de `shared_alloc` est recalculée à l'exécution**
  (`mem/recycle/block_cache.rs::class_bytes` / `class_index`) alors que `sizeof(T)` est
  une constante LLVM au site d'appel (`alloc/heap.rs`). Les deux sont déjà des
  `const fn` ; ce qui manque est de porter la formule dans
  `axle_common::limits`, la seule table que codegen puisse lire, pour la plier
  au site d'appel.

---

#### 6.13 Trois distinctions portées par un nom ou un commentaire, pas par un type

Chacune est sûre aujourd'hui parce qu'aucun appelant ne se trompe. Le coût est
que rien n'empêcherait le prochain, et les trois se ferment de la même façon —
mettre la distinction dans le type (CONV-016).

- **`sortKey` et `compare` ne décrivent pas le même ordre sur les zéros.**
  `sortKey` mappe `-0.0` et `+0.0` sur des clés distinctes (`-0.0` trie avant),
  `compare` suit l'égalité IEEE et les dit égaux. Inoffensif pour un tri — les
  deux zéros sont adjacents — mais les deux primitives ont pour contrat de
  reproduire le même ordre total. À verrouiller par un test comparant
  `sign(compare(a, b))` à l'ordre non-signé des clés, zéros et NaN inclus.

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
- **Nineteen `error::msg::*` factories Le compte était déjà faux dans son énoncé — la ligne
  annonçait dix-neuf et n'en nommait que **seize** — et il l'est devenu dans son
  fond : **aucun des seize noms n'existe plus nulle part**, `git grep` sur le
  dépôt ne les rend que dans ce fichier-ci. Plusieurs ont été consolidés ou
  renommés en chemin (`expected_pointer_at("free" / "refcount_dec" /
  "ffi_string_free")`, `runtime_basic_call_returned_void`,
  `ARRAY_REPEAT_STACK_ALLOCA_NON_REPLICABLE_FILL`,
  `builtin_registry_name_unknown`, `index_receiver_not_indexable`, …). Re-compté
  à neuf : la table de messages déclare **222** entrées et la table de labels
  **614**, et **aucune** n'est sans lecteur hors de sa propre racine de table —
  un mensonge que `dead_code` ne verrait pas, les deux étant des `pub` items dans
  des modules `pub`.
  Le **gate** que la ligne demandait existait déjà, mais en `.sh`
  (`check_no_dead_ssot_entry.sh`). La consigne du propriétaire — une règle
  mécanique neuve est une passe d'`axle_internal_lint`, jamais un script de plus —
  l'a fait migrer en **`dead-ssot-entry`**, et le `.sh`, ses fixtures et ses deux
  `expect_gate` partent avec : deux foyers pour une règle, c'est ce que la
  doctrine interdit. La passe est **plus forte** que le script qu'elle remplace —
  elle lit les déclarations sur l'arbre syntaxique, donc un `#[cfg(test)] pub
  const` de `labels.rs` n'est pas une entrée de table — et son cas rouge est
  pinné par deux fixtures dans `tests/passes.rs`.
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
- **Re-export glue that reads as dead code.** Six wiring files of
  `axle_codegen` (`hir_codegen/mod.rs`, `expr/mod.rs`, `expr/leaves/mod.rs`,
  `stmt/mod.rs`, `alloc/mod.rs`, `runtime/mod.rs`) carry
  `#[allow(unused_imports)] pub(crate) use super::{…}` — an idiom the child
  modules consume through `super::Foo`, an indirect use the lint does not
  credit. The pattern is explained once, at `hir_codegen/expr/mod.rs:36-38`;
  the other five name it nowhere, so an outsider meets the `#[allow]` first.
  Two gestures: point each of the five at that one explanation, and confirm
  every re-exported symbol still has a child consumer — the file splits
  likely retired some, and those leave. Repro:
  `grep -rn "allow(unused_imports)" crates/3-codegen/axle_codegen/src`.
- **A `stmt/dispatcher.rs` header that outlived its mechanism.** `:132-137`
  announces "Statements whose runtime implementation is pending…", but the
  constructs it names are not pending: `TryCatch` routes to
  `exceptions::lower_try_catch`, `Synchronized` to
  `synchronized::lower_synchronized`, and the two arms that still return
  `internal_err` (`Defer`, removed by `drop_insertion`; `NestedItemRef::Type`,
  E0705) are **defence in depth**, each already naming the upstream check that
  makes it unreachable. The
  header contradicts the six lines under it; rewrite it to say the arms are
  depth, not a pending implementation.
- **Raw-cast triage not done.** The bulk of `as usize` is the benign
  `Id.0 as usize`. Two classes want sorting: a `len()` / count narrowed to a
  smaller type (needs `try_from`, or a justification naming the
  `axle_common::limits` bound), and a literal narrowed below 64 bits (must
  pass `int_eval`'s `fits` first). The 32-bit decision is the cheap close:
  declare 64-bit-only once and hold it with the same `compile_error!`
  `axle_runtime` already carries (`exception/native_throw.rs`), in the
  crates whose `u64 as usize` would truncate. Repro:
  `grep -rn " as usize" crates/2-sema crates/3-codegen`.
- **No gate holds "one `unsafe` = one `// SAFETY:`".** Every production
  `unsafe` in `crates/3-codegen` carries its `// SAFETY:` today, but a new
  one without it goes unnoticed — the rule rides discipline, not a pass.
  Remedy is an `axle_internal_lint` pass over the syntax tree (never a
  `check_*.sh`), with the reject/accept fixtures `tests/passes.rs` needs.
  Separately, both `// SAFETY:` blocks of `mem/malloc_array.rs` bound the
  `count × sizeof` product without naming the `axle_common::limits`
  constant that makes it non-overflowing; name it.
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

- **`Borrows` refcount skip** (`alloc/refcount/inc.rs` + `dec.rs`
  `refcount_inc`/`refcount_dec`): the "skip the net-zero count bump"
  decision reads the sema-stamped `param_is_borrows`, but keys it on
  `if let HirExprKind::Param(pid) = &inner.kind` — an emission-shape
  choice gated on the operand's `.kind`. Contract-pure fix: stamp the
  net-zero skip on the `RefcountInc`/`RefcountDec` HIR node (axle_hir +
  sema `refcount_balance`) so codegen reads a bool and drops the `.kind`
  unpack. Note this `if let` form is invisible to the lint rule
  `kind-match-outside-dispatcher` (CONV-002), which asks its question on
  the variants being matched but only ever from `ExprMatch` and from a
  `matches!` invocation — an `if let HirExprKind::… = &e.kind` is a third
  spelling of the same decision and is not visited. A future
  fact-deriving `if let … = &e.kind` would therefore evade the gate.
  Hardening the rule to that form, with the reject/accept pair its
  `tests/passes.rs` cases already carry, and whitelisting this one
  legitimate variant-unpacker, is the tooling-side companion.
- **A residual `TypeParam` reaches codegen as a mute `i8`.**
  `hir_codegen/types/table.rs:233` maps `HirType::TypeParam(_)` to
  `IntBits::B8`, where the sibling `Error` arm one line below returns
  `internal_err`. The comment justifies it ("a generic *template* body…
  emitted into the bitcode and never called"), but nothing gates the
  "never called" claim: a residual `TypeParam` in a body codegen does emit
  miscompiles with no diagnostic. Decide — a typed refusal, or a check that
  pins the template-body claim. The `Debug`-keyed monomorphisation key
  (`hir_builder/ctx/generics.rs:49`, injective only because `HirType`'s
  derived `Debug` happens to be) is the adjacent half, already recorded in
  `§0.05` as disproportionate to make structural.
- **`HirCallTarget::TraitMethod` carries a bare `u32`.**
  `call_target.rs:36` — `method_index: u32` indexes
  `HirTypeDef::Trait.methods`. CONV-016 wants a newtype; no neighbour can
  be swapped for it today, so this is low value, but a second bare index of
  the same shape would be silently interchangeable. Fold into whoever
  touches the dispatch target next.

### 22.4. Deux descentes HIR→CFG ne sont pas passées sur `cfg::descent` 🟢

`axle_hir_facts::cfg::descent` porte la descente structurée partagée, et deux passes
la pilotent : `drop_insertion::local_cfg` et
`loop_bounds_hoist::unconditional` (fn `unconditional_accesses` ; `every_iteration`
n'est qu'un nom de test). Deux autres pilotent encore le `StructuredBuilder` du
kernel elles-mêmes — `hir_analyses::bounds_redundancy::scan` et
`hir_analyses::relational::cfg`, exactement deux, aucune troisième — et elles
**divergent déjà** : trois lectures du même langage qui ne s'accordent ni sur
leur couverture ni sur leur structure.

La version précédente de cette entrée portait quatre faits faux, et le plus
grave inversait le remède :

- ~~« ni l'une ni l'autre ne modélise `throw` »~~ — **faux pour la
  relationnelle**, qui modélise `throw` en terminateur (`graph/cfg/stmt.rs:54-59`).
- ~~« douze statements de nettoyage inchangés »~~ — il y en a **treize**
  (`stmt.rs:135-147`), et `ReclaimSlot` est traité à part, dans la spine de la
  place (`stmt.rs:123-127`).
- Divergence **non relevée** : `scan` modélise `ForOf` (comme un `while` sur
  l'itérable, `scan.rs:274-277`), la relationnelle non (elle tombe dans son arm
  par défaut, `stmt.rs:151`).
- **`relational::cfg` *est* en deux temps**, et c'est le point qui change tout :
  `build_units` marche la passe sur un **clone** du corps
  (`relational/dataflow/units.rs:70-71`), puis la phase 4 — « the only mutable
  walk, and the only place the real body is touched » (`relational/mod.rs:229`)
  — re-marche le **corps réel** (`mod.rs:243-244`), et les deux sont appariés par
  le **même** compteur `access_ix`, remis à zéro à chaque marche, avec le
  commentaire « The counter advances in both phases so the numbering stays
  aligned » (`graph/cfg/expr.rs:103-125`). Le `//!` que l'entrée citait parle de
  l'absence d'une liste *parallèle au graphe*, pas de l'absence d'une seconde
  *marche* : la phase que l'entrée croyait propre à `scan` est **commune aux
  deux**.

**Ce qui les retient, dans l'ordre où ça bloque :**

1. **L'obstacle partagé — la seconde marche mutable appariée par numéro
   d'accès.** Les deux parcourent le corps deux fois : une marche qui
   *enregistre* chaque accès indexé, une qui *estampille* la
   `BoundsCheckPolicy` de ceux que l'analyse a élus, appariées par le fait que
   le n-ième accès du second parcours est le n-ième du premier. `descend` ne
   rend qu'un `BuiltCfg` sur un corps **immuable** : il n'a pas de seconde phase
   mutable, et la donner en dupliquant l'ordre d'évaluation dans un jumeau
   `DescendMut` recrée la divergence qu'on retire. Il faut un seul ordre décrit
   une fois, consommé dans les deux sens — **et ce mécanisme n'existe pas
   aujourd'hui**.
2. **L'obstacle propre à `relational` — le vocabulaire de `Part`.** La
   relationnelle a besoin de nœuds d'hypothèse *polarisés* (`if (i < n)` prouve
   `i < n` dans une branche et `i ≥ n` dans l'autre, cf.
   `graph/cfg/wire::assume_payload(cond, truth)`), et `cfg::descent` frappe
   `guard_true`, `guard_false`, `exit_join` et les jonctions de branche toutes
   sous le même `Part::Synthetic` opaque (`descent.rs:250-266, 380`). Un
   consommateur ne peut pas distinguer « l'arme vraie de cette condition »
   d'« une jonction ». L'ouvrir demande une variante qui nomme la garde et sa
   polarité (`Part::Guard { cond, truth }`), et elle doit couvrir aussi le cas
   `if`, où `descent` ne mint **aucun** nœud synthétique parce que les bras
   *sont* le nœud-condition (`descent.rs:241-246`). C'est une extension petite
   et bien définie — le prérequis réel de cette migration-là.

**Une troisième divergence, de structure et non de couverture** : `descent`
joint un `if` par `close_branch`, qui mint un nœud-jonction
(`descent.rs:250-254`), tandis que `scan` et `relational` joignent par
`Frontier::union` **sans nœud**, faisant du *prochain* nœud la jonction
(`scan.rs:268`, `stmt.rs:78`). Les trois lectures sont valides ; aucune n'est un
défaut, mais un partage doit trancher laquelle la porte commune adopte.

**Ce n'est pas un défaut de correction, et il faut le dire pour que la ligne ne
soit pas relue comme telle** : les deux passes sont des analyses *must* qui
**bail** sur tout ce qu'elles ne modélisent pas (`scan.rs:292-295`,
`stmt.rs:151-154`), et *bail* vaut garde conservée. Leurs sorties
(`BoundsCheckPolicy`) sont indépendantes — aucune ne consomme le graphe de
l'autre — donc trois graphes différents pour le même HIR ne peuvent pas produire
un résultat faux : chacun est interne à sa passe et chacune est conservatrice. Le
coût est la **duplication** et le risque qu'une quatrième lecture apparaisse, pas
un miscompile.

Et le faire « à comportement identique » veut dire garder leur jeu de refus tel
quel via `Descend::admits` — l'élargir changerait quelles fonctions reçoivent
une réponse, dans une passe d'élision de bornes, ce qui se décide avec ses
propres mesures et pas en effet de bord d'un partage. La garde de cette mesure
existe : `bounds_redundancy_ir.rs` et `relational_bound_ir.rs` côté intégration,
qui doivent rendre le **même** nombre de gardes élidées avant et après.

**Préalable nommé, non instruit** : `relational::width_stamp::stamp(program, …)`
(`relational/mod.rs:205`) mute le programme **entre** la marche sur clone et la
marche sur le corps réel. Si cette mutation réordonnait un jour un accès indexé,
l'appariement par `access_ix` désignerait le mauvais accès — un miscompile dans
l'analyse, silencieux. Aucun défaut observé ni repro à ce jour ; à lire le jour
où cette passe touche la structure des `Index`.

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

## §32. `HirProgram` porte des tables annexes 🟡

52 champs publics, dont 45 collections, dont **10 clées par `HirNodeId`** —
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
sites de production, dont deux dans `escape` seul (`escape/mod.rs:111` et
`:126`). `axle_hir::query::indices::TypeIndices::compute` l'est **5** fois
(`zero_init.rs:31`, `exception_check.rs:61`, `no_constructor.rs:24`,
`drop_insertion/driver.rs:67`, `drop_insertion/moved_out.rs:523`).

Ce n'est pas une divergence — c'est la même réponse recalculée, donc le coût
est du temps de compilation et rien d'autre. La forme du correctif n'est pas
un cache : c'est une place où le fait vit une fois pour la durée d'un run.
`OwnershipFacts` est le cas dur, et pour une raison énoncée : il garde un
snapshot autonome parce qu'il survit à un emprunt mutable du programme.

## §80. Un type LLVM est minté au site de lowering, pas demandé au mapper 🟡

`hir_codegen/types.rs::HirTypeMapper` est la porte `HirType` → `BasicTypeEnum`
— elle porte le cache des layouts nommés, les classes-handle (`i32` de
registre), les `T | null` tagués, les traits sans layout propre. Elle n'est pas
la seule à produire des types LLVM.

Comptés sur `axle_codegen/src`. Repro : `for p in '.int_type(' '.int_type_of(' '.bool_type()' '.pointer_type(' '.fn_type(' '.fn_type_void('; do printf '%s %s\n' "$(git grep -o -F "$p" -- crates/3-codegen/axle_codegen/src | wc -l)" "$p"; done`.

| forme | sites | ce qu'elle porte |
|---|---|---|
| `.int_type(` | 1 | une largeur de stockage choisie sur place |
| `.int_type_of(` | 5 | une largeur d'ABI — slot d'en-tête de tableau, id de classe d'exception, tag RTTI, compte de refcount |
| `.bool_type()` | 8 | le `i1` d'un prédicat |
| `.pointer_type()` | 40 | le pointeur opaque, qui ne vient d'aucun `HirType` |
| `.fn_type(` | 37 | une signature assemblée sur place |
| `.fn_type_void(` | 36 | la même, sans retour |

Les formes brutes d'inkwell ne sont plus appelées à ce niveau : ni `iN_type()`,
ni `ptr_type(`, ni `struct_type(`, ni `float_type(`, ni `void_type()`, et
`array_type` passe par le mapper (`types.rs::HirTypeMapper::array_type`). Le
seul `i64_type()` restant du crate est dans un commentaire.

**Ce n'est pas une violation de CONV-001**, et il faut le dire pour que
l'entrée ne soit pas relue comme telle : CONV-001 admet explicitement qu'un
`&HirType` est une donnée que codegen lit pour choisir ses types LLVM. Le coût
est ailleurs — une signature assemblée à la main peut nommer une largeur et en
construire une autre, ce qui n'est signalé qu'au `module.verify()`, loin du
site. `builtins/bits.rs` a livré exactement cette forme.

**Ce qui est désormais tenu** : les en-têtes d'objet runtime, et les 80 lignes
que `abi::runtime_fn` catalogue (repro :
`git grep -c -F 'RuntimeFnDef {' -- crates/0-base/axle_common/src/abi/runtime_fn/catalogue.rs`). Un en-tête de tableau, de chaîne ou de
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
geste. Ces 127 appels ne sont pas tous la même chose — la largeur *de l'ABI
runtime* (`i64` de slot, `i32` de compteur de refcount, `i1` de prédicat, `ptr`
opaque, et les `*_KIND` que `int_type_of` prend en argument) ne vient d'aucun
`HirType` et n'a rien à faire dans le mapper, alors qu'un site qui munit la
représentation d'un `HirType` devrait passer par lui. Séparer les deux est le
travail ; poser une porte avant de l'avoir fait déplacerait simplement le
problème.

**Et la question à ne pas confondre avec celle-là** : faire parler le kernel en
`HirType` est refusé par R-09, et pas pour la forme. `axle_codegen_kernel` vaut
ce qu'il vaut parce que ses tests montent un module LLVM jouet en dix lignes ;
s'il nommait `HirType`, tester une région de blocs demanderait de fabriquer du
HIR, et un bug du φ se cacherait derrière un bug de la politique sema.

## §0.05 — Adoptions déférées et résidus des campagnes front-end 🟢

**Adoptions déférées** (iso-sémantiques quand faites, gain faible) :
`LocalMinter` (drop_insertion / materialize_temps détachés) ;
`snapshot_then_stamp` (6 analyses, garantie d'emprunt) ; le seed / write-back
de `LowerCtx` (emprunt + double compteur) ; `stamp_each_function` ; le
collecteur owned-string-decl near-dup (leak-critical) ; côté codegen,
`thunk_counter` → `IdAllocator`.

**Différé (avec raison, chemin scopé)** :
- **Stdlib metadata F1** : fix complet = `generic_body: Option<HirFunction>` → struct
  export shallow (retire le canal de drift ; le canary n'est que partiel). Massif (miroir
  de tout l'arbre HIR).

**Confirmés blocked / disproportionnés (investigués finement, non fixés)** :
- **VECTOR shuffle-via-variable** : exige de const-évaluer l'init d'une variable **au site
  du check dans `hir_builder`**, or `const_fold` tourne *après* (hir_passes) → infra absente
  à ce point. Edge case (latent codegen).
- **GENERICS B6 (clé cache = `Debug`)** : non-bug (le `Debug` dérivé est injectif
  aujourd'hui). Fix « clé structurelle » = cascade `Eq`+`Hash` sur `HirType` et tout ce
  qu'il contient (`FunctionSig`/`ArraySize`/…), OU clé-hash à **risque de collision** (pire).
  Disproportionné pour un smell.
- **VISITOR choke-points** : même le walker le plus simple (`break_continue`) a une
  sémantique **par-variant nuancée** (un `ForLoop` visite init/cond/update à profondeur
  *externe*, le corps à profondeur *interne*) — un classifieur `is_loop()` uniforme
  **changerait le comportement**. Refactor par-walker à haut risque (sûreté mémoire),
  pas un swap mécanique. Latent (aucun trou déclenchable).
- **CROSS F1** : « struct export shallow » pour `generic_body` = mirroir figé de **tout
  l'arbre HIR** (body = `HirBlock`/`HirStmt`/`HirExpr`), énorme. Le canary `size_of` reste
  la garde pragmatique.
- **RUNTIME S3-1** : même verdict que **Stdlib metadata F1** ci-dessus — un fix
  à quatre couches plus un bump de schéma pour une fuite bornée.

## §81 — Collections qui possèdent un élément de classe : la machinerie de reclaim se ferme d'un bloc 🟡

Plusieurs fuites et un signal fragile tiennent au même manque, et se ferment
ensemble ou pas du tout. Aucune n'est un double free : chaque trou penche du côté
de la fuite, par construction.

**Généralisation owned-class.** Le mécanisme existe pour l'élément `string` et
pour `Shared<U>` : leaf `ArrayElementCleanup::FreeString`, stamp d'instance
`HirProgram::owned_string_array_fields` lu par `synth_dtor`, et nœud
`HirStmtKind::ReclaimSlot { place, cleanup }` inséré avant chaque store
d'écrasement par `element_reclaim::insert_reclaim_and_mark_moves` sous le
gate public-mutator.

Ce qui manque — la généralisation à l'élément owned-class (`HeapOwned<U>[]`).
Le store d'écrasement et le retrait de slot la portent déjà :
`slot_ownership::classify` rend `Moved(Some(DtorThenFree))` pour une classe qui
déclare un destructeur ou porte un champ heap, donc `store_disposition` émet le
`ReclaimSlot` et `resolve_slot_releases` remplit le `releaseSlot` du source — et
les deux atteignent désormais un store écrit en **position de valeur de bloc**
(`{ data[i] = v }`, la forme d'`ArrayList.set`, qui échappait à un walker keyé sur
une forme d'instruction). Pas de stamp de backing à ajouter non plus :
`synth_dtor` classe un champ `T[]` depuis le champ lui-même. Ce qui reste avant
de retirer le gate d'instance : la garantie de propriété unique côté appelant
(`container_acquire` ne détache qu'un `string`), la longueur balayée par le
destructeur (ci-dessous) et une surface de lecture qui ne rend pas un slot que la
collection possède. Le retrait rend le double-free d'alias non-représentable et
exige une validation drop-counter sur arbre propre.

**Sortie d'élément : `pop` est réparé, `removeAt` reste.** `insert_return_incs`
écarte un `Local` retourné (« a returned local is already the caller's ») — vrai
d'une valeur construite dans la fonction, faux d'un élément **retiré du
stockage**. `pop` rendait donc l'élément sans référence alors que le slot laissé
derrière reste relâché par le destructeur : sur `ArrayList<Shared<T>>` c'est un
`shared refcount: strong count underflow` (abort) sur un `pop` ordinaire. Il lit
maintenant le slot dans son `return`, ce qui fait de la valeur un alias du
stockage et fait émettre l'inc. `removeAt` échappe à la même règle : il prend
l'élément dans un local **avant** de réallouer, et le nouveau buffer ne le
contient plus, donc le `return` ne peut pas être une lecture du slot ; mesuré sur
E0604 levé (`ArrayList<Guard>`, `Guard.drop()` incrémente une cellule partagée),
il laisse **0** destructeur — la référence du conteneur part avec le buffer
abandonné, que `free_array` libère nu, et le receveur n'émet rien. `get(0)` lit 1
et n'est sain que parce que le receveur n'émet **rien**. Le balayage pleine
capacité reste : deux éléments puis `clear()` → **2** destructeurs, donc il lit la
longueur du buffer et non `len`. Fermer `removeAt` demande soit de borner le
balayage (`0..len`), soit d'inc le local explicitement ; les deux moitiés se
ferment ensemble ou pas du tout.

**Le résidu rehash-before-grow.** `ArrayList`/`HashMap`/`HashSet<Shared<U>>`
add/get/iterate/grow/rehash/set/removeAt sont sains
(`instantiate::element_ownership` inc + destructor dec, samples drop-counter).
La fuite survivante est sur le **buffer abandonné**, pas sur un écrasement.
`clear` (remise à zéro des métadonnées) et `remove` (tombstone) laissent
l'élément *inatteignable mais vivant* dans le buffer ; seul le balayage pleine
capacité du destructeur le libère. Quand un `__rehashInto` / `__growTo` passe
avant, il ne copie que les entrées **vivantes**, et le buffer abandonné est
libéré **nu** : lié à un local (`oldData` / `oldMeta` / `oldKeys` / `oldVals`)
et relâché en sortie de portée sans nettoyage par élément. Les repros
drop-counter (`HashMap<i32, Shared<Guard>>`, une cellule partagée) donnent :
clear seul → 10/10 ; clear + grow forcé → 48/50 ; remove ×10 + grow forcé →
43/50.

**Remesure requise.** Ces comptes viennent d'exécutions ponctuelles. Ce que la
mesure doit montrer, pour que l'entrée tienne : le nombre de `drop()` manquants
dans chacune des trois formes, l'écart entre elles qui désigne le buffer
abandonné comme seul coupable, et le compte inchangé que donne la variante liant
chaque slot mort à un local.

Non réparable depuis `.axle` — les mêmes repros montrent que lier chaque slot
mort à un local dans `__rehashInto` (`let deadVal : V = oldVals[i];`) ne change
rien (48/43), car un
corps porté contourne `refcount_balance` et `element_ownership` ne stampe que
les **stores de paramètre**. Le fermer demande un dec par élément sur le buffer
abandonné plus une mise à null des slots déplacés, pour que le null-skip du
balayage rende les deux moitiés disjointes.

**Le signal `internal_helper_fids` — inatteignable aujourd'hui, prouvé, mais sa
moitié d'atteignabilité est déjà fausse.** Le signal marque toute méthode appelée
depuis une sœur. Énuméré : HashMap/HashSet → {`__rehashInto`, `__insertRaw`} ;
ArrayList → {`__growTo`, `indexOf`, `sort()`, `sortDescending`,
`__introsortDescending`, `__floorLog2`, `__introsort`, `__reverseRange`, `__swap`,
`__heapSort`, `__partition`, `__insertionSort`, `__siftDown`, `__radixSort`}.
L'ensemble contient déjà **trois méthodes publiques** — `sort()` et
`sortDescending()` (atteintes depuis la surcharge `sort(dir : Sort)`) et `indexOf`
(atteinte depuis `contains`).

Le signal est *nécessaire mais imprécis*. Nécessaire : sans lui `__insertRaw`
serait inc'd et sur-compterait à chaque rehash. Imprécis : les trois méthodes
publiques sont mal classées, et cela ne coûte rien seulement parce que le
**filtre par store** l'absorbe — aucune ne stocke un élément reçu en paramètre.
`__insertRaw` est le seul membre qui prend un élément en paramètre et le stocke,
et son unique appelant `__rehashInto` passe `oldKeys[i]` / `oldVals[i]` — des
lectures `Index`, donc des déplacements. `ArrayList.set` atteint son slot par
`setUnchecked`, qui descend vers le **même** nœud `Assign` → `HirLValue::Index`
(seul `check` diffère), et garde donc son inc.

La marge est d'une méthode naturelle : un `addAll` / `putAll` / constructeur de
copie appelant `self.put(…)` range `put` dans l'ensemble interne, lui retirant
son inc **et** son reclaim à *chaque* appel — y compris les appels directs
utilisateur — soit un double free. Le correctif par origine est interprocédural
(un paramètre est déplacé-dedans ssi chaque site d'appel intra-classe passe une
lecture `Index` du stockage) et demande un fait de plus : si le buffer source est
*abandonné*, car un `addAll` lisant un conteneur étranger vivant ne doit **pas**
décrémenter sa source.

**Un élément de classe possédée blanchi par un appel fuit sans diagnostic.**
`put(dst, src[0])` sort l'objet de la vue de `drop_insertion::elem_ownership`, qui
disqualifie alors les deux buffers : aucun ne marche ses slots, l'objet fuit.
C'est la direction sûre — le double free est fermé par construction
(`ArrayElementCleanup::classify` ne peut pas nommer `DtorThenFree` sans preuve) —
mais la fuite est silencieuse. La fermer demande un résumé interprocédural « ce
callee prend possession de l'argument ». La forme `setUnchecked(dst, j,
getUnchecked(src, i))` tombe du même côté, pour la même raison : la preuve porte
sur les apparitions du buffer, pas sur `BoundsCheckPolicy`.

**La face « champ » de la preuve d'éléments est affirmée, pas dérivée.**
`hir_builder::synth_dtor::field_cleanup` passe `objects: SlotOwnership::Owned`
pour tout champ `T[]`, sur l'argument de propriété unique (un champ n'est rempli
que par une valeur `own` / `new` — un emprunt est E0513). L'argument tient pour la
valeur du champ ; il n'est vérifié pour aucun de ses **slots**. Aucune forme
mesurée ne le casse aujourd'hui (`a.items[0] = b.items[0]` entre deux classes rend
un seul `drop()`) : la même analyse deny-par-défaut, portée sur un champ, la
remplacerait par une preuve. **Remesure requise** pour ce témoignage : c'est un
compteur de `drop()` sur une forme, à refaire contre un corpus qui a grandi, et
un seul `drop()` reste ce que la mesure doit montrer.

## §165 — Un handle de tâche est un `i64` nu dans tout le runtime 🟢

CONV-016 veut un newtype pour tout identifiant ; le runtime passe le handle d'une
tâche, d'une coroutine, d'un timer ou d'une opération d'IO comme un `i64` nu —
`TaskTable`, `WaitList` (`Waiter::Task { handle, home }`), `wake_task_homed`, `handle_bind`, le
réacteur (la clé d'armement), les entrées `extern "C"` que le codegen appelle. Un
`i64` de résultat élargi et un handle sont donc interchangeables pour le
compilateur Rust, et l'échange n'est visible qu'à l'exécution.

**Ce qui bloque** : la frontière C. Le codegen passe et reçoit des `i64`, et le
réacteur garde la clé dans le mot utilisateur du noyau. Un `TaskHandle(i64)`
`#[repr(transparent)]` traverse l'ABI sans coût, mais le changement touche chaque
signature `extern "C"` du runtime et chaque module de `concurrency/` : il se fait
en une passe dédiée, pas au détour d'un correctif.

**Garde qui le tiendrait fermé** : une passe d'`axle_internal_lint` qui refuse
un paramètre ou un champ nommé `handle` / `*_handle` de type `i64` sous
`axle_runtime/src/concurrency/` hors des `extern "C"`.

## §188 — `io_abandon` tient un index socket → clés à côté de celui du réacteur 🟢

`concurrency/coro/io_abandon.rs` garde, par fil, l'ensemble des clés que ce fil
a armées pour chaque socket — à l'armement, au réarmement, au désarmement, à
l'oubli des clés abandonnées et à la teardown — pour savoir quoi rendre quand un
`close()` d'un autre fil lui poste le socket. Le réacteur tient déjà la même
information dans sa propre table : deux index du même fait, écrits à cinq
endroits.

**Ce qui le fermerait** : une entrée du réacteur
`axle_reactor_disarm_into(socket, out, cap) -> i64` (compter puis remplir, comme
`forget_dropped`, mais en supprimant l'inscription noyau), qui laisserait
`io_abandon` lire les clés au réacteur au lieu de les suivre.

**Garde** : les tests de contrat de `io_poller_contract_tests.rs` sur l'abandon,
inchangés, et la disparition de l'index.

## §189 — La règle d'export des attentes est écrite une fois par script de build 🟢

Le stdlib dérive le fait `@wait(parks)` de ses fonctions par point fixe sur ses
modules (`crates/5-stdlib/axle_stdlib/build_modules/wait_export.rs`) ; le
runtime, lui, exporte la déclaration seule depuis son propre `build.rs`. Les deux
répondent pareil tant qu'aucun corps de `runtime/lang` n'atteint un natif qui se
parque, mais la règle vit en deux endroits. Et les lignes de dispatch par trait
sont re-clées deux fois : `build_by_trait` dans `axle_sema` (`pub(crate)`) et
`rows_by_trait` dans `wait_export.rs`.

**Ce qui le fermerait** : une porte
`suspending::exported_waits(&[HirProgram], …)` dans `axle_hir_facts`, qui
construit ses propres lignes de trait, appelée par les deux scripts de build.

**Garde** : un test unitaire de cette porte, qui fasse exporter `Parks` à une
fonction de bibliothèque atteignant un natif parqué par un récepteur de trait.

## §190 — La politique de taille du pool de porteurs vit dans `host/cpu_count.rs` 🟢

`AXLE_CARRIERS`, `MIN_CARRIER_COUNT`, `MAX_CARRIER_COUNT` et `carrier_count`
sont dans `host/cpu_count.rs`, dont le fait hôte est `hardware_threads` ; la
politique (combien de porteurs pour ce matériel) appartient au registre des
porteurs.

**Ce qui bloque** : le déplacement touche `carrier/registry.rs`,
`thread/os_thread.rs`, et la passe `env_read_is_primed` d'`axle_internal_lint`,
qui nomme `host/cpu_count.rs` et `cpu_count` comme site d'amorçage de la
variable d'environnement — la passe et son test bougent avec.

**Garde** : `env_read_is_primed` vert après le déplacement, sans entrée de liste
blanche nouvelle.

## §191 — Des noms de symboles runtime écrits en clair dans des messages d'invariant 🟢

Six sites hors de la concurrence écrivent encore le nom du symbole dans le
message de leur `expect_*` : `alloc/arena_finalizer.rs` (« axle_arena_finalizers_len
answers an i64 count »), `alloc/transitions.rs` et `mem/malloc_array.rs`
(« axle_shared_alloc returns a pointer »), `builtins/string_clone.rs`,
`mem/prefetch.rs` (`__axle_llc_bytes`), `ops/magic_div.rs` (`axle_sdiv_magic`,
un retour struct). Le symbole vient de `axle_common::abi`, le message le
recopie : un renommage laisse un message qui ment.

**Ce qui le fermerait** : lire la valeur par `hir_codegen::runtime::returned`
(`of_call` / `narrow`), qui prend la constante `symbol::*` et refuse par
`msg::runtime_return_wrong_kind` ; `magic_div` demande en plus un genre
`Struct` dans `RuntimeReturn`.

**Garde** : une passe de lint sur `"axle_` / `"__axle_` dans l'argument
`invariant` d'un `downcast::expect_*` ou le message d'un `call_basic_value`.

## §192 — `axle_coro_is_done` ne dit pas la question qu'il pose 🟢

`axle_coro_is_done` (`symbol::CORO_IS_DONE`) répond « consommer ce handle
est-il libre de bloquer ? » — la garde de réentrée de la machine — ce qui est
plus étroit que ce que nomme `HandleIsDone`, le nœud HIR qui l'appelle, et que
ce que dit le mot « done » : un handle absent répond prêt. Le nom n'en dit rien ;
seul le doc de `TASK_IS_ALIVE` (`abi/symbol.rs`) le rappelle.

**Ce qui le fermerait** : renommer le symbole (et le nœud) avec la question
qu'il pose — un renommage ABI, donc le catalogue `runtime_fn`, la
définition runtime et le lowering dans le même changement.

**Garde** : le catalogue `runtime_fn` vert après le renommage, et aucune
occurrence de l'ancien nom.

## §200 — Le graphe des modules du runtime n'est tenu qu'en paires : ses cycles longs ne sont vus par rien 🟡

La règle `runtime-module-cycle` d'`axle_internal_lint`
(`passes/runtime_module_cycle.rs`) refuse un cycle de **deux** modules du
runtime hors de sa liste `LISTED`, qui ne fait que rétrécir. Elle ne voit pas
un cycle de trois modules ou plus, et il en reste : `carrier → thread →
thread_finish → wait → carrier` (le drain du porteur lit la table de tâches,
`os_pair` crée un `ThreadHandle`, la fin d'un fil attend par `wait_until`, et la
conduite d'une attente fait un pas de porteur), et l'amas `coro` / `thread` /
`task_table` hérité. Une composante fortement connexe peut donc grandir sans
qu'aucune paire nouvelle n'apparaisse.

**Repro** : extraire le graphe (`runtime_module_graph.rs`) et calculer ses
composantes fortement connexes ; `carrier`, `wait`, `thread_finish`, `thread`
et `coro` en partagent une.

**Ce qui bloque** : une décision d'`@arch` sur le chemin chaud du parc —
l'inversion `wait → carrier` (l'attente recevrait sa primitive de parc / de
conduite par un contrat au lieu de nommer `carrier::run_step`) coûte-t-elle
quelque chose sur le chemin rapide du parc ? Sans elle, un plafond de taille de
composante ne pourrait que lister l'état actuel.

**Garde** : une règle de lint sur la taille des composantes, avec une fixture
`alpha → beta → gamma → alpha` qu'elle doit refuser et une fixture acyclique
qu'elle doit accepter.

## §201 — Des modules racine du runtime vivent dans un dossier qui a son `mod.rs` 🟢

`lib.rs` déclare à la racine du crate, par `#[path]`, des fichiers qui sont
dans un dossier dont le `mod.rs` est un autre module : `carrier_id`,
`carrier_registry`, `carrier_deference` (dans `concurrency/carrier/`),
`task_side`, `task_table`, `handle_bind` (dans `concurrency/task/`),
`coro_round`, `coro_scheduler`, `io_poller` (dans `concurrency/coro/`),
`thread_finish`, `spawn_args`, `spawn_latch`, `os_thread` (dans
`concurrency/thread/`). Le dossier dit « sous-module », le chemin du module dit
« voisin » : un lecteur qui suit `crate::carrier::…` ne trouve pas
`carrier_registry`, et un lien `[`crate::carrier::registry`]` ne résout pas.

**Ce qui bloque** : replier chacun comme enfant de son dossier peut recréer une
paire que la règle `runtime-module-cycle` refuse — `task_side` devenu enfant de
`task` refait `carrier ↔ task`, puisque le porteur nomme la face tâche — donc
chaque déplacement demande de revérifier le graphe module par module, et
certains devront rester voisins (ou sortir du dossier).

**Garde** : `cargo run -p axle_internal_lint` vert après chaque déplacement,
sans ligne nouvelle dans `LISTED` ; et, une fois tous traités, une passe qui
refuse un `#[path]` de `lib.rs` pointant dans un dossier qui a son `mod.rs`.

## §228. La discipline de traversée HIR : un trou de walk, un audit de `matches!`, une parité de descente 🟡

Trois gestes, de valeur décroissante, tous en prévention — un walk partiel est
une analyse partielle silencieuse.

- **Le trou des walks à trois formes de boucle.** `check_no_hir_stmt_walk_wildcard`
  exige l'énumération exhaustive à partir de **3** variantes,
  `check_no_manual_full_hir_walk` ne rejette un walk complet qu'à partir de **4** :
  un parcours qui couvre exactement trois formes (`While` / `DoWhile` / `ForLoop`
  sans `ForOf`) passe les deux, et l'analyse prétend « traiter toutes les boucles »
  en ratant les `for x of range` — codegen lit alors un fait par défaut, peut-être
  faux. Remède : un helper exhaustif `for_each_loop_body` dans `axle_hir`, que les
  analyses appellent au lieu d'énumérer chacune leur sous-ensemble ; ajouter une
  forme de boucle casse alors **un** helper. C'est ce que
  `ControlFlowRef::for_each_branch` fait déjà pour les branches — le modèle existe.
- **Les `matches!` qui gouvernent une décision de sûreté.** Un
  `matches!(…kind, …)` sert parfois de **liste blanche exhaustive implicite**
  (« si c'est l'une de ces formes, c'est sûr ; sinon on ignore ») : une variante
  oubliée y est une décision d'échappement, de libération ou d'élision de garde
  prise par omission, invisible au compilateur comme au watchdog (qui ne regarde
  que la forme du `match`, pas ce qu'on en fait). Audit ciblé sur les `matches!`
  dont le résultat gouverne un échappement, une libération ou une élision.
- **La parité `visit` / `visit_mut` / `rewrite`.** Trois squelettes de descente
  coexistent dans `axle_hir/src/visitor/` ; un champ descendu par l'immuable et
  oublié par le muable fait qu'une passe qui réécrit rate un sous-arbre qu'une
  passe qui lit voit très bien. Rien ne le vérifie. Le minimum utile est un test
  de parité : sur un programme témoin couvrant toutes les variantes, l'ensemble
  des `HirNodeId` visités par `walk_hir_*` et par `walk_hir_*_mut` est identique.

## §229. `for_lsp()` est une liste d'exclusion, et un commentaire a survécu à sa fonction 🟡

`PipelineConfig::for_lsp()` (`hir_passes/pipeline.rs`) part de `for_optional(true)`
puis **désactive à la main** les passes qui réécrivent ou suppriment des
expressions (`inline_trivial`, `ctor_inline`, `factory_inline`, `dce`, `peephole`,
`strength_reduce`, `auto_vectorize`, `self_tail_call`, `licm`,
`const_propagate_let`, `cse`, `safe_field_narrow`, `gather_prefetch` — la liste
grandit à chaque passe ajoutée). Chaque exclusion porte aujourd'hui une bonne
raison en commentaire, mais la sûreté repose sur la mémoire de qui ajoute une
passe : le jour où une passe réécrivant des expressions est ajoutée sans être
ajoutée **ici**, la compilation passe, les tests CLI passent, et le LSP casse en
silence — hover et go-to-def rendent `None` sur les expressions réécrites, sans
la moindre erreur. Remède : chaque transform déclare s'il préserve les spans
source, et `for_lsp()` n'active que ceux qui le font — une passe ajoutée sans le
déclarer est **OFF en LSP par défaut**, le défaut tombe du bon côté.

**Complément, même commit** : `hir_passes/inline_trivial/mod.rs:25` cite encore
`TransformsToggle::for_opt_level`, supprimée ; le commentaire doit nommer le
modèle qui existe (`for_optional(bool)`, plat au-dessus du plancher).

**Garde** : compiler un fixture en mode LSP et vérifier que l'index de spans
couvre toutes les positions source d'un programme témoin, ou une passe qui
déclare mal sa propriété de spans rougit.

## §241. Les traits réservés de `collections.axle` décrivent un contrat qu'aucun conteneur livré n'honore 🟡

`axle/collections/collections.axle` déclare `trait Iterator<T>`, `Collection<T>`,
`List<T>`, `Set<T>` et `Map<K, V>` — des contrats nommés dans lesquels une classe
opte par `: Trait`, et dont le contrôle de conformité exige l'ensemble des
méthodes. Aucune des trois classes livrées n'en implémente un (`class
ArrayList<T> {`, `class HashMap<K, V> {`, `class HashSet<T> {`, sans supertype),
et **trois de leurs signatures contredisent la surface livrée** :

| trait | déclare | le conteneur livré |
|---|---|---|
| `List::get(index)` | `T ! IndexOutOfBoundsException` | `ArrayList::get` → `T \| null` (`arraylist.axle:154`) |
| `List::set(index, v)` | `T ! IndexOutOfBoundsException` | `ArrayList::set` → `bool` (`:215`) ; l'ancien contrat est `replace` (`:247`) |
| `Map::get(key)` | `V ! NoSuchElementException` | `HashMap::get` → `V \| null` (`hashmap.axle:387`) |

Le trait `List<T>` décrit donc la surface **d'avant** la rupture 0.15.0, et c'est
lui que `docs/src/recipes/collections.md` avait recopié. Trancher : aligner les
traits sur ce que les conteneurs font, ou les retirer s'ils ne servent aucune
classe utilisateur — et mettre `.claude/docs/stdlib/collections.md` au même état,
dont la section « Reserved traits » les présente comme la surface que la
conformité fait respecter.

## §267 — Trois parcours des cadres `catch`, trois relations de couverture 🟡

`exception_check` (pile `catch_stack` d'identifiants), `EdgeScan`
(`HashSet<TypeId>` testé contre le `throws` **déclaré** de l'appelé) et
`CallEffectPass` (rangs testés contre le **masque** réel) tiennent chacun leur
propre pile de cadres. Les relations ne sont pas les mêmes : un appelé qui fait
`await` d'une classe dynamique et déclare `! Boom` est « couvert » pour `EdgeScan`
et « non couvert » pour `call_effects` (l'échappée sans nom ne se couvre jamais).
Aucun défaut observable aujourd'hui — seul le masque est lu — mais c'est le piège
de la prochaine passe qui lira l'autre. Un type de cadres unique dans `axle_hir`,
avec une seule fonction « cette classe est-elle couverte », supprime la
divergence.

**Garde** : un test qui construit un appelé `await` sous un `try` et exige que les
trois parcours rendent le même verdict.

## §268 — `HirCallTarget::Constructor` n'a plus de producteur, et la résolution de constructeur par nom ne voit que le premier 🟡

Sema ne construit plus `HirCallTarget::Constructor` (la construction passe par une
allocation avec le `FunctionId` résolu stampé), mais la variante et ses chemins
(`ctor_fid_by_class`, `resolve_ctor_fid`, `CtorIndex::edge`) restent, et résolvent
**par nom** — donc le premier constructeur seulement, faux pour une classe qui en
déclare plusieurs. `address_taken` et `thread_locality` lisent maintenant le
constructeur du nœud ; `inherited_ctors` de `call_effects` cherche en remontant la
chaîne. Retirer la variante et ces chemins, ou les faire refuser une classe
surchargée.

**Garde** : le retrait de la variante casse la compilation de chaque consommateur.

### 286. La liste des types affichables est écrite deux fois 🟡

`HirType::renders_in_print` (sema, E0775) et `coerce_print_arg` (codegen) sont deux
`match` exhaustifs sur le même ensemble. L'exhaustivité attrape une variante
ajoutée, pas une variante *déplacée* dans un seul des deux.

**Garde** : `HirType::print_rendering() -> Option<PrintRendering>` dans `axle_hir`
(Bool / SignedNarrow / I64 / U64 / UnsignedNarrow / F32 / F64 / Char / String /
Address / Nullable / Deferred) ; sema refuse `None`, codegen ne matche que
l'énumération.

### 287. `ctor_field_init::super_required` re-dérive deux faits de `ctor_check` 🟢

L'ensemble des constructeurs (`TypeIndices::constructors_of` contre
`own_ctor_candidates` pour la résolution de `super(…)`) et l'arité
(`params.len() <= 1`, un `user_arity` écrit à la main).

**Garde** : exposer `ctor_check::inherited_ctor_candidates` / `user_arity` et les
lire ici, ou estampiller « la base exige `super` » une fois.

### 288. Un `return` passe toujours par `lower_into_slot`, et seul `bounded_reads` pèle le `NullableWrap` 🟡

Un retour nullable gagne une racine `Cast(NullableWrap)`. `recognise.rs` pèle
(`peel_nullable_wrap`) ; les autres lecteurs de la forme du retour
(`accessor_shape`, `tail_call`, les estampilles « retourne du frais ») n'ont pas
été audités — une estampille perdue en silence ne coûte que de la performance.

**Garde** : un helper partagé qui pèle une fois, lu par chaque `sole_return` /
`body.result` matcher.

### 289. L'unicité d'un symbole C (E0778) se vérifie par crate, la doc dit « par programme » 🟢

`reject_duplicate_native_symbols` tourne dans `preregister_ids`, une fois par AST de
crate, avec une table neuve : deux crates d'un workspace qui lient le même symbole
non catalogué ne sont pas comparées.

**Garde** : collecter sur `crates` comme `declared_type_names`, ou dire « par crate ».
