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
| `axle_stdlib/axle/io/io.axle`                 | 726 | CONV-018 split: 9 classes in one file (File, File{Input,Output}Stream, ByteArray{Input,Output}Stream, Buffered{Reader,Writer}, PrintWriter, Scanner) → `io/streams/`, `io/buffered/`, `io/scanner.axle`. Not caught by `check_file_lengths.sh` (it scans only `.rs`); soft/judgment item. |

(Most >400 files from the V1 audit have shipped their splits.
Track new oversize as they appear.)

#### 10.2 Folder re-clustering proposed

- `axle_codegen/src/hir_codegen/` — group `simd.rs`, `slot.rs`,
  `spill.rs`, `array_storage.rs`, `termination.rs`, `exit.rs`
  under a `lowering_helpers/` sub-dir, or rattach to natural
  family.
- `axle_codegen/src/hir_codegen/optimization/` →
  `optimization/{annotations/, attrs/, metadata/}`.
- `axle_codegen/src/hir_codegen/ctx/` — sortir `attr/` dans
  son propre dossier sous optimization ; ne garder dans `ctx/`
  que les carriers (`EmitState`, `ModuleCg`, `ProgramCodegen`,
  `EmitFnCtx`).

#### 10.3 Architectural rewrites (gros chantiers)

- Split `LowerCtx` (14 pub fields) into `ProgramCtx` +
  `FunctionCtx<'p>` + `ExprCtx<'f>`.
- Split `EmitState` (321 LoC, 6 caches) into `EmitStateLong` +
  `EmitStateScoped` with snapshot/restore.

#### 10.4 Visibility refactor

- `EmitState` / `ProgramCodegen::state` exposed `pub(crate)`
  direct. Method-API refactor is invasive (~64 access sites).

#### 10.5 Pipeline build vs CLI duplication

`axle_cli::pipeline` and `axle_stdlib/build.rs` both run
`lex / parse / sema::analyze_with_opts` at the front. Extracting
the prefix into a shared `axle_frontend` crate would dedupe but
requires a new crate (build scripts can't depend on `axle_cli`).
Reconsider if the duplication causes a divergence; today both
paths use `analyze_with_opts` directly so the contract is
respected.

#### 10.6 DRY helpers (sprint-01 P3 items)

Mechanical opportunities ; each is a single-PR refactor that
removes duplication across passes. Originally surfaced by
the sprint-01 DRY helpers audit (now folded here).

**Visitor / trait patterns**

- **`bottom_up_rewriter!` declarative macro** (B1). Five sema
  rewriters duplicate the `walk_hir_expr_mut` + `try_rewrite`
  pattern. One macro generates the visitor + recursion glue.
- **`ScopeGuard` RAII** (B2). `push_bounds_scope` /
  `push_null_scope` etc. all need matching pops. RAII guard
  catches the missing-pop class of bugs at compile time.
- **`walk_all_blocks` generic walker** (B3). Four analyses
  re-invent the nested-block walker. Expose one in
  `axle_hir::walker`.
- **`CurrentFnTrackingVisitor`** (B4). Three LSP visitors
  maintain a `current_fn: Option<FunctionId>` ad-hoc. Lift to a
  shared base visitor trait.
- **`Slot<'ctx>` trait** (C1). Unify `LocalSlot` / `ParamSlot`
  through a common trait if a third slot kind (e.g. captured /
  phi-backed) is ever added.

**Large factory rollouts**

- **`SemanticError` factory rollout** (R2). ~200 inline
  `SemanticError { code, span, message, hint }` construction
  sites should route through named factories
  (`SemanticError::missing_main(span)`, etc.). Half migrated ;
  the remaining ~100 sites are mechanical.
- **`LowerFnCtx` RAII** (R5). The `enter_fn` / `leave_fn` pair
  is open-coded at 3 sites ; an RAII guard ensuring `leave_fn`
  fires on every path closes the leak class.
- **`impl_arraylist_for!` macro** (R6). Five concrete-dim
  stdlib collections reproduce the `push` / `pop` / `get` /
  `set` / `len` skeleton. A declarative macro replaces ~600
  lines of boilerplate across `stdlib/native/collections/`.

#### 10.7 Naming + visibility opportunistic cleanups

Dispatcher-handler `lower_<HirStmtKind>` sweep landed (`lower_while`,
`lower_do_while`, `lower_for_loop`, `lower_array_fill`,
`lower_array_copy`, `lower_super_call`). Two low-priority
residuals stay open as opportunistic pickup :

- **7 remaining `pub fn` in `hir_builder/` to tighten to
  `pub(crate)`** — 96 % of the surface is already tightened ;
  a caller-audit must confirm no external consumer before each
  flip. S4 priority.
- **Doc-comments cross-crate audit** — spot-check on
  `axle_common::abi` shows ~3 `pub` items without `///`. The
  original "~80 missing" count is stale ; a ligne-à-ligne sweep
  is needed to refresh. S3, sprint séparé.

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
- **Trois arrondis à la puissance de deux, trois disciplines d'overflow** :
  `arena.rs::align_up` (plain `+`, borné par `CHUNK_SIZE` — argumenté en
  commentaire), `shared_cache.rs::class_bytes` (non checké),
  `memory.rs::round_up_to_huge` (saturant). Un helper commun paramétré par la
  discipline retirerait le risque qu'une quatrième copie choisisse au hasard.
- **Trois caches thread-local divergents** — `arena.rs`
  (`MAX_FREELIST_CHUNKS = 8`), `shared_cache.rs` (`DEPTH_CAP = 64`),
  `frame_pool.rs` (`BUCKET_CAP = 1024`), avec des politiques cross-thread
  différentes (`frame_pool` se désactive dès qu'un thread est spawné,
  `shared_cache` laisse n'importe quel thread recycler). Un `BoundedFreeList`
  commun rendrait la politique explicite par site au lieu d'implicite.
- **La classe de taille de `shared_alloc` est recalculée à l'exécution**
  (`shared_cache.rs::class_bytes` / `class_index`) alors que `sizeof(T)` est une
  constante LLVM au site d'appel (`alloc/heap.rs`). Exposer la formule en
  `const fn` dans `axle_common::limits` permettrait de la plier côté codegen.

---

#### 4.2 Migration `handles::with(...)` → `with_or_*`

The `.unwrap_or(LITERAL)` shape has migrated to `with_or_default`. The tree
carries ~46 remaining `handles::with(` call expressions, and **none** of the
other proposed shapes is a behaviour-preserving fit for its helper — recorded
so the analysis is not redone.

Residual shapes that do **not** migrate cleanly (each would change
behaviour or has no helper — keep `with`):

- **`.unwrap_or_default()` (12 sites, all `R = String`)** — expressible
  as `with_or_default(h, String::new(), f)`, but the extra positional
  forces rustfmt into a vertical multi-arg block that is *longer and
  uglier* than the 2-line `.unwrap_or_default()` original; §4.2 targets
  the `.unwrap_or(LITERAL)` shape, not this. Left as-is (cosmetic-only,
  no net gain). Sites in `net/http.rs`, `net/inet.rs`, `text/regex.rs`,
  `system/process.rs`.
- **`with_or_raise` — NOT a fit for the 2 socket-close sites.** The
  `net/socket.rs` close shape is `let res = with(..); release(..); if
  let Some(Err(e)) = res { raise }` — the **null path is silent** and a
  `release` runs between. `with_or_raise` raises on *both* `None` and
  `Err` and never releases, so migrating would newly raise on a null
  handle (behaviour change).
- **`with_some_or_raise` — NOT a fit for the 2 nested-Option sites.**
  `system/process.rs:ProcessBuilder.start` and
  `net/async_io.rs:acceptAsync` both collapse the inner `None`
  (poisoned lock / not-listening) into the *same* class as the null
  handle (`IOException`), whereas `with_some_or_raise` raises
  `NoSuchElementException` on `Some(None)` — different exception class.
- **`.unwrap_or_else` / `.flatten()` / `let _ =` discard / bare-stmt /
  single-level `let … else` raise / nested `with`** — no matching
  helper (`with_or_else` does not exist), or the closure returns `()`
  and the call is a fire-and-forget statement. All correct on `with`.

**The migration is behaviour-preserving DRY, NOT a concurrency fix.**
`with_or_default` takes no lock — it is literally `with(...).unwrap_or(default)`,
an unsynchronised `*const T` deref. The "closure read while another thread
`release`s the handle" hazard is inherent to the raw-pointer-handle design
(a handle is a bare `Box<T>` address widened to `i64`, per
`native/handles.rs`), and no `with_or_*` variant addresses it. Closing it
needs a real lifetime/liveness guard on the handle itself (deterministic
scope-end `close()` emission is the planned structural guard, per the
`handles.rs` safety model doc) — out of scope for this mechanical pass.
Not blocking.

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
- `IdTable::freeze` (`tables.rs`) — `assert!` by design;
  structural-violation guard the diagnostic channel can't
  represent.
- `runtime_attrs::CATALOG` keys its attributes by **symbol name**, which reads
  like the name-derived-fact landmine but is not one: it describes the frozen
  runtime library and libc, not a per-program fact, so no sema pass can
  disagree with "`malloc` returns noalias". Its hand-copied golden matrix is
  debt, not a risk — do not re-open it as a CONV-001 violation.

---

#### 15.7 LSP handler taxonomy (optional)

`completion.rs` has been split into a `completion/` submodule and
`server.rs` is back within the 450-line cap (434 LoC), so the file-size
pressure is gone. The remaining (optional) step is foldering each
dispatcher handler into `handlers/{hover, completion, goto_def,
code_action, …}.rs` with a stable internal contract, so the future
Salsa layer (§7) can plug in per-handler. Low priority — no convention
violation outstanding.

Re-assessed (v0.6.6 LSP pass): still deliberately deferred. The reorg
would touch every one of the crate's ~37 top-level modules (`lib.rs`'s
`pub mod` list plus every `crate::hover::` / `crate::completion::` / …
call site) for a directory rename with no behavioural payoff — no
`tools/check_*.sh` flags the current flat layout, and CONV-017 (≤450
production lines) is already satisfied everywhere. Blind, uncompilable
churn across that many files is a worse trade than leaving it queued
for whoever actually wires the Salsa per-handler plug-in point (§7) —
that work will touch the same files anyway and is the natural moment to
fold them.

#### 15.8 Sema↔codegen contract P0 violations

Source : sprint-02 hir_builder ↔ codegen audit (git history).
Multiple weeks across several PRs.

Mostly resolved — §6.2's reconciliation closed the genuine residuals
(nonnull on params / field loads / local loads, call effects /
tail-position, auto-vectorize hints all sema-stamped; branch weights
and per-callee facts ruled N/A). Path-aware struct-field TBAA and
per-load `!align` have since landed (`tbaa/`, `align_md.rs`); the only
survivor of this chantier is scoped `!alias.scope`/`!noalias` (§6.3, A-2),
which needs an intra-fn aliasing analysis before it can stamp an
`AliasScope` on the access nodes.

A codegen-wide re-sweep of the contract (CONV-001…004) confirms
`axle_codegen` is free of HIR-shape fact re-derivation: no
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
